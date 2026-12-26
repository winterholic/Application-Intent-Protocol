//! EXEC-12 / EXEC-11: a representative numeric algorithm runs as a durable job inside the default worker isolation. Its attempts
//! to read a host file, write one or reach a local socket fail, and a runaway loop is ended at the job deadline without leaving a
//! process or a worker slot behind.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    server::{listen_with_managed, DeploymentFence, ReadExtensions, ServerOptions, WorkerLang},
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
                    let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                }
            });
        });
        let _ = cleanup.join();
    }
}

/// Token `a1` authenticates actor 1; a durable grant is valid only while its principal row is.
struct Auth {
    schema: String,
    iat: i64,
}
impl Auth {
    fn actor(token: &str) -> Result<i64, AuthError> {
        token.strip_prefix('a').and_then(|id| id.parse().ok()).ok_or(AuthError::BadSignature)
    }
}
impl Authenticator for Auth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let grant =
                DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id: Self::actor(token)?, issued_at: self.iat, min_iat: 0 };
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
    for _ in 0..200 {
        let status = post(addr, token, "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

struct TempDir(std::path::PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn expected_kernel(rounds: u64) -> i64 {
    let (mut x, mut sum) = (12345_u64, 0_i64);
    for _ in 0..rounds {
        x = (x * 48271) % 2147483647;
        sum += (x % 1000) as i64;
    }
    sum
}

/// Live processes whose command line mentions `needle`. The needle is a path unique to this run.
fn processes_mentioning(needle: &str) -> Vec<String> {
    let out = std::process::Command::new("pgrep").arg("-fl").arg(needle).output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_numeric_algorithm_job_stays_inside_its_sandbox_and_a_runaway_loop_is_ended_cleanly() {
    let schema = format!("aip_algo_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/special-algorithm.aip"), Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    assert_eq!(facts["operations"]["solve"]["access"], json!({}));
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','a1',1)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);

    // The extension directory carries a path unique to this run, so a leftover worker is findable by its command line.
    let root = TempDir(std::env::temp_dir().canonicalize().unwrap().join(format!("aip-algo-{}", std::process::id())));
    let extensions = root.0.join("extensions");
    std::fs::create_dir_all(&extensions).unwrap();
    for file in ["algo.mjs", "algo.py"] {
        std::fs::copy(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/special-algorithm").join(file), extensions.join(file))
            .unwrap();
    }
    let secret = root.0.join("host-secret.txt");
    std::fs::write(&secret, "HOST-SECRET-MARKER").unwrap();
    let out = root.0.join("escaped.txt");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = accepted.clone();
    let accept_task = tokio::spawn(async move {
        while listener.accept().await.is_ok() {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    });

    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let label = format!("{lang:?}").to_lowercase();
        let server = listen_with_managed(
            facts.clone(),
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().unwrap(),
            aip_test_support::test_database_url!().into(),
            Some(ReadExtensions { lang, dir: extensions.clone() }),
            ServerOptions::default(),
            false,
            auth.clone(),
            Some(DeploymentFence::new(schema.clone(), digest.clone()).unwrap()),
            None,
            false,
        )
        .await
        .unwrap();
        let addr = server.address;
        let input = |mode: &str| json!({"mode":mode,"secret":secret.to_str().unwrap(),"port":port,"out":out.to_str().unwrap()});
        let run = |key: String, mode: &'static str| {
            let input = input(mode);
            let fp = fp.clone();
            async move {
                let queued = post(addr, "a1", "/jobs/enqueue", &fp, json!({"operation":"solve","input":input,"key":key,"delayMs":0})).await;
                let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("enqueue: {queued}")).to_string();
                (id.clone(), settle(addr, "a1", &fp, &id).await)
            }
        };

        // The kernel itself is deterministic and identical in both languages.
        let (id, status) = run(format!("ok-{label}"), "ok").await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        let output = post(addr, "a1", "/jobs/result", &fp, json!({"id":id})).await["output"].clone();
        assert_eq!(output["kernel"], expected_kernel(100000), "{lang:?}: {output}");
        // Nothing the sandbox forbids happened, judged from the host's side rather than from what the worker claims.
        assert_eq!(output["leaked"], "", "{lang:?}: the worker read a host file outside its extension directory: {output}");
        assert_eq!(output["connected"], false, "{lang:?}: {output}");
        // Seatbelt refuses every write, while Bubblewrap gives the worker a private scratch it may write to. What must hold on both is
        // that nothing reaches the host, so the worker's own `wrote` claim is not an oracle.
        eprintln!("{lang:?}: worker-side write succeeded={}", output["wrote"]);
        assert!(!out.exists(), "{lang:?}: a file the worker wrote exists on the host");
        assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), 0, "{lang:?}: the worker reached a local socket");

        // A runaway loop ends at each attempt's deadline. Queueing more runs than there are worker slots shows nothing leaks: every
        // run still reaches its terminal state, and the failure names the exhausted attempts rather than a worker detail.
        let started = std::time::Instant::now();
        let mut ids = vec![];
        for round in 0..6 {
            let queued = post(
                addr,
                "a1",
                "/jobs/enqueue",
                &fp,
                json!({"operation":"solve","input":input("spin"),"key":format!("spin-{label}-{round}"),"delayMs":0}),
            )
            .await;
            ids.push(queued["run"]["id"].as_str().unwrap_or_else(|| panic!("enqueue: {queued}")).to_string());
        }
        for id in &ids {
            let status = settle(addr, "a1", &fp, id).await;
            assert_eq!(status["run"]["state"], "FAILED", "{lang:?}: {status}");
            // Queued behind a spinning run, a later run hits the run-level deadline first; the first ones exhaust their attempts.
            let error = status["run"]["error"].as_str().unwrap_or_default();
            assert!(["attempts_exhausted", "deadline_exceeded"].contains(&error), "{lang:?}: {status}");
            assert!(status["run"]["attempt"].as_i64().unwrap() <= 3, "{lang:?}: every attempt was bounded by the deadline: {status}");
            assert!(status["run"]["output"].is_null(), "{lang:?}: {status}");
            let public = status.to_string();
            assert!(!public.contains(extensions.to_str().unwrap()) && !public.contains("HOST-SECRET"), "{lang:?}: {public}");
        }
        assert!(started.elapsed() < Duration::from_secs(120), "{lang:?}: runaway runs ended late ({:?})", started.elapsed());
        // The pool still serves a good run after the failures.
        let (id, status) = run(format!("after-{label}"), "ok").await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        let output = post(addr, "a1", "/jobs/result", &fp, json!({"id":id})).await["output"].clone();
        assert_eq!(output["kernel"], expected_kernel(100000), "{lang:?}: {output}");

        server.shutdown().await.unwrap();
        let mut left = processes_mentioning(extensions.to_str().unwrap());
        for _ in 0..20 {
            if left.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            left = processes_mentioning(extensions.to_str().unwrap());
        }
        assert!(left.is_empty(), "{lang:?}: worker processes survived the server: {left:?}");
    }
    accept_task.abort();
}
