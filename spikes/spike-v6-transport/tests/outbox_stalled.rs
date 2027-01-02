//! D-9 B: a topic whose row cannot become a job is counted by `aip_outbox_route_failures_total` per topic and code, while a healthy
//! topic of the same relay is not, and the row stays waiting (delivery is unchanged). Real PostgreSQL and the real server.
use serde_json::{Value, json};
use spike_v1_fixture::{Form, load_str};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{DeploymentFence, ReadExtensions, ServerOptions, WorkerLang, listen_with_infrastructure},
    triggers::{OutboxHandler, ServicePrincipal, Triggers},
};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

struct SchemaCleanup(String);
impl Drop for SchemaCleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        let cleanup = std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
                    let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE; DROP SCHEMA IF EXISTS {infra} CASCADE")).await;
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
            if row.is_some_and(|r| r.get::<_, bool>(0) && r.get::<_, i64>(1) == g.min_iat) { Ok(()) } else { Err(AuthError::BadSignature) }
        })
    }
}

async fn post(addr: std::net::SocketAddr, path: &str, fp: &str, body: Value) -> Value {
    let mut stream = TcpStream::connect(addr).await.unwrap();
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
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(8), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    serde_json::from_str(String::from_utf8(out).unwrap().split_once("\r\n\r\n").unwrap().1).unwrap()
}

fn handlers(subject: &str) -> Arc<Triggers> {
    Arc::new(Triggers {
        outbox: vec![
            OutboxHandler {
                topic: "order.deferred".into(),
                operation: "fulfil".into(),
                principal: ServicePrincipal { issuer: "test".into(), subject: "svc-blocked".into(), tenant: None },
            },
            OutboxHandler {
                topic: "order.paid".into(),
                operation: "fulfil".into(),
                principal: ServicePrincipal { issuer: "test".into(), subject: subject.into(), tenant: None },
            },
        ],
        ..Default::default()
    })
}

const TOKEN: &str = "outbox-metrics-token-0123456789abcdef";

async fn scrape(addr: std::net::SocketAddr) -> String {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(format!("GET /metrics HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer {TOKEN}\r\nconnection: close\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(8), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    String::from_utf8(out).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_topic_that_cannot_accept_its_row_is_counted_per_topic_and_code_and_the_row_keeps_waiting() {
    let schema = format!("aip_outbox_stalled_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/outbox.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1),('test','svc-relay',1); \
         INSERT INTO {schema}.aip_principals(issuer,subject,actor_id,enabled) VALUES('test','svc-blocked',1,false)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    // Only the blocked topic has a row: its principal is disabled, so the relay cannot accept the job, tick after tick.
    db.batch_execute(&format!("INSERT INTO {schema}.\"order\"(id,member_id,paid,shipped) VALUES(31,1,false,false)")).await.unwrap();
    let server = listen_with_infrastructure(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        aip_test_support::test_database_url!().into(),
        Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/job-data").into() }),
        ServerOptions::default(),
        false,
        auth.clone(),
        Some(DeploymentFence::new(schema.clone(), digest.clone()).unwrap()),
        None,
        false,
        Infrastructure { triggers: handlers("svc-relay"), metrics_token: Some(TOKEN.into()), ..Default::default() },
    )
    .await
    .unwrap();
    let deferred = post(server.address, "/apply", &fp, json!({"key":"defer-31","request":{"apply":"Order.defer","target":{"ids":[31]}}})).await;
    assert_eq!(deferred["changed"], json!([31]), "{deferred}");

    let series = |metrics: &str, topic: &str| -> Vec<(String, f64)> {
        let prefix = format!("aip_outbox_route_failures_total{{topic=\"{topic}\",code=\"");
        metrics
            .lines()
            .filter_map(|line| {
                let rest = line.strip_prefix(&prefix)?;
                let (code, value) = rest.split_once("\"} ")?;
                Some((code.to_owned(), value.parse().ok()?))
            })
            .collect()
    };
    let mut metrics = String::new();
    let mut failures = Vec::new();
    for _ in 0..200 {
        metrics = scrape(server.address).await;
        failures = series(&metrics, "order.deferred");
        if failures.iter().any(|(_, count)| *count >= 2.0) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        !failures.is_empty() && failures.iter().all(|(code, _)| code.starts_with("WIRE.")),
        "the blocked topic is counted with a known code: {metrics}"
    );
    assert!(failures.iter().any(|(_, count)| *count >= 2.0), "the relay retries every tick, so the count keeps growing: {metrics}");
    assert!(series(&metrics, "order.paid").is_empty(), "the healthy topic has no failure: {metrics}");
    assert!(metrics.contains("# TYPE aip_outbox_route_failures_total counter"), "{metrics}");

    // Delivery is unchanged: the row is still waiting, no job and no dispatch record exist for it.
    let waiting: i64 = db
        .query_one(
            &format!("SELECT count(*) FROM {schema}.aip_outbox o WHERE o.topic='order.deferred' AND NOT EXISTS (SELECT 1 FROM {infra}.aip_outbox_dispatch d WHERE d.outbox_id=o.id)"),
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let jobs: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.aip_jobs"), &[]).await.unwrap().get(0);
    assert_eq!((waiting, jobs), (1, 0));
    server.shutdown().await.unwrap();
}
