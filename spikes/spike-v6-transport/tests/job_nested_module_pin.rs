//! EXEC-09: the bundle digest covers nested module files. A job accepted while a nested helper had one content is refused
//! with `WIRE.IMPLEMENTATION_CHANGED` when the helper differs at claim time, and runs when the helper is restored. The
//! run never executes bytes different from those it was accepted with.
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

/// Tokens `a1`, `a2` authenticate actors 1 and 2; a durable grant is valid only while its principal row is.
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

fn copy_dir(from: &std::path::Path, to: &std::path::Path, skip: &[&str]) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if skip.contains(&name.to_str().unwrap()) || name == "__pycache__" {
            continue;
        }
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to.join(&name), skip);
        } else {
            std::fs::copy(entry.path(), to.join(&name)).unwrap();
        }
    }
}


async fn run_pinned(lang: WorkerLang, nested: &str, original: &str, changed: &str, schema: &str) {
    let source = include_str!("fixtures/shared-module-app-a.aip");
    let facts = load_str(source, Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1),(2); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','a1',1); INSERT INTO {schema}.item(id,owner_id,qty) VALUES(1,1,3),(2,1,4)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let module_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/shared-module").canonicalize().unwrap();
    let copy = TempDir(std::env::temp_dir().canonicalize().unwrap().join(format!("aip-nested-pin-{}-{lang:?}", std::process::id())));
    copy_dir(&module_dir, &copy.0, &[]);
    let dir = copy.0.canonicalize().unwrap();
    let auth = Arc::new(Auth { schema: schema.to_string(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let server = listen_with_managed(
        facts,
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        aip_test_support::test_database_url!().into(),
        Some(ReadExtensions { lang, dir: dir.clone() }),
        ServerOptions::default(),
        false,
        auth,
        Some(DeploymentFence::new(schema.to_string(), digest).unwrap()),
        None,
        false,
    )
    .await
    .unwrap();
    let addr = server.address;
    let helper = dir.join(nested);
    let accepted_with = std::fs::read_to_string(&helper).unwrap();
    assert!(accepted_with.contains(original), "fixture shape: {accepted_with}");

    // Accepted now, claimed after a delay; the nested helper changes in between.
    let queued = post(addr, "a1", "/jobs/enqueue", &fp, json!({"operation":"tally","input":{},"key":"pin-1","delayMs":1500})).await;
    let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("enqueue: {queued}")).to_string();
    std::fs::write(&helper, accepted_with.replace(original, changed)).unwrap();
    let status = settle(addr, "a1", &fp, &id).await;
    assert_eq!(status["run"]["state"], "FAILED", "{lang:?}: {status}");
    assert_eq!(status["run"]["error"], "WIRE.IMPLEMENTATION_CHANGED", "{lang:?}: {status}");
    let result = post(addr, "a1", "/jobs/result", &fp, json!({"id":id})).await;
    assert!(result["output"].is_null(), "{lang:?}: {result}");
    let public = format!("{status}{result}");
    assert!(!public.contains("mathx") && !public.contains("math.mjs"), "{lang:?}: {public}");

    // Restoring the accepted bytes makes the same implementation digest valid again for a new run.
    std::fs::write(&helper, &accepted_with).unwrap();
    let queued = post(addr, "a1", "/jobs/enqueue", &fp, json!({"operation":"tally","input":{},"key":"pin-2","delayMs":0})).await;
    let id = queued["run"]["id"].as_str().unwrap().to_string();
    let status = settle(addr, "a1", &fp, &id).await;
    assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
    let result = post(addr, "a1", "/jobs/result", &fp, json!({"id":id})).await;
    assert_eq!(result["output"], json!({"total":7,"rows":2}), "{lang:?}: {result}");
    server.shutdown().await.unwrap();
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_nested_module_edit_after_acceptance_is_an_implementation_change() {
    let schema = format!("aip_nested_pin_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    run_pinned(WorkerLang::Node, "lib/math.mjs", "export", "// edited after acceptance\nexport", &schema).await;
    run_pinned(WorkerLang::Python, "pylib/mathx.py", "def sum_qty", "# edited after acceptance\ndef sum_qty", &schema).await;
}
