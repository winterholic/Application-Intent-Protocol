//! FINAL-15: the per-principal retained-job cap counts the jobs that still hold a result (active, or finished less than a result TTL ago),
//! not the tombstones the collector keeps for 30 days afterwards only to remember idempotency keys. Counting tombstones capped a principal
//! at about 10,000 / 31 = 322 jobs a day in steady state. The cap is also an operator setting (`limits.jobs_retained`).
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::{Infrastructure, ResourceLimits},
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, Server, ServerOptions, WorkerLang},
};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

// The generated SQL schema name is process-wide state, so the two tests take turns.
static SCHEMA_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

struct Auth {
    schema: String,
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

async fn post(addr: std::net::SocketAddr, path: &str, token: &str, fp: &str, body: Value) -> Value {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    stream
        .write_all(
            format!("POST {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer {token}\r\nx-aip-contract: {fp}\r\ncontent-length: {}\r\n\r\n{body}", body.len())
                .as_bytes(),
        )
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(8), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    serde_json::from_str(String::from_utf8(out).unwrap().split_once("\r\n\r\n").unwrap().1).unwrap()
}

/// The owner key the server derives for a principal (issuer, subject, actor).
fn owner_of(subject: &str) -> String {
    spike_v1_fixture::digest(&json!(["test", subject, 1, 0]))
}

struct Rig {
    schema: String,
    facts: Value,
    fp: String,
    auth: Arc<Auth>,
    db: spike_v2_read::OwnedConnection,
    _cleanup: SchemaCleanup,
    _turn: tokio::sync::MutexGuard<'static, ()>,
}

impl Rig {
    async fn new() -> Self {
        let turn = SCHEMA_LOCK.lock().await;
        let schema = format!("aip_job_retention_{}", std::process::id());
        sqlgen::try_set_schema(&schema).unwrap();
        let cleanup = SchemaCleanup(schema.clone());
        let source = r#"
actor principal
operation job count {
  input { text: Text }
  output { length: Int }
  allow actor != null
  effect none
  deadline 10s
  implementation "jobs.count"
}"#;
        let facts = load_str(source, Form::A).unwrap().execution;
        aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
        let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        db.batch_execute(&format!(
            "INSERT INTO {schema}.aip_actors VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','alice',1),('test','bob',1)"
        ))
        .await
        .unwrap();
        let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
        let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
        Self { auth: Arc::new(Auth { schema: schema.clone(), iat }), schema, facts, fp, db, _cleanup: cleanup, _turn: turn }
    }

    async fn start(&self, retained: Option<usize>) -> Server {
        let mut infrastructure = Infrastructure::default();
        if let Some(retained) = retained {
            infrastructure.resource_limits = ResourceLimits { jobs_retained: retained, ..ResourceLimits::default() };
        }
        listen_with_infrastructure(
            self.facts.clone(),
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().unwrap(),
            aip_test_support::test_database_url!().into(),
            Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/jobs").into() }),
            ServerOptions::default(),
            false,
            self.auth.clone(),
            Some(DeploymentFence::new(self.schema.clone(), spike_v1_fixture::digest(&self.facts)).unwrap()),
            None,
            false,
            infrastructure,
        )
        .await
        .unwrap()
    }

    /// `n` finished jobs of `owner`. `live`: the result is still retained (expires in a day); otherwise the result expired two days ago and
    /// only the tombstone is left, with its payload already cleared, as the collector leaves it.
    async fn finished(&self, owner: &str, n: i64, live: bool) {
        let schema = &self.schema;
        self.db
            .execute(
                &format!(
                    "INSERT INTO {schema}.aip_jobs(id,owner,actor_id,grant_data,operation,contract_digest,deployment_digest,implementation_digest,input,input_digest,\
                     idempotency_key,state,max_attempts,timeout_ms,run_deadline,output,result_ttl_ms,initial_delay_ms,result_expires_at) \
                     SELECT gen_random_uuid(),$1,1,'{{}}','count','c','d','i','{{}}','x',$1||'-'||g::text,'SUCCEEDED',3,10000,clock_timestamp(),NULL,86400000,0,\
                     clock_timestamp()+CASE WHEN $2::boolean THEN interval '1 day' ELSE -interval '2 days' END FROM generate_series(1,$3::bigint) g"
                ),
                &[&owner, &live, &n],
            )
            .await
            .unwrap();
    }

    async fn enqueue(&self, server: &Server, subject: &str, key: &str) -> Value {
        post(server.address, "/jobs/enqueue", subject, &self.fp, json!({"operation":"count","input":{"text":"x"},"key":key,"delayMs":0})).await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn expired_tombstones_do_not_count_against_the_retained_cap() {
    let rig = Rig::new().await;
    // A month of finished jobs whose results are long gone: 10,000 tombstones. They are not retained results and hold no payload.
    rig.finished(&owner_of("alice"), 10_000, false).await;
    let server = rig.start(None).await;
    let reply = rig.enqueue(&server, "alice", "after-a-month").await;
    assert_eq!(reply["ok"], true, "a principal whose old jobs all finished and expired can still enqueue: {reply}");
    server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn jobs_that_still_hold_a_result_are_capped_and_the_cap_is_an_operator_setting() {
    let rig = Rig::new().await;
    rig.finished(&owner_of("alice"), 60, true).await;
    // Default cap (10,000) is nowhere near; a cap of 60 is reached by the 60 retained results.
    let strict = rig.start(Some(60)).await;
    let refused = rig.enqueue(&strict, "alice", "over").await;
    assert_eq!((refused["ok"].clone(), refused["code"].clone()), (json!(false), json!("WIRE.QUOTA_EXCEEDED")), "{refused}");
    // The cap is per principal, and a replay of an accepted key is not new retention.
    assert_eq!(rig.enqueue(&strict, "bob", "bob-1").await["ok"], true);
    strict.shutdown().await.unwrap();
    let roomy = rig.start(Some(61)).await;
    assert_eq!(rig.enqueue(&roomy, "alice", "fits").await["ok"], true, "one more result fits under a cap of 61");
    assert_eq!(rig.enqueue(&roomy, "alice", "fits").await["ok"], true, "replay of an accepted key");
    assert_eq!(rig.enqueue(&roomy, "alice", "one-too-many").await["code"], "WIRE.QUOTA_EXCEEDED");
    roomy.shutdown().await.unwrap();
}
