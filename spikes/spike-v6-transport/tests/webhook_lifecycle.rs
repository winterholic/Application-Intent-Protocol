//! HTTP-12 outbound webhook operations: signing-secret rotation with dual signatures, delivery metrics, and the race between a
//! subscriber being deactivated and a fan-out that already listed it.
use aip_execution::integrations::{standard_webhook_signature, Broker, WebhookSenderConfig};
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, ServerOptions, WorkerLang},
};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const NEW_SECRET: &[u8] = b"subscriber-signing-secret-new";
const OLD_SECRET: &[u8] = b"subscriber-signing-secret-old";

struct SchemaCleanup(String);
impl Drop for SchemaCleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        let cleanup = std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                    let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                }
            });
        });
        let _ = cleanup.join();
    }
}

struct Auth {
    schema: String,
    iat: i64,
}
impl Authenticator for Auth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let grant = DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id: 1, issued_at: self.iat, min_iat: 0 };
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

async fn post(addr: std::net::SocketAddr, path: &str, fp: &str, body: Value) -> Value {
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    let body = body.to_string();
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer owner\r\nx-aip-contract: {fp}\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .expect("send");
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(8), stream.read_to_end(&mut out)).await.expect("response in time").expect("read");
    serde_json::from_str(String::from_utf8(out).expect("utf-8").split_once("\r\n\r\n").expect("head and body").1).expect("json body")
}

async fn settle(addr: std::net::SocketAddr, fp: &str, event: &str, operation: &str) -> (String, Value) {
    let queued = post(addr, "/jobs/enqueue", fp, json!({"operation":operation,"input":{"event":event},"key":event,"delayMs":0})).await;
    let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("enqueue: {queued}")).to_string();
    for _ in 0..400 {
        let status = post(addr, "/jobs/status", fp, json!({"id":id})).await;
        let state = status["run"]["state"].as_str().unwrap_or("").to_string();
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&state.as_str()) {
            let output = post(addr, "/jobs/result", fp, json!({"id":id})).await["output"].clone();
            return (state, output);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

async fn scrape(addr: std::net::SocketAddr) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    stream.write_all(b"GET /metrics HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer scrape-token\r\n\r\n").await.expect("send");
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut out)).await;
    String::from_utf8_lossy(&out).to_string()
}

fn outbound(text: &str, outcome: &str) -> u64 {
    let needle = format!("aip_webhook_outbound_total{{outcome=\"{outcome}\"}} ");
    text.lines().find_map(|line| line.strip_prefix(&needle)).and_then(|n| n.trim().parse().ok()).unwrap_or(0)
}

/// What a subscriber saw: request target, and for each `v1,` entry whether it verifies under the old and the new secret.
#[derive(Clone, Debug)]
struct Seen {
    target: String,
    signatures: Vec<(bool, bool)>,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn outbound_secret_rotation_signs_twice_and_a_deactivation_race_is_bounded() {
    let schema = format!("aip_webhook_life_{}", std::process::id());
    sqlgen::try_set_schema(&schema).expect("schema");
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/webhook-lifecycle.aip"), Form::A).expect("definition").execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.expect("init");
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.expect("db");
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1)"
    ))
    .await
    .expect("seed");
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.expect("clock").get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);

    // A subscriber that reports, for every signature entry, which secret verifies it. It answers 204 when `/old/` or `/new/` verifies
    // under the secret it still holds and 500 otherwise. Hitting `/ok/1` the first time after `arm` deactivates subscription 2 first,
    // which is the deactivation committing while a fan-out is mid-flight.
    let receiver = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = receiver.local_addr().expect("address").port();
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Seen>::new()));
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (log, trip, schema_name) = (seen.clone(), armed.clone(), schema.clone());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = receiver.accept().await {
            let mut raw = Vec::new();
            let mut buffer = [0_u8; 8192];
            loop {
                let n = stream.read(&mut buffer).await.unwrap_or(0);
                raw.extend_from_slice(&buffer[..n]);
                let text = String::from_utf8_lossy(&raw).to_string();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length: usize = head
                        .lines()
                        .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length: ").map(|v| v.trim().parse().unwrap_or(0)))
                        .unwrap_or(0);
                    if body.len() >= length {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&raw).to_string();
            let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
            let header = |name: &str| {
                head.lines().find_map(|line| line.split_once(": ").filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.to_string()))
            };
            let target = head.lines().next().unwrap_or("").to_owned();
            let mut signatures = Vec::new();
            if let (Some(id), Some(timestamp), Some(value)) =
                (header("webhook-id"), header("webhook-timestamp").and_then(|t| t.parse::<u64>().ok()), header("webhook-signature"))
            {
                for entry in value.split(' ') {
                    let Some(signature) = entry.strip_prefix("v1,") else { continue };
                    signatures.push((
                        signature == standard_webhook_signature(OLD_SECRET, &id, timestamp, body.as_bytes()),
                        signature == standard_webhook_signature(NEW_SECRET, &id, timestamp, body.as_bytes()),
                    ));
                }
            }
            if target.starts_with("POST /ok/1") && trip.swap(false, std::sync::atomic::Ordering::SeqCst) {
                let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.expect("db");
                db.execute(&format!("UPDATE {schema_name}.subscription SET active=false WHERE id=2"), &[]).await.expect("deactivate");
            }
            // A subscriber that still holds only the old secret, and one that already switched to the new one.
            let holds_old = target.starts_with("POST /old/");
            let verified = signatures.iter().any(|(old, new)| if holds_old { *old } else { *new });
            let status = if verified { "204 No Content" } else { "500 Internal Server Error" };
            log.lock().expect("log").push(Seen { target, signatures });
            let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nconnection: close\r\ncontent-length: 0\r\n\r\n").as_bytes()).await;
        }
    });

    let start = |lang: WorkerLang, previous: Vec<Vec<u8>>| {
        let broker = Broker::new(vec![])
            .expect("broker")
            .with_webhooks(vec![WebhookSenderConfig {
                name: "subscribers".into(),
                secret: NEW_SECRET.to_vec(),
                previous_secrets: previous,
                timeout: Duration::from_secs(2),
                max_request_bytes: 4096,
                allow_loopback: true,
            }])
            .expect("webhook sender");
        listen_with_infrastructure(
            facts.clone(),
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().expect("address"),
            aip_test_support::test_database_url!().into(),
            Some(ReadExtensions { lang, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/webhook-lifecycle").into() }),
            ServerOptions::default(),
            false,
            auth.clone(),
            Some(DeploymentFence::new(schema.clone(), digest.clone()).expect("fence")),
            Some(Arc::new(broker)),
            false,
            Infrastructure { metrics_token: Some("scrape-token".into()), ..Default::default() },
        )
    };

    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let label = format!("{lang:?}").to_lowercase();
        let reset = |urls: [&str; 2]| {
            let sql = format!(
                "DELETE FROM {schema}.subscription; INSERT INTO {schema}.subscription(id,member_id,url,active) VALUES \
                 (1,1,'http://127.0.0.1:{port}/{}',true),(2,1,'http://127.0.0.1:{port}/{}',true)",
                urls[0], urls[1]
            );
            let db = &db;
            async move { db.batch_execute(&sql).await }
        };

        // Rotation window: the sender signs with the new secret and still with the old one. A subscriber that holds only the
        // old secret and one that already holds only the new secret both verify the same delivery.
        reset(["old/1", "new/2"]).await.expect("subscriptions");
        let server = start(lang, vec![OLD_SECRET.to_vec()]).await.expect("server");
        let before = outbound(&scrape(server.address).await, "delivered");
        let from = seen.lock().expect("log").len();
        let (state, output) = settle(server.address, &fp, &format!("rot-{label}"), "fanoutListed").await;
        assert_eq!((state.as_str(), &output), ("SUCCEEDED", &json!({"delivered":2,"skipped":0})), "{lang:?}");
        let rotated = seen.lock().expect("log")[from..].to_vec();
        assert_eq!(rotated.len(), 2, "{lang:?}: {rotated:?}");
        for hit in &rotated {
            assert_eq!(hit.signatures.len(), 2, "{lang:?}: one v1 entry per secret: {hit:?}");
            assert_eq!(hit.signatures[0], (false, true), "{lang:?}: newest secret first: {hit:?}");
            assert_eq!(hit.signatures[1], (true, false), "{lang:?}: retired secret second: {hit:?}");
        }
        assert_eq!(outbound(&scrape(server.address).await, "delivered"), before + 2, "{lang:?}: delivered counter");
        server.shutdown().await.expect("shutdown");

        // After retirement the sender signs once. The subscriber that never switched now fails verification, which is the
        // operator-visible signal that the old secret may not be dropped yet: the delivery is counted as failed.
        reset(["old/1", "new/2"]).await.expect("subscriptions");
        let server = start(lang, vec![]).await.expect("server");
        let failed_before = outbound(&scrape(server.address).await, "failed");
        let from = seen.lock().expect("log").len();
        let (state, _) = settle(server.address, &fp, &format!("ret-{label}"), "fanoutListed").await;
        assert_eq!(state, "FAILED", "{lang:?}: a subscriber still on the old secret rejects a single new signature");
        let retired = seen.lock().expect("log")[from..].to_vec();
        assert!(retired.iter().all(|hit| hit.signatures == vec![(false, true)]), "{lang:?}: exactly one signature: {retired:?}");
        assert!(outbound(&scrape(server.address).await, "failed") > failed_before, "{lang:?}: failed counter");
        server.shutdown().await.expect("shutdown");

        // Deactivation race. Subscription 2 is deactivated (committed) while the fan-out is already sending to subscription 1.
        reset(["ok/1", "ok/2"]).await.expect("subscriptions");
        let server = start(lang, vec![]).await.expect("server");
        armed.store(true, std::sync::atomic::Ordering::SeqCst);
        let from = seen.lock().expect("log").len();
        let (state, output) = settle(server.address, &fp, &format!("race-listed-{label}"), "fanoutListed").await;
        assert_eq!((state.as_str(), &output), ("SUCCEEDED", &json!({"delivered":2,"skipped":0})), "{lang:?}");
        let listed = seen.lock().expect("log")[from..].iter().map(|hit| hit.target.clone()).collect::<Vec<_>>();
        assert!(
            listed.iter().any(|target| target.starts_with("POST /ok/2")),
            "{lang:?}: a fan-out that already listed the subscriber still sends once after the deactivation committed (documented window): {listed:?}"
        );
        // The re-reading fan-out honours the deactivation that committed before its send.
        db.batch_execute(&format!("UPDATE {schema}.subscription SET active=true WHERE id=2")).await.expect("reactivate");
        armed.store(true, std::sync::atomic::Ordering::SeqCst);
        let from = seen.lock().expect("log").len();
        let (state, output) = settle(server.address, &fp, &format!("race-checked-{label}"), "fanoutChecked").await;
        assert_eq!((state.as_str(), &output), ("SUCCEEDED", &json!({"delivered":1,"skipped":1})), "{lang:?}");
        let checked = seen.lock().expect("log")[from..].iter().map(|hit| hit.target.clone()).collect::<Vec<_>>();
        assert!(checked.iter().all(|target| !target.starts_with("POST /ok/2")), "{lang:?}: nothing was sent after the deactivation: {checked:?}");
        // A deactivated subscriber receives nothing from later events either way.
        let from = seen.lock().expect("log").len();
        let (_, output) = settle(server.address, &fp, &format!("after-{label}"), "fanoutListed").await;
        assert_eq!(output, json!({"delivered":1,"skipped":0}), "{lang:?}");
        assert!(seen.lock().expect("log")[from..].iter().all(|hit| !hit.target.starts_with("POST /ok/2")), "{lang:?}");
        server.shutdown().await.expect("shutdown");
    }
}
