use aip_execution::integrations::{Broker, EndpointConfig};
use serde_json::json;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::time::Duration;

fn config(url: String, resolved: Vec<SocketAddr>, allow_loopback: bool) -> EndpointConfig {
    EndpointConfig {
        name: "crm.createTicket".into(),
        url,
        method: "POST".into(),
        timeout: Duration::from_secs(2),
        max_request_bytes: 1024,
        max_response_bytes: 1024,
        secret_header: Some(("x-api-key".into(), "server-secret-value".into())),
        resolved,
        allow_loopback,
        allow_private_networks: false,
        circuit_breaker: None,
        oauth: None,
        query: None,
    }
}

#[test]
fn endpoint_configuration_rejects_user_controlled_or_private_destinations() {
    let private = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), 443);
    assert!(Broker::new(vec![config("https://api.example/v1".into(), vec![private], false)]).is_err());
    for special in [
        "[2002:0808:0808::1]:443",
        "[::ffff:127.0.0.1]:443",
        "[2001:20::1]:443",
        "[2001:2f::1]:443",
        "[2001:2::1]:443",
        "[3fff:100::1]:443",
        "[5f00::1]:443",
        "0.1.2.3:443",
    ] {
        let address = special.parse().unwrap();
        assert!(Broker::new(vec![config("https://api.example/v1".into(), vec![address], false)]).is_err());
    }
    assert!(Broker::new(vec![config("http://api.example/v1".into(), vec!["1.1.1.1:443".parse().unwrap()], false)]).is_err());
    assert!(Broker::new(vec![config("https://user:pass@api.example/v1".into(), vec!["1.1.1.1:443".parse().unwrap()], false)]).is_err());
    assert!(Broker::new(vec![config("https://api.example/v1".into(), vec![], false)]).is_err());
    let loopback_http = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), 80);
    assert!(Broker::new(vec![config("http://127.0.0.1/v1".into(), vec![loopback_http], true)]).is_ok());
    let mut reserved = config("https://api.example/v1".into(), vec!["1.1.1.1:443".parse().unwrap()], false);
    reserved.secret_header = Some(("Idempotency-Key".into(), "must-not-override".into()));
    assert!(Broker::new(vec![reserved]).is_err());
}

#[test]
fn private_networks_require_endpoint_opt_in_and_allow_loopback_https_when_enabled() {
    let loopback = "127.0.0.1:443".parse().unwrap();
    let private = "10.24.0.8:443".parse().unwrap();
    for address in [loopback, private] {
        let endpoint = config("https://internal.example/health".into(), vec![address], false);
        assert!(Broker::new(vec![endpoint]).is_err(), "private destination must default to denied");

        let mut endpoint = config("https://internal.example/health".into(), vec![address], false);
        endpoint.allow_private_networks = true;
        assert!(Broker::new(vec![endpoint]).is_ok(), "explicit private-network opt-in should permit internal HTTPS");
    }

    let mut localhost = config("https://127.0.0.1/health".into(), vec![loopback], false);
    localhost.allow_private_networks = true;
    assert!(Broker::new(vec![localhost]).is_ok());

    for special in ["169.254.1.2:443", "224.0.0.1:443", "0.0.0.0:443", "[fe80::1]:443", "[ff02::1]:443"] {
        let mut endpoint = config("https://internal.example/health".into(), vec![special.parse().unwrap()], false);
        endpoint.allow_private_networks = true;
        assert!(Broker::new(vec![endpoint]).is_err(), "private-network opt-in must not permit special-use destinations");
    }
}

#[test]
fn ipv6_literal_cannot_bypass_the_vetted_destination_set() {
    for url in ["https://[::1]/", "https://[::ffff:127.0.0.1]/", "https://[fe80::1]/"] {
        let endpoint = config(url.into(), vec!["1.1.1.1:443".parse().unwrap()], false);
        assert!(Broker::new(vec![endpoint]).is_err(), "unvetted literal accepted: {url}");
    }
}

#[test]
fn ipv6_loopback_requires_opt_in_and_matching_addresses() {
    let address = "[::1]:80".parse().unwrap();
    assert!(Broker::new(vec![config("http://[::1]/".into(), vec![address], false)]).is_err());
    assert!(Broker::new(vec![config("http://[::1]/".into(), vec![address], true)]).is_ok());
    let address = "[::1]:443".parse().unwrap();
    let mut endpoint = config("https://[::1]/".into(), vec![address], false);
    endpoint.allow_private_networks = true;
    assert!(Broker::new(vec![endpoint]).is_ok());
}

#[test]
fn fingerprint_is_order_independent_and_changes_with_effective_configuration() {
    let a = config("https://api.example/v1".into(), vec!["1.1.1.1:443".parse().unwrap()], false);
    let mut b = config("https://api.example/other".into(), vec!["8.8.8.8:443".parse().unwrap()], false);
    b.name = "crm.lookup".into();
    let first = Broker::new(vec![a, b]).unwrap();
    let a = config("https://api.example/v1".into(), vec!["1.1.1.1:443".parse().unwrap()], false);
    let mut b = config("https://api.example/other".into(), vec!["8.8.8.8:443".parse().unwrap()], false);
    b.name = "crm.lookup".into();
    let same = Broker::new(vec![b, a]).unwrap();
    assert_eq!(first.fingerprint(), same.fingerprint());

    let mut rotated = config("https://api.example/v1".into(), vec!["1.1.1.1:443".parse().unwrap()], false);
    rotated.secret_header = Some(("x-api-key".into(), "rotated-secret".into()));
    let unchanged = config("https://api.example/v1".into(), vec!["1.1.1.1:443".parse().unwrap()], false);
    assert_ne!(Broker::new(vec![unchanged]).unwrap().fingerprint(), Broker::new(vec![rotated]).unwrap().fingerprint());

    let mut private_networks = config("https://api.example/v1".into(), vec!["1.1.1.1:443".parse().unwrap()], false);
    private_networks.allow_private_networks = true;
    let default_policy = config("https://api.example/v1".into(), vec!["1.1.1.1:443".parse().unwrap()], false);
    assert_ne!(Broker::new(vec![default_policy]).unwrap().fingerprint(), Broker::new(vec![private_networks]).unwrap().fingerprint());
}

#[tokio::test]
async fn named_call_uses_server_endpoint_secret_and_returns_only_bounded_json() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let mut keys = Vec::new();
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_request(&mut stream);
            assert!(request.to_ascii_lowercase().contains("x-api-key: server-secret-value"));
            assert!(request.contains("\"ticket\":\"T-1\""));
            let key = request
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase().strip_prefix("idempotency-key:").map(|_| line.split_once(':').unwrap().1.trim().to_owned())
                })
                .unwrap();
            keys.push(key);
            let body = br#"{"ok":true,"ticket":"T-1"}"#;
            write!(
                stream,
                "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nRetry-After: 7200\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(body).unwrap();
        }
        keys
    });

    let broker = Broker::new(vec![config(format!("http://{address}/tickets"), vec![address], true)]).unwrap();
    assert!(broker.contains("crm.createTicket"));
    assert!(!broker.contains("crm.deleteTicket"));
    let response = broker.call_with_key("crm.createTicket", &json!({"ticket":"T-1"}), Some("run-1/effect-1")).await.unwrap();
    let retry = broker.call_with_key("crm.createTicket", &json!({"ticket":"T-1"}), Some("run-1/effect-1")).await.unwrap();
    let keys = server.join().unwrap();

    assert_eq!(response.status, 201);
    assert_eq!(response.body, json!({"ok":true,"ticket":"T-1"}));
    assert_eq!(response.retry_after_seconds, Some(3600));
    assert_eq!(retry, response);
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0], keys[1]);
    assert!(!keys[0].contains("run-1"));
    assert!(broker.call("https://attacker.example", &json!({})).await.is_err());
    assert!(broker.call("crm.createTicket", &json!("x".repeat(1025))).await.is_err());
}

#[tokio::test]
async fn retry_after_hint_is_bounded_and_ambiguous_headers_do_not_resend() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        for headers in ["Retry-After: 18446744073709551616000\r\n", "Retry-After: 5\r\nRetry-After: 10\r\n", "Retry-After: +5\r\n"] {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let _ = read_request(&mut stream);
            write!(stream, "HTTP/1.1 429 Too Many Requests\r\n{headers}Content-Length: 2\r\nConnection: close\r\n\r\n{{}}").unwrap();
        }
    });
    let broker = Broker::new(vec![config(format!("http://{address}/tickets"), vec![address], true)]).unwrap();
    for expected in [Some(3600), None, None] {
        let response = broker.call("crm.createTicket", &json!({})).await.unwrap();
        assert_eq!(response.status, 429);
        assert_eq!(response.retry_after_seconds, expected);
        assert_eq!(response.body, json!({}));
    }
    server.join().unwrap();
}

#[tokio::test]
async fn refused_connection_is_not_sent_but_response_loss_after_request_is_uncertain() {
    use aip_execution::integrations::Error;
    let reserved = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = reserved.local_addr().unwrap();
    drop(reserved);
    let broker = Broker::new(vec![config(format!("http://127.0.0.1:{}/effect", address.port()), vec![address], true)]).unwrap();
    assert_eq!(broker.call_with_key("crm.createTicket", &json!({"message":"not-sent"}), Some("retry-me")).await, Err(Error::NotSent));
    let mut endpoint = config(format!("http://127.0.0.1:{}/effect", address.port()), vec![address], true);
    endpoint.circuit_breaker = Some(aip_execution::integrations::CircuitBreaker { failure_threshold: 1, open_for: Duration::from_secs(10) });
    let broker = Broker::new(vec![endpoint]).unwrap();
    assert_eq!(broker.call("crm.createTicket", &json!({})).await, Err(Error::NotSent));
    assert_eq!(broker.call("crm.createTicket", &json!({})).await, Err(Error::CircuitOpen), "connection failures must still count toward the breaker");

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let provider = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut request = Vec::new();
        let mut buffer = [0_u8; 1024];
        loop {
            let n = stream.read(&mut buffer).unwrap();
            assert_ne!(n, 0, "provider must receive the full request body");
            request.extend_from_slice(&buffer[..n]);
            if let Some(boundary) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&request[..boundary]).to_ascii_lowercase();
                let length: usize = headers.lines().find_map(|line| line.strip_prefix("content-length:")).unwrap().trim().parse().unwrap();
                if request.len() >= boundary + 4 + length {
                    assert_eq!(serde_json::from_slice::<serde_json::Value>(&request[boundary + 4..]).unwrap(), json!({"message":"received"}));
                    break;
                }
            }
        }
        // The provider performed the effect, then the response was lost. Do not classify this as safe to resend.
        stream.shutdown(std::net::Shutdown::Both).unwrap();
    });
    let broker = Broker::new(vec![config(format!("http://127.0.0.1:{}/effect", address.port()), vec![address], true)]).unwrap();
    assert!(matches!(broker.call_with_key("crm.createTicket", &json!({"message":"received"}), Some("uncertain")).await, Err(Error::Transport(_))));
    provider.join().unwrap();
}

#[tokio::test]
async fn endpoint_response_over_limit_is_rejected() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = read_request(&mut stream);
        let body = br#"{"this":"is too long"}"#;
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
        stream.write_all(body).unwrap();
    });
    let mut endpoint = config(format!("http://{address}/large"), vec![address], true);
    endpoint.max_response_bytes = 8;
    let broker = Broker::new(vec![endpoint]).unwrap();

    assert!(broker.call("crm.createTicket", &json!({})).await.is_err());
    server.join().unwrap();
}

fn read_request(stream: &mut std::net::TcpStream) -> String {
    let mut bytes = Vec::new();
    let mut one = [0; 1];
    while !bytes.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut one).unwrap();
        bytes.push(one[0]);
    }
    let headers = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
    let content_length =
        headers.lines().find_map(|line| line.strip_prefix("content-length:")).and_then(|value| value.trim().parse::<usize>().ok()).unwrap_or(0);
    let mut body = vec![0; content_length];
    stream.read_exact(&mut body).unwrap();
    bytes.extend_from_slice(&body);
    String::from_utf8_lossy(&bytes).into_owned()
}

#[tokio::test]
async fn circuit_breaker_stops_sending_after_consecutive_failures_and_closes_after_a_good_trial() {
    use aip_execution::integrations::{CircuitBreaker, Error};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let healthy = Arc::new(AtomicBool::new(false));
    let (seen, ok) = (requests.clone(), healthy.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut buffer = [0_u8; 4096];
            let _ = stream.read(&mut buffer);
            seen.fetch_add(1, Ordering::SeqCst);
            let status = if ok.load(Ordering::SeqCst) { "200 OK" } else { "503 Service Unavailable" };
            let _ = stream.write_all(
                format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: 2\r\n\r\n{{}}").as_bytes(),
            );
        }
    });
    let mut endpoint = config(format!("http://127.0.0.1:{}/hook", address.port()), vec![address], true);
    endpoint.secret_header = None;
    endpoint.circuit_breaker = Some(CircuitBreaker { failure_threshold: 2, open_for: Duration::from_millis(300) });
    let broker = Broker::new(vec![endpoint]).unwrap();

    // A 5xx is still returned to the caller; it only counts toward opening the circuit.
    assert_eq!(broker.call("crm.createTicket", &json!({})).await.unwrap().status, 503);
    assert_eq!(broker.call("crm.createTicket", &json!({})).await.unwrap().status, 503);
    assert_eq!(broker.call("crm.createTicket", &json!({})).await, Err(Error::CircuitOpen));
    assert_eq!(requests.load(Ordering::SeqCst), 2, "an open circuit must not contact the provider");

    // After the open period one trial goes through; a failing trial reopens the circuit.
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert_eq!(broker.call("crm.createTicket", &json!({})).await.unwrap().status, 503);
    assert_eq!(broker.call("crm.createTicket", &json!({})).await, Err(Error::CircuitOpen));
    assert_eq!(requests.load(Ordering::SeqCst), 3);

    // A successful trial closes it again.
    healthy.store(true, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert_eq!(broker.call("crm.createTicket", &json!({})).await.unwrap().status, 200);
    assert_eq!(broker.call("crm.createTicket", &json!({})).await.unwrap().status, 200);
    assert_eq!(requests.load(Ordering::SeqCst), 5);

    let mut invalid = config("https://api.example/v1".into(), vec!["1.1.1.1:443".parse().unwrap()], false);
    invalid.circuit_breaker = Some(CircuitBreaker { failure_threshold: 0, open_for: Duration::from_secs(1) });
    assert!(Broker::new(vec![invalid]).is_err());
}

#[tokio::test]
async fn oauth_client_credentials_token_is_fetched_cached_refreshed_on_401_and_never_sent_without_one() {
    use aip_execution::integrations::{Error, OAuthConfig};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    // Which token the provider currently issues and accepts; None makes the token endpoint fail.
    let current = Arc::new(Mutex::new(Some("t1".to_string())));
    let (fetches, api_calls) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let token_requests = Arc::new(Mutex::new(Vec::<String>::new()));
    let (issued, fetched, called, seen) = (current.clone(), fetches.clone(), api_calls.clone(), token_requests.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut buffer = vec![0_u8; 8192];
            let read = stream.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let token = issued.lock().unwrap().clone();
            let (status, body) = if request.starts_with("POST /token") {
                fetched.fetch_add(1, Ordering::SeqCst);
                seen.lock().unwrap().push(request.clone());
                match token {
                    Some(token) => ("200 OK", format!("{{\"access_token\":\"{token}\",\"token_type\":\"Bearer\",\"expires_in\":3600}}")),
                    None => ("500 Internal Server Error", "{}".to_string()),
                }
            } else {
                called.fetch_add(1, Ordering::SeqCst);
                let authorized = token.is_some_and(|token| request.to_ascii_lowercase().contains(&format!("authorization: bearer {token}")));
                if authorized { ("200 OK", "{\"ok\":true}".to_string()) } else { ("401 Unauthorized", "{}".to_string()) }
            };
            let _ = stream.write_all(
                format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}", body.len())
                    .as_bytes(),
            );
        }
    });
    let endpoint = |basic: bool| {
        let mut endpoint = config(format!("http://127.0.0.1:{}/api", address.port()), vec![address], true);
        endpoint.secret_header = None;
        endpoint.oauth = Some(OAuthConfig {
            token_url: format!("http://127.0.0.1:{}/token", address.port()),
            resolved: vec![address],
            client_id: "client-a".into(),
            client_secret: "secret-a".into(),
            scope: Some("tickets.write".into()),
            basic_auth: basic,
        });
        endpoint
    };
    let broker = Broker::new(vec![endpoint(true)]).unwrap();
    let input = json!({});
    let (one, two) = tokio::join!(broker.call("crm.createTicket", &input), broker.call("crm.createTicket", &input));
    assert_eq!(one.unwrap().status, 200);
    assert_eq!(two.unwrap().status, 200);
    assert_eq!(broker.call("crm.createTicket", &input).await.unwrap().status, 200);
    assert_eq!(fetches.load(Ordering::SeqCst), 1, "concurrent misses share one refresh and subsequent calls reuse it");
    let first = token_requests.lock().unwrap()[0].clone();
    assert!(first.contains("grant_type=client_credentials") && first.contains("scope=tickets.write"), "{first}");
    // client_secret_basic: base64("client-a:secret-a"), and the secret is not in the form body.
    assert!(first.contains("authorization: Basic Y2xpZW50LWE6c2VjcmV0LWE="), "{first}");
    assert!(!first.contains("client_secret="), "{first}");

    // The provider rotates its token: the stale one is rejected once, then a fresh one is fetched.
    *current.lock().unwrap() = Some("t2".into());
    assert_eq!(broker.call("crm.createTicket", &json!({})).await.unwrap().status, 401);
    assert_eq!(broker.call("crm.createTicket", &json!({})).await.unwrap().status, 200);
    assert_eq!(fetches.load(Ordering::SeqCst), 2);

    // Without a token the API is never contacted, which is a certain not-sent outcome.
    *current.lock().unwrap() = None;
    let before = api_calls.load(Ordering::SeqCst);
    let post = Broker::new(vec![endpoint(false)]).unwrap();
    assert_eq!(post.call("crm.createTicket", &json!({})).await, Err(Error::TokenUnavailable));
    assert_eq!(api_calls.load(Ordering::SeqCst), before);
    let last = token_requests.lock().unwrap().last().unwrap().clone();
    assert!(last.contains("client_id=client-a") && last.contains("client_secret=secret-a"), "client_secret_post sends form fields: {last}");

    // A successful token HTTP response is not sufficient authorization: the
    // broker must reject a malformed bearer value before contacting the API.
    *current.lock().unwrap() = Some("bad token".into());
    let malformed = Broker::new(vec![endpoint(true)]).unwrap();
    let before = api_calls.load(Ordering::SeqCst);
    assert_eq!(malformed.call("crm.createTicket", &json!({})).await, Err(Error::TokenUnavailable));
    assert_eq!(api_calls.load(Ordering::SeqCst), before);

    // A colon in the client id is data, not the Basic separator;
    // reserved characters and spaces use OAuth form encoding first.
    *current.lock().unwrap() = Some("t3".into());
    let mut special = endpoint(true);
    let credentials = special.oauth.as_mut().unwrap();
    credentials.client_id = "client:a b".into();
    credentials.client_secret = "s+&=".into();
    let special = Broker::new(vec![special]).unwrap();
    assert_eq!(special.call("crm.createTicket", &input).await.unwrap().status, 200);
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD.encode("client%3Aa+b:s%2B%26%3D");
    let last = token_requests.lock().unwrap().last().unwrap().clone();
    assert!(last.contains(&format!("authorization: Basic {encoded}")));

    let mut clash = endpoint(true);
    clash.secret_header = Some(("Authorization".into(), "Bearer static".into()));
    assert!(Broker::new(vec![clash]).is_err(), "a static authorization header cannot shadow the OAuth token");
    let mut leaked = endpoint(true);
    leaked.oauth.as_mut().unwrap().token_url = "https://10.0.0.5/token".into();
    leaked.oauth.as_mut().unwrap().resolved = vec!["10.0.0.5:443".parse().unwrap()];
    assert!(Broker::new(vec![leaked]).is_err(), "the token endpoint follows the same private-network rule");
}

#[test]
fn oauth_config_debug_output_never_contains_the_client_secret() {
    let oauth = aip_execution::integrations::OAuthConfig {
        token_url: "https://auth.example/private-path?key=url-secret".into(),
        resolved: vec!["1.1.1.1:443".parse().unwrap()],
        client_id: "private-client-id".into(),
        client_secret: "super-secret-value".into(),
        scope: Some("private-scope".into()),
        basic_auth: true,
    };
    let text = format!("{oauth:?}");
    for secret in ["super-secret-value", "url-secret", "private-path", "private-client-id", "private-scope"] {
        assert!(!text.contains(secret), "OAuth debug exposed configuration data");
    }
}

fn query_config(url: String, address: SocketAddr, allowed: &[&str], secret: Option<(&str, &str)>) -> EndpointConfig {
    let mut config = config(url, vec![address], true);
    config.method = "GET".into();
    config.secret_header = None;
    config.query = Some(aip_execution::integrations::QueryConfig {
        allowed: allowed.iter().map(|name| (*name).to_string()).collect(),
        secret: secret.map(|(name, value)| (name.to_string(), value.to_string())),
    });
    config
}

#[tokio::test]
async fn a_query_endpoint_sends_only_allowed_scalar_parameters_and_adds_the_server_secret() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let request = read_request(&mut stream);
        let body = br#"{"items":[]}"#;
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
        stream.write_all(body).unwrap();
        request
    });
    let broker = Broker::new(vec![query_config(
        format!("http://{address}/youtube/v3/videos"),
        address,
        &["part", "pageToken", "maxResults", "q"],
        Some(("key", "api-key-from-the-server")),
    )])
    .unwrap();
    let response = broker
        .call("crm.createTicket", &json!({"part": "snippet,contentDetails", "maxResults": 50, "q": "먹방 한국 &x=1", "pageToken": "CAUQAA"}))
        .await
        .unwrap();
    assert_eq!(response.body, json!({"items": []}));
    let request = server.join().unwrap();
    let line = request.lines().next().unwrap();
    assert!(line.starts_with("GET /youtube/v3/videos?"), "{line}");
    // The values are percent-encoded: a caller cannot add a parameter through a value.
    assert!(line.contains("maxResults=50") && line.contains("pageToken=CAUQAA") && line.contains("part=snippet%2CcontentDetails"), "{line}");
    assert!(line.contains("q=%EB%A8%B9%EB%B0%A9+%ED%95%9C%EA%B5%AD+%26x%3D1"), "{line}");
    assert!(line.contains("key=api-key-from-the-server"), "{line}");
    assert!(!request.to_ascii_lowercase().contains("content-type: application/json"), "a GET carries no JSON body: {request}");

    // Nothing leaves for an unknown name, the secret's own name, a nested value or a missing object.
    for input in [json!({"regionCode": "KR"}), json!({"key": "attacker"}), json!({"q": ["a"]}), json!({"q": {"a": 1}}), json!("q")] {
        assert!(matches!(broker.call("crm.createTicket", &input).await, Err(aip_execution::integrations::Error::InvalidQuery)), "{input}");
    }
    // A value over 2048 bytes never leaves either (the request limit of this endpoint is 1024 bytes, which answers first).
    assert!(broker.call("crm.createTicket", &json!({"q": "x".repeat(2049)})).await.is_err());
}

#[tokio::test]
async fn lost_query_response_does_not_expose_secret_or_caller_url_values() {
    use aip_execution::integrations::Error;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let request = read_request(&mut stream);
        assert!(request.contains("secret-regression-value"));
        assert!(request.contains("private-caller-value"));
        // The body is intentionally incomplete after the response headers.
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{}").unwrap();
    });
    let broker =
        Broker::new(vec![query_config(format!("http://{address}/search"), address, &["q"], Some(("key", "secret-regression-value")))]).unwrap();
    let error = broker.call("crm.createTicket", &json!({"q":"private-caller-value"})).await.unwrap_err();
    assert_eq!(error, Error::Transport("HTTP transport failed".into()));
    server.join().unwrap();
}

#[tokio::test]
async fn outbound_webhook_rejects_invalid_delivery_id_before_network() {
    use aip_execution::integrations::{Error, WebhookSenderConfig};
    let broker = Broker::new(vec![])
        .unwrap()
        .with_webhooks(vec![WebhookSenderConfig {
            name: "subscriber".into(),
            secret: vec![1; 32],
            previous_secrets: vec![],
            timeout: Duration::from_secs(1),
            max_request_bytes: 1024,
            allow_loopback: true,
        }])
        .unwrap();
    for id in ["", "bad\nheader", "bad\rheader", " msg", "msg ", " ", "msg\t1", "메시지", "msg\u{007f}"] {
        assert_eq!(broker.deliver_webhook("subscriber", "http://127.0.0.1:1/", &json!({}), id).await, Err(Error::DestinationRejected));
    }
    let oversized = json!({"text":"x".repeat(1024)});
    for url in ["http://example.invalid/", "https://user:secret@example.invalid/", "https://example.invalid/#fragment"] {
        assert_eq!(broker.deliver_webhook("subscriber", url, &oversized, "valid-id").await, Err(Error::DestinationRejected));
    }
    // A valid HTTPS URL with a deliberately unresolvable domain must fail on
    // payload size, not depend on DNS availability or destination resolution.
    assert_eq!(broker.deliver_webhook("subscriber", "https://example.invalid/", &oversized, "valid-id").await, Err(Error::RequestTooLarge));
}

#[test]
fn query_endpoint_configuration_is_closed_and_part_of_the_fingerprint() {
    let address: SocketAddr = "127.0.0.1:9".parse().unwrap();
    let url = || format!("http://{address}/v3/videos");
    assert!(Broker::new(vec![query_config(url(), address, &["part"], Some(("key", "k")))]).is_ok());
    assert!(Broker::new(vec![query_config(url(), address, &[], Some(("key", "k")))]).is_ok(), "a fixed query with only the secret is allowed");
    for bad in [
        query_config(url(), address, &[], None),
        query_config(url(), address, &["part", "part"], None),
        query_config(url(), address, &["bad name"], None),
        query_config(url(), address, &["key"], Some(("key", "k"))),
        query_config(url(), address, &["part"], Some(("", "k"))),
        query_config(url(), address, &["part"], Some(("key", ""))),
        query_config(format!("{}?fixed=1", url()), address, &["part"], None),
    ] {
        assert!(Broker::new(vec![bad]).is_err());
    }
    let mut post = query_config(url(), address, &["part"], None);
    post.method = "POST".into();
    assert!(Broker::new(vec![post]).is_err(), "a query endpoint is a GET endpoint");
    let base = Broker::new(vec![query_config(url(), address, &["part"], Some(("key", "one")))]).unwrap();
    let other_secret = Broker::new(vec![query_config(url(), address, &["part"], Some(("key", "two")))]).unwrap();
    let other_names = Broker::new(vec![query_config(url(), address, &["part", "q"], Some(("key", "one")))]).unwrap();
    assert_ne!(base.fingerprint(), other_secret.fingerprint());
    assert_ne!(base.fingerprint(), other_names.fingerprint());
}

#[tokio::test]
async fn outbound_webhook_distinguishes_not_sent_from_lost_acknowledgement() {
    use aip_execution::integrations::{Error, WebhookSenderConfig};
    let broker = Broker::new(vec![])
        .unwrap()
        .with_webhooks(vec![WebhookSenderConfig {
            name: "subscriber".into(),
            secret: vec![1; 32],
            previous_secrets: vec![],
            timeout: Duration::from_secs(2),
            max_request_bytes: 1024,
            allow_loopback: true,
        }])
        .unwrap();
    let reserved = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = reserved.local_addr().unwrap();
    drop(reserved);
    assert_eq!(broker.deliver_webhook("subscriber", &format!("http://{address}/"), &json!({}), "id").await, Err(Error::NotSent));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let receiver = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut request = Vec::new();
        let mut buffer = [0_u8; 1024];
        loop {
            let n = stream.read(&mut buffer).unwrap();
            assert_ne!(n, 0);
            request.extend_from_slice(&buffer[..n]);
            if let Some(boundary) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&request[..boundary]).to_ascii_lowercase();
                let length: usize = headers.lines().find_map(|line| line.strip_prefix("content-length:")).unwrap().trim().parse().unwrap();
                if request.len() >= boundary + 4 + length {
                    assert_eq!(serde_json::from_slice::<serde_json::Value>(&request[boundary + 4..]).unwrap(), json!({"accepted":true}));
                    break;
                }
            }
        }
        stream.shutdown(std::net::Shutdown::Both).unwrap();
    });
    assert!(matches!(
        broker.deliver_webhook("subscriber", &format!("http://{address}/"), &json!({"accepted":true}), "id").await,
        Err(Error::Transport(_))
    ));
    receiver.join().unwrap();
}

#[tokio::test]
async fn malformed_provider_response_opens_circuit_instead_of_confirming_recovery() {
    use aip_execution::integrations::{CircuitBreaker, Error};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let _ = read_request(&mut stream);
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nConnection: close\r\n\r\n!").unwrap();
    });
    let mut endpoint = config(format!("http://{address}/"), vec![address], true);
    endpoint.circuit_breaker = Some(CircuitBreaker { failure_threshold: 1, open_for: Duration::from_secs(30) });
    let broker = Broker::new(vec![endpoint]).unwrap();
    assert_eq!(broker.call("crm.createTicket", &json!({})).await, Err(Error::InvalidJsonResponse));
    assert_eq!(broker.call("crm.createTicket", &json!({})).await, Err(Error::CircuitOpen));
    server.join().unwrap();
}

#[tokio::test]
async fn webhook_status_receipt_does_not_wait_for_subscriber_body() {
    use aip_execution::integrations::WebhookSenderConfig;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (release, wait) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut request = [0u8; 4096];
        assert!(stream.read(&mut request).unwrap() > 0);
        stream.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 100\r\nConnection: close\r\n\r\n").unwrap();
        // The response body cannot arrive until the caller receives the status.
        let _ = wait.recv_timeout(Duration::from_secs(3));
    });
    let broker = Broker::new(vec![])
        .unwrap()
        .with_webhooks(vec![WebhookSenderConfig {
            name: "subscriber".into(),
            secret: vec![7; 32],
            previous_secrets: vec![],
            timeout: Duration::from_secs(2),
            max_request_bytes: 1024,
            allow_loopback: true,
        }])
        .unwrap();
    let outcome =
        tokio::time::timeout(Duration::from_secs(1), broker.deliver_webhook("subscriber", &format!("http://{address}/"), &json!({}), "id")).await;
    let _ = release.send(());
    server.join().unwrap();
    assert_eq!(outcome.unwrap(), Ok(202));
}

// HTTP-11: hostile response shapes from a provider that is otherwise allowed. Synthetic loopback only.
#[tokio::test]
async fn a_slow_drip_response_is_cut_by_the_total_request_timeout() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = read_request(&mut stream);
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 400\r\nConnection: close\r\n\r\n").unwrap();
        // Progress that never completes: each byte arrives well inside any per-read idle limit.
        for _ in 0..60 {
            if stream.write_all(b" ").is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let mut endpoint = config(format!("http://{address}/drip"), vec![address], true);
    endpoint.timeout = Duration::from_millis(700);
    endpoint.max_response_bytes = 4096;
    let broker = Broker::new(vec![endpoint]).unwrap();
    let started = std::time::Instant::now();
    let outcome = broker.call("crm.createTicket", &json!({})).await;
    assert!(matches!(outcome, Err(aip_execution::integrations::Error::Transport(_))), "{outcome:?}");
    assert!(started.elapsed() < Duration::from_millis(2500), "a trickling provider must not hold the call past its timeout: {:?}", started.elapsed());
    server.join().unwrap();
}

#[tokio::test]
async fn the_client_never_negotiates_or_decodes_compressed_responses() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let request = read_request(&mut stream).to_ascii_lowercase();
        // The wire byte limit is the only bound, so a decompression expansion path must not exist.
        let negotiated = request.lines().filter(|line| line.starts_with("accept-encoding:")).collect::<Vec<_>>();
        assert!(
            negotiated.iter().all(|line| !["gzip", "br", "deflate", "zstd"].iter().any(|codec| line.contains(codec))),
            "compression was offered: {negotiated:?}"
        );
        let body = br#"{"plain":true}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        stream.write_all(body).unwrap();
    });
    let broker = Broker::new(vec![config(format!("http://{address}/c"), vec![address], true)]).unwrap();
    let response = broker.call("crm.createTicket", &json!({})).await.unwrap();
    // A client that honoured Content-Encoding would fail to inflate plain bytes; this one returns them untouched.
    assert_eq!(response.body, json!({"plain":true}));
    server.join().unwrap();
}

#[tokio::test]
async fn an_unbounded_response_header_block_is_refused_without_hanging() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = read_request(&mut stream);
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nX-Pad: ");
        let chunk = vec![b'a'; 64 * 1024];
        // Stop on the first write error: the client closed because the head exceeded its buffer.
        for _ in 0..64 {
            if stream.write_all(&chunk).is_err() {
                return;
            }
        }
        let _ = stream.write_all(b"\r\nContent-Length: 2\r\n\r\n{}");
    });
    let broker = Broker::new(vec![config(format!("http://{address}/h"), vec![address], true)]).unwrap();
    let started = std::time::Instant::now();
    let outcome = broker.call("crm.createTicket", &json!({})).await;
    assert!(matches!(outcome, Err(aip_execution::integrations::Error::Transport(_))), "{outcome:?}");
    assert!(started.elapsed() < Duration::from_secs(2));
    server.join().unwrap();
}

/// A source whose answer the test changes between calls.
fn switch(initial: Option<&str>) -> (std::sync::Arc<std::sync::Mutex<Option<String>>>, aip_execution::integrations::SecretSource) {
    let cell = std::sync::Arc::new(std::sync::Mutex::new(initial.map(str::to_owned)));
    let reader = cell.clone();
    (cell, std::sync::Arc::new(move || reader.lock().unwrap().clone()))
}

#[tokio::test]
async fn a_rotated_secret_header_applies_to_the_next_call_and_a_missing_one_sends_nothing() {
    use aip_execution::integrations::{EndpointSecretSources, Error};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let request = read_request(&mut stream);
            let key = request.lines().find(|line| line.to_ascii_lowercase().starts_with("x-api-key:")).unwrap_or("").to_owned();
            log.lock().unwrap().push(key);
            let body = br#"{"ok":true}"#;
            let _ =
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = stream.write_all(body);
        }
    });
    let (cell, source) = switch(Some("rotated-v1"));
    let broker = Broker::new(vec![config(format!("http://{address}/t"), vec![address], true)])
        .unwrap()
        .with_secret_sources(vec![("crm.createTicket".into(), EndpointSecretSources { header: Some(source), ..Default::default() })])
        .unwrap();
    let fingerprint = broker.fingerprint().to_owned();
    broker.call("crm.createTicket", &json!({})).await.unwrap();
    *cell.lock().unwrap() = Some("rotated-v2".into());
    broker.call("crm.createTicket", &json!({})).await.unwrap();
    assert_eq!(*seen.lock().unwrap(), ["x-api-key: rotated-v1", "x-api-key: rotated-v2"], "the baked value is no longer sent");
    assert_eq!(broker.fingerprint(), fingerprint, "a rotation does not change what the endpoint means");

    // A withdrawn secret, an empty one and an oversized one all stop the call before anything leaves the process.
    for bad in [None, Some(""), Some(&*"x".repeat(8193)), Some("line\nbreak")] {
        *cell.lock().unwrap() = bad.map(str::to_owned);
        assert_eq!(broker.call("crm.createTicket", &json!({})).await, Err(Error::NotSent), "{bad:?}");
    }
    assert_eq!(seen.lock().unwrap().len(), 2, "nothing was sent while the secret was unavailable");
    *cell.lock().unwrap() = Some("rotated-v3".into());
    broker.call("crm.createTicket", &json!({})).await.unwrap();
    assert_eq!(seen.lock().unwrap().last().unwrap(), "x-api-key: rotated-v3", "recovery needs nothing but a value");

    // A source can only be bound to a secret the endpoint has, and only on a known endpoint.
    let (_, source) = switch(Some("x"));
    let none = Broker::new(vec![query_config(format!("http://{address}/q"), address, &["q"], None)]).unwrap();
    assert!(
        none.with_secret_sources(vec![("crm.createTicket".into(), EndpointSecretSources { header: Some(source.clone()), ..Default::default() })])
            .is_err()
    );
    let unknown = Broker::new(vec![config(format!("http://{address}/t"), vec![address], true)]).unwrap();
    assert!(unknown.with_secret_sources(vec![("nope".into(), EndpointSecretSources { header: Some(source), ..Default::default() })]).is_err());
}

#[tokio::test]
async fn a_rotated_query_secret_and_oauth_client_secret_apply_to_the_next_request() {
    use aip_execution::integrations::{EndpointSecretSources, Error, OAuthConfig};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = requests.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let request = read_request(&mut stream);
            let body =
                if request.starts_with("POST /token") { r#"{"access_token":"tok","token_type":"Bearer","expires_in":1}"# } else { r#"{"ok":true}"# };
            log.lock().unwrap().push(request.lines().next().unwrap_or("").to_owned() + "\n" + request.rsplit("\r\n\r\n").next().unwrap_or(""));
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    // Query secret.
    let (cell, source) = switch(Some("key-v1"));
    let broker = Broker::new(vec![query_config(format!("http://{address}/q"), address, &["q"], Some(("key", "baked-key")))])
        .unwrap()
        .with_secret_sources(vec![("crm.createTicket".into(), EndpointSecretSources { query: Some(source), ..Default::default() })])
        .unwrap();
    broker.call("crm.createTicket", &json!({"q": "a"})).await.unwrap();
    *cell.lock().unwrap() = Some("key-v2".into());
    broker.call("crm.createTicket", &json!({"q": "a"})).await.unwrap();
    *cell.lock().unwrap() = None;
    assert_eq!(broker.call("crm.createTicket", &json!({"q": "a"})).await, Err(Error::NotSent));
    {
        let seen = requests.lock().unwrap();
        assert!(seen[0].contains("key=key-v1") && seen[1].contains("key=key-v2"), "{seen:?}");
        assert!(seen.iter().all(|request| !request.contains("baked-key")) && seen.len() == 2, "{seen:?}");
        drop(seen);
    }
    requests.lock().unwrap().clear();

    // OAuth client secret: the token that expires after one second is re-issued with the secret current at that moment.
    let mut endpoint = config(format!("http://127.0.0.1:{}/api", address.port()), vec![address], true);
    endpoint.secret_header = None;
    endpoint.oauth = Some(OAuthConfig {
        token_url: format!("http://127.0.0.1:{}/token", address.port()),
        resolved: vec![address],
        client_id: "client-a".into(),
        client_secret: "baked-secret".into(),
        scope: None,
        basic_auth: false,
    });
    let (cell, source) = switch(Some("client-secret-v1"));
    let broker = Broker::new(vec![endpoint])
        .unwrap()
        .with_secret_sources(vec![("crm.createTicket".into(), EndpointSecretSources { oauth_client_secret: Some(source), ..Default::default() })])
        .unwrap();
    broker.call("crm.createTicket", &json!({})).await.unwrap();
    *cell.lock().unwrap() = Some("client-secret-v2".into());
    tokio::time::sleep(Duration::from_millis(1300)).await;
    broker.call("crm.createTicket", &json!({})).await.unwrap();
    let tokens: Vec<String> = requests.lock().unwrap().iter().filter(|request| request.starts_with("POST /token")).cloned().collect();
    assert_eq!(tokens.len(), 2, "{tokens:?}");
    assert!(tokens[0].contains("client_secret=client-secret-v1") && tokens[1].contains("client_secret=client-secret-v2"), "{tokens:?}");
    assert!(tokens.iter().all(|token| !token.contains("baked-secret")), "{tokens:?}");
    // No secret, no token request, nothing sent.
    *cell.lock().unwrap() = None;
    tokio::time::sleep(Duration::from_millis(1300)).await;
    let before = requests.lock().unwrap().len();
    assert_eq!(broker.call("crm.createTicket", &json!({})).await, Err(Error::TokenUnavailable));
    assert_eq!(requests.lock().unwrap().len(), before);
}
