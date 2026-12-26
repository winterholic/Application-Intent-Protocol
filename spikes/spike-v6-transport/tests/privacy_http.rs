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
                }
            });
        });
        let _ = cleanup.join();
    }
}

const SECRET: &[u8] = b"gateway-signing-secret-0123456789";

/// A token is the subject of a bound principal; the actor comes from the principal table.
struct Auth {
    schema: String,
    iat: i64,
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
async fn gateway() -> (Gateway, u16) {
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
                if sig.is_some() && sig == expected {
                    state.received.lock().unwrap().push(serde_json::from_str(body).unwrap());
                } else {
                    state.bad_signatures.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                let status = state.status.load(std::sync::atomic::Ordering::SeqCst);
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
    let guard = SERIAL.lock().await;
    let schema = format!("aip_priv_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let cleanup = SchemaCleanup(vec![schema.clone(), infra.clone()]);
    let facts = load_str(include_str!("fixtures/audit.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1),(2),(3); \
         INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1),('test','other',2),('test','third',3); \
         INSERT INTO {schema}.\"order\"(id,member_id,paid) VALUES(11,1,false),(21,2,false),(22,2,false),(31,3,false); \
         CREATE SCHEMA IF NOT EXISTS {infra}; {}",
        spike_v3_write::audit_ddl(&infra)
    ))
    .await
    .unwrap();
    db.batch_execute(&privacy::privacy_ddl(&infra)).await.unwrap();
    let (gateway, port) = gateway().await;
    let purpose = |floor: u32| format!(r#"{{"ttl_secs":600,"max_attempts":3,"resend_floor_secs":{floor},"code_digits":6}}"#);
    let config: PrivacyConfig = serde_json::from_value(json!({
        "verification": {"purposes": {"contact_email": serde_json::from_str::<Value>(&purpose(2)).unwrap(), "contact_phone": serde_json::from_str::<Value>(&purpose(0)).unwrap()},
                         "delivery": {"url": format!("http://127.0.0.1:{port}/hook"), "secret_env": "UNUSED_IN_TEST", "timeout_ms": 2000, "max_attempts": 3}},
        "consent": {"purposes": {"marketing": {"versions": ["v1", "v2"]}}},
        "export": {"ttl_secs": 3600, "reads": [{"name": "orders", "query": {"read": "Order", "select": ["id", "paid"]}}]},
        "erase": {"resources": [{"resource": "Order", "owner_field": "member", "disposition": "delete"}]}
    }))
    .unwrap();
    config.validate().unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let infrastructure =
        Infrastructure { privacy: Some(Arc::new(PrivacyRuntime { config, delivery_secret: Some(SECRET.to_vec()) })), ..Infrastructure::default() };
    let server = listen_with_infrastructure(
        facts,
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        aip_test_support::test_database_url!().into(),
        Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/audit").into() }),
        ServerOptions::default(),
        true,
        auth,
        Some(DeploymentFence::new(schema.clone(), digest).unwrap()),
        None,
        false,
        infrastructure,
    )
    .await
    .unwrap();
    let addr = server.address;
    Fixture { schema, infra, db, fp, addr, server, gateway, _cleanup: cleanup, _serial: guard }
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
    let ctx = privacy::EraseContext { schema, infra, facts: &facts, config: &config };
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
