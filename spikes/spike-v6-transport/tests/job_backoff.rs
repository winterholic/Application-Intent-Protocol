//! D-7 end to end with real Node and Python Workers: a service-configured backoff decides the wait between attempts of a real job, in
//! place of the fixed one-second start, and the run's deadline always covers the next attempt.
use aip_execution::job_backoff::{BackoffPolicy, Jitter};
use serde_json::{Value, json};
use spike_v1_fixture::{Form, load_str};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::triggers::JobPolicy;
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{DeploymentFence, ReadExtensions, ServerOptions, WorkerLang, listen_with_infrastructure},
};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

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
            if row.is_some_and(|r| r.get::<_, bool>(0) && r.get::<_, i64>(1) == g.min_iat) { Ok(()) } else { Err(AuthError::BadSignature) }
        })
    }
}

async fn post(addr: std::net::SocketAddr, path: &str, fp: &str, body: Value) -> Value {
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

async fn settle(addr: std::net::SocketAddr, fp: &str, id: &str) -> Value {
    for _ in 0..400 {
        let status = post(addr, "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_configured_backoff_sets_the_wait_between_real_worker_attempts() {
    let schema = format!("aip_job_backoff_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/job-retry.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let fast = BackoffPolicy::new(100, 200, 2, Jitter::None).unwrap();
    let slow = BackoffPolicy::new(5_000, 10_000, 2, Jitter::Full).unwrap();
    // `flaky` succeeds on its third attempt: the default curve would take 1 s + 2 s of waiting before it. `exhausted` keeps asking for
    // a retry: a slow curve with full jitter.
    let policies: std::collections::HashMap<String, JobPolicy> = [
        ("flaky".to_string(), JobPolicy { max_attempts: 4, retry_uncaught: false }),
        ("exhausted".to_string(), JobPolicy { max_attempts: 2, retry_uncaught: false }),
    ]
    .into();
    let backoffs: std::collections::HashMap<String, BackoffPolicy> = [("flaky".to_string(), fast), ("exhausted".to_string(), slow)].into();
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let server = listen_with_infrastructure(
            facts.clone(),
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().unwrap(),
            aip_test_support::test_database_url!().into(),
            Some(ReadExtensions { lang, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/job-retry").into() }),
            ServerOptions::default(),
            false,
            auth.clone(),
            Some(DeploymentFence::new(schema.clone(), digest.clone()).unwrap()),
            None,
            false,
            Infrastructure { job_policies: policies.clone(), job_backoffs: backoffs.clone(), ..Default::default() },
        )
        .await
        .unwrap();
        let addr = server.address;
        let label = format!("{lang:?}").to_lowercase();

        // The fast curve: two waits of 100 ms and 200 ms instead of 1 s and 2 s.
        let started = std::time::Instant::now();
        let queued = post(addr, "/jobs/enqueue", &fp, json!({"operation":"flaky","input":{},"key":format!("flaky-{label}"),"delayMs":0})).await;
        let flaky_id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("flaky enqueue: {queued}")).to_string();
        let flaky = settle(addr, &fp, &flaky_id).await;
        assert_eq!(flaky["run"]["state"], "SUCCEEDED", "{lang:?}: {flaky}");
        assert_eq!(flaky["run"]["attempt"], 3, "{lang:?}: {flaky}");
        let worker_start_allowance = Duration::from_millis(2_900);
        assert!(
            started.elapsed() < worker_start_allowance,
            "{lang:?}: three attempts took {:?}; the default curve alone would need 3 s of waiting",
            started.elapsed()
        );

        // The slow curve with full jitter: the first wait is a draw between 0 and 5 s, and the next attempt always fits its deadline.
        let queued =
            post(addr, "/jobs/enqueue", &fp, json!({"operation":"exhausted","input":{},"key":format!("exhausted-{label}"),"delayMs":0})).await;
        let slow_id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("exhausted enqueue: {queued}")).to_string();
        let mut observed = None;
        for _ in 0..200 {
            let row = db
                .query_one(
                    &format!(
                        "SELECT state, attempt, (extract(epoch FROM next_run_at - clock_timestamp())*1000)::bigint, \
                                (extract(epoch FROM run_deadline - next_run_at)*1000)::bigint, timeout_ms FROM {schema}.aip_jobs WHERE id=$1::text::uuid"
                    ),
                    &[&slow_id],
                )
                .await
                .unwrap();
            if row.get::<_, String>(0) == "QUEUED" && row.get::<_, i32>(1) >= 1 {
                observed = Some((row.get::<_, i64>(2), row.get::<_, i64>(3), row.get::<_, i64>(4)));
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let (wait_ms, room_ms, timeout_ms) = observed.unwrap_or_else(|| panic!("{lang:?}: the first attempt never asked for a retry"));
        assert!(wait_ms <= 5_000, "{lang:?}: a full-jitter wait never exceeds the curve's 5 s: {wait_ms} ms");
        assert!(
            room_ms >= timeout_ms,
            "{lang:?}: the run deadline leaves the next attempt its whole timeout ({room_ms} ms room, {timeout_ms} ms timeout)"
        );
        server.shutdown().await.unwrap();
    }
}
