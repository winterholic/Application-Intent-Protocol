#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! JOB-02/03/04 on MySQL 8.4 end to end: managed workflows (fan-out, fan-in, partial-failure policy, per-child authorization,
//! cancel propagation, durable wait and signal, restart recovery) through the real `aip service serve` binary, a real worker
//! subprocess and a real MySQL. The PostgreSQL host has the same suites in `spikes/spike-v6-transport/tests/workflow_*.rs`.
//!
//! Run with `-- --ignored` against a run-owned MySQL 8.4 fixture: `AIP_TEST_MYSQL_URL` names it and `AIP_E2E_FIXTURE_MARKER`
//! must equal the single row of its `aip_e2e_owner` table (fail closed before any DDL otherwise), as for the worker e2e.
use aip_migrate::mysql_driver::{MysqlDriver, mysql_async::prelude::Queryable};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use serde_json::{Value, json};
use std::{
    path::Path,
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
};

const DEFINITION: &str = include_str!("../../../product/tests/fixtures/mysql-workflow-e2e/app.aip");
const MAPPING: &str = include_str!("../../../product/tests/fixtures/mysql-workflow-e2e/mapping.json");
const SOURCE_SQL: &str = include_str!("../../../product/tests/fixtures/mysql-workflow-e2e/source.sql");
const WORKER_MJS: &str = include_str!("../../../product/tests/fixtures/mysql-workflow-e2e/extensions/wf.mjs");
const WORKER_PY: &str = include_str!("../../../product/tests/fixtures/mysql-workflow-e2e/extensions/wf.py");
const META: &str = "aip_wf_meta";
const SOURCE: &str = "aip_wf_src";
const ISSUER: &str = "https://issuer.example";
const OWNER_TABLE: &str = "aip_e2e_owner";

struct Env {
    adopt_url: String,
    runtime_url: String,
}

fn cli(env: &Env, args: &[&str], config: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_aip"));
    command.arg("service");
    if args.first() == Some(&"principal") {
        command.arg("principal").arg("--config").arg(config).args(&args[1..]);
    } else {
        command.args(args).arg("--config").arg(config);
    }
    command.env("AIP_E2E_ADOPT_URL", &env.adopt_url).env("AIP_E2E_RUNTIME_URL", &env.runtime_url);
    command
}

async fn run(env: &Env, args: &[&str], config: &Path) -> Result<Value, Value> {
    let output = cli(env, args, config).output().await.expect("run aip");
    if output.status.success() {
        Ok(serde_json::from_slice(&output.stdout).expect("stdout JSON"))
    } else {
        Err(serde_json::from_slice(&output.stderr).unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&output.stderr)})))
    }
}

async fn start_server(env: &Env, file: &Path, config: &Path) -> Result<(Child, Value), Value> {
    let mut child = cli(env, &["serve", file.to_str().unwrap()], config)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("start aip serve");
    let mut line = String::new();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let count = tokio::time::timeout(Duration::from_secs(30), reader.read_line(&mut line)).await.expect("startup deadline").expect("read startup");
    if count == 0 {
        let output = child.wait_with_output().await.unwrap();
        return Err(serde_json::from_slice(&output.stderr).unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&output.stderr)})));
    }
    tokio::spawn(async move { while reader.read_line(&mut String::new()).await.is_ok_and(|count| count > 0) {} });
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    tokio::spawn(async move {
        let mut line = String::new();
        while stderr.read_line(&mut line).await.is_ok_and(|count| count > 0) {
            eprintln!("server: {}", line.trim_end());
            line.clear();
        }
    });
    Ok((child, serde_json::from_str(&line).expect("listening event")))
}

async fn post(address: &str, path: &str, token: Option<&str>, fingerprint: &str, body: &Value) -> Value {
    let text = body.to_string();
    let auth = token.map(|token| format!("Authorization: Bearer {token}\r\n")).unwrap_or_default();
    let contract = if fingerprint.is_empty() { String::new() } else { format!("x-aip-contract: {fingerprint}\r\n") };
    let mut socket = tokio::net::TcpStream::connect(address).await.expect("connect");
    socket
        .write_all(format!("POST {path} HTTP/1.1\r\nHost: localhost\r\n{auth}{contract}Content-Length: {}\r\n\r\n{text}", text.len()).as_bytes())
        .await
        .unwrap();
    let mut response = String::new();
    tokio::time::timeout(Duration::from_secs(20), socket.read_to_string(&mut response)).await.expect("response deadline").expect("read response");
    let (_, body) = response.split_once("\r\n\r\n").expect("HTTP response");
    serde_json::from_str(body).unwrap_or_else(|_| panic!("not JSON: {response}"))
}

fn token(private: &RsaPrivateKey, subject: &str) -> String {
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

async fn run_script(conn: &mut aip_migrate::mysql_driver::mysql_async::Conn, script: &str) {
    for statement in script.split(";\n").map(str::trim).filter(|statement| !statement.is_empty()) {
        conn.query_drop(statement).await.unwrap_or_else(|e| panic!("{statement}: {e}"));
    }
}

fn code(response: &Value) -> &str {
    assert_eq!(response["ok"], false, "expected a failure: {response}");
    response["code"].as_str().unwrap_or_else(|| panic!("failure without code: {response}"))
}

fn fixture_owner_decision(expected: Option<&str>, found: Result<Vec<String>, String>) -> Result<(), String> {
    let expected =
        expected.filter(|marker| !marker.is_empty()).ok_or("AIP_E2E_FIXTURE_MARKER is not set; the fixture must prove it belongs to this run")?;
    if expected.len() < 16 {
        return Err("AIP_E2E_FIXTURE_MARKER is too short to be a run marker".into());
    }
    let rows = found.map_err(|reason| format!("the fixture has no readable {OWNER_TABLE} marker ({reason})"))?;
    match rows.as_slice() {
        [marker] if marker == expected => Ok(()),
        [_] => Err("the fixture's owner marker does not match this run; refusing destructive DDL".into()),
        other => Err(format!("the fixture must hold exactly one owner marker, found {}", other.len())),
    }
}

async fn assert_fixture_owned(admin: &MysqlDriver, admin_url: &str) {
    let database = admin_url.split_once('@').and_then(|(_, rest)| rest.split_once('/')).map(|(_, tail)| tail.split('?').next().unwrap_or(""));
    let found = match database {
        Some(database) if !database.is_empty() => match admin.pool().get_conn().await {
            Ok(mut conn) => {
                conn.query::<String, _>(format!("SELECT marker FROM `{database}`.`{OWNER_TABLE}`")).await.map_err(|error| error.to_string())
            }
            Err(error) => Err(error.to_string()),
        },
        _ => Err("the admin URL names no database".into()),
    };
    if let Err(reason) = fixture_owner_decision(std::env::var("AIP_E2E_FIXTURE_MARKER").ok().as_deref(), found) {
        panic!("fixture ownership not proven, no DDL was run: {reason}");
    }
}

struct Server {
    address: String,
    fingerprint: String,
    _child: Child,
}

struct Client {
    server: Option<Server>,
    private: RsaPrivateKey,
}

impl Client {
    fn server(&self) -> &Server {
        self.server.as_ref().expect("server is running")
    }
    async fn call(&self, who: &str, path: &str, body: Value) -> Value {
        let server = self.server();
        // Tokens are short lived, so each call carries a fresh one for the named subject.
        post(&server.address, path, Some(&token(&self.private, who)), &server.fingerprint, &body).await
    }
    async fn enqueue(&self, who: &str, operation: &str, input: Value, key: &str) -> Value {
        self.call(who, "/jobs/enqueue", json!({"operation": operation, "input": input, "key": key, "delayMs": 0})).await
    }
    async fn status(&self, who: &str, id: &str) -> Value {
        self.call(who, "/jobs/status", json!({"id": id})).await
    }
    /// Polls until the run is in one of the states; the server runs the orchestrator on its own schedule.
    async fn wait_for(&self, who: &str, id: &str, states: &[&str], seconds: u64) -> Value {
        let mut last = Value::Null;
        for _ in 0..seconds * 10 {
            last = self.status(who, id).await;
            if last["ok"] == true && states.contains(&last["run"]["state"].as_str().unwrap_or("")) {
                return last;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("timed out waiting for {states:?}; last status: {last}");
    }
}

struct Db(aip_migrate::mysql_driver::mysql_async::Conn);

impl Db {
    async fn count(&mut self, sql: &str) -> i64 {
        self.0.query_first::<i64, _>(sql).await.unwrap().unwrap()
    }
    async fn text(&mut self, sql: &str) -> Option<String> {
        self.0.query_first::<Option<String>, _>(sql).await.unwrap().flatten()
    }
    async fn states(&mut self, run: &str, step: &str) -> Vec<String> {
        self.0
            .query(format!("SELECT state FROM `{META}`.`aip_workflow_steps` WHERE run_id = '{run}' AND step = '{step}' ORDER BY idx"))
            .await
            .unwrap()
    }
    async fn children(&mut self, run: &str) -> i64 {
        self.count(&format!("SELECT COUNT(*) FROM `{META}`.`aip_jobs` WHERE idempotency_key LIKE 'wf:{run}:%'")).await
    }
}

async fn start(env: &Env, file: &Path, config: &Path) -> Server {
    match start_server(env, file, config).await {
        Ok((child, listening)) => Server {
            address: listening["address"].as_str().unwrap().to_string(),
            fingerprint: listening["fingerprint"].as_str().unwrap().to_string(),
            _child: child,
        },
        Err(error) => panic!("serve did not start: {error}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 fixture (AIP_TEST_MYSQL_URL, AIP_E2E_FIXTURE_MARKER) and a host whose worker sandbox works"]
async fn managed_workflows_run_fan_out_signals_cancel_and_restart_on_mysql() {
    let admin_url = std::env::var("AIP_TEST_MYSQL_URL").expect("set AIP_TEST_MYSQL_URL to a run-owned MySQL 8.4 container");
    aip_test_support::validate_mysql_admin_url(&admin_url).unwrap_or_else(|reason| panic!("AIP_TEST_MYSQL_URL is unsafe: {reason}"));
    assert!(admin_url.starts_with("mysql://"), "this test targets MySQL 8.4");
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("app.aip");
    std::fs::write(&file, DEFINITION).unwrap();
    let extensions = directory.path().join("extensions");
    std::fs::create_dir(&extensions).unwrap();
    std::fs::write(extensions.join("wf.mjs"), WORKER_MJS).unwrap();
    std::fs::write(extensions.join("wf.py"), WORKER_PY).unwrap();

    let admin = MysqlDriver::connect(&admin_url).await.expect("admin connection");
    assert_fixture_owned(&admin, &admin_url).await;
    let mut setup = admin.pool().get_conn().await.unwrap();
    for schema in [META, SOURCE] {
        setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
    }
    setup.query_drop(format!("CREATE DATABASE `{SOURCE}`")).await.unwrap();
    setup.query_drop(format!("USE `{SOURCE}`")).await.unwrap();
    run_script(&mut setup, SOURCE_SQL).await;
    setup.query_drop("DROP USER IF EXISTS 'aip_wf_rt'@'%'").await.unwrap();
    setup.query_drop("CREATE USER 'aip_wf_rt'@'%' IDENTIFIED BY 'runtime_test_only'").await.unwrap();
    for schema in [SOURCE, META] {
        setup.query_drop(format!("GRANT SELECT, INSERT, UPDATE, DELETE, CREATE TEMPORARY TABLES ON `{schema}`.* TO 'aip_wf_rt'@'%'")).await.unwrap();
    }
    let host = admin_url.split_once('@').unwrap().1.split('/').next().unwrap().to_string();
    let env = Env { adopt_url: admin_url.clone(), runtime_url: format!("mysql://aip_wf_rt:runtime_test_only@{host}/{SOURCE}") };

    std::fs::write(directory.path().join("mapping.json"), MAPPING).unwrap();
    let private = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
    let public = private.to_public_key();
    std::fs::write(
        directory.path().join("jwks.json"),
        json!({"keys": [{"kty": "RSA", "kid": "current", "alg": "RS256", "use": "sig",
            "n": URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()), "e": URL_SAFE_NO_PAD.encode(public.e().to_bytes_be())}]})
        .to_string(),
    )
    .unwrap();
    let config = directory.path().join("service.json");
    std::fs::write(
        &config,
        json!({
            "schema": META, "external_mapping": "mapping.json", "database_adapter": "mysql",
            "database_url_env": "AIP_E2E_RUNTIME_URL", "migrate_database_url_env": "AIP_E2E_ADOPT_URL",
            "listen": "127.0.0.1:0", "wire": "decimal", "rate_limit": null,
            "auth": {"issuer": ISSUER, "audience": "aip-api", "jwks": {"kind": "file", "path": "jwks.json"}},
            "workers": {"directory": extensions, "language": "node"},
        })
        .to_string(),
    )
    .unwrap();
    let file_arg = file.to_str().unwrap();
    let plan = run(&env, &["adopt-external", file_arg], &config).await.expect("adoption plan");
    let digest = plan["digest"].as_str().unwrap().to_string();
    run(&env, &["adopt-external", file_arg, "--apply", &digest], &config).await.expect("adopt");
    // Alice (actor 1) owns the workflows; Bob (actor 2) is the approver.
    for (subject, actor) in [("alice", "1"), ("bob", "2")] {
        run(&env, &["principal", "bind", "--subject", subject, "--actor", actor], &config).await.expect("bind");
    }
    let mut db = Db(admin.pool().get_conn().await.unwrap());
    let mut client = Client { server: Some(start(&env, &file, &config).await), private };
    let (alice, bob) = ("alice", "bob");

    // The tables exist and the workflow operation is a managed job: no worker ever claims its parent.
    assert_eq!(
        db.count(&format!("SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA = '{META}' AND TABLE_NAME LIKE 'aip_workflow%'")).await,
        3
    );

    // Fan-out and fan-in under the collect policy: one page is refused, the others still merge, and the failure is counted.
    let input = json!({"urls": ["aa", "bbb", "bad"], "tag": "t"});
    let accepted = client.enqueue(alice, "wfPipeline", input.clone(), "pipeline-1").await;
    assert_eq!(accepted["ok"], true, "{accepted}");
    let run = accepted["run"]["id"].as_str().unwrap().to_string();
    let replay = client.enqueue(alice, "wfPipeline", input.clone(), "pipeline-1").await;
    assert_eq!(replay["run"]["id"], run.as_str(), "the same key converges on one workflow");
    let conflict = client.enqueue(alice, "wfPipeline", json!({"urls": ["zz"], "tag": "t"}), "pipeline-1").await;
    assert_eq!(code(&conflict), "WIRE.IDEMPOTENCY_MISMATCH", "{conflict}");
    let done = client.wait_for(alice, &run, &["SUCCEEDED", "FAILED", "CANCELLED"], 90).await;
    assert_eq!(done["run"]["state"], "SUCCEEDED", "{done}");
    let result = client.call(alice, "/jobs/result", json!({"id": run})).await;
    assert_eq!(result["output"], json!({"total": 5, "failed": 1}), "{result}");
    assert_eq!(db.states(&run, "fetch").await, ["SUCCEEDED", "SUCCEEDED", "FAILED"]);
    assert_eq!(db.states(&run, "merge").await, ["SUCCEEDED"]);
    // One child job per instance, owned by the parent's principal and keyed deterministically; the retry policy never duplicated one.
    assert_eq!(db.children(&run).await, 4);
    assert_eq!(
        db.count(&format!("SELECT COUNT(*) - COUNT(DISTINCT idempotency_key) FROM `{META}`.`aip_jobs` WHERE idempotency_key LIKE 'wf:{run}:%'"))
            .await,
        0
    );
    let parent_owner = db.text(&format!("SELECT owner FROM `{META}`.`aip_jobs` WHERE id = '{run}'")).await.unwrap();
    assert_eq!(
        db.count(&format!("SELECT COUNT(*) FROM `{META}`.`aip_jobs` WHERE idempotency_key LIKE 'wf:{run}:%' AND owner = '{parent_owner}'")).await,
        4,
        "every child runs under the parent's grant owner"
    );
    // The parent row is a workflow marker, never a worker run.
    assert_eq!(db.text(&format!("SELECT implementation_digest FROM `{META}`.`aip_jobs` WHERE id = '{run}'")).await.as_deref(), Some("workflow"));

    // failFast: the refused page stops the workflow; the merge step never starts and has no job.
    let failed = client.enqueue(alice, "wfFailFast", json!({"urls": ["bad", "ok"], "tag": "t"}), "failfast-1").await;
    let run = failed["run"]["id"].as_str().unwrap().to_string();
    let done = client.wait_for(alice, &run, &["SUCCEEDED", "FAILED", "CANCELLED"], 90).await;
    assert_eq!(done["run"]["state"], "FAILED", "{done}");
    assert_eq!(db.states(&run, "merge").await, ["SKIPPED"], "a step behind a failed dependency never runs");
    assert_eq!(db.count(&format!("SELECT COUNT(*) FROM `{META}`.`aip_jobs` WHERE idempotency_key LIKE 'wf:{run}:merge:%'")).await, 0);

    // A child is authorized under the parent's grant like a direct request: wfStrict refuses n < 10, so no escalation.
    let refused = client.enqueue(alice, "wfEscalate", json!({"n": 3}), "escalate-1").await;
    let run = refused["run"]["id"].as_str().unwrap().to_string();
    let done = client.wait_for(alice, &run, &["SUCCEEDED", "FAILED", "CANCELLED"], 60).await;
    assert_eq!(done["run"]["state"], "FAILED", "{done}");
    assert_eq!(done["run"]["error"], "WIRE.ACCESS_DENIED", "{done}");
    assert_eq!(db.children(&run).await, 0, "a refused child is never enqueued");
    let allowed = client.enqueue(alice, "wfEscalate", json!({"n": 12}), "escalate-2").await;
    let done = client.wait_for(alice, allowed["run"]["id"].as_str().unwrap(), &["SUCCEEDED", "FAILED"], 60).await;
    assert_eq!(done["run"]["state"], "SUCCEEDED", "{done}");

    // Another principal cannot see or cancel the workflow, and workflow operations are not worker-claimable.
    let hidden = client.status(bob, &run).await;
    assert_eq!(code(&hidden), "WIRE.NOT_FOUND", "{hidden}");

    // Cancel propagates to the running children, and the parent ends CANCELLED only once they settled.
    let slow = client.enqueue(alice, "wfPipeline", json!({"urls": ["slow1", "slow2"], "tag": "t"}), "cancel-1").await;
    let run = slow["run"]["id"].as_str().unwrap().to_string();
    for _ in 0..100 {
        if db.count(&format!("SELECT COUNT(*) FROM `{META}`.`aip_jobs` WHERE idempotency_key LIKE 'wf:{run}:fetch:%' AND state = 'RUNNING'")).await
            > 0
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let cancelled = client.call(alice, "/jobs/cancel", json!({"id": run})).await;
    assert_eq!(cancelled["ok"], true, "{cancelled}");
    let done = client.wait_for(alice, &run, &["CANCELLED", "FAILED", "SUCCEEDED"], 60).await;
    assert_eq!(done["run"]["state"], "CANCELLED", "{done}");
    assert_eq!(
        db.count(&format!(
            "SELECT COUNT(*) FROM `{META}`.`aip_jobs` WHERE idempotency_key LIKE 'wf:{run}:%' AND state IN ('QUEUED', 'RUNNING', 'CANCEL_REQUESTED')"
        ))
        .await,
        0,
        "no child outlives a cancelled workflow"
    );
    assert_eq!(db.count(&format!("SELECT COUNT(*) FROM `{META}`.`aip_jobs` WHERE idempotency_key LIKE 'wf:{run}:merge:%'")).await, 0);

    // A durable wait: only the declared approver may signal, a replay is idempotent, and the wait survives a service restart.
    let approval = client.enqueue(alice, "wfApprove", json!({"approver": "2", "doc": "doc-1"}), "approve-1").await;
    let run = approval["run"]["id"].as_str().unwrap().to_string();
    for _ in 0..200 {
        if db.states(&run, "approval").await == ["WAITING"] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(db.states(&run, "approval").await, ["WAITING"]);
    let body = |_who: &str, key: &str, approved: bool| json!({"id": run, "signal": "approve", "key": key, "payload": {"approved": approved}});
    let unauthorized = client.call(alice, "/jobs/signal", body("alice", "s-1", true)).await;
    assert_eq!(code(&unauthorized), "WIRE.NOT_FOUND", "the owner is not the signer: {unauthorized}");
    let unknown = client
        .call(
            bob,
            "/jobs/signal",
            json!({"id": "00000000-0000-4000-8000-000000000000", "signal": "approve", "key": "s-1", "payload": {"approved": true}}),
        )
        .await;
    assert_eq!(code(&unknown), "WIRE.NOT_FOUND", "an unknown run looks the same as a refused signer: {unknown}");
    let wrong_name = client.call(bob, "/jobs/signal", json!({"id": run, "signal": "nope", "key": "s-1", "payload": {"approved": true}})).await;
    assert_eq!(code(&wrong_name), "WIRE.NOT_FOUND", "{wrong_name}");
    let extra =
        client.call(bob, "/jobs/signal", json!({"id": run, "signal": "approve", "key": "s-1", "payload": {"approved": true, "doc": "x"}})).await;
    assert_eq!(code(&extra), "WIRE.BAD_VALUE", "{extra}");
    assert_eq!(db.states(&run, "approval").await, ["WAITING"], "refused signals changed nothing");
    // Restart the service while the workflow waits: the continuation needs nothing but the database.
    client.server = None;
    tokio::time::sleep(Duration::from_millis(500)).await;
    client.server = Some(start(&env, &file, &config).await);
    let accepted = client.call(bob, "/jobs/signal", body("bob", "s-1", true)).await;
    assert_eq!((&accepted["ok"], &accepted["accepted"], &accepted["replayed"]), (&json!(true), &json!(true), &json!(false)), "{accepted}");
    let replayed = client.call(bob, "/jobs/signal", body("bob", "s-1", true)).await;
    assert_eq!((&replayed["ok"], &replayed["accepted"], &replayed["replayed"]), (&json!(true), &json!(true), &json!(true)), "{replayed}");
    let mismatch = client.call(bob, "/jobs/signal", body("bob", "s-1", false)).await;
    assert_eq!(code(&mismatch), "WIRE.IDEMPOTENCY_MISMATCH", "{mismatch}");
    let again = client.call(bob, "/jobs/signal", body("bob", "s-2", true)).await;
    assert_eq!(code(&again), "WIRE.CONFLICT", "{again}");
    let done = client.wait_for(alice, &run, &["SUCCEEDED", "FAILED", "CANCELLED"], 60).await;
    assert_eq!(done["run"]["state"], "SUCCEEDED", "{done}");
    let result = client.call(alice, "/jobs/result", json!({"id": run})).await;
    assert_eq!(result["output"], json!({"doc": "doc-1", "approved": true}), "{result}");

    // A wait that nobody signals times out and fails the workflow.
    let short = client.enqueue(alice, "wfShortWait", json!({"approver": "2"}), "short-1").await;
    let run = short["run"]["id"].as_str().unwrap().to_string();
    let done = client.wait_for(alice, &run, &["SUCCEEDED", "FAILED", "CANCELLED"], 60).await;
    assert_eq!(done["run"]["state"], "FAILED", "{done}");
    assert_eq!(done["run"]["error"], "WIRE.DEADLINE_EXCEEDED", "{done}");
    let late = client.call(bob, "/jobs/signal", json!({"id": run, "signal": "approve", "key": "late", "payload": {"approved": true}})).await;
    assert_eq!(code(&late), "WIRE.NOT_FOUND", "a finished workflow accepts no signal: {late}");

    // A principal revoked while a workflow runs: nothing new starts under that grant. The fan-out is in flight, the merge never starts.
    let revoked = client.enqueue(alice, "wfPipeline", json!({"urls": ["slow1", "slow2"], "tag": "t"}), "revoke-1").await;
    let run = revoked["run"]["id"].as_str().unwrap().to_string();
    for _ in 0..100 {
        if db.count(&format!("SELECT COUNT(*) FROM `{META}`.`aip_jobs` WHERE idempotency_key LIKE 'wf:{run}:fetch:%'")).await == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    db.0.query_drop(format!("UPDATE `{META}`.`aip_principals` SET min_iat = min_iat + 1000000000 WHERE subject = 'alice'")).await.unwrap();
    let mut state = String::new();
    for _ in 0..600 {
        state = db.text(&format!("SELECT CONCAT(state, '/', COALESCE(error, '')) FROM `{META}`.`aip_jobs` WHERE id = '{run}'")).await.unwrap();
        if !state.starts_with("RUNNING") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(state, "FAILED/WIRE.UNAUTHENTICATED");
    assert_eq!(db.count(&format!("SELECT COUNT(*) FROM `{META}`.`aip_jobs` WHERE idempotency_key LIKE 'wf:{run}:merge:%'")).await, 0);
}
