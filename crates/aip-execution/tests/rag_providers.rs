use aip_execution::rag::{AnswerProvider, EmbeddingProvider, OpenAiCompatibleEmbedder, OpenAiCompatibleGenerator, RagError};
use serde_json::Value;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::Duration,
};

fn serve_once(response: &'static str) -> (String, thread::JoinHandle<(String, Vec<u8>)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1/test", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let (headers, mut body) = read_headers(&mut stream);
        let content_len = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length").then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        let mut rest = vec![0; content_len.saturating_sub(body.len())];
        if !rest.is_empty() {
            stream.read_exact(&mut rest).unwrap();
            body.extend(rest);
        }
        let raw = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            response.len(),
            response
        );
        stream.write_all(raw.as_bytes()).unwrap();
        (headers, body)
    });
    (endpoint, worker)
}

fn read_headers(stream: &mut TcpStream) -> (String, Vec<u8>) {
    let mut bytes = Vec::new();
    let mut byte = [0; 1];
    while !bytes.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).unwrap();
        bytes.push(byte[0]);
        assert!(bytes.len() < 16 * 1024);
    }
    let header_end = bytes.len();
    let headers = String::from_utf8(bytes[..header_end].to_vec()).unwrap();
    (headers, bytes[header_end..].to_vec())
}

#[tokio::test]
async fn named_embedding_provider_makes_real_http_request_without_exposing_credentials() {
    let (endpoint, worker) = serve_once(r#"{"data":[{"index":0,"embedding":[0.25,0.75]}]}"#);
    let provider = OpenAiCompatibleEmbedder::new(&endpoint, "test-embed", "server-secret", Duration::from_secs(2), 4).unwrap();
    let vectors = provider.embed(&["hello world".into()]).await.unwrap();
    assert_eq!(vectors, [vec![0.25, 0.75]]);
    let (headers, body) = worker.join().unwrap();
    assert!(headers.to_lowercase().contains("authorization: bearer server-secret"));
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["model"], "test-embed");
    assert_eq!(body["input"][0], "hello world");
}

#[tokio::test]
async fn named_generator_uses_chat_completion_http_contract_with_server_token_cap() {
    let (endpoint, worker) = serve_once(r#"{"choices":[{"message":{"content":"A grounded answer."}}]}"#);
    let generator = OpenAiCompatibleGenerator::new(&endpoint, "test-chat", "server-secret", Duration::from_secs(2), 4096).unwrap();
    let answer = generator.generate("system policy", "JSON data", 77).await.unwrap();
    assert_eq!(answer, "A grounded answer.");
    let (headers, body) = worker.join().unwrap();
    assert!(headers.to_lowercase().contains("authorization: bearer server-secret"));
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["model"], "test-chat");
    assert_eq!(body["max_completion_tokens"], 77);
    assert_eq!(body["messages"][0]["content"], "system policy");
    assert_eq!(body["messages"][1]["content"], "JSON data");
}

#[test]
fn remote_provider_urls_require_https_except_local_test_endpoints() {
    assert!(OpenAiCompatibleEmbedder::new("http://example.com/v1/embeddings", "model", "key", Duration::from_secs(1), 1).is_err());
    assert!(OpenAiCompatibleGenerator::new("https://api.example/v1/chat/completions", "model", "key", Duration::from_secs(1), 1024).is_ok());
    assert!(matches!(
        OpenAiCompatibleGenerator::new("https://user:pass@api.example/v1/chat/completions", "model", "key", Duration::from_secs(1), 1024),
        Err(RagError::InvalidInput)
    ));
}

#[tokio::test]
async fn provider_saturation_rejects_new_calls_and_recovers_after_completion() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1/test", listener.local_addr().unwrap());
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let (headers, body) = read_headers(&mut stream);
        let content_len = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length").then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        let mut rest = vec![0; content_len.saturating_sub(body.len())];
        stream.read_exact(&mut rest).unwrap();
        entered_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let response = r#"{"data":[{"index":0,"embedding":[0.25,0.75]}]}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            response.len(),
            response
        )
        .unwrap();
    });
    let provider = OpenAiCompatibleEmbedder::new(&endpoint, "model", "key", Duration::from_secs(3), 1).unwrap().with_max_in_flight(1).unwrap();
    let input = ["first".to_owned()];
    let (first, ()) = tokio::join!(provider.embed(&input), async {
        tokio::time::timeout(Duration::from_secs(2), entered_rx).await.unwrap().unwrap();
        assert_eq!(provider.embed(&["second".into()]).await, Err(RagError::LimitExceeded));
        release_tx.send(()).unwrap();
    });
    assert_eq!(first.unwrap(), [vec![0.25, 0.75]]);
    worker.join().unwrap();
    // The listener is now closed: a new call must reach the transport rather than remain at its capacity limit.
    assert!(matches!(provider.embed(&["third".into()]).await, Err(RagError::Provider | RagError::Timeout)));
}

#[tokio::test]
async fn embedding_request_limits_apply_before_network_dispatch() {
    let endpoint = "http://127.0.0.1:1/v1/embeddings";
    let provider = OpenAiCompatibleEmbedder::new(endpoint, "model", "key", Duration::from_millis(100), 256).unwrap();
    assert_eq!(provider.embed(&["x".repeat(8193)]).await, Err(RagError::LimitExceeded));
    assert_eq!(provider.embed(&vec!["x".repeat(8192); 33]).await, Err(RagError::LimitExceeded));
    assert_eq!(provider.embed(&vec!["x".to_owned(); 33]).await, Err(RagError::LimitExceeded));
    assert!(OpenAiCompatibleEmbedder::new(endpoint, "model", "key", Duration::from_secs(1), 1).unwrap().with_max_in_flight(0).is_err());
    assert!(OpenAiCompatibleGenerator::new(endpoint, "model", "key", Duration::from_secs(1), 1024).unwrap().with_max_in_flight(65).is_err());
}

#[test]
fn malformed_bearer_credentials_are_rejected_at_configuration_time() {
    let url = "https://api.example/v1/model";
    for key in ["secret\r\nX-Injected: yes", "bad\0key", "bad\tkey"] {
        assert!(matches!(OpenAiCompatibleEmbedder::new(url, "model", key, Duration::from_secs(1), 1), Err(RagError::InvalidInput)));
        assert!(matches!(OpenAiCompatibleGenerator::new(url, "model", key, Duration::from_secs(1), 1024), Err(RagError::InvalidInput)));
    }
}

#[tokio::test]
async fn generator_rejects_empty_and_nul_containing_answers() {
    for response in [r#"{"choices":[{"message":{"content":""}}]}"#, r#"{"choices":[{"message":{"content":"a\u0000b"}}]}"#] {
        let (endpoint, worker) = serve_once(response);
        let generator = OpenAiCompatibleGenerator::new(&endpoint, "model", "key", Duration::from_secs(2), 4096).unwrap();
        assert_eq!(generator.generate("system", "question", 8).await, Err(RagError::Provider));
        worker.join().unwrap();
    }
}

// Only local, synthetic HTTP responses: no provider account or real model execution.
fn read_request(stream: &mut TcpStream) -> Value {
    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let (headers, mut body) = read_headers(stream);
    let content_len = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length").then(|| value.trim().parse::<usize>().unwrap())
        })
        .unwrap();
    let mut rest = vec![0; content_len.saturating_sub(body.len())];
    stream.read_exact(&mut rest).unwrap();
    body.extend(rest);
    serde_json::from_slice(&body).unwrap()
}

fn accept_bounded(listener: &TcpListener) -> TcpStream {
    listener.set_nonblocking(true).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                return stream;
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock && std::time::Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(2));
            }
            Err(err) => panic!("fixture expected local request: {err}"),
        }
    }
}

fn write_reply(stream: &mut TcpStream, status: &str, body: &str) {
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
        .unwrap();
}

fn held_then_answer_fixture(response: &'static str) -> (String, tokio::sync::oneshot::Receiver<()>, thread::JoinHandle<[Value; 2]>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1/mock", listener.local_addr().unwrap());
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let worker = thread::spawn(move || {
        let mut first = accept_bounded(&listener);
        let first_body = read_request(&mut first);
        entered_tx.send(()).unwrap();
        // Keep the first response deliberately unresolved until a distinct second dispatch.
        let mut second = accept_bounded(&listener);
        let second_body = read_request(&mut second);
        write_reply(&mut second, "200 OK", response);
        drop(first);
        [first_body, second_body]
    });
    (endpoint, entered_rx, worker)
}

#[tokio::test]
async fn dropping_embedding_future_releases_local_slot_without_automatic_resend() {
    let (endpoint, entered, worker) =
        held_then_answer_fixture(r#"{"data":[{"index":0,"embedding":[0.25,0.75]}],"usage":{"prompt_tokens":12,"total_tokens":12}}"#);
    let provider =
        OpenAiCompatibleEmbedder::new(&endpoint, "fixture-embed", "dummy-key", Duration::from_secs(3), 1).unwrap().with_max_in_flight(1).unwrap();
    let first = ["first-cancelled".to_owned()];
    let mut pending = provider.embed(&first);
    tokio::select! {
        result = &mut pending => panic!("request unexpectedly settled: {result:?}"),
        result = tokio::time::timeout(Duration::from_secs(2), entered) => result.unwrap().unwrap(),
    }
    assert_eq!(provider.embed(&["blocked".into()]).await, Err(RagError::LimitExceeded));
    drop(pending);
    assert_eq!(provider.embed(&["distinct-followup".into()]).await.unwrap(), [vec![0.25, 0.75]]);
    let [first_body, second_body] = worker.join().unwrap();
    assert_eq!(first_body, serde_json::json!({"model":"fixture-embed","input":["first-cancelled"]}));
    assert_eq!(second_body, serde_json::json!({"model":"fixture-embed","input":["distinct-followup"]}));
    // The typed vectors expose no provider usage; remote cancellation/billing is not asserted.
}

#[tokio::test]
async fn dropping_generation_future_releases_local_slot_and_preserves_typed_text_and_request_cap() {
    let (endpoint, entered, worker) = held_then_answer_fixture(
        r#"{"choices":[{"message":{"content":"fixture only"}}],"usage":{"prompt_tokens":12,"completion_tokens":2,"total_tokens":14}}"#,
    );
    let provider =
        OpenAiCompatibleGenerator::new(&endpoint, "fixture-chat", "dummy-key", Duration::from_secs(3), 4096).unwrap().with_max_in_flight(1).unwrap();
    // Invalid caps must fail without consuming either fixture connection.
    assert_eq!(provider.generate("policy", "invalid", 0).await, Err(RagError::LimitExceeded));
    assert_eq!(provider.generate("policy", "invalid", 4097).await, Err(RagError::LimitExceeded));
    let mut pending = provider.generate("policy", "first-cancelled", 1);
    tokio::select! {
        result = &mut pending => panic!("request unexpectedly settled: {result:?}"),
        result = tokio::time::timeout(Duration::from_secs(2), entered) => result.unwrap().unwrap(),
    }
    assert_eq!(provider.generate("policy", "blocked", 1).await, Err(RagError::LimitExceeded));
    drop(pending);
    assert_eq!(provider.generate("policy", "distinct-followup", 4096).await.unwrap(), "fixture only");
    let [first_body, second_body] = worker.join().unwrap();
    for (body, user, cap) in [(first_body, "first-cancelled", 1), (second_body, "distinct-followup", 4096)] {
        assert_eq!(
            body,
            serde_json::json!({
                "model":"fixture-chat", "messages":[{"role":"system","content":"policy"},{"role":"user","content":user}],
                "max_completion_tokens":cap, "stream":false
            })
        );
    }
    // max_completion_tokens is a requested cap, not observed or enforced provider billing.
}

#[tokio::test]
async fn generation_provider_errors_are_typed_and_do_not_return_raw_synthetic_payload() {
    for (status, response) in [
        ("429 Too Many Requests", r#"{"error":{"message":"private-fixture-marker"}}"#),
        ("502 Bad Gateway", r#"{"choices":[{"message":{"content":"private-fixture-marker"}}]}"#),
        ("200 OK", r#"{"choices":[{"message":{"content":{"private":"private-fixture-marker"}}}]}"#),
        ("200 OK", r#"{"choices":[{"message":{"content":null}}],"error":"private-fixture-marker"}"#),
        ("200 OK", "invalid JSON private-fixture-marker"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/v1/mock", listener.local_addr().unwrap());
        let worker = thread::spawn(move || {
            let mut stream = accept_bounded(&listener);
            let request = read_request(&mut stream);
            write_reply(&mut stream, status, response);
            request
        });
        let provider = OpenAiCompatibleGenerator::new(&endpoint, "fixture-chat", "dummy-key", Duration::from_secs(2), 4096).unwrap();
        let error = provider.generate("policy", "private-input-marker", 16).await.unwrap_err();
        assert_eq!(error, RagError::Provider);
        assert_eq!(error.to_string(), "embedding or generation provider failed");
        assert_eq!(format!("{error:?}"), "Provider");
        assert_eq!(worker.join().unwrap()["messages"][1]["content"], "private-input-marker");
    }
}

#[tokio::test]
async fn generator_timeout_is_distinct_and_does_not_return_fixture_response() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1/mock", listener.local_addr().unwrap());
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        let mut stream = accept_bounded(&listener);
        let request = read_request(&mut stream);
        entered_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        request
    });
    let provider = OpenAiCompatibleGenerator::new(&endpoint, "fixture-chat", "dummy-key", Duration::from_millis(500), 4096).unwrap();
    let (result, ()) = tokio::join!(provider.generate("policy", "timeout-input", 8), async {
        tokio::time::timeout(Duration::from_secs(2), entered_rx).await.unwrap().unwrap();
    });
    assert_eq!(result, Err(RagError::Timeout));
    release_tx.send(()).unwrap();
    assert_eq!(worker.join().unwrap()["messages"][1]["content"], "timeout-input");
}
