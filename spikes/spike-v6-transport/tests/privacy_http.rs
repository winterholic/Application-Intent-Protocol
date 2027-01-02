//! SEC-13 / SEC-14 over HTTP: purpose- and target-bound verification codes with signed delivery, consent ledger, expiring owner-scoped
//! export, and per-target erase with an honest partial failure.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    privacy::{self, PrivacyConfig, PrivacyRuntime},
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, ServerOptions, WorkerLang},
};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

/// Drops the deployment schema and its infrastructure schema after the test, also on panic.
struct SchemaCleanup(Vec<String>);
impl Drop for SchemaCleanup {
    fn drop(&mut self) {
        let schemas = self.0.clone();
        let cleanup = std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                    for schema in schemas {
                        let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                    }
                    let _ = db.batch_execute(&format!("DROP ROLE IF EXISTS aip_priv_rt_{}", std::process::id())).await;
                }
            });
        });
        let _ = cleanup.join();
    }
}

const SECRET: &[u8] = b"gateway-signing-secret-0123456789";

/// A token is the subject of a bound principal; the actor comes from the principal table.
#[derive(Default)]
struct ExportResultGate {
    reached: tokio::sync::Notify,
    resume: tokio::sync::Notify,
}
struct Auth {
    schema: String,
    iat: i64,
    export_result_gate: Option<Arc<ExportResultGate>>,
}
impl Authenticator for Auth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.map_err(|_| AuthError::Unavailable)?;
            let row = db
                .query_opt(&format!("SELECT actor_id,min_iat FROM {}.aip_principals WHERE issuer='test' AND subject=$1", self.schema), &[&token])
                .await
                .map_err(|_| AuthError::Unavailable)?
                .ok_or(AuthError::BadSignature)?;
            let grant =
                DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id: row.get(0), issued_at: self.iat, min_iat: row.get(1) };
            self.verify_durable(&grant).await?;
            Session::new_durable(grant, self.iat + 600)
        })
    }
    fn verify_session_for_result<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            if token == "other" {
                if let Some(gate) = &self.export_result_gate {
                    gate.reached.notify_one();
                    gate.resume.notified().await;
                }
            }
            self.verify_session(token).await
        })
    }
    fn verify_durable<'a>(
        &'a self,
        g: &'a DurablePrincipal,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.map_err(|_| AuthError::Unavailable)?;
            let row = db
                .query_opt(
                    &format!("SELECT enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 AND actor_id=$3", self.schema),
                    &[&g.issuer, &g.subject, &g.actor_id],
                )
                .await
                .map_err(|_| AuthError::Unavailable)?;
            if row.is_some_and(|r| r.get::<_, bool>(0) && r.get::<_, i64>(1) == g.min_iat) {
                Ok(())
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}

async fn post_as(addr: std::net::SocketAddr, token: &str, path: &str, fp: &str, body: Value, headers: &[&str]) -> Value {
    let extra: String = headers.iter().map(|h| format!("{h}\r\n")).collect();
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer {token}\r\nx-aip-contract: {fp}\r\n{extra}content-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    serde_json::from_str(String::from_utf8(out).unwrap().split_once("\r\n\r\n").unwrap().1).unwrap()
}

/// The delivery gateway: records what it accepted after verifying the Standard Webhooks signature, answers with the current status.
#[derive(Clone)]
struct Gateway {
    status: Arc<std::sync::atomic::AtomicU16>,
    received: Arc<std::sync::Mutex<Vec<Value>>>,
    bad_signatures: Arc<std::sync::atomic::AtomicUsize>,
}

/// A minimal SMTP client: one message to one recipient, the way a delivery adapter hands mail to a relay. Every reply code is
/// checked, so a relay that refuses at any step is an error and the gateway answers 502 instead of pretending it delivered.
async fn smtp_send(relay: std::net::SocketAddr, from: &str, to: &str, subject: &str, text: &str) -> Result<(), String> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let stream = tokio::time::timeout(Duration::from_secs(5), tokio::net::TcpStream::connect(relay))
        .await
        .map_err(|_| "connect timeout")?
        .map_err(|e| e.to_string())?;
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read);
    async fn reply(read: &mut BufReader<tokio::net::tcp::OwnedReadHalf>) -> Result<u16, String> {
        loop {
            let mut line = String::new();
            let n = tokio::time::timeout(Duration::from_secs(5), read.read_line(&mut line))
                .await
                .map_err(|_| "read timeout")?
                .map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("relay closed the connection".into());
            }
            // "250-" continues a multi-line reply, "250 " ends it.
            if line.len() >= 4 && line.as_bytes()[3] == b' ' {
                return line[..3].parse().map_err(|_| format!("bad reply {line:?}"));
            }
        }
    }
    async fn step(
        read: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
        write: &mut tokio::net::tcp::OwnedWriteHalf,
        command: &str,
        expect: u16,
    ) -> Result<(), String> {
        if !command.is_empty() {
            write.write_all(command.as_bytes()).await.map_err(|e| e.to_string())?;
        }
        let code = reply(read).await?;
        if code == expect {
            Ok(())
        } else {
            Err(format!("{} -> {code}", command.trim_end()))
        }
    }
    step(&mut read, &mut write, "", 220).await?;
    step(&mut read, &mut write, "EHLO aip-gateway.test\r\n", 250).await?;
    step(&mut read, &mut write, &format!("MAIL FROM:<{from}>\r\n"), 250).await?;
    step(&mut read, &mut write, &format!("RCPT TO:<{to}>\r\n"), 250).await?;
    step(&mut read, &mut write, "DATA\r\n", 354).await?;
    let body = text.replace("\r\n", "\n").replace('\n', "\r\n");
    step(
        &mut read,
        &mut write,
        &format!("From: {from}\r\nTo: {to}\r\nSubject: {subject}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n.\r\n"),
        250,
    )
    .await?;
    let _ = write.write_all(b"QUIT\r\n").await;
    Ok(())
}

/// The reference delivery gateway: verifies the Standard Webhooks signature, then hands the code to an SMTP relay. With `relay` set a
/// refusal by the relay turns into a 502 so the server records the delivery as failed, not delivered.
async fn gateway_with(relay: Option<std::net::SocketAddr>) -> (Gateway, u16) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let gw = Gateway { status: Arc::new(200.into()), received: Arc::default(), bad_signatures: Arc::default() };
    let state = gw.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let state = state.clone();
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buffer = [0_u8; 8192];
                loop {
                    let n = stream.read(&mut buffer).await.unwrap_or(0);
                    raw.extend_from_slice(&buffer[..n]);
                    let text = String::from_utf8_lossy(&raw).to_string();
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let length: usize = head
                            .lines()
                            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ").map(|v| v.trim().parse().unwrap()))
                            .unwrap_or(0);
                        if body.len() >= length || n == 0 {
                            break;
                        }
                    }
                    if n == 0 {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&raw).to_string();
                let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
                let header = |name: &str| {
                    head.lines().find_map(|l| {
                        l.to_ascii_lowercase().strip_prefix(&format!("{name}: ")).map(|_| l.split_once(": ").unwrap().1.trim().to_string())
                    })
                };
                let (id, ts, sig) = (header("webhook-id"), header("webhook-timestamp"), header("webhook-signature"));
                let expected = id.as_ref().zip(ts.as_ref()).map(|(i, t)| {
                    format!("v1,{}", aip_execution::integrations::standard_webhook_signature(SECRET, i, t.parse().unwrap(), body.as_bytes()))
                });
                let mut status = state.status.load(std::sync::atomic::Ordering::SeqCst);
                if sig.is_some() && sig == expected {
                    let message: Value = serde_json::from_str(body).unwrap();
                    state.received.lock().unwrap().push(message.clone());
                    if let Some(relay) = relay {
                        let code = message["code"].as_str().unwrap_or_default();
                        let target = message["target"].as_str().unwrap_or_default();
                        let text = format!(
                            "Your verification code is {code}. It expires in {} minutes.",
                            message["expiresInSecs"].as_i64().unwrap_or(600) / 60
                        );
                        if let Err(reason) = smtp_send(relay, "no-reply@aip.test", target, "Your verification code", &text).await {
                            eprintln!("gateway: the SMTP relay refused the message: {reason}");
                            status = 502;
                        }
                    }
                } else {
                    state.bad_signatures.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                let _ = stream.write_all(format!("HTTP/1.1 {status} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").as_bytes()).await;
            });
        }
    });
    (gw, port)
}

struct Fixture {
    schema: String,
    infra: String,
    db: spike_v2_read::OwnedConnection,
    fp: String,
    addr: std::net::SocketAddr,
    server: spike_v6_transport::server::Server,
    gateway: Gateway,
    _cleanup: SchemaCleanup,
    _serial: tokio::sync::MutexGuard<'static, ()>,
}

/// The schema is process-wide, so the tests of this file run one at a time.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn fixture(_name: &str) -> Fixture {
    fixture_with(Setup::default()).await
}

/// What differs between the tests: the definition, the rows, the privacy configuration, the object store and the database role the
/// server runs as.
struct Setup {
    source: &'static str,
    extensions: bool,
    seed: &'static str,
    config: Option<Value>,
    objects: Option<spike_v6_transport::infrastructure::ObjectStorage>,
    /// Runs the server as a role holding exactly the grants of `product/DATABASE-ROLES.md` (plus EXECUTE on the privacy functions).
    least_privilege: bool,
    install: Install,
    /// An SMTP relay the fixture's delivery gateway hands the code to (a local Mailpit in CI).
    mail_relay: Option<std::net::SocketAddr>,
    export_result_gate: Option<Arc<ExportResultGate>>,
}

/// How much of the privacy DDL exists when the server starts.
#[derive(Clone, Copy, PartialEq)]
enum Install {
    Full,
    /// `aip service privacy enable` was never run.
    Nothing,
    /// Tables from an earlier build: present, but the erase functions are not.
    TablesOnly,
}
impl Default for Setup {
    fn default() -> Self {
        Self {
            source: include_str!("fixtures/audit.aip"),
            extensions: true,
            seed: "INSERT INTO {schema}.member(id) VALUES(1),(2),(3); \
                   INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1),('test','other',2),('test','third',3); \
                   INSERT INTO {schema}.\"order\"(id,member_id,paid) VALUES(11,1,false),(21,2,false),(22,2,false),(31,3,false);",
            config: None,
            objects: None,
            least_privilege: false,
            install: Install::Full,
            mail_relay: None,
            export_result_gate: None,
        }
    }
}

async fn fixture_with(setup: Setup) -> Fixture {
    try_fixture_with(setup).await.unwrap()
}

async fn try_fixture_with(setup: Setup) -> std::io::Result<Fixture> {
    let guard = SERIAL.lock().await;
    let schema = format!("aip_priv_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let cleanup = SchemaCleanup(vec![schema.clone(), infra.clone()]);
    let facts = load_str(setup.source, Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "{} CREATE SCHEMA IF NOT EXISTS {infra}; {}",
        setup.seed.replace("{schema}", &schema),
        spike_v3_write::audit_ddl(&infra)
    ))
    .await
    .unwrap();
    if setup.install != Install::Nothing {
        db.batch_execute(&privacy::privacy_ddl(&infra)).await.unwrap();
    }
    if setup.install == Install::TablesOnly {
        db.batch_execute(&format!(
            "DROP FUNCTION {infra}.aip_privacy_erase_consent(bigint,bigint); DROP FUNCTION {infra}.aip_privacy_redact_audit(bigint,bigint,text,text[],text[])"
        ))
        .await
        .unwrap();
    }
    let (gateway, port) = gateway_with(setup.mail_relay).await;
    let purpose = |floor: u32| format!(r#"{{"ttl_secs":600,"max_attempts":3,"resend_floor_secs":{floor},"code_digits":6}}"#);
    let config_value: Value = setup.config.clone().unwrap_or_else(|| json!({
        "verification": {"purposes": {"contact_email": serde_json::from_str::<Value>(&purpose(2)).unwrap(), "contact_phone": serde_json::from_str::<Value>(&purpose(0)).unwrap()},
                         "delivery": {"url": format!("http://127.0.0.1:{port}/hook"), "secret_env": "UNUSED_IN_TEST", "timeout_ms": 2000, "max_attempts": 3}},
        "consent": {"purposes": {"marketing": {"versions": ["v1", "v2"]}}},
        "export": {"ttl_secs": 3600, "reads": [{"name": "orders", "query": {"read": "Order", "select": ["id", "paid"]}}]},
        "erase": {"resources": [{"resource": "Order", "owner_field": "member", "disposition": "delete"}]}
    }));
    // `@GATEWAY@` in a configuration stands for the local signed-webhook receiver of this fixture.
    let config: PrivacyConfig =
        serde_json::from_str(&config_value.to_string().replace("@GATEWAY@", &format!("http://127.0.0.1:{port}/hook"))).unwrap();
    config.validate().unwrap();
    // The server connects as this role; sessions and fixtures keep using the owner connection.
    let mut server_url = aip_test_support::test_database_url!().to_string();
    if setup.least_privilege {
        let role = format!("aip_priv_rt_{}", std::process::id());
        db.batch_execute(&format!("DROP ROLE IF EXISTS {role}")).await.ok();
        db.batch_execute(&format!(
            "CREATE ROLE {role} LOGIN; \
             GRANT USAGE ON SCHEMA {schema} TO {role}; GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA {schema} TO {role}; \
             GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA {schema} TO {role}; \
             GRANT USAGE ON SCHEMA {infra} TO {role}; GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA {infra} TO {role}; \
             GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA {infra} TO {role}; \
             REVOKE UPDATE, DELETE, TRUNCATE ON {infra}.aip_audit FROM {role}; \
             REVOKE DELETE, TRUNCATE ON {infra}.aip_consent_events FROM {role}; \
             GRANT EXECUTE ON FUNCTION {infra}.aip_privacy_erase_consent(bigint,bigint), {infra}.aip_privacy_redact_audit(bigint,bigint,text,text[],text[]) TO {role}"
        ))
        .await
        .unwrap();
        server_url = server_url.replace("user=runner", &format!("user={role}"));
        assert!(server_url.contains(&role), "the test database URL must name the runner user: {server_url}");
    }
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat, export_result_gate: setup.export_result_gate.clone() });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let infrastructure = Infrastructure {
        privacy: Some(Arc::new(PrivacyRuntime { config, delivery_secret: Some(SECRET.to_vec()) })),
        objects: setup.objects.clone(),
        ..Infrastructure::default()
    };
    let server = listen_with_infrastructure(
        facts,
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        server_url,
        setup.extensions.then(|| ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/audit").into() }),
        ServerOptions::default(),
        setup.extensions,
        auth,
        Some(DeploymentFence::new(schema.clone(), digest).unwrap()),
        None,
        false,
        infrastructure,
    )
    .await?;
    let addr = server.address;
    Ok(Fixture { schema, infra, db, fp, addr, server, gateway, _cleanup: cleanup, _serial: guard })
}

async fn wait_for<F: Fn() -> bool>(what: &str, f: F) {
    for _ in 0..100 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn verification_codes_are_bound_counted_resend_safe_and_never_enumerate() {
    let f = fixture("verify").await;
    let (addr, fp) = (f.addr, f.fp.clone());
    let infra = &f.infra;
    let start = |token: &'static str, purpose: &'static str, target: &'static str| {
        let fp = fp.clone();
        async move { post_as(addr, token, "/verify/start", &fp, json!({"purpose":purpose,"target":target}), &[]).await }
    };
    let confirm = |token: &'static str, purpose: &'static str, target: &'static str, code: String| {
        let fp = fp.clone();
        async move { post_as(addr, token, "/verify/confirm", &fp, json!({"purpose":purpose,"target":target,"code":code}), &[]).await }
    };

    // Actor 1 starts: the answer is fixed, the gateway receives one signed message with a code and the normalized destination.
    let same = |a: &Value, b: &Value| {
        (a["ok"].clone(), a["code"].clone(), a["msg"].clone(), a["accepted"].clone())
            == (b["ok"].clone(), b["code"].clone(), b["msg"].clone(), b["accepted"].clone())
    };
    let first = start("owner", "contact_email", "  Alice@Example.com ").await;
    assert_eq!((first["ok"].clone(), first["accepted"].clone(), first["expiresInSecs"].clone()), (json!(true), json!(true), json!(600)));
    wait_for("first delivery", || f.gateway.received.lock().unwrap().len() == 1).await;
    let message = f.gateway.received.lock().unwrap()[0].clone();
    let code1 = message["code"].as_str().unwrap().to_string();
    assert_eq!(
        (message["target"].as_str(), message["purpose"].as_str(), message["generation"].as_i64()),
        (Some("alice@example.com"), Some("contact_email"), Some(1))
    );
    assert_eq!(code1.len(), 6);
    assert_eq!(f.gateway.bad_signatures.load(std::sync::atomic::Ordering::SeqCst), 0);
    // The code and the destination are cleared once the delivery is final; the challenge keeps only digests.
    wait_for("delivery sent", || true).await;
    let mut state = String::new();
    for _ in 0..50 {
        let row =
            f.db.query_one(&format!("SELECT state, code, target FROM {infra}.aip_verification_deliveries ORDER BY id LIMIT 1"), &[]).await.unwrap();
        state = row.get(0);
        if state == "SENT" {
            assert!(row.get::<_, Option<String>>(1).is_none() && row.get::<_, Option<String>>(2).is_none());
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(state, "SENT");
    let stored: String = f.db.query_one(&format!("SELECT code_digest FROM {infra}.aip_verification_challenges"), &[]).await.unwrap().get(0);
    assert!(!stored.contains(&code1) && stored.len() == 64, "digest at rest, not the code");

    // A second start inside the resend floor answers exactly the same and sends nothing.
    assert!(same(&start("owner", "contact_email", "alice@example.com").await, &first));
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(f.gateway.received.lock().unwrap().len(), 1, "inside the floor nothing new goes out");

    // Wrong guesses are counted and committed (the business request that follows never ran), then the challenge locks, and a
    // locked, wrong, absent or expired code all get the same body.
    let wrong = if code1 == "000000" { "111111" } else { "000000" };
    let bodies = [
        confirm("owner", "contact_email", "alice@example.com", wrong.into()).await,
        confirm("owner", "contact_email", "bob@example.com", code1.clone()).await, // right code, other destination: bound to the target
        confirm("owner", "contact_phone", "alice@example.com", code1.clone()).await, // right code, other purpose: nothing issued
    ];
    assert!(bodies.iter().all(|b| same(b, &bodies[0]) && b["code"] == "WIRE.VERIFICATION_FAILED"), "{bodies:?}");
    let attempts: i32 = f.db.query_one(&format!("SELECT attempts FROM {infra}.aip_verification_challenges"), &[]).await.unwrap().get(0);
    assert_eq!(attempts, 2, "the wrong guess and the wrong destination counted; the other purpose never touched this challenge");
    let one_more = confirm("owner", "contact_email", "alice@example.com", wrong.into()).await;
    assert!(same(&one_more, &bodies[0]));
    let locked = confirm("owner", "contact_email", "alice@example.com", code1.clone()).await;
    assert!(same(&locked, &bodies[0]), "the right code is refused after the budget is spent");

    // A resend invalidates the earlier code (new generation) and keeps the spent attempt budget.
    tokio::time::sleep(Duration::from_millis(2100)).await;
    start("owner", "contact_email", "alice@example.com").await;
    wait_for("second delivery", || f.gateway.received.lock().unwrap().len() == 2).await;
    let message2 = f.gateway.received.lock().unwrap()[1].clone();
    assert_eq!(message2["generation"], 2);
    let row = f.db.query_one(&format!("SELECT generation, attempts FROM {infra}.aip_verification_challenges"), &[]).await.unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, i32>(1)), (2, 3), "resend keeps the attempt budget");
    assert_eq!(
        confirm("owner", "contact_email", "alice@example.com", message2["code"].as_str().unwrap().into()).await["code"],
        "WIRE.VERIFICATION_FAILED"
    );

    // Actor 2 confirms its own destination with the right code; the account is ACTIVE and the purpose is verified.
    start("other", "contact_email", "carol@example.com").await;
    wait_for("third delivery", || f.gateway.received.lock().unwrap().len() == 3).await;
    let code = f.gateway.received.lock().unwrap()[2]["code"].as_str().unwrap().to_string();
    let done = confirm("other", "contact_email", "carol@example.com", code.clone()).await;
    assert_eq!((done["ok"].clone(), done["verified"].clone(), done["purpose"].clone()), (json!(true), json!(true), json!("contact_email")), "{done}");
    assert_eq!(done["contractFingerprint"], fp.as_str(), "managed replies carry the contract fingerprint the SDK verifies");
    assert_eq!(
        confirm("other", "contact_email", "carol@example.com", code).await["code"],
        "WIRE.VERIFICATION_FAILED",
        "a code is spent by its first use"
    );
    let status = post_as(addr, "other", "/verify/status", &fp, json!({}), &[]).await;
    assert_eq!((status["state"].as_str(), status["verified"].clone()), (Some("ACTIVE"), json!(["contact_email"])), "{status}");

    // Enumeration: another account asking for a destination that is already verified gets the same answer and nothing is sent.
    let before = f.gateway.received.lock().unwrap().len();
    assert!(same(&start("third", "contact_email", "carol@example.com").await, &first));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(f.gateway.received.lock().unwrap().len(), before);

    // Delivery outcomes: a gateway that answers 503 leaves the outcome UNKNOWN (not resent blindly, code kept), and the operator
    // resolves it; a 200 after the retry clears the code and the destination.
    f.gateway.status.store(503, std::sync::atomic::Ordering::SeqCst);
    start("third", "contact_phone", "+821012345678").await;
    wait_for("unknown delivery", || f.gateway.received.lock().unwrap().len() == before + 1).await;
    let mut unknown = None;
    for _ in 0..50 {
        let row = f.db.query_opt(&format!("SELECT id, code FROM {infra}.aip_verification_deliveries WHERE state='UNKNOWN'"), &[]).await.unwrap();
        if let Some(row) = row {
            unknown = Some((row.get::<_, i64>(0), row.get::<_, Option<String>>(1)));
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (id, kept) = unknown.expect("an unknown outcome is recorded");
    assert!(kept.is_some(), "the code is kept while the outcome is unknown");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(f.gateway.received.lock().unwrap().len(), before + 1, "an UNKNOWN delivery is not resent automatically");
    f.gateway.status.store(200, std::sync::atomic::Ordering::SeqCst);
    assert!(privacy::resolve_delivery(&f.db, infra, id, true).await.unwrap());
    wait_for("resolved delivery", || f.gateway.received.lock().unwrap().len() == before + 2).await;
    let mut cleared = false;
    for _ in 0..50 {
        let row = f.db.query_one(&format!("SELECT state, code, target FROM {infra}.aip_verification_deliveries WHERE id=$1"), &[&id]).await.unwrap();
        if row.get::<_, String>(0) == "SENT" {
            cleared = row.get::<_, Option<String>>(1).is_none() && row.get::<_, Option<String>>(2).is_none();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(cleared);

    // A delegation header and a bad body are refused; the routes need a session.
    assert_eq!(
        post_as(addr, "owner", "/verify/start", &fp, json!({"purpose":"contact_email","target":"x@example.com"}), &["x-aip-on-behalf-of: 2"]).await
            ["code"],
        "WIRE.FORBIDDEN"
    );
    assert_eq!(
        post_as(addr, "owner", "/verify/start", &fp, json!({"purpose":"nope","target":"x@example.com"}), &[]).await["code"],
        "WIRE.BAD_REQUEST"
    );
    assert_eq!(
        post_as(addr, "nobody", "/verify/start", &fp, json!({"purpose":"contact_email","target":"x@example.com"}), &[]).await["code"],
        "WIRE.UNAUTHENTICATED"
    );
    f.server.shutdown().await.unwrap();
    let _ = &f.schema;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn consent_is_an_append_only_ledger_and_the_export_is_owner_scoped_and_expires() {
    let f = fixture("export").await;
    let (addr, fp) = (f.addr, f.fp.clone());
    let infra = &f.infra;
    let give = post_as(addr, "owner", "/privacy/consent", &fp, json!({"purpose":"marketing","version":"v1","action":"give"}), &[]).await;
    assert_eq!(
        (give["ok"].clone(), give["purpose"].clone(), give["version"].clone(), give["given"].clone()),
        (json!(true), json!("marketing"), json!("v1"), json!(true))
    );
    for bad in [
        json!({"purpose":"marketing","version":"v9","action":"give"}),
        json!({"purpose":"other","version":"v1","action":"give"}),
        json!({"purpose":"marketing","version":"v1","action":"erase"}),
        json!({"purpose":"marketing","version":"v1","action":"give","actor":2}),
    ] {
        assert_eq!(post_as(addr, "owner", "/privacy/consent", &fp, bad, &[]).await["code"], "WIRE.BAD_REQUEST");
    }
    post_as(addr, "owner", "/privacy/consent", &fp, json!({"purpose":"marketing","version":"v2","action":"withdraw"}), &[]).await;
    let list = post_as(addr, "owner", "/privacy/consents", &fp, json!({}), &[]).await;
    assert_eq!((list["consents"][0]["version"].as_str(), list["consents"][0]["given"].clone()), (Some("v2"), json!(false)), "{list}");
    let other = post_as(addr, "other", "/privacy/consents", &fp, json!({}), &[]).await;
    assert_eq!(other["consents"], json!([]), "another account's ledger is not visible");
    let edit = f.db.execute(&format!("UPDATE {infra}.aip_consent_events SET version='v1'"), &[]).await.unwrap_err();
    assert_eq!(edit.code().map(|c| c.code()), Some("42501"), "{edit}");

    // The export holds the requester's own data (their consent events and their rows under their own read policy), nothing else.
    let made = post_as(addr, "owner", "/privacy/export", &fp, json!({}), &[]).await;
    let id = made["id"].as_str().unwrap_or_else(|| panic!("{made}")).to_string();
    let fetched = post_as(addr, "owner", "/privacy/export/get", &fp, json!({"id":id}), &[]).await;
    assert_eq!(fetched["export"]["data"]["orders"], json!([{"id":11,"paid":false}]), "{fetched}");
    assert_eq!(fetched["export"]["consents"].as_array().unwrap().len(), 2);
    let text = fetched["export"].to_string();
    assert!(!text.contains("\"id\":21") && !text.contains("aip_"), "{text}");
    // Another account, a malformed id and an expired artifact are one and the same not-found.
    let stranger = post_as(addr, "other", "/privacy/export/get", &fp, json!({"id":id}), &[]).await;
    let malformed = post_as(addr, "owner", "/privacy/export/get", &fp, json!({"id":"not-a-uuid"}), &[]).await;
    assert_eq!((stranger["code"].clone(), malformed["code"].clone()), (json!("WIRE.NOT_FOUND"), json!("WIRE.NOT_FOUND")));
    f.db.execute(&format!("UPDATE {infra}.aip_privacy_exports SET expires_at = clock_timestamp() - interval '1 second'"), &[]).await.unwrap();
    assert_eq!(post_as(addr, "owner", "/privacy/export/get", &fp, json!({"id":id}), &[]).await["code"], "WIRE.NOT_FOUND");
    privacy::purge(&f.db, infra).await.unwrap();
    let left: i64 = f.db.query_one(&format!("SELECT count(*) FROM {infra}.aip_privacy_exports"), &[]).await.unwrap().get(0);
    assert_eq!(left, 0, "purge removes expired artifacts");
    // At most three live exports per account, and no proxy access.
    for _ in 0..3 {
        assert_eq!(post_as(addr, "owner", "/privacy/export", &fp, json!({}), &[]).await["ok"], true);
    }
    assert_eq!(post_as(addr, "owner", "/privacy/export", &fp, json!({}), &[]).await["code"], "WIRE.RATE_LIMITED");
    assert_eq!(post_as(addr, "owner", "/privacy/export", &fp, json!({}), &["x-aip-on-behalf-of: 2"]).await["code"], "WIRE.FORBIDDEN");
    assert_eq!(post_as(addr, "owner", "/privacy/consents", &fp, json!({}), &["x-aip-on-behalf-of: 2"]).await["code"], "WIRE.FORBIDDEN");
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn erase_runs_per_target_redacts_audit_snapshots_and_reports_a_partial_failure_honestly() {
    let f = fixture("erase").await;
    let (addr, fp) = (f.addr, f.fp.clone());
    let (infra, schema) = (&f.infra, &f.schema);
    // Actor 2 changes its own order (an audit row with a snapshot), gives consent and verifies a destination; actor 1 does the same.
    assert_eq!(
        post_as(addr, "other", "/apply", &fp, json!({"key":"pay-21","request":{"apply":"Order.pay","target":{"ids":[21]}}}), &[]).await["changed"],
        json!([21])
    );
    assert_eq!(
        post_as(addr, "owner", "/apply", &fp, json!({"key":"pay-11","request":{"apply":"Order.pay","target":{"ids":[11]}}}), &[]).await["changed"],
        json!([11])
    );
    post_as(addr, "other", "/privacy/consent", &fp, json!({"purpose":"marketing","version":"v1","action":"give"}), &[]).await;
    // An unfinished job of actor 1 makes its erase fail on the jobs target only.
    let queued =
        post_as(addr, "owner", "/jobs/enqueue", &fp, json!({"operation":"settle","input":{"other":99},"key":"later","delayMs":600000}), &[]).await;
    assert!(queued["run"]["id"].is_string(), "{queued}");

    // Without the exact confirmation nothing is created.
    assert_eq!(post_as(addr, "other", "/privacy/erase", &fp, json!({"confirm":"yes"}), &[]).await["code"], "WIRE.BAD_REQUEST");
    assert_eq!(
        post_as(addr, "other", "/privacy/erase", &fp, json!({"confirm":"erase-my-data"}), &["x-aip-on-behalf-of: 2"]).await["code"],
        "WIRE.FORBIDDEN"
    );
    let none: i64 = f.db.query_one(&format!("SELECT count(*) FROM {infra}.aip_erase_requests"), &[]).await.unwrap().get(0);
    assert_eq!(none, 0);

    let done = post_as(addr, "other", "/privacy/erase", &fp, json!({"confirm":"erase-my-data"}), &[]).await;
    assert_eq!((done["ok"].clone(), done["complete"].clone()), (json!(true), json!(true)), "{done}");
    let targets: Vec<(String, String)> = done["request"]["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["target"].as_str().unwrap().into(), t["state"].as_str().unwrap().into()))
        .collect();
    assert!(
        targets.iter().all(|(_, s)| s == "DONE") && targets.iter().any(|(t, _)| t == "resource:Order") && targets.iter().any(|(t, _)| t == "audit"),
        "{targets:?}"
    );
    // Rows of the erased account are gone, others are untouched.
    let orders: Vec<i64> =
        f.db.query(&format!("SELECT id FROM {schema}.\"order\" ORDER BY id"), &[]).await.unwrap().iter().map(|r| r.get(0)).collect();
    assert_eq!(orders, vec![11, 31]);
    // The audit keeps the event but not the snapshot or the identity; actor 1's row is untouched.
    let audit = f.db.query(&format!("SELECT actor_id, resource, transition, target_id::text, before, after, redacted_at IS NOT NULL, redaction_request FROM {infra}.aip_audit ORDER BY id"), &[]).await.unwrap();
    assert_eq!(audit.len(), 2);
    let erased = &audit[0];
    assert_eq!(
        (erased.get::<_, Option<i64>>(0), erased.get::<_, String>(1), erased.get::<_, String>(2), erased.get::<_, String>(3)),
        (None, "Order".into(), "pay".into(), "21".into())
    );
    assert_eq!(erased.get::<_, Value>(4), json!({"$erased":{"request":done["request"]["id"],"fields":["paid"]}}));
    assert!(erased.get::<_, bool>(6));
    let kept = &audit[1];
    assert_eq!((kept.get::<_, Option<i64>>(0), kept.get::<_, Value>(5)), (Some(1), json!({"paid":true})));
    // Consent events are gone, the principal is disabled (its sessions stop), and the account is closed for good.
    let consent: i64 = f.db.query_one(&format!("SELECT count(*) FROM {infra}.aip_consent_events WHERE actor_id=2"), &[]).await.unwrap().get(0);
    assert_eq!(consent, 0);
    assert_eq!(post_as(addr, "other", "/privacy/consents", &fp, json!({}), &[]).await["code"], "WIRE.UNAUTHENTICATED");
    let state: String = f.db.query_one(&format!("SELECT state FROM {infra}.aip_account_state WHERE actor_id=2"), &[]).await.unwrap().get(0);
    assert_eq!(state, "CLOSED");
    let mut db2 = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    assert!(privacy::set_account_state(&mut db2, schema, infra, 2, "ACTIVE", "oops").await.is_err(), "a closed account is not reopened");

    // Actor 1: the unfinished job fails the jobs target, the other targets complete, and the answer says so.
    let partial = post_as(addr, "owner", "/privacy/erase", &fp, json!({"confirm":"erase-my-data"}), &[]).await;
    assert_eq!((partial["ok"].clone(), partial["complete"].clone()), (json!(true), json!(false)), "{partial}");
    assert_eq!(partial["request"]["state"], "FAILED");
    let by: std::collections::BTreeMap<String, (String, Option<String>, i64)> = partial["request"]["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["target"].as_str().unwrap().into(),
                (t["state"].as_str().unwrap().into(), t["code"].as_str().map(String::from), t["attempts"].as_i64().unwrap()),
            )
        })
        .collect();
    assert_eq!(by["jobs"], ("FAILED".to_string(), Some("WIRE.ERASE_JOBS_ACTIVE".to_string()), 1));
    assert!(by.iter().filter(|(k, _)| k.as_str() != "jobs").all(|(_, v)| v.0 == "DONE"), "{by:?}");
    let still: i64 = f.db.query_one(&format!("SELECT count(*) FROM {schema}.aip_jobs"), &[]).await.unwrap().get(0);
    assert_eq!(still, 1, "the unfinished job is kept, not claimed erased");
    let request_id = partial["request"]["id"].as_i64().unwrap();
    // The operator cancels the job and retries: only the failed target runs again, and the request completes.
    f.db.execute(&format!("UPDATE {schema}.aip_jobs SET state='CANCELLED'"), &[]).await.unwrap();
    let facts: Value = f.db.query_one(&format!("SELECT facts FROM {schema}.aip_migrate_meta WHERE singleton"), &[]).await.unwrap().get(0);
    let config: PrivacyConfig =
        serde_json::from_value(json!({"erase": {"resources": [{"resource":"Order","owner_field":"member","disposition":"delete"}]}})).unwrap();
    let ctx = privacy::EraseContext { schema, infra, facts: &facts, config: &config, objects: None, tenancy: None, actor_ref: "" };
    let retried = privacy::run_erase(&mut db2, &ctx, request_id).await.unwrap();
    assert_eq!(retried["state"], "DONE", "{retried}");
    let attempts: std::collections::BTreeMap<String, i64> =
        retried["targets"].as_array().unwrap().iter().map(|t| (t["target"].as_str().unwrap().into(), t["attempts"].as_i64().unwrap())).collect();
    assert_eq!((attempts["jobs"], attempts["audit"]), (2, 1), "only the failed target ran again");
    assert!(retried["completedAt"].is_string());
    let orders: Vec<i64> =
        f.db.query(&format!("SELECT id FROM {schema}.\"order\" ORDER BY id"), &[]).await.unwrap().iter().map(|r| r.get(0)).collect();
    assert_eq!(orders, vec![31]);
    f.server.shutdown().await.unwrap();
}

fn targets_of(response: &Value) -> std::collections::BTreeMap<String, (String, Option<String>, i64)> {
    response["request"]["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["target"].as_str().unwrap().into(),
                (t["state"].as_str().unwrap().into(), t["code"].as_str().map(String::from), t["attempts"].as_i64().unwrap()),
            )
        })
        .collect()
}

fn dispositions_setup(erase_resources: Value) -> Setup {
    Setup {
        source: include_str!("fixtures/privacy_dispositions.aip"),
        seed: "INSERT INTO {schema}.member(id) VALUES(1),(2),(3); \
               INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1),('test','other',2),('test','third',3); \
               INSERT INTO {schema}.\"order\"(id,member_id,paid) VALUES(11,1,false),(21,2,false); \
               INSERT INTO {schema}.profile(id,member_id,nickname,city,visible) VALUES(41,1,'one','Seoul',true),(42,2,'two','Busan',true),(43,3,'three','Daegu',true); \
               INSERT INTO {schema}.invoice(id,member_id,amount,paid) VALUES(51,1,100,false),(52,2,250,false);",
        config: Some(json!({"erase": {"resources": erase_resources}})),
        ..Setup::default()
    }
}

/// `anonymize` clears the listed fields and keeps the row, `retain` keeps the row and its history, and a row that something still
/// references is reported as blocked instead of being claimed erased. Every outcome is visible per target.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn erase_dispositions_anonymize_retain_and_blocked_by_reference_are_honest_per_target() {
    let f = fixture_with(dispositions_setup(json!([
        {"resource": "Order", "owner_field": "member", "disposition": "delete"},
        {"resource": "Profile", "owner_field": "member", "disposition": "anonymize", "anonymize": ["nickname"]},
        {"resource": "Invoice", "owner_field": "member", "disposition": "retain"},
        {"resource": "Member", "owner_field": "id", "disposition": "delete"}
    ])))
    .await;
    let (addr, fp) = (f.addr, f.fp.clone());
    let (infra, schema) = (&f.infra, &f.schema);
    for (key, apply, id) in [("o", "Order.pay", 21), ("p", "Profile.hide", 42), ("i", "Invoice.settle", 52)] {
        let done = post_as(addr, "other", "/apply", &fp, json!({"key":key,"request":{"apply":apply,"target":{"ids":[id]}}}), &[]).await;
        assert_eq!(done["changed"], json!([id]), "{done}");
    }
    // A retained invoice is changed by actor 1 as well, so the audit holds an unrelated person's row that must stay whole.
    assert_eq!(
        post_as(addr, "owner", "/apply", &fp, json!({"key":"i1","request":{"apply":"Invoice.settle","target":{"ids":[51]}}}), &[]).await["changed"],
        json!([51])
    );

    let answer = post_as(addr, "other", "/privacy/erase", &fp, json!({"confirm":"erase-my-data"}), &[]).await;
    assert_eq!((answer["ok"].clone(), answer["complete"].clone()), (json!(true), json!(false)), "{answer}");
    assert_eq!(answer["request"]["state"], "FAILED");
    let by = targets_of(&answer);
    assert_eq!(by["resource:Order"].0, "DONE");
    assert_eq!(by["resource:Profile"], ("DONE".to_string(), None, 1));
    assert_eq!(
        by["resource:Invoice"],
        ("DONE".to_string(), Some("RETAINED".to_string()), 1),
        "a retained resource is reported as retained, not erased"
    );
    assert_eq!(by["resource:Member"], ("FAILED".to_string(), Some("WIRE.ERASE_BLOCKED_BY_REFERENCE".to_string()), 1), "{by:?}");
    assert!(
        by.iter().filter(|(k, _)| k.as_str() != "resource:Member").all(|(_, v)| v.0 == "DONE"),
        "one blocked target does not stop the others: {by:?}"
    );

    // Rows: the order is gone, the profile is kept with the nickname cleared (the other column untouched), the invoice and the person's
    // own row stay (the row is still referenced), and nobody else's data moved.
    let ids = |sql: String| {
        let db = &f.db;
        async move { db.query(&sql, &[]).await.unwrap().iter().map(|r| r.get::<_, i64>(0)).collect::<Vec<_>>() }
    };
    assert_eq!(ids(format!("SELECT id FROM {schema}.\"order\" ORDER BY id")).await, vec![11]);
    assert_eq!(ids(format!("SELECT id FROM {schema}.invoice ORDER BY id")).await, vec![51, 52]);
    assert_eq!(ids(format!("SELECT id FROM {schema}.member ORDER BY id")).await, vec![1, 2, 3]);
    let profiles: Vec<(i64, Option<String>, String)> =
        f.db.query(&format!("SELECT id, nickname, city FROM {schema}.profile ORDER BY id"), &[])
            .await
            .unwrap()
            .iter()
            .map(|r| (r.get(0), r.get(1), r.get(2)))
            .collect();
    assert_eq!(profiles, vec![(41, Some("one".into()), "Seoul".into()), (42, None, "Busan".into()), (43, Some("three".into()), "Daegu".into())]);
    let invoice: (i64, bool) = {
        let row = f.db.query_one(&format!("SELECT amount, paid FROM {schema}.invoice WHERE id=52"), &[]).await.unwrap();
        (row.get(0), row.get(1))
    };
    assert_eq!(invoice, (250, true), "a retained row keeps its data");

    // Audit: anonymized and deleted rows lose their snapshots, the retained invoice keeps its history and loses only the identity, and
    // actor 1's rows are untouched.
    let audit = |resource: &'static str, target: i64| {
        let db = &f.db;
        let sql = format!(
            "SELECT actor_id, before, redacted_at IS NOT NULL FROM {infra}.aip_audit WHERE resource='{resource}' AND target_id::bigint={target}"
        );
        async move {
            let row = db.query_one(&sql, &[]).await.unwrap();
            (row.get::<_, Option<i64>>(0), row.get::<_, Value>(1), row.get::<_, bool>(2))
        }
    };
    let request = answer["request"]["id"].clone();
    assert_eq!(audit("Order", 21).await, (None, json!({"$erased":{"request":request,"fields":["paid"]}}), true));
    assert_eq!(audit("Profile", 42).await, (None, json!({"$erased":{"request":request,"fields":["visible"]}}), true));
    assert_eq!(audit("Invoice", 52).await, (None, json!({"paid": false}), true), "retained history keeps its snapshot, the identity is gone");
    assert_eq!(audit("Invoice", 51).await, (Some(1), json!({"paid": false}), false), "another person's row is untouched");

    // Retrying does not pretend: the reference is still there, the target fails again with a second attempt, the rest are not rerun.
    let facts: Value = f.db.query_one(&format!("SELECT facts FROM {schema}.aip_migrate_meta WHERE singleton"), &[]).await.unwrap().get(0);
    let config: PrivacyConfig = serde_json::from_value(json!({"erase": {"resources": [
        {"resource": "Order", "owner_field": "member", "disposition": "delete"},
        {"resource": "Profile", "owner_field": "member", "disposition": "anonymize", "anonymize": ["nickname"]},
        {"resource": "Invoice", "owner_field": "member", "disposition": "retain"},
        {"resource": "Member", "owner_field": "id", "disposition": "delete"}]}}))
    .unwrap();
    let mut db2 = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let ctx = privacy::EraseContext { schema, infra, facts: &facts, config: &config, objects: None, tenancy: None, actor_ref: "" };
    let retried = privacy::run_erase(&mut db2, &ctx, answer["request"]["id"].as_i64().unwrap()).await.unwrap();
    assert_eq!(retried["state"], "FAILED");
    let again = targets_of(&json!({"request": retried}));
    assert_eq!(again["resource:Member"], ("FAILED".to_string(), Some("WIRE.ERASE_BLOCKED_BY_REFERENCE".to_string()), 2));
    assert_eq!(again["resource:Order"].2, 1, "a target that is DONE is not run again");

    // `anonymize` on a column that is required fails the target with its own code and changes nothing (actor 3's profile keeps its city).
    let bad: PrivacyConfig = serde_json::from_value(
        json!({"erase": {"resources": [{"resource": "Profile", "owner_field": "member", "disposition": "anonymize", "anonymize": ["city"]}]}}),
    )
    .unwrap();
    bad.validate().unwrap();
    let ctx = privacy::EraseContext { schema, infra, facts: &facts, config: &bad, objects: None, tenancy: None, actor_ref: "" };
    let owner = spike_v1_fixture::digest(&json!(["test", "third", 3, 0]));
    let request_id = privacy::request_erase(&mut db2, &ctx, 3, &owner).await.unwrap();
    let invalid = privacy::run_erase(&mut db2, &ctx, request_id).await.unwrap();
    let invalid = targets_of(&json!({"request": invalid}));
    assert_eq!(invalid["resource:Profile"], ("FAILED".to_string(), Some("WIRE.ERASE_ANONYMIZE_INVALID".to_string()), 1), "{invalid:?}");
    let city: String = f.db.query_one(&format!("SELECT city FROM {schema}.profile WHERE id=43"), &[]).await.unwrap().get(0);
    assert_eq!(city, "Daegu");
    f.server.shutdown().await.unwrap();
}

/// The consent ledger and the audit table are changed only by the erase functions: a role without the table privileges still completes an
/// erase, and the same role (and the table owner) cannot reach the rows any other way.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_erase_path_can_remove_consent_or_redact_audit_even_for_a_least_privilege_runtime_role() {
    let f = fixture_with(Setup { least_privilege: true, ..Setup::default() }).await;
    let (addr, fp) = (f.addr, f.fp.clone());
    let (infra, schema) = (&f.infra, &f.schema);
    post_as(addr, "other", "/apply", &fp, json!({"key":"pay-21","request":{"apply":"Order.pay","target":{"ids":[21]}}}), &[]).await;
    for token in ["other", "owner"] {
        let given = post_as(addr, token, "/privacy/consent", &fp, json!({"purpose":"marketing","version":"v1","action":"give"}), &[]).await;
        assert_eq!(given["ok"], true, "{given}");
    }
    let role_url = aip_test_support::test_database_url!().replace("user=runner", &format!("user=aip_priv_rt_{}", std::process::id()));
    let rt = spike_v2_read::connect_owned_with_url(&role_url).await.unwrap();
    let code = |e: tokio_postgres::Error| e.code().map(|c| c.code().to_string());
    // Before any erase: the runtime role has no way to remove consent or touch the audit.
    for sql in [
        format!("DELETE FROM {infra}.aip_consent_events"),
        format!("TRUNCATE {infra}.aip_consent_events"),
        format!("UPDATE {infra}.aip_audit SET via='x'"),
        format!("DELETE FROM {infra}.aip_audit"),
    ] {
        assert_eq!(code(rt.batch_execute(&sql).await.unwrap_err()).as_deref(), Some("42501"), "{sql}");
    }
    // The functions refuse an account that has no open erase request, so they are not a general delete.
    assert_eq!(code(rt.query_one(&format!("SELECT {infra}.aip_privacy_erase_consent(1, 1)"), &[]).await.unwrap_err()).as_deref(), Some("42501"));
    assert_eq!(
        code(rt.query_one(&format!("SELECT {infra}.aip_privacy_redact_audit(1, 2, NULL, NULL, NULL)"), &[]).await.unwrap_err()).as_deref(),
        Some("42501")
    );

    // The table owner is also stopped by the triggers: it needs the erase flag AND an open request for that very actor.
    let delete_consent = |flag: bool, actor: i64| {
        let db = &f.db;
        async move {
            db.batch_execute("BEGIN").await.unwrap();
            if flag {
                db.batch_execute("SET LOCAL aip.privacy_erase = 'on'").await.unwrap();
            }
            let result = db.execute(&format!("DELETE FROM {infra}.aip_consent_events WHERE actor_id=$1"), &[&actor]).await;
            db.batch_execute("ROLLBACK").await.unwrap();
            result.map_err(|e| e.code().map(|c| c.code().to_string()))
        }
    };
    assert_eq!(delete_consent(false, 1).await, Err(Some("42501".into())), "no flag, no request");
    assert_eq!(delete_consent(true, 1).await, Err(Some("42501".into())), "the flag alone is not enough: there is no open erase request for actor 1");
    assert_eq!(code(f.db.batch_execute(&format!("TRUNCATE {infra}.aip_consent_events")).await.unwrap_err()).as_deref(), Some("42501"));

    // The erase of actor 2 runs as the restricted role through the definer functions and completes.
    let done = post_as(addr, "other", "/privacy/erase", &fp, json!({"confirm":"erase-my-data"}), &[]).await;
    assert_eq!((done["ok"].clone(), done["complete"].clone()), (json!(true), json!(true)), "{done}");
    let consent: Vec<i64> =
        f.db.query(&format!("SELECT actor_id FROM {infra}.aip_consent_events ORDER BY actor_id"), &[])
            .await
            .unwrap()
            .iter()
            .map(|r| r.get(0))
            .collect();
    assert_eq!(consent, vec![1], "only the erased account's consent is gone");
    let redacted: i64 =
        f.db.query_one(&format!("SELECT count(*) FROM {infra}.aip_audit WHERE redacted_at IS NOT NULL AND actor_id IS NULL"), &[])
            .await
            .unwrap()
            .get(0);
    assert_eq!(redacted, 1);
    // Actor 2's request is now completed, so even the same account cannot use the functions again, and actor 1 still has no request.
    let completed: i64 = f.db.query_one(&format!("SELECT id FROM {infra}.aip_erase_requests WHERE actor_id=2"), &[]).await.unwrap().get(0);
    assert_eq!(
        code(rt.query_one(&format!("SELECT {infra}.aip_privacy_erase_consent({completed}, 2)"), &[]).await.unwrap_err()).as_deref(),
        Some("42501")
    );
    // Both conditions together are the erase path itself (the table owner can do what the functions do; the guard is a stop for the
    // application role and for mistakes, not a defense against the database owner).
    let mut db2 = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let facts: Value = f.db.query_one(&format!("SELECT facts FROM {schema}.aip_migrate_meta WHERE singleton"), &[]).await.unwrap().get(0);
    let config: PrivacyConfig = serde_json::from_value(json!({"erase": {"resources": []}})).unwrap();
    let ctx = privacy::EraseContext { schema, infra, facts: &facts, config: &config, objects: None, tenancy: None, actor_ref: "" };
    privacy::request_erase(&mut db2, &ctx, 1, "owner-digest").await.unwrap();
    assert_eq!(delete_consent(false, 1).await, Err(Some("42501".into())), "an open request without the flag is still refused");
    assert_eq!(delete_consent(true, 1).await, Ok(1), "flag plus an open request for that actor is the erase path");
    f.server.shutdown().await.unwrap();
}

/// The `objects` target deletes the account's bytes from the configured store (here the local store through its owner namespace), leaves
/// other accounts alone, and reports honestly when the process cannot reach a store that the ledger says holds objects.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn erase_removes_the_accounts_objects_from_the_local_store_and_is_honest_when_no_store_is_reachable() {
    let dir = std::env::temp_dir().join(format!("aip-priv-objects-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let local = Arc::new(aip_execution::objects::LocalStore::new(aip_execution::objects::LocalConfig::new(&dir)).unwrap());
    let f = fixture_with(Setup { objects: Some(spike_v6_transport::infrastructure::ObjectStorage::Local(local.clone())), ..Setup::default() }).await;
    let (addr, fp) = (f.addr, f.fp.clone());
    let owner_of = |subject: &str, actor: i64| spike_v1_fixture::digest(&json!(["test", subject, actor, 0]));
    let (erased, kept) = (owner_of("other", 2), owner_of("owner", 1));
    let (mine1, _) = local.for_owner(&erased).unwrap().put(&b"first"[..], "text/plain").unwrap();
    let (mine2, _) = local.for_owner(&erased).unwrap().put(&b"second"[..], "text/plain").unwrap();
    let (theirs, _) = local.for_owner(&kept).unwrap().put(&b"someone else"[..], "text/plain").unwrap();

    let done = post_as(addr, "other", "/privacy/erase", &fp, json!({"confirm":"erase-my-data"}), &[]).await;
    assert_eq!((done["ok"].clone(), done["complete"].clone()), (json!(true), json!(true)), "{done}");
    let by = targets_of(&done);
    assert_eq!(by["objects"], ("DONE".to_string(), Some("OBJECTS_REMOVED:2".to_string()), 1), "{by:?}");
    assert_eq!(local.for_owner(&erased).unwrap().stat(&mine1).unwrap(), None);
    assert_eq!(local.for_owner(&erased).unwrap().stat(&mine2).unwrap(), None);
    assert!(local.for_owner(&kept).unwrap().stat(&theirs).unwrap().is_some(), "another account's object is untouched");

    // A process without a store cannot erase what the ledger says is in one: the target fails with the stable code and the ledger row stays.
    let infra = &f.infra;
    f.db.batch_execute(&aip_execution::object_ledger::ObjectLedger::ddl(infra).unwrap()).await.unwrap();
    let kept_owner = kept.clone();
    f.db.execute(
        &format!(
            "INSERT INTO {infra}.aip_object_ledger(owner, object_id, kind, state, bytes) VALUES($1, '{}', 'PUT', 'COMPLETE', 5)",
            uuid::Uuid::new_v4()
        ),
        &[&kept_owner],
    )
    .await
    .unwrap();
    let facts: Value = f.db.query_one(&format!("SELECT facts FROM {}.aip_migrate_meta WHERE singleton", f.schema), &[]).await.unwrap().get(0);
    let config: PrivacyConfig = serde_json::from_value(json!({"erase": {"resources": []}})).unwrap();
    let mut db2 = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let ctx = privacy::EraseContext { schema: &f.schema, infra, facts: &facts, config: &config, objects: None, tenancy: None, actor_ref: "" };
    let request_id = privacy::request_erase(&mut db2, &ctx, 1, &kept).await.unwrap();
    let status = privacy::run_erase(&mut db2, &ctx, request_id).await.unwrap();
    let by = targets_of(&json!({"request": status}));
    assert_eq!(by["objects"], ("FAILED".to_string(), Some("WIRE.ERASE_EXTERNAL_OBJECTS_UNSUPPORTED".to_string()), 1), "{by:?}");
    assert_eq!(status["state"], "FAILED");
    f.server.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(dir);
}



/// Actual PostgreSQL erase receipts and local storage with a staged upload.
/// No worker or external provider is required: this is the same request/run
/// path that the operator's erase retry consumes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn local_busy_erase_target_records_failure_then_retries_after_upload_commit() {
    struct LocalCleanup(std::path::PathBuf);
    impl Drop for LocalCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let _serial = SERIAL.lock().await;
    let schema = format!("aip_priv_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(vec![schema.clone(), infra.clone()]);
    let facts = load_str(include_str!("fixtures/audit.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let mut db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1),(2); \
         INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1),('test','other',2); \
         CREATE SCHEMA IF NOT EXISTS {infra}; {}",
        spike_v3_write::audit_ddl(&infra)
    ))
    .await
    .unwrap();
    db.batch_execute(&privacy::privacy_ddl(&infra)).await.unwrap();
    let path = LocalCleanup(std::env::temp_dir().join(format!("aip-priv-busy-{}", uuid::Uuid::new_v4())));
    let local = Arc::new(aip_execution::objects::LocalStore::new(aip_execution::objects::LocalConfig::new(&path.0)).unwrap());
    let storage = spike_v6_transport::infrastructure::ObjectStorage::Local(local.clone());
    let config: PrivacyConfig = serde_json::from_value(json!({"erase":{"resources":[]}})).unwrap();
    let ctx = privacy::EraseContext {
        schema: &schema,
        infra: &infra,
        facts: &facts,
        config: &config,
        objects: Some(&storage),
        tenancy: None,
        actor_ref: "2",
    };
    let owner = spike_v1_fixture::digest(&json!(["test","other",2,0]));
    let other_owner = spike_v1_fixture::digest(&json!(["test","owner",1,0]));
    let mine = local.for_owner(&owner).unwrap();
    let theirs = local.for_owner(&other_owner).unwrap();
    let (existing, _) = mine.put(&b"existing"[..], "text/plain").unwrap();
    let (untouched, _) = theirs.put(&b"other account"[..], "text/plain").unwrap();
    let mut pending = mine.begin_upload("text/plain").unwrap();
    pending.write_chunk(b"already admitted upload").unwrap();
    let planned = pending.key().clone();

    let id = privacy::request_erase(&mut db, &ctx, 2, &owner).await.unwrap();
    let first = privacy::run_erase(&mut db, &ctx, id).await.unwrap();
    let by = targets_of(&json!({"request":first}));
    assert_eq!(by["objects"], ("FAILED".to_string(), Some("WIRE.ERASE_OBJECTS_FAILED".to_string()), 1), "{by:?}");
    assert_eq!(first["state"], "FAILED", "the busy target cannot yield a complete receipt");
    assert!(first["completedAt"].is_null());
    assert!(mine.stat(&existing).unwrap().is_some(), "the sweep never entered the busy namespace");
    assert!(mine.stat(&planned).unwrap().is_none(), "staged bytes were not visible");

    // Synthetic local upload that had passed admission before the erase and
    // holds the real quota lock; finish its existing commit after refusal.
    // This is not a new authenticated HTTP upload after account closure.
    let (committed, _) = pending.finish().unwrap();
    assert_eq!(committed, planned);
    assert!(mine.stat(&committed).unwrap().is_some());
    let second = privacy::run_erase(&mut db, &ctx, id).await.unwrap();
    let by = targets_of(&json!({"request":second}));
    assert_eq!(by["objects"], ("DONE".to_string(), Some("OBJECTS_REMOVED:2".to_string()), 2), "{by:?}");
    assert!(mine.stat(&existing).unwrap().is_none());
    assert!(mine.stat(&committed).unwrap().is_none());
    assert!(theirs.stat(&untouched).unwrap().is_some());
    assert_eq!(second["state"], "DONE", "all targets in this isolated fixture completed");
    assert!(!second["completedAt"].is_null());
}


/// The logical closure and target ledger are atomic, independent of worker
/// startup or physical erase. Exercise the actual SEC-05 write lease and the
/// PostgreSQL blocking graph, not a guessed timing window.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn erase_request_closes_before_physical_targets_and_fences_admitted_writes() {
    let f = fixture_with(Setup { source: include_str!("fixtures/privacy_native.aip"), extensions: false, ..Setup::default() }).await;
    let (schema, infra) = (&f.schema, &f.infra);
    let facts: Value = f.db.query_one(&format!("SELECT facts FROM {schema}.aip_migrate_meta WHERE singleton"), &[]).await.unwrap().get(0);
    let config: PrivacyConfig = serde_json::from_value(json!({
        "erase":{"resources":[{"resource":"Order","owner_field":"member","disposition":"delete"}]}
    })).unwrap();
    let ctx = privacy::EraseContext { schema, infra, facts: &facts, config: &config, objects: None, tenancy: None, actor_ref: "2" };
    let owner = spike_v1_fixture::digest(&json!(["test", "other", 2, 0]));
    f.db.execute(
        &format!("INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','other-alias',2)"), &[]
    ).await.unwrap();
    let mut admitted = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let mut closer = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let mut duplicate = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let closer_pid: i32 = closer.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
    let iat: i64 = f.db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let lease = spike_v3_write::lease::PrincipalLease {
        issuer: "test".into(), subject: "other".into(), actor_id: 2, issued_at: iat, min_iat: 0, actor_resource: None,
    };

    // An actual native write commit lease holds the principal row. A closure
    // must wait until its already-admitted transaction commits.
    let tx = admitted.transaction().await.unwrap();
    let admitted_pid: i32 = tx.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
    tx.execute(&format!("UPDATE {schema}.\"order\" SET paid=true WHERE id=21"), &[]).await.unwrap();
    spike_v3_write::lease::scope(async {
        assert!(spike_v3_write::lease::bind(lease.clone()));
        spike_v3_write::lease::recheck_before_commit(&tx).await.unwrap();
    }).await;
    let admission = privacy::request_erase(&mut closer, &ctx, 2, &owner);
    let release = async {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let blocked: bool = f.db.query_one(
                    "SELECT $1 = ANY(pg_blocking_pids($2))", &[&admitted_pid, &closer_pid]
                ).await.unwrap().get(0);
                if blocked { break }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("closure must be demonstrably blocked by the write lease");
        let invisible: i64 = f.db.query_one(
            &format!("SELECT count(*) FROM {infra}.aip_erase_requests WHERE actor_id=2"), &[]
        ).await.unwrap().get(0);
        assert_eq!(invisible, 0, "no request or partial closure visible while the write owns its lease");
        tx.commit().await.unwrap();
        privacy::request_erase(&mut duplicate, &ctx, 2, &owner).await.unwrap()
    };
    let (id, repeated) = tokio::join!(admission, release);
    let id = id.unwrap();
    assert_eq!(id, repeated, "concurrent/repeated admission returns the same request");

    let receipt = privacy::erase_status(&*f.db, infra, id).await.unwrap();
    assert!(receipt["completedAt"].is_null());
    assert!(receipt["targets"].as_array().unwrap().iter().all(|t| t["state"] == "PENDING" && t["attempts"] == 0));
    let state: String = f.db.query_one(&format!("SELECT state FROM {infra}.aip_account_state WHERE actor_id=2"), &[]).await.unwrap().get(0);
    assert_eq!(state, "CLOSED", "closure precedes every physical target");
    let principals = f.db.query(
        &format!("SELECT subject,enabled,min_iat FROM {schema}.aip_principals WHERE actor_id=2 ORDER BY subject"), &[]
    ).await.unwrap();
    assert_eq!(principals.len(), 2);
    for row in &principals {
        assert!(!row.get::<_, bool>(1));
        assert!(row.get::<_, i64>(2) > iat);
    }
    let events: i64 = f.db.query_one(
        &format!("SELECT count(*) FROM {infra}.aip_account_events WHERE actor_id=2 AND to_state='CLOSED'"), &[]
    ).await.unwrap().get(0);
    assert_eq!(events, 1);
    let paid: bool = f.db.query_one(&format!("SELECT paid FROM {schema}.\"order\" WHERE id=21"), &[]).await.unwrap().get(0);
    assert!(paid, "prior lease committed; physical erase has not begun");

    // A previously authenticated caller without a commit lease loses the
    // race to closure. The exact native recheck refuses it and its effect rolls back.
    let late = admitted.transaction().await.unwrap();
    late.execute(&format!("UPDATE {schema}.\"order\" SET paid=true WHERE id=22"), &[]).await.unwrap();
    let error = spike_v3_write::lease::scope(async {
        assert!(spike_v3_write::lease::bind(lease));
        spike_v3_write::lease::recheck_before_commit(&late).await.unwrap_err()
    }).await;
    assert_eq!(error.code, "WIRE.UNAUTHENTICATED");
    late.rollback().await.unwrap();
    let paid: bool = f.db.query_one(&format!("SELECT paid FROM {schema}.\"order\" WHERE id=22"), &[]).await.unwrap().get(0);
    assert!(!paid);

    for subject in ["other", "other-alias"] {
        assert_eq!(post_as(f.addr, subject, "/apply", &f.fp, json!({
            "key":"after-close","request":{"apply":"Order.pay","target":{"ids":[22]}}
        }), &[]).await["code"], "WIRE.UNAUTHENTICATED");
        assert_eq!(post_as(f.addr, subject, "/privacy/consent", &f.fp, json!({
            "purpose":"marketing","version":"v1","action":"give"
        }), &[]).await["code"], "WIRE.UNAUTHENTICATED");
    }
    // These direct handler/verification calls model requests that had passed
    // transport preflight before closure; no new privacy row may follow it.
    let runtime = PrivacyRuntime {
        config: serde_json::from_value(json!({
            "consent":{"purposes":{"marketing":{"versions":["v1"]}}},
            "export":{"ttl_secs":3600,"reads":[]},
        })).unwrap(),
        delivery_secret: None,
    };
    let handler = privacy::Handler {
        runtime: &runtime, schema, infra, facts: &facts, wire: IdWire::SafeNumber,
        actor_id: 2, owner: &owner, objects: None, tenancy: None, actor_ref: "2",
    };
    assert_eq!(handler.handle(&mut duplicate, "/privacy/consent", &json!({
        "purpose":"marketing","version":"v1","action":"give"
    })).await["code"], "WIRE.UNAUTHENTICATED");
    assert_eq!(handler.handle(&mut duplicate, "/privacy/export", &json!({})).await["code"], "WIRE.UNAUTHENTICATED");
    let purpose: privacy::PurposeConfig = serde_json::from_value(json!({})).unwrap();
    assert_eq!(privacy::issue(&mut duplicate, infra, &purpose, 2, "contact_email", "late@example.test").await.err(), Some("WIRE.UNAUTHENTICATED"));
    assert_eq!(privacy::redeem(&mut duplicate, infra, &purpose, 2, "contact_email", "late@example.test", "000000").await.err(), Some("WIRE.UNAUTHENTICATED"));
    for table in ["aip_consent_events", "aip_privacy_exports", "aip_account_contacts"] {
        let count: i64 = f.db.query_one(&format!("SELECT count(*) FROM {infra}.{table} WHERE actor_id=2"), &[]).await.unwrap().get(0);
        assert_eq!(count, 0, "{table}");
    }
    assert!(privacy::set_account_state(&mut duplicate, schema, infra, 2, "ACTIVE", "no reopen").await.is_err());

    // A failure writing the target ledger rolls back closure and revocation,
    // not just the request row. Actor 1 remains an ordinary active caller.
    f.db.batch_execute(&format!(
        "CREATE FUNCTION {infra}.test_reject_target() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN RAISE EXCEPTION 'fixture failure'; END;$$; \
         CREATE TRIGGER test_reject_target BEFORE INSERT ON {infra}.aip_erase_targets FOR EACH ROW EXECUTE FUNCTION {infra}.test_reject_target()"
    )).await.unwrap();
    let owner1 = spike_v1_fixture::digest(&json!(["test", "owner", 1, 0]));
    assert!(privacy::request_erase(&mut duplicate, &ctx, 1, &owner1).await.is_err());
    f.db.batch_execute(&format!("DROP TRIGGER test_reject_target ON {infra}.aip_erase_targets; DROP FUNCTION {infra}.test_reject_target()")).await.unwrap();
    let untouched = f.db.query_one(&format!(
        "SELECT enabled,min_iat,NOT EXISTS(SELECT 1 FROM {infra}.aip_account_state WHERE actor_id=1), \
         NOT EXISTS(SELECT 1 FROM {infra}.aip_erase_requests WHERE actor_id=1) FROM {schema}.aip_principals WHERE actor_id=1"
    ), &[]).await.unwrap();
    assert!(untouched.get::<_, bool>(0) && untouched.get::<_, bool>(2) && untouched.get::<_, bool>(3));
    assert_eq!(untouched.get::<_, i64>(1), 0);
    assert_eq!(post_as(f.addr, "owner", "/apply", &f.fp, json!({
        "key":"active-control","request":{"apply":"Order.pay","target":{"ids":[11]}}
    }), &[]).await["changed"], json!([11]));

    let done = privacy::run_erase(&mut closer, &ctx, id).await.unwrap();
    assert_eq!(done["state"], "DONE");
    let duplicate_id = privacy::request_erase(&mut duplicate, &ctx, 2, &owner).await.unwrap();
    assert_eq!(duplicate_id, id);
    let retry = privacy::run_erase(&mut duplicate, &ctx, id).await.unwrap();
    assert_eq!(retry, done, "completed target receipts never rerun");
    let floor: i64 = f.db.query_one(&format!("SELECT min_iat FROM {schema}.aip_principals WHERE subject='other'"), &[]).await.unwrap().get(0);
    assert_eq!(floor, principals[0].get::<_, i64>(2), "retries must not bump the closed principal's floor");

    // Older binaries could persist an open ledger without closing. An
    // operator retry fences it before touching the first physical target.
    let owner3 = spike_v1_fixture::digest(&json!(["test", "third", 3, 0]));
    let old_id: i64 = f.db.query_one(&format!(
        "INSERT INTO {infra}.aip_erase_requests(actor_id,owner) VALUES(3,$1) RETURNING id"
    ), &[&owner3]).await.unwrap().get(0);
    f.db.execute(&format!(
        "INSERT INTO {infra}.aip_erase_targets(request_id,target,state,ord) VALUES($1,'resource:Order','PENDING',0),($1,'account','PENDING',1)"
    ), &[&old_id]).await.unwrap();
    f.db.batch_execute(&format!(
        "CREATE FUNCTION {infra}.test_closed_before_delete() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         IF NOT EXISTS(SELECT 1 FROM {infra}.aip_account_state WHERE actor_id=3 AND state='CLOSED') THEN RAISE EXCEPTION 'not closed'; END IF; RETURN OLD; END;$$; \
         CREATE TRIGGER test_closed_before_delete BEFORE DELETE ON {schema}.\"order\" FOR EACH ROW WHEN (OLD.member_id=3) EXECUTE FUNCTION {infra}.test_closed_before_delete()"
    )).await.unwrap();
    let old = privacy::run_erase(&mut duplicate, &ctx, old_id).await.unwrap();
    assert_eq!(old["state"], "DONE", "{old}");
    let third_enabled: bool = f.db.query_one(&format!("SELECT enabled FROM {schema}.aip_principals WHERE subject='third'"), &[]).await.unwrap().get(0);
    assert!(!third_enabled);
    f.server.shutdown().await.unwrap();
}

/// Export data already read before closure is not delivered to a now-revoked
/// bearer. The gate is at the real result verification callback, not initial
/// auth or a timing guess. The ordinary owner still retrieves its own export.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn export_get_rechecks_after_data_retrieval_and_before_delivery() {
    let gate = Arc::new(ExportResultGate::default());
    let f = fixture_with(Setup { source: include_str!("fixtures/privacy_native.aip"), extensions: false, export_result_gate: Some(gate.clone()), ..Setup::default() }).await;
    let artifact = post_as(f.addr, "other", "/privacy/export", &f.fp, json!({}), &[]).await;
    assert_eq!(artifact["ok"], true, "{artifact}");
    let control = post_as(f.addr, "owner", "/privacy/export", &f.fp, json!({}), &[]).await;
    assert_eq!(post_as(f.addr, "owner", "/privacy/export/get", &f.fp, json!({"id":control["id"]}), &[]).await["ok"], true);

    let fp = f.fp.clone();
    let addr = f.addr;
    let send = tokio::spawn(async move {
        post_as(addr, "other", "/privacy/export/get", &fp, json!({"id":artifact["id"]}), &[]).await
    });
    tokio::time::timeout(Duration::from_secs(3), gate.reached.notified()).await.expect("export result boundary reached");
    let facts: Value = f.db.query_one(&format!("SELECT facts FROM {}.aip_migrate_meta WHERE singleton", f.schema), &[]).await.unwrap().get(0);
    let config: PrivacyConfig = serde_json::from_value(json!({"erase":{"resources":[]}})).unwrap();
    let ctx = privacy::EraseContext {
        schema: &f.schema, infra: &f.infra, facts: &facts, config: &config, objects: None, tenancy: None, actor_ref: "2",
    };
    let owner = spike_v1_fixture::digest(&json!(["test","other",2,0]));
    let mut closer = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let id = privacy::request_erase(&mut closer, &ctx, 2, &owner).await.unwrap();
    gate.resume.notify_one();
    let refused = send.await.unwrap();
    assert_eq!(refused["code"], "WIRE.UNAUTHENTICATED", "{refused}");
    assert!(refused.get("export").is_none(), "no personal data escapes");
    let receipt = privacy::erase_status(&*f.db, &f.infra, id).await.unwrap();
    assert_eq!(receipt["state"], "PENDING", "no physical deletion was necessary to deny delivery");
    f.server.shutdown().await.unwrap();
}


/// The existing three-live-export cap applies to concurrent admitted builds,
/// not just sequential calls. Hold the actual account lock and observe all
/// contenders waiting on that exact PostgreSQL lock before letting any insert.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_export_builders_cannot_exceed_three_live_artifacts() {
    export_quota_and_closure_under_isolation("read committed").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_export_builders_use_fresh_state_under_repeatable_read_default() {
    export_quota_and_closure_under_isolation("repeatable read").await;
}

async fn export_quota_and_closure_under_isolation(default_isolation: &str) {
    let f = fixture_with(Setup { source: include_str!("fixtures/privacy_native.aip"), extensions: false, ..Setup::default() }).await;
    let (schema, infra) = (&f.schema, &f.infra);
    let facts: Value = f.db.query_one(&format!("SELECT facts FROM {schema}.aip_migrate_meta WHERE singleton"), &[]).await.unwrap().get(0);
    let runtime = PrivacyRuntime {
        config: serde_json::from_value(json!({
            "export":{"ttl_secs":3600,"reads":[{"name":"orders","query":{"read":"Order","select":["id","paid"]}}]},
            "erase":{"resources":[]}
        })).unwrap(),
        delivery_secret: None,
    };
    let owner = spike_v1_fixture::digest(&json!(["test", "owner", 1, 0]));
    let other_owner = spike_v1_fixture::digest(&json!(["test", "other", 2, 0]));
    let handler = privacy::Handler {
        runtime: &runtime, schema, infra, facts: &facts, wire: IdWire::SafeNumber,
        actor_id: 1, owner: &owner, objects: None, tenancy: None, actor_ref: "1",
    };
    let other = privacy::Handler {
        runtime: &runtime, schema, infra, facts: &facts, wire: IdWire::SafeNumber,
        actor_id: 2, owner: &other_owner, objects: None, tenancy: None, actor_ref: "2",
    };

    // Real HTTP creation of three artifacts, with one expired on the fixture
    // database clock. Expiry (not delayed purge) releases the third live slot.
    let expired = post_as(f.addr, "owner", "/privacy/export", &f.fp, json!({}), &[]).await;
    assert_eq!(expired["ok"], true, "{expired}");
    let expired_id = expired["id"].as_str().unwrap().to_owned();
    f.db.execute(
        &format!("UPDATE {infra}.aip_privacy_exports SET expires_at=clock_timestamp()-interval '1 second' WHERE id=$1::text::uuid"),
        &[&expired_id],
    ).await.unwrap();
    let mut expected = Vec::new();
    for _ in 0..2 {
        let result = post_as(f.addr, "owner", "/privacy/export", &f.fp, json!({}), &[]).await;
        assert_eq!(result["ok"], true, "{result}");
        expected.push(result["id"].as_str().unwrap().to_owned());
    }
    let live_before: i64 = f.db.query_one(
        &format!("SELECT count(*) FROM {infra}.aip_privacy_exports WHERE actor_id=1 AND expires_at>clock_timestamp()"), &[]
    ).await.unwrap().get(0);
    assert_eq!(live_before, 2);

    let mut hold = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let mut one = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let mut two = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let mut three = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let mut separate = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    // Real session defaults on the owned contender connections, not a mock
    // or a global database setting. The implementation must override these
    // defaults only for the account-lock lifecycle transactions.
    for db in [&*one, &*two, &*three, &*separate] {
        db.query_one("SELECT set_config('default_transaction_isolation',$1,false)", &[&default_isolation]).await.unwrap();
        let configured: String = db.query_one("SHOW default_transaction_isolation", &[]).await.unwrap().get(0);
        assert_eq!(configured, default_isolation);
    }
    let holder: i32 = hold.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
    let pids = vec![
        one.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get::<_, i32>(0),
        two.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get::<_, i32>(0),
        three.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get::<_, i32>(0),
    ];
    let tx = hold.transaction().await.unwrap();
    tx.query_one(
        "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
        &[&format!("{infra}.aip_account_state:1")],
    ).await.unwrap();
    let body = json!({});
    let release = async {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                // Each contender is waiting for the exact account lock
                // below its successful preflight/build; advisory waiters may
                // queue behind one another, so inspect the actual lock key.
                let blocked: i64 = f.db.query_one(
                    "SELECT count(*) FROM pg_locks w JOIN pg_locks h USING(locktype,database,classid,objid,objsubid) \
                     WHERE h.pid=$1 AND h.granted AND w.pid=ANY($2) AND NOT w.granted AND w.locktype='advisory'",
                    &[&holder, &pids],
                ).await.unwrap().get(0);
                if blocked == 3 { break }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("all three builders reached the final locked persistence boundary");
        let count: i64 = f.db.query_one(
            &format!("SELECT count(*) FROM {infra}.aip_privacy_exports WHERE actor_id=1 AND expires_at>clock_timestamp()"), &[]
        ).await.unwrap().get(0);
        assert_eq!(count, 2);
        // Another account is not serialized on this account's lock.
        let control = tokio::time::timeout(Duration::from_secs(5), other.handle(&mut separate, "/privacy/export", &body))
            .await.expect("unrelated account should not wait for owner lock");
        assert_eq!(control["ok"], true, "{control}");
        tx.commit().await.unwrap();
        control
    };
    let (a,b,c,control) = tokio::join!(
        handler.handle(&mut one, "/privacy/export", &body),
        handler.handle(&mut two, "/privacy/export", &body),
        handler.handle(&mut three, "/privacy/export", &body),
        release
    );
    let mut accepted = 0;
    for answer in [a,b,c] {
        if answer["ok"] == true {
            accepted += 1;
            assert!(answer["bytes"].as_u64().unwrap() > 0);
            assert!(answer["expiresAt"].is_string());
            expected.push(answer["id"].as_str().unwrap().to_owned());
        } else {
            assert_eq!(answer["code"], "WIRE.RATE_LIMITED", "{answer}");
            for field in ["id", "expiresAt", "bytes", "export"] {
                assert!(answer.get(field).is_none(), "{field} on refusal: {answer}");
            }
        }
    }
    assert_eq!(accepted, 1, "only one admitted builder may occupy the last live slot");
    expected.sort();
    let rows = f.db.query(
        &format!("SELECT id::text, expires_at>clock_timestamp() AS live FROM {infra}.aip_privacy_exports WHERE actor_id=1 ORDER BY id::text"), &[]
    ).await.unwrap();
    let live: Vec<String> = rows.iter().filter(|r| r.get::<_, bool>(1)).map(|r| r.get(0)).collect();
    assert_eq!(live, expected, "every live artifact corresponds to a successful receipt");
    for row in rows.iter().filter(|r| !r.get::<_, bool>(1)) {
        assert_eq!(row.get::<_, String>(0), expired_id, "rate refusal persisted no artifact");
    }
    assert_eq!(post_as(f.addr, "owner", "/privacy/export", &f.fp, json!({}), &[]).await["code"], "WIRE.RATE_LIMITED");
    for id in expected {
        assert_eq!(post_as(f.addr, "owner", "/privacy/export/get", &f.fp, json!({"id":id}), &[]).await["ok"], true);
    }
    assert_eq!(post_as(f.addr, "owner", "/privacy/export/get", &f.fp, json!({"id":expired_id}), &[]).await["code"], "WIRE.NOT_FOUND");
    assert_eq!(post_as(f.addr, "other", "/privacy/export/get", &f.fp, json!({"id":control["id"]}), &[]).await["ok"], true);

    // A pre-admitted direct handler must see a real closure that commits
    // while its account-lock statement is waiting, even with a REPEATABLE
    // READ session default. Hold the prior principal lease to make closure
    // take the account lock but wait on the principal row. Then queue export
    // persistence behind that exact account lock before releasing the lease.
    let ctx = privacy::EraseContext { schema, infra, facts: &facts, config: &runtime.config, objects: None, tenancy: None, actor_ref: "2" };
    let closer_pid = pids[0];
    let export_pid: i32 = separate.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
    let prior = hold.transaction().await.unwrap();
    prior.query_one(
        &format!("SELECT actor_id FROM {schema}.aip_principals WHERE issuer='test' AND subject='other' FOR SHARE"), &[]
    ).await.unwrap();
    let started = tokio::sync::Notify::new();
    let close = privacy::request_erase(&mut one, &ctx, 2, &other_owner);
    let late_export = async {
        started.notified().await;
        other.handle(&mut separate, "/privacy/export", &body).await
    };
    let finish = async {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let blocked: bool = f.db.query_one(
                    "SELECT $1 = ANY(pg_blocking_pids($2))", &[&holder, &closer_pid]
                ).await.unwrap().get(0);
                if blocked { break }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("closure holds account lock and waits for principal lease");
        started.notify_one();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let waiting: bool = f.db.query_one(
                    "SELECT EXISTS(SELECT 1 FROM pg_locks w JOIN pg_locks h USING(locktype,database,classid,objid,objsubid) \
                     WHERE h.pid=$1 AND h.granted AND w.pid=$2 AND NOT w.granted AND w.locktype='advisory')",
                    &[&closer_pid, &export_pid],
                ).await.unwrap().get(0);
                if waiting { break }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("export persistence demonstrably waits behind the closing transaction");
        prior.commit().await.unwrap();
    };
    let (id, denied, ()) = tokio::join!(close, late_export, finish);
    let id = id.unwrap();
    assert_eq!(denied["code"], "WIRE.UNAUTHENTICATED", "{denied}");
    assert!(denied.get("id").is_none());
    let receipt = privacy::erase_status(&*f.db, infra, id).await.unwrap();
    assert_eq!(receipt["state"], "PENDING");
    let other_count: i64 = f.db.query_one(
        &format!("SELECT count(*) FROM {infra}.aip_privacy_exports WHERE actor_id=2"), &[]
    ).await.unwrap().get(0);
    assert_eq!(other_count, 1, "closure refusal did not persist metadata; physical erase is still pending");
    f.server.shutdown().await.unwrap();
}

/// Live against the TLS MinIO fixture of `scripts/test-minio-object-storage.sh` (ignored otherwise): erase removes every object under the
/// account's prefix, aborts its unfinished multipart upload, leaves another account's objects, and refuses to call the target done while
/// a signed upload could still land (`WIRE.ERASE_UPLOADS_IN_FLIGHT`) until that reservation has lapsed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run through scripts/test-minio-object-storage.sh with the pinned MinIO server"]
async fn live_erase_removes_the_accounts_objects_from_minio_and_waits_for_uploads_in_flight() {
    use aip_execution::objects::{ObjectKey, S3Config, S3Store};
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("required live-test variable {name} is missing"));
    let ca = std::fs::read(var("AIP_MINIO_CA_PEM")).expect("read MinIO test CA");
    let base = S3Store::new(
        S3Config::new(var("AIP_MINIO_ENDPOINT"), var("AIP_MINIO_BUCKET"), "us-east-1", var("AIP_MINIO_ACCESS_KEY"), var("AIP_MINIO_SECRET_KEY"))
            .with_root_certificate_pem(&ca),
    )
    .unwrap();
    let client =
        reqwest::Client::builder().https_only(true).no_proxy().add_root_certificate(reqwest::Certificate::from_pem(&ca).unwrap()).build().unwrap();
    let f = fixture_with(Setup { objects: Some(spike_v6_transport::infrastructure::ObjectStorage::S3(Arc::new(base.clone()))), ..Setup::default() })
        .await;
    let infra = f.infra.clone();
    f.db.batch_execute(&aip_execution::object_ledger::ObjectLedger::ddl(&infra).unwrap()).await.unwrap();
    // The server derives the owner from the principal. The fixture bucket is created per run, so no earlier run's objects exist.
    let real_owner = |subject: &str, actor: i64| spike_v1_fixture::digest(&json!(["test", subject, actor, 0]));
    let (erased, kept) = (real_owner("other", 2), real_owner("owner", 1));
    let (mine, theirs) = (base.for_owner(&erased).unwrap(), base.for_owner(&kept).unwrap());
    let upload = |store: &S3Store, bytes: Vec<u8>| {
        let (store, client) = (store.clone(), client.clone());
        async move {
            let key = ObjectKey::generate();
            let url = store.presign_put_sized(&key, "application/octet-stream", bytes.len() as u64, 300).unwrap();
            let status = client.put(url).header("content-type", "application/octet-stream").body(bytes).send().await.unwrap().status();
            assert_eq!(status, reqwest::StatusCode::OK);
            key
        }
    };
    let (a, b) = (upload(&mine, vec![1; 1024]).await, upload(&mine, vec![2; 2048]).await);
    let other = upload(&theirs, vec![3; 512]).await;
    let unfinished = mine.create_multipart("application/octet-stream").await.unwrap();
    for (owner, key) in [(&erased, &a), (&erased, &b), (&kept, &other)] {
        f.db.execute(
            &format!("INSERT INTO {infra}.aip_object_ledger(owner, object_id, kind, state, bytes) VALUES($1,$2,'PUT','COMPLETE',1)"),
            &[owner, &key.to_string()],
        )
        .await
        .unwrap();
    }
    f.db.execute(
        &format!("INSERT INTO {infra}.aip_object_ledger(owner, object_id, kind, upload_id, state, bytes, expires_at) VALUES($1,$2,'MULTIPART',$3,'PENDING',1,clock_timestamp()+interval '1 hour')"),
        &[&erased, &unfinished.key.to_string(), &unfinished.upload_id],
    )
    .await
    .unwrap();
    // A signed upload that has been handed out and has not lapsed: the account could still create an object after the sweep.
    let racing = ObjectKey::generate();
    f.db.execute(
        &format!("INSERT INTO {infra}.aip_object_ledger(owner, object_id, kind, state, bytes, expires_at) VALUES($1,$2,'PUT','PENDING',1,clock_timestamp()+interval '1 hour')"),
        &[&erased, &racing.to_string()],
    )
    .await
    .unwrap();

    let first = post_as(f.addr, "other", "/privacy/erase", &f.fp, json!({"confirm":"erase-my-data"}), &[]).await;
    let by = targets_of(&first);
    assert_eq!(by["objects"].0, "FAILED", "{first}");
    assert_eq!(by["objects"].1.as_deref(), Some("WIRE.ERASE_UPLOADS_IN_FLIGHT"), "{first}");
    assert_eq!(first["complete"], json!(false), "{first}");
    // The sweep itself already ran: the objects and the unfinished upload are gone, the other account's object is not.
    assert_eq!(mine.head_object(&a).await.unwrap(), None);
    assert_eq!(mine.head_object(&b).await.unwrap(), None);
    assert_eq!(theirs.head_object(&other).await.unwrap(), Some(512));
    let late_part = mine.presign_part(&unfinished.key, &unfinished.upload_id, 1, 300).unwrap();
    let late = client.put(late_part).body(vec![9u8; 1024]).send().await.unwrap().status();
    assert_eq!(late, reqwest::StatusCode::NOT_FOUND, "the unfinished upload was aborted in the store");

    // Once the reservation lapses the retry finishes, and the ledger rows of the account are gone with the objects.
    f.db.batch_execute(&format!(
        "UPDATE {infra}.aip_object_ledger SET expires_at=clock_timestamp()-interval '1 second' WHERE owner='{erased}' AND expires_at IS NOT NULL"
    ))
    .await
    .unwrap();
    let request_id: i64 = f.db.query_one(&format!("SELECT max(id) FROM {infra}.aip_erase_requests"), &[]).await.unwrap().get(0);
    let facts: Value = f.db.query_one(&format!("SELECT facts FROM {}.aip_migrate_meta WHERE singleton", f.schema), &[]).await.unwrap().get(0);
    let config: PrivacyConfig = serde_json::from_value(json!({"erase": {"resources": []}})).unwrap();
    let objects = spike_v6_transport::infrastructure::ObjectStorage::S3(Arc::new(base.clone()));
    let mut db2 = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let ctx = privacy::EraseContext {
        schema: &f.schema,
        infra: &infra,
        facts: &facts,
        config: &config,
        objects: Some(&objects),
        tenancy: None,
        actor_ref: "",
    };
    let status = privacy::run_erase(&mut db2, &ctx, request_id).await.unwrap();
    let by = targets_of(&json!({"request": status}));
    assert_eq!(by["objects"].0, "DONE", "{by:?}");
    let left: i64 = f.db.query_one(&format!("SELECT count(*) FROM {infra}.aip_object_ledger WHERE owner=$1"), &[&erased]).await.unwrap().get(0);
    assert_eq!(left, 0);
    let kept_rows: i64 = f.db.query_one(&format!("SELECT count(*) FROM {infra}.aip_object_ledger WHERE owner=$1"), &[&kept]).await.unwrap().get(0);
    assert_eq!(kept_rows, 1, "another account's ledger row is untouched");
    assert!(theirs.delete_object(&other).await.unwrap());
    f.server.shutdown().await.unwrap();
}

/// An operator can require an account's current consent to a purpose before a transition runs. The write transaction reads the consent
/// log, so a withdrawal takes effect on the next write, another account's consent is no substitute, a version requirement is exact, and
/// lifting the requirement restores the unchanged behaviour. A refused request changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_operator_declared_consent_requirement_gates_the_write_on_the_accounts_current_consent() {
    let f = fixture_with(Setup::default()).await;
    let (addr, fp) = (f.addr, f.fp.clone());
    let tables = spike_v3_write::consent_gate::ConsentTables {
        required: format!("{}.aip_consent_required", f.infra),
        events: format!("{}.aip_consent_events", f.infra),
    };
    let require = |version: Option<&'static str>, remove: bool| {
        let (db, tables) = (&f.db, &tables);
        async move { spike_v3_write::consent_gate::require(db, tables, "Order", "pay", "marketing", version, remove).await.unwrap() }
    };
    let consent = |who: &'static str, version: &'static str, action: &'static str| {
        let fp = fp.clone();
        async move { post_as(addr, who, "/privacy/consent", &fp, json!({"purpose":"marketing","version":version,"action":action}), &[]).await }
    };
    let pay = |who: &'static str, key: &'static str, id: i64| {
        let fp = fp.clone();
        async move { post_as(addr, who, "/apply", &fp, json!({"key":key,"request":{"apply":"Order.pay","target":{"ids":[id]}}}), &[]).await }
    };
    let paid = |id: i64| {
        let sql = format!("SELECT paid FROM {}.\"order\" WHERE id={id}", f.schema);
        let db = &f.db;
        async move { db.query_one(&sql, &[]).await.unwrap().get::<_, bool>(0) }
    };

    // Nothing declared: unchanged behaviour.
    assert_eq!(pay("owner", "free", 11).await["changed"], json!([11]));

    require(None, false).await;
    let refused = pay("other", "other-no-consent", 21).await;
    assert_eq!((refused["code"].as_str(), refused["ok"].clone()), (Some("WIRE.CONSENT_REQUIRED"), json!(false)), "{refused}");
    assert!(!paid(21).await, "a refused write changed nothing");
    // The consent of another account is no substitute.
    consent("owner", "v1", "give").await;
    assert_eq!(pay("other", "other-still-none", 21).await["code"], "WIRE.CONSENT_REQUIRED");
    // An account with its own consent passes; an operation the requirement does not name is unaffected.
    consent("other", "v1", "give").await;
    assert_eq!(pay("other", "other-consented", 21).await["changed"], json!([21]));

    // Withdrawal is seen by the next write.
    consent("other", "v1", "withdraw").await;
    assert_eq!(pay("other", "other-withdrawn", 22).await["code"], "WIRE.CONSENT_REQUIRED");
    assert!(!paid(22).await);
    consent("other", "v1", "give").await;
    assert_eq!(pay("other", "other-regiven", 22).await["changed"], json!([22]));

    // An exact version: v1 given, v2 required.
    require(Some("v2"), false).await;
    assert_eq!(pay("other", "v1-only", 31).await["code"], "WIRE.CONSENT_REQUIRED");
    consent("other", "v2", "give").await;
    // (the third account is not the principal `other`; its row 31 belongs to actor 3, so the transition's own policy still decides)
    let policy = pay("other", "v2-given", 31).await;
    assert_ne!(policy["code"], "WIRE.CONSENT_REQUIRED", "consent is satisfied, so the transition's own policy answers: {policy}");
    assert!(!paid(31).await);

    // Lifted: the account that never consented writes again.
    require(None, true).await;
    assert_eq!(pay("third", "lifted", 31).await["changed"], json!([31]));
    f.server.shutdown().await.unwrap();
}

/// A server configured for `privacy` refuses to start when the database was never prepared, or was prepared by a build that has no erase
/// functions, and says what to run. It never starts half-working with routes that would fail on the first request.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_server_refuses_to_start_when_privacy_is_configured_but_its_database_objects_are_missing() {
    for install in [Install::Nothing, Install::TablesOnly] {
        let started = try_fixture_with(Setup { install, ..Setup::default() }).await;
        let error = started.err().expect("the server must not start");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{error}");
        assert!(
            error.to_string().contains("privacy is configured but its tables are missing")
                && error.to_string().contains("aip service privacy enable"),
            "{error}"
        );
    }
    // With everything installed the same configuration starts.
    let f = fixture_with(Setup::default()).await;
    assert_eq!(post_as(f.addr, "owner", "/verify/status", &f.fp, json!({}), &[]).await["ok"], true);
    f.server.shutdown().await.unwrap();
}

fn median(samples: &mut [Duration]) -> Duration {
    samples.sort();
    samples[samples.len() / 2]
}

/// How many interleaved rounds each timing test runs. The default keeps a local run short; the dedicated CI step sets
/// `AIP_TIMING_ROUNDS` high enough for the bootstrap interval below to mean something.
fn timing_rounds() -> usize {
    std::env::var("AIP_TIMING_ROUNDS").ok().and_then(|v| v.parse().ok()).map_or(30, |n: usize| n.clamp(10, 2000))
}

/// Below this many rounds the interval is reported but not enforced: with few samples it is wider than any useful tolerance.
const ENFORCED_INTERVAL_ROUNDS: usize = 100;

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * q).round() as usize]
}

/// 99% bootstrap interval of `median(a) - median(b)`, in milliseconds. A fixed seed makes the same samples give the same interval.
fn bootstrap_median_difference(a: &[f64], b: &[f64]) -> (f64, f64) {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64 ^ (a.len() as u64) << 20 ^ b.len() as u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let resample = |source: &[f64], next: &mut dyn FnMut() -> u64| {
        let mut sample: Vec<f64> = (0..source.len()).map(|_| source[(next() % source.len() as u64) as usize]).collect();
        sample.sort_by(f64::total_cmp);
        sample[sample.len() / 2]
    };
    let mut differences: Vec<f64> = (0..2000).map(|_| resample(a, &mut next) - resample(b, &mut next)).collect();
    differences.sort_by(f64::total_cmp);
    (percentile(&differences, 0.005), percentile(&differences, 0.995))
}

/// What the timing comparison saw, kept so a CI run can record it.
struct Assessment {
    label: String,
    rounds: usize,
    tolerance_ms: f64,
    groups: Vec<Value>,
    pairs: Vec<Value>,
    passed: bool,
    failure: Option<String>,
}

/// Compares what an observer can time. The groups are the paths an enumerating caller would compare. They are indistinguishable when
/// the medians agree within `max(12 ms, 35% of the slowest)` and, with enough rounds, the 99% bootstrap interval of every pairwise median
/// difference also stays inside that band, so a difference that is merely not yet visible in a noisy sample does not pass.
fn assess(label: &str, groups: &mut [(&str, Vec<Duration>)]) -> Assessment {
    let rounds = groups.iter().map(|(_, samples)| samples.len()).min().unwrap_or(0);
    let medians: Vec<(String, f64)> = groups.iter_mut().map(|(name, samples)| (name.to_string(), ms(median(samples)))).collect();
    let (slowest, fastest) = (medians.iter().map(|m| m.1).fold(f64::MIN, f64::max), medians.iter().map(|m| m.1).fold(f64::MAX, f64::min));
    let tolerance_ms = 12.0_f64.max(slowest * 0.35);
    let samples: Vec<(String, Vec<f64>)> = groups.iter().map(|(name, s)| (name.to_string(), s.iter().map(|d| ms(*d)).collect())).collect();
    let group_stats = samples
        .iter()
        .map(|(name, values)| {
            let mut sorted = values.clone();
            sorted.sort_by(f64::total_cmp);
            json!({"path": name, "n": sorted.len(), "medianMs": percentile(&sorted, 0.5), "p10Ms": percentile(&sorted, 0.1), "p90Ms": percentile(&sorted, 0.9), "minMs": sorted[0], "maxMs": sorted[sorted.len() - 1]})
        })
        .collect();
    let enforce_interval = rounds >= ENFORCED_INTERVAL_ROUNDS;
    let mut pairs = vec![];
    let mut failure = None;
    for i in 0..samples.len() {
        for j in i + 1..samples.len() {
            let (lo, hi) = bootstrap_median_difference(&samples[i].1, &samples[j].1);
            let point = medians[i].1 - medians[j].1;
            let inside = lo >= -tolerance_ms && hi <= tolerance_ms;
            pairs.push(json!({"a": samples[i].0, "b": samples[j].0, "medianDifferenceMs": point, "ci99Ms": [lo, hi], "ciInsideTolerance": inside}));
            if enforce_interval && !inside && failure.is_none() {
                failure = Some(format!(
                    "{label}: the 99% interval of {} - {} is [{lo:.1}, {hi:.1}] ms, outside +-{tolerance_ms:.1} ms",
                    samples[i].0, samples[j].0
                ));
            }
        }
    }
    if slowest - fastest > tolerance_ms && failure.is_none() {
        failure = Some(format!("{label}: a request's path can be read from its latency: {medians:?}"));
    }
    Assessment { label: label.to_string(), rounds, tolerance_ms, groups: group_stats, pairs, passed: failure.is_none(), failure }
}

/// Writes the assessment next to the other CI evidence when `AIP_TIMING_EVIDENCE_DIR` is set; always prints it.
fn record(assessment: &Assessment, extra: Value) {
    let document = json!({
        "label": assessment.label, "rounds": assessment.rounds, "toleranceMs": assessment.tolerance_ms, "intervalEnforced": assessment.rounds >= ENFORCED_INTERVAL_ROUNDS,
        "passed": assessment.passed, "failure": assessment.failure, "groups": assessment.groups, "pairs": assessment.pairs, "extra": extra,
        "runner": {"os": std::env::consts::OS, "arch": std::env::consts::ARCH, "cpus": std::thread::available_parallelism().map_or(0, |n| n.get())},
    });
    eprintln!("timing-evidence {}", document);
    if let Ok(dir) = std::env::var("AIP_TIMING_EVIDENCE_DIR") {
        std::fs::create_dir_all(&dir).unwrap();
        let name: String = assessment.label.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        std::fs::write(format!("{dir}/{name}.json"), serde_json::to_string_pretty(&document).unwrap()).unwrap();
    }
}

fn assert_indistinguishable(label: &str, groups: &mut [(&str, Vec<Duration>)]) {
    let assessment = assess(label, groups);
    record(&assessment, json!({}));
    assert!(assessment.passed, "{}", assessment.failure.unwrap_or_default());
}

fn verification_setup(floor_ms: u64) -> Setup {
    Setup {
        config: Some(json!({"verification": {
        "min_response_ms": floor_ms,
        "delivery": {"url": "@GATEWAY@", "secret_env": "UNUSED_IN_TEST", "timeout_ms": 2000, "max_attempts": 3},
        "purposes": {
            "contact_email": {"ttl_secs": 600, "max_attempts": 10, "resend_floor_secs": 600, "code_digits": 6},
            "contact_phone": {"ttl_secs": 600, "max_attempts": 10, "resend_floor_secs": 0, "code_digits": 6}
        }}})),
        ..Setup::default()
    }
}

async fn timed(addr: std::net::SocketAddr, token: &str, path: &str, fp: &str, body: Value) -> (Duration, Value) {
    let started = std::time::Instant::now();
    let answer = post_as(addr, token, path, fp, body, &[]).await;
    (started.elapsed(), answer)
}

/// Another account verifies a phone (so that destination is taken) and `owner` holds one e-mail challenge (so its next starts are
/// inside the resend floor). The code comes from the signed gateway message.
async fn prepare_start_paths(f: &Fixture) {
    let (addr, fp) = (f.addr, f.fp.clone());
    let started = post_as(addr, "other", "/verify/start", &fp, json!({"purpose":"contact_phone","target":"+821099990000"}), &[]).await;
    assert_eq!(started["accepted"], true, "{started}");
    wait_for("delivery", || !f.gateway.received.lock().unwrap().is_empty()).await;
    let code = f.gateway.received.lock().unwrap()[0]["code"].as_str().unwrap().to_string();
    let done = post_as(addr, "other", "/verify/confirm", &fp, json!({"purpose":"contact_phone","target":"+821099990000","code":code}), &[]).await;
    assert_eq!(done["verified"], true, "{done}");
    post_as(addr, "owner", "/verify/start", &fp, json!({"purpose":"contact_email","target":"first@example.com"}), &[]).await;
}

/// The three start paths an enumerating caller compares, interleaved round by round so drift hits all of them alike: a destination
/// nobody holds (a code is queued), a destination another account verified, and a repeat inside the resend floor. `first` keeps the fresh
/// destinations distinct across calls.
async fn measure_start(f: &Fixture, rounds: usize, first: usize) -> (Vec<Duration>, Vec<Duration>, Vec<Duration>, Vec<Value>) {
    let (addr, fp) = (f.addr, f.fp.clone());
    let (mut fresh, mut taken, mut throttled) = (vec![], vec![], vec![]);
    let mut bodies = vec![];
    for i in first..first + rounds {
        let (t, a) = timed(addr, "third", "/verify/start", &fp, json!({"purpose":"contact_phone","target":format!("+8210111{i:05}")})).await;
        fresh.push(t);
        bodies.push(a);
        let (t, a) = timed(addr, "third", "/verify/start", &fp, json!({"purpose":"contact_phone","target":"+821099990000"})).await;
        taken.push(t);
        bodies.push(a);
        let (t, a) = timed(addr, "owner", "/verify/start", &fp, json!({"purpose":"contact_email","target":"first@example.com"})).await;
        throttled.push(t);
        bodies.push(a);
    }
    (fresh, taken, throttled, bodies)
}

/// SEC-13: the answer of start and confirm is identical on every path, and so is how long it takes. The paths an enumerating caller
/// would compare are timed interleaved against one server: a destination nobody holds (a code is queued), a destination another account
/// already verified (nothing is sent), and a repeat inside the resend floor; and for confirm a wrong code, a locked challenge and no
/// challenge at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn verification_paths_take_the_same_time_whatever_the_destination_or_the_state() {
    let f = fixture_with(verification_setup(0)).await;
    let (addr, fp) = (f.addr, f.fp.clone());
    prepare_start_paths(&f).await;
    let rounds = timing_rounds();
    let (fresh, taken, throttled, bodies) = measure_start(&f, rounds, 0).await;
    assert!(bodies.iter().all(|b| b["accepted"] == true && b["expiresInSecs"] == 600), "start answers one way on every path");
    assert_indistinguishable("start", &mut [("fresh", fresh), ("taken", taken), ("throttled", throttled)]);

    // Confirm: a wrong code against a live challenge, against a challenge whose guess budget is spent, and no challenge at all (the phone
    // purpose has none for `owner`). The budget is a column, so the rounds set it directly and the guesses stay interleaved without
    // the real budget of 10 ending the measurement.
    let (mut wrong, mut locked, mut absent) = (vec![], vec![], vec![]);
    let mut verdicts = vec![];
    let attempts = |n: i32| {
        let db = &f.db;
        let sql = format!("UPDATE {}.aip_verification_challenges SET attempts=$1 WHERE purpose='contact_email'", f.infra);
        async move { db.execute(&sql, &[&n]).await.unwrap() }
    };
    for _ in 0..rounds {
        attempts(0).await;
        let (t, a) =
            timed(addr, "owner", "/verify/confirm", &fp, json!({"purpose":"contact_email","target":"first@example.com","code":"111111"})).await;
        wrong.push(t);
        verdicts.push(a);
        attempts(10).await;
        let (t, a) =
            timed(addr, "owner", "/verify/confirm", &fp, json!({"purpose":"contact_email","target":"first@example.com","code":"333333"})).await;
        locked.push(t);
        verdicts.push(a);
        let (t, a) = timed(addr, "owner", "/verify/confirm", &fp, json!({"purpose":"contact_phone","target":"+821055550000","code":"111111"})).await;
        absent.push(t);
        verdicts.push(a);
    }
    assert!(
        verdicts.iter().all(|v| v["ok"] == false && v["code"] == "WIRE.VERIFICATION_FAILED" && v["msg"] == verdicts[0]["msg"]),
        "confirm fails one way"
    );
    assert_indistinguishable("confirm", &mut [("wrong", wrong), ("locked", locked), ("absent", absent)]);
    f.server.shutdown().await.unwrap();
}

/// With the default floor no request answers faster than it, so what is left of the jitter is hidden under it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn verification_answers_never_come_back_faster_than_the_configured_floor() {
    let f = fixture_with(verification_setup(200)).await;
    let (addr, fp) = (f.addr, f.fp.clone());
    let mut seen = vec![];
    for (token, purpose, target) in
        [("owner", "contact_phone", "+821000000001"), ("owner", "contact_phone", "+821000000001"), ("other", "contact_email", "x@example.com")]
    {
        seen.push(timed(addr, token, "/verify/start", &fp, json!({"purpose":purpose,"target":target})).await.0);
    }
    seen.push(timed(addr, "owner", "/verify/confirm", &fp, json!({"purpose":"contact_phone","target":"+821000000001","code":"000000"})).await.0);
    seen.push(timed(addr, "owner", "/verify/confirm", &fp, json!({"purpose":"contact_email","target":"none@example.com","code":"000000"})).await.0);
    assert!(seen.iter().all(|t| *t >= Duration::from_millis(200)), "{seen:?}");
    assert!(seen.iter().all(|t| *t < Duration::from_millis(1200)), "the floor adds a fixed wait, not an open-ended one: {seen:?}");
    // Routes that are not part of the enumeration surface are not slowed.
    let (status, _) = timed(addr, "owner", "/verify/status", &fp, json!({})).await;
    assert!(status < Duration::from_millis(200), "{status:?}");
    f.server.shutdown().await.unwrap();
}

/// The comparison is not vacuous: a path that is 40 ms slower than the others is reported.
#[test]
#[should_panic(expected = "a request's path can be read from its latency")]
fn the_latency_comparison_detects_a_slower_path() {
    let ms = |n: u64| (0..9).map(|_| Duration::from_millis(n)).collect::<Vec<_>>();
    assert_indistinguishable("synthetic-slower-path", &mut [("fast", ms(30)), ("also fast", ms(31)), ("slow", ms(70))]);
}

/// The measurement is not vacuous on the real stack. A deferred constraint trigger on the delivery table sleeps 80 ms, and only a request
/// that really commits a delivery fires it: the destination nobody holds. The two suppressed paths roll their savepoint back, so their
/// queued trigger event is dropped, exactly the kind of asymmetry the equal-path design exists to prevent. The comparison that passes on
/// the untouched server must flag this one, and pass again once the trigger is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slowed_real_path_is_flagged_by_the_same_measurement_and_clears_when_the_slowdown_is_removed() {
    let f = fixture_with(verification_setup(0)).await;
    prepare_start_paths(&f).await;
    let rounds = timing_rounds().min(60);
    let infra = &f.infra;
    f.db.batch_execute(&format!(
        "CREATE FUNCTION {infra}.slow_commit() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(0.08); RETURN NULL; END $$; \
         CREATE CONSTRAINT TRIGGER slow_commit AFTER INSERT ON {infra}.aip_verification_deliveries DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION {infra}.slow_commit();"
    ))
    .await
    .unwrap();
    let (fresh, taken, throttled, _) = measure_start(&f, rounds, 10_000).await;
    let slowed = assess("start-with-slowed-fresh-path", &mut [("fresh", fresh.clone()), ("taken", taken), ("throttled", throttled)]);
    let (mut fresh_sorted, mut other) = (fresh, vec![]);
    other.extend(slowed.groups.iter().filter(|g| g["path"] != "fresh").map(|g| g["medianMs"].as_f64().unwrap()));
    let fresh_median = ms(median(&mut fresh_sorted));
    record(&slowed, json!({"control": "slowed", "injectedMs": 80, "freshMedianMs": fresh_median, "otherMediansMs": other}));
    assert!(!slowed.passed, "an 80 ms slowdown of one path went unnoticed: {:?}", slowed.groups);
    assert!(
        other.iter().all(|m| fresh_median - m >= 60.0),
        "the slowdown landed on the fresh path only: fresh {fresh_median:.1} ms, others {other:?}"
    );
    f.db.batch_execute(&format!("DROP TRIGGER slow_commit ON {infra}.aip_verification_deliveries; DROP FUNCTION {infra}.slow_commit();"))
        .await
        .unwrap();
    let (fresh, taken, throttled, _) = measure_start(&f, rounds, 20_000).await;
    let cleared = assess("start-after-the-slowdown-is-removed", &mut [("fresh", fresh), ("taken", taken), ("throttled", throttled)]);
    record(&cleared, json!({"control": "removed"}));
    assert!(cleared.passed, "{:?}", cleared.failure);
    f.server.shutdown().await.unwrap();
}

/// The local Mailpit of CI (or of a developer's container): its HTTP API address and its SMTP relay. CI sets `AIP_REQUIRE_MAILPIT`, so a
/// missing sink fails there instead of skipping the proof.
fn mailpit() -> Option<(String, std::net::SocketAddr)> {
    match (std::env::var("AIP_MAILPIT_URL"), std::env::var("AIP_MAILPIT_SMTP")) {
        (Ok(http), Ok(smtp)) => Some((http.trim_end_matches('/').to_string(), smtp.parse().expect("AIP_MAILPIT_SMTP is host:port"))),
        _ => {
            assert!(std::env::var_os("AIP_REQUIRE_MAILPIT").is_none(), "AIP_REQUIRE_MAILPIT is set but AIP_MAILPIT_URL and AIP_MAILPIT_SMTP are not");
            eprintln!("AIP_MAILPIT_URL / AIP_MAILPIT_SMTP not set: Mailpit delivery proof skipped");
            None
        }
    }
}

async fn mailpit_messages_to(http: &str, address: &str) -> Vec<Value> {
    let client = reqwest::Client::new();
    let found: Value =
        client.get(format!("{http}/api/v1/search")).query(&[("query", format!("to:\"{address}\""))]).send().await.unwrap().json().await.unwrap();
    let mut out = vec![];
    for summary in found["messages"].as_array().cloned().unwrap_or_default() {
        let id = summary["ID"].as_str().unwrap();
        out.push(client.get(format!("{http}/api/v1/message/{id}")).send().await.unwrap().json::<Value>().await.unwrap());
    }
    out
}

/// SEC-13 delivery through the strongest substitute for a real provider: the code leaves the server in a Standard-Webhooks-signed POST,
/// the reference gateway verifies the signature and hands it over SMTP to a real Mailpit, and the test reads it from the mailbox through
/// Mailpit's API, the way a person reads their mail, and confirms with it. A relay that refuses makes the delivery UNKNOWN (so the operator
/// can retry it), never delivered, and the start answer stays the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_verification_code_reaches_a_mailbox_over_smtp_and_confirms_and_a_refusing_relay_is_not_a_delivery() {
    let Some((http, smtp)) = mailpit() else { return };
    let address = format!(
        "res3-{}-{}@example.test",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    );
    {
        let f = fixture_with(Setup { mail_relay: Some(smtp), ..verification_setup(0) }).await;
        let started = post_as(f.addr, "owner", "/verify/start", &f.fp, json!({"purpose":"contact_email","target":address}), &[]).await;
        assert_eq!(started["accepted"], true, "{started}");
        assert!(!started.to_string().contains("code\":\""), "the start answer never carries the code: {started}");
        let mut mail = vec![];
        for _ in 0..80 {
            mail = mailpit_messages_to(&http, &address).await;
            if !mail.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        assert_eq!(mail.len(), 1, "exactly one message reached the mailbox of {address}");
        let message = &mail[0];
        assert_eq!(message["Subject"], "Your verification code");
        assert_eq!(message["From"]["Address"], "no-reply@aip.test");
        assert_eq!(message["To"][0]["Address"], address);
        let text = message["Text"].as_str().unwrap();
        let code: String = text.split("code is ").nth(1).expect("the mail names the code").chars().take_while(char::is_ascii_digit).collect();
        assert_eq!(code.len(), 6, "{text}");
        assert_eq!(f.gateway.received.lock().unwrap()[0]["code"], code.as_str(), "the mailbox holds the code the server issued");
        assert_eq!(f.gateway.bad_signatures.load(std::sync::atomic::Ordering::SeqCst), 0);
        let confirmed =
            post_as(f.addr, "owner", "/verify/confirm", &f.fp, json!({"purpose":"contact_email","target":address,"code":code}), &[]).await;
        assert_eq!(confirmed["verified"], true, "the code read from the mailbox verifies the destination: {confirmed}");
        let mut state = String::new();
        for _ in 0..50 {
            state =
                f.db.query_one(&format!("SELECT state FROM {}.aip_verification_deliveries ORDER BY id LIMIT 1", f.infra), &[]).await.unwrap().get(0);
            if state == "SENT" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(state, "SENT");
        f.server.shutdown().await.unwrap();
    }

    // A relay that is not there: the gateway cannot hand the mail over and answers 502, which is not a definite refusal, so the delivery
    // is UNKNOWN for the operator to resolve. The caller still sees the same accepted answer.
    let dead = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    };
    let nobody = format!("res3-nobody-{}@example.test", std::process::id());
    let f = fixture_with(Setup { mail_relay: Some(dead), ..verification_setup(0) }).await;
    let started = post_as(f.addr, "owner", "/verify/start", &f.fp, json!({"purpose":"contact_email","target":nobody}), &[]).await;
    assert_eq!(started["accepted"], true, "{started}");
    let mut state = String::new();
    for _ in 0..80 {
        state = f.db.query_one(&format!("SELECT state FROM {}.aip_verification_deliveries ORDER BY id LIMIT 1", f.infra), &[]).await.unwrap().get(0);
        if state == "UNKNOWN" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(state, "UNKNOWN", "a delivery the relay refused is not reported as sent");
    assert!(mailpit_messages_to(&http, &nobody).await.is_empty(), "nothing reached the mailbox");
    f.server.shutdown().await.unwrap();
}
