//! `POST /operation/stream` against real workers (Node and Python) and a real PostgreSQL: the terminal frame, typed chunks, every
//! limit, caller cancellation, revocation while the stream runs, and the pace a slow reader sets.
use serde_json::{json, Value};
use spike_v1_fixture::{digest, load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v4_worker::{Isolation, WorkerLaunchConfig};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::{Infrastructure, ResourceLimits},
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, Server, ServerOptions, WorkerLang},
    stream_transport::StreamOptions,
};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
};

static SCHEMA_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
        let cleanup = std::thread::Builder::new().name("aip-stream-schema-cleanup".into()).spawn(move || {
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

struct Fixture {
    server: Server,
    db: spike_v2_read::OwnedConnection,
    schema: String,
    fingerprint: String,
    _cleanup: SchemaCleanup,
}

async fn start(lang: WorkerLang, configure: impl FnOnce(&mut Infrastructure)) -> Fixture {
    // Nothing listens here: the streams that do not relay never open the provider.
    start_with(lang, Some(provider_broker("127.0.0.1:9".parse().unwrap(), 5)), configure).await.unwrap()
}

fn provider_broker(addr: SocketAddr, stream_secs: u64) -> Arc<aip_execution::integrations::Broker> {
    use aip_execution::integrations::{Broker, EndpointConfig, StreamEndpointConfig, StreamFormat};
    let endpoint = EndpointConfig {
        name: "provider".into(),
        url: format!("http://{addr}/v1/stream"),
        method: "POST".into(),
        timeout: Duration::from_secs(2),
        max_request_bytes: 4096,
        max_response_bytes: 8 * 1024 * 1024,
        secret_header: Some(("x-api-key".into(), "provider-secret-value".into())),
        resolved: vec![addr],
        allow_loopback: true,
        allow_private_networks: false,
        circuit_breaker: None,
        oauth: None,
        query: None,
    };
    let config = StreamEndpointConfig {
        endpoint,
        format: StreamFormat::Sse,
        max_frame_bytes: 4096,
        max_frames: 100_000,
        stream_timeout: Duration::from_secs(stream_secs),
    };
    Arc::new(Broker::new(vec![]).unwrap().with_streams(vec![config]).unwrap())
}

/// A local synthetic provider: what it sends after the request head, and what it saw.
#[derive(Clone)]
enum Script {
    /// Send these SSE frames, then end the response cleanly.
    Frames(Vec<&'static str>),
    /// Send these SSE frames, then drop the connection without ending the response.
    Cut(Vec<&'static str>),
    /// Send a frame every `millis` until the caller goes away.
    Endless { millis: u64 },
}

struct Provider {
    addr: SocketAddr,
    requests: Arc<std::sync::Mutex<Vec<String>>>,
    closed: Arc<std::sync::atomic::AtomicUsize>,
}

async fn provider(script: Script) -> Provider {
    provider_on("127.0.0.1:0".parse().unwrap(), script).await
}

async fn provider_on(bind: SocketAddr, script: Script) -> Provider {
    use std::sync::atomic::Ordering;
    use tokio::io::AsyncReadExt;
    let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
    let closed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (log, gone) = (requests.clone(), closed.clone());
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let (script, log, gone) = (script.clone(), log.clone(), gone.clone());
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if socket.read(&mut byte).await.unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let text = String::from_utf8_lossy(&head).to_string();
                let length = text
                    .lines()
                    .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()))
                    .unwrap_or(0);
                let mut body = vec![0u8; length];
                socket.read_exact(&mut body).await.unwrap();
                log.lock().unwrap().push(format!("{text}{}", String::from_utf8_lossy(&body)));
                let _ = socket
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n")
                    .await;
                let send = |data: String| format!("{:x}\r\n{data}\r\n", data.len());
                let ends = matches!(script, Script::Frames(_));
                match script {
                    Script::Frames(frames) | Script::Cut(frames) => {
                        for frame in &frames {
                            if socket.write_all(send(format!("data: {frame}\n\n")).as_bytes()).await.is_err() {
                                gone.fetch_add(1, Ordering::SeqCst);
                                return;
                            }
                        }
                        if ends {
                            let _ = socket.write_all(b"0\r\n\r\n").await;
                        }
                    }
                    Script::Endless { millis } => {
                        let mut n = 0u64;
                        loop {
                            n += 1;
                            if socket.write_all(send(format!("data: {{\"t\":\"tick{n}\"}}\n\n")).as_bytes()).await.is_err() {
                                gone.fetch_add(1, Ordering::SeqCst);
                                return;
                            }
                            tokio::time::sleep(Duration::from_millis(millis)).await;
                        }
                    }
                }
            });
        }
    });
    Provider { addr, requests, closed }
}

async fn start_with(
    lang: WorkerLang,
    broker: Option<Arc<aip_execution::integrations::Broker>>,
    configure: impl FnOnce(&mut Infrastructure),
) -> std::io::Result<Fixture> {
    let schema = format!("aip_stream_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/streams.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.aip_actors VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1),('test','other',1),('test','third',1)"
    ))
    .await
    .unwrap();
    let iat: i64 = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let fingerprint = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let mut infrastructure = Infrastructure {
        worker_launch: WorkerLaunchConfig { isolation: Isolation::None, ..WorkerLaunchConfig::default() },
        streams: StreamOptions { recheck_interval: Duration::from_millis(200), ..StreamOptions::default() },
        ..Infrastructure::default()
    };
    configure(&mut infrastructure);
    let server = listen_with_infrastructure(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        aip_test_support::test_database_url!().into(),
        Some(ReadExtensions { lang, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/streams").into() }),
        ServerOptions::default(),
        false,
        Arc::new(Auth { schema: schema.clone(), iat }),
        Some(DeploymentFence::new(schema.clone(), digest(&facts)).unwrap()),
        broker,
        false,
        infrastructure,
    )
    .await?;
    Ok(Fixture { server, db, schema, fingerprint, _cleanup: cleanup })
}

impl Fixture {
    /// Stops the server and drops the schema, so a test can start another fixture.
    async fn finish(self) {
        let Fixture { server, db, _cleanup, .. } = self;
        server.shutdown().await.unwrap();
        drop(db);
        drop(_cleanup);
    }
}

struct Events {
    reader: BufReader<TcpStream>,
}

enum Reply {
    Json(Value),
    Stream(Events),
}

async fn request(address: SocketAddr, route: &str, token: Option<&str>, fingerprint: Option<&str>, accept: &str, body: Value) -> Reply {
    let mut socket = TcpStream::connect(address).await.unwrap();
    let body = body.to_string();
    let auth = token.map(|t| format!("authorization: Bearer {t}\r\n")).unwrap_or_default();
    let contract = fingerprint.map(|f| format!("x-aip-contract: {f}\r\n")).unwrap_or_default();
    socket
        .write_all(
            format!(
                "POST {route} HTTP/1.1\r\nhost: {address}\r\n{auth}{contract}accept: {accept}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    assert!(line.starts_with("HTTP/1.1 200"), "{line}");
    let mut event_stream = false;
    let mut length = None;
    loop {
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        if line == "\r\n" {
            break;
        }
        let lower = line.to_ascii_lowercase();
        event_stream |= lower.starts_with("content-type: text/event-stream");
        if let Some(value) = lower.strip_prefix("content-length:") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    if event_stream {
        return Reply::Stream(Events { reader });
    }
    let mut body = vec![0u8; length.expect("a JSON reply states its length")];
    tokio::io::AsyncReadExt::read_exact(&mut reader, &mut body).await.unwrap();
    Reply::Json(serde_json::from_slice(&body).unwrap())
}

impl Events {
    /// The next `event`/`data` frame; keepalive comments are skipped. `None` at end of stream.
    async fn next(&mut self, within: Duration) -> Option<(String, Value)> {
        let deadline = tokio::time::Instant::now() + within;
        let (mut event, mut data) = (String::new(), String::new());
        loop {
            let mut line = String::new();
            let read = tokio::time::timeout_at(deadline, self.reader.read_line(&mut line)).await.expect("a frame arrives in time").unwrap_or(0);
            if read == 0 {
                return None;
            }
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                if !event.is_empty() {
                    return Some((event, serde_json::from_str(&data).unwrap()));
                }
            } else if let Some(value) = line.strip_prefix("event: ") {
                event = value.to_owned();
            } else if let Some(value) = line.strip_prefix("data: ") {
                data.push_str(value);
            }
        }
    }

    async fn all(mut self) -> Vec<(String, Value)> {
        let mut frames = Vec::new();
        while let Some(frame) = self.next(Duration::from_secs(25)).await {
            frames.push(frame);
        }
        frames
    }
}

async fn stream(f: &Fixture, token: &str, operation: &str, input: Value) -> Events {
    match request(
        f.server.address,
        "/operation/stream",
        Some(token),
        Some(&f.fingerprint),
        "text/event-stream",
        json!({"operation":operation,"input":input}),
    )
    .await
    {
        Reply::Stream(events) => events,
        Reply::Json(body) => panic!("expected an event stream, got {body}"),
    }
}

async fn refused(f: &Fixture, token: Option<&str>, fingerprint: Option<&str>, accept: &str, body: Value) -> Value {
    match request(f.server.address, "/operation/stream", token, fingerprint, accept, body).await {
        Reply::Json(body) => body,
        Reply::Stream(_) => panic!("expected a refusal before the stream"),
    }
}

fn alive(pid: &str) -> bool {
    std::process::Command::new("kill").args(["-0", pid]).stderr(std::process::Stdio::null()).status().is_ok_and(|status| status.success())
}

async fn gone(pid: &str, within: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    while tokio::time::Instant::now() < deadline {
        if !alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    !alive(pid)
}

fn langs() -> [WorkerLang; 2] {
    [WorkerLang::Node, WorkerLang::Python]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn typed_chunks_then_one_terminal_frame_in_both_workers() {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in langs() {
        let f = start(lang, |_| {}).await;
        let frames = stream(&f, "owner", "echo", json!({"text":"가😀","n":4})).await.all().await;
        let kinds: Vec<_> = frames.iter().map(|(kind, _)| kind.as_str()).collect();
        assert_eq!(kinds, ["chunk", "chunk", "chunk", "chunk", "done"], "{lang:?}: {frames:?}");
        for (index, (_, data)) in frames[..4].iter().enumerate() {
            assert_eq!(data["seq"], index + 1);
            assert_eq!(data["chunk"], json!({"text": format!("가😀-{}", index + 1)}));
        }
        let done = &frames[4].1;
        assert_eq!(done["ok"], true);
        assert_eq!(done["output"], json!({"count":4}));
        assert_eq!(done["chunks"], 4);
        assert_eq!(done["contractFingerprint"], f.fingerprint);
        // Zero chunks is a valid stream: the terminal frame alone.
        let frames = stream(&f, "owner", "echo", json!({"text":"a","n":0})).await.all().await;
        assert_eq!(frames.iter().map(|(kind, _)| kind.as_str()).collect::<Vec<_>>(), ["done"], "{lang:?}");
        f.server.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn everything_that_can_be_refused_is_refused_before_the_first_byte_of_the_stream() {
    let _lock = SCHEMA_LOCK.lock().await;
    let f = start(WorkerLang::Node, |_| {}).await;
    let fp = f.fingerprint.as_str();
    let body = json!({"operation":"echo","input":{"text":"a","n":1}});
    for (case, token, fingerprint, accept, body, code) in [
        ("anonymous", None, Some(fp), "text/event-stream", body.clone(), "WIRE.UNAUTHENTICATED"),
        ("no contract", Some("owner"), None, "text/event-stream", body.clone(), "WIRE.CONTRACT_MISMATCH"),
        ("wrong contract", Some("owner"), Some("a".repeat(64).leak() as &str), "text/event-stream", body.clone(), "WIRE.CONTRACT_MISMATCH"),
        ("no sse accept", Some("owner"), Some(fp), "application/json", body.clone(), "WIRE.BAD_REQUEST"),
        (
            "extra body key",
            Some("owner"),
            Some(fp),
            "text/event-stream",
            json!({"operation":"echo","input":{"text":"a","n":1},"actor":1}),
            "WIRE.BAD_REQUEST",
        ),
        ("unknown operation", Some("owner"), Some(fp), "text/event-stream", json!({"operation":"missing","input":{}}), "WIRE.NOT_EXPOSED"),
        (
            "a read operation is not a stream",
            Some("owner"),
            Some(fp),
            "text/event-stream",
            json!({"operation":"length","input":{"text":"a"}}),
            "WIRE.NOT_EXPOSED",
        ),
        (
            "bad input range",
            Some("owner"),
            Some(fp),
            "text/event-stream",
            json!({"operation":"echo","input":{"text":"a","n":100001}}),
            "WIRE.BAD_VALUE",
        ),
        ("extra input", Some("owner"), Some(fp), "text/event-stream", json!({"operation":"echo","input":{"text":"a","n":1,"x":1}}), "WIRE.BAD_VALUE"),
        ("policy denies", Some("owner"), Some(fp), "text/event-stream", json!({"operation":"forbidden","input":{}}), "WIRE.ACCESS_DENIED"),
    ] {
        let reply = refused(&f, token, fingerprint, accept, body).await;
        assert_eq!(reply["ok"], false, "{case}: {reply}");
        assert_eq!(reply["code"], code, "{case}: {reply}");
    }
    // The one-shot `/operation` route does not run a stream operation, and a stream route does not run a read operation.
    let one_shot = match request(
        f.server.address,
        "/operation",
        Some("owner"),
        Some(fp),
        "application/json",
        json!({"operation":"echo","input":{"text":"a","n":1}}),
    )
    .await
    {
        Reply::Json(body) => body,
        Reply::Stream(_) => panic!("not a stream"),
    };
    assert_eq!(one_shot["ok"], false, "{one_shot}");
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stream_that_fails_ends_with_one_error_frame_after_the_chunks_already_delivered() {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in langs() {
        let f = start(lang, |_| {}).await;
        let frames = stream(&f, "owner", "limited", json!({"n":10})).await.all().await;
        let kinds: Vec<_> = frames.iter().map(|(kind, _)| kind.as_str()).collect();
        assert_eq!(kinds, ["chunk", "chunk", "chunk", "error"], "{lang:?}: maxChunks 3 delivers exactly 3 frames: {frames:?}");
        assert_eq!(frames[3].1["code"], "WIRE.STREAM_LIMIT");

        let frames = stream(&f, "owner", "badChunk", json!({})).await.all().await;
        assert_eq!(frames.iter().map(|(kind, _)| kind.as_str()).collect::<Vec<_>>(), ["error"], "{lang:?}: an invalid chunk is never delivered");
        assert_eq!(frames[0].1["code"], "WIRE.STREAM_CHUNK_INVALID");

        let frames = stream(&f, "owner", "refuses", json!({})).await.all().await;
        assert_eq!(frames.iter().map(|(kind, _)| kind.as_str()).collect::<Vec<_>>(), ["chunk", "error"], "{lang:?}");
        assert_eq!(frames[1].1["code"], "WIRE.EXTENSION_REJECTED");
        assert_eq!(frames[1].1["appCode"], "NOT_TODAY");

        let frames = stream(&f, "owner", "crashes", json!({})).await.all().await;
        assert_eq!(frames[1].1["code"], "WIRE.EXTENSION_ERROR", "{lang:?}");
        assert!(!frames[1].1.to_string().contains("internal secret detail"), "{lang:?}: extension internals stay on the server");

        let started = std::time::Instant::now();
        let frames = stream(&f, "owner", "shortDeadline", json!({})).await.all().await;
        assert_eq!(frames.last().unwrap().1["code"], "WIRE.DEADLINE_EXCEEDED", "{lang:?}: {frames:?}");
        assert!(started.elapsed() < Duration::from_secs(5), "{lang:?}: the 1s stream deadline is enforced");
        f.server.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_that_disconnects_cancels_the_worker_and_frees_its_slot() {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in langs() {
        let f = start(lang, |infrastructure| {
            infrastructure.resource_limits = ResourceLimits { workers: 1, per_principal_workers: 1, ..ResourceLimits::default() };
        })
        .await;
        let mut events = stream(&f, "owner", "hold", json!({})).await;
        let (kind, first) = events.next(Duration::from_secs(10)).await.unwrap();
        assert_eq!(kind, "chunk");
        let pid = first["chunk"]["text"].as_str().unwrap().to_owned();
        assert!(alive(&pid), "{lang:?}: the worker runs while the stream is open");
        // The only worker slot is taken: a second stream is refused, not queued.
        let busy = refused(&f, Some("other"), Some(&f.fingerprint), "text/event-stream", json!({"operation":"hold","input":{}})).await;
        assert_eq!(busy["code"], "WIRE.WORKER_BUSY", "{lang:?}: {busy}");
        drop(events);
        assert!(gone(&pid, Duration::from_secs(5)).await, "{lang:?}: the worker of a disconnected caller was stopped");
        // The slot is free again.
        let mut again = stream(&f, "owner", "hold", json!({})).await;
        assert_eq!(again.next(Duration::from_secs(10)).await.unwrap().0, "chunk", "{lang:?}");
        f.server.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn revoking_the_principal_ends_a_running_stream_with_an_error_frame() {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in langs() {
        let f = start(lang, |_| {}).await;
        let mut events = stream(&f, "third", "ticker", json!({})).await;
        let (_, first) = events.next(Duration::from_secs(10)).await.unwrap();
        let pid = first["chunk"]["text"].as_str().unwrap().to_owned();
        assert_eq!(events.next(Duration::from_secs(5)).await.unwrap().0, "chunk", "{lang:?}");
        f.db.execute(&format!("UPDATE {}.aip_principals SET enabled=false WHERE subject='third'", f.schema), &[]).await.unwrap();
        let revoked_at = std::time::Instant::now();
        let mut after_revoke = 0;
        let terminal = loop {
            let (kind, data) = events.next(Duration::from_secs(5)).await.expect("the stream ends with a terminal frame");
            if kind == "chunk" {
                after_revoke += 1;
                continue;
            }
            break (kind, data);
        };
        assert_eq!(terminal.0, "error", "{lang:?}: a revoked caller is never told `done`");
        assert_eq!(terminal.1["code"], "WIRE.UNAUTHENTICATED", "{lang:?}");
        assert!(
            revoked_at.elapsed() < Duration::from_secs(3),
            "{lang:?}: revocation is enforced within the recheck interval, took {:?}",
            revoked_at.elapsed()
        );
        assert!(after_revoke <= 8, "{lang:?}: only chunks already in flight (about one recheck interval) may follow ({after_revoke})");
        assert!(events.next(Duration::from_secs(5)).await.is_none(), "{lang:?}: nothing follows the terminal frame");
        assert!(gone(&pid, Duration::from_secs(5)).await, "{lang:?}: the worker was stopped");
        // A revoked token cannot start a new stream either.
        let denied =
            refused(&f, Some("third"), Some(&f.fingerprint), "text/event-stream", json!({"operation":"echo","input":{"text":"a","n":1}})).await;
        assert_eq!(denied["code"], "WIRE.UNAUTHENTICATED", "{lang:?}: {denied}");
        f.server.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reader_that_stops_reading_paces_then_cancels_the_extension() {
    let _lock = SCHEMA_LOCK.lock().await;
    let progress = std::env::temp_dir().join(format!("streamimpl-progress-{}", std::process::id()));
    for lang in langs() {
        let _ = std::fs::remove_file(&progress);
        let f = start(lang, |infrastructure| {
            infrastructure.streams = StreamOptions { write_timeout: Duration::from_millis(700), ..StreamOptions::default() };
        })
        .await;
        let input = json!({"n":100000,"progress":progress.to_str().unwrap()});
        let mut events = stream(&f, "owner", "flood", input.clone()).await;
        let (_, first) = events.next(Duration::from_secs(10)).await.unwrap();
        let pid = first["chunk"]["text"].as_str().unwrap().to_owned();
        // Stop reading. The socket buffers fill, the write stalls, and the extension is held at its next emit instead of running ahead.
        tokio::time::sleep(Duration::from_millis(400)).await;
        let produced: usize = std::fs::read_to_string(&progress).ok().and_then(|text| text.parse().ok()).unwrap_or(0);
        assert!(produced < 50_000, "{lang:?}: the extension must not run ahead of an unread socket (produced {produced} of 100000)");
        // Still not reading: after the write timeout the server gives up on this client and stops the worker.
        assert!(gone(&pid, Duration::from_secs(8)).await, "{lang:?}: a stalled reader's worker was stopped");
        drop(events);
        f.server.shutdown().await.unwrap();
    }
    let _ = std::fs::remove_file(&progress);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_steady_reader_receives_every_chunk_in_order() {
    let _lock = SCHEMA_LOCK.lock().await;
    let f = start(WorkerLang::Node, |_| {}).await;
    let mut events = stream(&f, "owner", "echo", json!({"text":"x","n":1000})).await;
    let mut expected = 1;
    loop {
        let (kind, data) = events.next(Duration::from_secs(10)).await.unwrap();
        if kind == "done" {
            assert_eq!(data["chunks"], 1000);
            break;
        }
        assert_eq!(data["seq"], expected);
        expected += 1;
    }
    assert_eq!(expected, 1001);
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_capability_catalog_lists_a_stream_as_its_own_lifetime() {
    let _lock = SCHEMA_LOCK.lock().await;
    let f = start(WorkerLang::Node, |_| {}).await;
    let catalog = match request(f.server.address, "/capabilities", Some("owner"), None, "application/json", json!({})).await {
        Reply::Json(body) => body,
        Reply::Stream(_) => panic!("not a stream"),
    };
    assert_eq!(catalog["ok"], true, "{catalog}");
    let echo = &catalog["operations"]["echo"];
    assert_eq!(echo["lifetime"], "stream", "{echo}");
    assert_eq!(echo["available"], true);
    assert_eq!(echo["chunk"]["text"]["type"], "Text");
    assert_eq!(echo["maxChunks"], 1000);
    assert!(echo.get("allow").is_none(), "policy bodies are not published");
    assert_eq!(catalog["operations"]["length"]["lifetime"], "sync");
    f.server.shutdown().await.unwrap();
}

// ---- outbound streaming (`ctx.http.stream`) ------------------------------------------------------------------------------------------

async fn effect_row(f: &Fixture, endpoint_key: &str) -> Option<(String, i64, Option<String>)> {
    let infra = aip_execution::infrastructure_schema(&f.schema).unwrap();
    let owner = "actor:1";
    let key = aip_execution::stream_effects::effect_key(owner, "relay", "provider", endpoint_key);
    f.db.query_opt(&format!("SELECT state,frames,code FROM {infra}.aip_stream_effects WHERE effect_key=$1"), &[&key])
        .await
        .unwrap()
        .map(|row| (row.get(0), row.get(1), row.get(2)))
}

async fn wait_for_effect(f: &Fixture, key: &str, state: &str) -> (String, i64, Option<String>) {
    for _ in 0..100 {
        if let Some(row) = effect_row(f, key).await {
            if row.0 == state {
                return row;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("journal row {key} never reached {state}: {:?}", effect_row(f, key).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_outbound_stream_relays_typed_frames_and_is_journaled_before_and_after_the_provider_call() {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in langs() {
        let key = format!("relay-ok-{lang:?}");
        let provider = provider(Script::Frames(vec![r#"{"t":"안"}"#, r#"{"t":"녕"}"#, r#"{"t":"!"}"#])).await;
        let f = start_with(lang, Some(provider_broker(provider.addr, 5)), |_| {}).await.unwrap();
        let frames = stream(&f, "owner", "relay", json!({"prompt":"hi","key":key})).await.all().await;
        let kinds: Vec<_> = frames.iter().map(|(kind, _)| kind.as_str()).collect();
        assert_eq!(kinds, ["chunk", "chunk", "chunk", "chunk", "done"], "{lang:?}: {frames:?}");
        assert_eq!(frames[2].1["chunk"], json!({"text":"녕"}));
        assert_eq!(frames[4].1["output"], json!({"frames":3,"status":200}));
        let row = effect_row(&f, &key).await.expect("the call is journaled");
        assert_eq!((row.0.as_str(), row.1, row.2), ("SUCCEEDED", 3, None), "{lang:?}");
        let requests = provider.requests.lock().unwrap().clone();
        assert_eq!(requests.len(), 1, "{lang:?}");
        let request = requests[0].to_ascii_lowercase();
        assert!(request.contains("x-api-key: provider-secret-value"), "{request}");
        assert!(request.contains("idempotency-key: "), "{request}");
        assert!(request.ends_with(r#"{"prompt":"hi"}"#), "only the declared input is sent: {request}");
        assert!(!request.contains(&key), "the caller's key and the caller's token never reach the provider: {request}");
        assert!(!request.contains("authorization"), "{request}");
        // Replaying the settled key never calls the provider again.
        let again = stream(&f, "owner", "relay", json!({"prompt":"hi","key":key})).await.all().await;
        assert_eq!(again.last().unwrap().0, "error", "{lang:?}");
        assert_eq!(again.last().unwrap().1["code"], "WIRE.EXTENSION_ERROR", "{lang:?}: {again:?}");
        assert_eq!(provider.requests.lock().unwrap().len(), 1, "{lang:?}: no second provider call");
        // The same key with another request is a mismatch, not a call.
        let other = stream(&f, "owner", "relay", json!({"prompt":"different","key":key})).await.all().await;
        assert_eq!(other.last().unwrap().0, "error");
        assert_eq!(provider.requests.lock().unwrap().len(), 1, "{lang:?}");
        f.server.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_provider_that_breaks_mid_stream_is_unknown_and_its_key_is_never_sent_again() {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in langs() {
        let key = format!("relay-cut-{lang:?}");
        let provider = provider(Script::Cut(vec![r#"{"t":"one"}"#, r#"{"t":"two"}"#])).await;
        let f = start_with(lang, Some(provider_broker(provider.addr, 5)), |_| {}).await.unwrap();
        let frames = stream(&f, "owner", "relay", json!({"prompt":"hi","key":key})).await.all().await;
        let (kind, last) = frames.last().unwrap();
        assert_eq!((kind.as_str(), last["code"].as_str()), ("error", Some("WIRE.EFFECT_UNKNOWN")), "{lang:?}: {frames:?}");
        let row = wait_for_effect(&f, &key, "UNKNOWN").await;
        assert_eq!(row.2.as_deref(), Some("broken"));
        // Retrying the same key is refused as unknown; the provider is not called again.
        let retry = stream(&f, "owner", "relay", json!({"prompt":"hi","key":key})).await.all().await;
        assert_eq!(retry.last().unwrap().1["code"], "WIRE.EFFECT_UNKNOWN", "{lang:?}");
        assert!(retry.iter().all(|(kind, _)| kind != "chunk"));
        assert_eq!(provider.requests.lock().unwrap().len(), 1, "{lang:?}");
        f.server.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_disconnecting_caller_closes_the_provider_request_and_leaves_the_call_unknown() {
    use std::sync::atomic::Ordering;
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in langs() {
        let key = format!("relay-gone-{lang:?}");
        let provider = provider(Script::Endless { millis: 20 }).await;
        let f = start_with(lang, Some(provider_broker(provider.addr, 30)), |_| {}).await.unwrap();
        let mut events = stream(&f, "owner", "relay", json!({"prompt":"hi","key":key})).await;
        let (_, first) = events.next(Duration::from_secs(10)).await.unwrap();
        let pid = first["chunk"]["text"].as_str().unwrap().to_owned();
        assert_eq!(events.next(Duration::from_secs(5)).await.unwrap().0, "chunk");
        drop(events);
        assert!(gone(&pid, Duration::from_secs(5)).await, "{lang:?}: the worker was stopped");
        let row = wait_for_effect(&f, &key, "UNKNOWN").await;
        assert_eq!(row.2.as_deref(), Some("cancelled"), "{lang:?}");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while provider.closed.load(Ordering::SeqCst) == 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(provider.closed.load(Ordering::SeqCst), 1, "{lang:?}: the provider saw its connection close");
        f.server.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn revocation_while_relaying_stops_the_provider_stream_too() {
    use std::sync::atomic::Ordering;
    let _lock = SCHEMA_LOCK.lock().await;
    let provider = provider(Script::Endless { millis: 20 }).await;
    let f = start_with(WorkerLang::Node, Some(provider_broker(provider.addr, 30)), |_| {}).await.unwrap();
    let mut events = stream(&f, "third", "relay", json!({"prompt":"hi","key":"relay-revoke"})).await;
    let _ = events.next(Duration::from_secs(10)).await.unwrap();
    f.db.execute(&format!("UPDATE {}.aip_principals SET enabled=false WHERE subject='third'", f.schema), &[]).await.unwrap();
    let terminal = loop {
        let (kind, data) = events.next(Duration::from_secs(5)).await.expect("terminal frame");
        if kind != "chunk" {
            break (kind, data);
        }
    };
    assert_eq!((terminal.0.as_str(), terminal.1["code"].as_str()), ("error", Some("WIRE.UNAUTHENTICATED")));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while provider.closed.load(Ordering::SeqCst) == 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(provider.closed.load(Ordering::SeqCst), 1, "the provider request was closed with the revoked caller");
    let row = wait_for_effect(&f, "relay-revoke", "UNKNOWN").await;
    assert!(row.2.is_some());
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_caller_paces_the_provider_instead_of_buffering_it() {
    use std::sync::atomic::Ordering;
    let _lock = SCHEMA_LOCK.lock().await;
    // The provider emits frames as fast as the connection lets it; the caller reads one and stops reading.
    let provider = provider(Script::Endless { millis: 0 }).await;
    let f = start_with(WorkerLang::Node, Some(provider_broker(provider.addr, 30)), |infrastructure| {
        infrastructure.streams = StreamOptions { write_timeout: Duration::from_millis(700), ..StreamOptions::default() };
    })
    .await
    .unwrap();
    let mut events = stream(&f, "owner", "relay", json!({"prompt":"hi","key":"relay-slow"})).await;
    let _ = events.next(Duration::from_secs(10)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    // The caller's write timed out, the worker was stopped and the provider request closed; the provider was held back until then.
    assert_eq!(provider.closed.load(Ordering::SeqCst), 1);
    wait_for_effect(&f, "relay-slow", "UNKNOWN").await;
    drop(events);
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_undeclared_outbound_call_a_chunk_that_breaks_the_contract_and_missing_configuration_are_refused() {
    let _lock = SCHEMA_LOCK.lock().await;
    // `relayUndeclared` has no `access http.provider`: the ctx call is refused and nothing reaches the provider.
    let provider_ok = provider(Script::Frames(vec![r#"{"t":"x"}"#])).await;
    let f = start_with(WorkerLang::Node, Some(provider_broker(provider_ok.addr, 5)), |_| {}).await.unwrap();
    let frames = stream(&f, "owner", "relayUndeclared", json!({"prompt":"hi","key":"undeclared"})).await.all().await;
    assert_eq!(frames.last().unwrap().1["code"], "WIRE.ACCESS_NOT_DECLARED", "{frames:?}");
    assert!(provider_ok.requests.lock().unwrap().is_empty(), "an undeclared capability never reaches the provider");
    assert!(effect_row(&f, "undeclared").await.is_none());
    f.finish().await;

    // A provider frame whose field breaks the declared chunk type never reaches the caller.
    let bad = provider(Script::Frames(vec![r#"{"t":42}"#])).await;
    let f = start_with(WorkerLang::Node, Some(provider_broker(bad.addr, 5)), |_| {}).await.unwrap();
    let frames = stream(&f, "owner", "relay", json!({"prompt":"hi","key":"bad-frame"})).await.all().await;
    assert!(frames
        .iter()
        .all(|(kind, data)| kind != "chunk" || data["chunk"]["text"].as_str().is_some_and(|t| t.chars().all(|c| c.is_ascii_digit()))));
    assert_eq!(frames.last().unwrap().1["code"], "WIRE.STREAM_CHUNK_INVALID", "{frames:?}");
    f.finish().await;

    // Startup refuses a stream that names an integration the server does not have as a streaming endpoint.
    for broker in [None, Some(fixed_broker())] {
        let error = start_with(WorkerLang::Node, broker, |_| {}).await.err().expect("startup must fail closed");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{error}");
    }
}

fn fixed_broker() -> Arc<aip_execution::integrations::Broker> {
    use aip_execution::integrations::{Broker, EndpointConfig};
    let addr: SocketAddr = "127.0.0.1:9".parse().unwrap();
    Arc::new(
        Broker::new(vec![EndpointConfig {
            name: "provider".into(),
            url: format!("http://{addr}/v1"),
            method: "POST".into(),
            timeout: Duration::from_secs(2),
            max_request_bytes: 1024,
            max_response_bytes: 1024,
            secret_header: None,
            resolved: vec![addr],
            allow_loopback: true,
            allow_private_networks: false,
            circuit_breaker: None,
            oauth: None,
            query: None,
        }])
        .unwrap(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_whose_provider_call_certainly_never_left_may_be_used_again() {
    let _lock = SCHEMA_LOCK.lock().await;
    // Nothing listens on the provider address: the connection is refused, a certain not-sent outcome.
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = dead.local_addr().unwrap();
    drop(dead);
    let f = start_with(WorkerLang::Node, Some(provider_broker(addr, 5)), |_| {}).await.unwrap();
    let frames = stream(&f, "owner", "relay", json!({"prompt":"hi","key":"never-sent"})).await.all().await;
    assert_eq!(frames.last().unwrap().0, "error");
    let row = effect_row(&f, "never-sent").await.unwrap();
    assert_eq!((row.0.as_str(), row.2.as_deref()), ("FAILED", Some("not_sent")), "{row:?}");
    // The provider comes up on the same address; the same key now runs.
    let listener = tokio::net::TcpListener::bind(addr).await;
    if listener.is_ok() {
        drop(listener);
        let provider = provider_on(addr, Script::Frames(vec![r#"{"t":"ok"}"#])).await;
        let frames = stream(&f, "owner", "relay", json!({"prompt":"hi","key":"never-sent"})).await.all().await;
        assert_eq!(frames.last().unwrap().0, "done", "{frames:?}");
        assert_eq!(effect_row(&f, "never-sent").await.unwrap().0, "SUCCEEDED");
        assert_eq!(provider.requests.lock().unwrap().len(), 1);
    }
    f.finish().await;
}
