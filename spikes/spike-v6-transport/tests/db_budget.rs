//! FINAL-07: a slow database must not push a request past its time budget. The server talks to PostgreSQL through a proxy that delays
//! every server-to-client chunk, so each round trip costs `delay`. Every route is then timed from connect to the last byte: the whole
//! request, including the pooled checkout, tenant context, SQL, worker call, commit and the connection reset, ends within
//! REQUEST_TIMEOUT (plus scheduling slack), whatever mix of steps the delay lands on. A request that ends in a typed error code is
//! fine; one that is still running past its budget is the defect. Afterwards the pool serves again once the delay is gone.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect_owned_with_url, id_wire::IdWire, sqlgen};
use spike_v5_sdk::contract_fingerprint_with_all_extensions;
use spike_v6_transport::server::{
    listen_with_prototype_launch, ReadExtensions, Server, ServerOptions, WorkerIsolation, WorkerLang, WorkerLaunchConfig,
};
use std::{
    fs,
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
};

/// Forwards bytes both ways; every chunk from the database waits `delay_ms` first, so each round trip is that much slower.
async fn relay(client: TcpStream, delay_ms: Arc<AtomicU64>, down: Arc<AtomicBool>) {
    let (host, port) = aip_test_support::endpoint(aip_test_support::test_database_url!()).unwrap();
    let Ok(database) = TcpStream::connect((host.as_str(), port)).await else { return };
    let (mut client_in, mut client_out) = client.into_split();
    let (mut db_in, mut db_out) = database.into_split();
    let upstream = async {
        let mut buffer = [0u8; 16 * 1024];
        loop {
            let n = client_in.read(&mut buffer).await?;
            if n == 0 {
                return Ok::<(), std::io::Error>(());
            }
            db_out.write_all(&buffer[..n]).await?;
        }
    };
    let downstream = async {
        let mut buffer = [0u8; 16 * 1024];
        loop {
            let n = db_in.read(&mut buffer).await?;
            if n == 0 {
                return Ok::<(), std::io::Error>(());
            }
            let delay = delay_ms.load(Ordering::SeqCst);
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            client_out.write_all(&buffer[..n]).await?;
        }
    };
    // A severed database drops every open connection at once, like a failover or a network cut.
    let severed = async {
        while !down.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::select! { _ = upstream => {}, _ = downstream => {}, _ = severed => {} }
}

async fn http(address: SocketAddr, request: String) -> (Value, Duration) {
    let started = Instant::now();
    let mut socket = TcpStream::connect(address).await.unwrap();
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    // Far past any budget: the assertion is on the measured time, so a hang is a failure, not a test hang.
    let read = tokio::time::timeout(Duration::from_secs(30), socket.read_to_end(&mut bytes)).await;
    let elapsed = started.elapsed();
    if read.is_err() {
        return (json!({"ok":false,"code":"TEST.HUNG"}), elapsed);
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let body = text.split_once("\r\n\r\n").map_or("", |(_, body)| body);
    (serde_json::from_str(body).unwrap_or_else(|_| json!({"ok":false,"code":"TEST.NO_BODY"})), elapsed)
}

async fn post(address: SocketAddr, token: &str, fp: &str, path: &str, body: Value) -> (Value, Duration) {
    let body = body.to_string();
    http(
        address,
        format!(
            "POST {path} HTTP/1.1\r\nhost: {address}\r\nauthorization: Bearer {token}\r\nx-aip-contract: {fp}\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
    .await
}

const EXTENSION: &str = "export async function run(input,ctx){const r=await ctx.data.apply('Event','mark',[input.id]);return {id:r.changed[0]??r.unchanged[0],count:1};}\n";

struct Rig {
    server: Server,
    token: String,
    fp: String,
}

async fn start(path: &std::path::Path, proxy: SocketAddr, facts: &Value) -> Rig {
    let launch = WorkerLaunchConfig { isolation: WorkerIsolation::None, ..Default::default() };
    let server = listen_with_prototype_launch(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        aip_test_support::database_url_via_proxy(proxy.port()),
        Some(ReadExtensions { lang: WorkerLang::Node, dir: path.to_owned() }),
        ServerOptions::default(),
        true,
        launch,
    )
    .await
    .unwrap();
    let token = server.keys.issue(1, 600);
    Rig { server, token, fp: contract_fingerprint_with_all_extensions(facts, IdWire::SafeNumber) }
}

/// `mark` only moves unchecked events forward, so each /apply targets an event no earlier round touched.
static NEXT_EVENT: AtomicU64 = AtomicU64::new(100);

async fn routes(rig: &Rig, round: &str) -> Vec<(String, Value, Duration)> {
    let (a, t, f) = (rig.server.address, rig.token.as_str(), rig.fp.as_str());
    let mut out = Vec::new();
    let mut record = |name: &str, reply: (Value, Duration)| out.push((name.to_owned(), reply.0, reply.1));
    record("read", post(a, t, f, "/read", json!({"query":{"read":"Event","select":["id","checked"]}})).await);
    let target = NEXT_EVENT.fetch_add(1, Ordering::SeqCst);
    record(
        "apply",
        post(a, t, f, "/apply", json!({"key":format!("apply-{round}"),"request":{"apply":"Event.mark","target":{"ids":[target]}}})).await,
    );
    let ext_target = NEXT_EVENT.fetch_add(1, Ordering::SeqCst);
    record(
        "write-extension",
        post(a, t, f, "/apply", json!({"key":format!("ext-{round}"),"request":{"extension":"Event.run","input":{"id":ext_target}}})).await,
    );
    record(
        "status",
        post(a, t, f, "/status", json!({"key":format!("ext-{round}"),"request":{"extension":"Event.run","input":{"id":ext_target}}})).await,
    );
    record("ready", http(a, "GET /ready HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n".to_owned()).await);
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_or_severed_database_never_pushes_a_request_past_its_budget_and_the_pool_recovers() {
    let unique = format!("{}_{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let path = std::env::temp_dir().join(format!("aip-db-budget-{unique}"));
    fs::create_dir(&path).unwrap();
    fs::write(path.join("write.mjs"), EXTENSION).unwrap();
    let facts = load_str(include_str!("fixtures/write-extension.aip"), Form::A).unwrap().execution;
    let schema = format!("aip_db_budget_{unique}");
    sqlgen::set_schema(&schema);
    let db = connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let ddl = sqlgen::create_ddl(&facts).unwrap();
    db.batch_execute(&ddl[0]).await.expect("fresh schema ownership");
    for statement in &ddl[1..] {
        db.batch_execute(statement).await.unwrap();
    }
    db.batch_execute(&spike_v6_transport::idempotency_ddl()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1);INSERT INTO {schema}.event(id,member_id,checked) VALUES(11,1,false),(12,1,false),(13,1,false);\
         INSERT INTO {schema}.event(id,member_id,checked) SELECT g,1,false FROM generate_series(100,399) g"
    ))
    .await
    .unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = listener.local_addr().unwrap();
    let delay = Arc::new(AtomicU64::new(0));
    let relays = delay.clone();
    let down = Arc::new(AtomicBool::new(false));
    let severed = down.clone();
    let proxy_task = tokio::spawn(async move {
        let mut peers = JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (socket, _) = accepted.unwrap();
                    if !severed.load(Ordering::SeqCst) { peers.spawn(relay(socket, relays.clone(), severed.clone())); }
                }
                _ = peers.join_next(), if !peers.is_empty() => {}
            }
        }
    });

    let budget = spike_v6_transport::server::REQUEST_TIMEOUT;
    // Scheduling slack only: a path that adds a whole extra independent timeout lands seconds past this.
    let slack = Duration::from_millis(600);
    let mut over = Vec::new();
    for (label, warm) in [("warm", true), ("cold", false)] {
        for delay_ms in [700u64, 1200] {
            delay.store(0, Ordering::SeqCst);
            let rig = start(&path, proxy, &facts).await;
            if warm {
                // Idle connections are in the pool, so the slow phase pays round trips, not connects.
                for r in routes(&rig, &format!("{label}-{delay_ms}-prime")).await {
                    assert_eq!(r.1["ok"], true, "healthy {}: {}", r.0, r.1);
                }
            }
            delay.store(delay_ms, Ordering::SeqCst);
            let outcomes = routes(&rig, &format!("{label}-{delay_ms}")).await;
            for (name, reply, elapsed) in &outcomes {
                println!(
                    "DB_BUDGET {}",
                    json!({"pool":label,"delay_ms":delay_ms,"route":name,"elapsed_ms":elapsed.as_millis() as u64,"ok":reply["ok"],"code":reply["code"]})
                );
                if *elapsed > budget + slack {
                    over.push(format!("{label} delay {delay_ms} ms {name}: {} ms (code {})", elapsed.as_millis(), reply["code"]));
                }
            }
            delay.store(0, Ordering::SeqCst);
            // The pool serves again at once; nothing queued behind a hung step.
            let recovered = post(rig.server.address, &rig.token, &rig.fp, "/read", json!({"query":{"read":"Event","select":["id"]}})).await;
            assert_eq!(recovered.0["ok"], true, "{label} delay {delay_ms}: the pool recovers when the delay ends: {}", recovered.0);
            assert!(recovered.1 < Duration::from_secs(3), "recovery is prompt: {:?}", recovered.1);
            rig.server.shutdown().await.unwrap();
        }
    }

    // A severed database (failover, network cut): every open connection drops at once. Liveness stays up, readiness and requests report
    // the database as unavailable inside the budget, and the pool serves again as soon as the database is back, without a restart.
    delay.store(0, Ordering::SeqCst);
    let rig = start(&path, proxy, &facts).await;
    let ready_request = "GET /ready HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n".to_owned();
    let health_request = "GET /health HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n".to_owned();
    let read = || post(rig.server.address, &rig.token, &rig.fp, "/read", json!({"query":{"read":"Event","select":["id"]}}));
    assert_eq!(http(rig.server.address, ready_request.clone()).await.0["status"], "ready");
    assert_eq!(read().await.0["ok"], true, "healthy before the cut");
    down.store(true, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(150)).await;
    let (ready, took) = http(rig.server.address, ready_request.clone()).await;
    assert_eq!(ready["status"], "unready", "readiness follows the database: {ready}");
    assert_eq!(ready["code"], "WIRE.DB_UNAVAILABLE");
    assert!(took < Duration::from_millis(2600), "readiness answers within its own 2s check: {took:?}");
    assert_eq!(http(rig.server.address, health_request).await.0["status"], "live", "liveness does not depend on the database");
    let (cut, took) = read().await;
    assert_eq!(cut["code"], "WIRE.DB_UNAVAILABLE", "a request during the cut: {cut}");
    assert!(took <= budget + slack, "and ends inside the budget: {took:?}");
    down.store(false, Ordering::SeqCst);
    let mut back = false;
    for _ in 0..50 {
        if read().await.0["ok"] == true {
            back = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(back, "the pool opens new connections once the database is back");
    assert_eq!(http(rig.server.address, ready_request).await.0["status"], "ready", "readiness recovers with it");
    rig.server.shutdown().await.unwrap();

    proxy_task.abort();
    let _ = fs::remove_dir_all(&path);
    assert!(over.is_empty(), "requests ran past REQUEST_TIMEOUT ({budget:?}) on a slow database:\n{}", over.join("\n"));
}
