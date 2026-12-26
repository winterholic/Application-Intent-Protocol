//! OPS-09: bounded mixed managed-worker and database soak, started by hand (`-- --ignored --nocapture`). Lanes of durable Node-worker jobs
//! (a pure job and a nested files+events report job) run together with status polling, file and event reads, while a fault
//! terminates every idle database backend once. It prints p50/p95/p99, throughput, RSS and connection samples and asserts only
//! structural facts: the service recovers, no request fails after the recovery window, no worker process or database
//! connection is left behind. Duration and lanes are capped so the run cannot saturate a shared machine; numbers are
//! measurements of one machine, not a service-level claim.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    server::{listen_with_managed, DeploymentFence, ReadExtensions, ServerOptions, WorkerLang},
};
use std::{
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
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
            if row.is_some_and(|r| r.get::<_, bool>(0) && r.get::<_, i64>(1) == g.min_iat) {
                Ok(())
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}

async fn post(addr: std::net::SocketAddr, token: &str, path: &str, fp: &str, body: Value) -> Value {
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

async fn settle(addr: std::net::SocketAddr, token: &str, fp: &str, id: &str) -> Value {
    for _ in 0..300 {
        let status = post(addr, token, "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

fn env_number(name: &str, default: u64, max: u64) -> u64 {
    std::env::var(name).ok().and_then(|value| value.parse().ok()).unwrap_or(default).clamp(1, max)
}

fn rss_kib() -> u64 {
    let output = Command::new("ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output().expect("ps");
    String::from_utf8_lossy(&output.stdout).trim().parse().unwrap_or(0)
}

fn child_processes() -> usize {
    let output = Command::new("pgrep").args(["-P", &std::process::id().to_string()]).output().expect("pgrep");
    String::from_utf8_lossy(&output.stdout).lines().filter(|line| !line.trim().is_empty()).count()
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    sorted[((sorted.len() as f64 * p).ceil() as usize).clamp(1, sorted.len()) - 1]
}

#[derive(Default)]
struct Samples {
    /// (operation, window, latency ms, ok)
    rows: Vec<(&'static str, &'static str, f64, bool)>,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "bounded measurement run; start by hand with AIP_SOAK_SECONDS (default 60, max 300) and AIP_SOAK_LANES (default 4, max 8)"]
async fn mixed_worker_and_database_soak_recovers_from_a_backend_fault_without_leaks() {
    let seconds = env_number("AIP_SOAK_SECONDS", 60, 300);
    let lanes = env_number("AIP_SOAK_LANES", 4, 8) as usize;
    let schema = format!("aip_soak_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/jobs.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.aip_actors VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let server = listen_with_managed(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        aip_test_support::test_database_url!().into(),
        Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/jobs").into() }),
        ServerOptions::default(),
        false,
        Arc::new(Auth { schema: schema.clone(), iat }),
        Some(DeploymentFence::new(schema.clone(), spike_v1_fixture::digest(&facts)).unwrap()),
        None,
        false,
    )
    .await
    .unwrap();
    let addr = server.address;
    let started = Instant::now();
    let total = Duration::from_secs(seconds);
    let fault_at = total.mul_f64(0.4);
    let recovered_after = fault_at + Duration::from_secs(5);
    let samples = Arc::new(Mutex::new(Samples::default()));
    let rss_start = rss_kib();

    let mut tasks = Vec::new();
    for lane in 0..lanes {
        let (fp, samples) = (fp.clone(), samples.clone());
        tasks.push(tokio::spawn(async move {
            let mut cycle = 0u64;
            while started.elapsed() < total {
                cycle += 1;
                // A request already holding a connection when the fault hits fails with the retryable DB_UNAVAILABLE, so the window opens a little early.
                let window = if started.elapsed() < fault_at.saturating_sub(Duration::from_secs(1)) {
                    "before"
                } else if started.elapsed() < recovered_after {
                    "fault"
                } else {
                    "after"
                };
                let (operation, input) =
                    if cycle.is_multiple_of(5) { ("report", json!({"text":"soak report"})) } else { ("count", json!({"text":"가😀A soak"})) };
                let t = Instant::now();
                let queued = post(
                    addr,
                    "owner",
                    "/jobs/enqueue",
                    &fp,
                    json!({"operation":operation,"input":input,"key":format!("soak-{lane}-{cycle}"),"delayMs":0}),
                )
                .await;
                let mut ok = queued["ok"] == true;
                let mut detail = if ok { Value::Null } else { queued.clone() };
                if ok {
                    let id = queued["run"]["id"].as_str().unwrap_or_default().to_owned();
                    let status = settle(addr, "owner", &fp, &id).await;
                    ok = status["run"]["state"] == "SUCCEEDED";
                    if !ok {
                        detail = status.clone();
                    }
                    if ok && operation == "report" {
                        let result = post(addr, "owner", "/jobs/result", &fp, json!({"id":id})).await;
                        let file = result["output"]["file"].clone();
                        // The per-principal file quota (100 files) would otherwise end the run: the job's own output is removed after the read.
                        ok = post(addr, "owner", "/files/get", &fp, json!({"id":file})).await["ok"] == true
                            && post(addr, "owner", "/files/delete", &fp, json!({"id":file})).await["ok"] == true
                            && post(addr, "owner", "/events/read", &fp, json!({"stream":"notifications","after":"0","limit":10})).await["ok"] == true;
                    }
                }
                if !ok {
                    eprintln!("OPS09_FAILURE {operation} {window} {detail}");
                }
                samples.lock().unwrap().rows.push((operation, window, t.elapsed().as_secs_f64() * 1000.0, ok));
            }
        }));
    }

    // One fault: every idle backend of the test database is terminated once.
    tokio::time::sleep(fault_at).await;
    let rss_mid = rss_kib();
    let terminated: i64 = db
        .query_one("SELECT count(*) FROM (SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname=current_database() AND pid<>pg_backend_pid() AND state='idle') t", &[])
        .await
        .unwrap()
        .get(0);
    for task in tasks {
        task.await.unwrap();
    }
    let elapsed = started.elapsed().as_secs_f64();
    let rss_end = rss_kib();

    // Quiesce, then count what is left behind.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let workers_left = child_processes();
    let connections: i64 =
        db.query_one("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND pid<>pg_backend_pid()", &[]).await.unwrap().get(0);
    let unsettled: i64 = db
        .query_one(&format!("SELECT count(*) FROM {schema}.aip_jobs WHERE state NOT IN ('SUCCEEDED','FAILED','CANCELLED')"), &[])
        .await
        .unwrap()
        .get(0);
    server.shutdown().await.unwrap();

    let rows = samples.lock().unwrap().rows.clone();
    let mut summary = Vec::new();
    for window in ["before", "fault", "after"] {
        for operation in ["count", "report"] {
            let mut ok: Vec<f64> = rows.iter().filter(|r| r.0 == operation && r.1 == window && r.3).map(|r| r.2).collect();
            ok.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let failed = rows.iter().filter(|r| r.0 == operation && r.1 == window && !r.3).count();
            summary.push(json!({"window":window,"operation":operation,"ok":ok.len(),"failed":failed,
                "p50_ms":percentile(&ok,0.50),"p95_ms":percentile(&ok,0.95),"p99_ms":percentile(&ok,0.99)}));
        }
    }
    let completed = rows.iter().filter(|r| r.3).count();
    println!(
        "OPS09_SOAK {}",
        json!({"seconds":seconds,"lanes":lanes,"elapsed_s":elapsed,"completed":completed,"failed":rows.len()-completed,
            "throughput_per_s":completed as f64 / elapsed,"terminated_idle_backends":terminated,
            "rss_kib":{"start":rss_start,"mid":rss_mid,"end":rss_end},"workers_left":workers_left,"db_connections_left":connections,
            "unsettled_jobs":unsettled,"windows":summary})
    );

    assert!(completed > lanes, "the workload made progress: {completed}");
    let failures_after: Vec<_> = rows.iter().filter(|r| r.1 == "after" && !r.3).collect();
    assert!(failures_after.is_empty(), "no request fails after the recovery window: {failures_after:?}");
    let failures_before: Vec<_> = rows.iter().filter(|r| r.1 == "before" && !r.3).collect();
    assert!(failures_before.is_empty(), "no request fails before the fault window: {failures_before:?}");
    assert!(rows.iter().any(|r| r.1 == "after" && r.3), "work continued after the fault");
    let failed_total = rows.len() - completed;
    assert!(failed_total * 20 <= rows.len(), "failures during the fault stay within 5%: {failed_total}/{}", rows.len());
    assert_eq!(workers_left, 0, "worker processes left behind");
    assert_eq!(unsettled, 0, "jobs left unsettled");
    assert!(connections <= 40, "connections stay within the pool bound: {connections}");
    assert!(rss_end < rss_start.max(1) * 4 + 200_000, "memory grew without bound: {rss_start} -> {rss_end} KiB");
}
