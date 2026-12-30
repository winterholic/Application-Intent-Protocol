//! HTTP-11: periodic re-resolution of pinned endpoints. A controllable resolver stands in for DNS; the providers are
//! real loopback servers, so "which address served this call" is observed on the provider side.
use aip_execution::integrations::{Broker, DnsRefresh, EndpointConfig, OAuthConfig, Resolver};
use serde_json::json;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

/// Answers from a table the test edits between refreshes. `None` for a host means the lookup fails; a host listed in
/// `hang` never answers.
#[derive(Default)]
struct Table {
    answers: Mutex<HashMap<String, Vec<SocketAddr>>>,
    hang: Mutex<bool>,
    lookups: AtomicUsize,
}
impl Table {
    fn set(&self, host: &str, answer: Vec<SocketAddr>) {
        self.answers.lock().unwrap().insert(host.to_owned(), answer);
    }
    fn remove(&self, host: &str) {
        self.answers.lock().unwrap().remove(host);
    }
}
impl Resolver for Table {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = std::io::Result<Vec<SocketAddr>>> + Send + 'a>> {
        Box::pin(async move {
            self.lookups.fetch_add(1, Ordering::SeqCst);
            if *self.hang.lock().unwrap() {
                std::future::pending::<()>().await;
            }
            let mut answer = self.answers.lock().unwrap().get(host).cloned().ok_or_else(|| std::io::Error::other("no such host"))?;
            // The table stores the intended IPs; the test endpoint's port is whatever the URL asks for.
            for address in &mut answer {
                if address.port() == 0 {
                    address.set_port(port);
                }
            }
            Ok(answer)
        })
    }
}

/// A provider that names itself in every answer and counts the requests it served. A request whose body contains
/// `"hold"` is answered only after `release` is sent, so a call can be in flight across a refresh.
struct Provider {
    served: Arc<AtomicUsize>,
    release: mpsc::Sender<()>,
}

fn serve(listener: TcpListener, who: &'static str) -> Provider {
    let served = Arc::new(AtomicUsize::new(0));
    let (release, released) = mpsc::channel::<()>();
    let released = Arc::new(Mutex::new(released));
    let count = served.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let (count, released) = (count.clone(), released.clone());
            std::thread::spawn(move || {
                let mut buffer = Vec::new();
                let mut chunk = [0_u8; 1024];
                loop {
                    let read = stream.read(&mut chunk).unwrap_or(0);
                    if read == 0 {
                        return;
                    }
                    buffer.extend_from_slice(&chunk[..read]);
                    if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buffer[..end]).to_ascii_lowercase();
                        let length =
                            head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                        if buffer.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                count.fetch_add(1, Ordering::SeqCst);
                if String::from_utf8_lossy(&buffer).contains("hold") {
                    let _ = released.lock().unwrap().recv_timeout(Duration::from_secs(10));
                }
                let body = format!("{{\"who\":\"{who}\"}}");
                let _ = stream.write_all(
                    format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}", body.len())
                        .as_bytes(),
                );
            });
        }
    });
    Provider { served, release }
}

/// Two loopback addresses that share one port: 127.0.0.1 and then 127.0.0.2 (Linux) or ::1 (macOS cannot bind 127.0.0.2).
fn two_addresses() -> (TcpListener, TcpListener, SocketAddr, SocketAddr) {
    for _ in 0..50 {
        let a = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = a.local_addr().unwrap().port();
        for second in [format!("127.0.0.2:{port}"), format!("[::1]:{port}")] {
            if let Ok(b) = TcpListener::bind(&second) {
                let (addr_a, addr_b) = (a.local_addr().unwrap(), b.local_addr().unwrap());
                return (a, b, addr_a, addr_b);
            }
        }
    }
    panic!("no second loopback address with a shared port is available");
}

fn endpoint(url: &str, resolved: Vec<SocketAddr>, allow_loopback: bool) -> EndpointConfig {
    EndpointConfig {
        name: "pay.charge".into(),
        url: url.into(),
        method: "POST".into(),
        timeout: Duration::from_secs(5),
        max_request_bytes: 1024,
        max_response_bytes: 1024,
        secret_header: None,
        resolved,
        allow_loopback,
        allow_private_networks: false,
        circuit_breaker: None,
        oauth: None,
        query: None,
    }
}

async fn who(broker: &Broker) -> String {
    broker.call("pay.charge", &json!({"n":1})).await.unwrap().body["who"].as_str().unwrap().to_owned()
}

fn only(report: Vec<aip_execution::integrations::DnsRefreshReport>) -> DnsRefresh {
    assert_eq!(report.len(), 1, "{report:?}");
    report[0].outcome
}

#[tokio::test]
async fn a_vetted_new_answer_replaces_the_pin_and_an_in_flight_call_keeps_its_own_set() {
    let (listener_a, listener_b, addr_a, addr_b) = two_addresses();
    let a = serve(listener_a, "A");
    let b = serve(listener_b, "B");
    let table = Arc::new(Table::default());
    let url = format!("http://localhost:{}/charge", addr_a.port());
    let broker = Arc::new(Broker::new(vec![endpoint(&url, vec![addr_a], true)]).unwrap());
    table.set("localhost", vec![addr_a]);
    assert_eq!(who(&broker).await, "A");
    assert_eq!(only(broker.refresh_dns(table.as_ref()).await), DnsRefresh::Unchanged);

    // A call that is still waiting on provider A when the answer changes.
    let slow = {
        let broker = broker.clone();
        tokio::spawn(async move { broker.call("pay.charge", &json!({"hold":true})).await })
    };
    for _ in 0..100 {
        if a.served.load(Ordering::SeqCst) >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(a.served.load(Ordering::SeqCst), 2, "the held call reached A");

    table.set("localhost", vec![addr_b]);
    assert_eq!(only(broker.refresh_dns(table.as_ref()).await), DnsRefresh::Updated);
    assert_eq!(broker.pinned_addresses("pay.charge").unwrap(), (vec![addr_b], DnsRefresh::Updated));
    // New calls use the new set, the held one finishes on the set it started with.
    assert_eq!(who(&broker).await, "B");
    a.release.send(()).unwrap();
    let finished = slow.await.unwrap().unwrap();
    assert_eq!(finished.body["who"], "A");
    assert_eq!(b.served.load(Ordering::SeqCst), 1);
    assert_eq!(a.served.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn an_answer_that_breaks_the_destination_rules_is_never_used_and_leaves_the_old_pin() {
    let (listener_a, _listener_b, addr_a, _) = two_addresses();
    let a = serve(listener_a, "A");
    let port = addr_a.port();
    let table = Arc::new(Table::default());
    let url = format!("http://localhost:{port}/charge");
    let broker = Broker::new(vec![endpoint(&url, vec![addr_a], true)]).unwrap();
    let hostile: Vec<(&str, Vec<SocketAddr>)> = vec![
        ("private range", vec!["10.0.0.5:0".parse().unwrap()]),
        ("cloud metadata", vec!["169.254.169.254:0".parse().unwrap()]),
        ("a valid loopback beside a private address", vec![addr_a, "192.168.1.9:0".parse().unwrap()]),
        ("a public address for a loopback endpoint", vec!["93.184.216.34:0".parse().unwrap()]),
        ("wrong port", vec![SocketAddr::new(addr_a.ip(), port.wrapping_add(1))]),
        ("empty answer", vec![]),
        ("too many addresses", (1..=33u8).map(|n| format!("127.0.{n}.1:0").parse().unwrap()).collect()),
    ];
    for (label, answer) in hostile {
        table.set("localhost", answer);
        assert_eq!(only(broker.refresh_dns(table.as_ref()).await), DnsRefresh::Rejected, "{label}");
        assert_eq!(broker.pinned_addresses("pay.charge").unwrap(), (vec![addr_a], DnsRefresh::Rejected), "{label}");
        assert_eq!(who(&broker).await, "A", "{label}: the call still goes to the vetted address");
    }
    // The resolver itself failing or never answering is a separate, retained-pin outcome.
    table.remove("localhost");
    assert_eq!(only(broker.refresh_dns(table.as_ref()).await), DnsRefresh::Unavailable);
    *table.hang.lock().unwrap() = true;
    let started = std::time::Instant::now();
    assert_eq!(only(broker.refresh_dns(table.as_ref()).await), DnsRefresh::Unavailable);
    assert!(started.elapsed() < Duration::from_secs(4), "a hung resolver is cut at the DNS deadline");
    *table.hang.lock().unwrap() = false;
    table.set("localhost", vec![addr_a]);
    assert_eq!(only(broker.refresh_dns(table.as_ref()).await), DnsRefresh::Unchanged);
    assert_eq!(a.served.load(Ordering::SeqCst), 7, "one call per hostile answer, none elsewhere");
}

#[tokio::test]
async fn public_hostname_refresh_follows_provider_moves_but_never_rebinds_into_private_space() {
    // No connection is made: the pinned set is the observable.
    let table = Arc::new(Table::default());
    let first: SocketAddr = "93.184.216.34:443".parse().unwrap();
    let moved: SocketAddr = "93.184.216.99:443".parse().unwrap();
    let mut config = endpoint("https://api.provider.example/v1/charge", vec![first], false);
    config.secret_header = Some(("x-api-key".into(), "server-secret-value".into()));
    let broker = Broker::new(vec![config]).unwrap();
    let before = broker.fingerprint().to_owned();

    table.set("api.provider.example", vec![first]);
    assert_eq!(only(broker.refresh_dns(table.as_ref()).await), DnsRefresh::Unchanged);
    table.set("api.provider.example", vec![moved, first]);
    assert_eq!(only(broker.refresh_dns(table.as_ref()).await), DnsRefresh::Updated);
    let mut expected = vec![first, moved];
    expected.sort();
    assert_eq!(broker.pinned_addresses("pay.charge").unwrap().0, expected);
    // The fingerprint names hosts, not the addresses they resolve to: a provider move does not fence in-flight jobs.
    assert_eq!(broker.fingerprint(), before);

    for (label, hostile) in [
        ("rfc1918", "10.1.2.3:443"),
        ("loopback", "127.0.0.1:443"),
        ("link local metadata", "169.254.169.254:443"),
        ("ipv4 mapped loopback", "[::ffff:127.0.0.1]:443"),
        ("unique local ipv6", "[fd00::1]:443"),
        ("carrier grade nat", "100.64.0.1:443"),
        ("this network", "0.0.0.1:443"),
    ] {
        table.set("api.provider.example", vec![moved, hostile.parse().unwrap()]);
        assert_eq!(only(broker.refresh_dns(table.as_ref()).await), DnsRefresh::Rejected, "{label}");
        assert_eq!(broker.pinned_addresses("pay.charge").unwrap().0, expected, "{label}: no address of a rejected answer is pinned");
    }

    // The fingerprint still covers hosts: a different host is a different endpoint configuration.
    let other = Broker::new(vec![endpoint("https://api.other.example/v1/charge", vec![first], false)]).unwrap();
    assert_ne!(other.fingerprint(), before);
}

#[tokio::test]
async fn explicit_private_network_endpoints_keep_their_opt_in_but_special_use_stays_refused() {
    let table = Arc::new(Table::default());
    let mut config = endpoint("https://ledger.internal.example/v1/charge", vec!["10.0.0.8:443".parse().unwrap()], false);
    config.allow_private_networks = true;
    let broker = Broker::new(vec![config]).unwrap();
    table.set("ledger.internal.example", vec!["10.0.0.9:443".parse().unwrap()]);
    assert_eq!(only(broker.refresh_dns(table.as_ref()).await), DnsRefresh::Updated);
    table.set("ledger.internal.example", vec!["169.254.169.254:443".parse().unwrap()]);
    assert_eq!(only(broker.refresh_dns(table.as_ref()).await), DnsRefresh::Rejected);
    table.set("ledger.internal.example", vec!["93.184.216.34:443".parse().unwrap()]);
    assert_eq!(only(broker.refresh_dns(table.as_ref()).await), DnsRefresh::Updated, "a public address stays valid for a private-network endpoint");
    assert_eq!(broker.pinned_addresses("pay.charge").unwrap().0, vec!["93.184.216.34:443".parse::<SocketAddr>().unwrap()]);
}

#[tokio::test]
async fn ip_literal_endpoints_have_nothing_to_resolve_and_the_token_endpoint_is_vetted_too() {
    let table = Arc::new(Table::default());
    let literal = Broker::new(vec![endpoint("https://93.184.216.34/v1/charge", vec!["93.184.216.34:443".parse().unwrap()], false)]).unwrap();
    assert_eq!(only(literal.refresh_dns(table.as_ref()).await), DnsRefresh::NotApplicable);
    assert_eq!(table.lookups.load(Ordering::SeqCst), 0);

    let mut config = endpoint("https://api.provider.example/v1/charge", vec!["93.184.216.34:443".parse().unwrap()], false);
    config.oauth = Some(OAuthConfig {
        token_url: "https://auth.provider.example/token".into(),
        resolved: vec!["93.184.216.40:443".parse().unwrap()],
        client_id: "client".into(),
        client_secret: "secret".into(),
        scope: None,
        basic_auth: true,
    });
    let broker = Broker::new(vec![config]).unwrap();
    table.set("api.provider.example", vec!["93.184.216.34:443".parse().unwrap()]);
    // The token endpoint is the more attractive rebinding target: it must pass the same rules.
    table.set("auth.provider.example", vec!["10.0.0.1:443".parse().unwrap()]);
    let report = broker.refresh_dns(table.as_ref()).await;
    assert_eq!(report.len(), 2, "{report:?}");
    assert_eq!((report[0].target, report[0].outcome), ("url", DnsRefresh::Unchanged));
    assert_eq!((report[1].target, report[1].outcome), ("oauth2.token_url", DnsRefresh::Rejected));
    table.set("auth.provider.example", vec!["93.184.216.41:443".parse().unwrap()]);
    assert_eq!(broker.refresh_dns(table.as_ref()).await[1].outcome, DnsRefresh::Updated);
}

#[tokio::test]
async fn the_background_task_applies_a_provider_move_and_stops_when_the_broker_is_dropped() {
    let (listener_a, listener_b, addr_a, addr_b) = two_addresses();
    let _a = serve(listener_a, "A");
    let _b = serve(listener_b, "B");
    let table = Arc::new(Table::default());
    table.set("localhost", vec![addr_a]);
    let url = format!("http://localhost:{}/charge", addr_a.port());
    let broker = Arc::new(Broker::new(vec![endpoint(&url, vec![addr_a], true)]).unwrap());
    assert!(broker.start_dns_refresh("pay.charge", Duration::from_millis(200), table.clone()));
    assert!(!broker.start_dns_refresh("unknown", Duration::from_millis(200), table.clone()));
    assert_eq!(who(&broker).await, "A");
    table.set("localhost", vec![addr_b]);
    let mut seen = String::new();
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        seen = who(&broker).await;
        if seen == "B" {
            break;
        }
    }
    assert_eq!(seen, "B", "the periodic refresh moved the pin");
    drop(broker);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let after_drop = table.lookups.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(table.lookups.load(Ordering::SeqCst), after_drop, "no lookups once the broker is gone");
}
