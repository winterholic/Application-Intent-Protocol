//! OPS-09 resilience of the managed worker and database path, bounded for CI (about a minute): a pool-size sweep, overload past the
//! worker limiter, a killed worker process, loss of one of two instances sharing a schema, and bounded memory growth.
//! Each phase prints one `OPS09_RESILIENCE {...}` line with p50/p95/p99 and throughput of this machine; the assertions are
//! structural (no hang, no lost or duplicated job, no worker or connection left behind, recovery after each fault).
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::{Infrastructure, ResourceLimits},
    pool::PoolOptions,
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

struct Harness {
    schema: String,
    facts: Value,
    fp: String,
    auth: Arc<Auth>,
    db: spike_v2_read::OwnedConnection,
}

impl Harness {
    async fn start(&self, infrastructure: Infrastructure) -> Server {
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
}

fn summary(label: &str, extra: Value, mut latencies: Vec<f64>, elapsed: f64) {
    latencies.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!(
        "OPS09_RESILIENCE {}",
        json!({"phase":label,"requests":latencies.len(),"elapsed_s":elapsed,"throughput_per_s":latencies.len() as f64 / elapsed,
            "p50_ms":percentile(&latencies,0.50),"p95_ms":percentile(&latencies,0.95),"p99_ms":percentile(&latencies,0.99),"detail":extra})
    );
}

/// `clients` concurrent lanes each send `each` database-only requests (an event read takes one pooled connection).
async fn event_reads(addr: std::net::SocketAddr, fp: &str, clients: usize, each: usize) -> (Vec<f64>, usize, f64) {
    let started = Instant::now();
    let mut lanes = Vec::new();
    for _ in 0..clients {
        let fp = fp.to_owned();
        lanes.push(tokio::spawn(async move {
            let (mut latencies, mut failed) = (Vec::new(), 0usize);
            for _ in 0..each {
                let t = Instant::now();
                let reply = post(addr, "owner", "/events/read", &fp, json!({"stream":"notifications","after":"0","limit":5})).await;
                if reply["ok"] == true {
                    latencies.push(t.elapsed().as_secs_f64() * 1000.0);
                } else {
                    failed += 1;
                }
            }
            (latencies, failed)
        }));
    }
    let (mut latencies, mut failed) = (Vec::new(), 0);
    for lane in lanes {
        let (l, f) = lane.await.unwrap();
        latencies.extend(l);
        failed += f;
    }
    (latencies, failed, started.elapsed().as_secs_f64())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_managed_path_survives_pool_pressure_overload_a_killed_worker_and_a_lost_instance() {
    let schema = format!("aip_ops09r_{}", std::process::id());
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
    let h = Harness {
        fp: spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber),
        facts,
        auth: Arc::new(Auth { schema: schema.clone(), iat }),
        schema: schema.clone(),
        db,
    };
    let pool = |max_size| PoolOptions { max_size, acquire_timeout: Duration::from_secs(10), idle_timeout: Duration::from_secs(60) };

    // 1. Pool-size sweep: more clients than connections never deadlocks or fails; a bigger pool does not make it slower by a wide margin.
    let mut throughput = Vec::new();
    for max_size in [1usize, 4, 16] {
        let server = h.start(Infrastructure { db_pool: pool(max_size), ..Default::default() }).await;
        let (latencies, failed, elapsed) = event_reads(server.address, &h.fp, 8, 60).await;
        assert_eq!(failed, 0, "pool of {max_size}: every request completes");
        assert_eq!(latencies.len(), 480);
        let connections: i64 = h
            .db
            .query_one("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND pid<>pg_backend_pid() AND state='active' AND query LIKE '%aip_events%'", &[])
            .await
            .unwrap()
            .get(0);
        assert!(connections <= max_size as i64 + 1, "no more concurrent statements than pool slots: {connections} > {max_size}");
        throughput.push(latencies.len() as f64 / elapsed);
        summary("pool-sweep", json!({"max_size":max_size,"clients":8}), latencies, elapsed);
        server.shutdown().await.unwrap();
    }
    assert!(throughput[2] > throughput[0] * 0.5, "a larger pool is not slower than a pool of one by more than 2x: {throughput:?}");

    // 2. Overload past the worker limiter: excess requests are refused fast with the retryable code, none hangs, the service recovers.
    let limited = ResourceLimits { workers: 2, per_principal_workers: 2, ..ResourceLimits::default() };
    let server = h.start(Infrastructure { resource_limits: limited, db_pool: pool(16), ..Default::default() }).await;
    let started = Instant::now();
    let mut burst = Vec::new();
    for _ in 0..24 {
        let (addr, fp) = (server.address, h.fp.clone());
        burst.push(tokio::spawn(async move {
            let t = Instant::now();
            let reply = post(addr, "owner", "/operation", &fp, json!({"operation":"length","input":{"text":"abc"}})).await;
            (reply["ok"] == true, reply["code"].as_str().unwrap_or_default().to_owned(), t.elapsed().as_secs_f64() * 1000.0)
        }));
    }
    let mut outcomes = Vec::new();
    for task in burst {
        outcomes.push(task.await.unwrap());
    }
    let admitted = outcomes.iter().filter(|o| o.0).count();
    let busy = outcomes.iter().filter(|o| o.1 == "WIRE.WORKER_BUSY").count();
    assert_eq!(admitted + busy, 24, "only success or WORKER_BUSY: {outcomes:?}");
    assert!(admitted >= 2 && busy >= 1, "the limiter admitted work and refused the excess: {admitted} admitted, {busy} busy");
    assert!(outcomes.iter().all(|o| o.2 < 8000.0), "nothing hung: {outcomes:?}");
    summary(
        "overload",
        json!({"workers":2,"sent":24,"admitted":admitted,"worker_busy":busy}),
        outcomes.iter().map(|o| o.2).collect(),
        started.elapsed().as_secs_f64(),
    );
    assert_eq!(
        post(server.address, "owner", "/operation", &h.fp, json!({"operation":"length","input":{"text":"abc"}})).await["ok"],
        true,
        "recovers after the burst"
    );
    server.shutdown().await.unwrap();

    // 3. A worker process killed mid-job: the run reaches a terminal state, later jobs still run, no process is left behind.
    let server = h.start(Infrastructure { db_pool: pool(16), ..Default::default() }).await;
    let started = Instant::now();
    let slow = post(server.address, "owner", "/jobs/enqueue", &h.fp, json!({"operation":"slow","input":{},"key":"crash-me","delayMs":0})).await;
    let slow_id = slow["run"]["id"].as_str().unwrap().to_owned();
    for _ in 0..100 {
        if child_processes() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(child_processes() > 0, "the job started a worker process");
    Command::new("pkill").args(["-9", "-P", &std::process::id().to_string()]).status().expect("pkill");
    let state = {
        let mut last = Value::Null;
        for _ in 0..400 {
            last = post(server.address, "owner", "/jobs/status", &h.fp, json!({"id":slow_id})).await;
            if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&last["run"]["state"].as_str().unwrap_or("")) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        last
    };
    let terminal = state["run"]["state"].as_str().unwrap_or("");
    assert!(["SUCCEEDED", "FAILED", "CANCELLED"].contains(&terminal), "a killed worker never leaves a run active forever: {state}");
    let attempts = state["run"]["attempt"].as_i64().unwrap_or(0);
    assert!(terminal != "SUCCEEDED" || attempts >= 2, "the kill was observed: a run that succeeded did so on a later attempt: {state}");
    let next = post(
        server.address,
        "owner",
        "/jobs/enqueue",
        &h.fp,
        json!({"operation":"count","input":{"text":"after crash"},"key":"after-crash","delayMs":0}),
    )
    .await;
    assert_eq!(settle(server.address, "owner", &h.fp, next["run"]["id"].as_str().unwrap()).await["run"]["state"], "SUCCEEDED");
    summary(
        "worker-kill",
        json!({"terminal_state":terminal,"attempts":attempts}),
        vec![started.elapsed().as_secs_f64() * 1000.0],
        started.elapsed().as_secs_f64(),
    );
    server.shutdown().await.unwrap();

    // 4. Two instances share the queue; losing one mid-run neither loses nor repeats a job.
    let (a, b) = (
        h.start(Infrastructure { db_pool: pool(8), ..Default::default() }).await,
        h.start(Infrastructure { db_pool: pool(8), ..Default::default() }).await,
    );
    let a_address = a.address;
    let mut a = Some(a);
    let started = Instant::now();
    let mut ids = Vec::new();
    for i in 0..30 {
        let addr = if i % 2 == 0 && a.is_some() { a_address } else { b.address };
        let reply = post(
            addr,
            "owner",
            "/jobs/enqueue",
            &h.fp,
            json!({"operation":"count","input":{"text":format!("job {i}")},"key":format!("pair-{i}"),"delayMs":0}),
        )
        .await;
        assert_eq!(reply["ok"], true, "{reply}");
        ids.push(reply["run"]["id"].as_str().unwrap().to_owned());
        if i == 14 {
            a.take().unwrap().shutdown().await.unwrap();
        }
    }
    let mut finished = Vec::new();
    for id in &ids {
        let state = settle(b.address, "owner", &h.fp, id).await;
        assert_eq!(state["run"]["state"], "SUCCEEDED", "{state}");
        finished.push(state["run"]["attempt"].as_i64().unwrap_or(-1));
    }
    // At-least-once: a run that was executing on the lost instance is taken over after its lease and finishes on attempt 2. Nothing else is repeated.
    let retried = finished.iter().filter(|attempt| **attempt == 2).count();
    assert!(
        finished.iter().all(|attempt| (1..=2).contains(attempt)) && retried <= 4,
        "only runs in flight on the lost instance are retried: {finished:?}"
    );
    let rows: i64 =
        h.db.query_one(&format!("SELECT count(*) FROM {}.aip_jobs WHERE idempotency_key LIKE 'pair-%'", h.schema), &[]).await.unwrap().get(0);
    assert_eq!(rows, 30, "no duplicate rows");
    summary(
        "instance-loss",
        json!({"jobs":30,"instances":2,"lost_instance_after":15,"taken_over":retried}),
        vec![started.elapsed().as_secs_f64() * 1000.0],
        started.elapsed().as_secs_f64(),
    );

    // 5. Memory: after a warm-up, a long run of requests grows the process by a small bounded amount.
    let _ = event_reads(b.address, &h.fp, 4, 100).await;
    let warm = rss_kib();
    let (latencies, failed, elapsed) = event_reads(b.address, &h.fp, 4, 500).await;
    let end = rss_kib();
    assert_eq!(failed, 0);
    let growth_kib = end.saturating_sub(warm);
    summary("memory", json!({"rss_kib_warm":warm,"rss_kib_end":end,"growth_kib":growth_kib}), latencies, elapsed);
    assert!(growth_kib < 64 * 1024, "2000 requests after warm-up grew the process by {growth_kib} KiB");
    b.shutdown().await.unwrap();

    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(child_processes(), 0, "worker processes left behind");
    let unsettled: i64 =
        h.db.query_one(&format!("SELECT count(*) FROM {}.aip_jobs WHERE state NOT IN ('SUCCEEDED','FAILED','CANCELLED')", h.schema), &[])
            .await
            .unwrap()
            .get(0);
    assert_eq!(unsettled, 0, "jobs left unsettled");
}
