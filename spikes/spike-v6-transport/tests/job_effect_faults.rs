//! JOB-07: every way a provider can fail after a mutation reached it leaves the durable effect UNKNOWN and is never
//! sent again by the job runtime. Faults are synthetic loopback provider behaviours; no real provider is used.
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

static SCHEMA_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

async fn settle(addr: std::net::SocketAddr, fp: &str, id: &str) -> Value {
    // Backoff between attempts is 1s then 2s, so allow well beyond three attempts with worker start-up.
    for _ in 0..400 {
        let status = post(addr, "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

#[derive(Clone, Copy, Debug)]
enum Fault {
    /// Headers promise 100 bytes, five arrive, then the connection closes.
    TruncatedBody,
    /// The connection is reset (RST) after the request was fully read.
    ConnectionReset,
    /// A gateway answers 502 with an HTML page: not the provider's JSON, and not proof the origin never ran.
    HtmlGatewayError,
    /// The declared body exceeds the endpoint's response limit.
    OversizedResponse,
    /// The provider holds the response past the endpoint timeout.
    Stall,
}

async fn read_request(stream: &mut TcpStream) {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 1024];
    loop {
        let n = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut buffer)).await.unwrap().unwrap();
        assert_ne!(n, 0, "provider must receive the entire request");
        request.extend_from_slice(&buffer[..n]);
        if let Some(boundary) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&request[..boundary]).to_ascii_lowercase();
            let length: usize = headers.lines().find_map(|line| line.strip_prefix("content-length:")).unwrap().trim().parse().unwrap();
            if request.len() >= boundary + 4 + length {
                return;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mutation_whose_response_is_unusable_stays_unknown_and_is_never_sent_again() {
    use aip_execution::integrations::{Broker, EndpointConfig};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let _gate = SCHEMA_GATE.lock().await;
    let schema = format!("aip_job_effect_faults_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/job-breaker.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);

    for lang in [WorkerLang::Node, WorkerLang::Python] {
        for fault in [Fault::TruncatedBody, Fault::ConnectionReset, Fault::HtmlGatewayError, Fault::OversizedResponse, Fault::Stall] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = listener.local_addr().unwrap();
            let received = Arc::new(AtomicUsize::new(0));
            let provider = {
                let received = received.clone();
                tokio::spawn(async move {
                    while let Ok((mut stream, _)) = listener.accept().await {
                        read_request(&mut stream).await;
                        received.fetch_add(1, Ordering::SeqCst);
                        match fault {
                            Fault::TruncatedBody => {
                                stream
                                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 100\r\n\r\n{\"ok\"")
                                    .await
                                    .unwrap();
                                stream.shutdown().await.unwrap();
                            }
                            Fault::ConnectionReset => {
                                stream.set_zero_linger().unwrap();
                                drop(stream);
                            }
                            Fault::HtmlGatewayError => {
                                stream
                                    .write_all(b"HTTP/1.1 502 Bad Gateway\r\ncontent-type: text/html\r\nconnection: close\r\ncontent-length: 15\r\n\r\n<html>bad</html>")
                                    .await
                                    .unwrap();
                                stream.shutdown().await.unwrap();
                            }
                            Fault::OversizedResponse => {
                                stream
                                    .write_all(
                                        b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: 1000000\r\n\r\n",
                                    )
                                    .await
                                    .unwrap();
                                stream.shutdown().await.unwrap();
                            }
                            Fault::Stall => {
                                tokio::time::sleep(Duration::from_secs(5)).await;
                            }
                        }
                    }
                })
            };
            let broker = Broker::new(vec![EndpointConfig {
                name: "crm".into(),
                url: format!("http://{endpoint}/crm"),
                method: "POST".into(),
                timeout: Duration::from_secs(1),
                max_request_bytes: 4096,
                max_response_bytes: 4096,
                secret_header: None,
                resolved: vec![endpoint],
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
                Some(ReadExtensions { lang, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/job-retry").into() }),
                ServerOptions::default(),
                false,
                auth.clone(),
                Some(DeploymentFence::new(schema.clone(), digest.clone()).unwrap()),
                Some(Arc::new(broker)),
                false,
                Infrastructure::default(),
            )
            .await
            .unwrap();
            let queued = post(
                server.address,
                "/jobs/enqueue",
                &fp,
                json!({"operation":"callout","input":{},"key":format!("fault-{lang:?}-{fault:?}"),"delayMs":0}),
            )
            .await;
            let id = queued["run"]["id"].as_str().unwrap().to_owned();
            let status = settle(server.address, &fp, &id).await;
            assert_eq!(status["run"]["state"], "FAILED", "{lang:?}/{fault:?}: {status}");
            assert_eq!(status["run"]["error"], "WIRE.EFFECT_UNKNOWN", "{lang:?}/{fault:?}: {status}");
            let effects: Vec<(String, Option<Value>)> = db
                .query(&format!("SELECT state,result FROM {schema}.aip_effects WHERE run_id=$1::text::uuid"), &[&id])
                .await
                .unwrap()
                .into_iter()
                .map(|row| (row.get(0), row.get(1)))
                .collect();
            assert_eq!(effects, vec![("UNKNOWN".to_owned(), None)], "{lang:?}/{fault:?}: an unusable reply must not settle the effect");
            // Give any hidden automatic retry time to show up before counting provider requests.
            tokio::time::sleep(Duration::from_millis(2500)).await;
            assert_eq!(received.load(Ordering::SeqCst), 1, "{lang:?}/{fault:?}: an uncertain mutation is sent exactly once");
            assert_eq!(settle(server.address, &fp, &id).await["run"]["state"], "FAILED", "{lang:?}/{fault:?}: the run stays failed");
            server.shutdown().await.unwrap();
            provider.abort();
            let _ = provider.await;
        }
    }
}
