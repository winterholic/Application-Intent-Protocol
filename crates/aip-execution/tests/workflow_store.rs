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
    delayed.delay_ms = spec().expire_ms;
    assert!(matches!(store.start(&db.client, delayed, &spec()).await, Err(Error::InvalidRun)), "a delay cannot consume the whole workflow expiry");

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

#[tokio::test]
async fn deferred_workflow_preserves_acceptance_expiry_and_delay_identity_across_connections() {
    let db = Db::new().await;
    let store = db.store();
    let mut delayed = start("deferred", json!({"urls":[]}));
    delayed.delay_ms = 2_000;
    let run = store.start(&db.client, delayed, &spec()).await.unwrap();
    assert_eq!(run.state, "RUNNING");
    assert!(!run.replayed);
    let mut replay = start("deferred", json!({"urls":[]}));
    replay.delay_ms = 2_000;
    let replayed = store.start(&db.client, replay, &spec()).await.unwrap();
    assert_eq!(replayed.id, run.id);
    assert!(replayed.replayed);
    let mut mismatch = start("deferred", json!({"urls":[]}));
    mismatch.delay_ms = 2_001;
    assert!(matches!(store.start(&db.client, mismatch, &spec()).await, Err(Error::IdempotencyConflict)));
    let schedule = db.client.query_one(&format!(
        "SELECT j.initial_delay_ms, j.next_run_at=w.next_check_at, j.next_run_at>clock_timestamp(), j.run_deadline>j.next_run_at, abs(extract(epoch FROM (j.run_deadline-j.next_run_at))*1000-3598000)<10 FROM {}.aip_jobs j JOIN {}.aip_workflows w ON w.run_id=j.id WHERE j.id=$1::text::uuid",
        db.schema, db.schema), &[&run.id]).await.unwrap();
    assert_eq!(schedule.get::<_, i64>(0), 2_000);
    for i in 1..=4 {
        assert!(schedule.get::<_, bool>(i));
    }
    assert!(db.jobs().claim(&db.client, "worker-delay").await.unwrap().is_none());
    assert!(store.lock_due(&db.client).await.unwrap().is_none());
    assert_eq!(store.record_signal(&db.client, &run.id, "approval", "early", &json!({"approved":true}), 9).await.unwrap(), SignalOutcome::NotOpen);
    // A spurious wake does not promote a delayed running parent.
    store.wake(&db.client, &run.id).await.unwrap();
    let mut second = Client2::new().await;
    let tx = second.tx().await;
    assert!(store.lock_due(&tx).await.unwrap().is_none());
    tx.rollback().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(2_050)).await;
    let tx = second.tx().await;
    let due = store.lock_due(&tx).await.unwrap().expect("due after actual persisted delay");
    assert_eq!(due.run_id, run.id);
    assert!(!due.parent_expired);
    assert!(store.snapshot(&tx, &run.id).await.unwrap().iter().all(|step| step.state == "PENDING"));
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn delayed_cancel_wakes_immediately_and_failed_pass_backoff_does_not_stall_another_instance() {
    let db = Db::new().await;
    let store = db.store();
    let mut delayed = start("cancel-before-start", json!({"urls":[]}));
    delayed.delay_ms = 60_000;
    let cancelled = store.start(&db.client, delayed, &spec()).await.unwrap().id;
    let mut owner = Client2::new().await;
    let tx = owner.tx().await;
    assert_eq!(db.jobs().cancel(&tx, &cancelled, "owner-1").await.unwrap().unwrap().state, "CANCEL_REQUESTED");
    store.wake(&tx, &cancelled).await.unwrap();
    tx.commit().await.unwrap();
    let mut coordinator = Client2::new().await;
    let mut tx = coordinator.tx().await;
    let due = store.lock_due(&tx).await.unwrap().unwrap();
    assert_eq!((due.run_id.as_str(), due.parent_state.as_str()), (cancelled.as_str(), "CANCEL_REQUESTED"));
    assert!(store.snapshot(&tx, &cancelled).await.unwrap().iter().all(|step| step.state == "PENDING"));
    let savepoint = tx.transaction().await.unwrap();
    store.open_wait(&savepoint, &cancelled, "approval", 60_000).await.unwrap();
    savepoint.rollback().await.unwrap();
    store.defer_failed_pass(&tx, &cancelled).await.unwrap();
    tx.commit().await.unwrap();
    assert!(store.snapshot(&db.client, &cancelled).await.unwrap().iter().all(|step| step.state == "PENDING"));
    let other = store.start(&db.client, start("other", json!({"urls":[]})), &spec()).await.unwrap().id;
    let tx = coordinator.tx().await;
    assert_eq!(store.lock_due(&tx).await.unwrap().unwrap().run_id, other);
    store.finish(&tx, &other, &Finish::Cancelled).await.unwrap();
    tx.commit().await.unwrap();
    // A later wake wins over the committed bounded backoff.
    store.wake(&db.client, &cancelled).await.unwrap();
    let tx = coordinator.tx().await;
    assert_eq!(store.lock_due(&tx).await.unwrap().unwrap().run_id, cancelled);
    store.finish(&tx, &cancelled, &Finish::Cancelled).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(db.jobs().status(&db.client, &cancelled, "owner-1").await.unwrap().unwrap().state, "CANCELLED");
}

#[tokio::test]
async fn a_deferred_workflow_that_outlives_its_acceptance_deadline_is_due_only_for_expiry() {
    let db = Db::new().await;
    let store = db.store();
    let mut short = spec();
    short.expire_ms = 1_000;
    let mut delayed = start("expired-before-pass", json!({"urls":[]}));
    delayed.delay_ms = 500;
    let run = store.start(&db.client, delayed, &short).await.unwrap().id;
    assert!(store.lock_due(&db.client).await.unwrap().is_none());
    // No coordinator runs during the actual delay or the remaining budget.
    tokio::time::sleep(std::time::Duration::from_millis(1_050)).await;
    let mut restarted = Client2::new().await;
    let tx = restarted.tx().await;
    let due = store.lock_due(&tx).await.unwrap().unwrap();
    assert_eq!(due.run_id, run);
    assert!(due.parent_expired);
    assert!(store.snapshot(&tx, &run).await.unwrap().iter().all(|step| step.state == "PENDING"));
    assert!(db.jobs().claim(&tx, "restart-worker").await.unwrap().is_none());
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn failed_pass_backoff_respects_future_expiry_but_remains_bounded_after_expiry() {
    let db = Db::new().await;
    let store = db.store();
    let mut short = spec();
    short.expire_ms = 2_000;
    let id = store.start(&db.client, start("backoff-deadline", json!({"urls":[]})), &short).await.unwrap().id;
    let mut coordinator = Client2::new().await;
    let tx = coordinator.tx().await;
    assert_eq!(store.lock_due(&tx).await.unwrap().unwrap().run_id, id);
    store.defer_failed_pass(&tx, &id).await.unwrap();
    assert!(
        tx.query_one(
            &format!(
                "SELECT w.next_check_at=j.run_deadline FROM {}.aip_workflows w JOIN {}.aip_jobs j ON j.id=w.run_id WHERE w.run_id=$1::text::uuid",
                db.schema, db.schema
            ),
            &[&id]
        )
        .await
        .unwrap()
        .get::<_, bool>(0)
    );
    tx.commit().await.unwrap();
    // Expire the fixture-owned parent and wake, as a recovered coordinator
    // would see after the acceptance deadline. Do not spin on a poison due row.
    db.client
        .execute(&format!("UPDATE {}.aip_jobs SET run_deadline=clock_timestamp()-interval '1 second' WHERE id=$1::text::uuid", db.schema), &[&id])
        .await
        .unwrap();
    store.wake(&db.client, &id).await.unwrap();
    let tx = coordinator.tx().await;
    assert!(store.lock_due(&tx).await.unwrap().unwrap().parent_expired);
    store.defer_failed_pass(&tx, &id).await.unwrap();
    assert!(tx.query_one(&format!("SELECT next_check_at>clock_timestamp() AND next_check_at<=clock_timestamp()+interval '5 seconds' FROM {}.aip_workflows WHERE run_id=$1::text::uuid",db.schema), &[&id]).await.unwrap().get::<_,bool>(0));
    tx.rollback().await.unwrap();
}

/// BIZ-02: `step.failures` is computed from the rows a restarted coordinator reads back, never from memory. The item errors
/// are written by one connection and the list is planned and finished by others, as after a service restart.
#[tokio::test]
async fn collected_failures_survive_a_restart_and_reach_the_parent_result() {
    let db = Db::new().await;
    let store = db.store();
    let facts = json!({"workflow": {"expireMs": 3_600_000, "failure": "collect", "steps": [
        {"name":"fetch","after":[],"operation":"fetchPage","each":{"over":{"path":["input","urls"]},"as":"url","max":2,"bound":8},"with":{"url":{"path":["url"]}}}
    ], "result": {"failures":{"path":["fetch","failures"],"failures":true},"failed":{"path":["fetch","failed"]}}}});
    let spec = Spec::from_facts(&facts).unwrap();
    let input = json!({"urls":["a","b","c","d"]});
    let run = store.start(&db.client, start("collect", input.clone()), &spec).await.unwrap().id;
    store.expand(&db.client, &run, "fetch", 4).await.unwrap();
    let ok = json!({"length": 3});
    store.set_state(&db.client, &run, "fetch", 0, State::Succeeded, None, Some(&ok), None).await.unwrap();
    store.set_state(&db.client, &run, "fetch", 1, State::Failed, None, None, Some("WIRE.RULE_REFUSED NOT_READY")).await.unwrap();
    store.set_state(&db.client, &run, "fetch", 2, State::Succeeded, None, Some(&ok), None).await.unwrap();
    store.set_state(&db.client, &run, "fetch", 3, State::Failed, None, None, Some("WIRE.DEADLINE_EXCEEDED")).await.unwrap();

    // A new connection (the restarted coordinator) reads the rows and plans from them alone.
    let restarted = Client2::new().await;
    let insts: Vec<workflow::Inst> = store
        .snapshot(&restarted.0, &run)
        .await
        .unwrap()
        .into_iter()
        .map(|row| workflow::Inst {
            step: row.step,
            idx: row.idx,
            fan_n: row.fan_n,
            state: State::parse(&row.state).unwrap(),
            job_id: row.job_id,
            output: row.output,
            error: row.error,
            wait_expired: row.wait_expired,
        })
        .collect();
    let plan = workflow::plan(&spec, &input, &insts, workflow::Mode::Run);
    let expected = json!({"failures": ["1:WIRE.RULE_REFUSED:NOT_READY", "3:WIRE.DEADLINE_EXCEEDED"], "failed": 2});
    assert_eq!(plan.finish, Some(Finish::Succeeded(expected.clone())));
    let Some(finish) = plan.finish else { unreachable!() };
    store.finish(&restarted.0, &run, &finish).await.unwrap();
    assert_eq!(
        db.text(&format!("SELECT output::jsonb::text FROM {}.aip_jobs WHERE id='{run}'::uuid", db.schema))
            .await
            .map(|text| serde_json::from_str::<Value>(&text).unwrap()),
        Some(expected),
        "the parent result carries the list"
    );
}
