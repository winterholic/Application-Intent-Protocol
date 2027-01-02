//! D-8b at the broker: an endpoint that declares `StatusRetry` answers a listed provider status with a typed error carrying the
//! honoured `Retry-After`, and every other endpoint, status and entry point is exactly what it was.
use aip_execution::integrations::{Broker, EndpointConfig, Error, StatusRetry};
use serde_json::json;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::time::Duration;

fn endpoint(name: &str, address: SocketAddr) -> EndpointConfig {
    EndpointConfig {
        name: name.into(),
        url: format!("http://{address}/pay"),
        method: "POST".into(),
        timeout: Duration::from_secs(2),
        max_request_bytes: 1024,
        max_response_bytes: 1024,
        secret_header: None,
        resolved: vec![address],
        allow_loopback: true,
        allow_private_networks: false,
        circuit_breaker: None,
        oauth: None,
        query: None,
    }
}

/// Serves the given raw replies, one connection each, and returns the address and the keys the provider saw.
fn provider(replies: Vec<String>) -> (SocketAddr, std::thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let mut keys = Vec::new();
        for reply in replies {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut request = Vec::new();
            let mut buffer = [0_u8; 512];
            while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let n = stream.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..n]);
            }
            let head = String::from_utf8_lossy(&request).to_ascii_lowercase();
            keys.push(head.lines().find_map(|line| line.strip_prefix("idempotency-key:")).unwrap_or_default().trim().to_owned());
            stream.write_all(reply.as_bytes()).unwrap();
        }
        keys
    });
    (address, server)
}

fn reply(status: &str, headers: &str) -> String {
    format!("HTTP/1.1 {status}\r\n{headers}Content-Length: 2\r\nConnection: close\r\n\r\n{{}}")
}

#[tokio::test]
async fn a_listed_status_is_a_typed_retry_and_anything_else_is_the_plain_answer() {
    let (address, server) = provider(vec![
        reply("429 Too Many Requests", "Retry-After: 7\r\n"),
        reply("503 Service Unavailable", ""),
        reply("500 Internal Server Error", "Retry-After: 9\r\n"),
        reply("200 OK", ""),
        reply("429 Too Many Requests", "Retry-After: 99999\r\n"),
    ]);
    let rule = StatusRetry::new(&[429, 503], true).unwrap();
    let broker = Broker::new(vec![endpoint("pay", address)]).unwrap().with_status_retry(vec![("pay".into(), rule)]).unwrap();
    let input = json!({});
    let call = |key: &'static str| broker.call_durable("pay", &input, Some(key), None);

    assert_eq!(call("k").await, Err(Error::RetryStatus { status: 429, retry_after_ms: Some(7_000) }));
    assert_eq!(call("k").await, Err(Error::RetryStatus { status: 503, retry_after_ms: None }));
    // 500 is not listed: the ordinary answer, with the delta-seconds hint exactly as `call_as` has always returned it.
    let plain = call("k").await.unwrap();
    assert_eq!((plain.status, plain.retry_after_seconds), (500, Some(9)));
    assert_eq!(call("k").await.unwrap().status, 200);
    // The hint is bounded by the broker's own 3600 s, then cut to the 300 s ceiling of an honoured wait.
    assert_eq!(call("k").await, Err(Error::RetryStatus { status: 429, retry_after_ms: Some(300_000) }));
    let keys = server.join().unwrap();
    assert!(keys.iter().all(|key| *key == keys[0]), "one key for every resend: {keys:?}");
}

fn reply_with_body(status: &str, headers: &str, content_type: &str, body: &str) -> String {
    format!("HTTP/1.1 {status}\r\n{headers}Content-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}

/// The decision for a listed status is taken from the status and headers alone: a provider's error page is rarely JSON.
#[tokio::test]
async fn a_listed_status_is_retried_whatever_its_body_is() {
    let html = "<html><body><h1>503 Service Unavailable</h1></body></html>";
    let huge = "x".repeat(4096);
    let (address, server) = provider(vec![
        reply_with_body("503 Service Unavailable", "", "text/html", html),
        reply_with_body("429 Too Many Requests", "Retry-After: 3\r\n", "application/json", ""),
        reply_with_body("503 Service Unavailable", "Retry-After: 4\r\n", "text/plain", &huge),
        reply_with_body("429 Too Many Requests", "Retry-After: 5\r\n", "application/json", "{not json"),
        // An unlisted status keeps parsing its body exactly as before: the HTML page is an invalid JSON response.
        reply_with_body("502 Bad Gateway", "", "text/html", html),
        // `call_as` (no opt-in entry point) is unchanged too, for a listed status.
        reply_with_body("503 Service Unavailable", "", "text/html", html),
    ]);
    let rule = StatusRetry::new(&[429, 503], true).unwrap();
    let broker = Broker::new(vec![endpoint("pay", address)]).unwrap().with_status_retry(vec![("pay".into(), rule)]).unwrap();
    let input = json!({});
    let call = || broker.call_durable("pay", &input, Some("k"), None);
    assert_eq!(call().await, Err(Error::RetryStatus { status: 503, retry_after_ms: None }));
    assert_eq!(call().await, Err(Error::RetryStatus { status: 429, retry_after_ms: Some(3_000) }));
    assert_eq!(call().await, Err(Error::RetryStatus { status: 503, retry_after_ms: Some(4_000) }));
    assert_eq!(call().await, Err(Error::RetryStatus { status: 429, retry_after_ms: Some(5_000) }));
    assert_eq!(call().await, Err(Error::InvalidJsonResponse));
    assert_eq!(broker.call_as("pay", &input, Some("k"), None).await, Err(Error::InvalidJsonResponse));
    server.join().unwrap();
}

#[tokio::test]
async fn an_endpoint_without_the_declaration_and_every_other_entry_point_are_unchanged() {
    let (address, server) = provider(vec![
        reply("429 Too Many Requests", "Retry-After: 7\r\n"),
        reply("429 Too Many Requests", "Retry-After: 7\r\n"),
        reply("429 Too Many Requests", "Retry-After: 7\r\n"),
    ]);
    let rule = StatusRetry::new(&[429], true).unwrap();
    let declared = Broker::new(vec![endpoint("pay", address)]).unwrap().with_status_retry(vec![("pay".into(), rule)]).unwrap();
    // `call_as`/`call` (mail, operator tools, the MySQL job path) never turn a status into an error, even for a declared endpoint.
    assert_eq!(declared.call_as("pay", &json!({}), Some("k"), None).await.unwrap().status, 429);
    assert_eq!(declared.call("pay", &json!({})).await.unwrap().retry_after_seconds, Some(7));
    let undeclared = Broker::new(vec![endpoint("pay", address)]).unwrap();
    let response = undeclared.call_durable("pay", &json!({}), Some("k"), None).await.unwrap();
    assert_eq!((response.status, response.retry_after_seconds), (429, Some(7)));
    server.join().unwrap();
}

#[tokio::test]
async fn honour_off_and_http_dates_and_bad_headers() {
    let past = "Sun, 06 Nov 1994 08:49:37 GMT";
    let (address, server) = provider(vec![
        reply("429 Too Many Requests", "Retry-After: 7\r\n"),
        reply("429 Too Many Requests", &format!("Retry-After: {past}\r\n")),
        reply("429 Too Many Requests", "Retry-After: 5\r\nRetry-After: 10\r\n"),
        reply("429 Too Many Requests", "Retry-After: soon\r\n"),
        reply("429 Too Many Requests", "Retry-After: Wed, 31 Dec 2099 23:59:59 GMT\r\n"),
    ]);
    let off = StatusRetry::new(&[429], false).unwrap();
    let broker = Broker::new(vec![endpoint("pay", address)]).unwrap().with_status_retry(vec![("pay".into(), off)]).unwrap();
    assert_eq!(broker.call_durable("pay", &json!({}), Some("k"), None).await, Err(Error::RetryStatus { status: 429, retry_after_ms: None }));
    drop(broker);
    let on = StatusRetry::new(&[429], true).unwrap();
    let broker = Broker::new(vec![endpoint("pay", address)]).unwrap().with_status_retry(vec![("pay".into(), on)]).unwrap();
    let hints = [
        // A date in the past asks for no wait at all.
        Some(0),
        // Conflicting or malformed headers are not a hint.
        None,
        None,
        // A far-future date is cut to the ceiling.
        Some(300_000),
    ];
    for expected in hints {
        assert_eq!(broker.call_durable("pay", &json!({}), Some("k"), None).await, Err(Error::RetryStatus { status: 429, retry_after_ms: expected }));
    }
    server.join().unwrap();
}

#[test]
fn the_declaration_names_fixed_endpoints_once() {
    let address: SocketAddr = "127.0.0.1:9".parse().unwrap();
    let rule = || StatusRetry::new(&[503], true).unwrap();
    let build = || Broker::new(vec![endpoint("pay", address)]).unwrap();
    assert!(build().with_status_retry(vec![("other".into(), rule())]).is_err());
    assert!(build().with_status_retry(vec![("pay".into(), rule()), ("pay".into(), rule())]).is_err());
    assert!(build().with_status_retry(vec![("pay".into(), rule())]).is_ok());
    assert!(build().with_status_retry(vec![]).is_ok());
}
