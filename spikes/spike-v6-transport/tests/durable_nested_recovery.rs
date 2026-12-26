//! JOB-01 nested durable job recovery on a real database and real Node/Python workers.
//! A nested `ctx.jobs.run` shares the root's lease and records its intent in the effect journal before the child
//! worker starts. These cases check what a retried or reclaimed attempt does with that journal entry:
//! launch failure before invoke, a crashed child, a pending intent after a host crash, a changed child input
//! under a reused key and a lost COMMIT acknowledgement for the child's own journal row.
use aip_test_fault_proxy::{start_after, Fault};
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, Server, ServerOptions, WorkerLang},
};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

static SCHEMA_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

fn extension_dir() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/nested-recovery"))
}

struct Harness {
    schema: String,
    facts: Value,
    fp: String,
    digest: String,
    auth: Arc<Auth>,
    db: spike_v2_read::OwnedConnection,
    _cleanup: SchemaCleanup,
}

impl Harness {
    async fn new() -> Self {
        let schema = format!("aip_nested_{}", std::process::id());
        sqlgen::try_set_schema(&schema).unwrap();
        let cleanup = SchemaCleanup(schema.clone());
        let facts = load_str(include_str!("fixtures/nested-recovery.aip"), Form::A).unwrap().execution;
        aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
        let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        db.batch_execute(&format!(
            "INSERT INTO {schema}.aip_actors VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1)"
        ))
        .await
        .unwrap();
        let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
        let digest = spike_v1_fixture::digest(&facts);
        let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
        Self { auth: Arc::new(Auth { schema: schema.clone(), iat }), schema, facts, fp, digest, db, _cleanup: cleanup }
    }

    async fn start(&self, lang: WorkerLang, db_url: String, infrastructure: Infrastructure) -> Server {
        listen_with_infrastructure(
            self.facts.clone(),
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().unwrap(),
            db_url,
            Some(ReadExtensions { lang, dir: extension_dir() }),
            ServerOptions::default(),
            false,
            self.auth.clone(),
            Some(DeploymentFence::new(self.schema.clone(), self.digest.clone()).unwrap()),
            None,
            false,
            infrastructure,
        )
        .await
        .unwrap()
    }

    async fn enqueue(&self, server: &Server, operation: &str, input: Value, key: &str) -> String {
        let queued = post(server.address, "/jobs/enqueue", &self.fp, json!({"operation":operation,"input":input,"key":key,"delayMs":0})).await;
        queued["run"]["id"].as_str().unwrap_or_else(|| panic!("enqueue: {queued}")).to_string()
    }

    async fn settled(&self, server: &Server, id: &str, seconds: u64) -> Value {
        for _ in 0..seconds * 20 {
            let status = post(server.address, "/jobs/status", &self.fp, json!({"id":id})).await;
            if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("job {id} did not settle");
    }

    /// Event payloads in publish order. Stored idempotency keys are digests, so the fixture payloads carry the meaning.
    async fn events(&self) -> Vec<Value> {
        let s = &self.schema;
        self.db
            .query(&format!("SELECT payload FROM {s}.aip_events WHERE stream='notifications' ORDER BY cursor"), &[])
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.get(0))
            .collect()
    }

    /// (effect_key, state, result) of the nested child's own journal row. The child's inner effects live under a `/` prefix.
    async fn child_journal(&self, id: &str) -> Vec<(String, String, Option<Value>)> {
        let s = &self.schema;
        self.db
            .query(&format!("SELECT effect_key,state,result FROM {s}.aip_effects WHERE run_id=$1::text::uuid AND effect_key LIKE 'jobs%' AND effect_key NOT LIKE '%/%' ORDER BY effect_key"), &[&id])
            .await
            .unwrap()
            .into_iter()
            .map(|row| (row.get(0), row.get(1), row.get(2)))
            .collect()
    }

    async fn all_journal(&self, id: &str) -> Vec<(String, String)> {
        let s = &self.schema;
        self.db
            .query(&format!("SELECT effect_key,state FROM {s}.aip_effects WHERE run_id=$1::text::uuid ORDER BY effect_key"), &[&id])
            .await
            .unwrap()
            .into_iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect()
    }
}

/// Attempt numbers in which a leaf body actually executed.
fn runs(events: &[Value]) -> Vec<i64> {
    events.iter().filter_map(|event| event["run"].as_i64()).collect()
}
fn effects(events: &[Value]) -> usize {
    events.iter().filter(|event| event.get("n").is_some()).count()
}
fn root_started(events: &[Value]) -> bool {
    events.iter().any(|event| event.get("attempt").is_some())
}

/// A copy of the node/python launcher that the test can remove while an attempt is running.
fn removable_runtime(lang: WorkerLang) -> (PathBuf, PathBuf) {
    let program = match lang {
        WorkerLang::Node => "node",
        WorkerLang::Python => "python3",
    };
    let real = std::process::Command::new("sh").args(["-c", &format!("command -v {program}")]).output().unwrap();
    let real = PathBuf::from(String::from_utf8(real.stdout).unwrap().trim());
    let dir = std::env::temp_dir().join(format!("aip-nested-runtime-{}-{program}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let link = dir.join(program);
    std::os::unix::fs::symlink(real.canonicalize().unwrap(), &link).unwrap();
    (dir, link)
}

/// Fresh nested launch failure: the child worker cannot be started while the parent is running. Nothing of the child
/// ran, so the journal entry is marked retryable-before-invoke, the same key and digest are reopened on the next
/// attempt and the child body runs exactly once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fresh_nested_launch_failure_is_retried_once_under_the_same_journal_entry() {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let harness = Harness::new().await;
        let (runtime_dir, runtime) = removable_runtime(lang);
        let mut infrastructure = Infrastructure::default();
        infrastructure.worker_launch.runtime_executable = Some(runtime.clone());
        // Under bwrap or Seatbelt a missing runtime is an early exit of the wrapper, which cannot prove the worker never
        // saw an invoke and is deliberately not retryable. The proven-before-invoke path needs a plain spawn failure, so
        // this one case runs unwrapped. The OS sandbox is not what is under test here.
        infrastructure.worker_launch.isolation = spike_v4_worker::Isolation::None;
        let server = harness.start(lang, aip_test_support::test_database_url!().into(), infrastructure).await;
        let id = harness.enqueue(&server, "nestRoot", json!({"n":7,"holdMs":4000}), &format!("launch-{lang:?}")).await;
        // The parent's first attempt publishes its start event, then holds while the runtime disappears.
        for _ in 0..200 {
            if root_started(&harness.events().await) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(root_started(&harness.events().await), "{lang:?}: parent never started");
        let moved = runtime_dir.join("moved");
        std::fs::rename(&runtime, &moved).unwrap();
        // Wait for the retryable marker, then put the runtime back before the retry is leased.
        let mut marker = None;
        for _ in 0..400 {
            let journal = harness.child_journal(&id).await;
            if let Some(row) = journal.into_iter().find(|row| row.1 == "FAILED") {
                marker = Some(row);
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let marker = marker.unwrap_or_else(|| panic!("{lang:?}: no failed nested journal entry"));
        assert_eq!(marker.2, Some(json!({"code":"WIRE.WORKER_FAILED","retryableBeforeInvoke":true})), "{lang:?}");
        std::fs::rename(&moved, &runtime).unwrap();
        let status = harness.settled(&server, &id, 40).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        assert_eq!(status["run"]["attempt"], 2, "{lang:?}: exactly one retry: {status}");
        let result = post(server.address, "/jobs/result", &harness.fp, json!({"id":id})).await;
        assert_eq!(result["output"], json!({"n":7}), "{lang:?}");
        let journal = harness.child_journal(&id).await;
        assert_eq!(journal.len(), 1, "{lang:?}: the reopened entry is reused, never duplicated: {journal:?}");
        assert_eq!(journal[0].1, "SUCCEEDED", "{lang:?}");
        let keys = harness.events().await;
        assert_eq!(runs(&keys), vec![2], "{lang:?}: the child body ran once, on the retry only: {keys:?}");
        assert_eq!(effects(&keys), 1, "{lang:?}");
        server.shutdown().await.unwrap();
        let _ = std::fs::remove_dir_all(&runtime_dir);
        harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
    }
}

/// The child performed its effect and its worker died before answering. The host cannot know the child finished
/// cleanly, but the journal entry becomes a recorded failure, so a later attempt must replay it and never run the
/// child body (and its effects) again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn crashed_managed_child_is_not_executed_again_by_later_attempts() {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let harness = Harness::new().await;
        let server = harness.start(lang, aip_test_support::test_database_url!().into(), Infrastructure::default()).await;
        let id = harness.enqueue(&server, "nestCrashRoot", json!({"n":3}), &format!("crash-{lang:?}")).await;
        let status = harness.settled(&server, &id, 40).await;
        let keys = harness.events().await;
        let journal = harness.child_journal(&id).await;
        assert_eq!(runs(&keys), vec![1], "{lang:?}: {status}; {keys:?}; {journal:?}");
        assert_eq!(effects(&keys), 1, "{lang:?}: {keys:?}");
        assert_eq!(journal.len(), 1, "{lang:?}: {journal:?}");
        assert_eq!(journal[0].1, "FAILED", "{lang:?}: a crashed child is recorded as a failure, never as succeeded: {journal:?}");
        assert_eq!(journal[0].2, Some(json!({"code":"WIRE.WORKER_FAILED"})), "{lang:?}: no retryable marker: the child may have acted: {journal:?}");
        // Each retry of the job replays the recorded failure (the job is retried for the worker failure up to its limit).
        assert_eq!(status["run"]["state"], "FAILED", "{lang:?}: {status}");
        assert_eq!(status["run"]["error"], "WIRE.WORKER_FAILED", "{lang:?}: {status}");
        assert!(status["run"]["attempt"].as_i64().unwrap() >= 2, "{lang:?}: the replay path must actually have been exercised: {status}");
        server.shutdown().await.unwrap();
        harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
    }
}

/// The host dies while a child intent is PENDING. After the lease expires another server reclaims the job: the pending
/// journal entry is resumed under the same effect key. The child's own recorded effects replay instead of repeating.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pending_nested_intent_resumes_after_host_restart_without_repeating_child_effects() {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let harness = Harness::new().await;
        let first = harness.start(lang, aip_test_support::test_database_url!().into(), Infrastructure::default()).await;
        let id = harness.enqueue(&first, "nestSlowRoot", json!({"n":5}), &format!("pending-{lang:?}")).await;
        for _ in 0..400 {
            if effects(&harness.events().await) > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(effects(&harness.events().await) > 0, "{lang:?}: child never ran");
        let before = harness.child_journal(&id).await;
        assert_eq!(before.len(), 1, "{lang:?}: {before:?}");
        assert_eq!(before[0].1, "PENDING", "{lang:?}: the child intent is committed before its worker starts and stays pending: {before:?}");
        let digest_before = harness
            .db
            .query_one(
                &format!("SELECT request_digest FROM {}.aip_effects WHERE run_id=$1::text::uuid AND effect_key=$2", harness.schema),
                &[&id, &before[0].0],
            )
            .await
            .unwrap()
            .get::<_, String>(0);
        // Host crash: abort the server task (kills its workers) and let the lease run out.
        drop(first);
        harness
            .db
            .execute(
                &format!("UPDATE {}.aip_jobs SET lease_until=clock_timestamp()-interval '1 second' WHERE id=$1::text::uuid", harness.schema),
                &[&id],
            )
            .await
            .unwrap();
        let second = harness.start(lang, aip_test_support::test_database_url!().into(), Infrastructure::default()).await;
        let status = harness.settled(&second, &id, 60).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        let after = harness.child_journal(&id).await;
        assert_eq!(after.len(), 1, "{lang:?}: {after:?}");
        assert_eq!(after[0].0, before[0].0, "{lang:?}: same effect key");
        assert_eq!(after[0].1, "SUCCEEDED", "{lang:?}");
        let digest_after = harness
            .db
            .query_one(
                &format!("SELECT request_digest FROM {}.aip_effects WHERE run_id=$1::text::uuid AND effect_key=$2", harness.schema),
                &[&id, &after[0].0],
            )
            .await
            .unwrap()
            .get::<_, String>(0);
        assert_eq!(digest_after, digest_before, "{lang:?}: the verified request digest is kept across the restart");
        let keys = harness.events().await;
        assert_eq!(effects(&keys), 1, "{lang:?}: stable-key effect replays: {keys:?}");
        assert_eq!(harness.all_journal(&id).await.iter().filter(|row| row.1 != "SUCCEEDED").count(), 0, "{lang:?}: nothing left unresolved");
        second.shutdown().await.unwrap();
        harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
    }
}

/// The same nested key reused with a different child input is refused with the journal's digest check, and the
/// child does not run for the changed input.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reused_nested_key_with_changed_input_is_refused_without_running_the_child() {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let harness = Harness::new().await;
        let server = harness.start(lang, aip_test_support::test_database_url!().into(), Infrastructure::default()).await;
        let id = harness.enqueue(&server, "nestDriftRoot", json!({"n":10}), &format!("drift-{lang:?}")).await;
        let status = harness.settled(&server, &id, 40).await;
        // A changed input under a reused key is a deterministic contract violation: it ends the job and is not retried.
        assert_eq!(status["run"]["state"], "FAILED", "{lang:?}: {status}");
        assert_eq!(status["run"]["error"], "WIRE.IDEMPOTENCY_MISMATCH", "{lang:?}: {status}");
        assert_eq!(status["run"]["attempt"], 2, "{lang:?}: {status}");
        let keys = harness.events().await;
        assert_eq!(runs(&keys), vec![1], "{lang:?}: the changed input never reached the child: {keys:?}");
        let journal = harness.child_journal(&id).await;
        assert_eq!(journal.len(), 1, "{lang:?}: {journal:?}");
        assert_eq!(journal[0].1, "SUCCEEDED", "{lang:?}: the original child result is untouched");
        server.shutdown().await.unwrap();
        harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
    }
}

/// The COMMIT of the child's journal settlement is lost. `AckDropFin` means PostgreSQL committed; `CutOnCommitSent`
/// means it did not. Either way the host cannot know, so the job ends WIRE.COMMIT_UNKNOWN, is not retried, and the
/// child body never runs a second time.
async fn child_journal_commit_loss(fault: Fault, committed: bool) {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let harness = Harness::new().await;
        let (proxy, fired) = start_after("SET state=$3,result=$4", fault).await;
        let server = harness.start(lang, aip_test_support::database_url_via_proxy(proxy.port()), Infrastructure::default()).await;
        let id = harness.enqueue(&server, "nestRoot", json!({"n":9,"holdMs":0}), &format!("ack-{lang:?}")).await;
        let status = harness.settled(&server, &id, 40).await;
        let phase = tokio::time::timeout(Duration::from_secs(2), fired)
            .await
            .unwrap_or_else(|_| panic!("{lang:?}: the proxy never injected its fault; {status}"))
            .unwrap();
        assert_eq!(status["run"]["state"], "FAILED", "{lang:?}/{fault:?}: phase={phase}; {status}");
        assert_eq!(status["run"]["error"], "WIRE.COMMIT_UNKNOWN", "{lang:?}/{fault:?}: {status}");
        assert_eq!(status["run"]["attempt"], 1, "{lang:?}/{fault:?}: an unknown COMMIT is not retried: {status}");
        let keys = harness.events().await;
        assert_eq!(runs(&keys), vec![1], "{lang:?}/{fault:?}: {keys:?}");
        let journal = harness.child_journal(&id).await;
        assert_eq!(journal.len(), 1, "{lang:?}/{fault:?}: {journal:?}");
        assert_eq!(journal[0].1, if committed { "SUCCEEDED" } else { "PENDING" }, "{lang:?}/{fault:?}: {journal:?}");
        server.shutdown().await.unwrap();
        harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nested_child_ends_commit_unknown_when_its_journal_commit_ack_is_lost() {
    child_journal_commit_loss(Fault::AckDropFin, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nested_child_ends_commit_unknown_when_its_journal_commit_never_reaches_postgres() {
    child_journal_commit_loss(Fault::CutOnCommitSent, false).await;
}
