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
        None,
        false,
        infrastructure,
    )
    .await
    .unwrap();
    Fixture { server, db, schema, fingerprint, _cleanup: cleanup }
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
