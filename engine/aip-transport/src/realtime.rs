//! Bounded SSE and WebSocket event delivery over the durable event cursor.

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{future::Future, io, sync::Arc, time::Duration};
use tokio::io::AsyncWriteExt;
use tokio_tungstenite::{
    tungstenite::{
        protocol::{frame::coding::CloseCode, CloseFrame, WebSocketConfig},
        Message,
    },
    WebSocketStream,
};

const MAX_SUBSCRIPTION_BYTES: usize = 16 * 1024;
const MAX_STREAM_LENGTH: usize = 128;
const MAX_CURSOR_LENGTH: usize = 256;
const MAX_AUTH_TOKEN_LENGTH: usize = 4096;
const MAX_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const WS_AUTH_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_TIMEOUT: Duration = crate::server::REQUEST_TIMEOUT;
const CLOSE_TIMEOUT: Duration = Duration::from_millis(250);
const WS_WRITE_BUFFER_BYTES: usize = 4 * 1024;
// Existing event/query SDKs accept text frames up to 256 KiB. The event
// payload alone may be 64 KiB before the event envelope and RFC 6455 header.
// Tungstenite requires room for one encoded frame *before* writing it to
// the socket. Keep the bounded buffer large enough for those existing
// frames, including the write target and a fixed protocol/control allowance.
// This is not an inbound frame limit or a new public result-size contract.
const WS_CLIENT_FRAME_BYTES: usize = 256 * 1024;
const WS_MAX_WRITE_BUFFER_BYTES: usize = WS_CLIENT_FRAME_BYTES + WS_WRITE_BUFFER_BYTES + 256;

#[derive(Clone, Debug)]
pub struct RealTimeOptions {
    pub enabled: bool,
    pub max_connections: usize,
    pub max_lifetime: Duration,
    pub heartbeat_interval: Duration,
    pub poll_interval: Duration,
    /// How often a data subscription re-runs its read when no commit in this process woke it. A commit of this
    /// process wakes it at once; this interval is the safety net for writes the process never saw (another instance, a script).
    pub query_poll_interval: Duration,
}

impl Default for RealTimeOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            max_connections: 32,
            max_lifetime: Duration::from_secs(15 * 60),
            heartbeat_interval: Duration::from_secs(15),
            poll_interval: Duration::from_millis(250),
            query_poll_interval: Duration::from_secs(5),
        }
    }
}

impl RealTimeOptions {
    pub fn validate(&self) -> io::Result<()> {
        if self.max_connections == 0
            || self.max_connections > 1024
            || self.max_lifetime.is_zero()
            || self.max_lifetime > MAX_LIFETIME
            || self.heartbeat_interval.is_zero()
            || self.poll_interval.is_zero()
            || self.poll_interval > self.heartbeat_interval
            || self.query_poll_interval.is_zero()
            || self.query_poll_interval > Duration::from_secs(60 * 60)
        {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid realtime limits"));
        }
        Ok(())
    }
}

/// What a client subscribes to: the events of a stream from a cursor, or the result of a read (`query`).
///
/// A query subscription follows the PoC `subscribe` (D-P24): the whole result is sent first (`snapshot`), then again
/// (`changed`) whenever a re-run as the subscriber gives a different one, so it has no cursor to resume from, and a
/// reconnect starts with a new snapshot. The re-run is the full check of any read: the contract, the principal, the row
/// and field policies. A subscriber who lost access gets an error and the stream ends.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Subscription {
    #[serde(default)]
    pub stream: Option<String>,
    #[serde(default)]
    pub after: Option<String>,
    #[serde(default)]
    pub query: Option<Value>,
    #[serde(rename = "contractFingerprint")]
    pub contract_fingerprint: String,
}

/// The `after` of a query subscription before anything was sent; it is never a digest of a result.
const QUERY_START: &str = "0";

impl Subscription {
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() > MAX_SUBSCRIPTION_BYTES {
            return Err("WIRE.PAYLOAD_TOO_LARGE");
        }
        let subscription: Self = serde_json::from_slice(bytes).map_err(|_| "WIRE.BAD_REQUEST")?;
        if subscription.contract_fingerprint.len() != 64
            || !subscription.contract_fingerprint.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err("WIRE.BAD_REQUEST");
        }
        match (&subscription.stream, &subscription.after, &subscription.query) {
            (Some(stream), Some(after), None) => {
                if stream.is_empty()
                    || stream.len() > MAX_STREAM_LENGTH
                    || stream.chars().any(char::is_control)
                    || after.is_empty()
                    || after.len() > MAX_CURSOR_LENGTH
                    || after.chars().any(char::is_control)
                {
                    return Err("WIRE.BAD_REQUEST");
                }
            }
            // Exactly one of the two kinds, and a query has no cursor.
            (None, None, Some(query)) if query.is_object() => {}
            _ => return Err("WIRE.BAD_REQUEST"),
        }
        Ok(subscription)
    }

    /// Where polling starts: the cursor of an event stream, or "nothing sent yet" for a query.
    fn start(&self) -> String {
        self.after.clone().unwrap_or_else(|| QUERY_START.to_owned())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RealtimeEvent {
    pub cursor: String,
    pub payload: Value,
}

#[derive(Clone, Debug)]
pub(crate) struct EventBatch {
    pub events: Vec<RealtimeEvent>,
    pub cursor: String,
}

pub(crate) type PollError = &'static str;
type PollFuture = std::pin::Pin<Box<dyn Future<Output = Result<EventBatch, PollError>> + Send + 'static>>;
type AuthFuture = std::pin::Pin<Box<dyn Future<Output = Result<Duration, PollError>> + Send + 'static>>;

pub(crate) async fn send_sse_headers(writer: &mut (impl AsyncWriteExt + Unpin), origin: Option<&str>) -> io::Result<()> {
    let origin = origin.map(|origin| format!("access-control-allow-origin: {origin}\r\n")).unwrap_or_default();
    let headers = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream; charset=utf-8\r\ncache-control: no-cache, no-transform\r\nconnection: keep-alive\r\nvary: Origin\r\n{origin}x-accel-buffering: no\r\n\r\n"
    );
    tokio::time::timeout(WRITE_TIMEOUT, async {
        writer.write_all(headers.as_bytes()).await?;
        writer.flush().await
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "slow realtime client"))?
}

/// Changes closer together than this are answered by one re-run of a data subscription.
const QUERY_DEBOUNCE: Duration = Duration::from_millis(100);

/// A query's pending commit notification survives cancellation of the select
/// branch by a heartbeat, an incoming WebSocket frame or a periodic tick.
struct QueryWake {
    receiver: tokio::sync::watch::Receiver<u64>,
    ready_at: Option<tokio::time::Instant>,
}

impl QueryWake {
    fn new(receiver: tokio::sync::watch::Receiver<u64>) -> Self {
        Self { receiver, ready_at: None }
    }
}

/// Resolves when a commit of this process signals a change, for a data subscription; never for an event stream.
async fn wake_signal(wake: &mut Option<QueryWake>) {
    if let Some(wake) = wake.as_mut() {
        if wake.ready_at.is_none() {
            if wake.receiver.changed().await.is_err() {
                return std::future::pending::<()>().await;
            }
            // changed() marks the first notification seen. Persist the debounce
            // deadline before the next await: cancellation must not lose it.
            wake.ready_at = Some(tokio::time::Instant::now() + QUERY_DEBOUNCE);
        }
        tokio::time::sleep_until(wake.ready_at.expect("pending debounce")).await;
        return;
    }
    std::future::pending::<()>().await
}

/// A selected poll (periodic or signaled) answers the notifications known at
/// its start. A commit during that read remains unseen for the next poll.
fn acknowledge_read(wake: &mut Option<QueryWake>) {
    if let Some(wake) = wake.as_mut() {
        wake.receiver.borrow_and_update();
        wake.ready_at = None;
    }
}

fn poll_deadline(deadline: tokio::time::Instant) -> tokio::time::Instant {
    deadline.min(tokio::time::Instant::now() + POLL_TIMEOUT)
}

fn lifetime_with_token(lifetime: Duration, remaining: Option<Duration>) -> Duration {
    remaining.map_or(lifetime, |remaining| lifetime.min(remaining))
}

/// Serves one SSE subscription until its lifetime ends, it fails, or the server starts draining. A drain ends it with a comment
/// frame a client can tell from a failure; the client reconnects (with its last cursor) to another instance.
pub(crate) async fn serve_sse<W, F>(
    writer: &mut W,
    subscription: Subscription,
    options: &RealTimeOptions,
    changes: tokio::sync::watch::Receiver<u64>,
    poll: F,
) -> io::Result<()>
where
    W: AsyncWriteExt + Unpin,
    F: FnMut(&Subscription, &str) -> PollFuture,
{
    tokio::select! {
        result = serve_sse_until_done(writer, subscription, options, changes, poll) => result,
        _ = crate::shutdown::closing() => {
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, write_sse(writer, ": close: server shutdown\n\n")).await;
            Ok(())
        }
    }
}

async fn serve_sse_until_done<W, F>(
    writer: &mut W,
    subscription: Subscription,
    options: &RealTimeOptions,
    changes: tokio::sync::watch::Receiver<u64>,
    mut poll: F,
) -> io::Result<()>
where
    W: AsyncWriteExt + Unpin,
    F: FnMut(&Subscription, &str) -> PollFuture,
{
    let start = tokio::time::Instant::now();
    let deadline = start + options.max_lifetime;
    let mut cursor = subscription.start();
    let query = subscription.query.is_some();
    let mut wake = query.then_some(QueryWake::new(changes));
    let mut polling = tokio::time::interval_at(start, if query { options.query_poll_interval } else { options.poll_interval });
    polling.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut heartbeat = tokio::time::interval_at(start + options.heartbeat_interval, options.heartbeat_interval);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let due = tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                let _ = tokio::time::timeout(CLOSE_TIMEOUT, write_sse(writer, ": close: lifetime limit\n\n")).await;
                return Ok(());
            }
            _ = polling.tick() => true,
            _ = wake_signal(&mut wake) => true,
            _ = heartbeat.tick() => {
                write_sse_before(writer, ": keepalive\n\n", deadline).await?;
                false
            }
        };
        if !due {
            continue;
        }
        // A ready tick can win select even after the lifetime timer.
        if tokio::time::Instant::now() >= deadline {
            return Ok(());
        }
        acknowledge_read(&mut wake);
        let read = tokio::time::timeout_at(poll_deadline(deadline), poll(&subscription, &cursor));
        tokio::pin!(read);
        let result = loop {
            tokio::select! {
                _ = heartbeat.tick() => write_sse_before(writer, ": keepalive\n\n", deadline).await?,
                result = &mut read => break result,
            }
        };
        match result {
            Ok(Ok(batch)) => {
                for event in batch.events {
                    let frame = sse_event(&event);
                    write_sse_before(writer, &frame, deadline).await?;
                    cursor = event.cursor;
                }
                if batch.cursor != cursor {
                    cursor = batch.cursor;
                }
            }
            Ok(Err(code)) => {
                let frame = format!("event: error\ndata: {}\n\n", json!({"code":code}));
                let _ = write_sse_before(writer, &frame, deadline).await;
                return Ok(());
            }
            Err(_) => {
                let frame = if tokio::time::Instant::now() >= deadline {
                    ": close: lifetime limit\n\n".to_owned()
                } else {
                    format!("event: error\ndata: {}\n\n", json!({"code":"WIRE.DB_UNAVAILABLE"}))
                };
                let _ = tokio::time::timeout(CLOSE_TIMEOUT, write_sse(writer, &frame)).await;
                return Ok(());
            }
        }
    }
}

#[allow(clippy::too_many_arguments)] // Explicit authorization and execution context; do not reconstruct it at the callee.
pub(crate) async fn stream_sse<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    subscription: Subscription,
    token: String,
    admitted: crate::auth::Session,
    expected_fingerprint: String,
    facts: Arc<Value>,
    runtime: Arc<crate::server::Runtime>,
    wire: spike_v2_read::id_wire::IdWire,
) -> io::Result<()> {
    let mut options = runtime.infrastructure.realtime.clone();
    options.max_lifetime = lifetime_with_token(options.max_lifetime, Some(Duration::from_millis(admitted.remaining_ms())));
    let changes = runtime.infrastructure.data_changes.subscribe();
    let admitted = Arc::new(admitted);
    let mut poll = |subscription: &Subscription, after: &str| -> PollFuture {
        let (subscription, after, token, fingerprint, facts, runtime) =
            (subscription.clone(), after.to_owned(), token.clone(), expected_fingerprint.clone(), facts.clone(), runtime.clone());
        let admitted = admitted.clone();
        Box::pin(async move { poll_events(runtime, facts, wire, token, fingerprint, subscription, after, admitted).await })
    };
    serve_sse(writer, subscription, &options, changes, &mut poll).await
}

fn sse_event(event: &RealtimeEvent) -> String {
    let mut frame = format!("id: {}\nevent: message\n", event.cursor);
    let data = event.payload.to_string();
    for line in data.lines() {
        frame.push_str("data: ");
        frame.push_str(line);
        frame.push('\n');
    }
    frame.push('\n');
    frame
}

fn valid_cursor(cursor: &str) -> bool {
    !cursor.is_empty() && cursor.len() <= 19 && cursor.bytes().all(|byte| byte.is_ascii_digit()) && cursor.parse::<i64>().is_ok()
}

async fn write_sse_before(writer: &mut (impl AsyncWriteExt + Unpin), frame: &str, deadline: tokio::time::Instant) -> io::Result<()> {
    if tokio::time::Instant::now() >= deadline {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "realtime lifetime expired"));
    }
    tokio::time::timeout_at(deadline, write_sse(writer, frame))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "realtime lifetime expired"))?
}

async fn write_sse(writer: &mut (impl AsyncWriteExt + Unpin), frame: &str) -> io::Result<()> {
    tokio::time::timeout(WRITE_TIMEOUT, async {
        writer.write_all(frame.as_bytes()).await?;
        writer.flush().await
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "slow realtime client"))?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowserAuthFrame {
    #[serde(rename = "type")]
    kind: String,
    token: String,
    /// SEC-02: a browser cannot set `x-aip-tenant` on a WebSocket handshake, so the active tenant is named here, next to the token.
    #[serde(default)]
    tenant: Option<String>,
}

pub(crate) async fn serve_ws<S, A, F>(
    io: S,
    options: &RealTimeOptions,
    changes: tokio::sync::watch::Receiver<u64>,
    header_token: Option<String>,
    header_remaining: Option<Duration>,
    mut authenticate: A,
    mut poll: F,
) -> Result<(), tokio_tungstenite::tungstenite::Error>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    A: FnMut(&str, Option<&str>) -> AuthFuture,
    F: FnMut(&Subscription, &str, &str) -> PollFuture,
{
    let mut config = WebSocketConfig::default();
    config.max_message_size = Some(MAX_SUBSCRIPTION_BYTES);
    config.max_frame_size = Some(MAX_SUBSCRIPTION_BYTES);
    config.max_write_buffer_size = WS_MAX_WRITE_BUFFER_BYTES;
    config.write_buffer_size = WS_WRITE_BUFFER_BYTES;
    let mut socket = WebSocketStream::from_raw_socket(io, tokio_tungstenite::tungstenite::protocol::Role::Server, Some(config)).await;
    let start = tokio::time::Instant::now();
    let mut deadline = start + lifetime_with_token(options.max_lifetime, header_remaining);
    let browser_deadline = (start + WS_AUTH_TIMEOUT).min(deadline);
    let browser_mode = header_token.is_none();
    let token = if let Some(token) = header_token {
        token
    } else {
        let Some(frame) = read_ws_text(&mut socket, browser_deadline).await? else {
            close_ws(&mut socket, "authentication required").await?;
            return Ok(());
        };
        let auth: BrowserAuthFrame = match serde_json::from_str::<BrowserAuthFrame>(&frame) {
            Ok(auth) if auth.kind == "auth" && !auth.token.is_empty() && auth.token.len() <= MAX_AUTH_TOKEN_LENGTH => auth,
            _ => {
                send_ws_error(&mut socket, "WIRE.UNAUTHENTICATED").await?;
                return Ok(());
            }
        };
        if tokio::time::Instant::now() >= browser_deadline {
            close_ws(&mut socket, "authentication required").await?;
            return Ok(());
        }
        match tokio::time::timeout_at(browser_deadline, authenticate(&auth.token, auth.tenant.as_deref())).await {
            Ok(Ok(remaining)) if tokio::time::Instant::now() < browser_deadline => {
                deadline = deadline.min(tokio::time::Instant::now() + lifetime_with_token(options.max_lifetime, Some(remaining)));
            }
            Ok(Err(code)) => {
                send_ws_error(&mut socket, code).await?;
                return Ok(());
            }
            Ok(Ok(_)) | Err(_) => {
                send_ws_error(&mut socket, "WIRE.DB_UNAVAILABLE").await?;
                return Ok(());
            }
        }
        send_ws_before(&mut socket, Message::Text(json!({"type":"authenticated"}).to_string().into()), browser_deadline.min(deadline)).await?;
        auth.token
    };

    let subscription_text = match read_ws_text(&mut socket, browser_deadline.min(deadline)).await? {
        Some(text) => text,
        None => {
            close_ws(&mut socket, "subscription required").await?;
            return Ok(());
        }
    };
    let subscription = if browser_mode { parse_browser_subscription(&subscription_text) } else { Subscription::parse(subscription_text.as_bytes()) };
    let subscription = match subscription {
        Ok(subscription) => subscription,
        Err(code) => {
            send_ws_error(&mut socket, code).await?;
            return Ok(());
        }
    };
    run_ws(&mut socket, subscription, &token, options, changes, deadline, &mut poll).await
}

/// 토큰 없는 브라우저 WebSocket의 슬롯 상태. 인증 전에는 `realtime_preauth`만 쓰고, 인증이 끝나면 `realtime_slots`로 옮긴다.
/// 연결이 어떻게 끝나든(취소 포함) Drop이 쥔 슬롯을 돌려준다.
pub(crate) struct BrowserSlots {
    runtime: Arc<crate::server::Runtime>,
    preauth: std::sync::atomic::AtomicBool,
    main: std::sync::atomic::AtomicBool,
    /// The principal's share of the realtime slots, taken together with the main slot once the auth frame names a principal.
    principal: std::sync::Mutex<Option<crate::slots::PrincipalPermit>>,
}

impl BrowserSlots {
    pub(crate) fn acquire_preauth(runtime: &Arc<crate::server::Runtime>) -> Option<Arc<Self>> {
        runtime.realtime_preauth.try_acquire().ok()?.forget();
        Some(Arc::new(Self { runtime: runtime.clone(), preauth: true.into(), main: false.into(), principal: Default::default() }))
    }

    fn promote(&self, principal: &str) -> bool {
        use std::sync::atomic::Ordering::SeqCst;
        // The principal's share first, so a refused principal does not briefly hold a server-wide slot.
        let Some(share) = self.runtime.principal_slots.realtime.try_acquire(principal) else { return false };
        let Ok(permit) = self.runtime.realtime_slots.try_acquire() else { return false };
        permit.forget();
        *self.principal.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(share);
        self.main.store(true, SeqCst);
        if self.preauth.swap(false, SeqCst) {
            self.runtime.realtime_preauth.add_permits(1);
        }
        true
    }
}

impl Drop for BrowserSlots {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering::SeqCst;
        if self.preauth.swap(false, SeqCst) {
            self.runtime.realtime_preauth.add_permits(1);
        }
        if self.main.swap(false, SeqCst) {
            self.runtime.realtime_slots.add_permits(1);
        }
        self.principal.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
    }
}

/// The check a browser WebSocket's token goes through before it may stream: a live product principal, the per-principal
/// request limit, then the connection slots. Answers how many milliseconds the token still lives.
pub(crate) async fn admit_browser_session(
    runtime: &Arc<crate::server::Runtime>,
    slots: Option<&BrowserSlots>,
    token: &str,
) -> Result<crate::auth::Session, PollError> {
    let provider = runtime.authenticator.as_ref().ok_or("WIRE.UNAUTHENTICATED")?;
    match tokio::time::timeout(crate::server::DB_PREFLIGHT_TIMEOUT, provider.verify_session(token)).await {
        Ok(Ok(session)) if session.remaining_ms() > 0 && session.durable.is_some() => {
            // AUTH-05 (D-2): a browser socket authenticates in its first frame, so its route policy is decided here, with the verified session.
            if !crate::route_policy::allows_route(&runtime.infrastructure.route_policies, Some(&session), crate::admission::Route::Realtime.key()) {
                return Err("WIRE.UNAUTHENTICATED");
            }
            if let Some(admission) = runtime.admission.as_ref() {
                let principal = crate::admission::principal(Some(&session));
                match admission
                    .check(&principal, crate::admission::Route::Realtime, tokio::time::Instant::now() + crate::server::DB_PREFLIGHT_TIMEOUT)
                    .await
                {
                    Ok(crate::admission::Outcome::Allowed) => {}
                    Ok(crate::admission::Outcome::Limited { .. }) => return Err("WIRE.RATE_LIMITED"),
                    Err(_) => return Err("WIRE.DB_UNAVAILABLE"),
                }
            }
            if let Some(slots) = slots {
                if !slots.promote(&crate::admission::principal(Some(&session))) {
                    return Err("WIRE.SERVER_BUSY");
                }
            }
            if session.remaining_ms() == 0 {
                return Err("WIRE.TOKEN_EXPIRED");
            }
            Ok(session)
        }
        Ok(Ok(session)) if session.remaining_ms() > 0 => Err("WIRE.UNAUTHENTICATED"),
        Ok(Ok(_)) | Ok(Err(crate::auth::AuthError::Expired)) => Err("WIRE.TOKEN_EXPIRED"),
        Ok(Err(crate::auth::AuthError::Unavailable)) | Err(_) => Err("WIRE.DB_UNAVAILABLE"),
        Ok(Err(_)) => Err("WIRE.UNAUTHENTICATED"),
    }
}

#[allow(clippy::too_many_arguments)] // Explicit authorization and execution context; do not reconstruct it at the callee.
pub(crate) async fn stream_ws<S>(
    io: S,
    token: Option<String>,
    slots: Option<Arc<BrowserSlots>>,
    admitted: Option<crate::auth::Session>,
    expected_fingerprint: String,
    facts: Arc<Value>,
    runtime: Arc<crate::server::Runtime>,
    wire: spike_v2_read::id_wire::IdWire,
) -> Result<(), tokio_tungstenite::tungstenite::Error>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let options = runtime.infrastructure.realtime.clone();
    let auth_runtime = runtime.clone();
    let header_remaining = admitted.as_ref().map(|session| Duration::from_millis(session.remaining_ms()));
    let admitted = Arc::new(std::sync::Mutex::new(admitted.map(Arc::new)));
    let auth_admitted = admitted.clone();
    let mut authenticate = move |token: &str, tenant: Option<&str>| -> AuthFuture {
        let (token, tenant, runtime, slots, admitted) =
            (token.to_owned(), tenant.map(str::to_owned), auth_runtime.clone(), slots.clone(), auth_admitted.clone());
        Box::pin(async move {
            let session = admit_browser_session(&runtime, slots.as_deref(), &token).await?;
            // SEC-02: the tenant is bound to the connection once, here, after the membership was checked. Every later poll of this
            // connection runs inside that fence and re-asks the question (`poll_events`).
            crate::resolve_tenant(&runtime, Some(&session), tenant.as_deref(), tokio::time::Instant::now() + crate::server::DB_PREFLIGHT_TIMEOUT)
                .await?;
            let remaining = Duration::from_millis(session.remaining_ms());
            *admitted.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::new(session));
            Ok(remaining)
        })
    };
    let mut poll = |subscription: &Subscription, after: &str, token: &str| -> PollFuture {
        let (subscription, after, token, fingerprint, facts, runtime) =
            (subscription.clone(), after.to_owned(), token.to_owned(), expected_fingerprint.clone(), facts.clone(), runtime.clone());
        let admitted = admitted.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
        Box::pin(async move {
            let admitted = admitted.ok_or("WIRE.UNAUTHENTICATED")?;
            poll_events(runtime, facts, wire, token, fingerprint, subscription, after, admitted).await
        })
    };
    let changes = runtime.infrastructure.data_changes.subscribe();
    serve_ws(io, &options, changes, token, header_remaining, &mut authenticate, &mut poll).await
}

async fn read_ws_text<S>(
    socket: &mut WebSocketStream<S>,
    deadline: tokio::time::Instant,
) -> Result<Option<String>, tokio_tungstenite::tungstenite::Error>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    loop {
        if tokio::time::Instant::now() >= deadline {
            return Ok(None);
        }
        match tokio::time::timeout_at(deadline, socket.next()).await {
            Ok(Some(Ok(Message::Text(text)))) if text.len() <= MAX_SUBSCRIPTION_BYTES && tokio::time::Instant::now() < deadline => {
                return Ok(Some(text.to_string()));
            }
            Ok(Some(Ok(Message::Close(_)))) => {
                // Tungstenite has already queued the protocol close reply.
                let _ = tokio::time::timeout(CLOSE_TIMEOUT, socket.flush()).await;
                return Ok(None);
            }
            Ok(Some(Ok(Message::Ping(payload)))) => send_ws_before(socket, Message::Pong(payload), deadline).await?,
            Ok(Some(Ok(_))) | Ok(None) | Err(_) => return Ok(None),
            Ok(Some(Err(error))) => return Err(error),
        }
    }
}

fn parse_browser_subscription(text: &str) -> Result<Subscription, &'static str> {
    if text.len() > MAX_SUBSCRIPTION_BYTES {
        return Err("WIRE.PAYLOAD_TOO_LARGE");
    }
    let mut value: Value = serde_json::from_str(text).map_err(|_| "WIRE.BAD_REQUEST")?;
    if value["type"] != "subscribe" {
        return Err("WIRE.BAD_REQUEST");
    }
    value.as_object_mut().ok_or("WIRE.BAD_REQUEST")?.remove("type");
    Subscription::parse(value.to_string().as_bytes())
}

async fn close_ws<S>(socket: &mut WebSocketStream<S>, reason: &'static str) -> Result<(), tokio_tungstenite::tungstenite::Error>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    best_effort_close(socket, CloseCode::Policy, reason).await;
    Ok(())
}

async fn send_ws_error<S>(socket: &mut WebSocketStream<S>, code: &'static str) -> Result<(), tokio_tungstenite::tungstenite::Error>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let text = json!({"type":"error","code":code}).to_string();
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, send_ws(socket, Message::Text(text.into()))).await;
    close_ws(socket, code).await
}

/// Recheck the existing result-boundary principal and tenant before returning a
/// page containing data. The query/event DB lease has been released before this
/// independent check, so a slow consumer never holds it and a one-slot pool is
/// not asked for a second simultaneous tenant lease.
async fn fence_delivery(
    runtime: &crate::server::Runtime,
    admitted: &crate::auth::Session,
    session: &crate::auth::Session,
    token: &str,
    batch: EventBatch,
) -> Result<EventBatch, PollError> {
    if admitted.remaining_ms() == 0 || session.remaining_ms() == 0 {
        return Err("WIRE.TOKEN_EXPIRED");
    }
    if !batch.events.is_empty() {
        let deadline = tokio::time::Instant::now() + crate::server::DB_PREFLIGHT_TIMEOUT;
        crate::recheck_read_principal(runtime, None, Some(admitted), token, deadline).await.map_err(|(code, _)| code)?;
        crate::recheck_tenant(runtime, deadline).await?;
        if admitted.remaining_ms() == 0 || session.remaining_ms() == 0 {
            return Err("WIRE.TOKEN_EXPIRED");
        }
    }
    Ok(batch)
}

#[allow(clippy::too_many_arguments)] // Explicit authorization and execution context; do not reconstruct it at the callee.
async fn poll_events(
    runtime: Arc<crate::server::Runtime>,
    facts: Arc<Value>,
    wire: spike_v2_read::id_wire::IdWire,
    token: String,
    expected_fingerprint: String,
    subscription: Subscription,
    after: String,
    admitted: Arc<crate::auth::Session>,
) -> Result<EventBatch, PollError> {
    if subscription.contract_fingerprint != expected_fingerprint {
        return Err("WIRE.CONTRACT_MISMATCH");
    }
    let provider = runtime.authenticator.as_ref().ok_or("WIRE.UNAUTHENTICATED")?;
    let session = match tokio::time::timeout(crate::server::DB_PREFLIGHT_TIMEOUT, provider.verify_session(&token)).await {
        Ok(Ok(session)) if session.remaining_ms() > 0 => session,
        Ok(Ok(_)) | Ok(Err(crate::auth::AuthError::Expired)) => return Err("WIRE.TOKEN_EXPIRED"),
        Ok(Err(crate::auth::AuthError::Unavailable)) | Err(_) => return Err("WIRE.DB_UNAVAILABLE"),
        Ok(Err(_)) => return Err("WIRE.UNAUTHENTICATED"),
    };
    // A live token may be mapped to a different actor after admission.
    // Never switch a connection (or its slot and cursor) to that identity.
    if admitted.remaining_ms() == 0 {
        return Err("WIRE.TOKEN_EXPIRED");
    }
    if !crate::same_write_principal(&admitted, &session) {
        return Err("WIRE.UNAUTHENTICATED");
    }
    // SEC-02: a connection bound to a tenant ends, with a reason, when that tenant no longer has this member. The fence alone would
    // keep the stream open and merely answer with nothing.
    crate::recheck_tenant(&runtime, tokio::time::Instant::now() + crate::server::DB_PREFLIGHT_TIMEOUT).await?;
    if let Some(query) = &subscription.query {
        let batch = poll_query(&runtime, &facts, wire, &session, query, &after).await?;
        return fence_delivery(&runtime, &admitted, &session, &token, batch).await;
    }
    let stream = subscription.stream.as_deref().ok_or("WIRE.BAD_REQUEST")?;
    let response = crate::durable::read_events(&runtime, &facts, wire, &session, stream, &after, 100).await;
    if admitted.remaining_ms() == 0 || session.remaining_ms() == 0 {
        return Err("WIRE.TOKEN_EXPIRED");
    }
    if response["ok"] != true {
        return Err(match response["code"].as_str() {
            Some("WIRE.CURSOR_EXPIRED") => "WIRE.CURSOR_EXPIRED",
            Some("WIRE.BAD_VALUE") => "WIRE.BAD_VALUE",
            Some("WIRE.TOKEN_EXPIRED") => "WIRE.TOKEN_EXPIRED",
            Some("WIRE.DEPLOYMENT_CHANGED") => "WIRE.DEPLOYMENT_CHANGED",
            Some("WIRE.UNAUTHENTICATED") => "WIRE.UNAUTHENTICATED",
            Some("WIRE.NOT_EXPOSED") => "WIRE.NOT_EXPOSED",
            Some("WIRE.NOT_AVAILABLE") => "WIRE.NOT_AVAILABLE",
            Some("WIRE.CONTRACT_MISMATCH") => "WIRE.CONTRACT_MISMATCH",
            _ => "WIRE.DB_UNAVAILABLE",
        });
    }
    let batch = decode_event_batch(&response, &after)?;
    fence_delivery(&runtime, &admitted, &session, &token, batch).await
}

/// Reject a malformed page before any frame is written. A page cursor is
/// never allowed to silently advance beyond the last delivered event.
fn decode_event_batch(response: &Value, after: &str) -> Result<EventBatch, PollError> {
    let invalid = "WIRE.DB_UNAVAILABLE";
    let mut expected = after.parse::<i64>().map_err(|_| invalid)?;
    let cursor = response["cursor"].as_str().filter(|cursor| valid_cursor(cursor)).ok_or(invalid)?;
    let rows = response["events"].as_array().filter(|rows| rows.len() <= 100).ok_or(invalid)?;
    let mut events = Vec::with_capacity(rows.len());
    for row in rows {
        let next = row["cursor"].as_str().filter(|cursor| valid_cursor(cursor)).ok_or(invalid)?;
        expected = expected.checked_add(1).ok_or(invalid)?;
        if next.parse::<i64>().ok() != Some(expected) || next != expected.to_string() {
            return Err(invalid);
        }
        let payload = row.get("payload").ok_or(invalid)?.clone();
        events.push(RealtimeEvent { cursor: next.to_owned(), payload });
    }
    if cursor != expected.to_string() || events.last().is_some_and(|event| event.cursor != cursor) {
        return Err(invalid);
    }
    Ok(EventBatch { events, cursor: cursor.to_owned() })
}

/// One run of a data subscription: the result as the subscriber sees it now. It is sent when it differs from the last one
/// sent (`after` is the digest of that one, or `QUERY_START`), as the whole result, so a client never applies a diff.
async fn poll_query(
    runtime: &Arc<crate::server::Runtime>,
    facts: &Value,
    wire: spike_v2_read::id_wire::IdWire,
    session: &crate::auth::Session,
    query: &Value,
    after: &str,
) -> Result<EventBatch, PollError> {
    let rows = crate::durable::read_as_subscriber(runtime, facts, wire, session, query).await?;
    let digest = spike_v1_fixture::digest(&rows);
    if digest == after {
        return Ok(EventBatch { events: Vec::new(), cursor: after.to_owned() });
    }
    let kind = if after == QUERY_START { "snapshot" } else { "changed" };
    Ok(EventBatch { events: vec![RealtimeEvent { cursor: digest.clone(), payload: json!({"type":kind,"rows":rows}) }], cursor: digest })
}

/// Runs one WebSocket subscription. A server drain closes it with "going away" (1001), the code a client treats as "reconnect".
async fn run_ws<S, F>(
    socket: &mut WebSocketStream<S>,
    subscription: Subscription,
    token: &str,
    options: &RealTimeOptions,
    changes: tokio::sync::watch::Receiver<u64>,
    deadline: tokio::time::Instant,
    poll: &mut F,
) -> Result<(), tokio_tungstenite::tungstenite::Error>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    F: FnMut(&Subscription, &str, &str) -> PollFuture,
{
    tokio::select! {
        result = run_ws_until_done(socket, subscription, token, options, changes, deadline, poll) => result,
        _ = crate::shutdown::closing() => {
            best_effort_close(socket, CloseCode::Away, "server shutdown").await;
            Ok(())
        }
    }
}

async fn run_ws_until_done<S, F>(
    socket: &mut WebSocketStream<S>,
    subscription: Subscription,
    token: &str,
    options: &RealTimeOptions,
    changes: tokio::sync::watch::Receiver<u64>,
    deadline: tokio::time::Instant,
    poll: &mut F,
) -> Result<(), tokio_tungstenite::tungstenite::Error>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    F: FnMut(&Subscription, &str, &str) -> PollFuture,
{
    let start = tokio::time::Instant::now();
    let mut cursor = subscription.start();
    let query = subscription.query.is_some();
    let mut wake = query.then_some(QueryWake::new(changes));
    let mut polling = tokio::time::interval_at(start, if query { options.query_poll_interval } else { options.poll_interval });
    polling.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut heartbeat = tokio::time::interval_at(start + options.heartbeat_interval, options.heartbeat_interval);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_pong = start;
    loop {
        let due = tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                best_effort_close(socket, CloseCode::Away, "lifetime limit").await;
                return Ok(());
            }
            _ = heartbeat.tick() => {
                if !ws_heartbeat(socket, options, last_pong, deadline).await? { return Ok(()); }
                false
            }
            incoming = socket.next() => {
                if !ws_incoming(socket, incoming, &mut last_pong, deadline).await? { return Ok(()); }
                false
            }
            _ = polling.tick() => true,
            _ = wake_signal(&mut wake) => true,
        };
        if !due {
            continue;
        }
        if tokio::time::Instant::now() >= deadline {
            best_effort_close(socket, CloseCode::Away, "lifetime limit").await;
            return Ok(());
        }
        acknowledge_read(&mut wake);
        // A connection close drops the pinned read and its owned DB lease.
        let read = tokio::time::timeout_at(poll_deadline(deadline), poll(&subscription, &cursor, token));
        tokio::pin!(read);
        let result = loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => {
                    best_effort_close(socket, CloseCode::Away, "lifetime limit").await;
                    return Ok(());
                }
                _ = heartbeat.tick() => {
                    if !ws_heartbeat(socket, options, last_pong, deadline).await? { return Ok(()); }
                }
                incoming = socket.next() => {
                    if !ws_incoming(socket, incoming, &mut last_pong, deadline).await? { return Ok(()); }
                }
                result = &mut read => break result,
            }
        };
        match result {
            Ok(Ok(batch)) => {
                for event in batch.events {
                    let text = json!({"type":"event", "cursor":event.cursor, "payload":event.payload}).to_string();
                    send_ws_before(socket, Message::Text(text.into()), deadline).await?;
                    cursor = event.cursor;
                }
                if batch.cursor != cursor {
                    cursor = batch.cursor;
                }
            }
            Ok(Err(code)) => {
                send_ws_error(socket, code).await?;
                return Ok(());
            }
            Err(_) => {
                if tokio::time::Instant::now() >= deadline {
                    best_effort_close(socket, CloseCode::Away, "lifetime limit").await;
                } else {
                    send_ws_error(socket, "WIRE.DB_UNAVAILABLE").await?;
                }
                return Ok(());
            }
        }
    }
}

type WsError = tokio_tungstenite::tungstenite::Error;

async fn ws_incoming<S>(
    socket: &mut WebSocketStream<S>,
    incoming: Option<Result<Message, WsError>>,
    last_pong: &mut tokio::time::Instant,
    deadline: tokio::time::Instant,
) -> Result<bool, WsError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    match incoming {
        None => Ok(false),
        Some(Err(error)) => Err(error),
        Some(Ok(Message::Close(_))) => {
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, socket.flush()).await;
            Ok(false)
        }
        Some(Ok(Message::Ping(payload))) => {
            send_ws_before(socket, Message::Pong(payload), deadline).await?;
            Ok(true)
        }
        Some(Ok(Message::Pong(_))) => {
            *last_pong = tokio::time::Instant::now();
            Ok(true)
        }
        Some(Ok(_)) => {
            best_effort_close(socket, CloseCode::Policy, "one subscription per connection").await;
            Ok(false)
        }
    }
}

async fn ws_heartbeat<S>(
    socket: &mut WebSocketStream<S>,
    options: &RealTimeOptions,
    last_pong: tokio::time::Instant,
    deadline: tokio::time::Instant,
) -> Result<bool, WsError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    if last_pong.elapsed() > options.heartbeat_interval.saturating_mul(2) {
        best_effort_close(socket, CloseCode::Away, "heartbeat timeout").await;
        return Ok(false);
    }
    send_ws_before(socket, Message::Ping(Vec::new().into()), deadline).await?;
    Ok(true)
}

async fn best_effort_close<S>(socket: &mut WebSocketStream<S>, code: CloseCode, reason: &'static str)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, send_ws(socket, Message::Close(Some(CloseFrame { code, reason: reason.into() })))).await;
}

async fn send_ws_before<S>(socket: &mut WebSocketStream<S>, message: Message, deadline: tokio::time::Instant) -> Result<(), WsError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let expired = || WsError::Io(io::Error::new(io::ErrorKind::TimedOut, "realtime lifetime expired"));
    if tokio::time::Instant::now() >= deadline {
        return Err(expired());
    }
    tokio::time::timeout_at(deadline, send_ws(socket, message)).await.map_err(|_| expired())?
}

async fn send_ws<S>(socket: &mut WebSocketStream<S>, message: Message) -> Result<(), tokio_tungstenite::tungstenite::Error>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    tokio::time::timeout(WRITE_TIMEOUT, socket.send(message))
        .await
        .map_err(|_| tokio_tungstenite::tungstenite::Error::Io(io::Error::new(io::ErrorKind::TimedOut, "slow realtime client")))?
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio_tungstenite::tungstenite::protocol::Role;

    fn subscription() -> Subscription {
        Subscription::parse(json!({"stream":"notifications","after":"0","contractFingerprint":"a".repeat(64)}).to_string().as_bytes()).unwrap()
    }

    #[test]
    fn event_batch_rejects_gaps_missing_payload_and_unseen_checkpoints() {
        let event = |cursor: &str| json!({"cursor":cursor,"payload":null});
        for page in [
            json!({"cursor":"3","events":[event("2")]}),
            json!({"cursor":"3","events":[event("3")]}),
            json!({"cursor":"2","events":[event("2"),event("2")]}),
            json!({"cursor":"2","events":[{"cursor":"2"}]}),
            json!({"cursor":"2","events":[]}),
            json!({"cursor":"01","events":[]}),
            json!({"cursor":"02","events":[event("2")]}),
            json!({"cursor":"9223372036854775808","events":[]}),
        ] {
            assert!(decode_event_batch(&page, "1").is_err(), "{page}");
        }
        assert_eq!(decode_event_batch(&json!({"cursor":"1","events":[]}), "1").unwrap().cursor, "1");
        let page = json!({"cursor":"3","events":[event("2"),event("3")]});
        assert_eq!(decode_event_batch(&page, "1").unwrap().events.len(), 2);
        let page = json!({"cursor":"9223372036854775807","events":[event("9223372036854775807")]});
        assert_eq!(decode_event_batch(&page, "9223372036854775806").unwrap().cursor, "9223372036854775807");
    }

    #[tokio::test]
    async fn cancellation_of_a_debounce_wait_does_not_discard_its_commit() {
        let (changes, receiver) = tokio::sync::watch::channel(0u64);
        let mut wake = Some(QueryWake::new(receiver));
        changes.send(1).unwrap();

        // The first notification is seen, but the select branch is cancelled
        // for another frame/tick before the debounce deadline.
        let mut interrupted = Box::pin(wake_signal(&mut wake));
        assert!(futures_util::poll!(&mut interrupted).is_pending());
        drop(interrupted);
        assert!(wake.as_ref().unwrap().ready_at.is_some());
        tokio::time::timeout(Duration::from_secs(1), wake_signal(&mut wake)).await.unwrap();

        // A periodic read that wins the select may consume an already known
        // commit. A subsequent commit, during that read, is still unseen.
        changes.send(2).unwrap();
        acknowledge_read(&mut wake);
        assert_eq!(wake.as_ref().unwrap().ready_at, None);
        assert!(!wake.as_ref().unwrap().receiver.has_changed().unwrap());
        changes.send(3).unwrap();
        tokio::time::timeout(Duration::from_secs(1), wake_signal(&mut wake)).await.unwrap();
        acknowledge_read(&mut wake);
        assert!(!wake.as_ref().unwrap().receiver.has_changed().unwrap());
    }

    #[test]
    fn token_lifetime_can_only_shorten_a_connection() {
        let lifetime = Duration::from_secs(60);
        assert_eq!(lifetime_with_token(lifetime, None), lifetime);
        assert_eq!(lifetime_with_token(lifetime, Some(Duration::ZERO)), Duration::ZERO);
        assert_eq!(lifetime_with_token(lifetime, Some(Duration::from_secs(10))), Duration::from_secs(10));
        assert_eq!(lifetime_with_token(lifetime, Some(Duration::from_secs(90))), lifetime);
    }

    #[tokio::test]
    async fn expired_connections_do_not_start_new_polls_or_accept_buffered_subscription() {
        let (_changes, changes) = tokio::sync::watch::channel(0);
        let options = RealTimeOptions { max_lifetime: Duration::ZERO, ..Default::default() };
        let mut writer = Vec::new();
        let mut poll = |_: &Subscription, _: &str| -> PollFuture { panic!("expired SSE started a poll") };
        serve_sse(&mut writer, subscription(), &options, changes.clone(), &mut poll).await.unwrap();

        let (client_io, server_io) = tokio::io::duplex(4096);
        let mut client = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
        let mut server = WebSocketStream::from_raw_socket(server_io, Role::Server, None).await;
        client.send(Message::Text("{}".into())).await.unwrap();
        let deadline = tokio::time::Instant::now();
        assert!(read_ws_text(&mut server, deadline).await.unwrap().is_none());
        let mut poll = |_: &Subscription, _: &str, _: &str| -> PollFuture { panic!("expired WebSocket started a poll") };
        run_ws(&mut server, subscription(), "token", &options, changes, deadline, &mut poll).await.unwrap();
    }

    /// FINAL-06: a drain ends an open stream with a close the client reads as "reconnect", while a poll is still pending.
    #[tokio::test]
    async fn a_server_drain_closes_sse_and_websocket_streams_for_reconnect() {
        let drain = crate::shutdown::Drain::default();
        let (_changes, changes) = tokio::sync::watch::channel(0);
        let options = RealTimeOptions { max_lifetime: Duration::from_secs(30), ..Default::default() };

        let (mut client, server) = tokio::io::duplex(4096);
        let sse = tokio::spawn(crate::shutdown::scope(drain.clone(), {
            let (changes, options) = (changes.clone(), options.clone());
            async move {
                let mut writer = server;
                let mut poll = |_: &Subscription, _: &str| -> PollFuture { Box::pin(std::future::pending()) };
                serve_sse(&mut writer, subscription(), &options, changes, &mut poll).await
            }
        }));
        let (client_io, server_io) = tokio::io::duplex(4096);
        let ws = tokio::spawn(crate::shutdown::scope(drain.clone(), async move {
            let mut socket = WebSocketStream::from_raw_socket(server_io, Role::Server, None).await;
            let mut poll = |_: &Subscription, _: &str, _: &str| -> PollFuture { Box::pin(std::future::pending()) };
            let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
            run_ws(&mut socket, subscription(), "token", &options, changes, deadline, &mut poll).await
        }));
        let mut websocket = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!sse.is_finished() && !ws.is_finished(), "streams stay open until the drain");
        drain.begin();
        sse.await.unwrap().unwrap();
        ws.await.unwrap().unwrap();
        let mut text = String::new();
        tokio::io::AsyncReadExt::read_to_string(&mut client, &mut text).await.unwrap();
        assert!(text.contains(": close: server shutdown"), "{text:?}");
        match websocket.next().await {
            Some(Ok(Message::Close(Some(frame)))) => {
                assert_eq!(frame.code, CloseCode::Away);
                assert_eq!(frame.reason.as_str(), "server shutdown");
            }
            other => panic!("expected a going-away close, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn slow_sse_frame_cannot_extend_connection_lifetime() {
        let (_reader, mut writer) = tokio::io::duplex(1);
        let deadline = tokio::time::Instant::now() + Duration::from_millis(30);
        let result = tokio::time::timeout(Duration::from_secs(1), write_sse_before(&mut writer, "data: {}\n\n", deadline)).await.unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    #[tokio::test]
    async fn websocket_services_ping_and_drops_pending_poll_on_peer_close() {
        struct PollDrop(Arc<AtomicBool>);
        impl Drop for PollDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let (client_io, server_io) = tokio::io::duplex(4096);
        let (entered, ready) = tokio::sync::oneshot::channel();
        let dropped = Arc::new(AtomicBool::new(false));
        let observed = dropped.clone();
        let server = tokio::spawn(async move {
            let options = RealTimeOptions { max_lifetime: Duration::from_secs(3), ..Default::default() };
            let (_changes, changes) = tokio::sync::watch::channel(0);
            let mut socket = WebSocketStream::from_raw_socket(server_io, Role::Server, None).await;
            let mut entered = Some(entered);
            let mut poll = move |_: &Subscription, _: &str, _: &str| -> PollFuture {
                let entered = entered.take();
                let observed = observed.clone();
                Box::pin(async move {
                    let _guard = PollDrop(observed);
                    if let Some(entered) = entered {
                        let _ = entered.send(());
                    }
                    std::future::pending().await
                })
            };
            let deadline = tokio::time::Instant::now() + options.max_lifetime;
            run_ws(&mut socket, subscription(), "token", &options, changes, deadline, &mut poll).await
        });
        let mut client = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
        tokio::time::timeout(Duration::from_secs(1), ready).await.unwrap().unwrap();
        client.send(Message::Ping(vec![1, 2, 3].into())).await.unwrap();
        let pong = tokio::time::timeout(Duration::from_secs(1), client.next()).await.unwrap().unwrap().unwrap();
        assert!(matches!(pong, Message::Pong(payload) if payload.as_ref() == [1u8, 2, 3]));
        client.send(Message::Close(None)).await.unwrap();
        let close = tokio::time::timeout(Duration::from_secs(1), client.next()).await.unwrap();
        assert!(matches!(close, Some(Ok(Message::Close(_)))));
        tokio::time::timeout(Duration::from_secs(1), server).await.unwrap().unwrap().unwrap();
        assert!(dropped.load(Ordering::SeqCst));
    }
    // Independent existing SDK frame maximum; the test does not derive its
    // acceptance boundary from the server buffer under test.
    const EXISTING_CLIENT_FRAME_BYTES: usize = 256 * 1024;

    /// Real duplex protocol, not a mocked send function. The normal server
    /// configuration must carry already-legal wire frames with a 4 KiB peer.
    async fn configured_ws<F>(
        options: RealTimeOptions,
        poll: F,
    ) -> (WebSocketStream<tokio::io::DuplexStream>, tokio::task::JoinHandle<Result<(), WsError>>)
    where
        F: FnMut(&Subscription, &str, &str) -> PollFuture + Send + 'static,
    {
        let (client_io, server_io) = tokio::io::duplex(4096);
        let server = tokio::spawn(async move {
            let (_changes, changes) = tokio::sync::watch::channel(0);
            serve_ws(
                server_io, &options, changes, Some("header-fixture".into()), None,
                |_: &str, _: Option<&str>| -> AuthFuture { panic!("header fixture must not authenticate a browser frame") },
                poll,
            ).await
        });
        (WebSocketStream::from_raw_socket(client_io, Role::Client, None).await, server)
    }

    async fn protocol_json(client: &mut WebSocketStream<tokio::io::DuplexStream>) -> Value {
        let message = tokio::time::timeout(Duration::from_secs(2), client.next()).await.unwrap().unwrap().unwrap();
        match message {
            Message::Text(text) => serde_json::from_str(text.as_str()).unwrap(),
            other => panic!("expected complete text frame, got {other:?}"),
        }
    }

    async fn protocol_close(
        client: &mut WebSocketStream<tokio::io::DuplexStream>,
        server: tokio::task::JoinHandle<Result<(), WsError>>,
    ) {
        client.send(Message::Close(None)).await.unwrap();
        let closed = tokio::time::timeout(Duration::from_secs(2), client.next()).await.unwrap();
        assert!(matches!(closed, Some(Ok(Message::Close(_)))), "{closed:?}");
        tokio::time::timeout(Duration::from_secs(2), server).await.unwrap().unwrap().unwrap();
    }

    #[tokio::test]
    async fn configured_websocket_delivers_maximum_event_and_resumes_after_its_cursor() {
        use aip_execution::events::{Event, Page, MAX_PAYLOAD_BYTES};
        let payload = json!("x".repeat(MAX_PAYLOAD_BYTES - 2));
        assert_eq!(payload.to_string().len(), MAX_PAYLOAD_BYTES);
        for (start, next, expected) in [("0", "1", payload), ("1", "2", json!({"replayed":true}))] {
            let expected_frame = json!({"type":"event","cursor":next,"payload":expected});
            if start == "0" {
                assert!(expected_frame.to_string().len() > MAX_PAYLOAD_BYTES, "the legal payload needs envelope space");
            }
            let (mut client, server) = configured_ws(RealTimeOptions { max_lifetime: Duration::from_secs(5), ..Default::default() }, {
                let expected = expected.clone();
                move |sub: &Subscription, after: &str, _: &str| -> PollFuture {
                    assert_eq!(sub.stream.as_deref(), Some("notifications"));
                    let page = if after == start {
                        Page { events: vec![Event { cursor: next.into(), idempotency_key: format!("event-{next}"), payload: expected.clone() }], next_cursor: next.into() }
                    } else {
                        assert_eq!(after, next, "no silent or skipped cursor");
                        Page { events: vec![], next_cursor: next.into() }
                    };
                    let batch = decode_event_batch(&page.wire_success(), after);
                    Box::pin(async move { batch })
                }
            }).await;
            client.send(Message::Text(json!({"stream":"notifications","after":start,"contractFingerprint":"a".repeat(64)}).to_string().into())).await.unwrap();
            let actual = protocol_json(&mut client).await;
            assert_eq!(actual, expected_frame);
            protocol_close(&mut client, server).await;
        }
    }

    #[tokio::test]
    async fn configured_websocket_delivers_query_snapshot_at_existing_client_frame_bound() {
        let empty = json!({"type":"event","cursor":"a".repeat(64),"payload":{"type":"snapshot","rows":[{"label":""}]}});
        let rows = json!([{"label":"q".repeat(EXISTING_CLIENT_FRAME_BYTES - empty.to_string().len())}]);
        let digest = spike_v1_fixture::digest(&rows);
        let payload = json!({"type":"snapshot","rows":rows});
        let frame = json!({"type":"event","cursor":digest,"payload":payload});
        assert_eq!(frame.to_string().len(), EXISTING_CLIENT_FRAME_BYTES);
        let (mut client, server) = configured_ws(RealTimeOptions { max_lifetime: Duration::from_secs(5), ..Default::default() }, {
            let (digest, payload) = (digest.clone(), payload.clone());
            move |sub: &Subscription, after: &str, _: &str| -> PollFuture {
                assert_eq!(sub.query.as_ref(), Some(&json!({"read":"Note"})));
                let batch = if after == QUERY_START {
                    EventBatch { events: vec![RealtimeEvent { cursor: digest.clone(), payload: payload.clone() }], cursor: digest.clone() }
                } else {
                    assert_eq!(after, digest);
                    EventBatch { events: vec![], cursor: digest.clone() }
                };
                Box::pin(async move { Ok(batch) })
            }
        }).await;
        client.send(Message::Text(json!({"query":{"read":"Note"},"contractFingerprint":"a".repeat(64)}).to_string().into())).await.unwrap();
        assert_eq!(protocol_json(&mut client).await, frame);
        protocol_close(&mut client, server).await;
    }

    #[tokio::test]
    async fn configured_websocket_large_valid_frame_still_obeys_slow_peer_and_inbound_limits() {
        let (entered, ready) = tokio::sync::oneshot::channel();
        let (mut client, server) = configured_ws(RealTimeOptions { max_lifetime: Duration::from_millis(500), ..Default::default() }, {
            let payload = json!("y".repeat(aip_execution::events::MAX_PAYLOAD_BYTES - 2));
            let mut entered = Some(entered);
            move |_: &Subscription, _: &str, _: &str| -> PollFuture {
                let entered = entered.take().expect("one blocked poll");
                let batch = EventBatch { events: vec![RealtimeEvent { cursor: "1".into(), payload: payload.clone() }], cursor: "1".into() };
                Box::pin(async move { let _ = entered.send(()); Ok(batch) })
            }
        }).await;
        client.send(Message::Text(json!({"stream":"notifications","after":"0","contractFingerprint":"a".repeat(64)}).to_string().into())).await.unwrap();
        tokio::time::timeout(Duration::from_secs(1), ready).await.unwrap().unwrap();
        // The peer does not read its 4 KiB pipe. The legitimate frame fits
        // the bounded write buffer, but cannot bypass the lifetime deadline.
        let result = tokio::time::timeout(Duration::from_secs(2), server).await.unwrap().unwrap();
        assert!(matches!(result, Err(WsError::Io(ref error)) if error.kind() == io::ErrorKind::TimedOut), "{result:?}");
        drop(client);

        let (mut client, server) = configured_ws(RealTimeOptions { max_lifetime: Duration::from_secs(3), ..Default::default() },
            |_: &Subscription, _: &str, _: &str| -> PollFuture { panic!("oversized inbound message started a query") }).await;
        let oversized = "x".repeat(MAX_SUBSCRIPTION_BYTES + 1);
        // A peer may be reset while writing the remainder after its invalid
        // frame length has already been rejected by the server.
        let _ = tokio::time::timeout(Duration::from_secs(2), client.send(Message::Text(oversized.into()))).await;
        let result = tokio::time::timeout(Duration::from_secs(2), server).await.unwrap().unwrap();
        assert!(matches!(result, Err(WsError::Capacity(_))), "{result:?}");
    }

}
