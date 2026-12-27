//! FINAL-06: a stopping server drains instead of aborting. In-flight requests finish, running jobs finish inside a bounded grace,
//! streams close in a way a client can reconnect from, and what is still running at the end is recoverable: a job past the grace is
//! aborted with its lease still held, and another instance takes it over without repeating its journaled effect.
//! No test here claims exactly-once for an external effect.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, Server, ServerOptions, WorkerLang},
};
use std::{
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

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

struct Harness {
    schema: String,
    facts: Value,
    fp: String,
    auth: Arc<Auth>,
    db: spike_v2_read::OwnedConnection,
    _cleanup: SchemaCleanup,
}

impl Harness {
    async fn new() -> Self {
        let schema = format!("aip_shutdown_{}", std::process::id());
        sqlgen::try_set_schema(&schema).unwrap();
        let cleanup = SchemaCleanup(schema.clone());
        let facts = load_str(include_str!("fixtures/shutdown.aip"), Form::A).unwrap().execution;
        aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
        let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        db.batch_execute(&format!(
            "INSERT INTO {schema}.aip_actors VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1)"
        ))
        .await
        .unwrap();
        let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
        let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
        Self { auth: Arc::new(Auth { schema: schema.clone(), iat }), schema, facts, fp, db, _cleanup: cleanup }
    }

    async fn start(&self, infrastructure: Infrastructure) -> Server {
        listen_with_infrastructure(
            self.facts.clone(),
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().unwrap(),
            aip_test_support::test_database_url!().into(),
            Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/shutdown").into() }),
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

    async fn job(&self, id: &str) -> Value {
        let row = self
            .db
            .query_one(&format!("SELECT state,attempt,lease_owner IS NOT NULL FROM {}.aip_jobs WHERE id=$1::text::uuid", self.schema), &[&id])
            .await
            .unwrap();
        json!({"state":row.get::<_, String>(0),"attempt":row.get::<_, i32>(1),"leased":row.get::<_, bool>(2)})
    }

    async fn effect_events(&self, n: i64) -> i64 {
        self.db
            .query_one(
                &format!("SELECT count(*) FROM {}.aip_events WHERE stream='notifications' AND payload->>'effect'=$1", self.schema),
                &[&n.to_string()],
            )
            .await
            .unwrap()
            .get(0)
    }
}

async fn raw(addr: std::net::SocketAddr, request: String) -> std::io::Result<String> {
    let mut stream = TcpStream::connect(addr).await?;
    stream.write_all(request.as_bytes()).await?;
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut out)).await.map_err(|_| std::io::Error::other("timeout"))??;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

async fn post(addr: std::net::SocketAddr, path: &str, fp: &str, body: Value) -> std::io::Result<Value> {
    let body = body.to_string();
    let reply = raw(
        addr,
        format!(
            "POST {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer owner\r\nx-aip-contract: {fp}\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
    .await?;
    let (_, json) = reply.split_once("\r\n\r\n").ok_or_else(|| std::io::Error::other(format!("no reply: {reply:?}")))?;
    serde_json::from_str(json).map_err(|e| std::io::Error::other(format!("{e}: {json:?}")))
}

fn child_processes() -> usize {
    let output = Command::new("pgrep").args(["-P", &std::process::id().to_string()]).output().expect("pgrep");
    String::from_utf8_lossy(&output.stdout).lines().filter(|line| !line.trim().is_empty()).count()
}

async fn running(h: &Harness, id: &str) {
    for _ in 0..200 {
        if h.job(id).await["state"] == "RUNNING" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job {id} never started");
}

async fn enqueue(h: &Harness, server: &Server, n: i64, hold_ms: i64, delay_ms: i64) -> String {
    let queued = post(
        server.address,
        "/jobs/enqueue",
        &h.fp,
        json!({"operation":"holdJob","input":{"n":n,"holdMs":hold_ms},"key":format!("shutdown-{n}"),"delayMs":delay_ms}),
    )
    .await
    .unwrap();
    queued["run"]["id"].as_str().unwrap_or_else(|| panic!("enqueue: {queued}")).to_owned()
}

/// Repro of the audited defect: a stop used to abort an in-flight request and give the client a closed connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_in_flight_request_finishes_during_shutdown() {
    let _lock = SCHEMA_LOCK.lock().await;
    let h = Harness::new().await;
    let server = h.start(Infrastructure::default()).await;
    let addr = server.address;
    let fp = h.fp.clone();
    let request = tokio::spawn(async move { post(addr, "/operation", &fp, json!({"operation":"nap","input":{"ms":1500}})).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    let stopped = Instant::now();
    server.shutdown().await.unwrap();
    let waited = stopped.elapsed();
    let reply = request.await.unwrap().expect("the in-flight request got an answer, not a closed connection");
    assert_eq!(reply["ok"], true, "the request completed: {reply}");
    assert!(waited >= Duration::from_millis(700), "shutdown waited for the request instead of aborting it: {waited:?}");
    assert!(waited < Duration::from_secs(5), "and did not wait longer than the request needed: {waited:?}");
    assert!(TcpStream::connect(addr).await.is_err(), "the listener is closed once the server has stopped");
    assert_eq!(child_processes(), 0, "no worker process outlives the server");
}

/// Repro: a running job used to be abandoned mid-run on every stop; now it finishes inside the grace.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_job_finishes_inside_the_grace() {
    let _lock = SCHEMA_LOCK.lock().await;
    let h = Harness::new().await;
    let server = h.start(Infrastructure::default()).await;
    let id = enqueue(&h, &server, 1, 2000, 0).await;
    running(&h, &id).await;
    server.shutdown().await.unwrap();
    let job = h.job(&id).await;
    assert_eq!(job["state"], "SUCCEEDED", "the job settled before the server stopped: {job}");
    assert_eq!(job["attempt"], 1);
    assert_eq!(h.effect_events(1).await, 1, "the journaled effect happened once");
    assert_eq!(child_processes(), 0);
}

/// While it drains the server answers `/ready` with 503 `draining` (it stays live), refuses new connections, and does not claim a job
/// that becomes due after the stop began.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_draining_server_is_not_ready_accepts_nothing_and_claims_nothing() {
    let _lock = SCHEMA_LOCK.lock().await;
    let h = Harness::new().await;
    let server = h.start(Infrastructure::default()).await;
    let addr = server.address;
    // Healthy: ready.
    let before = raw(addr, "GET /ready HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n".into()).await.unwrap();
    assert!(before.starts_with("HTTP/1.1 200"), "{before}");
    // A job that is due only after the stop has begun.
    let id = enqueue(&h, &server, 2, 100, 1800).await;
    // A request in flight keeps the drain open; two connections are open but have not finished their request line.
    let fp = h.fp.clone();
    let nap = tokio::spawn(async move { post(addr, "/operation", &fp, json!({"operation":"nap","input":{"ms":2500}})).await });
    let mut partial_ready = TcpStream::connect(addr).await.unwrap();
    partial_ready.write_all(b"GET /ready HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n").await.unwrap();
    let mut partial_health = TcpStream::connect(addr).await.unwrap();
    partial_health.write_all(b"GET /health HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n").await.unwrap();
    // An idle connection that never sends a byte.
    let mut idle = TcpStream::connect(addr).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let stop = tokio::spawn(server.shutdown());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        matches!(tokio::time::timeout(Duration::from_secs(2), TcpStream::connect(addr)).await, Ok(Err(_))),
        "a draining server accepts no new connection"
    );
    // The idle connection was closed at once instead of holding the stop.
    let mut byte = [0u8; 1];
    assert_eq!(tokio::time::timeout(Duration::from_secs(2), idle.read(&mut byte)).await.expect("closed promptly").unwrap_or(0), 0);
    // The started requests are answered: not-ready for the probe, live for the liveness check.
    partial_ready.write_all(b"\r\n").await.unwrap();
    partial_health.write_all(b"\r\n").await.unwrap();
    let (mut ready, mut health) = (String::new(), String::new());
    partial_ready.read_to_string(&mut ready).await.unwrap();
    partial_health.read_to_string(&mut health).await.unwrap();
    assert!(ready.starts_with("HTTP/1.1 503") && ready.contains(r#""status":"draining""#), "{ready}");
    assert!(health.starts_with("HTTP/1.1 200") && health.contains("live"), "{health}");
    assert_eq!(nap.await.unwrap().expect("in-flight request answered")["ok"], true);
    stop.await.unwrap().unwrap();
    // The job became due while the drain was open (1.8 s) and still sits untouched: no claim, no attempt.
    let job = h.job(&id).await;
    assert_eq!(job["state"], "QUEUED", "a draining server claims nothing new: {job}");
    assert_eq!(job["attempt"], 0);
    // Another instance picks it up.
    let other = h.start(Infrastructure::default()).await;
    for _ in 0..100 {
        if h.job(&id).await["state"] == "SUCCEEDED" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(h.job(&id).await["state"], "SUCCEEDED");
    other.shutdown().await.unwrap();
}

/// A job still running when the grace ends is aborted with its lease held (no worker process left behind); once the lease has expired a
/// second instance takes it over, the run finishes on attempt 2, and the journaled effect happened once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_job_past_the_grace_is_aborted_and_taken_over_without_repeating_its_effect() {
    let _lock = SCHEMA_LOCK.lock().await;
    let h = Harness::new().await;
    let a = h.start(Infrastructure { shutdown_grace: Duration::from_millis(600), ..Infrastructure::default() }).await;
    let id = enqueue(&h, &a, 3, 20_000, 0).await;
    running(&h, &id).await;
    // The effect is journaled before the hold.
    for _ in 0..100 {
        if h.effect_events(3).await == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let stopped = Instant::now();
    a.shutdown().await.unwrap();
    let waited = stopped.elapsed();
    assert!(waited >= Duration::from_millis(500) && waited < Duration::from_secs(5), "bounded by the grace, not by the job: {waited:?}");
    let aborted = h.job(&id).await;
    assert_eq!(aborted["state"], "RUNNING", "the run is left for a takeover, not failed: {aborted}");
    assert_eq!(aborted["leased"], true);
    // Dropping the run kills the worker's process group at once; the kernel may still list the child until it is reaped.
    for _ in 0..40 {
        if child_processes() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(child_processes(), 0, "the aborted run's worker process is gone");
    // The lease would expire by itself after its 30 s; the test advances it.
    h.db.batch_execute(&format!("UPDATE {}.aip_jobs SET lease_until=clock_timestamp() WHERE id='{id}'::uuid", h.schema)).await.unwrap();
    let b = h.start(Infrastructure::default()).await;
    let mut taken = Value::Null;
    for _ in 0..200 {
        taken = h.job(&id).await;
        if taken["state"] == "SUCCEEDED" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(taken["state"], "SUCCEEDED", "{taken}");
    assert_eq!(taken["attempt"], 2, "the takeover is a new attempt of the same run: {taken}");
    assert_eq!(h.effect_events(3).await, 1, "the journaled effect was not repeated by the takeover");
    b.shutdown().await.unwrap();
}

/// A subscriber on an event stream gets a close it can tell from a failure, immediately, and the stop does not wait for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_sent_event_stream_is_closed_for_reconnect_on_shutdown() {
    let _lock = SCHEMA_LOCK.lock().await;
    let h = Harness::new().await;
    let server = h.start(Infrastructure::default()).await;
    let addr = server.address;
    let body = json!({"stream":"notifications","after":"0","contractFingerprint":h.fp}).to_string();
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(
            format!(
                "POST /events/subscribe HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer owner\r\naccept: text/event-stream\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut seen = Vec::new();
    let mut buffer = [0u8; 4096];
    // Wait for the response head so the stream is established.
    for _ in 0..40 {
        let n = tokio::time::timeout(Duration::from_millis(250), stream.read(&mut buffer)).await.ok().and_then(Result::ok).unwrap_or(0);
        seen.extend_from_slice(&buffer[..n]);
        if String::from_utf8_lossy(&seen).contains("\r\n\r\n") {
            break;
        }
    }
    assert!(String::from_utf8_lossy(&seen).starts_with("HTTP/1.1 200"), "{}", String::from_utf8_lossy(&seen));
    let stopped = Instant::now();
    server.shutdown().await.unwrap();
    assert!(stopped.elapsed() < Duration::from_secs(3), "the open stream did not hold the stop: {:?}", stopped.elapsed());
    let mut rest = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), stream.read_to_end(&mut rest)).await.unwrap().unwrap();
    let text = String::from_utf8_lossy(&rest);
    assert!(text.contains(": close: server shutdown"), "the client is told to reconnect: {text:?}");
}
