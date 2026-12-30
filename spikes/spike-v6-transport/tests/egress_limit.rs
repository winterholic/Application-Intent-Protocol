//! HTTP-11: operator-declared outbound rate limits of named HTTP integrations on PostgreSQL. A call over the limit is not
//! sent and is journaled as a certain, repeatable refusal; the counters are shared by every instance of the database.
use aip_execution::egress::{EgressLimits, EgressRate, EgressWindow};
use aip_execution::integrations::{Broker, EndpointConfig, Error};
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    egress::PgEgressLimiter,
    infrastructure::Infrastructure,
    pool::{ConnectionPool, PoolOptions},
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, ServerOptions, WorkerLang},
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

static SCHEMA_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

struct Auth {
    schema: String,
    iat: i64,
}
impl Authenticator for Auth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let actor_id = if token == "other" { 2 } else { 1 };
            let grant = DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id, issued_at: self.iat, min_iat: 0 };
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

async fn post(addr: std::net::SocketAddr, token: &str, path: &str, fp: &str, body: Value) -> Value {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer {token}\r\nx-aip-contract: {fp}\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(8), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    serde_json::from_str(String::from_utf8(out).unwrap().split_once("\r\n\r\n").unwrap().1).unwrap()
}

async fn settle(addr: std::net::SocketAddr, token: &str, fp: &str, id: &str) -> Value {
    for _ in 0..400 {
        let status = post(addr, token, "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

/// A provider that answers 200 to everything and counts the requests that reach it.
async fn provider() -> (std::net::SocketAddr, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let counter = counter.clone();
            tokio::spawn(async move {
                let mut buffer = [0_u8; 4096];
                let _ = stream.read(&mut buffer).await;
                counter.fetch_add(1, Ordering::SeqCst);
                let _ =
                    stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: 2\r\n\r\n{}").await;
            });
        }
    });
    (address, seen)
}

fn endpoint(address: std::net::SocketAddr) -> EndpointConfig {
    EndpointConfig {
        name: "crm".into(),
        url: format!("http://127.0.0.1:{}/crm", address.port()),
        method: "POST".into(),
        timeout: Duration::from_secs(2),
        max_request_bytes: 4096,
        max_response_bytes: 4096,
        secret_header: None,
        resolved: vec![address],
        allow_loopback: true,
        allow_private_networks: false,
        circuit_breaker: None,
        oauth: None,
        query: None,
    }
}

fn window(limit: u32, window: Duration) -> EgressWindow {
    EgressWindow { limit, window }
}

fn rate(limit: u32) -> EgressRate {
    EgressRate { sustained: window(limit, Duration::from_secs(60)), burst: None }
}

fn broker(address: std::net::SocketAddr, limits: EgressLimits) -> Broker {
    Broker::new(vec![endpoint(address)]).unwrap().with_egress_limits(vec![("crm".into(), limits)]).unwrap()
}

/// A shared-counter limiter on its own pool, the way one more server instance would have it.
async fn limiter_for(schema: &str, broker: &Broker) {
    let pool = Arc::new(ConnectionPool::new(aip_test_support::test_database_url!(), PoolOptions::default()).unwrap());
    assert!(broker.install_egress_limiter(Arc::new(PgEgressLimiter::new(pool, schema).unwrap())));
}

async fn counters(db: &tokio_postgres::Client, schema: &str) -> Vec<i64> {
    db.query(&format!("SELECT used FROM {schema}.aip_rate_limits ORDER BY used"), &[]).await.unwrap().iter().map(|row| row.get(0)).collect()
}

async fn storage(label: &str) -> (spike_v2_read::OwnedConnection, String, SchemaCleanup) {
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let schema = format!("aip_egress_{label}_{}", std::process::id());
    db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}")).await.unwrap();
    aip_execution::rate_limit::RateLimiter::new(&schema).unwrap().install(&*db).await.unwrap();
    (db, schema.clone(), SchemaCleanup(vec![schema]))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_calls_through_two_instances_never_exceed_one_shared_limit() {
    let (db, schema, _cleanup) = storage("race").await;
    let (address, received) = provider().await;
    // Two brokers with their own pools stand for two server instances of one deployment.
    let limits = EgressLimits { endpoint: Some(rate(5)), principal: None };
    let (first, second) = (Arc::new(broker(address, limits)), Arc::new(broker(address, limits)));
    limiter_for(&schema, &first).await;
    limiter_for(&schema, &second).await;
    let mut calls = Vec::new();
    for index in 0..24 {
        let broker = if index % 2 == 0 { first.clone() } else { second.clone() };
        calls.push(tokio::spawn(async move { broker.call_as("crm", &json!({}), None, Some("alice")).await }));
    }
    let (mut sent, mut refused) = (0, 0);
    for call in calls {
        match call.await.unwrap() {
            Ok(response) => {
                assert_eq!(response.status, 200);
                sent += 1;
            }
            Err(Error::RateLimited { retry_after_ms }) => {
                assert!((1..=60_000).contains(&retry_after_ms), "{retry_after_ms}");
                refused += 1;
            }
            Err(other) => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!((sent, refused), (5, 19));
    assert_eq!(received.load(Ordering::SeqCst), 5, "a refused call must never reach the provider");
    assert_eq!(counters(&db, &schema).await, vec![5], "exactly the admitted calls are counted");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refusal_in_one_bucket_leaves_every_other_bucket_uncounted() {
    let (db, schema, _cleanup) = storage("atomic").await;
    let (address, received) = provider().await;
    let limits = EgressLimits { endpoint: Some(rate(10)), principal: Some(rate(1)) };
    let broker = broker(address, limits);
    limiter_for(&schema, &broker).await;
    assert!(broker.call_as("crm", &json!({}), None, Some("alice")).await.is_ok());
    for _ in 0..3 {
        assert!(matches!(broker.call_as("crm", &json!({}), None, Some("alice")).await, Err(Error::RateLimited { .. })));
    }
    // The endpoint bucket counted the one call that was sent, not the three that the principal bucket refused.
    assert_eq!(counters(&db, &schema).await, vec![1, 1]);
    // Another principal still has its own bucket, until the endpoint-wide one is full.
    assert!(broker.call_as("crm", &json!({}), None, Some("bob")).await.is_ok());
    assert!(matches!(broker.call_as("crm", &json!({}), None, Some("bob")).await, Err(Error::RateLimited { .. })));
    assert_eq!(received.load(Ordering::SeqCst), 2);
    assert_eq!(counters(&db, &schema).await, vec![1, 1, 2]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_window_caps_a_short_spike_under_a_generous_sustained_rate() {
    let (_db, schema, _cleanup) = storage("burst").await;
    let (address, received) = provider().await;
    let rate = EgressRate { sustained: window(100, Duration::from_secs(60)), burst: Some(window(2, Duration::from_millis(700))) };
    let broker = broker(address, EgressLimits { endpoint: Some(rate), principal: None });
    limiter_for(&schema, &broker).await;
    assert!(broker.call("crm", &json!({})).await.is_ok());
    assert!(broker.call("crm", &json!({})).await.is_ok());
    assert!(matches!(broker.call("crm", &json!({})).await, Err(Error::RateLimited { retry_after_ms: 1..=700 })));
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(broker.call("crm", &json!({})).await.is_ok());
    assert_eq!(received.load(Ordering::SeqCst), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unreachable_counters_fail_closed_and_nothing_is_sent() {
    let (db, schema, _cleanup) = storage("closed").await;
    let (address, received) = provider().await;
    // No limiter installed at all.
    let bare = broker(address, EgressLimits { endpoint: Some(rate(5)), principal: None });
    assert_eq!(bare.call("crm", &json!({})).await.unwrap_err(), Error::RateLimitUnavailable);
    // A limiter whose table is gone.
    let broken = broker(address, EgressLimits { endpoint: Some(rate(5)), principal: None });
    limiter_for(&schema, &broken).await;
    db.batch_execute(&format!("DROP TABLE {schema}.aip_rate_limits")).await.unwrap();
    assert_eq!(broken.call("crm", &json!({})).await.unwrap_err(), Error::RateLimitUnavailable);
    // A lock held on the counter row longer than the limiter waits.
    aip_execution::rate_limit::RateLimiter::new(&schema).unwrap().install(&*db).await.unwrap();
    assert!(broken.call("crm", &json!({})).await.is_ok());
    let lock = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    lock.batch_execute(&format!("BEGIN; LOCK TABLE {schema}.aip_rate_limits IN ACCESS EXCLUSIVE MODE")).await.unwrap();
    assert_eq!(broken.call("crm", &json!({})).await.unwrap_err(), Error::RateLimitUnavailable);
    lock.batch_execute("ROLLBACK").await.unwrap();
    assert_eq!(received.load(Ordering::SeqCst), 1, "only the call that the counters admitted was sent");
}

/// The managed job path: the throttled call is journaled as a certain refusal that can be sent again under the same key,
/// not as an unknown or applied effect, and the provider never saw it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn throttled_job_effects_are_not_sent_and_are_journaled_as_repeatable_refusals_across_two_instances() {
    let _gate = SCHEMA_GATE.lock().await;
    let schema = format!("aip_job_egress_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(vec![schema.clone(), infra.clone()]);
    let facts = load_str(include_str!("fixtures/job-egress.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1),(2); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1),('test','other',2)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let (address, received) = provider().await;

    for lang in [WorkerLang::Node, WorkerLang::Python] {
        for (label, limits, expect_sent) in [
            ("endpoint", EgressLimits { endpoint: Some(rate(3)), principal: None }, 3),
            // Two principals with two jobs each: every principal sends one, the second job of each is throttled.
            ("principal", EgressLimits { endpoint: None, principal: Some(rate(1)) }, 2),
        ] {
            db.batch_execute(&format!("DELETE FROM {schema}.aip_effects; DELETE FROM {schema}.aip_jobs")).await.unwrap();
            // Each round starts with empty counters; the servers of the round install the table when they start.
            db.batch_execute(&format!("DROP SCHEMA IF EXISTS {infra} CASCADE")).await.unwrap();
            let tag = format!("{lang:?}-{label}").to_lowercase();
            let before = received.load(Ordering::SeqCst);
            let mut servers = Vec::new();
            for _ in 0..2 {
                servers.push(
                    listen_with_infrastructure(
                        facts.clone(),
                        IdWire::SafeNumber,
                        "127.0.0.1:0".parse().unwrap(),
                        aip_test_support::test_database_url!().into(),
                        Some(ReadExtensions { lang, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/job-egress").into() }),
                        ServerOptions::default(),
                        false,
                        auth.clone(),
                        Some(DeploymentFence::new(schema.clone(), digest.clone()).unwrap()),
                        Some(Arc::new(broker(address, limits))),
                        false,
                        Infrastructure::default(),
                    )
                    .await
                    .unwrap(),
                );
            }
            let mut runs = Vec::new();
            for index in 0..4 {
                let (token, server) = (if index % 2 == 0 { "owner" } else { "other" }, &servers[(index / 2) % 2]);
                let queued = post(
                    server.address,
                    token,
                    "/jobs/enqueue",
                    &fp,
                    json!({"operation":"ping","input":{},"key":format!("{tag}-{index}-a"),"delayMs":0}),
                )
                .await;
                runs.push((token, queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{tag}: {queued}")).to_string()));
                // A second job of the same principal on the other instance.
                let other = &servers[1 - (index / 2) % 2];
                let queued = post(
                    other.address,
                    token,
                    "/jobs/enqueue",
                    &fp,
                    json!({"operation":"ping","input":{},"key":format!("{tag}-{index}-b"),"delayMs":0}),
                )
                .await;
                runs.push((token, queued["run"]["id"].as_str().unwrap().to_string()));
            }
            let (mut sent, mut throttled) = (0, 0);
            for (token, id) in &runs {
                let status = settle(servers[0].address, token, &fp, id).await;
                assert_eq!(status["run"]["state"], "SUCCEEDED", "{tag}: {status}");
                let result = post(servers[0].address, token, "/jobs/result", &fp, json!({"id":id})).await;
                match result["output"]["code"].as_str().unwrap() {
                    "" => {
                        assert_eq!(result["output"]["status"], 200);
                        sent += 1;
                    }
                    "WIRE.INTEGRATION_RATE_LIMITED" => throttled += 1,
                    other => panic!("{tag}: unexpected code {other}: {result}"),
                }
            }
            let expected_throttled = runs.len() - expect_sent;
            assert_eq!((sent, throttled), (expect_sent, expected_throttled), "{tag}");
            assert_eq!(received.load(Ordering::SeqCst) - before, expect_sent, "{tag}: a throttled call must not reach the provider");
            let effects: Vec<(String, Value)> = db
                .query(&format!("SELECT state,coalesce(result,'null'::jsonb) FROM {schema}.aip_effects"), &[])
                .await
                .unwrap()
                .iter()
                .map(|row| (row.get(0), row.get(1)))
                .collect();
            let refusal = json!({"code":"WIRE.INTEGRATION_RATE_LIMITED","retryableHttp":true});
            assert_eq!(
                effects.iter().filter(|(state, result)| state == "FAILED" && *result == refusal).count(),
                expected_throttled,
                "{tag}: {effects:?}"
            );
            assert_eq!(effects.iter().filter(|(state, _)| state == "SUCCEEDED").count(), expect_sent, "{tag}: {effects:?}");
            assert!(effects.iter().all(|(state, _)| state == "FAILED" || state == "SUCCEEDED"), "{tag}: nothing UNKNOWN or PENDING: {effects:?}");
            for server in servers {
                server.shutdown().await.unwrap();
            }
        }
    }
}
