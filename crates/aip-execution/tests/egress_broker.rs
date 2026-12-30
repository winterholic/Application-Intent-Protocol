//! HTTP-11 at the broker: a call over an operator-declared outbound limit is refused before it is sent, whatever counts it
//! (a fake counter here; PostgreSQL and MySQL counters have their own live tests).
use aip_execution::egress::{EgressDecision, EgressFuture, EgressLimiter, EgressLimits, EgressRate, EgressScope, EgressUnavailable, EgressWindow};
use aip_execution::integrations::{Broker, CircuitBreaker, EndpointConfig, Error};
use serde_json::json;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn provider(status: u16) -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut buffer = [0_u8; 2048];
            let _ = stream.read(&mut buffer);
            counter.fetch_add(1, Ordering::SeqCst);
            let _ = stream.write_all(
                format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: 2\r\n\r\n{{}}").as_bytes(),
            );
        }
    });
    (address, seen)
}

fn endpoint(address: SocketAddr, breaker: Option<CircuitBreaker>) -> EndpointConfig {
    EndpointConfig {
        name: "crm".into(),
        url: format!("http://127.0.0.1:{}/crm", address.port()),
        method: "POST".into(),
        timeout: Duration::from_secs(2),
        max_request_bytes: 1024,
        max_response_bytes: 1024,
        secret_header: None,
        resolved: vec![address],
        allow_loopback: true,
        allow_private_networks: false,
        circuit_breaker: breaker,
        oauth: None,
        query: None,
    }
}

fn rate(limit: u32) -> EgressRate {
    EgressRate { sustained: EgressWindow { limit, window: Duration::from_secs(60) }, burst: None }
}

/// Admits `allowed` calls, then refuses; records every scope set it was asked about.
struct Fake {
    allowed: AtomicUsize,
    asked: Mutex<Vec<Vec<EgressScope>>>,
    broken: bool,
}
impl Fake {
    fn new(allowed: usize, broken: bool) -> Arc<Self> {
        Arc::new(Self { allowed: AtomicUsize::new(allowed), asked: Mutex::new(Vec::new()), broken })
    }
}
impl EgressLimiter for Fake {
    fn admit<'a>(&'a self, scopes: &'a [EgressScope]) -> EgressFuture<'a> {
        Box::pin(async move {
            self.asked.lock().unwrap().push(scopes.to_vec());
            if self.broken {
                return Err(EgressUnavailable);
            }
            let left = self.allowed.load(Ordering::SeqCst);
            if left == 0 {
                return Ok(EgressDecision::Limited { retry_after_ms: 1234 });
            }
            self.allowed.store(left - 1, Ordering::SeqCst);
            Ok(EgressDecision::Allowed)
        })
    }
}

fn limited(address: SocketAddr, breaker: Option<CircuitBreaker>, limits: EgressLimits) -> Broker {
    Broker::new(vec![endpoint(address, breaker)]).unwrap().with_egress_limits(vec![("crm".into(), limits)]).unwrap()
}

#[tokio::test]
async fn a_call_over_the_limit_is_refused_with_the_retry_hint_and_never_sent() {
    let (address, seen) = provider(200);
    let broker = limited(address, None, EgressLimits { endpoint: Some(rate(2)), principal: None });
    let fake = Fake::new(2, false);
    assert!(broker.install_egress_limiter(fake.clone()));
    assert!(!broker.install_egress_limiter(Fake::new(100, false)), "the first limiter stays");
    assert!(broker.call("crm", &json!({})).await.is_ok());
    assert!(broker.call("crm", &json!({})).await.is_ok());
    assert_eq!(broker.call("crm", &json!({})).await.unwrap_err(), Error::RateLimited { retry_after_ms: 1234 });
    assert_eq!(seen.load(Ordering::SeqCst), 2);
    assert_eq!(fake.asked.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn limiter_failure_or_a_missing_limiter_fails_closed() {
    let (address, seen) = provider(200);
    let limits = EgressLimits { endpoint: Some(rate(2)), principal: None };
    let missing = limited(address, None, limits);
    assert_eq!(missing.call("crm", &json!({})).await.unwrap_err(), Error::RateLimitUnavailable);
    let broken = limited(address, None, limits);
    broken.install_egress_limiter(Fake::new(10, true));
    assert_eq!(broken.call("crm", &json!({})).await.unwrap_err(), Error::RateLimitUnavailable);
    assert_eq!(seen.load(Ordering::SeqCst), 0);
    // An operator command sends one call by hand without the shared counters.
    missing.bypass_egress_limits();
    assert!(missing.call("crm", &json!({})).await.is_ok());
    assert!(!missing.has_egress_limits());
    assert_eq!(seen.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_refusal_is_not_a_provider_failure_for_the_circuit_breaker_and_an_open_circuit_spends_no_quota() {
    let (address, seen) = provider(503);
    let breaker = CircuitBreaker { failure_threshold: 2, open_for: Duration::from_secs(60) };
    let broker = limited(address, Some(breaker), EgressLimits { endpoint: Some(rate(1)), principal: None });
    let fake = Fake::new(1, false);
    broker.install_egress_limiter(fake.clone());
    // One provider failure (503) uses the only admission; the refusals after it must not count as failures.
    assert_eq!(broker.call("crm", &json!({})).await.unwrap().status, 503);
    for _ in 0..5 {
        assert_eq!(broker.call("crm", &json!({})).await.unwrap_err(), Error::RateLimited { retry_after_ms: 1234 });
    }
    assert_eq!(fake.asked.lock().unwrap().len(), 6);
    // Another real failure is the breaker's second: it opens only now, so the refusals were not counted.
    fake.allowed.store(1, Ordering::SeqCst);
    assert_eq!(broker.call("crm", &json!({})).await.unwrap().status, 503);
    let asked = fake.asked.lock().unwrap().len();
    assert_eq!(broker.call("crm", &json!({})).await.unwrap_err(), Error::CircuitOpen);
    assert_eq!(fake.asked.lock().unwrap().len(), asked, "an open circuit must not spend or consult the quota");
    assert_eq!(seen.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn the_principal_selects_its_own_bucket_and_scope_names_hide_the_inputs() {
    let (address, _seen) = provider(200);
    let limits = EgressLimits { endpoint: Some(rate(100)), principal: Some(rate(1)) };
    let broker = limited(address, None, limits);
    let fake = Fake::new(100, false);
    broker.install_egress_limiter(fake.clone());
    broker.call_as("crm", &json!({}), None, Some("alice-owner-digest")).await.unwrap();
    broker.call_as("crm", &json!({}), None, Some("bob-owner-digest")).await.unwrap();
    broker.call("crm", &json!({})).await.unwrap();
    let asked = fake.asked.lock().unwrap().clone();
    assert!(asked.iter().all(|scopes| scopes.len() == 2));
    // Endpoint bucket (first) is shared; the principal bucket (second) differs per principal, the system bucket included.
    assert_eq!(asked[0][0], asked[1][0]);
    assert_ne!(asked[0][1].key, asked[1][1].key);
    assert_ne!(asked[0][1].key, asked[2][1].key);
    for scope in asked.iter().flatten() {
        assert!(!scope.key.contains("crm") && !scope.key.contains("alice") && scope.key.len() == 64);
    }
}

#[test]
fn invalid_limits_and_unknown_endpoints_are_configuration_errors() {
    let (address, _seen) = provider(200);
    let build =
        |name: &str, limits: EgressLimits| Broker::new(vec![endpoint(address, None)]).unwrap().with_egress_limits(vec![(name.into(), limits)]);
    assert!(build("crm", EgressLimits { endpoint: Some(rate(1)), principal: None }).is_ok());
    assert!(matches!(build("missing", EgressLimits { endpoint: Some(rate(1)), principal: None }), Err(Error::InvalidConfiguration)));
    assert!(matches!(build("crm", EgressLimits::default()), Err(Error::InvalidConfiguration)));
    assert!(matches!(build("crm", EgressLimits { endpoint: Some(rate(0)), principal: None }), Err(Error::InvalidConfiguration)));
    let duplicate = Broker::new(vec![endpoint(address, None)]).unwrap().with_egress_limits(vec![
        ("crm".into(), EgressLimits { endpoint: Some(rate(1)), principal: None }),
        ("crm".into(), EgressLimits { endpoint: Some(rate(2)), principal: None }),
    ]);
    assert!(matches!(duplicate, Err(Error::InvalidConfiguration)));
}

#[test]
fn limits_do_not_change_the_fingerprint_of_the_endpoints() {
    let (address, _seen) = provider(200);
    let plain = Broker::new(vec![endpoint(address, None)]).unwrap();
    let limited = limited(address, None, EgressLimits { endpoint: Some(rate(3)), principal: Some(rate(1)) });
    assert_eq!(plain.fingerprint(), limited.fingerprint(), "existing jobs and journals stay bound to the same broker digest");
}

#[tokio::test]
async fn a_streaming_endpoint_is_limited_like_a_fixed_one_and_a_refused_open_sends_nothing() {
    use aip_execution::integrations::{StreamEndpointConfig, StreamFormat};
    let (address, seen) = provider(200);
    let mut config = endpoint(address, None);
    config.name = "chat".into();
    config.url = format!("http://127.0.0.1:{}/stream", address.port());
    let stream = StreamEndpointConfig {
        endpoint: config,
        format: StreamFormat::Ndjson,
        max_frame_bytes: 512,
        max_frames: 8,
        stream_timeout: Duration::from_secs(5),
    };
    let broker = Arc::new(
        Broker::new(vec![])
            .unwrap()
            .with_streams(vec![stream])
            .unwrap()
            .with_egress_limits(vec![("chat".into(), EgressLimits { endpoint: Some(rate(1)), principal: None })])
            .unwrap(),
    );
    // No limiter installed: closed.
    assert_eq!(broker.open_stream("chat", &json!({}), Some("k")).await.err(), Some(Error::RateLimitUnavailable));
    broker.install_egress_limiter(Fake::new(1, false));
    assert!(broker.open_stream_as("chat", &json!({}), Some("k"), Some("alice")).await.is_ok());
    assert_eq!(broker.open_stream_as("chat", &json!({}), Some("k2"), Some("alice")).await.err(), Some(Error::RateLimited { retry_after_ms: 1234 }));
    assert_eq!(seen.load(Ordering::SeqCst), 1);
}
