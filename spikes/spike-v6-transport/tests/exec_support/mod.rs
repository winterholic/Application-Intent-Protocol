//! Shared harness for the EXEC suites: one schema, principals `a1`..`aN` (token `aN` is actor N), a managed server on the
//! caller's worker launch configuration, and small HTTP helpers.
#![allow(dead_code)]
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, Server, ServerOptions, WorkerLang},
};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

pub struct SchemaCleanup(pub String);
impl Drop for SchemaCleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        let cleanup = std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                    let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                }
            });
        });
        let _ = cleanup.join();
    }
}

pub struct TempDir(pub PathBuf);
impl TempDir {
    pub fn new(label: &str) -> Self {
        let path = std::env::temp_dir().canonicalize().unwrap().join(format!("aip-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Live processes whose command line mentions `needle` (a path unique to this run).
pub fn processes_mentioning(needle: &str) -> Vec<String> {
    let out = std::process::Command::new("pgrep").arg("-fl").arg(needle).output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect()
}

pub async fn no_process_mentions(needle: &str) -> Vec<String> {
    let mut left = processes_mentioning(needle);
    for _ in 0..40 {
        if left.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        left = processes_mentioning(needle);
    }
    left
}

pub struct Auth {
    schema: String,
    iat: i64,
}
impl Authenticator for Auth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let actor = token.strip_prefix('a').and_then(|id| id.parse().ok()).ok_or(AuthError::BadSignature)?;
            let grant = DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id: actor, issued_at: self.iat, min_iat: 0 };
            self.verify_durable(&grant).await?;
            Session::new_durable(grant, self.iat + 600)
        })
    }
    fn verify_durable<'a>(
        &'a self,
        g: &'a DurablePrincipal,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.map_err(|_| AuthError::Unavailable)?;
            let row = db
                .query_opt(
                    &format!("SELECT enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 AND actor_id=$3", self.schema),
                    &[&g.issuer, &g.subject, &g.actor_id],
                )
                .await
                .map_err(|_| AuthError::Unavailable)?;
            if row.is_some_and(|r| r.get::<_, bool>(0) && r.get::<_, i64>(1) == g.min_iat) {
                Ok(())
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}

pub async fn post(addr: std::net::SocketAddr, token: &str, path: &str, fp: &str, body: Value) -> Value {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer {token}\r\nx-aip-contract: {fp}\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    serde_json::from_str(String::from_utf8(out).unwrap().split_once("\r\n\r\n").unwrap().1).unwrap()
}

pub async fn settle(addr: std::net::SocketAddr, token: &str, fp: &str, id: &str) -> Value {
    for _ in 0..1200 {
        let status = post(addr, token, "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

pub struct Env {
    pub schema: String,
    pub facts: Value,
    pub fp: String,
    pub auth: Arc<Auth>,
    pub db: spike_v2_read::OwnedConnection,
    _cleanup: SchemaCleanup,
}

impl Env {
    /// `setup_sql` may use `{schema}`. Principals `a1`..`a<actors>` are created for actors 1..=actors.
    pub async fn new(prefix: &str, fixture: &str, setup_sql: &str, actors: i64) -> Self {
        let schema = format!("aip_{prefix}_{}", std::process::id());
        sqlgen::try_set_schema(&schema).unwrap();
        let cleanup = SchemaCleanup(schema.clone());
        let facts = load_str(fixture, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
        aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
        let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        db.batch_execute(&setup_sql.replace("{schema}", &schema)).await.unwrap();
        for id in 1..=actors {
            db.execute(&format!("INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test',$1,$2)"), &[&format!("a{id}"), &id])
                .await
                .unwrap();
        }
        let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
        let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber).to_string();
        Self { auth: Arc::new(Auth { schema: schema.clone(), iat }), schema, facts, fp, db, _cleanup: cleanup }
    }

    pub async fn start(&self, lang: WorkerLang, dir: PathBuf, write: bool, infrastructure: Infrastructure) -> Server {
        self.start_via(lang, dir, write, infrastructure, aip_test_support::test_database_url!().into()).await
    }

    /// Same as `start` with an explicit database URL, for a fault proxy between the server and PostgreSQL.
    pub async fn start_via(&self, lang: WorkerLang, dir: PathBuf, write: bool, infrastructure: Infrastructure, db_url: String) -> Server {
        self.start_full(lang, dir, write, false, infrastructure, db_url).await
    }

    /// `uploads` enables client `/files/put` (jobs may always write the buckets they declare).
    pub async fn start_full(
        &self,
        lang: WorkerLang,
        dir: PathBuf,
        write: bool,
        uploads: bool,
        infrastructure: Infrastructure,
        db_url: String,
    ) -> Server {
        listen_with_infrastructure(
            self.facts.clone(),
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().unwrap(),
            db_url,
            Some(ReadExtensions { lang, dir }),
            ServerOptions::default(),
            write,
            self.auth.clone(),
            Some(DeploymentFence::new(self.schema.clone(), spike_v1_fixture::digest(&self.facts)).unwrap()),
            None,
            uploads,
            infrastructure,
        )
        .await
        .unwrap()
    }

    pub async fn enqueue(&self, addr: std::net::SocketAddr, token: &str, operation: &str, input: Value, key: &str) -> String {
        let queued = post(addr, token, "/jobs/enqueue", &self.fp, json!({"operation":operation,"input":input,"key":key,"delayMs":0})).await;
        queued["run"]["id"].as_str().unwrap_or_else(|| panic!("enqueue: {queued}")).to_string()
    }

    pub async fn run(&self, addr: std::net::SocketAddr, token: &str, operation: &str, input: Value, key: &str) -> (String, Value) {
        let id = self.enqueue(addr, token, operation, input, key).await;
        let status = settle(addr, token, &self.fp, &id).await;
        (id, status)
    }

    pub async fn output(&self, addr: std::net::SocketAddr, token: &str, id: &str) -> Value {
        post(addr, token, "/jobs/result", &self.fp, json!({"id":id})).await["output"].clone()
    }
}
