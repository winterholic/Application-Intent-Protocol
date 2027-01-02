//! Real bounded managed-file HTTP and PostgreSQL receipt integration.
//! The fixture profile is explicitly trusted local synthetic source; no jobs
//! are ever submitted. The separate Auto binary is a real isolation gate.
use aip_execution::file_scan::{Quarantine, ScanSettings, Scanner, Verdict};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, ServerOptions},
};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const SOURCE: &str = r#"
resource Member { fields { id: Id } }
actor Member
operation job fileOwner {
  input { text: Text }
  output { done: Bool }
  allow true
  effect managed
  access files.binary, files.documents, files.quarantine
  deadline 2s
  implementation "file.noop"
}
"#;
struct Cleanup(String);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        let worker = std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
                rt.block_on(async move {
                    if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                        let infra = aip_execution::infrastructure_schema(&schema).unwrap();
                        let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE; DROP SCHEMA IF EXISTS {infra} CASCADE")).await;
                    }
                });
            }
        });
        let _ = worker.join();
    }
}

// Real durable principal records and rechecks in the disposable DB. The
// test-only authenticator represents a verified subject without an IdP.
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
        grant: &'a DurablePrincipal,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.map_err(|_| AuthError::Unavailable)?;
            let row = db
                .query_opt(
                    &format!("SELECT enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 AND actor_id=$3", self.schema),
                    &[&grant.issuer, &grant.subject, &grant.actor_id],
                )
                .await
                .map_err(|_| AuthError::Unavailable)?;
            if row.is_some_and(|row| row.get::<_, bool>(0) && row.get::<_, i64>(1) == grant.min_iat) {
                Ok(())
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}

struct TempWorker(std::path::PathBuf);
impl Drop for TempWorker {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
struct OfflineScanner;
impl Scanner for OfflineScanner {
    fn scan<'a>(&'a self, _: &'a [u8]) -> std::pin::Pin<Box<dyn std::future::Future<Output = Verdict> + Send + 'a>> {
        Box::pin(async { Verdict::Unavailable })
    }
}
async fn request(addr: SocketAddr, path: &str, token: Option<&str>, fingerprint: Option<&str>, kind: &str, body: &[u8]) -> Value {
    let mut conn = TcpStream::connect(addr).await.unwrap();
    let auth = token.map(|t| format!("authorization: Bearer {t}\r\n")).unwrap_or_default();
    let contract = fingerprint.map(|f| format!("x-aip-contract: {f}\r\n")).unwrap_or_default();
    let header = format!(
        "POST {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n{auth}{contract}content-type: {kind}\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    conn.write_all(header.as_bytes()).await.unwrap();
    conn.write_all(body).await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), conn.read_to_end(&mut response)).await.unwrap().unwrap();
    let at = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    serde_json::from_slice(&response[at..]).unwrap()
}
const MEDIA: &str = "multipart/form-data; boundary=ExactBinaryBoundary_7";
fn form(bucket: &str, name: &str, kind: &str, body: &[u8]) -> Vec<u8> {
    let mut out=format!("--ExactBinaryBoundary_7\r\nContent-Disposition: form-data; name=\"bucket\"\r\n\r\n{bucket}\r\n--ExactBinaryBoundary_7\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: {kind}\r\n\r\n").into_bytes();
    out.extend(body);
    out.extend(b"\r\n--ExactBinaryBoundary_7--\r\n");
    out
}
async fn call(addr: SocketAddr, path: &str, token: &str, fp: &str, body: Value) -> Value {
    request(addr, path, Some(token), Some(fp), "application/json", body.to_string().as_bytes()).await
}
async fn put(addr: SocketAddr, token: &str, fp: &str, bucket: &str, name: &str, kind: &str, bytes: &[u8]) -> Value {
    request(addr, "/files/put", Some(token), Some(fp), MEDIA, &form(bucket, name, kind, bytes)).await
}
fn code(value: &Value, expected: &str) {
    assert_eq!(value["code"], expected, "{value}");
}
pub async fn run(trusted_fixture: bool) {
    let schema = format!("aip_multipart_{}_{}", if trusted_fixture { "fixture" } else { "auto" }, std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = Cleanup(schema.clone());
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    assert!(spike_v1_fixture::jobs::job_holds_domain(&facts, "files."));
    let url = aip_test_support::test_database_url!();
    let wire = IdWire::DecimalString;
    aip_migrate::init_with_wire(url, &schema, &facts, "decimal").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(url).await.unwrap();
    db.batch_execute(&format!("INSERT INTO {schema}.member(id) VALUES (1),(2); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES ('test','u1',1),('test','u2',2)")).await.unwrap();
    let iat = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire);
    let workers = TempWorker(std::env::temp_dir().join(format!("aip-multipart-worker-{}", std::process::id())));
    std::fs::create_dir(&workers.0).unwrap();
    std::fs::write(workers.0.join("file.mjs"), "export async function noop(input,ctx) { return {done:true}; }\n").unwrap();
    let policy = aip_execution::file_policy::FilePolicy {
        bucket: "documents".into(),
        types: vec![aip_execution::file_policy::TypeRule { media_type: "text/plain".into(), extensions: vec!["txt".into()] }],
        max_bytes: Some(32),
        archive: Default::default(),
    };
    let mut infra = Infrastructure {
        multipart_file_ingress: true,
        file_policies: std::collections::HashMap::from([("documents".into(), policy)]),
        file_scan: Some(Quarantine {
            buckets: std::collections::HashSet::from(["quarantine".into()]),
            scanner: Arc::new(OfflineScanner),
            settings: ScanSettings::default(),
            store: None,
        }),
        ..Default::default()
    };
    if trusted_fixture {
        // Existing isolated fixture-only profile used by this repository for
        // local synthetic worker fixtures. No enqueue/worker callback occurs
        // in this lifecycle-only test; default product Auto is not changed.
        infra.worker_launch.isolation = spike_v4_worker::Isolation::None;
    }
    assert!(infra.catalog()["multipartFileIngress"].is_object());
    assert!(Infrastructure::default().catalog().get("multipartFileIngress").is_none());
    let server = listen_with_infrastructure(
        facts.clone(),
        wire,
        "127.0.0.1:0".parse().unwrap(),
        url.to_owned(),
        Some(ReadExtensions { lang: spike_v4_worker::Lang::Node, dir: workers.0.clone() }),
        ServerOptions::default(),
        false,
        Arc::new(Auth { schema: schema.clone(), iat }),
        Some(DeploymentFence::new(schema.clone(), spike_v1_fixture::digest(&facts)).unwrap()),
        None,
        true,
        infra.clone(),
    )
    .await
    .unwrap();
    let addr = server.address;
    let binary = b"\x00\xff\x80\r\n--ExactBinaryBoundary_7X\r\n\x02";
    let upload = form("binary", "payload.bin", "application/octet-stream", binary);
    code(&request(addr, "/files/put", None, Some(&fp), MEDIA, &upload).await, "WIRE.UNAUTHENTICATED");
    assert_eq!(request(addr, "/files/put", Some("u1"), None, MEDIA, &upload).await["ok"], false);
    assert_eq!(request(addr, "/files/put", Some("u1"), Some(&"0".repeat(64)), MEDIA, &upload).await["ok"], false);
    code(&put(addr, "u1", &fp, "unknown", "payload.bin", "application/octet-stream", binary).await, "WIRE.NOT_EXPOSED");
    code(&put(addr, "u1", &fp, "binary", "../payload.bin", "application/octet-stream", binary).await, "WIRE.BAD_VALUE");
    code(
        &put(addr, "u1", &fp, "binary", "oversize.bin", "application/octet-stream", &vec![0; spike_v6_transport::MAX_MANAGED_UPLOAD_BYTES + 1]).await,
        "WIRE.PAYLOAD_TOO_LARGE",
    );
    let malformed =
        String::from_utf8(form("binary", "payload.bin", "application/octet-stream", b"x")).unwrap().replace("name=\"file\"", "name=\"bucket\"");
    code(&request(addr, "/files/put", Some("u1"), Some(&fp), MEDIA, malformed.as_bytes()).await, "WIRE.BAD_REQUEST");
    let first = put(addr, "u1", &fp, "binary", "payload.bin", "application/octet-stream", binary).await;
    assert_eq!(first["ok"], true, "{first}");
    let id = first["file"]["id"].as_str().unwrap();
    assert_eq!(first["file"]["size"], binary.len());
    assert_eq!(first["file"]["mediaType"], "application/octet-stream");
    let canonical = call(
        addr,
        "/files/put",
        "u1",
        &fp,
        json!({"bucket":"binary","name":"payload.bin","mediaType":"application/octet-stream","base64":B64.encode(binary)}),
    )
    .await;
    assert_eq!(canonical["file"], first["file"]);
    let get = call(addr, "/files/get", "u1", &fp, json!({"id":id})).await;
    assert_eq!(get["base64"], B64.encode(binary));
    assert_eq!(get["file"], first["file"]);
    code(&call(addr, "/files/get", "u2", &fp, json!({"id":id})).await, "WIRE.NOT_FOUND");
    code(&call(addr, "/files/delete", "u2", &fp, json!({"id":id})).await, "WIRE.NOT_FOUND");
    code(&put(addr, "u1", &fp, "binary", "payload.bin", "application/octet-stream", b"different").await, "WIRE.IDEMPOTENCY_MISMATCH");
    code(&put(addr, "u1", &fp, "documents", "bad.txt", "text/plain", binary).await, "WIRE.FILE_REJECTED");
    code(&put(addr, "u1", &fp, "documents", "large.txt", "text/plain", &[b'x'; 33]).await, "WIRE.FILE_REJECTED");
    let doc = put(addr, "u1", &fp, "documents", "good.txt", "text/plain", b"plain document").await;
    assert_eq!(doc["ok"], true, "{doc}");
    let quarantine = put(addr, "u1", &fp, "quarantine", "scan.bin", "application/octet-stream", binary).await;
    assert_eq!(quarantine["ok"], true, "{quarantine}");
    let qid = quarantine["file"]["id"].as_str().unwrap();
    assert_eq!(quarantine["file"]["scan"], "PENDING");
    code(&call(addr, "/files/get", "u1", &fp, json!({"id":qid})).await, "WIRE.FILE_SCAN_PENDING");
    assert_eq!(db.query_one(&format!("SELECT count(*)::bigint FROM {schema}.aip_files"), &[]).await.unwrap().get::<_, i64>(0), 3);
    let stored =
        db.query_one(&format!("SELECT content,expires_at IS NOT NULL FROM {schema}.aip_files WHERE handle=$1::text::uuid"), &[&id]).await.unwrap();
    assert_eq!(stored.get::<_, Vec<u8>>(0).as_slice(), binary);
    assert!(stored.get::<_, bool>(1));
    let scan = db.query_one(&format!("SELECT state FROM {schema}.aip_file_scans WHERE handle=$1::text::uuid"), &[&qid]).await.unwrap();
    assert_eq!(scan.get::<_, String>(0), "PENDING");
    // Fill the existing persisted owner budget with actual canonical store
    // rows, then prove the normal multipart HTTP request respects it.
    db.execute(&format!("INSERT INTO {schema}.aip_files(handle,owner,bucket,name,media_type,content,expires_at) SELECT gen_random_uuid(),owner,'binary','seed-'||i,'application/octet-stream',''::bytea,clock_timestamp()+interval '1 day' FROM {schema}.aip_files CROSS JOIN generate_series(1,97) i WHERE handle=$1::text::uuid"),&[&id]).await.unwrap();
    code(&put(addr, "u1", &fp, "binary", "quota.bin", "application/octet-stream", b"x").await, "WIRE.QUOTA_EXCEEDED");
    assert_eq!(put(addr, "u1", &fp, "binary", "payload.bin", "application/octet-stream", binary).await["file"], first["file"]);
    let changed = put(addr, "u2", &fp, "binary", "quota.bin", "application/octet-stream", b"x").await;
    assert_eq!(changed["ok"], true, "{changed}");
    assert_eq!(call(addr, "/files/delete", "u1", &fp, json!({"id":qid})).await["ok"], true);
    assert_eq!(call(addr, "/files/delete", "u1", &fp, json!({"id":id})).await["ok"], true);
    code(&call(addr, "/files/get", "u1", &fp, json!({"id":id})).await, "WIRE.NOT_FOUND");
    server.shutdown().await.unwrap();
    // Exact original JSON remains enabled with multipart absent.
    infra.multipart_file_ingress = false;
    let server = listen_with_infrastructure(
        facts.clone(),
        wire,
        "127.0.0.1:0".parse().unwrap(),
        url.to_owned(),
        Some(ReadExtensions { lang: spike_v4_worker::Lang::Node, dir: workers.0.clone() }),
        ServerOptions::default(),
        false,
        Arc::new(Auth { schema: schema.clone(), iat }),
        Some(DeploymentFence::new(schema, spike_v1_fixture::digest(&facts)).unwrap()),
        None,
        true,
        infra,
    )
    .await
    .unwrap();
    assert_eq!(request(server.address, "/files/put", Some("u1"), Some(&fp), MEDIA, &upload).await["ok"], false);
    let unchanged = call(
        server.address,
        "/files/put",
        "u1",
        &fp,
        json!({"bucket":"binary","name":"payload.bin","mediaType":"application/octet-stream","base64":B64.encode(binary)}),
    )
    .await;
    assert_eq!(unchanged["ok"], true, "{unchanged}");
    server.shutdown().await.unwrap();
}
