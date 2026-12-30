#![cfg(feature = "mysql")]
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]
//! Shared harness for the MySQL managed-worker suites (`mysql_managed_jobs.rs`, `mysql_job_ctx_capabilities.rs`).
//!
//! It runs the real product path: `aip service adopt-external` against a MySQL 8.4 database, a bound principal, then the real
//! `aip service serve` process with a real Node or Python worker under the platform's default isolation (Seatbelt on macOS,
//! Bubblewrap on Linux). Nothing is in-process or scripted, so a host crash is a real SIGKILL of the whole process group,
//! and two service instances are two real processes on one meta schema.
//!
//! Isolation of the database: the harness never touches a schema it did not create. Every name carries the process id and a
//! counter; the runtime account is created per harness and holds DML grants on its own two schemas only. The admin URL must be
//! a run-owned loopback MySQL on a dedicated high port (`AIP_TEST_MYSQL_URL`), checked by `validate_mysql_admin_url`.
use aip_migrate::mysql_driver::{
    MysqlDriver,
    mysql_async::{self, prelude::Queryable},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
};

pub const ISSUER: &str = "https://issuer.example";
const RUNTIME_PASSWORD: &str = "wk_runtime_test_only";
static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// What a suite brings: the definition, the adopted tables, the worker extension files and the principals to bind.
pub struct Spec {
    pub tag: &'static str,
    /// Definition source (`.aip`).
    pub app: String,
    /// `CREATE TABLE`/`INSERT` statements for the business schema, unqualified, separated by `;\n`.
    pub source_sql: &'static str,
    /// The `tables` object of `external_mapping`.
    pub mapping_tables: Value,
    /// (file name, content) of every worker extension file.
    pub extensions: Vec<(&'static str, String)>,
    /// (subject, actor id) pairs that get an `aip_principals` binding.
    pub subjects: Vec<(&'static str, i64)>,
}

pub struct Harness {
    pub dir: tempfile::TempDir,
    pub admin_url: String,
    pub admin: MysqlDriver,
    pub meta: String,
    pub source: String,
    user: String,
    host: String,
    adopt_url: String,
    app_file: PathBuf,
    extensions: PathBuf,
    private: RsaPrivateKey,
    configs: AtomicUsize,
    /// Extra environment for the service process (webhook secrets, scrape token), replaced as a whole by `set_env`.
    extra_env: std::sync::Mutex<Vec<(String, String)>>,
    /// A private copy of the `aip` binary. A shared target directory can be rebuilt without the `mysql` feature by another
    /// build while a test runs, which would swap the binary under a live suite.
    binary: PathBuf,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let (url, names) = (self.admin_url.clone(), [self.meta.clone(), self.source.clone()]);
        let user = self.user.clone();
        // Best effort: the suite's container is removed anyway, but a local database should not accumulate schemas.
        let _ = std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                let Ok(admin) = MysqlDriver::connect(&url).await else { return };
                let Ok(mut conn) = admin.pool().get_conn().await else { return };
                for name in names {
                    let _ = conn.query_drop(format!("DROP DATABASE IF EXISTS `{name}`")).await;
                }
                let _ = conn.query_drop(format!("DROP USER IF EXISTS '{user}'@'%'")).await;
            });
        })
        .join();
    }
}

pub struct Server {
    child: Option<Child>,
    pid: u32,
    pub address: String,
    pub fingerprint: String,
}

impl Server {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Host crash: SIGKILL the service and every worker it started (one process group), no shutdown path runs.
    pub async fn crash(mut self) {
        assert!(self.kill_group(), "kill of the process group {} failed", self.pid);
        if let Some(mut child) = self.child.take() {
            // Never wait unbounded: a signal that did not land must fail this suite loudly, not hang the runner.
            if tokio::time::timeout(Duration::from_secs(20), child.wait()).await.is_err() {
                let _ = child.start_kill();
                panic!("the service did not exit after SIGKILL of its process group");
            }
        }
    }

    /// SIGTERM to the service process only (its workers are its children, not signalled), then wait for it to exit. Returns the exit
    /// status and how long the stop took. A service that does not stop within `within` is killed and fails the test loudly.
    pub async fn terminate(mut self, within: Duration) -> (std::process::ExitStatus, Duration) {
        let started = std::time::Instant::now();
        let signalled = std::process::Command::new("kill").args(["-s", "TERM", &self.pid.to_string()]).status().is_ok_and(|status| status.success());
        assert!(signalled, "SIGTERM to {} failed", self.pid);
        let mut child = self.child.take().expect("the service is running");
        match tokio::time::timeout(within, child.wait()).await {
            Ok(status) => (status.expect("wait"), started.elapsed()),
            Err(_) => {
                self.child = Some(child);
                self.kill_group();
                panic!("the service did not stop within {within:?} of SIGTERM");
            }
        }
    }

    fn kill_group(&self) -> bool {
        // The shell builtin is used because `/bin/kill` is not present on every Linux image; `--` keeps the negative process-group
        // id from being read as an option. Verified on macOS and on Debian's dash.
        std::process::Command::new("sh")
            .args(["-c", r#"kill -s KILL -- "-$0""#, &self.pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if self.child.is_some() {
            let _ = self.kill_group();
        }
    }
}

pub fn token(private: &RsaPrivateKey, subject: &str) -> String {
    let key = private.to_pkcs1_der().unwrap();
    let mut header = Header::new(Algorithm::RS256);
    header.typ = Some("at+jwt".into());
    header.kid = Some("current".into());
    let issued = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    encode(
        &header,
        &json!({"iss": ISSUER, "aud": "aip-api", "sub": subject, "iat": issued, "nbf": issued, "exp": issued + 300}),
        &EncodingKey::from_rsa_der(key.as_bytes()),
    )
    .unwrap()
}

pub async fn post(address: &str, path: &str, token: Option<&str>, fingerprint: &str, body: &Value) -> Value {
    let text = body.to_string();
    let auth = token.map(|token| format!("Authorization: Bearer {token}\r\n")).unwrap_or_default();
    let contract = if fingerprint.is_empty() { String::new() } else { format!("x-aip-contract: {fingerprint}\r\n") };
    let mut socket = tokio::net::TcpStream::connect(address).await.expect("connect");
    socket
        .write_all(format!("POST {path} HTTP/1.1\r\nHost: localhost\r\n{auth}{contract}Content-Length: {}\r\n\r\n{text}", text.len()).as_bytes())
        .await
        .unwrap();
    let mut response = String::new();
    tokio::time::timeout(Duration::from_secs(60), socket.read_to_string(&mut response)).await.expect("response deadline").expect("read response");
    let (_, body) = response.split_once("\r\n\r\n").expect("HTTP response");
    serde_json::from_str(body).unwrap_or_else(|_| panic!("not JSON: {response}"))
}

async fn run_script(conn: &mut mysql_async::Conn, script: &str) {
    for statement in script.split(";\n").map(str::trim).filter(|statement| !statement.is_empty()) {
        conn.query_drop(statement).await.unwrap_or_else(|e| panic!("{statement}: {e}"));
    }
}

impl Harness {
    pub fn admin_url_from_env() -> String {
        let url = std::env::var("AIP_TEST_MYSQL_URL").expect("set AIP_TEST_MYSQL_URL to a run-owned MySQL 8.4 container");
        aip_test_support::validate_mysql_admin_url(&url).unwrap_or_else(|reason| panic!("AIP_TEST_MYSQL_URL is unsafe: {reason}"));
        assert!(url.starts_with("mysql://"), "this harness targets MySQL 8.4");
        url
    }

    pub async fn new(spec: Spec) -> Self {
        let admin_url = Self::admin_url_from_env();
        let admin = MysqlDriver::connect(&admin_url).await.expect("admin connection");
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let id = format!("{}_{}_{n}", spec.tag, std::process::id());
        let (meta, source, user) = (format!("aip_wkm_{id}"), format!("aip_wks_{id}"), format!("aip_wku_{n}_{}", std::process::id()));
        let mut setup = admin.pool().get_conn().await.unwrap();
        for schema in [&meta, &source] {
            setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
        }
        setup.query_drop(format!("CREATE DATABASE `{source}`")).await.unwrap();
        setup.query_drop(format!("USE `{source}`")).await.unwrap();
        run_script(&mut setup, spec.source_sql).await;
        setup.query_drop(format!("DROP USER IF EXISTS '{user}'@'%'")).await.unwrap();
        setup.query_drop(format!("CREATE USER '{user}'@'%' IDENTIFIED BY '{RUNTIME_PASSWORD}'")).await.unwrap();
        // The adoption creates the meta schema; the runtime account may use it, and the business tables, with DML only.
        for schema in [&source, &meta] {
            // The grant on a schema that does not exist yet is legal in MySQL (it is a database-level privilege).
            setup.query_drop(format!("GRANT SELECT, INSERT, UPDATE, DELETE, CREATE TEMPORARY TABLES ON `{schema}`.* TO '{user}'@'%'")).await.unwrap();
        }
        drop(setup);
        let host = admin_url.split_once('@').unwrap().1.split('/').next().unwrap().to_string();

        let dir = tempfile::tempdir().unwrap();
        let app_file = dir.path().join("app.aip");
        std::fs::write(&app_file, &spec.app).unwrap();
        let extensions = dir.path().join("extensions");
        std::fs::create_dir(&extensions).unwrap();
        for (name, content) in &spec.extensions {
            std::fs::write(extensions.join(name), content).unwrap();
        }
        std::fs::write(dir.path().join("mapping.json"), json!({"schema": source, "tables": spec.mapping_tables}).to_string()).unwrap();
        let private = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
        let public = private.to_public_key();
        std::fs::write(
            dir.path().join("jwks.json"),
            json!({"keys": [{"kty": "RSA", "kid": "current", "alg": "RS256", "use": "sig",
                "n": URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()), "e": URL_SAFE_NO_PAD.encode(public.e().to_bytes_be())}]})
            .to_string(),
        )
        .unwrap();
        let binary = dir.path().join("aip");
        std::fs::copy(env!("CARGO_BIN_EXE_aip"), &binary).expect("copy the aip binary");
        let harness = Self {
            binary,
            dir,
            adopt_url: admin_url.clone(),
            admin_url,
            admin,
            meta,
            source,
            user,
            host,
            app_file,
            extensions,
            private,
            configs: AtomicUsize::new(0),
            extra_env: std::sync::Mutex::new(Vec::new()),
        };
        let config = harness.config("node", json!({}));
        let file = harness.app_file.to_str().unwrap().to_string();
        let plan = harness.cli(&["adopt-external", &file], &config, None).output_json().await.expect("adoption plan");
        let digest = plan["digest"].as_str().unwrap().to_string();
        harness.cli(&["adopt-external", &file, "--apply", &digest], &config, None).output_json().await.expect("adopt");
        for (subject, actor) in &spec.subjects {
            harness
                .cli(&["principal", "bind", "--subject", subject, "--actor", &actor.to_string()], &config, None)
                .output_json()
                .await
                .expect("bind");
        }
        harness
    }

    /// Runs another `aip service` subcommand against this deployment (`oauth ...` takes its `--config` first, like `principal`).
    pub async fn service_cli(&self, args: &[&str], config: &Path) -> Result<Value, Value> {
        self.cli(args, config, None).output_json().await
    }

    /// Environment variables the next `start` passes to the service (replaces the previous set).
    /// Runs the adoption again (`adopt-external` plan, then `--apply`), as an operator does to pick up additive meta-schema upgrades.
    pub async fn readopt(&self) -> Result<Value, Value> {
        let config = self.config("node", json!({}));
        let file = self.app_file.to_str().unwrap().to_string();
        let plan = self.cli(&["adopt-external", &file], &config, None).output_json().await?;
        let digest = plan["digest"].as_str().unwrap().to_string();
        self.cli(&["adopt-external", &file, "--apply", &digest], &config, None).output_json().await
    }

    pub fn set_env(&self, vars: &[(&str, &str)]) {
        *self.extra_env.lock().unwrap() = vars.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect();
    }

    /// The runtime database account (DML only), for tests that prove what that role cannot do.
    pub fn runtime_user(&self) -> &str {
        &self.user
    }

    pub fn runtime_password(&self) -> &'static str {
        RUNTIME_PASSWORD
    }

    /// `host:port` of the MySQL server the harness talks to.
    pub fn admin_host(&self) -> &str {
        &self.host
    }

    pub fn runtime_url(&self) -> String {
        format!("mysql://{}:{RUNTIME_PASSWORD}@{}/{}", self.user, self.host, self.source)
    }

    /// Same account through another endpoint (a fault proxy). TLS is off because the proxy must read the protocol.
    pub fn runtime_url_via(&self, address: std::net::SocketAddr) -> String {
        format!("mysql://{}:{RUNTIME_PASSWORD}@{address}/{}?sslmode=disable", self.user, self.source)
    }

    pub fn token(&self, subject: &str) -> String {
        token(&self.private, subject)
    }

    /// A service config for one language. `extra` is merged key by key into the base (`workers` is merged one level deeper).
    pub fn config(&self, language: &str, extra: Value) -> PathBuf {
        let mut config = json!({
            "schema": self.meta, "external_mapping": "mapping.json", "database_adapter": "mysql",
            "database_url_env": "AIP_WK_RUNTIME_URL", "migrate_database_url_env": "AIP_WK_ADOPT_URL",
            "listen": "127.0.0.1:0", "wire": "safe", "rate_limit": null,
            "auth": {"issuer": ISSUER, "audience": "aip-api", "jwks": {"kind": "file", "path": "jwks.json"}},
            "workers": {"directory": self.extensions, "language": language, "enable_writes": true},
        });
        for (key, value) in extra.as_object().unwrap() {
            if key == "workers" && value.is_null() {
                // `"workers": null` starts the service without a worker runtime.
                config.as_object_mut().unwrap().remove(key);
            } else if key == "workers" {
                for (name, v) in value.as_object().unwrap() {
                    config["workers"][name] = v.clone();
                }
            } else {
                config[key] = value.clone();
            }
        }
        let path = self.dir.path().join(format!("service-{}.json", self.configs.fetch_add(1, Ordering::SeqCst)));
        std::fs::write(&path, config.to_string()).unwrap();
        path
    }

    fn cli(&self, args: &[&str], config: &Path, runtime_url: Option<&str>) -> Cli {
        let mut command = Command::new(&self.binary);
        command.arg("service");
        if matches!(args.first(), Some(&"principal") | Some(&"oauth")) {
            command.arg(args[0]).arg("--config").arg(config).args(&args[1..]);
        } else {
            command.args(args).arg("--config").arg(config);
        }
        command.envs(self.extra_env.lock().unwrap().iter().map(|(name, value)| (name, value)));
        command.env("AIP_WK_ADOPT_URL", &self.adopt_url).env("AIP_WK_RUNTIME_URL", runtime_url.map_or_else(|| self.runtime_url(), str::to_string));
        Cli(command)
    }

    /// Run an operator command (`aip service <group> --config <config> <args...>`) with the migration role. Returns the JSON the
    /// command printed, or the JSON error it printed on stderr.
    pub async fn operator(&self, group: &str, args: &[&str], extra: Value) -> Result<Value, Value> {
        let config = self.config("node", extra);
        let mut command = Command::new(&self.binary);
        command.args(["service", group, "--config"]).arg(&config).args(args);
        command.envs(self.extra_env.lock().unwrap().iter().map(|(name, value)| (name, value)));
        command.env("AIP_WK_ADOPT_URL", &self.adopt_url).env("AIP_WK_RUNTIME_URL", self.runtime_url());
        Cli(command).output_json().await
    }

    /// Start `aip service serve` and expect it to refuse: returns the text it printed on stderr (the exit must be non-zero).
    pub async fn start_refused(&self, language: &str, extra: Value) -> String {
        let config = self.config(language, extra);
        let mut command = self.cli(&["serve", self.app_file.to_str().unwrap()], &config, None).0;
        command.stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).process_group(0);
        let child = command.spawn().expect("start aip serve");
        let output = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output()).await.expect("refusal deadline").unwrap();
        assert!(!output.status.success(), "the service started although it was expected to refuse");
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    /// Start `aip service serve`. `runtime_url` overrides the runtime connection string (a fault proxy in front of MySQL).
    pub async fn start(&self, language: &str, extra: Value) -> Server {
        self.start_via(language, extra, None).await
    }

    pub async fn start_via(&self, language: &str, extra: Value, runtime_url: Option<&str>) -> Server {
        let config = self.config(language, extra);
        let mut command = self.cli(&["serve", self.app_file.to_str().unwrap()], &config, runtime_url).0;
        command.stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).process_group(0);
        let mut child = command.spawn().expect("start aip serve");
        let pid = child.id().expect("pid");
        let mut line = String::new();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let count =
            tokio::time::timeout(Duration::from_secs(60), reader.read_line(&mut line)).await.expect("startup deadline").expect("read startup");
        if count == 0 {
            let output = child.wait_with_output().await.unwrap();
            panic!("serve with a {language} worker did not start: {}", String::from_utf8_lossy(&output.stderr));
        }
        tokio::spawn(async move { while reader.read_line(&mut String::new()).await.is_ok_and(|count| count > 0) {} });
        let mut stderr = BufReader::new(child.stderr.take().unwrap());
        tokio::spawn(async move {
            let mut line = String::new();
            while stderr.read_line(&mut line).await.is_ok_and(|count| count > 0) {
                // Request lines are noise here; lifecycle and failure events are the record of why a job ended as it did.
                if !line.contains("\"event\":\"request\"") {
                    eprintln!("server: {}", line.trim_end());
                }
                line.clear();
            }
        });
        let listening: Value = serde_json::from_str(&line).expect("listening event");
        Server {
            child: Some(child),
            pid,
            address: listening["address"].as_str().unwrap().to_string(),
            fingerprint: listening["fingerprint"].as_str().unwrap().to_string(),
        }
    }

    // ----- jobs -----

    pub async fn enqueue(&self, server: &Server, subject: &str, operation: &str, input: Value, key: &str) -> Value {
        post(
            &server.address,
            "/jobs/enqueue",
            Some(&self.token(subject)),
            &server.fingerprint,
            &json!({"operation": operation, "input": input, "key": key, "delayMs": 0}),
        )
        .await
    }

    pub async fn enqueue_id(&self, server: &Server, subject: &str, operation: &str, input: Value, key: &str) -> String {
        let queued = self.enqueue(server, subject, operation, input, key).await;
        queued["run"]["id"].as_str().unwrap_or_else(|| panic!("enqueue {operation}: {queued}")).to_string()
    }

    pub async fn status(&self, server: &Server, subject: &str, id: &str) -> Value {
        post(&server.address, "/jobs/status", Some(&self.token(subject)), &server.fingerprint, &json!({"id": id})).await
    }

    pub async fn result(&self, server: &Server, subject: &str, id: &str) -> Value {
        post(&server.address, "/jobs/result", Some(&self.token(subject)), &server.fingerprint, &json!({"id": id})).await
    }

    pub async fn settled(&self, server: &Server, subject: &str, id: &str, seconds: u64) -> Value {
        for _ in 0..seconds * 10 {
            let status = self.status(server, subject, id).await;
            if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("job {id} did not settle: {}", self.status(server, subject, id).await);
    }

    // ----- database -----

    pub async fn conn(&self) -> mysql_async::Conn {
        self.admin.pool().get_conn().await.unwrap()
    }

    /// Runs one statement as the admin account. A statement that scans a table the service is claiming from (`UPDATE aip_jobs ... WHERE
    /// state='RUNNING'`) can be chosen as the deadlock victim by InnoDB (error 1213). MySQL documents that outcome as "restart the
    /// transaction", the statement rolled back completely, and the service's own paths retry it the same way, so the harness does too.
    pub async fn exec(&self, sql: &str) -> u64 {
        let mut conn = self.conn().await;
        for attempt in 1.. {
            match conn.query_drop(sql).await {
                Ok(()) => break,
                Err(mysql_async::Error::Server(ref server)) if server.code == 1213 && attempt < 8 => {
                    tokio::time::sleep(Duration::from_millis(50 * attempt)).await;
                }
                Err(e) => panic!("{sql}: {e}"),
            }
        }
        conn.affected_rows()
    }

    pub async fn count(&self, sql: &str) -> i64 {
        self.conn().await.query_first::<i64, _>(sql).await.unwrap_or_else(|e| panic!("{sql}: {e}")).unwrap()
    }

    pub async fn strings(&self, sql: &str) -> Vec<String> {
        self.conn().await.query::<String, _>(sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"))
    }

    pub fn meta_name(&self) -> &str {
        &self.meta
    }

    pub fn meta_table(&self, name: &str) -> String {
        format!("`{}`.`{name}`", self.meta)
    }

    pub fn source_table(&self, name: &str) -> String {
        format!("`{}`.`{name}`", self.source)
    }

    /// Event payloads of the stream in publish order.
    pub async fn events(&self, stream: &str) -> Vec<Value> {
        let sql = format!("SELECT CAST(payload AS CHAR) FROM {} WHERE stream='{stream}' ORDER BY cursor_value", self.meta_table("aip_event_log"));
        self.strings(&sql).await.into_iter().map(|payload| serde_json::from_str(&payload).unwrap()).collect()
    }

    /// Drop everything a previous language pass left in the event store so the next pass counts from zero.
    pub async fn reset_events(&self) {
        for table in ["aip_event_log", "aip_event_streams", "aip_event_keys"] {
            self.exec(&format!("DELETE FROM {}", self.meta_table(table))).await;
        }
    }

    /// The effect-journal key of a nested `ctx.jobs.run(operation, input, key)` made directly by the root job.
    pub fn nested_effect_key(operation: &str, key: &str) -> String {
        let path = format!("jobs.{operation}:{}", spike_v1_fixture::digest(&json!(key)));
        spike_v1_fixture::digest(&json!(path))
    }

    /// (state, result) of the root's own nested journal row for this child.
    pub async fn child_journal(&self, run: &str, operation: &str, key: &str) -> Vec<(String, Option<Value>)> {
        let sql = format!(
            "SELECT CONCAT(state,'|',IFNULL(CAST(result AS CHAR),'-')) FROM {} WHERE run_id='{run}' AND effect_key='{}'",
            self.meta_table("aip_effects"),
            Self::nested_effect_key(operation, key)
        );
        self.strings(&sql)
            .await
            .into_iter()
            .map(|row| {
                let (state, result) = row.split_once('|').unwrap();
                (state.to_string(), (result != "-").then(|| serde_json::from_str(result).unwrap()))
            })
            .collect()
    }

    pub async fn all_journal(&self, run: &str) -> Vec<(String, String)> {
        let sql = format!("SELECT CONCAT(effect_key,'|',state) FROM {} WHERE run_id='{run}' ORDER BY effect_key", self.meta_table("aip_effects"));
        self.strings(&sql).await.into_iter().map(|row| row.split_once('|').map(|(k, s)| (k.to_string(), s.to_string())).unwrap()).collect()
    }

    pub async fn expire_lease(&self, where_clause: &str) -> u64 {
        self.exec(&format!("UPDATE {} SET lease_until = UTC_TIMESTAMP(6) - INTERVAL 1 SECOND WHERE {where_clause}", self.meta_table("aip_jobs")))
            .await
    }
}

struct Cli(Command);

impl Cli {
    async fn output_json(mut self) -> Result<Value, Value> {
        let output = self.0.output().await.expect("run aip");
        if output.status.success() {
            Ok(serde_json::from_slice(&output.stdout).expect("stdout JSON"))
        } else {
            Err(serde_json::from_slice(&output.stderr).unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&output.stderr)})))
        }
    }
}

// ----- MySQL fault proxy -----

/// What the proxy does once the armed statement has run on a connection and that connection sends `COMMIT`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CommitFault {
    /// The server commits; its OK packet never reaches the client and the connection is closed (the acknowledgement is lost).
    DropAck,
    /// The COMMIT never reaches the server and the connection is closed (the transaction rolls back).
    Withhold,
}

pub struct FaultProxy {
    pub address: std::net::SocketAddr,
    pub fired: tokio::sync::mpsc::UnboundedReceiver<CommitFault>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FaultProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn mysql_packet(reader: &mut (impl tokio::io::AsyncRead + Unpin)) -> std::io::Result<Vec<u8>> {
    let mut header = [0u8; 4];
    reader.read_exact(&mut header).await?;
    let len = usize::from(header[0]) | (usize::from(header[1]) << 8) | (usize::from(header[2]) << 16);
    let mut packet = vec![0u8; len + 4];
    packet[..4].copy_from_slice(&header);
    reader.read_exact(&mut packet[4..]).await?;
    Ok(packet)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

/// Tracks, per connection, which prepared statement ids carry `needle`, so the fault can wait for that statement to be
/// executed (a cached statement is prepared once and later executed by id) before it reacts to the transaction's COMMIT.
async fn relay(
    client: tokio::net::TcpStream,
    upstream: std::net::SocketAddr,
    needle: &'static str,
    fault: CommitFault,
    armed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    fired: tokio::sync::mpsc::UnboundedSender<CommitFault>,
) -> std::io::Result<()> {
    use std::sync::{Arc, Mutex};
    let server = tokio::net::TcpStream::connect(upstream).await?;
    client.set_nodelay(true)?;
    server.set_nodelay(true)?;
    let (mut cr, mut cw) = client.into_split();
    let (mut sr, mut sw) = server.into_split();
    // Sequence of the client's commands: true when a COM_STMT_PREPARE carried the needle (its PREPARE_OK names the id).
    let pending_prepares: Arc<Mutex<std::collections::VecDeque<bool>>> = Arc::default();
    let target_ids: Arc<Mutex<Vec<u32>>> = Arc::default();
    let primed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let awaiting_ack = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fired_back = fired.clone();
    let front = {
        let (pending_prepares, target_ids, primed, awaiting_ack, armed) =
            (pending_prepares.clone(), target_ids.clone(), primed.clone(), awaiting_ack.clone(), armed.clone());
        async move {
            loop {
                let packet = mysql_packet(&mut cr).await?;
                if packet.get(3) == Some(&0) {
                    match packet.get(4) {
                        Some(0x16) => pending_prepares.lock().unwrap().push_back(contains(&packet[5..], needle.as_bytes())),
                        Some(0x17) if packet.len() >= 9 => {
                            let id = u32::from_le_bytes(packet[5..9].try_into().unwrap());
                            if target_ids.lock().unwrap().contains(&id) {
                                primed.store(true, Ordering::SeqCst);
                            }
                        }
                        Some(0x03)
                            if packet[5..].eq_ignore_ascii_case(b"COMMIT")
                                && primed.load(Ordering::SeqCst)
                                && armed.swap(false, Ordering::SeqCst) =>
                        {
                            match fault {
                                CommitFault::Withhold => {
                                    let _ = fired.send(fault);
                                    return Ok(());
                                }
                                CommitFault::DropAck => awaiting_ack.store(true, Ordering::SeqCst),
                            }
                        }
                        _ => {}
                    }
                }
                sw.write_all(&packet).await?;
            }
        }
    };
    let back = async {
        loop {
            let packet = mysql_packet(&mut sr).await?;
            // PREPARE_OK: sequence 1, status 0x00, statement id.
            if packet.get(3) == Some(&1)
                && packet.get(4) == Some(&0)
                && packet.len() >= 9
                && pending_prepares.lock().unwrap().pop_front() == Some(true)
            {
                target_ids.lock().unwrap().push(u32::from_le_bytes(packet[5..9].try_into().unwrap()));
            }
            if awaiting_ack.load(Ordering::SeqCst) && packet.get(3..5) == Some(&[1, 0]) {
                let _ = fired_back.send(CommitFault::DropAck);
                return Ok::<(), std::io::Error>(());
            }
            cw.write_all(&packet).await?;
        }
    };
    tokio::select! {
        result = front => result,
        result = back => result,
    }
}

impl FaultProxy {
    /// A TCP relay in front of `upstream`. After a connection executes a prepared statement whose text contains `needle`,
    /// its next `COMMIT` meets `fault` (once for the whole proxy; later connections pass through).
    pub async fn start(upstream: std::net::SocketAddr, needle: &'static str, fault: CommitFault) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, fired) = tokio::sync::mpsc::unbounded_channel();
        let armed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let task = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((client, _)) = accepted else { break };
                        let (armed, sender) = (armed.clone(), sender.clone());
                        connections.spawn(async move {
                            let _ = relay(client, upstream, needle, fault, armed, sender).await;
                        });
                    }
                    _ = connections.join_next(), if !connections.is_empty() => {}
                }
            }
        });
        Self { address, fired, task }
    }

    pub async fn wait_fired(&mut self, seconds: u64) -> Option<CommitFault> {
        tokio::time::timeout(Duration::from_secs(seconds), self.fired.recv()).await.ok().flatten()
    }
}
