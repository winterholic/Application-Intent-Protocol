//! APP-08: an actor-only application (no business table) imports a report from an outbound provider in managed jobs, parses it and
//! publishes the result as a managed file, across retries. The provider is a loopback fixture. The test measures what a retry costs
//! and what it leaves behind: provider calls per attempt (one effect key per attempt, journaled), the output file stored once under
//! its stable key, the principal's file quota charged once, no output after a refusal, no output readable by another principal, and
//! what stays behind when the job finally gives up.
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, ServerOptions, WorkerLang},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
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

/// Loopback provider: `daily*` answers 503 to its first request and a report afterwards, `bad*` always answers a malformed report.
/// Every request is counted per topic, so the test can compare provider calls with job attempts.
fn start_provider(counts: Arc<Mutex<HashMap<String, usize>>>) -> std::net::SocketAddr {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let counts = counts.clone();
            tokio::spawn(async move {
                let mut buffer = Vec::new();
                let mut chunk = [0_u8; 2048];
                loop {
                    let n = stream.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buffer.extend_from_slice(&chunk[..n]);
                    if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buffer[..at]).to_lowercase();
                        let length: usize = head
                            .split("content-length:")
                            .nth(1)
                            .and_then(|r| r.split("\r\n").next())
                            .and_then(|v| v.trim().parse().ok())
                            .unwrap_or(0);
                        if buffer.len() >= at + 4 + length {
                            break;
                        }
                    }
                }
                let at = buffer.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                let request: Value = serde_json::from_slice(&buffer[at..]).unwrap_or(Value::Null);
                let topic = request["topic"].as_str().unwrap_or("").to_owned();
                let seen = {
                    let mut counts = counts.lock().unwrap();
                    let entry = counts.entry(topic.clone()).or_insert(0);
                    *entry += 1;
                    *entry
                };
                let (status, body) = if topic.starts_with("daily") && seen == 1 {
                    ("503 Service Unavailable", "{}".to_owned())
                } else if topic.starts_with("daily") {
                    ("200 OK", json!({"items":[{"sku":"a","qty":2,"price":10},{"sku":"b","qty":1,"price":5}]}).to_string())
                } else {
                    ("200 OK", json!({"items":[{"sku":"a","qty":"x","price":1}]}).to_string())
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
    address
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn actor_only_app_imports_from_a_provider_in_managed_jobs_with_bounded_cost_and_clean_retries() {
    use aip_execution::integrations::{Broker, EndpointConfig};
    let schema = format!("aip_job_provider_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/job-provider.aip"), Form::A).unwrap().execution;
    assert!(facts["resources"].as_object().is_none_or(|resources| resources.keys().all(|name| name == "principal")), "{}", facts["resources"]);
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.aip_actors VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1),('test','other',1)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let counts: Arc<Mutex<HashMap<String, usize>>> = Arc::default();
    let provider = start_provider(counts.clone());
    let calls = |topic: &str| counts.lock().unwrap().get(topic).copied().unwrap_or(0);

    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let label = format!("{lang:?}").to_lowercase();
        let broker = Broker::new(vec![EndpointConfig {
            name: "provider".into(),
            url: format!("http://127.0.0.1:{}/report", provider.port()),
            method: "POST".into(),
            timeout: Duration::from_secs(2),
            max_request_bytes: 4096,
            max_response_bytes: 4096,
            secret_header: None,
            resolved: vec![provider],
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
            Some(ReadExtensions { lang, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/job-provider").into() }),
            ServerOptions::default(),
            false,
            auth.clone(),
            Some(DeploymentFence::new(schema.clone(), digest.clone()).unwrap()),
            Some(Arc::new(broker)),
            true,
            Infrastructure::default(),
        )
        .await
        .unwrap();
        let addr = server.address;
        let enqueue = |token: &'static str, operation: &str, topic: &str, key: String| {
            let (fp, operation, topic) = (fp.clone(), operation.to_owned(), topic.to_owned());
            async move {
                let queued =
                    post(addr, token, "/jobs/enqueue", &fp, json!({"operation":operation,"input":{"topic":topic},"key":key,"delayMs":0})).await;
                let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{queued}")).to_owned();
                settle(addr, token, &fp, &id).await
            }
        };
        let reports = || async {
            let row = db
                .query_one(
                    &format!(
                        "SELECT count(*)::bigint, COALESCE(sum(octet_length(content)),0)::bigint FROM {schema}.aip_files WHERE bucket='reports'"
                    ),
                    &[],
                )
                .await
                .unwrap();
            (row.get::<_, i64>(0), row.get::<_, i64>(1))
        };

        // 1. Provider import across a retry: attempt 1 gets 503 and asks to retry, attempt 2 imports.
        let topic = format!("daily-{label}");
        let (files_before, _) = reports().await;
        let done = enqueue("owner", "importReport", &topic, format!("import-{label}")).await;
        assert_eq!(done["run"]["state"], "SUCCEEDED", "{label}: {done}");
        assert_eq!(done["run"]["attempt"], 2, "{label}: the first attempt must have asked for a retry: {done}");
        assert_eq!(calls(&topic), 2, "{label}: one provider call per attempt, no more");
        let result = post(addr, "owner", "/jobs/result", &fp, json!({"id":done["run"]["id"]})).await;
        assert_eq!(
            (result["output"]["items"].as_i64(), result["output"]["total"].as_i64(), result["output"]["attempt"].as_i64()),
            (Some(2), Some(25), Some(2)),
            "{label}: {result}"
        );
        let (files_after, bytes_after) = reports().await;
        assert_eq!(files_after - files_before, 1, "{label}: exactly one report file after a retried job");
        let stored = post(addr, "owner", "/files/get", &fp, json!({"id":result["output"]["fileId"]})).await;
        let report: Value = serde_json::from_slice(&B64.decode(stored["base64"].as_str().unwrap()).unwrap()).unwrap();
        assert_eq!((report["topic"].as_str(), report["total"].as_i64()), (Some(topic.as_str()), Some(25)), "{label}: {report}");
        // Effects: one journal row per attempt; the 503 attempt is recorded and not replayed as the answer of attempt 2.
        let effects: Vec<(String, String)> = db
            .query(
                &format!("SELECT effect_key,state FROM {schema}.aip_effects WHERE run_id=$1::text::uuid ORDER BY effect_key"),
                &[&done["run"]["id"].as_str().unwrap()],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect();
        let http = effects.iter().filter(|(key, _)| key.starts_with("http.provider:")).count();
        let files = effects.iter().filter(|(key, _)| key.starts_with("files.reports:")).count();
        assert_eq!((http, files, effects.len()), (2, 1, 3), "{label}: one provider effect per attempt and one file effect: {effects:?}");
        assert!(effects.iter().all(|(_, state)| state == "SUCCEEDED"), "{label}: {effects:?}");
        // Authorization: another principal cannot read the output file.
        assert_eq!(post(addr, "other", "/files/get", &fp, json!({"id":result["output"]["fileId"]})).await["code"], "WIRE.NOT_FOUND", "{label}");
        // Replaying the same key neither calls the provider nor stores a second file.
        let replay = post(
            addr,
            "owner",
            "/jobs/enqueue",
            &fp,
            json!({"operation":"importReport","input":{"topic":topic},"key":format!("import-{label}"),"delayMs":0}),
        )
        .await;
        assert_eq!(replay["run"]["id"], done["run"]["id"], "{label}");
        assert_eq!(calls(&topic), 2, "{label}: replay did not call the provider");
        assert_eq!(reports().await, (files_after, bytes_after), "{label}: replay stored nothing");

        // 2. A malformed provider payload is a business refusal: no retry, no output, one provider call.
        let bad = format!("bad-{label}");
        let refused = enqueue("owner", "importReport", &bad, format!("bad-{label}")).await;
        assert_eq!(
            (refused["run"]["state"].as_str(), refused["run"]["error"].as_str()),
            (Some("FAILED"), Some("WIRE.EXTENSION_REJECTED")),
            "{label}: {refused}"
        );
        assert_eq!(refused["run"]["attempt"], 1, "{label}: a refusal is not retried: {refused}");
        assert_eq!(calls(&bad), 1, "{label}");
        assert_eq!(reports().await, (files_after, bytes_after), "{label}: a refused import published nothing");

        // 2b. Grants: an endpoint or bucket the job did not declare in `access` is refused, nothing is sent and nothing is stored.
        let (files_pre_grant, bytes_pre_grant) = reports().await;
        let ungranted = format!("daily-ungranted-{label}");
        let no_grant = enqueue("owner", "noGrant", &ungranted, format!("nogrant-{label}")).await;
        assert_eq!(
            (no_grant["run"]["state"].as_str(), no_grant["run"]["error"].as_str()),
            (Some("FAILED"), Some("WIRE.ACCESS_NOT_DECLARED")),
            "{label}: {no_grant}"
        );
        assert_eq!(calls(&ungranted), 0, "{label}: an undeclared endpoint never reaches the provider");
        let wrong_bucket = enqueue("owner", "wrongBucket", &ungranted, format!("wrongbucket-{label}")).await;
        assert_eq!(
            (wrong_bucket["run"]["state"].as_str(), wrong_bucket["run"]["error"].as_str()),
            (Some("FAILED"), Some("WIRE.ACCESS_NOT_DECLARED")),
            "{label}: {wrong_bucket}"
        );
        let uploads: i64 =
            db.query_one(&format!("SELECT count(*)::bigint FROM {schema}.aip_files WHERE bucket='uploads'"), &[]).await.unwrap().get(0);
        assert_eq!(uploads, 0, "{label}: an undeclared bucket stored nothing");
        assert_eq!(reports().await, (files_pre_grant, bytes_pre_grant), "{label}: refused grants stored nothing");

        // 3. Output written before a retry is stored once under its stable key, and the job result points at that one file.
        let staged = enqueue("owner", "stageThenRetry", &format!("stage-{label}"), format!("stage-{label}")).await;
        assert_eq!((staged["run"]["state"].as_str(), staged["run"]["attempt"].as_i64()), (Some("SUCCEEDED"), Some(2)), "{label}: {staged}");
        let (files_staged, _) = reports().await;
        assert_eq!(files_staged - files_after, 1, "{label}: the file written by attempt 1 is reused by attempt 2, not duplicated");

        // 4. A job that gives up after its last attempt: record what it leaves behind.
        let (files_before_giveup, _) = reports().await;
        let gave_up = enqueue("owner", "neverReady", &format!("never-{label}"), format!("never-{label}")).await;
        assert_eq!(gave_up["run"]["state"], "FAILED", "{label}: {gave_up}");
        assert_eq!(gave_up["run"]["attempt"], 3, "{label}: {gave_up}");
        let (files_after_giveup, bytes_after_giveup) = reports().await;
        // The files of attempts that gave up are not deleted at settlement (a failed run may have published something worth reading);
        // they are bounded by the run deadline plus one day and reclaimed by the collector sweep, and they stay charged to the
        // principal that owns the job, never to another.
        assert_eq!(files_after_giveup - files_before_giveup, 3, "{label}: one file per attempt under distinct keys");
        let expiry = db
            .query_one(
                &format!("SELECT count(*)::bigint, min(extract(epoch FROM expires_at - clock_timestamp()))::float8, max(extract(epoch FROM expires_at - clock_timestamp()))::float8 FROM {schema}.aip_files WHERE bucket='reports'"),
                &[],
            )
            .await
            .unwrap();
        let (count, soonest, latest) = (expiry.get::<_, i64>(0), expiry.get::<_, f64>(1), expiry.get::<_, f64>(2));
        assert!(
            soonest > 0.0 && latest < 2.0 * 86_400.0,
            "{label}: every retained output expires within the run deadline plus a day: {soonest}..{latest}"
        );
        assert_eq!(count, files_after_giveup, "{label}");
        let owners = db.query(&format!("SELECT DISTINCT owner FROM {schema}.aip_files WHERE bucket='reports'"), &[]).await.unwrap();
        assert_eq!(owners.len(), 1, "{label}: outputs are owned by the submitting principal only");
        let other_bytes: i64 = db
            .query_one(
                &format!("SELECT COALESCE(sum(octet_length(content)),0)::bigint FROM {schema}.aip_files WHERE owner<>$1"),
                &[&owners[0].get::<_, String>(0)],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(other_bytes, 0, "{label}: the other principal is charged nothing");
        assert!(
            bytes_after_giveup < 64 * 1024,
            "{label}: the whole scenario costs a few kilobytes of the principal's quota, got {bytes_after_giveup}"
        );
        server.shutdown().await.unwrap();
    }
    let business_tables: i64 = db
        .query_one(&format!("SELECT count(*) FROM information_schema.tables WHERE table_schema='{schema}' AND table_name NOT LIKE 'aip\\_%'"), &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(business_tables, 0, "the application has no business table");
}
