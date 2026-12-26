//! Shared fixture harness for the durable job suites that use `fixtures/nested-recovery.aip`.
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

pub static SCHEMA_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct SchemaCleanup(String);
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

pub struct Auth {
    pub schema: String,
    iat: i64,
}
impl Authenticator for Auth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let grant = DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id: 1, issued_at: self.iat, min_iat: 0 };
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

pub async fn post(addr: std::net::SocketAddr, path: &str, fp: &str, body: Value) -> Value {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer owner\r\nx-aip-contract: {fp}\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(8), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    serde_json::from_str(String::from_utf8(out).unwrap().split_once("\r\n\r\n").unwrap().1).unwrap()
}

fn extension_dir() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/nested-recovery"))
}

pub struct Harness {
    pub schema: String,
    pub facts: Value,
    pub fp: String,
    pub digest: String,
    pub auth: Arc<Auth>,
    pub db: spike_v2_read::OwnedConnection,
    _cleanup: SchemaCleanup,
}

impl Harness {
    pub async fn new() -> Self {
        let schema = format!("aip_nested_{}", std::process::id());
        sqlgen::try_set_schema(&schema).unwrap();
        let cleanup = SchemaCleanup(schema.clone());
        let facts = load_str(include_str!("../fixtures/nested-recovery.aip"), Form::A).unwrap().execution;
        aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
        let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        db.batch_execute(&format!(
            "INSERT INTO {schema}.aip_actors VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1)"
        ))
        .await
        .unwrap();
        let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
        let digest = spike_v1_fixture::digest(&facts);
        let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
        Self { auth: Arc::new(Auth { schema: schema.clone(), iat }), schema, facts, fp, digest, db, _cleanup: cleanup }
    }

    pub async fn start(&self, lang: WorkerLang, db_url: String, infrastructure: Infrastructure) -> Server {
        self.try_start(lang, db_url, infrastructure).await.unwrap()
    }

    pub async fn try_start(&self, lang: WorkerLang, db_url: String, infrastructure: Infrastructure) -> std::io::Result<Server> {
        listen_with_infrastructure(
            self.facts.clone(),
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().unwrap(),
            db_url,
            Some(ReadExtensions { lang, dir: extension_dir() }),
            ServerOptions::default(),
            false,
            self.auth.clone(),
            Some(DeploymentFence::new(self.schema.clone(), self.digest.clone()).unwrap()),
            None,
            false,
            infrastructure,
        )
        .await
    }

    pub async fn enqueue(&self, server: &Server, operation: &str, input: Value, key: &str) -> String {
        let queued = post(server.address, "/jobs/enqueue", &self.fp, json!({"operation":operation,"input":input,"key":key,"delayMs":0})).await;
        queued["run"]["id"].as_str().unwrap_or_else(|| panic!("enqueue: {queued}")).to_string()
    }

    pub async fn settled(&self, server: &Server, id: &str, seconds: u64) -> Value {
        for _ in 0..seconds * 20 {
            let status = post(server.address, "/jobs/status", &self.fp, json!({"id":id})).await;
            if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("job {id} did not settle");
    }

    /// Event payloads in publish order. Stored idempotency keys are digests, so the fixture payloads carry the meaning.
    pub async fn events(&self) -> Vec<Value> {
        let s = &self.schema;
        self.db
            .query(&format!("SELECT payload FROM {s}.aip_events WHERE stream='notifications' ORDER BY cursor"), &[])
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.get(0))
            .collect()
    }

    /// (effect_key, state, result) of the nested child's own journal row. The child's inner effects live under a `/` prefix.
    pub async fn child_journal(&self, id: &str) -> Vec<(String, String, Option<Value>)> {
        let s = &self.schema;
        self.db
            .query(&format!("SELECT effect_key,state,result FROM {s}.aip_effects WHERE run_id=$1::text::uuid AND effect_key LIKE 'jobs%' AND effect_key NOT LIKE '%/%' ORDER BY effect_key"), &[&id])
            .await
            .unwrap()
            .into_iter()
            .map(|row| (row.get(0), row.get(1), row.get(2)))
            .collect()
    }

    pub async fn all_journal(&self, id: &str) -> Vec<(String, String)> {
        let s = &self.schema;
        self.db
            .query(&format!("SELECT effect_key,state FROM {s}.aip_effects WHERE run_id=$1::text::uuid ORDER BY effect_key"), &[&id])
            .await
            .unwrap()
            .into_iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect()
    }
}
