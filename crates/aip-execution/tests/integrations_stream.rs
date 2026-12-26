//! Streaming endpoints against a real loopback HTTP server: frame formats, caps, deadline, pull-based backpressure,
//! cancellation, breaker accounting and the configuration rules.
use aip_execution::integrations::{Broker, CircuitBreaker, EndpointConfig, Error, StreamEndpointConfig, StreamFormat};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

fn endpoint(name: &str, addr: SocketAddr) -> EndpointConfig {
    EndpointConfig {
        name: name.into(),
        url: format!("http://{addr}/stream"),
        method: "POST".into(),
        timeout: Duration::from_secs(2),
        max_request_bytes: 1024,
        max_response_bytes: 4096,
        secret_header: Some(("x-api-key".into(), "server-secret-value".into())),
        resolved: vec![addr],
        allow_loopback: true,
        allow_private_networks: false,
        circuit_breaker: None,
        oauth: None,
        query: None,
    }
}

fn stream_config(name: &str, addr: SocketAddr, format: StreamFormat) -> StreamEndpointConfig {
    StreamEndpointConfig { endpoint: endpoint(name, addr), format, max_frame_bytes: 512, max_frames: 8, stream_timeout: Duration::from_secs(5) }
}

fn broker(configs: Vec<StreamEndpointConfig>) -> Arc<Broker> {
    Arc::new(Broker::new(vec![]).unwrap().with_streams(configs).unwrap())
}

/// Accepts one connection, reads the request head and body, and hands the socket to `serve`. Returns the request text.
fn server(serve: impl FnOnce(&mut TcpStream) + Send + 'static) -> (SocketAddr, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if socket.read(&mut byte).unwrap_or(0) == 0 {
                return;
            }
            head.push(byte[0]);
        }
        let text = String::from_utf8_lossy(&head).to_string();
        let length = text
            .lines()
            .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()))
            .unwrap_or(0);
        let mut body = vec![0u8; length];
        socket.read_exact(&mut body).unwrap();
        let _ = tx.send(format!("{text}{}", String::from_utf8_lossy(&body)));
        serve(&mut socket);
    });
    (addr, rx)
}

fn chunk(socket: &mut TcpStream, data: &str) -> std::io::Result<()> {
    write!(socket, "{:x}\r\n{data}\r\n", data.len())?;
    socket.flush()
}

fn start(socket: &mut TcpStream, content_type: &str) {
    write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n").unwrap();
}

fn end(socket: &mut TcpStream) {
    let _ = socket.write_all(b"0\r\n\r\n");
}

async fn drain(stream: &mut aip_execution::integrations::StreamResponse) -> Result<Vec<Value>, Error> {
    let mut frames = Vec::new();
    while let Some(frame) = stream.next().await? {
        frames.push(frame);
    }
    Ok(frames)
}

#[tokio::test]
async fn sse_frames_arrive_in_order_and_done_ends_the_stream_with_the_request_the_server_chose() {
    let (addr, request) = server(|socket| {
        start(socket, "text/event-stream");
        chunk(socket, ": keepalive\n\ndata: {\"n\":1}\n\n").unwrap();
        // Frames may be cut anywhere, multi-line data joins with a newline, CRLF is accepted.
        chunk(socket, "event: tick\r\nid: 7\r\ndata: {\"n\":").unwrap();
        chunk(socket, "2}\r\n\r\ndata: {\"n\":3,\ndata: \"s\":\"x\"}\n\ndata: [DONE]\n\n").unwrap();
        end(socket);
    });
    let broker = broker(vec![stream_config("chat", addr, StreamFormat::Sse)]);
    assert!(broker.contains("chat") && broker.is_stream("chat"));
    let mut stream = broker.open_stream("chat", &json!({"prompt":"hi"}), Some("key-1")).await.unwrap();
    assert_eq!(stream.status(), 200);
    let frames = drain(&mut stream).await.unwrap();
    assert_eq!(frames, vec![json!({"n":1}), json!({"n":2}), json!({"n":3,"s":"x"})]);
    assert_eq!(stream.summary()["frames"], 3);
    assert!(stream.next().await.unwrap().is_none(), "an ended stream stays ended");
    let request = request.recv().unwrap().to_ascii_lowercase();
    assert!(request.starts_with("post /stream "), "{request}");
    assert!(request.contains("accept: text/event-stream"), "{request}");
    assert!(request.contains("x-api-key: server-secret-value"), "the server's secret is attached: {request}");
    assert!(request.contains("idempotency-key: "), "{request}");
    assert!(!request.contains("key-1"), "the raw caller key never leaves the server: {request}");
    assert!(request.ends_with("{\"prompt\":\"hi\"}"), "{request}");
}

#[tokio::test]
async fn ndjson_lines_are_frames_and_a_clean_end_of_body_is_the_end() {
    let (addr, _) = server(|socket| {
        start(socket, "application/x-ndjson");
        chunk(socket, "{\"a\":1}\n\n{\"a\":2}\r\n{\"a\"").unwrap();
        chunk(socket, ":3}").unwrap();
        end(socket);
    });
    let broker = broker(vec![stream_config("feed", addr, StreamFormat::Ndjson)]);
    let mut stream = broker.open_stream("feed", &json!({}), Some("k")).await.unwrap();
    assert_eq!(drain(&mut stream).await.unwrap(), vec![json!({"a":1}), json!({"a":2}), json!({"a":3})]);
}

#[tokio::test]
async fn the_caps_on_frame_size_frame_count_total_bytes_and_json_hold() {
    // frame over the per-frame cap
    let (addr, _) = server(|socket| {
        start(socket, "text/event-stream");
        let big = format!("data: {{\"x\":\"{}\"}}\n\n", "a".repeat(600));
        let _ = chunk(socket, &big);
        end(socket);
    });
    let mut stream = broker(vec![stream_config("c", addr, StreamFormat::Sse)]).open_stream("c", &json!({}), Some("k")).await.unwrap();
    assert_eq!(stream.next().await.unwrap_err(), Error::ResponseTooLarge);
    assert!(stream.next().await.unwrap().is_none(), "after an error the stream yields nothing more");

    // too many frames (max_frames 8)
    let (addr, _) = server(|socket| {
        start(socket, "application/x-ndjson");
        for n in 0..20 {
            if chunk(socket, &format!("{{\"n\":{n}}}\n")).is_err() {
                return;
            }
        }
        end(socket);
    });
    let mut stream = broker(vec![stream_config("c", addr, StreamFormat::Ndjson)]).open_stream("c", &json!({}), Some("k")).await.unwrap();
    let mut seen = 0;
    let error = loop {
        match stream.next().await {
            Ok(Some(_)) => seen += 1,
            Ok(None) => panic!("the stream must not end cleanly past the frame cap"),
            Err(error) => break error,
        }
    };
    assert_eq!((seen, error), (8, Error::ResponseTooLarge));

    // total bytes (max_response_bytes 4096)
    let (addr, _) = server(|socket| {
        start(socket, "application/x-ndjson");
        for _ in 0..200 {
            if chunk(socket, &format!("{{\"p\":\"{}\"}}\n", "z".repeat(100))).is_err() {
                return;
            }
        }
        end(socket);
    });
    let mut config = stream_config("c", addr, StreamFormat::Ndjson);
    config.max_frames = 1000;
    let mut stream = broker(vec![config]).open_stream("c", &json!({}), Some("k")).await.unwrap();
    assert_eq!(drain(&mut stream).await.unwrap_err(), Error::ResponseTooLarge);
    assert!(stream.bytes() <= 4096 + 512, "reading stopped at the cap, not after it: {}", stream.bytes());

    // not JSON
    let (addr, _) = server(|socket| {
        start(socket, "text/event-stream");
        let _ = chunk(socket, "data: {\"ok\":1}\n\ndata: not json\n\n");
        end(socket);
    });
    let mut stream = broker(vec![stream_config("c", addr, StreamFormat::Sse)]).open_stream("c", &json!({}), Some("k")).await.unwrap();
    assert_eq!(stream.next().await.unwrap(), Some(json!({"ok":1})));
    assert_eq!(stream.next().await.unwrap_err(), Error::InvalidJsonResponse);
}

#[tokio::test]
async fn a_cut_connection_a_half_event_and_the_stream_deadline_are_errors_never_a_clean_end() {
    // connection cut without the chunked terminator
    let (addr, _) = server(|socket| {
        start(socket, "application/x-ndjson");
        let _ = chunk(socket, "{\"a\":1}\n");
        // drop without the terminating zero chunk
    });
    let mut stream = broker(vec![stream_config("c", addr, StreamFormat::Ndjson)]).open_stream("c", &json!({}), Some("k")).await.unwrap();
    assert_eq!(stream.next().await.unwrap(), Some(json!({"a":1})));
    assert!(matches!(stream.next().await, Err(Error::Transport(_))));

    // an SSE event that never got its blank line
    let (addr, _) = server(|socket| {
        start(socket, "text/event-stream");
        let _ = chunk(socket, "data: {\"a\":1}\n");
        end(socket);
    });
    let mut stream = broker(vec![stream_config("c", addr, StreamFormat::Sse)]).open_stream("c", &json!({}), Some("k")).await.unwrap();
    assert_eq!(stream.next().await.unwrap_err(), Error::InvalidJsonResponse);

    // the whole-stream deadline, with a provider that sends one frame and then goes quiet
    let (addr, _) = server(|socket| {
        start(socket, "application/x-ndjson");
        let _ = chunk(socket, "{\"a\":1}\n");
        std::thread::sleep(Duration::from_secs(3));
    });
    let mut config = stream_config("c", addr, StreamFormat::Ndjson);
    config.endpoint.timeout = Duration::from_millis(300);
    config.stream_timeout = Duration::from_millis(700);
    let mut stream = broker(vec![config]).open_stream("c", &json!({}), Some("k")).await.unwrap();
    assert_eq!(stream.next().await.unwrap(), Some(json!({"a":1})));
    let started = Instant::now();
    assert!(matches!(stream.next().await, Err(Error::Transport(_))));
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
}

// The test thread waits on the provider thread, so the connection tasks need their own worker threads.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_consumer_stops_the_provider_and_dropping_the_handle_closes_the_request() {
    let (done_tx, done_rx) = mpsc::channel();
    let (addr, _) = server(move |socket| {
        start(socket, "application/x-ndjson");
        socket.set_write_timeout(Some(Duration::from_millis(1500))).unwrap();
        // An endless provider: it stops only when a write cannot make progress (the reader stopped) or fails (the reader left).
        let line = format!("{{\"p\":\"{}\"}}\n", "q".repeat(400));
        let mut written = 0usize;
        let outcome = loop {
            match chunk(socket, &line) {
                Ok(()) => written += line.len(),
                Err(error) => break error.kind(),
            }
        };
        let _ = done_tx.send((written, outcome));
    });
    let mut config = stream_config("c", addr, StreamFormat::Ndjson);
    config.endpoint.max_response_bytes = 16 * 1024 * 1024;
    config.max_frames = 1_000_000;
    config.stream_timeout = Duration::from_secs(30);
    let broker = broker(vec![config]);
    let mut stream = broker.open_stream("c", &json!({}), Some("k")).await.unwrap();
    assert!(stream.next().await.unwrap().is_some());
    // The consumer now stalls. The provider's writes fill the socket buffers and block; they are not buffered without bound here.
    let (written, kind) = done_rx.recv_timeout(Duration::from_secs(8)).expect("the provider was held back, then gave up");
    assert!(matches!(kind, std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut), "{kind:?}");
    assert!(written < 12 * 1024 * 1024, "the provider was paced by the reader, wrote {written} bytes");
    drop(stream);

    // Cancellation: dropping the handle closes the connection, which the provider sees as a failed write.
    let (done_tx, done_rx) = mpsc::channel();
    let (addr, _) = server(move |socket| {
        start(socket, "application/x-ndjson");
        let line = format!("{{\"p\":\"{}\"}}\n", "q".repeat(400));
        let mut count = 0u64;
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(8) {
            if chunk(socket, &line).is_err() {
                let _ = done_tx.send(count);
                return;
            }
            count += 1;
            std::thread::sleep(Duration::from_millis(2));
        }
        let _ = done_tx.send(u64::MAX);
    });
    let mut stream = broker_for(addr).open_stream("c", &json!({}), Some("k")).await.unwrap();
    assert!(stream.next().await.unwrap().is_some());
    drop(stream);
    let count = done_rx.recv_timeout(Duration::from_secs(8)).unwrap();
    assert_ne!(count, u64::MAX, "the provider saw the connection close");
}

fn broker_for(addr: SocketAddr) -> Arc<Broker> {
    let mut config = stream_config("c", addr, StreamFormat::Ndjson);
    config.max_frames = 1_000_000;
    config.endpoint.max_response_bytes = 16 * 1024 * 1024;
    broker(vec![config])
}

#[tokio::test]
async fn a_provider_refusal_is_an_answer_with_no_frames() {
    let (addr, _) = server(|socket| {
        let body = "{\"error\":\"quota\"}";
        write!(socket, "HTTP/1.1 429 Too Many Requests\r\nretry-after: 7\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let mut stream = broker(vec![stream_config("c", addr, StreamFormat::Sse)]).open_stream("c", &json!({}), Some("k")).await.unwrap();
    assert_eq!(stream.status(), 429);
    assert!(stream.next().await.unwrap().is_none());
    let summary = stream.summary();
    assert_eq!(summary["status"], 429);
    assert_eq!(summary["body"], json!({"error":"quota"}));
    assert_eq!(summary["retryAfterSeconds"], 7);
    assert_eq!(summary["frames"], 0);
}

#[tokio::test]
async fn the_circuit_breaker_counts_a_broken_stream_as_one_failure_and_a_clean_one_as_success() {
    let breaker = CircuitBreaker { failure_threshold: 1, open_for: Duration::from_secs(60) };
    // a clean stream keeps the circuit closed
    let (addr, _) = server(|socket| {
        start(socket, "application/x-ndjson");
        let _ = chunk(socket, "{\"a\":1}\n");
        end(socket);
    });
    let mut config = stream_config("c", addr, StreamFormat::Ndjson);
    config.endpoint.circuit_breaker = Some(breaker);
    let broker_ok = broker(vec![config]);
    let mut stream = broker_ok.open_stream("c", &json!({}), Some("k")).await.unwrap();
    drain(&mut stream).await.unwrap();
    let again = broker_ok.open_stream("c", &json!({}), Some("k")).await;
    assert!(!matches!(again, Err(Error::CircuitOpen)), "a clean stream does not open the circuit");

    // a broken one opens it
    let (addr, _) = server(|socket| {
        start(socket, "application/x-ndjson");
        let _ = chunk(socket, "{\"a\":1}\n");
    });
    let mut config = stream_config("c", addr, StreamFormat::Ndjson);
    config.endpoint.circuit_breaker = Some(breaker);
    let broker_bad = broker(vec![config]);
    let mut stream = broker_bad.open_stream("c", &json!({}), Some("k")).await.unwrap();
    assert!(drain(&mut stream).await.is_err());
    assert!(matches!(broker_bad.open_stream("c", &json!({}), Some("k")).await, Err(Error::CircuitOpen)));
}

#[tokio::test]
async fn nothing_is_sent_for_an_unknown_name_a_bad_key_or_an_oversized_request() {
    let (addr, request) = server(|socket| {
        start(socket, "application/x-ndjson");
        end(socket);
    });
    let broker = broker(vec![stream_config("c", addr, StreamFormat::Ndjson)]);
    assert!(matches!(broker.open_stream("missing", &json!({}), Some("k")).await, Err(Error::UnknownEndpoint)));
    assert!(matches!(broker.open_stream("c", &json!({}), Some("")).await, Err(Error::InvalidConfiguration)));
    assert!(matches!(broker.open_stream("c", &json!({"big":"x".repeat(2000)}), Some("k")).await, Err(Error::RequestTooLarge)));
    assert!(request.recv_timeout(Duration::from_millis(200)).is_err(), "no request reached the provider");
    // A stream endpoint is not a fixed endpoint: `call` does not run it, and a fixed one does not stream.
    assert!(matches!(broker.call("c", &json!({})).await, Err(Error::UnknownEndpoint)));
}

#[test]
fn configuration_rules_and_the_fingerprint() {
    let addr: SocketAddr = "127.0.0.1:9".parse().unwrap();
    let base = || Broker::new(vec![endpoint("fixed", addr)]).unwrap();
    let ok = base().with_streams(vec![stream_config("s", addr, StreamFormat::Sse)]).unwrap();
    assert!(ok.contains("s") && ok.contains("fixed") && ok.is_stream("s") && !ok.is_stream("fixed"));
    assert_ne!(ok.fingerprint(), base().fingerprint(), "adding a stream endpoint changes the broker fingerprint");
    let other_format = base().with_streams(vec![stream_config("s", addr, StreamFormat::Ndjson)]).unwrap();
    assert_ne!(ok.fingerprint(), other_format.fingerprint(), "the format is part of the meaning");
    let mut loose = stream_config("s", addr, StreamFormat::Sse);
    loose.max_frames += 1;
    assert_ne!(ok.fingerprint(), base().with_streams(vec![loose]).unwrap().fingerprint());
    let same = base().with_streams(vec![stream_config("s", addr, StreamFormat::Sse)]).unwrap();
    assert_eq!(ok.fingerprint(), same.fingerprint(), "the fingerprint is stable");

    type InvalidConfigChange = Box<dyn Fn(&mut StreamEndpointConfig)>;
    let invalid: Vec<InvalidConfigChange> = vec![
        Box::new(|c| c.max_frame_bytes = 0),
        Box::new(|c| c.max_frame_bytes = c.endpoint.max_response_bytes + 1),
        Box::new(|c| c.endpoint.max_response_bytes = aip_execution::integrations::MAX_STREAM_BYTES + 1),
        Box::new(|c| c.max_frames = 0),
        Box::new(|c| c.max_frames = aip_execution::integrations::MAX_STREAM_FRAMES + 1),
        Box::new(|c| c.stream_timeout = Duration::ZERO),
        Box::new(|c| c.stream_timeout = aip_execution::integrations::MAX_STREAM_TIMEOUT + Duration::from_secs(1)),
        Box::new(|c| c.stream_timeout = Duration::from_millis(1)),
        Box::new(|c| c.endpoint.name = "fixed".into()),
        Box::new(|c| c.endpoint.allow_loopback = false),
    ];
    for (index, change) in invalid.iter().enumerate() {
        let mut config = stream_config("s", addr, StreamFormat::Sse);
        change(&mut config);
        assert!(base().with_streams(vec![config]).is_err(), "case {index} must be refused");
    }
    assert!(base().with_streams(vec![stream_config("s", addr, StreamFormat::Sse), stream_config("s", addr, StreamFormat::Sse)]).is_err());
}
