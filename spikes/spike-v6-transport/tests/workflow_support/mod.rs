//! Shared fixture harness for the workflow suites (`fixtures/workflow.aip`). Four principals: owner (actor 1), approver (2),
//! outsider (3) and other (4); the bearer token is the subject.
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
            let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.map_err(|_| AuthError::Unavailable)?;
            let row = db
                .query_opt(&format!("SELECT actor_id,min_iat FROM {}.aip_principals WHERE issuer='test' AND subject=$1", self.schema), &[&token])
                .await
                .map_err(|_| AuthError::Unavailable)?
                .ok_or(AuthError::BadSignature)?;
            let grant =
                DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id: row.get(0), issued_at: self.iat, min_iat: row.get(1) };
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
    post_as(addr, path, fp, "owner", body).await
}

pub async fn post_as(addr: std::net::SocketAddr, path: &str, fp: &str, token: &str, body: Value) -> Value {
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
    tokio::time::timeout(Duration::from_secs(8), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    serde_json::from_str(String::from_utf8(out).unwrap().split_once("\r\n\r\n").unwrap().1).unwrap()
}

fn extension_dir() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/workflow"))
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
        Self::new_with_source(include_str!("../fixtures/workflow.aip")).await
    }

    pub async fn new_with_source(source: &str) -> Self {
        let schema = format!("aip_wf_{}", std::process::id());
        sqlgen::try_set_schema(&schema).unwrap();
        let cleanup = SchemaCleanup(schema.clone());
        let facts = load_str(source, Form::A).unwrap().execution;
        aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
        let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        db.batch_execute(&format!(
            "INSERT INTO {schema}.aip_actors VALUES(1),(2),(3),(4); \
             INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1),('test','approver',2),('test','outsider',3),('test','other',4)"
        ))
        .await
        .unwrap();
        let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
        let digest = spike_v1_fixture::digest(&facts);
        let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
        Self { auth: Arc::new(Auth { schema: schema.clone(), iat }), schema, facts, fp, digest, db, _cleanup: cleanup }
    }

    pub async fn start(&self, lang: WorkerLang, db_url: String, infrastructure: Infrastructure) -> Server {
        self.start_with(self.facts.clone(), lang, db_url, infrastructure).await
    }

    /// The definition `a_wait_survives_restart_and_a_changed_contract_holds_it` redeploys with (one more output field).
    pub fn facts_with_extra_output(&self) -> Value {
        let mut changed = self.facts.clone();
        changed["operations"]["wfApprove"]["output"] = json!([["doc", "Text", [1, 50]], ["approved", "Bool", null], ["extra", "Bool", null]]);
        changed
    }

    /// A service built from another definition over the same schema and deployment fence: a redeploy whose contract changed.
    pub async fn start_with(&self, facts: Value, lang: WorkerLang, db_url: String, infrastructure: Infrastructure) -> Server {
        listen_with_infrastructure(
            facts,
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
        .unwrap()
    }

    pub async fn enqueue(&self, server: &Server, operation: &str, input: Value, key: &str) -> String {
        self.enqueue_as(server, "owner", operation, input, key).await
    }

    pub async fn enqueue_as(&self, server: &Server, token: &str, operation: &str, input: Value, key: &str) -> String {
        let queued =
            post_as(server.address, "/jobs/enqueue", &self.fp, token, json!({"operation":operation,"input":input,"key":key,"delayMs":0})).await;
        queued["run"]["id"].as_str().unwrap_or_else(|| panic!("enqueue: {queued}")).to_string()
    }

    pub async fn signal(&self, server: &Server, token: &str, id: &str, signal: &str, key: &str, payload: Value) -> Value {
        post_as(server.address, "/jobs/signal", &self.fp, token, json!({"id":id,"signal":signal,"key":key,"payload":payload})).await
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

    /// The output the owner reads once the workflow succeeded.
    pub async fn result(&self, server: &Server, id: &str) -> Value {
        post(server.address, "/jobs/result", &self.fp, json!({"id":id})).await
    }

    /// (step, idx, state, error) of one workflow, in declared-then-index order.
    pub async fn steps(&self, id: &str) -> Vec<(String, i32, String, Option<String>)> {
        let s = &self.schema;
        self.db
            .query(&format!("SELECT step,idx,state,error FROM {s}.aip_workflow_steps WHERE run_id=$1::text::uuid ORDER BY step,idx"), &[&id])
            .await
            .unwrap()
            .into_iter()
            .map(|row| (row.get(0), row.get(1), row.get(2), row.get(3)))
            .collect()
    }

    pub async fn step_state(&self, id: &str, step: &str) -> Option<String> {
        self.steps(id).await.into_iter().find(|row| row.0 == step && row.1 == 0).map(|row| row.2)
    }

    pub async fn wait_for_step(&self, id: &str, step: &str, state: &str, seconds: u64) {
        for _ in 0..seconds * 20 {
            if self.step_state(id, step).await.as_deref() == Some(state) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("step {step} of {id} never reached {state}: {:?}", self.steps(id).await);
    }

    /// Child jobs of one workflow: (operation, idempotency key, state, error, attempt).
    pub async fn children(&self, id: &str) -> Vec<(String, String, String, Option<String>, i32)> {
        let s = &self.schema;
        self.db
            .query(
                &format!(
                    "SELECT operation,idempotency_key,state,error,attempt FROM {s}.aip_jobs WHERE idempotency_key LIKE $1 ORDER BY idempotency_key"
                ),
                &[&format!("wf:{id}:%")],
            )
            .await
            .unwrap()
            .into_iter()
            .map(|row| (row.get(0), row.get(1), row.get(2), row.get(3), row.get(4)))
            .collect()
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
}
