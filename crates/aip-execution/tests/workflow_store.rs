//! JOB-02/03/04 storage: the workflow parent row, its step rows, the instance lock, the signal outcomes and payload expiry on
//! a real PostgreSQL. The decisions over these rows are the pure unit tests of `aip_execution::workflow`.
use aip_execution::workflow::{self, Finish, SignalOutcome, Spec, State};
use aip_execution::{Error, NewRun, Redrive, Store, ddl};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_postgres::{Client, NoTls};

const DB: &str = aip_test_support::test_database_url!();
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Db {
    client: Client,
    schema: String,
}

impl Db {
    async fn new() -> Self {
        let schema = format!("aip_wfstore_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let (client, connection) = tokio_postgres::connect(DB, NoTls).await.expect("connect to local test PostgreSQL");
        tokio::spawn(async move {
            let _ = connection.await;
        });
        client.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        client.batch_execute(&ddl(&schema).unwrap()).await.unwrap();
        client.batch_execute(&workflow::ddl(&schema).unwrap()).await.unwrap();
        Self { client, schema }
    }
    fn jobs(&self) -> Store {
        Store::new(&self.schema).unwrap()
    }
    fn store(&self) -> workflow::Store {
        workflow::Store::new(&self.schema).unwrap()
    }
    async fn text(&self, sql: &str) -> Option<String> {
        self.client.query_one(sql, &[]).await.unwrap().get(0)
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        let schema = self.schema.clone();
        std::thread::spawn(move || {
            let _ =
                std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).output();
        })
        .join()
        .unwrap();
    }
}

fn spec() -> Spec {
    let facts = json!({"workflow": {"expireMs": 3_600_000, "failure": "collect", "steps": [
        {"name":"fetch","after":[],"operation":"fetchPage","each":{"over":{"path":["input","urls"]},"as":"url","max":2,"bound":8},"with":{"url":{"path":["url"]}}},
        {"name":"approval","after":["fetch"],"wait":{"signal":"approve","timeoutMs":60_000},"payload":[["approved","Bool",null]]}
    ], "result": {"approved":{"path":["approval","approved"]}}}});
    Spec::from_facts(&facts).unwrap()
}

fn start(key: &str, input: Value) -> NewRun {
    NewRun {
        owner: "owner-1".into(),
        actor: 7,
        grant: json!({"issuer":"https://issuer.example","subject":"s"}),
        operation: "approveFlow".into(),
        contract: "contract-a".into(),
        deployment: "deployment-a".into(),
        implementation: "workflow".into(),
        input,
        key: key.into(),
        timeout_ms: 3_600_000,
        max_attempts: 1,
        ttl_ms: 60_000,
        delay_ms: 0,
        trace_id: None,
    }
}

#[tokio::test]
async fn a_workflow_is_one_idempotent_unclaimable_parent_with_one_row_per_step() {
    let db = Db::new().await;
    let (jobs, store) = (db.jobs(), db.store());
    let first = store.start(&db.client, start("k", json!({"urls":["a"]})), &spec()).await.unwrap();
    assert_eq!((first.state.as_str(), first.operation.as_str()), ("RUNNING", "approveFlow"));
    let replay = store.start(&db.client, start("k", json!({"urls":["a"]})), &spec()).await.unwrap();
    assert_eq!(replay.id, first.id, "the same request under the same key converges on one workflow");
    let other = store.start(&db.client, start("k", json!({"urls":["b"]})), &spec()).await;
    assert!(matches!(other, Err(Error::IdempotencyConflict)), "a different request under the key is a conflict: {other:?}");
    let mut delayed = start("k2", json!({}));
    delayed.delay_ms = 1;
    assert!(matches!(store.start(&db.client, delayed, &spec()).await, Err(Error::InvalidRun)), "a workflow has no delay");

    let steps = store.steps(&db.client, &first.id, "owner-1").await.unwrap().unwrap();
    assert_eq!(
        steps.iter().map(|row| (row.step.as_str(), row.idx, row.state.as_str())).collect::<Vec<_>>(),
        [("approval", 0, "PENDING"), ("fetch", 0, "PENDING")]
    );
    assert!(store.steps(&db.client, &first.id, "someone-else").await.unwrap().is_none(), "steps are the owner's");
    assert!(store.is_workflow(&db.client, &first.id).await.unwrap());

    // Never a worker run: it holds a lease owner no worker uses, a far deadline, and the claim and redrive paths ignore it.
    assert_eq!(db.text(&format!("SELECT lease_owner FROM {}.aip_jobs", db.schema)).await.as_deref(), Some("aip-workflow"));
    assert!(jobs.claim(&db.client, "worker-1").await.unwrap().is_none(), "a workflow parent is never claimed");
    db.client
        .batch_execute(&format!("UPDATE {}.aip_jobs SET lease_until=now()-interval '1 minute',attempt_deadline=now()-interval '1 minute'", db.schema))
        .await
        .unwrap();
    assert!(jobs.claim(&db.client, "worker-1").await.unwrap().is_none(), "an expired lease marker is not a takeover either");
    db.client
        .batch_execute(&format!("UPDATE {}.aip_jobs SET state='FAILED',lease_owner=NULL,result_expires_at=now()+interval '1 hour'", db.schema))
        .await
        .unwrap();
    assert_eq!(jobs.redrive(&db.client, &first.id, "deployment-a").await.unwrap(), Redrive::NotFailed, "a workflow is never redriven");
}

#[tokio::test]
async fn a_signal_settles_an_open_wait_once_and_reports_every_other_case() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.start(&db.client, start("w", json!({"urls":[]})), &spec()).await.unwrap().id;
    let payload = json!({"approved": true});
    let signal = |key: &'static str, payload: &Value| {
        let (store, client, run, payload) = (&store, &db.client, &run, payload.clone());
        async move { store.record_signal(client, run, "approval", key, &payload, 9).await.unwrap() }
    };
    assert_eq!(signal("k1", &payload).await, SignalOutcome::NotOpen, "a step that has not opened its wait takes no signal");
    store.open_wait(&db.client, &run, "approval", 60_000).await.unwrap();
    assert_eq!(db.text(&format!("SELECT state FROM {}.aip_workflow_steps WHERE step='approval'", db.schema)).await.as_deref(), Some("WAITING"));
    assert_eq!(signal("k1", &payload).await, SignalOutcome::Accepted);
    assert_eq!(db.text(&format!("SELECT state FROM {}.aip_workflow_steps WHERE step='approval'", db.schema)).await.as_deref(), Some("SUCCEEDED"));
    assert_eq!(signal("k1", &payload).await, SignalOutcome::Replayed);
    assert_eq!(signal("k1", &json!({"approved": false})).await, SignalOutcome::KeyMismatch);
    assert_eq!(signal("k2", &payload).await, SignalOutcome::AlreadySignalled);
    assert_eq!(db.text(&format!("SELECT signer_actor::text FROM {}.aip_workflow_signals", db.schema)).await.as_deref(), Some("9"));

    // A signal at or after the bound loses to expiry, decided by the database clock under the row lock.
    let late = store.start(&db.client, start("late", json!({"urls":[]})), &spec()).await.unwrap().id;
    store.open_wait(&db.client, &late, "approval", 1).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    assert_eq!(store.record_signal(&db.client, &late, "approval", "k", &payload, 9).await.unwrap(), SignalOutcome::Closed);
    assert_eq!(
        db.text(&format!("SELECT count(*)::text FROM {}.aip_workflow_signals WHERE run_id='{late}'::uuid", db.schema)).await.as_deref(),
        Some("0")
    );
}

#[tokio::test]
async fn an_instance_is_locked_to_one_sweeper_finishes_once_and_loses_its_payloads_after_the_result_window() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.start(&db.client, start("l", json!({"urls":[]})), &spec()).await.unwrap().id;
    let (mut a, mut b) = (Client2::new().await, Client2::new().await);
    let first = a.tx().await;
    let due = store.lock_due(&first).await.unwrap().expect("a new workflow is due at once");
    assert_eq!((due.run_id.as_str(), due.owner.as_str(), due.parent_state.as_str(), due.parent_expired), (run.as_str(), "owner-1", "RUNNING", false));
    let second = b.tx().await;
    assert!(store.lock_due(&second).await.unwrap().is_none(), "another service instance skips a locked instance");
    second.rollback().await.unwrap();
    store.schedule_next(&first, &run, Some(60_000)).await.unwrap();
    first.commit().await.unwrap();
    let next = db.text(&format!("SELECT (next_check_at>now()+interval '30 seconds')::text FROM {}.aip_workflows", db.schema)).await;
    assert_eq!(next.as_deref(), Some("true"));
    store.wake(&db.client, &run).await.unwrap();
    assert!(store.lock_due(&db.client).await.unwrap().is_some(), "a wake makes it due again");

    // Settling writes the parent and the workflow row together, once.
    store.open_wait(&db.client, &run, "approval", 60_000).await.unwrap();
    store.record_signal(&db.client, &run, "approval", "k", &json!({"approved": true}), 9).await.unwrap();
    store.set_state(&db.client, &run, "fetch", 0, State::Succeeded, None, Some(&json!({"length": 3})), None).await.unwrap();
    store.finish(&db.client, &run, &Finish::Succeeded(json!({"approved": true}))).await.unwrap();
    store.finish(&db.client, &run, &Finish::Failed("WIRE.JOB_FAILED".into())).await.unwrap();
    assert_eq!(
        db.text(&format!("SELECT state||'/'||output::text FROM {}.aip_jobs", db.schema)).await.as_deref(),
        Some(r#"SUCCEEDED/{"approved": true}"#)
    );
    assert_eq!(db.text(&format!("SELECT state FROM {}.aip_workflows", db.schema)).await.as_deref(), Some("SUCCEEDED"));
    assert_eq!(db.text(&format!("SELECT lease_owner FROM {}.aip_jobs", db.schema)).await, None);
    let target = store.signal_target(&db.client, &run).await.unwrap();
    assert!(target.is_none(), "a finished workflow is no signal target");

    store.expire_payloads(&db.client).await.unwrap();
    assert_eq!(
        db.text(&format!("SELECT count(*)::text FROM {}.aip_workflow_signals WHERE payload<>'{{}}'::jsonb", db.schema)).await.as_deref(),
        Some("1"),
        "payloads live through the result window"
    );
    db.client.batch_execute(&format!("UPDATE {}.aip_jobs SET result_expires_at=now()-interval '1 second'", db.schema)).await.unwrap();
    store.expire_payloads(&db.client).await.unwrap();
    assert_eq!(
        db.text(&format!("SELECT count(*)::text FROM {}.aip_workflow_signals WHERE payload<>'{{}}'::jsonb", db.schema)).await.as_deref(),
        Some("0")
    );
    assert_eq!(db.text(&format!("SELECT count(*)::text FROM {}.aip_workflow_steps WHERE output IS NOT NULL", db.schema)).await.as_deref(), Some("0"));
}

/// A second connection for the lock test: its transaction holds the instance lock until it ends.
struct Client2(Client);
impl Client2 {
    async fn new() -> Self {
        let (client, connection) = tokio_postgres::connect(DB, NoTls).await.unwrap();
        tokio::spawn(async move {
            let _ = connection.await;
        });
        Self(client)
    }
    async fn tx(&mut self) -> tokio_postgres::Transaction<'_> {
        self.0.transaction().await.unwrap()
    }
}

#[tokio::test]
async fn postgres_workflow_admission_refuses_nonportable_parent_without_consuming_key() {
    let db = Db::new().await;
    let store = db.store();
    let spec = spec();
    let mut invalid = start("portable", json!({"urls":["a\0b"]}));
    assert_eq!(store.start(&db.client, invalid.clone(), &spec).await, Err(Error::InvalidRun));
    invalid.input = json!({"urls":["a"]});
    invalid.grant = json!({"bad\0key":true});
    assert_eq!(store.start(&db.client, invalid, &spec).await, Err(Error::InvalidRun));
    let mut invalid = start("portable", json!({"urls":["a"]}));
    invalid.trace_id = Some("bad\0trace".into());
    assert_eq!(store.start(&db.client, invalid, &spec).await, Err(Error::InvalidRun));
    let request = start("portable", json!({"urls":["a"]}));
    let accepted = store.start(&db.client, request.clone(), &spec).await.unwrap();
    let replay = store.start(&db.client, request, &spec).await.unwrap();
    assert_eq!(accepted.id, replay.id);
    assert_eq!(accepted.state, "RUNNING");
}
