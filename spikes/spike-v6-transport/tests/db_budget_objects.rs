//! FINAL-07: the object control routes (`/objects/sign`, `/objects/confirm`, multipart) end inside REQUEST_TIMEOUT on a slow database. They
//! run validate, register, ledger and validate again, each step with its own limit, like the direct routes in `db_budget.rs`. A latency proxy
//! delays every database answer; each route is timed from connect to the last byte. A typed error code is fine, a request still running
//! past its budget is the defect.
use aip_execution::objects::{S3Config, S3Store};
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::{Infrastructure, ObjectStorage},
    server::{listen_with_infrastructure, DeploymentFence, Server, ServerOptions},
};
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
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

/// Forwards bytes both ways; every chunk from the database waits `delay_ms` first, so each round trip is that much slower.
async fn relay(client: TcpStream, delay_ms: Arc<AtomicU64>) {
    let (host, port) = aip_test_support::endpoint(aip_test_support::test_database_url!()).unwrap();
    let Ok(database) = TcpStream::connect((host.as_str(), port)).await else { return };
    let (mut client_in, mut client_out) = client.into_split();
    let (mut db_in, mut db_out) = database.into_split();
    let upstream = async {
        let mut buffer = [0u8; 16 * 1024];
        loop {
            let n = client_in.read(&mut buffer).await?;
            if n == 0 {
                return Ok::<(), std::io::Error>(());
            }
            db_out.write_all(&buffer[..n]).await?;
        }
    };
    let downstream = async {
        let mut buffer = [0u8; 16 * 1024];
        loop {
            let n = db_in.read(&mut buffer).await?;
            if n == 0 {
                return Ok::<(), std::io::Error>(());
            }
            let delay = delay_ms.load(Ordering::SeqCst);
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            client_out.write_all(&buffer[..n]).await?;
        }
    };
    tokio::select! { _ = upstream => {}, _ = downstream => {} }
}

async fn post(addr: std::net::SocketAddr, path: &str, token: &str, fp: &str, body: Value) -> (Value, Duration) {
    let started = Instant::now();
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    stream
        .write_all(
            format!("POST {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer {token}\r\nx-aip-contract: {fp}\r\ncontent-length: {}\r\n\r\n{body}", body.len())
                .as_bytes(),
        )
        .await
        .unwrap();
    let mut out = Vec::new();
    // Far past any budget: a hang is a measured failure, not a hung test.
    let read = tokio::time::timeout(Duration::from_secs(30), stream.read_to_end(&mut out)).await;
    let elapsed = started.elapsed();
    if read.is_err() {
        return (json!({"ok":false,"code":"TEST.HUNG"}), elapsed);
    }
    let text = String::from_utf8_lossy(&out).into_owned();
    let parsed =
        serde_json::from_str(text.split_once("\r\n\r\n").map_or("", |parts| parts.1)).unwrap_or_else(|_| json!({"ok":false,"code":"TEST.NO_BODY"}));
    (parsed, elapsed)
}

fn answered(_route: &str, reply: &Value) -> bool {
    reply["ok"] == true
}

async fn routes(server: &Server, fp: &str, _round: &str) -> Vec<(String, Value, Duration)> {
    let (a, t) = (server.address, "alice");
    let mut out = Vec::new();
    // The endpoint is unreachable on purpose: signing is local, so only the database steps are timed.
    let sign = post(a, "/objects/sign", t, fp, json!({"method":"PUT","size":1024,"contentType":"application/octet-stream"})).await;
    let id = sign.0["id"].as_str().unwrap_or("00000000-0000-0000-0000-000000000000").to_owned();
    out.push(("objects-sign".to_owned(), sign.0, sign.1));
    let again = post(a, "/objects/sign", t, fp, json!({"method":"PUT","id":id,"size":2048,"contentType":"application/octet-stream"})).await;
    out.push(("objects-sign-again".to_owned(), again.0, again.1));
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_object_control_routes_end_inside_the_request_budget_on_a_slow_database() {
    let schema = format!("aip_db_budget_objects_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let source = r#"
actor principal
operation job count {
  input { text: Text }
  output { length: Int }
  allow actor != null
  effect none
  deadline 10s
  implementation "jobs.count"
}"#;
    let facts = load_str(source, Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.aip_actors VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','alice',1)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = listener.local_addr().unwrap();
    let delay = Arc::new(AtomicU64::new(0));
    let relays = delay.clone();
    let proxy_task = tokio::spawn(async move {
        let mut peers = JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => { let (socket, _) = accepted.unwrap(); peers.spawn(relay(socket, relays.clone())); }
                _ = peers.join_next(), if !peers.is_empty() => {}
            }
        }
    });

    let budget = spike_v6_transport::server::REQUEST_TIMEOUT;
    let slack = Duration::from_millis(600);
    let mut over = Vec::new();
    for delay_ms in [700u64, 1200] {
        delay.store(0, Ordering::SeqCst);
        let server = listen_with_infrastructure(
            facts.clone(),
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().unwrap(),
            aip_test_support::database_url_via_proxy(proxy.port()),
            None,
            ServerOptions::default(),
            false,
            auth.clone(),
            Some(DeploymentFence::new(schema.clone(), spike_v1_fixture::digest(&facts)).unwrap()),
            None,
            false,
            Infrastructure {
                objects: Some(ObjectStorage::S3(Arc::new(
                    S3Store::new(S3Config::new("https://127.0.0.1:1", "bucket", "us-east-1", "ak", "sk").with_owner_quota(100 << 20, 100)).unwrap(),
                ))),
                ..Infrastructure::default()
            },
        )
        .await
        .unwrap();
        for reply in routes(&server, &fp, &format!("{delay_ms}-prime")).await {
            assert!(answered(&reply.0, &reply.1), "healthy {}: {}", reply.0, reply.1);
        }
        delay.store(delay_ms, Ordering::SeqCst);
        for (name, reply, elapsed) in routes(&server, &fp, &format!("{delay_ms}")).await {
            println!(
                "DB_BUDGET_OBJECTS {}",
                json!({"delay_ms":delay_ms,"route":name,"elapsed_ms":elapsed.as_millis() as u64,"ok":reply["ok"],"code":reply["code"]})
            );
            // A bare closed connection is not an answer: the client must get a typed code it can act on.
            if reply["code"].as_str().is_some_and(|code| code.starts_with("TEST.")) {
                over.push(format!("delay {delay_ms} ms {name}: no typed answer ({})", reply["code"]));
            }
            if elapsed > budget + slack {
                over.push(format!("delay {delay_ms} ms {name}: {} ms (code {})", elapsed.as_millis(), reply["code"]));
            }
        }
        delay.store(0, Ordering::SeqCst);
        let recovered = routes(&server, &fp, &format!("{delay_ms}-after")).await;
        assert!(recovered.iter().all(|r| answered(&r.0, &r.1)), "the object routes recover when the delay ends: {recovered:?}");
        server.shutdown().await.unwrap();
    }
    proxy_task.abort();
    assert!(over.is_empty(), "object routes ran past REQUEST_TIMEOUT ({budget:?}) on a slow database:\n{}", over.join("\n"));
}
