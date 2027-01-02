//! Bounded private Engine.IO v4 / Socket.IO WebSocket transport.
//!
//! The supported subset is the main namespace, CONNECT authentication,
//! plain non-binary events with acknowledgements, ping/pong and disconnect.
//! No HTTP long polling or upgrade. The caller injects application event
//! dispatch and the acknowledgement body; this core owns only the transport
//! parsing, authenticated connection lifetime and delivery boundary.

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::{future::Future, time::Duration};
use tokio_tungstenite::{
    tungstenite::{
        protocol::{frame::coding::CloseCode, CloseFrame, WebSocketConfig},
        Message,
    },
    WebSocketStream,
};

/// Largest `auth.token`, the same bound the first-frame authentication of `/events/socket` uses.
pub(crate) const MAX_AUTH_TOKEN_LENGTH: usize = 4096;

#[derive(Clone, Debug)]
pub struct SocketIoOptions {
    /// Largest Engine.IO packet (one WebSocket message), also advertised to the client as `maxPayload`.
    pub max_packet_bytes: usize,
    pub ping_interval: Duration,
    pub ping_timeout: Duration,
    /// How long a connection may stay without a completed CONNECT (including the token check).
    pub connect_timeout: Duration,
    pub max_lifetime: Duration,
}

impl Default for SocketIoOptions {
    fn default() -> Self {
        Self {
            max_packet_bytes: 512 * 1024,
            ping_interval: Duration::from_secs(25),
            ping_timeout: Duration::from_secs(20),
            connect_timeout: Duration::from_secs(5),
            max_lifetime: Duration::from_secs(6 * 60 * 60),
        }
    }
}

impl SocketIoOptions {
    pub fn validate(&self) -> std::io::Result<()> {
        let second = Duration::from_secs(1);
        if !(1024..=8 * 1024 * 1024).contains(&self.max_packet_bytes)
            || !(second..=Duration::from_secs(10 * 60)).contains(&self.ping_interval)
            || !(second..=Duration::from_secs(10 * 60)).contains(&self.ping_timeout)
            || !(second..=Duration::from_secs(60)).contains(&self.connect_timeout)
            || !(second..=Duration::from_secs(24 * 60 * 60)).contains(&self.max_lifetime)
        {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid socketio limits"));
        }
        Ok(())
    }
}

/// True for the request target of an Engine.IO v4 WebSocket-only connection: `/socket.io/?EIO=4&transport=websocket`.
/// Long polling (`transport=polling`), a session id and any other parameter are not served.
pub(crate) fn is_websocket_target(target: &str) -> bool {
    let Some(query) = target.strip_prefix("/socket.io/?") else { return false };
    let (mut version, mut transport, mut stamp) = (false, false, false);
    for pair in query.split('&') {
        match pair.split_once('=') {
            Some(("EIO", "4")) if !version => version = true,
            Some(("transport", "websocket")) if !transport => transport = true,
            Some(("t", value))
                if !stamp && !value.is_empty() && value.len() <= 32 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') =>
            {
                stamp = true
            }
            _ => return false,
        }
    }
    version && transport
}

/// True when the request target addresses the Socket.IO endpoint at all, whatever its query.
pub(crate) fn is_endpoint(target: &str) -> bool {
    target == "/socket.io/" || target.starts_with("/socket.io/?")
}

pub(crate) type AdmitFuture = std::pin::Pin<Box<dyn Future<Output = Result<Duration, &'static str>> + Send + 'static>>;
pub(crate) type EventFuture = std::pin::Pin<Box<dyn Future<Output = EventReply> + Send + 'static>>;

/// An already parsed non-binary event; application argument validation is
/// owned by the injected handler. The authenticated token and minted sid are
/// passed separately, never derived from arguments.
pub(crate) struct EventRequest {
    pub name: String,
    pub arguments: Vec<Value>,
}

/// The handler owns its acknowledgement envelope. A terminal policy failure
/// may send that envelope once and then close; an elapsed lifetime sends no
/// acknowledgement because the handler may already have committed.
pub(crate) enum EventReply {
    Acknowledge(Value),
    CloseAfterAck { body: Value, code: &'static str },
}

#[derive(Debug, PartialEq)]
pub(crate) enum Packet {
    Connect { namespace: String, auth: Option<Value> },
    Disconnect,
    Event { namespace: String, ack: Option<u64>, args: Vec<Value> },
}

/// Splits `[/namespace,]rest`. A namespace without a payload has no trailing comma (`0/admin`).
fn split_namespace(text: &str) -> (String, &str) {
    if !text.starts_with('/') {
        return ("/".to_owned(), text);
    }
    match text.split_once(',') {
        Some((namespace, rest)) => (namespace.to_owned(), rest),
        None => (text.to_owned(), ""),
    }
}

/// Decodes the Socket.IO packet inside an Engine.IO `message`. Binary packet types and the ones only a server sends are errors.
pub(crate) fn parse_packet(text: &str) -> Result<Packet, &'static str> {
    let Some(kind) = text.bytes().next() else { return Err("empty packet") };
    let rest = text.get(1..).ok_or("packet type must be ASCII")?;
    match kind {
        b'0' => {
            let (namespace, payload) = split_namespace(rest);
            let auth = if payload.is_empty() {
                None
            } else {
                let value: Value = serde_json::from_str(payload).map_err(|_| "CONNECT payload is not JSON")?;
                if !value.is_object() {
                    return Err("CONNECT auth is not an object");
                }
                Some(value)
            };
            Ok(Packet::Connect { namespace, auth })
        }
        b'1' if rest.is_empty() => Ok(Packet::Disconnect),
        b'2' => {
            let (namespace, rest) = split_namespace(rest);
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            let ack = if digits == 0 { None } else { Some(rest[..digits].parse::<u64>().map_err(|_| "acknowledgement id out of range")?) };
            let payload = &rest[digits..];
            if !(payload.starts_with('[') && payload.ends_with(']')) {
                return Err("EVENT payload is not an array");
            }
            let Ok(Value::Array(args)) = serde_json::from_str::<Value>(payload) else { return Err("EVENT payload is not an array") };
            if !args.first().is_some_and(Value::is_string) {
                return Err("EVENT has no event name");
            }
            Ok(Packet::Event { namespace, ack, args })
        }
        _ => Err("packet type not accepted from a client"),
    }
}

const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_TIMEOUT: Duration = Duration::from_millis(250);

fn session_id() -> String {
    use base64::Engine;
    let mut bytes = [0u8; 15];
    getrandom::getrandom(&mut bytes).expect("난수");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

type WsError = tokio_tungstenite::tungstenite::Error;

async fn send_text<S>(socket: &mut WebSocketStream<S>, text: String) -> Result<(), WsError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    tokio::time::timeout(WRITE_TIMEOUT, socket.send(Message::Text(text.into())))
        .await
        .map_err(|_| WsError::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, "slow Socket.IO client")))?
}

/// Ends the transport. The result of the close frame is ignored: the peer may already be gone.
async fn close<S>(socket: &mut WebSocketStream<S>, code: CloseCode, reason: &str)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let frame = CloseFrame { code, reason: reason.to_owned().into() };
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, socket.send(Message::Close(Some(frame)))).await;
}

fn connect_error(code: &str) -> String {
    format!("44{}", json!({"message": code, "data": {"code": code}}))
}

async fn pending_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Runs one Socket.IO connection on an already upgraded WebSocket until either side ends it.
///
/// `authenticate` checks the `auth.token` (and the optional `auth.tenant`) of the CONNECT packet and answers how long the token still lives. It runs once:
/// the connection ends when that time is over, and a disconnect does nothing but close the transport.
/// The dispatcher receives the CONNECT token, server-minted sid and parsed
/// event. It must revalidate the token before any write, derive authority
/// from that verified session and validate application arguments itself.
pub(crate) async fn serve_events<S, A, H>(io: S, options: &SocketIoOptions, mut authenticate: A, mut handle_event: H) -> Result<(), WsError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    A: FnMut(&str, Option<&str>) -> AdmitFuture,
    H: FnMut(String, String, EventRequest) -> EventFuture,
{
    use tokio::time::Instant;
    let mut config = WebSocketConfig::default();
    config.max_message_size = Some(options.max_packet_bytes);
    config.max_frame_size = Some(options.max_packet_bytes);
    config.max_write_buffer_size = options.max_packet_bytes.max(64 * 1024);
    config.write_buffer_size = 4 * 1024;
    let mut socket = WebSocketStream::from_raw_socket(io, tokio_tungstenite::tungstenite::protocol::Role::Server, Some(config)).await;
    let started = Instant::now();
    let open = json!({
        "sid": session_id(),
        "upgrades": [],
        "pingInterval": options.ping_interval.as_millis() as u64,
        "pingTimeout": options.ping_timeout.as_millis() as u64,
        "maxPayload": options.max_packet_bytes,
    });
    let mut connect_by = Some(started + options.connect_timeout);
    let life_by = started + options.max_lifetime;
    match tokio::time::timeout_at(life_by.min(started + options.connect_timeout), send_text(&mut socket, format!("0{open}"))).await {
        Ok(result) => result?,
        Err(_) => return Ok(()),
    }
    let mut token_by: Option<Instant> = None;
    let mut connected_token: Option<String> = None;
    let mut socket_sid: Option<String> = None;
    let mut ping_at = Some(started + options.ping_interval);
    let mut pong_by: Option<Instant> = None;
    loop {
        let message = tokio::select! {
            message = socket.next() => message,
            _ = pending_until(connect_by) => {
                close(&mut socket, CloseCode::Policy, "CONNECT required").await;
                return Ok(());
            }
            _ = tokio::time::sleep_until(life_by) => {
                close(&mut socket, CloseCode::Policy, "connection lifetime").await;
                return Ok(());
            }
            // FINAL-06: a draining server asks the client to come back (1001), so it reconnects to another instance.
            _ = crate::shutdown::closing() => {
                close(&mut socket, CloseCode::Away, "server shutdown").await;
                return Ok(());
            }
            _ = pending_until(token_by) => {
                close(&mut socket, CloseCode::Policy, "WIRE.TOKEN_EXPIRED").await;
                return Ok(());
            }
            _ = pending_until(pong_by) => {
                close(&mut socket, CloseCode::Policy, "ping timeout").await;
                return Ok(());
            }
            _ = pending_until(ping_at) => {
                let deadline = life_by.min(token_by.unwrap_or(life_by)).min(connect_by.unwrap_or(life_by));
                match tokio::time::timeout_at(deadline, send_text(&mut socket, "2".to_owned())).await {
                    Ok(result) => result?,
                    Err(_) => return Ok(()),
                }
                ping_at = None;
                pong_by = Some(Instant::now() + options.ping_timeout);
                continue;
            }
        };
        let text = match message {
            None => return Ok(()),
            Some(Err(WsError::Capacity(_))) => {
                close(&mut socket, CloseCode::Size, "packet too large").await;
                return Ok(());
            }
            Some(Err(WsError::ConnectionClosed | WsError::AlreadyClosed)) => return Ok(()),
            Some(Err(error)) => return Err(error),
            Some(Ok(Message::Text(text))) => text.to_string(),
            Some(Ok(Message::Close(_))) => {
                let _ = tokio::time::timeout(CLOSE_TIMEOUT, socket.flush()).await;
                return Ok(());
            }
            Some(Ok(Message::Ping(_))) => {
                // Flush Tungstenite\'s queued pong within the current lifetime.
                let deadline = life_by.min(token_by.unwrap_or(life_by)).min(connect_by.unwrap_or(life_by));
                match tokio::time::timeout_at(deadline.min(Instant::now() + WRITE_TIMEOUT), socket.flush()).await {
                    Ok(result) => result?,
                    Err(_) => return Ok(()),
                }
                continue;
            }
            Some(Ok(Message::Pong(_))) => continue,
            Some(Ok(_)) => {
                close(&mut socket, CloseCode::Unsupported, "binary packets are not supported").await;
                return Ok(());
            }
        };
        match text.as_bytes().first() {
            Some(b'3') if text == "3" => {
                if pong_by.take().is_some() {
                    ping_at = Some(Instant::now() + options.ping_interval);
                }
                continue;
            }
            Some(b'1') if text == "1" => {
                close(&mut socket, CloseCode::Normal, "").await;
                return Ok(());
            }
            Some(b'4') => {}
            _ => {
                close(&mut socket, CloseCode::Protocol, "unexpected Engine.IO packet").await;
                return Ok(());
            }
        }
        let packet = match parse_packet(&text[1..]) {
            Ok(packet) => packet,
            Err(reason) => {
                close(&mut socket, CloseCode::Protocol, reason).await;
                return Ok(());
            }
        };
        match (packet, connect_by) {
            (Packet::Connect { namespace, auth }, Some(connect_limit)) => {
                if namespace != "/" {
                    send_text(&mut socket, format!("44{namespace},{}", json!({"message":"Invalid namespace"}))).await?;
                    close(&mut socket, CloseCode::Policy, "Invalid namespace").await;
                    return Ok(());
                }
                let token = auth
                    .as_ref()
                    .and_then(|auth| auth.get("token"))
                    .and_then(Value::as_str)
                    .filter(|token| !token.is_empty() && token.len() <= MAX_AUTH_TOKEN_LENGTH);
                let Some(token) = token else {
                    send_text(&mut socket, connect_error("WIRE.UNAUTHENTICATED")).await?;
                    close(&mut socket, CloseCode::Policy, "WIRE.UNAUTHENTICATED").await;
                    return Ok(());
                };
                // SEC-02: a Socket.IO client cannot set a header on the upgrade either, so the active tenant rides in the CONNECT
                // payload next to the token. A tenant that is present but not a short string is refused, never ignored.
                let tenant = match auth.as_ref().and_then(|auth| auth.get("tenant")) {
                    None | Some(Value::Null) => None,
                    Some(Value::String(tenant)) if !tenant.is_empty() && tenant.len() <= 64 => Some(tenant.as_str()),
                    Some(_) => {
                        send_text(&mut socket, connect_error("WIRE.BAD_REQUEST")).await?;
                        close(&mut socket, CloseCode::Policy, "WIRE.BAD_REQUEST").await;
                        return Ok(());
                    }
                };
                let verdict = match tokio::time::timeout_at(connect_limit.min(life_by), authenticate(token, tenant)).await {
                    Ok(verdict) => verdict,
                    Err(_) => Err("WIRE.DB_UNAVAILABLE"),
                };
                match verdict {
                    Ok(remaining) => {
                        let now = Instant::now();
                        if remaining.is_zero() || now >= life_by || now >= connect_limit {
                            close(&mut socket, CloseCode::Policy, "connection lifetime").await;
                            return Ok(());
                        }
                        token_by = Some(now + remaining.min(life_by.saturating_duration_since(now)));
                        let sid = session_id();
                        connected_token = Some(token.to_owned());
                        socket_sid = Some(sid.clone());
                        let ack_deadline = connect_limit.min(life_by).min(token_by.unwrap_or(life_by));
                        match tokio::time::timeout_at(ack_deadline, send_text(&mut socket, format!("40{}", json!({"sid": sid})))).await {
                            Ok(result) => result?,
                            Err(_) => return Ok(()),
                        }
                    }
                    Err(code) => {
                        send_text(&mut socket, connect_error(code)).await?;
                        close(&mut socket, CloseCode::Policy, code).await;
                        return Ok(());
                    }
                }
                connect_by = None;
            }
            // Before the first CONNECT only that packet may come.
            (Packet::Event { .. } | Packet::Disconnect, Some(_)) => {
                close(&mut socket, CloseCode::Policy, "CONNECT required").await;
                return Ok(());
            }
            (Packet::Connect { .. }, None) => {
                close(&mut socket, CloseCode::Protocol, "already connected").await;
                return Ok(());
            }
            (Packet::Disconnect, None) => {
                close(&mut socket, CloseCode::Normal, "").await;
                return Ok(());
            }
            (Packet::Event { namespace, ack, args }, None) => {
                if namespace != "/" {
                    close(&mut socket, CloseCode::Protocol, "namespace not connected").await;
                    return Ok(());
                }
                // Like a Socket.IO server: an event nobody asked an answer for is dropped, whatever its name.
                let Some(ack) = ack else { continue };
                let frame_deadline = life_by.min(token_by.unwrap_or(life_by));
                if Instant::now() >= frame_deadline {
                    close(&mut socket, CloseCode::Policy, "connection lifetime").await;
                    return Ok(());
                }
                let mut arguments = args.into_iter();
                // parse_packet requires the first element to be a string.
                let Some(Value::String(name)) = arguments.next() else {
                    close(&mut socket, CloseCode::Protocol, "EVENT has no event name").await;
                    return Ok(());
                };
                let event = EventRequest { name, arguments: arguments.collect() };
                let (body, close_after_ack) = match tokio::time::timeout_at(
                    frame_deadline,
                    handle_event(connected_token.clone().expect("connected token"), socket_sid.clone().expect("connected sid"), event),
                )
                .await
                {
                    Ok(EventReply::Acknowledge(body)) => (body, None),
                    Ok(EventReply::CloseAfterAck { body, code }) => (body, Some(code)),
                    Err(_) => {
                        // A cancelled handler may already have committed.
                        // Close without an ACK rather than claim it failed.
                        close(&mut socket, CloseCode::Policy, "connection lifetime").await;
                        return Ok(());
                    }
                };
                if Instant::now() >= frame_deadline {
                    close(&mut socket, CloseCode::Policy, "connection lifetime").await;
                    return Ok(());
                }
                match tokio::time::timeout_at(frame_deadline, send_text(&mut socket, format!("43{ack}[{body}]"))).await {
                    Ok(result) => result?,
                    Err(_) => return Ok(()),
                }
                if let Some(code) = close_after_ack {
                    close(&mut socket, CloseCode::Policy, code).await;
                    return Ok(());
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/fixtures/socketio_legacy_unit.rs"]
mod tests;

#[cfg(test)]
mod core_tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::DuplexStream;
    use tokio_tungstenite::tungstenite::protocol::Role;

    type Client = WebSocketStream<DuplexStream>;

    async fn text(client: &mut Client) -> String {
        match tokio::time::timeout(Duration::from_secs(5), client.next()).await.unwrap() {
            Some(Ok(Message::Text(message))) => message.to_string(),
            other => panic!("expected text packet: {other:?}"),
        }
    }

    async fn send(client: &mut Client, packet: &str) {
        client.send(Message::Text(packet.to_owned().into())).await.unwrap();
    }

    #[tokio::test]
    async fn neutral_events_use_injected_dispatch_and_ack_body_with_authenticated_context() {
        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        let admissions = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let auth_seen = admissions.clone();
        let calls = seen.clone();
        let server = tokio::spawn(async move {
            serve_events(
                server_io,
                &SocketIoOptions::default(),
                move |token, tenant| {
                    auth_seen.lock().unwrap().push((token.to_owned(), tenant.map(str::to_owned)));
                    Box::pin(async { Ok(Duration::from_secs(60)) })
                },
                move |token, sid, event| {
                    calls.lock().unwrap().push((token, sid, event.name.clone(), event.arguments.clone()));
                    Box::pin(async move {
                        if event.name == "stop" {
                            EventReply::CloseAfterAck { body: json!({"decision":"stop"}), code: "WIRE.FORBIDDEN" }
                        } else {
                            EventReply::Acknowledge(json!({"received":event.name,"arguments":event.arguments}))
                        }
                    })
                },
            )
            .await
        });
        let mut client = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
        assert!(text(&mut client).await.starts_with("0{"));
        send(&mut client, r#"40{"token":"verified","tenant":"group"}"#).await;
        let connected = text(&mut client).await;
        let sid = serde_json::from_str::<Value>(connected.strip_prefix("40").unwrap()).unwrap()["sid"].as_str().unwrap().to_owned();
        assert!(!sid.is_empty());
        // An event without acknowledgement cannot invoke the dispatcher.
        send(&mut client, r#"42["ignored",{"actor":"forged"}]"#).await;
        send(&mut client, r#"427["inspect",{"actor":"forged","sid":"forged"},true]"#).await;
        let ack = text(&mut client).await;
        let body: Value = serde_json::from_str(ack.strip_prefix("437").unwrap()).unwrap();
        assert_eq!(body, json!([{"received":"inspect","arguments":[{"actor":"forged","sid":"forged"},true]}]));
        send(&mut client, r#"428["stop"]"#).await;
        let terminal = text(&mut client).await;
        assert_eq!(serde_json::from_str::<Value>(terminal.strip_prefix("438").unwrap()).unwrap(), json!([{"decision":"stop"}]));
        match tokio::time::timeout(Duration::from_secs(5), client.next()).await.unwrap() {
            Some(Ok(Message::Close(Some(close)))) => {
                assert_eq!(close.code, CloseCode::Policy);
                assert_eq!(close.reason.as_str(), "WIRE.FORBIDDEN");
            }
            other => panic!("expected policy close: {other:?}"),
        }
        server.await.unwrap().unwrap();
        assert_eq!(*admissions.lock().unwrap(), vec![("verified".to_owned(), Some("group".to_owned()))]);
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                ("verified".to_owned(), sid.clone(), "inspect".to_owned(), vec![json!({"actor":"forged","sid":"forged"}), json!(true)]),
                ("verified".to_owned(), sid, "stop".to_owned(), vec![]),
            ]
        );
    }

    #[tokio::test]
    async fn neutral_dispatch_cannot_be_called_before_connect_or_across_namespaces() {
        for (authenticate_first, event) in [(false, r#"421["inspect"]"#), (true, r#"42/other,1["inspect"]"#)] {
            let (client_io, server_io) = tokio::io::duplex(1 << 16);
            let server = tokio::spawn(async move {
                serve_events(
                    server_io,
                    &SocketIoOptions::default(),
                    |_, _| Box::pin(async { Ok(Duration::from_secs(60)) }),
                    |_, _, _| panic!("unadmitted event must not invoke application dispatch"),
                )
                .await
            });
            let mut client = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
            assert!(text(&mut client).await.starts_with("0{"));
            if authenticate_first {
                send(&mut client, r#"40{"token":"ok"}"#).await;
                assert!(text(&mut client).await.starts_with("40{"));
            }
            send(&mut client, event).await;
            match tokio::time::timeout(Duration::from_secs(5), client.next()).await.unwrap() {
                Some(Ok(Message::Close(Some(close)))) => {
                    assert_eq!(close.code, if authenticate_first { CloseCode::Protocol } else { CloseCode::Policy });
                }
                other => panic!("expected close without dispatch: {other:?}"),
            }
            server.await.unwrap().unwrap();
        }
    }
}
