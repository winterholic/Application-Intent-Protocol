#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! JOB-02/03/04 storage on a real MySQL 8.4 or MariaDB 11.4: the workflow parent row, its step rows, the instance lock, the signal
//! outcomes and payload expiry, the same contract the PostgreSQL store tests prove (`aip-execution/tests/workflow_store.rs`).
//! Run with `-- --ignored` against a run-owned container (`AIP_TEST_MYSQL_URL`, or `AIP_TEST_JOBS_URL` for MariaDB).
use aip_execution::workflow::{Finish, SignalOutcome, Spec, State};
use aip_execution::{Error, NewRun, Redrive};
use aip_migrate::mysql_driver::{MysqlDriver, mysql_async::prelude::Queryable};
use aip_migrate::mysql_jobs::MysqlJobStore;
use aip_migrate::mysql_workflows::MysqlWorkflowStore;
use serde_json::{Value, json};

const META: &str = "aip_t_wf_meta";
const SOURCE: &str = "aip_t_wf_src";
const FACTS: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Harness {
    driver: MysqlDriver,
    jobs: MysqlJobStore,
    store: MysqlWorkflowStore,
    _serial: tokio::sync::MutexGuard<'static, ()>,
}

impl Harness {
    async fn new() -> Self {
        let serial = SERIAL.lock().await;
        let var = if std::env::var("AIP_TEST_JOBS_URL").is_ok() { "AIP_TEST_JOBS_URL" } else { "AIP_TEST_MYSQL_URL" };
        let url = std::env::var(var).unwrap_or_else(|_| panic!("set {var} to a run-owned MySQL 8.4 or MariaDB 11.4 container"));
        aip_test_support::validate_mysql_admin_url(&url).unwrap_or_else(|reason| panic!("{var} is unsafe: {reason}"));
        let driver = MysqlDriver::connect(&url).await.expect("admin connection");
        let mut setup = driver.pool().get_conn().await.unwrap();
        for schema in [META, SOURCE] {
            setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
        }
        setup.query_drop(format!("CREATE DATABASE `{SOURCE}`")).await.unwrap();
        setup.query_drop(format!("CREATE TABLE `{SOURCE}`.`t` (id INT PRIMARY KEY) ENGINE=InnoDB")).await.unwrap();
        drop(setup);
        driver.ensure_meta_schema_bootstrap(META, SOURCE, FACTS).await.expect("meta bootstrap creates the job and workflow tables");
        let mariadb = url.starts_with("mariadb://");
        let (jobs, store) = (MysqlJobStore::new(META).unwrap(), MysqlWorkflowStore::new(META).unwrap());
        Self {
            driver,
            jobs: if mariadb { jobs.for_mariadb() } else { jobs },
            store: if mariadb { store.for_mariadb() } else { store },
            _serial: serial,
        }
    }

    async fn conn(&self) -> aip_migrate::mysql_driver::mysql_async::Conn {
        self.driver.pool().get_conn().await.unwrap()
    }

    async fn sql(&self, sql: String) {
        self.conn().await.query_drop(sql).await.unwrap();
    }

    async fn cell(&self, sql: String) -> Option<String> {
        self.conn().await.query_first::<Option<String>, _>(sql).await.unwrap().flatten()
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
        contract: "c".repeat(64),
        deployment: "d".repeat(64),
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
#[ignore = "live: needs a run-owned MySQL 8.4 or MariaDB 11.4 fixture (AIP_TEST_MYSQL_URL / AIP_TEST_JOBS_URL)"]
async fn a_workflow_is_one_idempotent_unclaimable_parent_with_one_row_per_step() {
    let h = Harness::new().await;
    let mut conn = h.conn().await;
    let first = h.store.start(&mut conn, start("k", json!({"urls":["a"]})), &spec()).await.unwrap();
    assert_eq!((first.state.as_str(), first.operation.as_str()), ("RUNNING", "approveFlow"));
    let replay = h.store.start(&mut conn, start("k", json!({"urls":["a"]})), &spec()).await.unwrap();
    assert_eq!(replay.id, first.id, "the same request under the same key converges on one workflow");
    let other = h.store.start(&mut conn, start("k", json!({"urls":["b"]})), &spec()).await;
    assert!(matches!(other, Err(Error::IdempotencyConflict)), "a different request under the key is a conflict: {other:?}");
    let mut delayed = start("k2", json!({}));
    delayed.delay_ms = spec().expire_ms;
    assert!(matches!(h.store.start(&mut conn, delayed, &spec()).await, Err(Error::InvalidRun)), "a delay cannot consume the whole workflow expiry");

    let steps = h.store.steps(&mut conn, &first.id, "owner-1").await.unwrap().unwrap();
    assert_eq!(
        steps.iter().map(|row| (row.step.as_str(), row.idx, row.state.as_str())).collect::<Vec<_>>(),
        [("approval", 0, "PENDING"), ("fetch", 0, "PENDING")]
    );
    assert!(h.store.steps(&mut conn, &first.id, "someone-else").await.unwrap().is_none(), "steps are the owner's");
    assert!(h.store.is_workflow(&mut conn, &first.id).await.unwrap());

    assert_eq!(h.cell(format!("SELECT lease_owner FROM `{META}`.`aip_jobs`")).await.as_deref(), Some("aip-workflow"));
    assert!(h.jobs.claim(&mut conn, "worker-1").await.unwrap().is_none(), "a workflow parent is never claimed");
    h.sql(format!(
        "UPDATE `{META}`.`aip_jobs` SET lease_until = UTC_TIMESTAMP(6) - INTERVAL 1 MINUTE, attempt_deadline = UTC_TIMESTAMP(6) - INTERVAL 1 MINUTE"
    ))
    .await;
    assert!(h.jobs.claim(&mut conn, "worker-1").await.unwrap().is_none(), "an expired lease marker is not a takeover either");
    h.sql(format!("UPDATE `{META}`.`aip_jobs` SET state = 'FAILED', lease_owner = NULL, result_expires_at = UTC_TIMESTAMP(6) + INTERVAL 1 HOUR"))
        .await;
    assert_eq!(h.jobs.redrive(&mut conn, &first.id, &"d".repeat(64)).await.unwrap(), Redrive::NotFailed, "a workflow is never redriven");
}

#[tokio::test]
#[ignore = "live: needs a run-owned MySQL 8.4 or MariaDB 11.4 fixture (AIP_TEST_MYSQL_URL / AIP_TEST_JOBS_URL)"]
async fn a_signal_settles_an_open_wait_once_and_reports_every_other_case() {
    let h = Harness::new().await;
    let mut conn = h.conn().await;
    let run = h.store.start(&mut conn, start("w", json!({"urls":[]})), &spec()).await.unwrap().id;
    let payload = json!({"approved": true});
    assert_eq!(h.store.record_signal(&mut conn, &run, "approval", "k1", &payload, 9).await.unwrap(), SignalOutcome::NotOpen);
    h.store.open_wait(&mut conn, &run, "approval", 60_000).await.unwrap();
    assert_eq!(h.cell(format!("SELECT state FROM `{META}`.`aip_workflow_steps` WHERE step = 'approval'")).await.as_deref(), Some("WAITING"));
    assert_eq!(h.store.record_signal(&mut conn, &run, "approval", "k1", &payload, 9).await.unwrap(), SignalOutcome::Accepted);
    assert_eq!(h.cell(format!("SELECT state FROM `{META}`.`aip_workflow_steps` WHERE step = 'approval'")).await.as_deref(), Some("SUCCEEDED"));
    assert_eq!(h.store.record_signal(&mut conn, &run, "approval", "k1", &payload, 9).await.unwrap(), SignalOutcome::Replayed);
    assert_eq!(h.store.record_signal(&mut conn, &run, "approval", "k1", &json!({"approved": false}), 9).await.unwrap(), SignalOutcome::KeyMismatch);
    assert_eq!(h.store.record_signal(&mut conn, &run, "approval", "k2", &payload, 9).await.unwrap(), SignalOutcome::AlreadySignalled);
    assert_eq!(h.cell(format!("SELECT CAST(signer_actor AS CHAR) FROM `{META}`.`aip_workflow_signals`")).await.as_deref(), Some("9"));

    let late = h.store.start(&mut conn, start("late", json!({"urls":[]})), &spec()).await.unwrap().id;
    h.store.open_wait(&mut conn, &late, "approval", 1).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    assert_eq!(h.store.record_signal(&mut conn, &late, "approval", "k", &payload, 9).await.unwrap(), SignalOutcome::Closed);
    assert_eq!(
        h.cell(format!("SELECT CAST(COUNT(*) AS CHAR) FROM `{META}`.`aip_workflow_signals` WHERE run_id = '{late}'")).await.as_deref(),
        Some("0")
    );
}

#[tokio::test]
#[ignore = "live: needs a run-owned MySQL 8.4 or MariaDB 11.4 fixture (AIP_TEST_MYSQL_URL / AIP_TEST_JOBS_URL)"]
async fn an_instance_is_locked_to_one_sweeper_finishes_once_and_loses_its_payloads_after_the_result_window() {
    let h = Harness::new().await;
    let mut conn = h.conn().await;
    let run = h.store.start(&mut conn, start("l", json!({"urls":[]})), &spec()).await.unwrap().id;
    assert!(h.store.any_due(&mut conn).await.unwrap());
    let mut first = h.conn().await;
    first.query_drop("START TRANSACTION").await.unwrap();
    let due = h.store.lock_due(&mut first).await.unwrap().expect("a new workflow is due at once");
    assert_eq!((due.run_id.as_str(), due.owner.as_str(), due.parent_state.as_str(), due.parent_expired), (run.as_str(), "owner-1", "RUNNING", false));
    let mut second = h.conn().await;
    second.query_drop("START TRANSACTION").await.unwrap();
    assert!(h.store.lock_due(&mut second).await.unwrap().is_none(), "another service instance skips a locked instance");
    second.query_drop("ROLLBACK").await.unwrap();
    h.store.schedule_next(&mut first, &run, Some(60_000)).await.unwrap();
    first.query_drop("COMMIT").await.unwrap();
    assert!(!h.store.any_due(&mut conn).await.unwrap(), "scheduled into the future");
    h.store.wake(&mut conn, &run).await.unwrap();
    assert!(h.store.any_due(&mut conn).await.unwrap(), "a wake makes it due again");

    h.store.open_wait(&mut conn, &run, "approval", 60_000).await.unwrap();
    h.store.record_signal(&mut conn, &run, "approval", "k", &json!({"approved": true}), 9).await.unwrap();
    h.store.set_state(&mut conn, &run, "fetch", 0, State::Succeeded, None, Some(&json!({"length": 3})), None).await.unwrap();
    let snapshot = h.store.snapshot(&mut conn, &run).await.unwrap();
    assert_eq!(
        snapshot.iter().map(|row| (row.step.as_str(), row.state.as_str())).collect::<Vec<_>>(),
        [("approval", "SUCCEEDED"), ("fetch", "SUCCEEDED")]
    );
    h.store.finish(&mut conn, &run, &Finish::Succeeded(json!({"approved": true}))).await.unwrap();
    h.store.finish(&mut conn, &run, &Finish::Failed("WIRE.JOB_FAILED".into())).await.unwrap();
    assert_eq!(h.cell(format!("SELECT state FROM `{META}`.`aip_jobs`")).await.as_deref(), Some("SUCCEEDED"));
    assert_eq!(h.cell(format!("SELECT JSON_EXTRACT(output, '$.approved') FROM `{META}`.`aip_jobs`")).await.as_deref(), Some("true"));
    assert_eq!(h.cell(format!("SELECT state FROM `{META}`.`aip_workflows`")).await.as_deref(), Some("SUCCEEDED"));
    assert_eq!(h.cell(format!("SELECT lease_owner FROM `{META}`.`aip_jobs`")).await, None);
    assert!(h.store.signal_target(&mut conn, &run).await.unwrap().is_none(), "a finished workflow is no signal target");

    h.store.expire_payloads(&mut conn).await.unwrap();
    let live = format!("SELECT CAST(COUNT(*) AS CHAR) FROM `{META}`.`aip_workflow_signals` WHERE JSON_LENGTH(payload) > 0");
    assert_eq!(h.cell(live.clone()).await.as_deref(), Some("1"), "payloads live through the result window");
    h.sql(format!("UPDATE `{META}`.`aip_jobs` SET result_expires_at = UTC_TIMESTAMP(6) - INTERVAL 1 SECOND")).await;
    h.store.expire_payloads(&mut conn).await.unwrap();
    assert_eq!(h.cell(live).await.as_deref(), Some("0"));
    assert_eq!(
        h.cell(format!("SELECT CAST(COUNT(*) AS CHAR) FROM `{META}`.`aip_workflow_steps` WHERE output IS NOT NULL")).await.as_deref(),
        Some("0")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: needs a dedicated MySQL 8.4 or MariaDB 11.4 container; run with -- --ignored"]
async fn mysql_workflow_admission_refuses_nonportable_parent_without_consuming_key() {
    let h = Harness::new().await;
    let mut c = h.conn().await;
    let spec = spec();
    let mut invalid = start("portable", json!({"urls":["a\0b"]}));
    assert_eq!(h.store.start(&mut c, invalid.clone(), &spec).await, Err(Error::InvalidRun));
    invalid.input = json!({"urls":["a"]});
    invalid.grant = json!({"bad\0key":true});
    assert_eq!(h.store.start(&mut c, invalid, &spec).await, Err(Error::InvalidRun));
    let mut invalid = start("portable", json!({"urls":["a"]}));
    invalid.trace_id = Some("bad\0trace".into());
    assert_eq!(h.store.start(&mut c, invalid, &spec).await, Err(Error::InvalidRun));
    let request = start("portable", json!({"urls":["a"]}));
    let accepted = h.store.start(&mut c, request.clone(), &spec).await.unwrap();
    let replay = h.store.start(&mut c, request, &spec).await.unwrap();
    assert_eq!(accepted.id, replay.id);
    assert_eq!(accepted.state, "RUNNING");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: needs a dedicated MySQL 8.4 or MariaDB 11.4 fixture; run with -- --ignored"]
async fn mysql_workflow_replay_sees_committed_duplicate_after_repeatable_read_snapshot() {
    use aip_migrate::mysql_driver::mysql_async::{IsolationLevel, TxOpts};
    let h = Harness::new().await;
    let mut connection = h.conn().await;
    let mut opts = TxOpts::default();
    opts.with_isolation_level(IsolationLevel::RepeatableRead);
    let strict: Option<(String, String)> = connection.query_first("SHOW VARIABLES LIKE 'innodb_snapshot_isolation'").await.unwrap();
    let strict = strict.is_some_and(|(_, value)| value == "ON");
    let mut old = connection.start_transaction(opts).await.unwrap();
    let count: Option<u64> = old.query_first(format!("SELECT COUNT(*) FROM {META}.aip_jobs")).await.unwrap();
    assert_eq!(count, Some(0));
    let mut other = h.conn().await;
    let request = start("snapshot-replay", json!({"urls":["a"]}));
    let spec = spec();
    let mut writer = other.start_transaction(TxOpts::default()).await.unwrap();
    let committed = h.store.start(&mut writer, request.clone(), &spec).await.unwrap();
    writer.commit().await.unwrap();
    let mut changed = request.clone();
    changed.actor += 1;
    let rejected = h.store.start(&mut old, changed.clone(), &spec).await;
    let replay = if strict {
        assert_eq!(rejected, Err(Error::SnapshotConflict));
        old.rollback().await.unwrap();
        let mut fresh = connection.start_transaction(TxOpts::default()).await.unwrap();
        assert_eq!(h.store.start(&mut fresh, changed, &spec).await, Err(Error::IdempotencyConflict));
        let replay = h.store.start(&mut fresh, request, &spec).await.unwrap();
        fresh.commit().await.unwrap();
        replay
    } else {
        assert_eq!(rejected, Err(Error::IdempotencyConflict));
        let replay = h.store.start(&mut old, request, &spec).await.unwrap();
        old.commit().await.unwrap();
        replay
    };
    assert_eq!(replay.id, committed.id);
    assert!(replay.replayed);
    let count: Option<u64> = other.query_first(format!("SELECT COUNT(*) FROM {META}.aip_jobs")).await.unwrap();
    assert_eq!(count, Some(1));
    let count: Option<u64> = other.query_first(format!("SELECT COUNT(*) FROM {META}.aip_workflow_steps")).await.unwrap();
    assert_eq!(count, Some(2));
    assert!(h.jobs.claim(&mut other, "worker").await.unwrap().is_none());
}

#[tokio::test]
#[ignore = "live: needs a run-owned MySQL 8.4 or MariaDB 11.4 fixture (AIP_TEST_MYSQL_URL / AIP_TEST_JOBS_URL)"]
async fn deferred_workflow_preserves_acceptance_expiry_and_delay_identity_across_connections() {
    let h = Harness::new().await;
    let mut conn = h.conn().await;
    let mut delayed = start("deferred", json!({"urls":[]}));
    delayed.delay_ms = 2_000;
    let run = h.store.start(&mut conn, delayed, &spec()).await.unwrap();
    assert_eq!(run.state, "RUNNING");
    assert!(!run.replayed);
    let mut replay = start("deferred", json!({"urls":[]}));
    replay.delay_ms = 2_000;
    let replayed = h.store.start(&mut conn, replay, &spec()).await.unwrap();
    assert_eq!(replayed.id, run.id);
    assert!(replayed.replayed);
    let mut mismatch = start("deferred", json!({"urls":[]}));
    mismatch.delay_ms = 2_001;
    assert!(matches!(h.store.start(&mut conn, mismatch, &spec()).await, Err(Error::IdempotencyConflict)));
    let schedule: Option<(i64,i64,i64,i64,i64)> = conn.exec_first(format!(
        "SELECT j.initial_delay_ms,j.next_run_at=w.next_check_at,j.next_run_at>UTC_TIMESTAMP(6),j.run_deadline>j.next_run_at,abs(TIMESTAMPDIFF(MICROSECOND,j.next_run_at,j.run_deadline)-3598000000)<10000 FROM {META}.aip_jobs j JOIN {META}.aip_workflows w ON w.run_id=j.id WHERE j.id=?"
    ), (&run.id,)).await.unwrap();
    assert_eq!(schedule, Some((2_000, 1, 1, 1, 1)));
    assert!(h.jobs.claim(&mut conn, "worker-delay").await.unwrap().is_none());
    assert!(!h.store.any_due(&mut conn).await.unwrap());
    assert!(h.store.lock_due(&mut conn).await.unwrap().is_none());
    assert_eq!(h.store.record_signal(&mut conn, &run.id, "approval", "early", &json!({"approved":true}), 9).await.unwrap(), SignalOutcome::NotOpen);
    h.store.wake(&mut conn, &run.id).await.unwrap();
    let mut second = h.conn().await;
    assert!(!h.store.any_due(&mut second).await.unwrap());
    assert!(h.store.lock_due(&mut second).await.unwrap().is_none());
    tokio::time::sleep(std::time::Duration::from_millis(2_050)).await;
    second.query_drop("START TRANSACTION").await.unwrap();
    let due = h.store.lock_due(&mut second).await.unwrap().expect("due after actual persisted delay");
    assert_eq!(due.run_id, run.id);
    assert!(!due.parent_expired);
    assert!(h.store.snapshot(&mut second, &run.id).await.unwrap().iter().all(|step| step.state == "PENDING"));
    second.query_drop("ROLLBACK").await.unwrap();
}

#[tokio::test]
#[ignore = "live: needs a run-owned MySQL 8.4 or MariaDB 11.4 fixture (AIP_TEST_MYSQL_URL / AIP_TEST_JOBS_URL)"]
async fn delayed_cancel_wakes_immediately_and_failed_pass_backoff_does_not_stall_another_instance() {
    let h = Harness::new().await;
    let mut conn = h.conn().await;
    let mut delayed = start("cancel-before-start", json!({"urls":[]}));
    delayed.delay_ms = 60_000;
    let cancelled = h.store.start(&mut conn, delayed, &spec()).await.unwrap().id;
    conn.query_drop("START TRANSACTION").await.unwrap();
    assert_eq!(h.jobs.cancel(&mut conn, &cancelled, "owner-1").await.unwrap().unwrap().state, "CANCEL_REQUESTED");
    h.store.wake(&mut conn, &cancelled).await.unwrap();
    conn.query_drop("COMMIT").await.unwrap();
    let mut coordinator = h.conn().await;
    coordinator.query_drop("START TRANSACTION").await.unwrap();
    let due = h.store.lock_due(&mut coordinator).await.unwrap().unwrap();
    assert_eq!((due.run_id.as_str(), due.parent_state.as_str()), (cancelled.as_str(), "CANCEL_REQUESTED"));
    assert!(h.store.snapshot(&mut coordinator, &cancelled).await.unwrap().iter().all(|step| step.state == "PENDING"));
    coordinator.query_drop("SAVEPOINT aip_test_failed_pass").await.unwrap();
    h.store.open_wait(&mut coordinator, &cancelled, "approval", 60_000).await.unwrap();
    coordinator.query_drop("ROLLBACK TO SAVEPOINT aip_test_failed_pass").await.unwrap();
    coordinator.query_drop("RELEASE SAVEPOINT aip_test_failed_pass").await.unwrap();
    h.store.defer_failed_pass(&mut coordinator, &cancelled).await.unwrap();
    coordinator.query_drop("COMMIT").await.unwrap();
    assert!(h.store.snapshot(&mut conn, &cancelled).await.unwrap().iter().all(|step| step.state == "PENDING"));
    let other = h.store.start(&mut conn, start("other", json!({"urls":[]})), &spec()).await.unwrap().id;
    coordinator.query_drop("START TRANSACTION").await.unwrap();
    assert_eq!(h.store.lock_due(&mut coordinator).await.unwrap().unwrap().run_id, other);
    h.store.finish(&mut coordinator, &other, &Finish::Cancelled).await.unwrap();
    coordinator.query_drop("COMMIT").await.unwrap();
    h.store.wake(&mut conn, &cancelled).await.unwrap();
    coordinator.query_drop("START TRANSACTION").await.unwrap();
    assert_eq!(h.store.lock_due(&mut coordinator).await.unwrap().unwrap().run_id, cancelled);
    h.store.finish(&mut coordinator, &cancelled, &Finish::Cancelled).await.unwrap();
    coordinator.query_drop("COMMIT").await.unwrap();
    assert_eq!(h.jobs.status(&mut conn, &cancelled, "owner-1").await.unwrap().unwrap().state, "CANCELLED");
}

#[tokio::test]
#[ignore = "live: needs a run-owned MySQL 8.4 or MariaDB 11.4 fixture (AIP_TEST_MYSQL_URL / AIP_TEST_JOBS_URL)"]
async fn a_deferred_workflow_that_outlives_its_acceptance_deadline_is_due_only_for_expiry() {
    let h = Harness::new().await;
    let mut conn = h.conn().await;
    let mut short = spec();
    short.expire_ms = 1_000;
    let mut delayed = start("expired-before-pass", json!({"urls":[]}));
    delayed.delay_ms = 500;
    let run = h.store.start(&mut conn, delayed, &short).await.unwrap().id;
    assert!(!h.store.any_due(&mut conn).await.unwrap());
    assert!(h.store.lock_due(&mut conn).await.unwrap().is_none());
    tokio::time::sleep(std::time::Duration::from_millis(1_050)).await;
    let mut restarted = h.conn().await;
    restarted.query_drop("START TRANSACTION").await.unwrap();
    let due = h.store.lock_due(&mut restarted).await.unwrap().unwrap();
    assert_eq!(due.run_id, run);
    assert!(due.parent_expired);
    assert!(h.store.snapshot(&mut restarted, &run).await.unwrap().iter().all(|step| step.state == "PENDING"));
    assert!(h.jobs.claim(&mut restarted, "restart-worker").await.unwrap().is_none());
    restarted.query_drop("ROLLBACK").await.unwrap();
}

#[tokio::test]
#[ignore = "live: needs a run-owned MySQL 8.4 or MariaDB 11.4 fixture (AIP_TEST_MYSQL_URL / AIP_TEST_JOBS_URL)"]
async fn failed_pass_backoff_respects_future_expiry_but_remains_bounded_after_expiry() {
    let h = Harness::new().await;
    let mut conn = h.conn().await;
    let mut short = spec();
    short.expire_ms = 2_000;
    let id = h.store.start(&mut conn, start("backoff-deadline", json!({"urls":[]})), &short).await.unwrap().id;
    let mut coordinator = h.conn().await;
    coordinator.query_drop("START TRANSACTION").await.unwrap();
    assert_eq!(h.store.lock_due(&mut coordinator).await.unwrap().unwrap().run_id, id);
    h.store.defer_failed_pass(&mut coordinator, &id).await.unwrap();
    let clamped: Option<i64> = coordinator
        .exec_first(
            format!("SELECT w.next_check_at=j.run_deadline FROM {META}.aip_workflows w JOIN {META}.aip_jobs j ON j.id=w.run_id WHERE w.run_id=?"),
            (&id,),
        )
        .await
        .unwrap();
    assert_eq!(clamped, Some(1));
    coordinator.query_drop("COMMIT").await.unwrap();
    conn.exec_drop(format!("UPDATE {META}.aip_jobs SET run_deadline=UTC_TIMESTAMP(6)-INTERVAL 1 SECOND WHERE id=?"), (&id,)).await.unwrap();
    h.store.wake(&mut conn, &id).await.unwrap();
    coordinator.query_drop("START TRANSACTION").await.unwrap();
    assert!(h.store.lock_due(&mut coordinator).await.unwrap().unwrap().parent_expired);
    h.store.defer_failed_pass(&mut coordinator, &id).await.unwrap();
    let bounded: Option<i64> = coordinator
        .exec_first(
            format!(
                "SELECT next_check_at>UTC_TIMESTAMP(6) AND next_check_at<=UTC_TIMESTAMP(6)+INTERVAL 5 SECOND FROM {META}.aip_workflows WHERE run_id=?"
            ),
            (&id,),
        )
        .await
        .unwrap();
    assert_eq!(bounded, Some(1));
    coordinator.query_drop("ROLLBACK").await.unwrap();
}
