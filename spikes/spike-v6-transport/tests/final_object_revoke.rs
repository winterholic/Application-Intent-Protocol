// FINAL-05: a download that is already streaming re-asks the principal check, so a principal revoked mid-transfer stops receiving bytes.
// Kept apart from object_transport.rs because a test process may use one schema only.
use aip_execution::objects::{LocalConfig, LocalStore};
use serde_json::Value;
use spike_v1_fixture::{digest, load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::{Infrastructure, ObjectStorage},
    server::{listen_with_infrastructure, DeploymentFence, ServerOptions},
};
use std::sync::Arc;
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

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

struct SchemaCleanup(String);
impl Drop for SchemaCleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        let cleanup = std::thread::Builder::new().name("aip-object-test-schema-cleanup".into()).spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                    let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                }
            });
        });
        if let Ok(cleanup) = cleanup {
            let _ = cleanup.join();
        }
    }
}

async fn raw_request(
    address: std::net::SocketAddr,
    method: &str,
    path: &str,
    token: &str,
    fingerprint: Option<&str>,
    declared_length: usize,
    payload: &[u8],
) -> Vec<u8> {
    raw_request_with_origin(address, method, path, token, fingerprint, declared_length, payload, None).await
}

#[allow(clippy::too_many_arguments)]
async fn raw_request_with_origin(
    address: std::net::SocketAddr,
    method: &str,
    path: &str,
    token: &str,
    fingerprint: Option<&str>,
    declared_length: usize,
    payload: &[u8],
    origin: Option<&str>,
) -> Vec<u8> {
    let mut socket = TcpStream::connect(address).await.unwrap();
    let contract_header = fingerprint.map(|value| format!("x-aip-contract: {value}\r\n")).unwrap_or_default();
    let origin_header = origin.map(|value| format!("origin: {value}\r\n")).unwrap_or_default();
    let authorization_header = if token.is_empty() { String::new() } else { format!("authorization: Bearer {token}\r\n") };
    let content_type = if method == "POST" { "content-type: application/octet-stream\r\n" } else { "" };
    let headers = format!(
        "{method} {path} HTTP/1.1\r\nhost: {address}\r\n{origin_header}{authorization_header}{contract_header}{content_type}content-length: {declared_length}\r\nconnection: close\r\n\r\n"
    );
    socket.write_all(headers.as_bytes()).await.unwrap();
    socket.write_all(payload).await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), socket.read_to_end(&mut response)).await.unwrap().unwrap();
    response
}

fn response_parts(response: &[u8]) -> (u16, Vec<(String, String)>, &[u8]) {
    let split = response.windows(4).position(|bytes| bytes == b"\r\n\r\n").unwrap();
    let headers = std::str::from_utf8(&response[..split]).unwrap();
    let mut lines = headers.split("\r\n");
    let status = lines.next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
    let headers = lines.filter_map(|line| line.split_once(':')).map(|(key, value)| (key.to_ascii_lowercase(), value.trim().to_owned())).collect();
    (status, headers, &response[split + 4..])
}

fn json_body(response: &[u8]) -> Value {
    let (_, _, body) = response_parts(response);
    serde_json::from_slice(body).unwrap()
}
// FINAL-05: a download that is already streaming re-asks the principal check about once a second, so a principal revoked mid-transfer
// stops receiving bytes. The client reads slowly so the server is still writing when the revocation lands.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_in_flight_stops_when_its_principal_is_revoked() {
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let schema = format!("aip_object_revoke_{}_{}", std::process::id(), nonce);
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/jobs.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.aip_actors VALUES (1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES ('test','owner',1)"
    ))
    .await
    .unwrap();
    let issued_at: i64 = db.query_one("SELECT floor(extract(epoch from clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let fingerprint = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let root = std::env::temp_dir().join(format!("aip-object-revoke-{}-{nonce}", std::process::id()));
    let size = 64 * 1024 * 1024;
    let store = LocalStore::new(LocalConfig::new(&root).with_max_bytes(size as u64 + 1024).with_owner_quota(4 * size as u64, 4)).unwrap();
    let infrastructure = Infrastructure { objects: Some(ObjectStorage::Local(Arc::new(store))), ..Infrastructure::default() };
    let server = listen_with_infrastructure(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        aip_test_support::test_database_url!().into(),
        None,
        ServerOptions::default(),
        false,
        Arc::new(Auth { schema: schema.clone(), iat: issued_at }),
        Some(DeploymentFence::new(schema.clone(), digest(&facts)).unwrap()),
        None,
        false,
        infrastructure,
    )
    .await
    .unwrap();
    let uploaded = raw_request(server.address, "POST", "/objects/put", "owner", Some(&fingerprint), size, &vec![0x5a; size]).await;
    assert_eq!(response_parts(&uploaded).0, 201, "{}", String::from_utf8_lossy(&uploaded[..uploaded.len().min(400)]));
    let object_id = json_body(&uploaded)["id"].as_str().unwrap().to_owned();

    // Reads the whole body of one download, pausing after the first bytes; `revoke` runs during the pause.
    let download = |token: &'static str, revoke: bool| {
        let (address, fingerprint, object_id, schema) = (server.address, fingerprint.clone(), object_id.clone(), schema.clone());
        async move {
            let mut socket = TcpStream::connect(address).await.unwrap();
            let request = format!(
                "GET /objects/{object_id} HTTP/1.1\r\nhost: {address}\r\nauthorization: Bearer {token}\r\nx-aip-contract: {fingerprint}\r\nconnection: close\r\n\r\n"
            );
            socket.write_all(request.as_bytes()).await.unwrap();
            let mut received = vec![0u8; 64 * 1024];
            let mut total = socket.read(&mut received).await.unwrap();
            if revoke {
                tokio::time::sleep(Duration::from_millis(1600)).await;
                let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
                db.batch_execute(&format!("UPDATE {schema}.aip_principals SET enabled = false WHERE subject = '{token}'")).await.unwrap();
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let mut ended_cleanly = false;
            let mut tail = Vec::new();
            loop {
                match tokio::time::timeout(Duration::from_secs(20), socket.read(&mut received)).await {
                    Ok(Ok(0)) | Ok(Err(_)) => break,
                    Ok(Ok(n)) => {
                        total += n;
                        tail.extend_from_slice(&received[..n]);
                        if tail.len() > 16 {
                            tail.drain(..tail.len() - 16);
                        }
                        ended_cleanly = tail.ends_with(b"0\r\n\r\n");
                    }
                    Err(_) => panic!("the download neither finished nor stopped"),
                }
            }
            (total, ended_cleanly)
        }
    };
    // Control: a principal that stays valid receives the whole object with the terminating chunk, under the same slow reading.
    let (steady_total, steady_clean) = download("owner", false).await;
    assert!(steady_clean && steady_total >= size, "control download was cut short: {steady_total} of {size}");

    let (revoked_total, revoked_clean) = download("owner", true).await;
    assert!(!revoked_clean && revoked_total < size, "a revoked principal still received the whole object: {revoked_total} of {size}");
    server.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(root);
}
