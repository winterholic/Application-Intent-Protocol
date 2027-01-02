//! SEC-07 early-response paths must never accept and silently discard a
//! valid delegated subject. All fixtures are local; no actual credential,
//! object, RAG provider or worker is invoked.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{backend::BackendFuture, id_wire::IdWire};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    credential_auth::{AuthReply, AuthRequest, CredentialAuth},
    hosting::{MountAccess, StaticMount},
    infrastructure::Infrastructure,
    server::{listen_with_infrastructure, ServerOptions},
};
use std::{
    fs,
    net::SocketAddr,
    path::PathBuf,
    sync::{atomic::{AtomicUsize, Ordering}, Arc},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpStream};

#[derive(Default)]
struct AuthProbe {
    provisions: AtomicUsize,
}
impl Authenticator for AuthProbe {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            if token != "owner" {
                return Err(AuthError::BadSignature);
            }
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
            Session::new_durable(DurablePrincipal {
                issuer: "test".into(), subject: "owner".into(), actor_id: 1, issued_at: now, min_iat: 0,
            }, now + 600)
        })
    }
    fn provision_or_verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        self.provisions.fetch_add(1, Ordering::SeqCst);
        self.verify_session(token)
    }
}
#[derive(Default)]
struct CredentialProbe(AtomicUsize);
impl CredentialAuth for CredentialProbe {
    fn handle<'a>(&'a self, _request: AuthRequest<'a>) -> BackendFuture<'a, AuthReply> {
        Box::pin(async move {
            self.0.fetch_add(1, Ordering::SeqCst);
            AuthReply { status: 200, body: json!({"ok":true}), set_cookie: None }
        })
    }
}
struct Directory(PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
async fn request(addr: SocketAddr, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String, String) {
    let mut socket = TcpStream::connect(addr).await.unwrap();
    let extra: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
    socket.write_all(format!(
        "{method} {path} HTTP/1.1\r\nhost: {addr}\r\n{extra}content-length: {}\r\n\r\n{body}", body.len()
    ).as_bytes()).await.unwrap();
    let mut out = vec![];
    tokio::time::timeout(Duration::from_secs(8), socket.read_to_end(&mut out)).await.unwrap().unwrap();
    let text = String::from_utf8(out).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    (head.split_whitespace().nth(1).unwrap().parse().unwrap(), head.to_ascii_lowercase(), body.into())
}
fn code(reply: &(u16, String, String), expected: &str) {
    let body: Value = serde_json::from_str(&reply.2).unwrap();
    assert_eq!(body["code"], expected, "{reply:?}");
    assert_eq!(body["ok"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsupported_early_routes_refuse_subject_without_altering_ordinary_auth_or_invoking_adapters() {
    const METRICS: &str = "metrics-scrape-token-0123456789abcdef";
    let root = std::env::temp_dir().join(format!("aip-delegation-early-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let dir = Directory(root);
    fs::write(dir.0.join("private-fixture.txt"), b"fixture asset").unwrap();
    let mount = StaticMount::new("/assets".into(), dir.0.clone(), MountAccess::Public).unwrap();
    let auth = Arc::new(AuthProbe::default());
    let credentials = Arc::new(CredentialProbe::default());
    let facts = load_str(include_str!("fixtures/job-data.aip"), Form::A).unwrap().execution;
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let server = listen_with_infrastructure(
        facts, IdWire::SafeNumber, "127.0.0.1:0".parse().unwrap(),
        aip_test_support::test_database_url!().into(), None, ServerOptions::default(), false,
        auth.clone(), None, None, false,
        Infrastructure {
            metrics_token: Some(METRICS.into()), mounts: vec![mount],
            credential_auth: Some(credentials.clone()), ..Infrastructure::default()
        },
    ).await.unwrap();
    let addr = server.address;
    let subject = ("x-aip-on-behalf-of", "2");
    for path in ["/health", "/ready"] {
        let reply = request(addr, "GET", path, &[subject], "").await;
        assert_eq!(reply.0, 403);
        assert!(reply.1.contains("cache-control: no-store"));
        code(&reply, "WIRE.FORBIDDEN");
        assert_eq!(request(addr, "HEAD", path, &[subject], "").await.0, 403);
    }
    assert_eq!(request(addr, "GET", "/health", &[], "").await.0, 200);
    code(&request(addr, "GET", "/health", &[("x-aip-on-behalf-of", "bad subject")], "").await, "WIRE.BAD_REQUEST");
    code(&request(addr, "GET", "/health", &[subject, subject], "").await, "WIRE.BAD_REQUEST");

    let missing = request(addr, "GET", "/metrics", &[subject], "").await;
    assert_eq!(missing.0, 401);
    code(&missing, "WIRE.UNAUTHENTICATED");
    let metrics_token = format!("Bearer {METRICS}");
    let metrics_auth = ("authorization", metrics_token.as_str());
    let denied = request(addr, "GET", "/metrics", &[metrics_auth, subject], "").await;
    assert_eq!(denied.0, 403);
    code(&denied, "WIRE.FORBIDDEN");
    let allowed = request(addr, "GET", "/metrics", &[metrics_auth], "").await;
    assert_eq!(allowed.0, 200);
    assert!(allowed.1.contains("content-type: text/plain"));

    let origin = format!("http://{addr}");
    let preflight = [
        ("origin", origin.as_str()), ("access-control-request-method", "POST"),
        ("access-control-request-headers", "authorization,content-type"),
    ];
    let normal = request(addr, "OPTIONS", "/read", &preflight, "").await;
    assert_eq!(serde_json::from_str::<Value>(&normal.2).unwrap()["ok"], true);
    let mut explicit = preflight.to_vec();
    explicit.push(subject);
    code(&request(addr, "OPTIONS", "/read", &explicit, "").await, "WIRE.FORBIDDEN");
    let requested_only = [
        ("origin", origin.as_str()), ("access-control-request-method", "POST"),
        ("access-control-request-headers", "x-aip-on-behalf-of"),
    ];
    code(&request(addr, "OPTIONS", "/read", &requested_only, "").await, "WIRE.BAD_REQUEST");

    let login = [("content-type", "application/json"), subject];
    let refused = request(addr, "POST", "/auth/login", &login, "{}").await;
    assert_eq!(refused.0, 403);
    assert!(refused.1.contains("cache-control: no-store"));
    code(&refused, "WIRE.FORBIDDEN");
    assert_eq!(credentials.0.load(Ordering::SeqCst), 0);
    let normal_login = request(addr, "POST", "/auth/login", &[login[0]], "{}").await;
    assert_eq!(normal_login.0, 200);
    assert_eq!(credentials.0.load(Ordering::SeqCst), 1);

    let owner = ("authorization", "Bearer owner");
    code(&request(addr, "POST", "/session", &[owner, subject], "{}").await, "WIRE.FORBIDDEN");
    assert_eq!(auth.provisions.load(Ordering::SeqCst), 0, "delegation must not provision");
    let normal_session = request(addr, "POST", "/session", &[owner], "{}").await;
    assert_eq!(serde_json::from_str::<Value>(&normal_session.2).unwrap()["ok"], true);
    assert_eq!(auth.provisions.load(Ordering::SeqCst), 1);
    let bad = request(addr, "POST", "/session", &[("authorization", "Bearer wrong"), subject], "{}").await;
    code(&bad, "WIRE.UNAUTHENTICATED");
    assert_eq!(auth.provisions.load(Ordering::SeqCst), 1);

    let refused = request(addr, "GET", "/assets/private-fixture.txt", &[subject], "").await;
    code(&refused, "WIRE.FORBIDDEN");
    assert!(!refused.2.contains("fixture asset"));
    assert_eq!(request(addr, "GET", "/assets/private-fixture.txt", &[], "").await.2, "fixture asset");

    // Unconfigured provider paths still reach the existing protected route
    // boundary. The test verifies refusal before provider/store lookup, not
    // actual object or RAG provider execution.
    let contract = ("x-aip-contract", fp.as_str());
    for (method, path, body) in [
        ("GET", "/objects/a-test-key", ""),
        ("POST", "/objects/sign", "{}"),
        ("POST", "/objects/multipart/start", "{}"),
        ("POST", "/rag/search", "{}"),
    ] {
        let reply = request(addr, method, path, &[owner, contract, subject], body).await;
        code(&reply, "WIRE.FORBIDDEN");
    }
    server.shutdown().await.unwrap();
}
