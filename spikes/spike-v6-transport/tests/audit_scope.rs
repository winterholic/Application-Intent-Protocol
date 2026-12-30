//! SEC-11: the audit row of a transition follows the transaction it ran in, whoever ran it. An administrator's declared transition is
//! attributed to the administrator, a refused or rolled-back write extension leaves no row, and a job whose later external effect
//! fails keeps exactly the audit row of the transition that really committed, keyed to the effect journal.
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

/// The bearer token names the subject; each subject is bound to its own actor in `aip_principals`.
struct Auth {
    schema: String,
    iat: i64,
}
impl Authenticator for Auth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.map_err(|_| AuthError::Unavailable)?;
            let actor: i64 = db
                .query_opt(&format!("SELECT actor_id FROM {}.aip_principals WHERE issuer='test' AND subject=$1", self.schema), &[&token])
                .await
                .map_err(|_| AuthError::Unavailable)?
                .ok_or(AuthError::BadSignature)?
                .get(0);
            let grant = DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id: actor, issued_at: self.iat, min_iat: 0 };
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

async fn settle(addr: std::net::SocketAddr, fp: &str, id: &str) -> Value {
    for _ in 0..400 {
        let status = post(addr, "customer", "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

type AuditRow = (Option<i64>, String, Option<String>, String, String, i64);

async fn audit_rows(db: &tokio_postgres::Client, table: &str) -> Vec<AuditRow> {
    db.query(&format!("SELECT actor_id,via,request_key,resource,transition,target_id FROM {table} ORDER BY id"), &[])
        .await
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4), r.get(5)))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn audit_rows_follow_the_actor_and_the_transaction_for_administrator_extension_and_external_effect_paths() {
    use aip_execution::integrations::{Broker, EndpointConfig};
    let schema = format!("aip_audit_scope_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(vec![schema.clone(), infra.clone()]);
    let audit = format!("{infra}.aip_audit");
    let facts = load_str(include_str!("fixtures/audit-scope.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    // Actor 1 is a customer, actor 2 an administrator (staff), both bound to their own subject.
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id,staff) VALUES(1,false),(2,true); \
         INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','customer',1),('test','admin',2); \
         INSERT INTO {schema}.\"order\"(id,member_id,paid) VALUES(11,1,false),(12,1,false),(13,1,false),(14,1,false),(15,1,false)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);

    // Provider that reads the request and drops the connection: the external effect ends UNKNOWN.
    let provider = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = provider.local_addr().unwrap();
    let provider_requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = provider_requests.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = provider.accept().await {
            let mut buffer = [0_u8; 4096];
            let _ = stream.read(&mut buffer).await;
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            stream.set_zero_linger().unwrap();
            drop(stream);
        }
    });
    let broker = Broker::new(vec![EndpointConfig {
        name: "crm".into(),
        url: format!("http://{address}/crm"),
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
    }])
    .unwrap();
    let server = listen_with_infrastructure(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        aip_test_support::test_database_url!().into(),
        Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/audit-scope").into() }),
        ServerOptions::default(),
        true,
        Arc::new(Auth { schema: schema.clone(), iat }),
        Some(DeploymentFence::new(schema.clone(), digest).unwrap()),
        Some(Arc::new(broker)),
        false,
        Infrastructure::default(),
    )
    .await
    .unwrap();
    let addr = server.address;
    let row = |actor: i64, via: &str, key: &str, transition: &str, target: i64| -> AuditRow {
        (Some(actor), via.into(), Some(key.into()), "Order".into(), transition.into(), target)
    };
    let mut expected: Vec<AuditRow> = Vec::new();

    // Administrator: the declared administrator transition changes the customer's order, and the row names the administrator (not the
    // order owner) with the request key. The customer cannot use the administrator transition: refused, nothing recorded.
    let refused =
        post(addr, "customer", "/apply", &fp, json!({"key":"staff-11","request":{"apply":"Order.payForCustomer","target":{"ids":[11]}}})).await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(audit_rows(&db, &audit).await, expected, "a refused administrator transition leaves no row");
    let staff = post(addr, "admin", "/apply", &fp, json!({"key":"staff-11","request":{"apply":"Order.payForCustomer","target":{"ids":[11]}}})).await;
    assert_eq!(staff["changed"], json!([11]), "{staff}");
    expected.push(row(2, "apply", "staff-11", "payForCustomer", 11));
    assert_eq!(audit_rows(&db, &audit).await, expected);
    // The owner's own transition is attributed to the owner; a replay of the administrator's key adds nothing.
    let own = post(addr, "customer", "/apply", &fp, json!({"key":"own-12","request":{"apply":"Order.pay","target":{"ids":[12]}}})).await;
    assert_eq!(own["changed"], json!([12]), "{own}");
    expected.push(row(1, "apply", "own-12", "pay", 12));
    let replay = post(addr, "admin", "/apply", &fp, json!({"key":"staff-11","request":{"apply":"Order.payForCustomer","target":{"ids":[11]}}})).await;
    assert_eq!(replay["replayed"], true, "{replay}");
    assert_eq!(audit_rows(&db, &audit).await, expected);

    // Rolled-back extension: the transition ran inside the extension's transaction, then the extension failed. Neither the row nor
    // its audit row exists, and repeating the failed request does not leave one either.
    for attempt in 0..2 {
        let failed =
            post(addr, "customer", "/apply", &fp, json!({"key":"ext-13","request":{"extension":"Order.payThenFail","input":{"id":13}}})).await;
        assert_eq!(failed["ok"], false, "attempt {attempt}: {failed}");
        let paid: bool = db.query_one(&format!("SELECT paid FROM {schema}.\"order\" WHERE id=13"), &[]).await.unwrap().get(0);
        assert!(!paid, "attempt {attempt}: the failed extension must not leave the transition");
        assert_eq!(audit_rows(&db, &audit).await, expected, "attempt {attempt}: no audit row for a rolled-back extension");
    }

    // External effect: the job commits its transition, then the provider effect ends unknown and the job fails. The committed transition
    // keeps exactly one audit row keyed to its journal entry; the unknown http effect has none, and nothing is resent or recorded later.
    let queued = post(addr, "customer", "/jobs/enqueue", &fp, json!({"operation":"payThenCall","input":{"id":14},"key":"job-14","delayMs":0})).await;
    let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("enqueue: {queued}")).to_string();
    let status = settle(addr, &fp, &id).await;
    assert_eq!(status["run"]["state"], "FAILED", "{status}");
    assert_eq!(status["run"]["error"], "WIRE.EFFECT_UNKNOWN", "{status}");
    let effects: Vec<(String, String)> = db
        .query(&format!("SELECT effect_key,state FROM {schema}.aip_effects WHERE run_id=$1::text::uuid ORDER BY effect_key"), &[&id])
        .await
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    let applied: Vec<&(String, String)> = effects.iter().filter(|(key, _)| key.starts_with("apply.")).collect();
    assert_eq!((applied.len(), applied[0].1.as_str()), (1, "SUCCEEDED"), "{effects:?}");
    assert!(effects.iter().any(|(key, state)| key.starts_with("http.") && state == "UNKNOWN"), "{effects:?}");
    expected.push(row(1, "job", &format!("{id}:{}", applied[0].0), "pay", 14));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(audit_rows(&db, &audit).await, expected);
    assert_eq!(provider_requests.load(std::sync::atomic::Ordering::SeqCst), 1, "an unknown mutation is not sent again");
    let paid: bool = db.query_one(&format!("SELECT paid FROM {schema}.\"order\" WHERE id=14"), &[]).await.unwrap().get(0);
    assert!(paid, "the committed transition stays committed, so its audit row is true");
    server.shutdown().await.unwrap();
}
