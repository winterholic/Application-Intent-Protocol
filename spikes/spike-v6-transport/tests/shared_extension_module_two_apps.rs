//! EXEC-09: one extension module (with a nested dependency) serves two separate app contracts. Each app's own `access` list
//! decides what the module may do there, and a module whose dependency is missing fails closed without leaking its path.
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

/// Run `tally` as actor 1 against a fresh schema built from `source`; returns the settled status and its result.
async fn run_app(source: &str, lang: WorkerLang, dir: &std::path::Path, schema: &str, seed: &str) -> (Value, Value, Vec<(String, String)>) {
    let facts = load_str(source, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1),(2); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','a1',1);{seed}"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.to_string(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let server = listen_with_managed(
        facts,
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        aip_test_support::test_database_url!().into(),
        Some(ReadExtensions { lang, dir: dir.to_path_buf() }),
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
    let queued = post(addr, "a1", "/jobs/enqueue", &fp, json!({"operation":"tally","input":{},"key":"tally-1","delayMs":0})).await;
    let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("enqueue: {queued}")).to_string();
    let status = settle(addr, "a1", &fp, &id).await;
    let result = post(addr, "a1", "/jobs/result", &fp, json!({"id":id})).await;
    let effects = db
        .query(&format!("SELECT effect_key,state FROM {schema}.aip_effects WHERE run_id=$1::text::uuid"), &[&id])
        .await
        .unwrap()
        .iter()
        .map(|row| (row.get(0), row.get(1)))
        .collect();
    server.shutdown().await.unwrap();
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    (status, result, effects)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_extension_module_serves_two_apps_with_each_apps_own_grants() {
    let schema = format!("aip_shared_mod_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let module_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/shared-module").canonicalize().unwrap();
    let seed = "INSERT INTO SCHEMA.item(id,owner_id,qty) VALUES(1,1,3),(2,1,4),(3,2,100);";
    let app_a = include_str!("fixtures/shared-module-app-a.aip");
    let app_b = include_str!("fixtures/shared-module-app-b.aip");
    // The two contracts are different apps even though one module serves them.
    let facts_a = load_str(app_a, Form::A).unwrap().execution;
    let facts_b = load_str(app_b, Form::A).unwrap().execution;
    assert_ne!(spike_v1_fixture::digest(&facts_a), spike_v1_fixture::digest(&facts_b));
    assert_eq!(facts_a["operations"]["tally"]["implementation"], facts_b["operations"]["tally"]["implementation"]);
    assert_eq!(facts_a["operations"]["tally"]["access"], json!({"read.Item":true}));
    assert_eq!(facts_b["operations"]["tally"]["access"], json!({"read.Note":true}));

    // A dependency-less copy of the same module: the import fails before any capability is reached.
    let broken = TempDir(std::env::temp_dir().canonicalize().unwrap().join(format!("aip-shared-module-broken-{}", std::process::id())));
    copy_dir(&module_dir, &broken.0, &["lib", "pylib"]);
    let broken_dir = broken.0.canonicalize().unwrap();
    assert!(!broken_dir.join("lib").exists() && !broken_dir.join("pylib").exists());

    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let seed = seed.replace("SCHEMA", &schema);
        let (status, result, effects) = run_app(app_a, lang, &module_dir, &schema, &seed).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?} app A: {status}");
        assert_eq!(result["output"], json!({"total":7,"rows":2}), "{lang:?} app A sees only its caller's rows: {result}");
        assert!(effects.is_empty(), "{lang:?}: reads leave no effect: {effects:?}");

        // The same bytes in app B cannot read Item: B's access list names Note only.
        let (status, result, effects) = run_app(app_b, lang, &module_dir, &schema, &seed).await;
        assert_eq!(status["run"]["state"], "FAILED", "{lang:?} app B: {status}");
        assert_eq!(status["run"]["error"], "WIRE.ACCESS_NOT_DECLARED", "{lang:?} app B: {status}");
        assert!(result["output"].is_null(), "{lang:?} app B: {result}");
        assert!(effects.is_empty(), "{lang:?} app B: {effects:?}");

        let (status, result, effects) = run_app(app_a, lang, &broken_dir, &schema, &seed).await;
        assert_eq!(status["run"]["state"], "FAILED", "{lang:?} missing dependency: {status}");
        assert_eq!(status["run"]["error"], "WIRE.EXTENSION_ERROR", "{lang:?} missing dependency: {status}");
        assert_eq!(status["run"]["attempt"], 1, "{lang:?}: a deterministic load failure is not retried: {status}");
        assert_eq!(result["code"], "WIRE.JOB_FAILED", "{lang:?}: {result}");
        assert!(effects.is_empty(), "{lang:?} missing dependency: {effects:?}");
        let public = format!("{status}{result}");
        for private in ["shared-module", "math.mjs", "mathx", "Traceback", "Cannot find", "No such file", "aip-shared-module"] {
            assert!(!public.contains(private), "{lang:?}: public job outcome leaked `{private}`: {public}");
        }
    }
}
