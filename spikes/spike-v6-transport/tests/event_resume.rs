//! RT-02: reconnect and resume of the realtime event socket against a live worker-enabled service, with both SDKs.
//!
//! The service runs for real (Node worker fixture, PostgreSQL event store, principal revocation). A TCP proxy sits between the
//! SDK consumers and the service so the test can drop every connection, refuse new ones for a while and observe how often and how
//! fast the SDK retries. The TypeScript consumer (`consumeEventWebSocket`) and the Python consumer
//! (`client.events.consume_websocket`, with a stdlib RFC 6455 adapter) run as child processes driven by one shared scenario.
use aip_execution::events::Store as EventStore;
use serde_json::{json, Value};
use spike_v1_fixture::{digest, load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, ServerOptions, WorkerLang},
};
use std::{
    io::{BufRead, BufReader, Write},
    net::SocketAddr,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::broadcast,
};

struct Auth {
    schema: String,
    issued_at: i64,
}

impl Authenticator for Auth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let grant = DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id: 1, issued_at: self.issued_at, min_iat: 0 };
            self.verify_durable(&grant).await?;
            Session::new_durable(grant, self.issued_at + 600)
        })
    }

    fn verify_durable<'a>(
        &'a self,
        grant: &'a DurablePrincipal,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.map_err(|_| AuthError::Unavailable)?;
            let row = db
                .query_opt(
                    &format!("SELECT enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 AND actor_id=$3", self.schema),
                    &[&grant.issuer, &grant.subject, &grant.actor_id],
                )
                .await
                .map_err(|_| AuthError::Unavailable)?;
            if row.is_some_and(|row| row.get::<_, bool>(0) && row.get::<_, i64>(1) == grant.min_iat) {
                Ok(())
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}

struct SchemaCleanup(String);
impl Drop for SchemaCleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        let cleanup = std::thread::Builder::new().name("aip-event-resume-cleanup".into()).spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                    let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                }
            });
        });
        if let Ok(cleanup) = cleanup {
            let _ = cleanup.join();
        }
    }
}

/// A byte pipe to the service that can cut every live connection and refuse new ones.
struct Proxy {
    address: SocketAddr,
    refuse: Arc<AtomicBool>,
    refused: Arc<Mutex<Vec<Instant>>>,
    accepted: Arc<AtomicUsize>,
    sever: broadcast::Sender<()>,
}

impl Proxy {
    async fn start(target: SocketAddr) -> Proxy {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = Proxy {
            address: listener.local_addr().unwrap(),
            refuse: Arc::default(),
            refused: Arc::default(),
            accepted: Arc::default(),
            sever: broadcast::channel(4).0,
        };
        let address = proxy.address;
        let (refuse, refused, accepted, sever) = (proxy.refuse.clone(), proxy.refused.clone(), proxy.accepted.clone(), proxy.sever.clone());
        tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                if refuse.load(Ordering::SeqCst) {
                    refused.lock().unwrap().push(Instant::now());
                    let _ = client.shutdown().await;
                    continue;
                }
                accepted.fetch_add(1, Ordering::SeqCst);
                let Ok(mut upstream) = TcpStream::connect(target).await else { continue };
                let mut cut = sever.subscribe();
                let (proxy_host, target_host) = (address.to_string(), target.to_string());
                tokio::spawn(async move {
                    // The service pins `Host` to its own bound port (DNS rebinding defence), so like a reverse proxy this one
                    // presents the upstream's host name in the request head it forwards.
                    let mut head = vec![0u8; 8192];
                    let Ok(read) = client.read(&mut head).await else { return };
                    let rewritten = String::from_utf8_lossy(&head[..read]).replace(&proxy_host, &target_host);
                    if upstream.write_all(rewritten.as_bytes()).await.is_err() {
                        return;
                    }
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut client, &mut upstream) => {}
                        _ = cut.recv() => {}
                    }
                });
            }
        });
        proxy
    }

    fn drop_connections(&self) {
        let _ = self.sever.send(());
    }

    fn refused_since(&self, count_before: usize) -> Vec<Instant> {
        self.refused.lock().unwrap()[count_before..].to_vec()
    }
}

/// One SDK consumer process speaking the JSON-lines command protocol of `fixtures/event-resume/driver.*`.
struct Driver {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<Value>,
}

impl Driver {
    fn spawn(lang: &str, base: SocketAddr, proxy: SocketAddr, token: &str, fingerprint: &str) -> Driver {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/event-resume");
        let mut command = if lang == "ts" {
            let mut command = Command::new("node");
            command.arg(format!("{dir}/driver.ts"));
            command
        } else {
            let mut command = Command::new("python3");
            command.args(["-I", &format!("{dir}/driver.py")]);
            command
        };
        let mut child = command
            .env("AIP_BASE", format!("http://{base}"))
            .env("AIP_WS_BASE", format!("http://{proxy}"))
            .env("AIP_TOKEN", token)
            .env("AIP_FINGERPRINT", fingerprint)
            .env("AIP_ORIGIN", format!("http://{base}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap_or_else(|error| panic!("{lang} driver did not start: {error}"));
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(value) = serde_json::from_str::<Value>(&line) {
                    let _ = sender.send(value);
                }
            }
        });
        Driver { child, stdin, lines }
    }

    fn command(&mut self, value: Value) {
        writeln!(self.stdin, "{value}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn next(&mut self, what: &str) -> Value {
        tokio::task::block_in_place(|| self.lines.recv_timeout(Duration::from_secs(30))).unwrap_or_else(|_| panic!("timed out waiting for {what}"))
    }

    /// Exactly these event cursors, in order, each once, with the payload published under that cursor.
    fn expect_events(&mut self, range: std::ops::RangeInclusive<u64>) {
        for n in range {
            let line = self.next(&format!("event {n}"));
            assert_eq!(line["kind"], "event", "expected event {n}, got {line}");
            assert_eq!(line["cursor"], n.to_string(), "events must arrive in order without gap or duplicate: {line}");
            assert_eq!(line["payload"], json!({"n": n}), "payload of event {n}");
        }
    }

    fn consume(&mut self, after: &str, max_reconnects: u32, initial_delay_ms: u32, max_delay_ms: u32) {
        self.command(
            json!({"cmd":"consume","after":after,"maxReconnects":max_reconnects,"initialDelayMs":initial_delay_ms,"maxDelayMs":max_delay_ms}),
        );
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "{}", json!({"cmd":"exit"}));
        let _ = self.stdin.flush();
        for _ in 0..50 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
    }
}

async fn post(client: &reqwest::Client, address: SocketAddr, path: &str, token: &str, fingerprint: &str, body: Value) -> Value {
    client
        .post(format!("http://{address}{path}"))
        .bearer_auth(token)
        .header("x-aip-contract", fingerprint)
        .json(&body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn publish(db: &mut tokio_postgres::Client, schema: &str, subject: &str, n: u64) {
    let owner = digest(&json!(["test", subject, 1, 0]));
    EventStore::new(schema).unwrap().publish(db, &owner, "notifications", &format!("event-{n}"), json!({"n": n})).await.unwrap();
}

async fn scenario(lang: &str, server: SocketAddr, schema: &str, fingerprint: &str, db: &mut tokio_postgres::Client) {
    let subject = format!("resume-{lang}");
    let other = format!("resume-other-{lang}");
    let owner = digest(&json!(["test", subject, 1, 0]));
    let proxy = Proxy::start(server).await;
    let mut driver = Driver::spawn(lang, server, proxy.address, &subject, fingerprint);
    let http = reqwest::Client::new();

    // 1. Events that exist before the consumer starts are replayed in order.
    for n in 1..=3 {
        publish(db, schema, &subject, n).await;
    }
    driver.consume("0", 5, 100, 400);
    driver.expect_events(1..=3);

    // 2. Every connection is cut and new ones are refused for half a second while the service keeps committing events. The
    //    consumer must back off (bounded, growing), then continue after its checkpoint: 4 and 5 exactly once, nothing replayed.
    let refused_before = proxy.refused.lock().unwrap().len();
    proxy.refuse.store(true, Ordering::SeqCst);
    proxy.drop_connections();
    publish(db, schema, &subject, 4).await;
    publish(db, schema, &subject, 5).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    proxy.refuse.store(false, Ordering::SeqCst);
    driver.expect_events(4..=5);
    publish(db, schema, &subject, 6).await;
    driver.expect_events(6..=6);
    let refused = proxy.refused_since(refused_before);
    assert!((1..=4).contains(&refused.len()), "{lang}: reconnect attempts during the outage must be few and bounded: {}", refused.len());
    for pair in refused.windows(2) {
        let gap = pair[1].duration_since(pair[0]);
        assert!(gap >= Duration::from_millis(150), "{lang}: backoff must grow from the initial delay, got {gap:?}");
        assert!(gap <= Duration::from_millis(1500), "{lang}: backoff must stay under the configured ceiling, got {gap:?}");
    }
    driver.command(json!({"cmd":"abort"}));
    let stopped = driver.next("stop after resume");
    assert_eq!((stopped["kind"].as_str(), stopped["cursor"].as_str()), (Some("stopped"), Some("6")), "{lang}: {stopped}");

    // 3. The reconnect budget is a hard bound: with two allowed reconnects and the service unreachable, the SDK makes exactly
    //    two further attempts and then fails with the typed terminal error carrying the last consumed cursor.
    driver.consume("6", 2, 100, 200);
    publish(db, schema, &subject, 7).await;
    driver.expect_events(7..=7);
    let refused_before = proxy.refused.lock().unwrap().len();
    proxy.refuse.store(true, Ordering::SeqCst);
    proxy.drop_connections();
    let terminal = driver.next("terminal after exhausted budget");
    assert_eq!(terminal["kind"], "terminal", "{lang}: {terminal}");
    assert_eq!(terminal["code"], "CLIENT.NETWORK_ERROR", "{lang}: {terminal}");
    assert_eq!(terminal["lastCursor"], "7", "{lang}: {terminal}");
    let refused = proxy.refused_since(refused_before);
    assert_eq!(refused.len(), 2, "{lang}: exactly maxReconnects attempts after the cut, then stop");
    assert!(refused[1].duration_since(refused[0]) >= Duration::from_millis(150), "{lang}: second backoff doubles the first");
    proxy.refuse.store(false, Ordering::SeqCst);

    // 4. Retention overtakes a disconnected consumer: events 8..10 are committed and everything through 8 is pruned while it
    //    is away. The old cursor (7) is now before the replay floor, so reconnecting is refused rather than silently skipping.
    driver.consume("7", 3, 100, 400);
    let accepted_before = proxy.accepted.load(Ordering::SeqCst);
    for _ in 0..50 {
        if proxy.accepted.load(Ordering::SeqCst) > accepted_before {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(800)).await;
    proxy.refuse.store(true, Ordering::SeqCst);
    proxy.drop_connections();
    for n in 8..=10 {
        publish(db, schema, &subject, n).await;
    }
    EventStore::new(schema).unwrap().prune(db, &owner, "notifications", "8").await.unwrap();
    proxy.refuse.store(false, Ordering::SeqCst);
    let terminal = driver.next("terminal after retention expiry");
    assert_eq!(terminal["kind"], "terminal", "{lang}: {terminal}");
    assert_eq!(terminal["code"], "WIRE.CURSOR_EXPIRED", "{lang}: {terminal}");
    assert_eq!(terminal["lastCursor"], "7", "{lang}: no guessed cursor, the last consumed one is reported: {terminal}");

    // 5. Resync: the REST read refuses the same cursor, the boundary cursor (floor - 1) still reads, and `events.head` gives the
    //    point to resume after once the application has re-read its own state. Head is the caller's own stream only.
    driver.command(json!({"cmd":"read","after":"7"}));
    let read = driver.next("expired REST read");
    assert_eq!((read["kind"].as_str(), read["code"].as_str()), (Some("read-error"), Some("WIRE.CURSOR_EXPIRED")), "{lang}: {read}");
    driver.command(json!({"cmd":"read","after":"8"}));
    let read = driver.next("boundary REST read");
    assert_eq!(read["cursors"], json!(["9", "10"]), "{lang}: {read}");
    driver.command(json!({"cmd":"head"}));
    let head = driver.next("head");
    assert_eq!((head["kind"].as_str(), head["cursor"].as_str()), (Some("head"), Some("10")), "{lang}: {head}");
    db.execute(&format!("INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test',$1,1) ON CONFLICT DO NOTHING"), &[&other])
        .await
        .unwrap();
    publish(db, schema, &other, 1).await;
    let foreign = post(&http, server, "/events/head", &other, fingerprint, json!({"stream":"notifications"})).await;
    assert_eq!(foreign["cursor"], "1", "another principal sees only its own head: {foreign}");
    let missing = post(&http, server, "/events/head", &other, fingerprint, json!({"stream":"undeclared"})).await;
    assert_eq!(missing["code"], "WIRE.NOT_EXPOSED", "{missing}");
    let malformed = post(&http, server, "/events/head", &other, fingerprint, json!({"stream":"notifications","extra":1})).await;
    assert_eq!(malformed["code"], "WIRE.BAD_REQUEST", "{malformed}");
    let anonymous = http.post(format!("http://{server}/events/head")).json(&json!({"stream":"notifications"})).send().await.unwrap();
    assert_eq!(anonymous.json::<Value>().await.unwrap()["code"], "WIRE.UNAUTHENTICATED");
    driver.consume("10", 3, 100, 400);
    publish(db, schema, &subject, 11).await;
    driver.expect_events(11..=11);

    // 6. Revocation: disabling the principal ends the live stream with a terminal, non-retried error before the next event is
    //    delivered; a fresh consumer and a head request are refused too, and the event published after the revoke never arrives.
    db.execute(&format!("UPDATE {schema}.aip_principals SET enabled=false WHERE issuer='test' AND subject=$1"), &[&subject]).await.unwrap();
    publish(db, schema, &subject, 12).await;
    let terminal = driver.next("terminal after revoke");
    assert_eq!(terminal["kind"], "terminal", "{lang}: no event may be delivered after the revoke: {terminal}");
    assert_eq!(terminal["code"], "WIRE.UNAUTHENTICATED", "{lang}: {terminal}");
    assert_eq!(terminal["lastCursor"], "11", "{lang}: {terminal}");
    let refused_before = proxy.refused.lock().unwrap().len();
    driver.consume("11", 3, 100, 400);
    let terminal = driver.next("terminal on reconnect with a revoked principal");
    assert_eq!((terminal["kind"].as_str(), terminal["lastCursor"].as_str()), (Some("terminal"), Some("11")), "{lang}: {terminal}");
    assert_ne!(terminal["code"], "CLIENT.NETWORK_ERROR", "{lang}: a revoked principal is not a transient failure: {terminal}");
    assert_eq!(proxy.refused_since(refused_before).len(), 0);
    driver.command(json!({"cmd":"head"}));
    let head = driver.next("head after revoke");
    assert_eq!(head["kind"], "head-error", "{lang}: {head}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_sdks_resume_expire_resync_and_stop_on_revoke_against_the_live_service() {
    let schema = format!("aip_event_resume_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/jobs.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let mut db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!("INSERT INTO {schema}.aip_actors VALUES(1)")).await.unwrap();
    for lang in ["ts", "py"] {
        db.execute(&format!("INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test',$1,1)"), &[&format!("resume-{lang}")])
            .await
            .unwrap();
    }
    let issued_at: i64 = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let fingerprint = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let mut infrastructure = Infrastructure::default();
    infrastructure.realtime.max_lifetime = Duration::from_secs(120);
    infrastructure.realtime.max_connections = 16;
    let server = listen_with_infrastructure(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        aip_test_support::test_database_url!().into(),
        Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/jobs").into() }),
        ServerOptions::default(),
        false,
        Arc::new(Auth { schema: schema.clone(), issued_at }),
        Some(DeploymentFence::new(schema.clone(), digest(&facts)).unwrap()),
        None,
        false,
        infrastructure,
    )
    .await
    .unwrap();
    for lang in ["ts", "py"] {
        scenario(lang, server.address, &schema, &fingerprint, &mut db).await;
    }
}
