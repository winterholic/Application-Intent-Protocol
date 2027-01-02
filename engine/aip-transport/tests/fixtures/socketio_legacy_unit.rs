use super::*;
use crate::legacy_watch_socketio::{parse_watch_frame, serve_with_handler, FrameFuture, WatchFrame};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};
use tokio::io::DuplexStream;
use tokio_tungstenite::tungstenite::protocol::Role;

type Client = WebSocketStream<DuplexStream>;

fn options() -> SocketIoOptions {
    SocketIoOptions {
        max_packet_bytes: 4096,
        ping_interval: Duration::from_secs(30),
        ping_timeout: Duration::from_secs(30),
        connect_timeout: Duration::from_millis(300),
        max_lifetime: Duration::from_secs(30),
    }
}

struct Harness {
    client: Client,
    server: tokio::task::JoinHandle<Result<(), tokio_tungstenite::tungstenite::Error>>,
    tokens: Arc<Mutex<Vec<String>>>,
    calls: Arc<AtomicUsize>,
    frame_calls: Arc<AtomicUsize>,
}

/// `verdict` decides the answer for every token: `Ok(remaining)` or a wire code.
async fn connect(options: SocketIoOptions, verdict: Result<Duration, &'static str>) -> Harness {
    let (client_io, server_io) = tokio::io::duplex(1 << 20);
    let tokens = Arc::new(Mutex::new(Vec::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let frame_calls = Arc::new(AtomicUsize::new(0));
    let (seen, count, handled) = (tokens.clone(), calls.clone(), frame_calls.clone());
    let server = tokio::spawn(async move {
        serve_with_handler(
            server_io,
            &options,
            move |token: &str, _tenant: Option<&str>| {
                seen.lock().unwrap().push(token.to_owned());
                count.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move { verdict })
            },
            move |token, sid, frame| {
                handled.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    Ok(json!({"status":"error","code":"WIRE.NOT_AVAILABLE","token":token,"sid":sid,
                        "video_view_log_id":frame.video_view_log_id,"video_id":frame.video_id}))
                })
            },
        )
        .await
    });
    let client = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
    Harness { client, server, tokens, calls, frame_calls }
}

async fn next_text(client: &mut Client) -> String {
    match tokio::time::timeout(Duration::from_secs(5), client.next()).await.expect("server answers in time") {
        Some(Ok(Message::Text(text))) => text.to_string(),
        other => panic!("expected a text frame, got {other:?}"),
    }
}

async fn next_close(client: &mut Client) -> Option<CloseFrame> {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), client.next()).await.expect("server closes in time") {
            Some(Ok(Message::Close(frame))) => return frame,
            Some(Ok(Message::Text(_) | Message::Ping(_) | Message::Pong(_))) => continue,
            Some(Err(_)) | None => return None,
            Some(Ok(other)) => panic!("unexpected frame {other:?}"),
        }
    }
}

async fn send(client: &mut Client, text: &str) {
    client.send(Message::Text(text.to_owned().into())).await.unwrap();
}

async fn open(harness: &mut Harness) -> Value {
    let text = next_text(&mut harness.client).await;
    assert!(text.starts_with('0'), "Engine.IO open packet first: {text}");
    serde_json::from_str(&text[1..]).unwrap()
}

async fn connected(options: SocketIoOptions) -> Harness {
    let mut harness = connect(options, Ok(Duration::from_secs(60))).await;
    open(&mut harness).await;
    send(&mut harness.client, r#"40{"token":"good"}"#).await;
    let reply = next_text(&mut harness.client).await;
    assert!(reply.starts_with("40{\"sid\":\""), "{reply}");
    harness
}

fn frame(extra: Value) -> Value {
    let mut base = json!({
        "video_view_log_id": "11111111-1111-4111-8111-111111111111",
        "youtube_running_time": 12.5,
        "frame_data": "data:image/jpeg;base64,AAAA",
        "duration": 120,
        "user_id": "client-claimed",
        "video_id": "22222222-2222-4222-8222-222222222222"
    });
    for (key, value) in extra.as_object().unwrap() {
        if value.is_null() && key.starts_with('-') {
            base.as_object_mut().unwrap().remove(&key[1..]);
        } else {
            base[key] = value.clone();
        }
    }
    base
}

#[tokio::test]
async fn expired_connection_abandons_pending_frame_without_success_ack() {
    struct Dropped(Arc<AtomicUsize>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let (client_io, server_io) = tokio::io::duplex(4096);
    let dropped = Arc::new(AtomicUsize::new(0));
    let observed = dropped.clone();
    let (entered, ready) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let options = SocketIoOptions { max_lifetime: Duration::from_secs(3), ..options() };
        let mut entered = Some(entered);
        serve_with_handler(
            server_io,
            &options,
            |_, _| Box::pin(async { Ok(Duration::from_millis(500)) }),
            move |_, _, _| {
                let entered = entered.take();
                let observed = observed.clone();
                Box::pin(async move {
                    let _guard = Dropped(observed);
                    if let Some(entered) = entered {
                        let _ = entered.send(());
                    }
                    std::future::pending().await
                })
            },
        )
        .await
    });
    let mut client = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
    assert!(next_text(&mut client).await.starts_with('0'));
    send(&mut client, r#"40{"token":"good"}"#).await;
    assert!(next_text(&mut client).await.starts_with("40"));
    send(&mut client, &format!("421{}", json!(["watch_frame", frame(json!({}))]))).await;
    tokio::time::timeout(Duration::from_secs(1), ready).await.unwrap().unwrap();
    let next = tokio::time::timeout(Duration::from_secs(2), client.next()).await.unwrap().unwrap().unwrap();
    assert!(matches!(next, Message::Close(_)), "no success or failure receipt may be invented");
    tokio::time::timeout(Duration::from_secs(1), server).await.unwrap().unwrap().unwrap();
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn websocket_control_frames_are_flushed_before_disconnect() {
    let mut harness = connected(options()).await;
    harness.client.send(Message::Ping(vec![1, 2, 3].into())).await.unwrap();
    let pong = tokio::time::timeout(Duration::from_secs(1), harness.client.next()).await.unwrap().unwrap().unwrap();
    assert!(matches!(pong, Message::Pong(payload) if payload.as_ref() == [1u8, 2, 3]));
    harness.client.send(Message::Close(None)).await.unwrap();
    let close = tokio::time::timeout(Duration::from_secs(1), harness.client.next()).await.unwrap();
    assert!(matches!(close, Some(Ok(Message::Close(_)))));
    tokio::time::timeout(Duration::from_secs(1), harness.server).await.unwrap().unwrap().unwrap();
}

#[test]
fn non_ascii_packet_kind_is_rejected_without_panicking() {
    assert!(parse_packet("한글").is_err());
    assert!(parse_packet("🚫").is_err());
}

#[test]
fn only_the_websocket_only_engine_io_v4_target_is_served() {
    for good in
        ["/socket.io/?EIO=4&transport=websocket", "/socket.io/?transport=websocket&EIO=4", "/socket.io/?EIO=4&transport=websocket&t=Ab-_9"]
    {
        assert!(is_websocket_target(good), "{good}");
    }
    for bad in [
        "/socket.io/",
        "/socket.io/?",
        "/socket.io/?EIO=4",
        "/socket.io/?EIO=4&transport=polling",
        "/socket.io/?EIO=3&transport=websocket",
        "/socket.io/?EIO=4&transport=websocket&sid=abc",
        "/socket.io/?EIO=4&EIO=4&transport=websocket",
        "/socket.io/?EIO=4&transport=websocket&t=",
        "/socket.io/?EIO=4&transport=websocket&t=a%20b",
        "/socket.io?EIO=4&transport=websocket",
        "/socket.io/x?EIO=4&transport=websocket",
        "/events/socket",
    ] {
        assert!(!is_websocket_target(bad), "{bad}");
    }
    assert!(is_endpoint("/socket.io/") && is_endpoint("/socket.io/?EIO=3") && !is_endpoint("/socket.io") && !is_endpoint("/socket.io/x"));
}

#[test]
fn options_are_bounded() {
    assert!(SocketIoOptions::default().validate().is_ok());
    for bad in [
        SocketIoOptions { max_packet_bytes: 10, ..Default::default() },
        SocketIoOptions { max_packet_bytes: 64 * 1024 * 1024, ..Default::default() },
        SocketIoOptions { ping_interval: Duration::ZERO, ..Default::default() },
        SocketIoOptions { ping_timeout: Duration::ZERO, ..Default::default() },
        SocketIoOptions { connect_timeout: Duration::from_secs(120), ..Default::default() },
        SocketIoOptions { max_lifetime: Duration::from_secs(48 * 60 * 60), ..Default::default() },
    ] {
        assert!(bad.validate().is_err(), "{bad:?}");
    }
}

#[test]
fn packets_decode_the_forms_the_original_client_sends() {
    assert_eq!(parse_packet("0").unwrap(), Packet::Connect { namespace: "/".into(), auth: None });
    assert_eq!(parse_packet(r#"0{"token":"t"}"#).unwrap(), Packet::Connect { namespace: "/".into(), auth: Some(json!({"token":"t"})) });
    assert_eq!(parse_packet("0/admin,").unwrap(), Packet::Connect { namespace: "/admin".into(), auth: None });
    assert_eq!(
        parse_packet(r#"0/admin,{"token":"t"}"#).unwrap(),
        Packet::Connect { namespace: "/admin".into(), auth: Some(json!({"token":"t"})) }
    );
    assert_eq!(parse_packet("1").unwrap(), Packet::Disconnect);
    assert_eq!(
        parse_packet(r#"2["watch_frame",{"a":1}]"#).unwrap(),
        Packet::Event { namespace: "/".into(), ack: None, args: vec![json!("watch_frame"), json!({"a":1})] }
    );
    assert_eq!(
        parse_packet(r#"212["watch_frame",{}]"#).unwrap(),
        Packet::Event { namespace: "/".into(), ack: Some(12), args: vec![json!("watch_frame"), json!({})] }
    );
    assert_eq!(parse_packet(r#"2/x,3["e"]"#).unwrap(), Packet::Event { namespace: "/x".into(), ack: Some(3), args: vec![json!("e")] });
}

#[test]
fn packets_reject_what_this_transport_does_not_speak() {
    for bad in [
        "",
        "3",
        "31[]",
        "4",
        "5",
        "51-[\"e\"]",
        "6",
        "7",
        "x",
        "2",
        "2[]",
        "2{}",
        "2\"e\"",
        "2[1]",
        "2[\"e\"",
        "2 [\"e\"]",
        "0[1]",
        "0\"x\"",
        "099999999999999999999999[\"e\"]",
        "2/x",
        "2/x,[\"e\"] ",
        "1x",
    ] {
        assert!(parse_packet(bad).is_err(), "{bad:?} must be rejected");
    }
    assert!(parse_packet("299999999999999999999[\"e\"]").is_err(), "an acknowledgement id beyond u64 is rejected");
}

#[test]
fn watch_frames_need_the_fields_the_original_requires_and_ignore_the_client_user_id() {
    let ok = parse_watch_frame(Some(&frame(json!({})))).unwrap();
    assert_eq!(
        ok,
        WatchFrame {
            video_view_log_id: "11111111-1111-4111-8111-111111111111".into(),
            video_id: "22222222-2222-4222-8222-222222222222".into(),
            youtube_running_time: 12.5,
            duration: 120.0,
            frame_data: "data:image/jpeg;base64,AAAA".into(),
        }
    );
    // No user_id at all is fine: the server takes the user from the authenticated principal.
    assert!(parse_watch_frame(Some(&frame(json!({"-user_id": null})))).is_ok());
    // A running time of 0 counts as present (the original checks `is not None`), a missing duration is 0.
    assert_eq!(parse_watch_frame(Some(&frame(json!({"youtube_running_time": 0, "-duration": null})))).unwrap().duration, 0.0);
    for missing in ["video_view_log_id", "video_id", "youtube_running_time", "frame_data"] {
        let error = parse_watch_frame(Some(&frame(json!({ format!("-{missing}"): null })))).unwrap_err();
        assert_eq!(error, "Missing required fields", "{missing}");
    }
    for empty in [("video_view_log_id", json!("")), ("video_id", json!("")), ("frame_data", json!("")), ("youtube_running_time", Value::Null)] {
        assert_eq!(parse_watch_frame(Some(&frame(json!({ empty.0: empty.1 })))).unwrap_err(), "Missing required fields", "{}", empty.0);
    }
    assert_eq!(parse_watch_frame(None).unwrap_err(), "Missing required fields");
    assert_eq!(parse_watch_frame(Some(&json!("x"))).unwrap_err(), "Missing required fields");
    assert_eq!(parse_watch_frame(Some(&json!([1]))).unwrap_err(), "Missing required fields");
}

#[test]
fn watch_frames_reject_wrong_types_and_out_of_range_numbers() {
    for (field, value) in [
        ("video_view_log_id", json!(5)),
        ("video_view_log_id", json!("a".repeat(129))),
        ("video_view_log_id", json!("bad\u{0}id")),
        ("video_id", json!(["x"])),
        ("video_id", json!("a".repeat(129))),
        ("frame_data", json!(7)),
        ("youtube_running_time", json!("1.0")),
        ("youtube_running_time", json!(-0.5)),
        ("youtube_running_time", json!(1.0e9)),
        ("duration", json!("120")),
        ("duration", json!(-1)),
        ("duration", json!(1.0e9)),
    ] {
        let error = parse_watch_frame(Some(&frame(json!({ field: value.clone() })))).unwrap_err();
        assert_eq!(error, format!("Invalid field: {field}"), "{field}={value}");
    }
}

#[tokio::test]
async fn the_open_packet_advertises_the_engine_io_limits_and_no_upgrades() {
    let mut harness = connect(options(), Ok(Duration::from_secs(60))).await;
    let info = open(&mut harness).await;
    assert_eq!(info["upgrades"], json!([]));
    assert_eq!(info["pingInterval"], 30_000);
    assert_eq!(info["pingTimeout"], 30_000);
    assert_eq!(info["maxPayload"], 4096);
    let sid = info["sid"].as_str().unwrap();
    assert_eq!(sid.len(), 20);
    assert!(sid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'), "{sid}");
    // Two connections never share a session id.
    let mut other = connect(options(), Ok(Duration::from_secs(60))).await;
    assert_ne!(open(&mut other).await["sid"], info["sid"]);
}

#[tokio::test]
async fn no_connect_packet_before_the_deadline_closes_the_connection_without_any_authentication() {
    let mut harness = connect(options(), Ok(Duration::from_secs(60))).await;
    open(&mut harness).await;
    let close = next_close(&mut harness.client).await.expect("a close frame with a reason");
    assert_eq!(close.code, CloseCode::Policy);
    harness.server.await.unwrap().unwrap();
    assert_eq!(harness.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn connect_with_a_valid_token_answers_with_a_socket_id_and_checks_exactly_that_token() {
    let mut harness = connect(options(), Ok(Duration::from_secs(60))).await;
    let engine_sid = open(&mut harness).await["sid"].clone();
    send(&mut harness.client, r#"40{"token":"good-token"}"#).await;
    let reply = next_text(&mut harness.client).await;
    let body: Value = serde_json::from_str(reply.strip_prefix("40").expect("CONNECT reply")).unwrap();
    let sid = body["sid"].as_str().unwrap();
    assert_eq!(sid.len(), 20);
    assert_ne!(body["sid"], engine_sid, "the Socket.IO sid is not the Engine.IO sid");
    assert_eq!(*harness.tokens.lock().unwrap(), vec!["good-token".to_owned()]);
}

#[tokio::test]
async fn connect_without_a_usable_token_is_refused_with_connect_error_and_never_reaches_the_verifier() {
    let long = format!(r#"0{{"token":"{}"}}"#, "t".repeat(MAX_AUTH_TOKEN_LENGTH + 1));
    for packet in [
        "40".to_owned(),
        "40{}".to_owned(),
        r#"40{"token":""}"#.to_owned(),
        r#"40{"token":5}"#.to_owned(),
        r#"40{"token":null}"#.to_owned(),
        format!("4{long}"),
    ] {
        let mut harness = connect(SocketIoOptions { max_packet_bytes: 16 * 1024, ..options() }, Ok(Duration::from_secs(60))).await;
        open(&mut harness).await;
        send(&mut harness.client, &packet).await;
        let reply = next_text(&mut harness.client).await;
        let body: Value =
            serde_json::from_str(reply.strip_prefix("44").unwrap_or_else(|| panic!("CONNECT_ERROR for {packet:.40}, got {reply}"))).unwrap();
        assert_eq!(body["message"], "WIRE.UNAUTHENTICATED", "{packet:.40}");
        assert_eq!(body["data"]["code"], "WIRE.UNAUTHENTICATED");
        next_close(&mut harness.client).await;
        harness.server.await.unwrap().unwrap();
        assert_eq!(harness.calls.load(Ordering::SeqCst), 0, "{packet:.40}");
    }
}

#[tokio::test]
async fn a_refused_token_gets_the_verifiers_code_and_the_connection_ends() {
    for code in ["WIRE.UNAUTHENTICATED", "WIRE.TOKEN_EXPIRED", "WIRE.SERVER_BUSY", "WIRE.RATE_LIMITED", "WIRE.DB_UNAVAILABLE"] {
        let mut harness = connect(options(), Err(code)).await;
        open(&mut harness).await;
        send(&mut harness.client, r#"40{"token":"bad"}"#).await;
        let reply = next_text(&mut harness.client).await;
        let body: Value = serde_json::from_str(reply.strip_prefix("44").expect("CONNECT_ERROR")).unwrap();
        assert_eq!((body["message"].as_str(), body["data"]["code"].as_str()), (Some(code), Some(code)));
        assert!(next_close(&mut harness.client).await.is_some());
        harness.server.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn a_namespace_other_than_the_main_one_is_refused() {
    let mut harness = connect(options(), Ok(Duration::from_secs(60))).await;
    open(&mut harness).await;
    send(&mut harness.client, r#"40/admin,{"token":"good"}"#).await;
    assert_eq!(next_text(&mut harness.client).await, r#"44/admin,{"message":"Invalid namespace"}"#);
    next_close(&mut harness.client).await;
    assert_eq!(harness.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn an_event_before_connect_closes_the_connection_without_an_answer() {
    let mut harness = connect(options(), Ok(Duration::from_secs(60))).await;
    open(&mut harness).await;
    send(&mut harness.client, &format!("421{}", json!(["watch_frame", frame(json!({}))]))).await;
    let close = next_close(&mut harness.client).await.expect("close frame");
    assert_eq!(close.code, CloseCode::Policy);
    assert_eq!(harness.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_valid_frame_is_acknowledged_as_not_yet_processed_and_never_as_an_emotion() {
    let mut harness = connected(options()).await;
    send(&mut harness.client, &format!("427{}", json!(["watch_frame", frame(json!({}))]))).await;
    let reply = next_text(&mut harness.client).await;
    let body: Value = serde_json::from_str(reply.strip_prefix("437").expect("ACK with id 7")).unwrap();
    assert_eq!(body[0]["status"], "error");
    assert_eq!(body[0]["code"], "WIRE.NOT_AVAILABLE");
    assert!(body[0].get("response").is_none(), "no invented analysis result: {body}");
    assert_eq!(body[0]["token"], "good");
    assert_eq!(body[0]["video_view_log_id"], "11111111-1111-4111-8111-111111111111");
    assert_eq!(harness.frame_calls.load(Ordering::SeqCst), 1, "validated frame reaches the frame handler");
    // The token was checked once, at CONNECT.
    assert_eq!(harness.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn the_frame_handler_is_not_called_for_invalid_frames_and_an_expired_token_stops_processing() {
    let mut harness = connected(options()).await;
    send(&mut harness.client, &format!("421{}", json!(["watch_frame", frame(json!({"frame_data": 3}))]))).await;
    let bad = next_text(&mut harness.client).await;
    assert!(bad.contains("WIRE.BAD_REQUEST"), "{bad}");
    assert_eq!(harness.frame_calls.load(Ordering::SeqCst), 0);

    send(&mut harness.client, &format!("422{}", json!(["watch_frame", frame(json!({}))]))).await;
    let ok = next_text(&mut harness.client).await;
    assert!(ok.contains("WIRE.NOT_AVAILABLE"), "{ok}");
    assert_eq!(harness.frame_calls.load(Ordering::SeqCst), 1);

    let (client_io, server_io) = tokio::io::duplex(1 << 20);
    let mut client = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
    let server = tokio::spawn(async move {
        serve_with_handler(
            server_io,
            &options(),
            |_: &str, _: Option<&str>| -> AdmitFuture { Box::pin(async { Ok(Duration::from_secs(60)) }) },
            |_, _, _| -> FrameFuture { Box::pin(async { Err("WIRE.TOKEN_EXPIRED") }) },
        )
        .await
    });
    next_text(&mut client).await;
    send(&mut client, r#"40{"token":"good-token"}"#).await;
    next_text(&mut client).await;
    send(&mut client, &format!("423{}", json!(["watch_frame", frame(json!({}))]))).await;
    let expired = next_text(&mut client).await;
    assert!(expired.contains("WIRE.TOKEN_EXPIRED"), "{expired}");
    assert_eq!(next_close(&mut client).await.unwrap().reason.as_str(), "WIRE.TOKEN_EXPIRED");
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn an_invalid_frame_gets_a_status_error_acknowledgement_in_the_shape_the_client_reads() {
    let mut harness = connected(options()).await;
    send(&mut harness.client, &format!("429{}", json!(["watch_frame", frame(json!({"-video_id": null}))]))).await;
    let reply = next_text(&mut harness.client).await;
    let body: Value = serde_json::from_str(reply.strip_prefix("439").unwrap()).unwrap();
    assert_eq!(body, json!([{"status":"error","code":"WIRE.BAD_REQUEST","message":"Missing required fields"}]));
    // The connection stays usable after a bad frame.
    send(&mut harness.client, &format!("4210{}", json!(["watch_frame", frame(json!({}))]))).await;
    assert!(next_text(&mut harness.client).await.starts_with("4310"));
}

#[tokio::test]
async fn events_without_an_acknowledgement_id_are_dropped_silently_and_unknown_events_with_one_get_an_error() {
    let mut harness = connected(options()).await;
    send(&mut harness.client, &format!("42{}", json!(["watch_frame", frame(json!({}))]))).await;
    send(&mut harness.client, r#"42["no_such_event",{}]"#).await;
    send(&mut harness.client, r#"423["no_such_event",{}]"#).await;
    let reply = next_text(&mut harness.client).await;
    let body: Value = serde_json::from_str(reply.strip_prefix("433").expect("only the acknowledged unknown event answers")).unwrap();
    assert_eq!(body, json!([{"status":"error","code":"WIRE.BAD_REQUEST","message":"Unknown event"}]));
}

#[tokio::test]
async fn a_packet_over_the_limit_ends_the_connection_with_message_too_big_and_no_answer() {
    let mut harness = connected(options()).await;
    let big = frame(json!({"frame_data": "A".repeat(5000)}));
    // The send itself may fail once the server has already closed; the close code is what matters.
    let _ = harness.client.send(Message::Text(format!("421{}", json!(["watch_frame", big])).into())).await;
    let close = next_close(&mut harness.client).await.expect("close frame");
    assert_eq!(close.code, CloseCode::Size);
    let _ = harness.server.await;
}

#[tokio::test]
async fn binary_frames_and_binary_packets_are_not_spoken_here() {
    let mut harness = connected(options()).await;
    harness.client.send(Message::Binary(vec![1, 2, 3].into())).await.unwrap();
    assert_eq!(next_close(&mut harness.client).await.expect("close").code, CloseCode::Unsupported);
    let mut harness = connected(options()).await;
    send(&mut harness.client, r#"451-["watch_frame",{"_placeholder":true,"num":0}]"#).await;
    assert_eq!(next_close(&mut harness.client).await.expect("close").code, CloseCode::Protocol);
}

#[tokio::test]
async fn a_second_connect_or_a_server_only_packet_is_a_protocol_error() {
    for packet in [r#"40{"token":"good"}"#, "43[]", r#"44{"message":"x"}"#, "3probe", "5", "6"] {
        let mut harness = connected(options()).await;
        send(&mut harness.client, packet).await;
        let close = next_close(&mut harness.client).await.expect("close");
        assert_eq!(close.code, CloseCode::Protocol, "{packet}");
    }
}

#[tokio::test]
async fn disconnect_closes_only_the_transport_and_changes_nothing_else() {
    let mut harness = connected(options()).await;
    send(&mut harness.client, "41").await;
    assert_eq!(next_close(&mut harness.client).await.expect("close").code, CloseCode::Normal);
    harness.server.await.unwrap().unwrap();
    assert_eq!(harness.calls.load(Ordering::SeqCst), 1, "no re-authentication, no other work, on disconnect");
}

#[tokio::test]
async fn the_engine_io_close_packet_and_a_vanished_client_end_the_server_side() {
    let mut harness = connected(options()).await;
    send(&mut harness.client, "1").await;
    next_close(&mut harness.client).await;
    harness.server.await.unwrap().unwrap();

    let harness = connected(options()).await;
    let Harness { client, server, .. } = harness;
    drop(client);
    tokio::time::timeout(Duration::from_secs(5), server).await.expect("server notices the dropped transport").unwrap().ok();
}

#[tokio::test]
async fn the_server_pings_and_a_client_that_never_answers_is_closed_after_the_ping_timeout() {
    let quick = SocketIoOptions { ping_interval: Duration::from_millis(50), ping_timeout: Duration::from_millis(150), ..options() };
    let mut harness = connected(quick.clone()).await;
    assert_eq!(next_text(&mut harness.client).await, "2");
    send(&mut harness.client, "3").await;
    assert_eq!(next_text(&mut harness.client).await, "2", "an answered ping keeps the connection alive");
    // This one is not answered.
    let close = next_close(&mut harness.client).await.expect("close frame");
    assert_eq!(close.code, CloseCode::Policy);
    harness.server.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_connection_ends_when_its_token_would_have_expired() {
    let mut harness = connect(options(), Ok(Duration::from_millis(200))).await;
    open(&mut harness).await;
    send(&mut harness.client, r#"40{"token":"short"}"#).await;
    assert!(next_text(&mut harness.client).await.starts_with("40{"));
    let close = next_close(&mut harness.client).await.expect("close frame");
    assert_eq!(close.code, CloseCode::Policy);
    assert_eq!(close.reason.as_str(), "WIRE.TOKEN_EXPIRED");
}

#[tokio::test]
async fn a_verifier_that_never_answers_is_cut_off_by_the_connect_timeout() {
    let (client_io, server_io) = tokio::io::duplex(1 << 16);
    let server = tokio::spawn(async move {
        serve_with_handler(
            server_io,
            &options(),
            |_: &str, _: Option<&str>| -> AdmitFuture { Box::pin(std::future::pending()) },
            |_, _, _| -> FrameFuture { Box::pin(std::future::pending()) },
        )
        .await
    });
    let mut client = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
    next_text(&mut client).await;
    send(&mut client, r#"40{"token":"x"}"#).await;
    let reply = next_text(&mut client).await;
    assert!(reply.starts_with("44") && reply.contains("WIRE.DB_UNAVAILABLE"), "{reply}");
    server.await.unwrap().unwrap();
}
