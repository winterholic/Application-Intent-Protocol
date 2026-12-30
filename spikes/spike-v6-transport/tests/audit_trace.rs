//! SEC-11: every audit row names the W3C trace of the request or job that made the change, and that trace is the one the OTLP
//! spans of the same request carry, so an operator can walk from a span to the row (and back) with one id.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    otlp::OtlpConfig,
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, ServerOptions, WorkerLang},
};
use std::{collections::HashMap, net::SocketAddr, sync::Mutex};
use std::{sync::Arc, time::Duration};
use tokio::net::TcpListener;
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
    post_with(addr, path, fp, &[], body).await
}

async fn post_with(addr: std::net::SocketAddr, path: &str, fp: &str, headers: &[&str], body: Value) -> Value {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    let extra: String = headers.iter().map(|h| format!("{h}\r\n")).collect();
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer owner\r\nx-aip-contract: {fp}\r\n{extra}content-length: {}\r\n\r\n{body}",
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
    for _ in 0..200 {
        let status = post(addr, "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

/// A minimal OTLP/HTTP collector that keeps the spans it receives.
struct Collector {
    addr: SocketAddr,
    spans: Arc<Mutex<Vec<Value>>>,
}

impl Collector {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let spans = Arc::new(Mutex::new(Vec::new()));
        let store = spans.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { break };
                let store = store.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut chunk = [0u8; 8192];
                    loop {
                        let Ok(n) = tokio::time::timeout(Duration::from_secs(3), socket.read(&mut chunk)).await.unwrap_or(Ok(0)) else { return };
                        if n == 0 {
                            return;
                        }
                        request.extend_from_slice(&chunk[..n]);
                        let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                        let head = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                        let length: usize =
                            head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
                        if request.len() >= end + 4 + length {
                            let text = String::from_utf8_lossy(&request[end + 4..end + 4 + length]).into_owned();
                            if head.contains("/v1/traces") {
                                if let Ok(value) = serde_json::from_str::<Value>(&text) {
                                    for resource in value["resourceSpans"].as_array().into_iter().flatten() {
                                        for scope in resource["scopeSpans"].as_array().into_iter().flatten() {
                                            store.lock().unwrap().extend(scope["spans"].as_array().cloned().unwrap_or_default());
                                        }
                                    }
                                }
                            }
                            let _ = socket.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}").await;
                            return;
                        }
                    }
                });
            }
        });
        Self { addr, spans }
    }

    async fn span_names_for(&self, trace_id: &str) -> Vec<String> {
        for _ in 0..80 {
            let names: Vec<String> = self
                .spans
                .lock()
                .unwrap()
                .iter()
                .filter(|s| s["traceId"] == trace_id)
                .filter_map(|s| s["name"].as_str().map(str::to_string))
                .collect();
            if !names.is_empty() {
                return names;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Vec::new()
    }
}

async fn audit_traces(db: &tokio_postgres::Client, table: &str) -> Vec<(String, Option<String>, Option<String>, i64)> {
    db.query(&format!("SELECT via, request_key, trace_id, target_id FROM {table} ORDER BY id"), &[])
        .await
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)))
        .collect()
}

fn is_trace_id(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) && value.bytes().any(|b| b != b'0')
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_audit_row_names_the_trace_of_its_request_or_job_and_the_otlp_spans_carry_the_same_id() {
    let schema = format!("aip_audtrace_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(vec![schema.clone(), infra.clone()]);
    let audit = format!("{infra}.aip_audit");
    let facts = load_str(include_str!("fixtures/audit.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1),(2); \
         INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1); \
         INSERT INTO {schema}.\"order\"(id,member_id,paid) VALUES(11,1,false),(12,1,false),(99,2,false)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let collector = Collector::start().await;
    let infrastructure = Infrastructure {
        otlp: Some(OtlpConfig { endpoint: format!("http://{}", collector.addr), headers: HashMap::new(), timeout_ms: 3000 }),
        ..Infrastructure::default()
    };
    let server = listen_with_infrastructure(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        aip_test_support::test_database_url!().into(),
        Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/audit").into() }),
        ServerOptions::default(),
        true,
        auth.clone(),
        Some(DeploymentFence::new(schema.clone(), digest.clone()).unwrap()),
        None,
        false,
        infrastructure,
    )
    .await
    .unwrap();
    let addr = server.address;

    // A job's data transitions carry the trace of the request that enqueued it, and that trace has the enqueue span.
    let job_trace = "4bf92f3577b34da6a3ce929d0e0e4821";
    let job_parent = format!("traceparent: 00-{job_trace}-00f067aa0ba902b7-01");
    let before = audit_traces(&db, &audit).await.len();
    let queued =
        post_with(addr, "/jobs/enqueue", &fp, &[&job_parent], json!({"operation":"settle","input":{"other":99},"key":"settle","delayMs":0})).await;
    let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("enqueue: {queued}")).to_string();
    let status = settle(addr, &fp, &id).await;
    assert_eq!(status["run"]["state"], "SUCCEEDED", "{status}");
    let rows: Vec<_> = audit_traces(&db, &audit).await.split_off(before);
    assert!(!rows.is_empty(), "the job changed rows");
    for row in &rows {
        assert_eq!((row.0.as_str(), row.2.as_deref()), ("job", Some(job_trace)), "{row:?}");
    }
    let job_rows = audit_traces(&db, &audit).await.len();
    let names = collector.span_names_for(job_trace).await;
    assert!(names.iter().any(|n| n.starts_with("HTTP ") || n.starts_with("JOB ")), "{names:?}");

    db.batch_execute(&format!(
        "INSERT INTO {schema}.\"order\"(id,member_id,paid) VALUES(13,1,false),(14,1,false),(15,1,false),(16,1,false),(17,1,false)"
    ))
    .await
    .unwrap();

    // A caller-supplied W3C trace id is the one the row records, and the exported span of that request has it too.
    let caller = "4bf92f3577b34da6a3ce929d0e0e4801";
    let parent = format!("traceparent: 00-{caller}-00f067aa0ba902b7-01");
    let applied = post_with(addr, "/apply", &fp, &[&parent], json!({"key":"pay-13","request":{"apply":"Order.pay","target":{"ids":[13]}}})).await;
    assert_eq!(applied["changed"], json!([13]), "{applied}");
    let rows = audit_traces(&db, &audit).await.split_off(job_rows);
    assert_eq!(rows, vec![("apply".into(), Some("pay-13".into()), Some(caller.into()), 13)]);
    let names = collector.span_names_for(caller).await;
    assert!(names.iter().any(|n| n == "HTTP apply"), "the audit row's trace must name an exported span: {names:?}");

    // Without a traceparent the server starts a trace; the row still has one, and it is the trace of that request's span.
    let applied = post(addr, "/apply", &fp, json!({"key":"pay-14","request":{"apply":"Order.pay","target":{"ids":[14]}}})).await;
    assert_eq!(applied["changed"], json!([14]), "{applied}");
    let generated = audit_traces(&db, &audit).await.pop().unwrap();
    let generated_trace = generated.2.expect("a request without traceparent still has a generated trace id");
    assert!(is_trace_id(&generated_trace), "{generated_trace}");
    assert_ne!(generated_trace, caller);
    assert!(!collector.span_names_for(&generated_trace).await.is_empty(), "the generated trace is the exported one");

    // An invalid or ambiguous traceparent is not trusted: a fresh trace is recorded instead of the supplied text.
    let bad = post_with(
        addr,
        "/apply",
        &fp,
        &["traceparent: 00-not-a-trace-01"],
        json!({"key":"pay-15","request":{"apply":"Order.pay","target":{"ids":[15]}}}),
    )
    .await;
    assert_eq!(bad["changed"], json!([15]), "{bad}");
    let doubled = [
        "traceparent: 00-4bf92f3577b34da6a3ce929d0e0e4802-00f067aa0ba902b7-01",
        "traceparent: 00-4bf92f3577b34da6a3ce929d0e0e4803-00f067aa0ba902b7-01",
    ];
    let two = post_with(addr, "/apply", &fp, &doubled, json!({"key":"pay-16","request":{"apply":"Order.pay","target":{"ids":[16]}}})).await;
    assert_eq!(two["changed"], json!([16]), "{two}");
    let traces = audit_traces(&db, &audit).await.split_off(job_rows);
    for row in &traces[2..] {
        let trace = row.2.as_deref().unwrap();
        assert!(is_trace_id(trace) && !trace.starts_with("4bf92f3577b34da6a3ce929d0e0e480"), "{row:?}");
    }

    // A write extension keeps the request's trace.
    let ext = "4bf92f3577b34da6a3ce929d0e0e4811";
    let ext_parent = format!("traceparent: 00-{ext}-00f067aa0ba902b7-01");
    let extension =
        post_with(addr, "/apply", &fp, &[&ext_parent], json!({"key":"now-17","request":{"extension":"Order.payNow","input":{"id":17}}})).await;
    assert_eq!(extension["output"], json!({"id":17}), "{extension}");
    let traces = audit_traces(&db, &audit).await;
    assert_eq!(traces.last().unwrap(), &("extension".to_string(), Some("now-17".to_string()), Some(ext.to_string()), 17));

    // The trace id is as immutable as the rest of the row.
    let edit = db.execute(&format!("UPDATE {audit} SET trace_id = 'x'"), &[]).await.unwrap_err();
    assert_eq!(edit.code().map(|c| c.code()), Some("42501"), "{edit}");
    server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_audit_table_from_before_the_trace_column_is_upgraded_in_place_and_keeps_its_rows() {
    let schema = format!("aip_audold_{}", std::process::id());
    let _cleanup = SchemaCleanup(vec![schema.clone()]);
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    // The shape every earlier release installed: no trace_id, no operator, a mandatory target id.
    db.batch_execute(&format!(
        "CREATE SCHEMA {schema}; CREATE TABLE {schema}.aip_audit(id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, recorded_at timestamptz NOT NULL DEFAULT now(), \
         actor_id bigint, via text NOT NULL, request_key text, resource text NOT NULL, transition text NOT NULL, target_id bigint NOT NULL, \
         before jsonb NOT NULL, after jsonb NOT NULL, subject_id text, delegation_id bigint, redacted_at timestamptz, redaction_request bigint); \
         INSERT INTO {schema}.aip_audit(actor_id,via,request_key,resource,transition,target_id,before,after) VALUES(1,'apply','old','Order','pay',7,'{{}}','{{}}')"
    ))
    .await
    .unwrap();
    db.batch_execute(&spike_v3_write::audit_ddl(&schema)).await.unwrap();
    db.batch_execute(&spike_v3_write::audit_ddl(&schema)).await.expect("the upgrade is idempotent");
    let old = db.query_one(&format!("SELECT trace_id, operator, target_id FROM {schema}.aip_audit WHERE request_key='old'"), &[]).await.unwrap();
    assert_eq!((old.get::<_, Option<String>>(0), old.get::<_, Option<String>>(1), old.get::<_, Option<i64>>(2)), (None, None, Some(7)));
    // A row without a target (an operator command) is now allowed.
    db.execute(&format!("INSERT INTO {schema}.aip_audit(via,resource,transition,before,after,trace_id,operator) VALUES('operator','Order','$x','{{}}','{{}}','{}','ops')", "a".repeat(32)), &[])
        .await
        .unwrap();
}
