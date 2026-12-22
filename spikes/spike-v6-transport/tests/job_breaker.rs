//! An open circuit breaker rejects a durable HTTP effect before sending, so no unknown effect is left behind.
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_open_circuit_rejects_without_sending_and_leaves_no_unknown_effect() {
    let _gate = SCHEMA_GATE.lock().await;
    use aip_execution::integrations::{Broker, CircuitBreaker, EndpointConfig};
    let schema = format!("aip_job_breaker_{}", std::process::id());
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

    let provider = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = provider.local_addr().unwrap();
    let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = requests.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = provider.accept().await {
            let mut buffer = [0_u8; 4096];
            let _ = stream.read(&mut buffer).await;
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _ = stream
                .write_all(b"HTTP/1.1 503 Service Unavailable\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: 2\r\n\r\n{}")
                .await;
        }
    });
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        // A fresh broker per language starts with a closed circuit.
        let broker = Broker::new(vec![EndpointConfig {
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
            circuit_breaker: Some(CircuitBreaker { failure_threshold: 1, open_for: Duration::from_secs(60) }),
            oauth: None,
            query: None,
        }])
        .unwrap();
        let before = requests.load(std::sync::atomic::Ordering::SeqCst);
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
        let addr = server.address;
        let label = format!("{lang:?}").to_lowercase();
        let queued = post(addr, "/jobs/enqueue", &fp, json!({"operation":"callout","input":{},"key":format!("callout-{label}"),"delayMs":0})).await;
        let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{lang:?} enqueue: {queued}")).to_string();
        let status = settle(addr, &fp, &id).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        let result = post(addr, "/jobs/result", &fp, json!({"id":id})).await;
        assert_eq!(result["output"], json!({"first":503,"second":"WIRE.CIRCUIT_OPEN","replayed":503}), "{lang:?}: {result}");
        assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst) - before, 1, "{lang:?}: the open circuit must not reach the provider");
        let effects: Vec<(String, Value)> = db
            .query(&format!("SELECT state,result FROM {schema}.aip_effects WHERE run_id=$1::text::uuid"), &[&id])
            .await
            .unwrap()
            .iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect();
        assert_eq!(effects.len(), 2, "{lang:?}: both effect keys must remain bound: {effects:?}");
        assert_eq!(effects.iter().filter(|(state, _)| state == "SUCCEEDED").count(), 1, "{lang:?}: {effects:?}");
        assert!(effects.contains(&("FAILED".into(), json!({"code":"WIRE.CIRCUIT_OPEN","retryableHttp":true}))), "{lang:?}: {effects:?}");

        // A contradictory FAILED receipt must not advertise a terminal success
        // through status, result, enqueue replay or cancellation. This fixture
        // already has a committed successful run and a caught failed HTTP effect.
        for code in ["WIRE.EFFECT_UNKNOWN", "WIRE.COMMIT_UNKNOWN", "WIRE.CANCELLATION_UNCONFIRMED"] {
            let corrupt = json!({"code":code,"retryableHttp":true});
            assert_eq!(
                db.execute(
                    &format!("UPDATE {schema}.aip_effects SET result=$2 WHERE run_id=$1::text::uuid AND state='FAILED'"),
                    &[&id, &corrupt],
                )
                .await
                .unwrap(),
                1
            );
            let status = post(addr, "/jobs/status", &fp, json!({"id":id})).await;
            assert_eq!(status["run"]["state"], "FAILED", "{lang:?} {code}: {status}");
            assert_eq!(status["run"]["error"], "WIRE.EFFECT_UNKNOWN", "{lang:?} {code}: {status}");
            let result = post(addr, "/jobs/result", &fp, json!({"id":id})).await;
            assert_eq!(result["code"], "WIRE.JOB_FAILED", "{lang:?} {code}: {result}");
            let replay = post(addr, "/jobs/enqueue", &fp, json!({"operation":"callout","input":{},"key":format!("callout-{label}"),"delayMs":0})).await;
            assert_eq!(replay["run"]["id"], id);
            assert_eq!(replay["run"]["state"], "FAILED");
            assert_eq!(replay["run"]["error"], "WIRE.EFFECT_UNKNOWN");
            let cancel = post(addr, "/jobs/cancel", &fp, json!({"id":id})).await;
            assert_eq!(cancel["run"]["state"], "FAILED");
            assert_eq!(cancel["run"]["error"], "WIRE.CANCELLATION_UNCONFIRMED");
            assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst) - before, 1);
        }
        // Restore the original acknowledged refusal in the disposable fixture.
        assert_eq!(
            db.execute(
                &format!("UPDATE {schema}.aip_effects SET result=$2 WHERE run_id=$1::text::uuid AND state='FAILED'"),
                &[&id, &json!({"code":"WIRE.CIRCUIT_OPEN","retryableHttp":true})],
            )
            .await
            .unwrap(),
            1
        );
        let restored = post(addr, "/jobs/result", &fp, json!({"id":id})).await;
        assert_eq!(restored["output"], json!({"first":503,"second":"WIRE.CIRCUIT_OPEN","replayed":503}));
        server.shutdown().await.unwrap();
    }

    // An OAuth token endpoint that refuses to issue a token: the API call is never sent and its digest stays bound.
    let broker = Broker::new(vec![EndpointConfig {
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
        oauth: Some(aip_execution::integrations::OAuthConfig {
            token_url: format!("http://127.0.0.1:{}/token", address.port()),
            resolved: vec![address],
            client_id: "client".into(),
            client_secret: "secret".into(),
            scope: None,
            basic_auth: true,
        }),
        query: None,
    }])
    .unwrap();
    let server = listen_with_infrastructure(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        aip_test_support::test_database_url!().into(),
        Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/job-retry").into() }),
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
    let before = requests.load(std::sync::atomic::Ordering::SeqCst);
    let queued = post(server.address, "/jobs/enqueue", &fp, json!({"operation":"callout","input":{},"key":"callout-oauth","delayMs":0})).await;
    let id = queued["run"]["id"].as_str().unwrap().to_string();
    let status = settle(server.address, &fp, &id).await;
    assert_eq!(status["run"]["state"], "FAILED", "{status}");
    // Only the token endpoint was contacted.
    assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst) - before, 1);
    let effects = db.query(&format!("SELECT state,result FROM {schema}.aip_effects WHERE run_id=$1::text::uuid"), &[&id]).await.unwrap();
    assert_eq!(effects.len(), 1, "the unsent effect key must stay bound");
    assert_eq!(effects[0].get::<_, String>(0), "FAILED");
    assert_eq!(effects[0].get::<_, Value>(1), json!({"code":"WIRE.INTEGRATION_AUTH_FAILED","retryableHttp":true}));
    server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refused_connection_can_redrive_the_same_run_but_a_lost_reply_keeps_an_unknown_effect() {
    use aip_execution::integrations::{Broker, EndpointConfig};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let _gate = SCHEMA_GATE.lock().await;
    // sqlgen has one immutable namespace per process; SCHEMA_GATE and cleanup isolate each test's data.
    let schema = format!("aip_job_breaker_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/job-breaker.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let mut db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let store = aip_execution::Store::new(&schema).unwrap();

    for lang in [WorkerLang::Node, WorkerLang::Python] {
        for lose_reply in [false, true] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = listener.local_addr().unwrap();
            let provider = if lose_reply {
                Some(listener)
            } else {
                drop(listener);
                None
            };
            let received = Arc::new(AtomicUsize::new(0));
            let start_provider = |listener: tokio::net::TcpListener| {
                let received = received.clone();
                tokio::spawn(async move {
                    while let Ok((mut stream, _)) = listener.accept().await {
                        let mut request = Vec::new();
                        let mut buffer = [0_u8; 1024];
                        loop {
                            let n = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut buffer)).await.unwrap().unwrap();
                            assert_ne!(n, 0, "provider must receive the entire body");
                            request.extend_from_slice(&buffer[..n]);
                            if let Some(boundary) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                                let headers = String::from_utf8_lossy(&request[..boundary]).to_ascii_lowercase();
                                let length: usize =
                                    headers.lines().find_map(|line| line.strip_prefix("content-length:")).unwrap().trim().parse().unwrap();
                                if request.len() >= boundary + 4 + length {
                                    assert_eq!(&request[boundary + 4..], b"{}");
                                    break;
                                }
                            }
                        }
                        received.fetch_add(1, Ordering::SeqCst);
                        if !lose_reply {
                            stream
                                .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: 2\r\n\r\n{}")
                                .await
                                .unwrap();
                        }
                        stream.shutdown().await.unwrap();
                    }
                })
            };
            let mut task = provider.map(start_provider);
            let broker = Broker::new(vec![EndpointConfig {
                name: "crm".into(),
                url: format!("http://{endpoint}/crm"),
                method: "POST".into(),
                timeout: Duration::from_secs(2),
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
                json!({"operation":"callout","input":{},"key":format!("connect-{lang:?}-{lose_reply}"),"delayMs":0}),
            )
            .await;
            let id = queued["run"]["id"].as_str().unwrap().to_owned();
            assert_eq!(settle(server.address, &fp, &id).await["run"]["state"], "FAILED");
            let effects: Vec<String> = db
                .query(&format!("SELECT state FROM {schema}.aip_effects WHERE run_id=$1::text::uuid"), &[&id])
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.get(0))
                .collect();
            if lose_reply {
                assert_eq!(effects, vec!["UNKNOWN"], "{lang:?}: a received request with a lost reply stays uncertain");
                assert_eq!(received.load(Ordering::SeqCst), 1, "an uncertain effect must not be sent again by automatic job retries");
            } else {
                assert_eq!(effects, vec!["FAILED"], "{lang:?}: a refused connection must retain a settled retry marker");
                let row = db
                    .query_one(&format!("SELECT effect_key,request_digest,result FROM {schema}.aip_effects WHERE run_id=$1::text::uuid"), &[&id])
                    .await
                    .unwrap();
                let effect_key: String = row.get(0);
                let request_digest: String = row.get(1);
                assert_eq!(row.get::<_, Value>(2), json!({"code":"WIRE.DELIVERY_FAILED","retryableHttp":true}));
                task = Some(start_provider(tokio::net::TcpListener::bind(endpoint).await.unwrap()));
                let tx = db.transaction().await.unwrap();
                assert_eq!(store.redrive(&tx, &id, &digest).await.unwrap(), aip_execution::Redrive::Queued);
                tx.commit().await.unwrap();
                assert_eq!(settle(server.address, &fp, &id).await["run"]["state"], "SUCCEEDED");
                let result = post(server.address, "/jobs/result", &fp, json!({"id":id})).await;
                assert_eq!(result["output"], json!({"first":200,"second":"sent","replayed":200}));
                assert_eq!(received.load(Ordering::SeqCst), 2, "each effect sends once; repeating the first key replays its journal");
                let row = db
                    .query_one(
                        &format!("SELECT request_digest,state FROM {schema}.aip_effects WHERE run_id=$1::text::uuid AND effect_key=$2"),
                        &[&id, &effect_key],
                    )
                    .await
                    .unwrap();
                assert_eq!(row.get::<_, String>(0), request_digest, "redrive must preserve the original request digest");
                assert_eq!(row.get::<_, String>(1), "SUCCEEDED");
            }
            server.shutdown().await.unwrap();
            if let Some(task) = task {
                task.abort();
                let _ = task.await;
            }
        }
    }
}
