#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! WBS 7.2.1.3: the durable job store over a real MySQL 8.4: idempotent enqueue, claim by `SKIP LOCKED`, leases with fencing epochs,
//! retry and deadlines, cancel, payload expiry, operator list and redrive.
//! Run with `-- --ignored` against a run-owned container (`scripts/mysql-live-fixture.sh`).
use aip_execution::{Error, NewRun, Redrive};
use aip_migrate::mysql_driver::{MysqlDriver, mysql_async::prelude::Queryable};
use aip_migrate::mysql_jobs::MysqlJobStore;
use aip_migrate::mysql_outbox::{MysqlOutboxRelay, RelayError};
use serde_json::json;

const META: &str = "aip_t_jobs_meta";
const SOURCE: &str = "aip_t_jobs_src";
const FACTS: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

fn run(key: &str) -> NewRun {
    NewRun {
        owner: "owner-1".into(),
        actor: 7,
        grant: json!({"issuer": "https://issuer.example", "subject": "s"}),
        operation: "Order.settle".into(),
        contract: "c".repeat(64),
        deployment: "d".repeat(64),
        implementation: "i".repeat(64),
        input: json!({"order": 1, "note": "한글"}),
        key: key.into(),
        timeout_ms: 5_000,
        max_attempts: 3,
        ttl_ms: 60_000,
        delay_ms: 0,
        trace_id: Some("0af7651916cd43dd8448eb211c80319c".into()),
    }
}

/// The tests share one schema pair, so they must not run at the same time.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Harness {
    driver: MysqlDriver,
    store: MysqlJobStore,
    _serial: tokio::sync::MutexGuard<'static, ()>,
    is_mariadb: bool,
}

impl Harness {
    async fn new() -> Self {
        let serial = SERIAL.lock().await;
        // The job store runs on MySQL 8.4 and on MariaDB 11.4: `AIP_TEST_JOBS_URL` picks the engine, MySQL by default.
        let var = if std::env::var("AIP_TEST_JOBS_URL").is_ok() { "AIP_TEST_JOBS_URL" } else { "AIP_TEST_MYSQL_URL" };
        let url = std::env::var(var).unwrap_or_else(|_| panic!("set {var} to a run-owned MySQL 8.4 or MariaDB 11.4 container"));
        aip_test_support::validate_mysql_admin_url(&url).unwrap_or_else(|reason| panic!("{var} is unsafe: {reason}"));
        let driver = MysqlDriver::connect(&url).await.expect("admin connection");
        aip_migrate::mysql_backend::check_job_store_profile(&driver).await.expect("the server runs the job store");
        let mut setup = driver.pool().get_conn().await.unwrap();
        for schema in [META, SOURCE] {
            setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
        }
        setup.query_drop(format!("CREATE DATABASE `{SOURCE}`")).await.unwrap();
        setup.query_drop(format!("CREATE TABLE `{SOURCE}`.`t` (id INT PRIMARY KEY) ENGINE=InnoDB")).await.unwrap();
        drop(setup);
        let store = MysqlJobStore::new(META).unwrap();
        driver.ensure_meta_schema_bootstrap(META, SOURCE, FACTS).await.expect("meta bootstrap creates the job tables");
        Self {
            driver,
            store: if url.starts_with("mariadb://") { store.for_mariadb() } else { store },
            _serial: serial,
            is_mariadb: url.starts_with("mariadb://"),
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_job_store_oversized_completed_invocation_is_terminal() {
    let h = Harness::new().await;
    let mut c = h.conn().await;
    let run = h.store.enqueue(&mut c, run("large-completed")).await.unwrap();
    let lease = h.store.claim(&mut c, "worker-a").await.unwrap().unwrap();
    let output = json!({"data":"x".repeat(1 << 20)});
    assert_eq!(h.store.finish_or_fail_oversized(&mut c, &lease, output.clone()).await.unwrap(), Some("FAILED"));
    let status = h.store.status(&mut c, &run.id, "owner-1").await.unwrap().unwrap();
    assert_eq!(status.state, "FAILED");
    assert_eq!(status.error.as_deref(), Some("WIRE.OUTPUT_TOO_LARGE"));
    assert_eq!(status.attempt, 1);
    assert!(status.output.is_none());
    assert_eq!(h.store.finish_or_fail_oversized(&mut c, &lease, output).await.unwrap(), None);
    assert!(h.store.claim(&mut c, "worker-b").await.unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_job_store_enqueue_claim_lease_fencing_and_lifecycle() {
    let h = Harness::new().await;
    let mut c = h.conn().await;
    let jobs = format!("`{META}`.`aip_jobs`");

    // Idempotent enqueue: one run per key; a different request under the key is a conflict; retry policy is not part of the request.
    let first = h.store.enqueue(&mut c, run("k1")).await.unwrap();
    assert_eq!((first.state.as_str(), first.attempt), ("QUEUED", 0));
    assert_eq!(h.store.enqueue(&mut c, run("k1")).await.unwrap().id, first.id, "same key, same run");
    let mut policy = run("k1");
    policy.max_attempts = 5;
    assert_eq!(h.store.enqueue(&mut c, policy).await.unwrap().id, first.id, "max_attempts is server policy, not request");
    let mut other_input = run("k1");
    other_input.input = json!({"order": 2});
    assert_eq!(h.store.enqueue(&mut c, other_input).await.unwrap_err(), Error::IdempotencyConflict);
    let mut other_owner = run("k1");
    other_owner.owner = "owner-2".into();
    assert_ne!(h.store.enqueue(&mut c, other_owner).await.unwrap().id, first.id, "the key is per owner");
    for bad in [
        NewRun { timeout_ms: 0, ..run("bad") },
        NewRun { max_attempts: 11, ..run("bad") },
        NewRun { actor: 0, ..run("bad") },
        NewRun { key: String::new(), ..run("bad") },
    ] {
        assert_eq!(h.store.enqueue(&mut c, bad).await.unwrap_err(), Error::InvalidRun);
    }

    // Claim: a lease with a fencing epoch; the payload, grant and trace id come back intact. Nothing else is runnable now.
    let lease = h.store.claim(&mut c, "worker-a").await.unwrap().expect("a queued run");
    assert_eq!((lease.epoch, lease.attempt, lease.worker.as_str(), lease.owner.as_str()), (1, 1, "worker-a", "owner-1"));
    assert_eq!(lease.input, json!({"order": 1, "note": "한글"}));
    assert_eq!(lease.grant["subject"], "s");
    assert_eq!(lease.trace_id.as_deref(), Some("0af7651916cd43dd8448eb211c80319c"));
    assert_eq!((lease.operation.as_str(), lease.actor), ("Order.settle", 7));
    assert!(h.store.heartbeat(&mut c, &lease).await.unwrap() && h.store.check_lease(&mut c, &lease).await.unwrap());
    // The other owner's run is the only one left; claim it and put it back to prove "nothing else" below.
    let other = h.store.claim(&mut c, "worker-b").await.unwrap().expect("owner-2's run");
    assert!(h.store.finish(&mut c, &other, json!({})).await.unwrap());
    assert!(h.store.claim(&mut c, "worker-c").await.unwrap().is_none(), "nothing runnable while the lease is live");

    // The lease expires and another worker takes the run over; the first worker is fenced out by the epoch.
    h.sql(format!("UPDATE {jobs} SET lease_until = DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE id = '{}'", first.id)).await;
    let taken = h.store.claim(&mut c, "worker-b").await.unwrap().expect("the expired lease is reclaimed");
    assert_eq!((taken.run_id, taken.epoch, taken.attempt, taken.worker.as_str()), (lease.run_id, 2, 2, "worker-b"));
    assert!(!h.store.heartbeat(&mut c, &lease).await.unwrap(), "stale epoch cannot heartbeat");
    assert!(!h.store.finish(&mut c, &lease, json!({"late": true})).await.unwrap(), "stale epoch cannot finish");
    assert!(!h.store.retry(&mut c, &lease, "late").await.unwrap() && !h.store.fail(&mut c, &lease, "late").await.unwrap());
    assert!(!h.store.check_lease(&mut c, &lease).await.unwrap());
    assert!(h.store.finish(&mut c, &taken, json!({"settled": 3})).await.unwrap());
    let done = h.store.status(&mut c, &first.id, "owner-1").await.unwrap().unwrap();
    assert_eq!((done.state.as_str(), done.attempt, done.output.clone()), ("SUCCEEDED", 2, Some(json!({"settled": 3}))));
    assert_eq!(h.store.result(&mut c, &first.id, "owner-1").await.unwrap().unwrap().output, json!({"settled": 3}));
    assert!(h.store.status(&mut c, &first.id, "owner-2").await.unwrap().is_none(), "another owner sees nothing");
    assert!(h.store.result(&mut c, &first.id, "owner-2").await.unwrap().is_none());

    // Retry with backoff, then the attempt limit ends the run.
    let flaky = h.store.enqueue(&mut c, NewRun { max_attempts: 2, ..run("flaky") }).await.unwrap();
    let a = h.store.claim(&mut c, "w").await.unwrap().unwrap();
    assert!(h.store.retry(&mut c, &a, "boom").await.unwrap());
    assert_eq!(h.store.status(&mut c, &flaky.id, "owner-1").await.unwrap().unwrap().state, "QUEUED");
    assert!(h.store.claim(&mut c, "w").await.unwrap().is_none(), "the retry waits out its backoff");
    h.sql(format!("UPDATE {jobs} SET next_run_at = UTC_TIMESTAMP(6) WHERE id = '{}'", flaky.id)).await;
    let b = h.store.claim(&mut c, "w").await.unwrap().unwrap();
    assert_eq!((b.attempt, b.epoch), (2, 2));
    assert!(h.store.retry(&mut c, &b, "boom again").await.unwrap());
    let ended = h.store.status(&mut c, &flaky.id, "owner-1").await.unwrap().unwrap();
    assert_eq!((ended.state.as_str(), ended.error.as_deref()), ("FAILED", Some("boom again")), "attempts exhausted");

    // A wait the extension asks for replaces the default backoff and extends the run's deadline by the difference.
    let waiting = h.store.enqueue(&mut c, run("waiting")).await.unwrap();
    let w = h.store.claim(&mut c, "w").await.unwrap().unwrap();
    let before = h
        .cell(format!("SELECT TIMESTAMPDIFF(MICROSECOND, UTC_TIMESTAMP(6), run_deadline) / 1000 FROM {jobs} WHERE id = '{}'", waiting.id))
        .await
        .unwrap()
        .parse::<f64>()
        .unwrap();
    assert!(h.store.retry_after(&mut c, &w, "provider asked", Some(120_000)).await.unwrap());
    let wait_ms = h
        .cell(format!("SELECT TIMESTAMPDIFF(MICROSECOND, UTC_TIMESTAMP(6), next_run_at) / 1000 FROM {jobs} WHERE id = '{}'", waiting.id))
        .await
        .unwrap()
        .parse::<f64>()
        .unwrap();
    assert!((115_000.0..=120_000.0).contains(&wait_ms), "requested wait of 120s: {wait_ms}");
    let after = h
        .cell(format!("SELECT TIMESTAMPDIFF(MICROSECOND, UTC_TIMESTAMP(6), run_deadline) / 1000 FROM {jobs} WHERE id = '{}'", waiting.id))
        .await
        .unwrap()
        .parse::<f64>()
        .unwrap();
    assert!(after > before + 100_000.0, "the deadline grew by what the wait added over the default: {before} -> {after}");

    // A run past its deadline ends as `deadline_exceeded` the next time anyone claims; a delayed run is not claimable early.
    let late = h.store.enqueue(&mut c, run("late")).await.unwrap();
    h.sql(format!("UPDATE {jobs} SET run_deadline = DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE id = '{}'", late.id)).await;
    let delayed = h.store.enqueue(&mut c, NewRun { delay_ms: 60_000, ..run("delayed") }).await.unwrap();
    assert!(h.store.claim(&mut c, "w").await.unwrap().is_none());
    let late_status = h.store.status(&mut c, &late.id, "owner-1").await.unwrap().unwrap();
    assert_eq!((late_status.state.as_str(), late_status.error.as_deref()), ("FAILED", Some("deadline_exceeded")));
    assert_eq!(h.store.status(&mut c, &delayed.id, "owner-1").await.unwrap().unwrap().state, "QUEUED");

    // Cancel: queued cancels at once, running is asked to stop and acknowledges, a stranger cannot cancel.
    let queued = h.store.enqueue(&mut c, run("cancel-queued")).await.unwrap();
    assert!(h.store.cancel(&mut c, &queued.id, "owner-2").await.unwrap().is_none(), "not the owner");
    assert_eq!(h.store.cancel(&mut c, &queued.id, "owner-1").await.unwrap().unwrap().state, "CANCELLED");
    let running = h.store.enqueue(&mut c, run("cancel-running")).await.unwrap();
    h.sql(format!("UPDATE {jobs} SET next_run_at = DATE_ADD(UTC_TIMESTAMP(6), INTERVAL 1 DAY) WHERE id = '{}'", delayed.id)).await;
    let r = h.store.claim(&mut c, "w").await.unwrap().unwrap();
    assert_eq!(r.run_id.to_string(), running.id);
    assert_eq!(h.store.cancel(&mut c, &running.id, "owner-1").await.unwrap().unwrap().state, "CANCEL_REQUESTED");
    assert!(!h.store.finish(&mut c, &r, json!({})).await.unwrap(), "a cancelled run cannot succeed");
    assert!(h.store.acknowledge_cancel(&mut c, &r).await.unwrap());
    assert_eq!(h.store.status(&mut c, &running.id, "owner-1").await.unwrap().unwrap().state, "CANCELLED");

    // Redrive: a FAILED run whose payload is retained goes back to the queue as the same run, under the same deployment only.
    assert_eq!(h.store.redrive(&mut c, &queued.id, &"d".repeat(64)).await.unwrap(), Redrive::NotFailed);
    assert_eq!(h.store.redrive(&mut c, &flaky.id, &"x".repeat(64)).await.unwrap(), Redrive::DeploymentChanged);
    assert_eq!(h.store.redrive(&mut c, "00000000-0000-4000-8000-000000000000", &"d".repeat(64)).await.unwrap(), Redrive::NotFound);
    assert_eq!(h.store.redrive(&mut c, &flaky.id, &"d".repeat(64)).await.unwrap(), Redrive::Queued);
    let again = h.store.claim(&mut c, "w").await.unwrap().unwrap();
    assert_eq!((again.run_id.to_string(), again.attempt, again.epoch), (flaky.id.clone(), 1, 3), "same run, the epoch keeps growing");
    assert!(h.store.fail(&mut c, &again, "gave up").await.unwrap());

    // Operator view: no payloads, newest first, filterable; payloads are dropped after the result window.
    let failed = h.store.list(&mut c, Some("FAILED"), None, 50).await.unwrap();
    assert!(failed.iter().all(|r| r.state == "FAILED") && failed.iter().any(|r| r.id == flaky.id && r.redrivable));
    assert!(h.store.list(&mut c, None, Some("No.such"), 50).await.unwrap().is_empty());
    assert_eq!(h.store.list(&mut c, Some("NOPE"), None, 50).await.unwrap_err(), Error::InvalidRun);
    assert_eq!(h.store.list(&mut c, None, None, 501).await.unwrap_err(), Error::InvalidRun);
    h.sql(format!(
        "UPDATE {jobs} SET result_expires_at = DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE id IN ('{}', '{}')",
        first.id, flaky.id
    ))
    .await;
    let expired = h.store.expire_payloads(&mut c).await.unwrap();
    assert!(expired.contains(&first.id) && expired.contains(&flaky.id), "{expired:?}");
    assert!(h.store.result(&mut c, &first.id, "owner-1").await.unwrap().is_none(), "the result window ended");
    assert_eq!(h.cell(format!("SELECT CAST(input AS CHAR) FROM {jobs} WHERE id = '{}'", first.id)).await.as_deref(), Some("{}"));
    assert_eq!(h.store.redrive(&mut c, &flaky.id, &"d".repeat(64)).await.unwrap(), Redrive::Expired);
    // The key and the input digest survive the payload: a late redelivery converges on the same run instead of creating a new one.
    let redelivered = h.store.enqueue(&mut c, run("k1")).await.unwrap();
    assert_eq!((redelivered.id.as_str(), redelivered.output), (first.id.as_str(), None));
}

/// Expiration cleanup must not wait behind an unrelated locked expired job.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_claim_skips_locked_expired_job_and_cleans_it_later() {
    let h = Harness::new().await;
    let mut c = h.conn().await;
    let expired = h.store.enqueue(&mut c, run("expired-locked")).await.unwrap();
    let ready = h.store.enqueue(&mut c, run("ready-unlocked")).await.unwrap();
    let jobs = format!("`{META}`.`aip_jobs`");
    h.sql(format!("UPDATE {jobs} SET run_deadline = DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE id = '{}'", expired.id)).await;

    let mut locker = h.conn().await;
    let mut tx = locker.start_transaction(aip_migrate::mysql_driver::mysql_async::TxOpts::default()).await.unwrap();
    let locked: Option<String> = tx.exec_first(format!("SELECT id FROM {jobs} WHERE id = ? FOR UPDATE"), (&expired.id,)).await.unwrap();
    assert_eq!(locked.as_deref(), Some(expired.id.as_str()));
    let lease = tokio::time::timeout(std::time::Duration::from_secs(2), h.store.claim(&mut c, "other-worker"))
        .await
        .expect("claim must not wait for the expired row")
        .unwrap()
        .unwrap();
    assert_eq!(lease.run_id.to_string(), ready.id);
    tx.rollback().await.unwrap();

    assert!(h.store.claim(&mut c, "cleanup-worker").await.unwrap().is_none());
    let status = h.store.status(&mut c, &expired.id, "owner-1").await.unwrap().unwrap();
    assert_eq!((status.state.as_str(), status.error.as_deref()), ("FAILED", Some("deadline_exceeded")));
}

/// Claim under contention: forty runs, eight workers on separate connections, every run claimed exactly once.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_concurrent_claims_never_hand_a_run_to_two_workers() {
    let h = std::sync::Arc::new(Harness::new().await);
    let mut c = h.conn().await;
    for n in 0..40 {
        h.store.enqueue(&mut c, run(&format!("job-{n}"))).await.unwrap();
    }
    drop(c);
    let mut joins = vec![];
    for worker in 0..8 {
        let h = h.clone();
        joins.push(tokio::spawn(async move {
            let mut conn = h.conn().await;
            let mut claimed = vec![];
            while let Some(lease) = h.store.claim(&mut conn, &format!("worker-{worker}")).await.unwrap() {
                claimed.push((lease.run_id, lease.epoch));
                assert!(h.store.finish(&mut conn, &lease, json!({"by": worker})).await.unwrap());
            }
            claimed
        }));
    }
    let mut all = vec![];
    for join in joins {
        all.extend(join.await.unwrap());
    }
    let unique: std::collections::BTreeSet<_> = all.iter().map(|(id, _)| *id).collect();
    assert_eq!((all.len(), unique.len()), (40, 40), "each run was claimed once");
    assert!(all.iter().all(|(_, epoch)| *epoch == 1));
    let mut c = h.conn().await;
    let done = c.query_first::<i64, _>(format!("SELECT COUNT(*) FROM `{META}`.`aip_jobs` WHERE state = 'SUCCEEDED'")).await.unwrap().unwrap();
    assert_eq!(done, 40);
}

/// Outbox rows become jobs exactly once: a failing batch leaves nothing behind, concurrent relays never share a row, and a row that
/// was dispatched is never dispatched again.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_outbox_relay_dispatches_each_row_once_and_rolls_back_a_failed_batch() {
    let h = std::sync::Arc::new(Harness::new().await);
    for n in 0..30 {
        h.sql(format!(
            "INSERT INTO `{META}`.`aip_outbox` (topic, recipient_id, source, source_id) VALUES ('note.edited', '{n}', 'Note', '{}')",
            100 + n
        ))
        .await;
    }
    h.sql(format!("INSERT INTO `{META}`.`aip_outbox` (topic, recipient_id, source, source_id) VALUES ('other.topic', '1', 'Note', '1')")).await;
    let relay = MysqlOutboxRelay::new(META).unwrap();
    let relay = if h.is_mariadb { relay.for_mariadb() } else { relay };
    let count = |sql: &'static str| {
        let h = h.clone();
        async move { h.cell(sql.replace("{META}", META)).await.unwrap().parse::<i64>().unwrap() }
    };
    let build = |event: &aip_migrate::mysql_outbox::OutboxEvent| -> Result<NewRun, String> {
        let mut new = run(&event.job_key());
        new.input =
            json!({"event": {"id": event.id.to_string(), "topic": event.topic, "sourceId": event.source_id, "recipientId": event.recipient_id}});
        Ok(new)
    };

    // A batch the caller refuses halfway undoes everything: no job, no receipt, every row still pending.
    let mut conn = h.conn().await;
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let refused = relay
        .relay_once(&mut conn, "note.edited", 10, |event| {
            if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 3 { Err("provider unavailable".to_string()) } else { build(event) }
        })
        .await;
    assert_eq!(refused, Err(RelayError::Rejected("provider unavailable".to_string())));
    assert_eq!((count("SELECT COUNT(*) FROM `{META}`.`aip_jobs`").await, count("SELECT COUNT(*) FROM `{META}`.`aip_outbox_dispatch`").await), (0, 0));
    drop(conn);

    // Four relays at once, small batches: every row is dispatched by exactly one of them.
    let mut joins = vec![];
    for _ in 0..4 {
        let (h, relay) = (h.clone(), relay.clone());
        joins.push(tokio::spawn(async move {
            let mut conn = h.conn().await;
            let mut total = 0;
            loop {
                let n = relay
                    .relay_once(&mut conn, "note.edited", 5, |event| -> Result<NewRun, String> {
                        let mut new = run(&event.job_key());
                        new.input = json!({"event": {"id": event.id.to_string(), "topic": event.topic}});
                        Ok(new)
                    })
                    .await
                    .unwrap();
                if n == 0 {
                    return total;
                }
                total += n;
            }
        }));
    }
    let mut dispatched = 0;
    for join in joins {
        dispatched += join.await.unwrap();
    }
    assert_eq!(dispatched, 30);
    assert_eq!(count("SELECT COUNT(*) FROM `{META}`.`aip_jobs`").await, 30);
    assert_eq!(count("SELECT COUNT(*) FROM `{META}`.`aip_outbox_dispatch`").await, 30);
    assert_eq!(count("SELECT COUNT(DISTINCT job_id) FROM `{META}`.`aip_outbox_dispatch`").await, 30, "one job per row");
    assert_eq!(count("SELECT COUNT(*) FROM `{META}`.`aip_outbox` o WHERE o.topic = 'other.topic' AND NOT EXISTS (SELECT 1 FROM `{META}`.`aip_outbox_dispatch` d WHERE d.outbox_id = o.id)").await, 1, "other topics are untouched");

    // Nothing is dispatched twice, and the trace and key of a job come from its row.
    let mut conn = h.conn().await;
    assert_eq!(relay.relay_once(&mut conn, "note.edited", 50, build).await.unwrap(), 0);
    assert_eq!(count("SELECT COUNT(*) FROM `{META}`.`aip_jobs`").await, 30);
    let key = h.cell(format!("SELECT idempotency_key FROM `{META}`.`aip_jobs` ORDER BY created_at LIMIT 1")).await.unwrap();
    assert!(key.starts_with("outbox:"), "{key}");

    // A restored row with the same id but a different creation time is not the old
    // dispatch. The existing receipt PK cannot represent both; refuse and roll back.
    h.sql(format!("UPDATE `{META}`.`aip_outbox` SET created_at=DATE_ADD(created_at, INTERVAL 1 SECOND) WHERE id=1")).await;
    assert_eq!(relay.relay_once(&mut conn, "note.edited", 50, build).await, Err(RelayError::Store(Error::IdempotencyConflict)));
    assert_eq!(count("SELECT COUNT(*) FROM `{META}`.`aip_jobs`").await, 30);
    assert_eq!(count("SELECT COUNT(*) FROM `{META}`.`aip_outbox_dispatch`").await, 30);
    // A conflicting receipt on one topic cannot block a separately relayed topic.
    assert_eq!(relay.relay_once(&mut conn, "other.topic", 50, build).await.unwrap(), 1);
    assert_eq!(relay.relay_once(&mut conn, "other.topic", 50, build).await.unwrap(), 0);
    assert_eq!(count("SELECT COUNT(*) FROM `{META}`.`aip_jobs`").await, 31);
    assert_eq!(count("SELECT COUNT(*) FROM `{META}`.`aip_outbox_dispatch`").await, 31);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_event_streams_publish_once_replay_in_order_and_expire_explicitly() {
    use aip_execution::events::Error as EventError;
    use aip_migrate::mysql_driver::mysql_async::TxOpts;
    use aip_migrate::mysql_events::MysqlEventStore;
    let harness = Harness::new().await;
    let store = if harness.is_mariadb { MysqlEventStore::new(META).unwrap().for_mariadb() } else { MysqlEventStore::new(META).unwrap() };
    let mut conn = harness.conn().await;

    // Preserve backend-specific owner storage bound; the shared cursor, key
    // and stream-name limits must behave exactly like the old adapter.
    let boundary_owner = "a".repeat(255);
    let boundary_stream = "s".repeat(128);
    let boundary_key = "k".repeat(256);
    assert_eq!(store.publish_in(&mut conn, &boundary_owner, &boundary_stream, &boundary_key, &json!({})).await.unwrap(), "1");
    assert_eq!(store.scan(&mut conn, &boundary_owner, &boundary_stream, "000", 10).await.unwrap().next_cursor, "1");
    for (owner, name, key) in [
        ("a".repeat(256), boundary_stream.clone(), boundary_key.clone()),
        (boundary_owner.clone(), "s".repeat(129), boundary_key.clone()),
        (boundary_owner.clone(), boundary_stream.clone(), "k".repeat(257)),
    ] {
        assert_eq!(store.publish_in(&mut conn, &owner, &name, &key, &json!({})).await.unwrap_err(), EventError::InvalidEvent);
    }
    for cursor in ["+0", "9223372036854775808", "١"] {
        assert_eq!(store.scan(&mut conn, &boundary_owner, &boundary_stream, cursor, 10).await.unwrap_err(), EventError::InvalidEvent);
    }
    assert_eq!(store.head(&mut conn, &boundary_owner, &boundary_stream).await.unwrap(), "1");

    // Idempotent publish: the same key and payload converges on one cursor, another payload under the key is a conflict.
    assert_eq!(store.publish_in(&mut conn, "owner-a", "audit", "k1", &json!({"n": 1, "text": "한글"})).await.unwrap(), "1");
    assert_eq!(store.publish_in(&mut conn, "owner-a", "audit", "k1", &json!({"n": 1, "text": "한글"})).await.unwrap(), "1");
    assert_eq!(store.publish_in(&mut conn, "owner-a", "audit", "k1", &json!({"n": 2})).await.unwrap_err(), EventError::IdempotencyConflict);
    assert_eq!(
        store.publish_in(&mut conn, "owner-a", "audit", "k1 ", &json!({"n": 1, "text": "한글"})).await.unwrap_err(),
        EventError::IdempotencyConflict
    );
    assert_eq!(
        store.publish_in(&mut conn, "owner-a", "audit", "k2", &json!({"n": 2})).await.unwrap(),
        "2",
        "a rejected key alias must not advance the head"
    );
    // Streams are scoped by owner and name.
    assert_eq!(store.publish_in(&mut conn, "owner-b", "audit", "k1", &json!({"n": 9})).await.unwrap(), "1");
    assert_eq!(store.publish_in(&mut conn, "owner-a", "other", "k1", &json!({"n": 9})).await.unwrap(), "1");
    assert_eq!(store.publish_in(&mut conn, "owner-a", "bad stream", "k", &json!({})).await.unwrap_err(), EventError::InvalidEvent);
    assert_eq!(
        store.publish_in(&mut conn, "owner-a", "audit", "big", &json!({"blob": "x".repeat(70_000)})).await.unwrap_err(),
        EventError::InvalidEvent
    );

    // Replay is ordered and bounded; the next cursor resumes where the page ended.
    let page = store.scan(&mut conn, "owner-a", "audit", "0", 1).await.unwrap();
    assert_eq!((page.events.len(), page.next_cursor.as_str(), page.events[0].payload.clone()), (1, "1", json!({"n": 1, "text": "한글"})));
    let page = store.scan(&mut conn, "owner-a", "audit", &page.next_cursor, 10).await.unwrap();
    assert_eq!((page.events.len(), page.next_cursor.as_str(), page.events[0].payload.clone()), (1, "2", json!({"n": 2})));
    let page = store.scan(&mut conn, "owner-a", "audit", "2", 10).await.unwrap();
    assert_eq!((page.events.len(), page.next_cursor.as_str()), (0, "2"));
    assert_eq!(store.scan(&mut conn, "owner-a", "audit", "7", 10).await.unwrap_err(), EventError::InvalidEvent, "a cursor beyond the head");
    assert_eq!(store.scan(&mut conn, "owner-a", "missing", "0", 10).await.unwrap().events.len(), 0);
    assert_eq!(store.scan(&mut conn, "owner-b", "audit", "0", 10).await.unwrap().events.len(), 1, "another owner's stream is its own");

    // A pruned window is an explicit error, never a silent gap; the idempotency ledger outlives the payloads.
    store.prune(&mut conn, "owner-a", "audit", "1").await.unwrap();
    assert_eq!(store.scan(&mut conn, "owner-a", "audit", "0", 10).await.unwrap_err(), EventError::CursorExpired);
    assert_eq!(store.scan(&mut conn, "owner-a", "audit", "1", 10).await.unwrap().events.len(), 1);
    assert_eq!(store.publish_in(&mut conn, "owner-a", "audit", "k1", &json!({"n": 1, "text": "한글"})).await.unwrap(), "1");
    // The byte limit is applied before fetching a page. Continuation must
    // return every remaining cursor in order and keep owner/stream isolation.
    let payload = json!({"blob":"x".repeat(60_000)});
    for n in 0..36 {
        store.publish_in(&mut conn, "owner-a", "wide", &format!("wide-{n}"), &payload).await.unwrap();
    }
    store.publish_in(&mut conn, "owner-b", "wide", "foreign", &json!({"foreign":true})).await.unwrap();
    let mut after = "0".to_owned();
    let mut seen = Vec::new();
    for _ in 0..4 {
        let page = store.scan(&mut conn, "owner-a", "wide", &after, 1000).await.unwrap();
        if page.events.is_empty() {
            break;
        }
        assert!(page.events.len() <= 17, "one MiB payload budget");
        for event in page.events {
            assert_eq!(event.payload, payload);
            seen.push(event.cursor.parse::<i64>().unwrap());
        }
        after = page.next_cursor;
    }
    assert_eq!(seen, (1..=36).collect::<Vec<_>>());
    assert_eq!(after, "36");
    store.prune(&mut conn, "owner-a", "wide", "17").await.unwrap();
    assert_eq!(store.scan(&mut conn, "owner-a", "wide", "16", 1000).await.unwrap_err(), EventError::CursorExpired);
    let page = store.scan(&mut conn, "owner-a", "wide", "17", 1000).await.unwrap();
    assert_eq!(page.events[0].cursor, "18");
    drop(conn);

    // Concurrent publishers are serialized by the stream row: cursors are unique and gapless, and a key sent by every task once
    // gets one cursor.
    let mut tasks = vec![];
    for task in 0..8 {
        let (driver, store) = (harness.driver.clone(), store.clone());
        tasks.push(tokio::spawn(async move {
            let mut cursors = vec![];
            for n in 0..10 {
                let mut conn = driver.pool().get_conn().await.unwrap();
                let mut tx = conn.start_transaction(TxOpts::default()).await.unwrap();
                cursors.push(store.publish_in(&mut tx, "owner-c", "load", &format!("t{task}-{n}"), &json!({"task": task, "n": n})).await.unwrap());
                let shared = store.publish_in(&mut tx, "owner-c", "load", "shared", &json!({"shared": true})).await.unwrap();
                tx.commit().await.unwrap();
                cursors.push(shared);
            }
            cursors
        }));
    }
    let mut own = std::collections::BTreeSet::new();
    let mut shared = std::collections::BTreeSet::new();
    for task in tasks {
        let cursors = task.await.unwrap();
        for (index, cursor) in cursors.into_iter().enumerate() {
            if index % 2 == 0 {
                own.insert(cursor.parse::<i64>().unwrap());
            } else {
                shared.insert(cursor.parse::<i64>().unwrap());
            }
        }
    }
    assert_eq!(own.len(), 80, "every distinct key got its own cursor");
    assert_eq!(shared.len(), 1, "a repeated key converges on one cursor");
    let mut conn = harness.conn().await;
    let page = store.scan(&mut conn, "owner-c", "load", "0", 1000).await.unwrap();
    let cursors: Vec<i64> = page.events.iter().map(|event| event.cursor.parse().unwrap()).collect();
    assert_eq!(cursors, (1..=81).collect::<Vec<i64>>(), "80 distinct events plus the shared one, in order and without a gap");
}

fn message(owner: &str, queue: &str, key: &str, payload: serde_json::Value) -> aip_execution::messages::NewMessage {
    aip_execution::messages::NewMessage {
        owner: owner.into(),
        queue: queue.into(),
        key: key.into(),
        payload,
        max_deliveries: 2,
        ttl_ms: 60_000,
        delay_ms: 0,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_message_queue_leases_retries_dead_letters_and_expires() {
    use aip_execution::messages::Error as MessageError;
    use aip_migrate::mysql_messages::MysqlMessageStore;
    let harness = Harness::new().await;
    let store = if harness.is_mariadb { MysqlMessageStore::new(META).unwrap().for_mariadb() } else { MysqlMessageStore::new(META).unwrap() };
    let mut conn = harness.conn().await;

    // Idempotent enqueue: the same key and payload is the same message, another payload under the key is a conflict.
    let first = store.enqueue(&mut conn, message("owner-a", "orders", "k1", json!({"n": 1, "text": "한글"}))).await.unwrap();
    assert_eq!((first.state.as_str(), first.deliveries, first.payload.clone()), ("READY", 0, json!({"n": 1, "text": "한글"})));
    let again = store.enqueue(&mut conn, message("owner-a", "orders", "k1", json!({"n": 1, "text": "한글"}))).await.unwrap();
    assert_eq!(again.id, first.id);
    assert_eq!(
        store.enqueue(&mut conn, message("owner-a", "orders", "k1 ", json!({"n": 1, "text": "한글"}))).await.unwrap_err(),
        MessageError::IdempotencyConflict
    );
    let null = store.enqueue(&mut conn, message("owner-a", "nulls", "null", serde_json::Value::Null)).await.unwrap();
    assert_eq!(null.payload, serde_json::Value::Null);
    assert_eq!(store.enqueue(&mut conn, message("owner-a", "nulls", "null", serde_json::Value::Null)).await.unwrap(), null);
    assert_eq!(store.enqueue(&mut conn, message("owner-a", "orders", "k1", json!({"n": 2}))).await.unwrap_err(), MessageError::IdempotencyConflict);
    // Replay must read the currently committed duplicate even if an older
    // repeatable-read snapshot predates its creation.
    let mut opts = aip_migrate::mysql_driver::mysql_async::TxOpts::default();
    opts.with_isolation_level(aip_migrate::mysql_driver::mysql_async::IsolationLevel::RepeatableRead);
    let strict: Option<(String, String)> = conn.query_first("SHOW VARIABLES LIKE 'innodb_snapshot_isolation'").await.unwrap();
    let strict = strict.is_some_and(|(_, value)| value == "ON");
    let mut old = conn.start_transaction(opts).await.unwrap();
    let before: Option<u64> = old.query_first(format!("SELECT COUNT(*) FROM `{META}`.aip_message_queue WHERE queue='snapshot'")).await.unwrap();
    assert_eq!(before, Some(0));
    let mut other = harness.conn().await;
    let committed = store.enqueue(&mut other, message("owner-a", "snapshot", "key", json!({"v":1}))).await.unwrap();
    let replay = store.enqueue(&mut old, message("owner-a", "snapshot", "key", json!({"v":1}))).await;
    if strict {
        assert_eq!(replay, Err(MessageError::SnapshotConflict));
        old.rollback().await.unwrap();
        let mut fresh = conn.start_transaction(aip_migrate::mysql_driver::mysql_async::TxOpts::default()).await.unwrap();
        assert_eq!(store.enqueue(&mut fresh, message("owner-a", "snapshot", "key", json!({"v":2}))).await, Err(MessageError::IdempotencyConflict));
        assert_eq!(store.enqueue(&mut fresh, message("owner-a", "snapshot", "key", json!({"v":1}))).await.unwrap(), committed);
        fresh.commit().await.unwrap();
    } else {
        assert_eq!(replay.unwrap(), committed);
        old.commit().await.unwrap();
    }

    let expiring = store.enqueue(&mut conn, message("owner-a", "expiry-fence", "key", json!(null))).await.unwrap();
    let expired_lease = store.claim(&mut conn, "owner-a", "expiry-fence", "worker", 30_000).await.unwrap().unwrap();
    harness
        .sql(format!("UPDATE `{META}`.aip_message_queue SET expires_at=DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE id='{}'", expiring.id))
        .await;
    assert!(!store.ack(&mut conn, &expired_lease).await.unwrap());
    assert!(!store.nack_after(&mut conn, &expired_lease, "EXPIRED", 0).await.unwrap());
    assert!(store.claim(&mut conn, "owner-a", "expiry-fence", "replacement", 30_000).await.unwrap().is_none());
    assert_eq!(store.cleanup_expired(&mut conn, 10).await.unwrap().len(), 1);

    // Queues and owners are separate scopes.
    let other_queue = store.enqueue(&mut conn, message("owner-a", "billing", "k1", json!({"n": 9}))).await.unwrap();
    let other_owner = store.enqueue(&mut conn, message("owner-b", "orders", "k1", json!({"n": 9}))).await.unwrap();
    assert!(other_queue.id != first.id && other_owner.id != first.id);
    assert_eq!(store.enqueue(&mut conn, message("owner-a", "bad queue", "k", json!({}))).await.unwrap_err(), MessageError::InvalidMessage);
    assert_eq!(
        store.enqueue(&mut conn, message("owner-a", "orders", "big", json!({"blob": "x".repeat(600_000)}))).await.unwrap_err(),
        MessageError::PayloadTooLarge
    );
    let mut delayed = message("owner-a", "orders", "later", json!({"later": true}));
    delayed.delay_ms = 60_000;
    store.enqueue(&mut conn, delayed).await.unwrap();

    // A claim takes the oldest ready message and nothing else; the delayed one is not ready yet.
    let lease = store.claim(&mut conn, "owner-a", "orders", "worker-1", 30_000).await.unwrap().unwrap();
    assert_eq!((lease.id.as_str(), lease.deliveries, lease.epoch, lease.worker.as_str()), (first.id.as_str(), 1, 1, "worker-1"));
    assert!(store.claim(&mut conn, "owner-a", "orders", "worker-2", 30_000).await.unwrap().is_none());
    // Only the live lease commits: a forged token or another worker cannot ack.
    let mut forged = lease.clone();
    forged.token = uuid::Uuid::new_v4().to_string();
    assert!(!store.ack(&mut conn, &forged).await.unwrap());
    let mut stranger = lease.clone();
    stranger.worker = "worker-2".into();
    assert!(!store.ack(&mut conn, &stranger).await.unwrap());
    let mut alternate = lease.clone();
    alternate.id = alternate.id.replace('-', "").to_uppercase();
    alternate.token = alternate.token.replace('-', "").to_uppercase();
    assert!(store.ack(&mut conn, &alternate).await.unwrap());
    assert!(!store.ack(&mut conn, &lease).await.unwrap(), "a message is acknowledged once");

    // Caller-supplied delivery metadata cannot influence the database retry policy.
    let mut retry = message("owner-a", "backoff", "forged", json!({"r":1}));
    retry.max_deliveries = 3;
    store.enqueue(&mut conn, retry).await.unwrap();
    let mut first = store.claim(&mut conn, "owner-a", "backoff", "worker-1", 30_000).await.unwrap().unwrap();
    first.deliveries = i32::MAX;
    assert!(store.nack(&mut conn, &first, "TEMPORARY").await.unwrap());
    let first_delay: Option<i64> = conn
        .exec_first(
            format!("SELECT deliveries=1 AND TIMESTAMPDIFF(MICROSECOND,UTC_TIMESTAMP(6),available_at) BETWEEN 500000 AND 1100000 FROM `{META}`.aip_message_queue WHERE id=?"),
            (&first.id,),
        )
        .await
        .unwrap();
    assert_eq!(first_delay, Some(1));
    harness.sql(format!("UPDATE `{META}`.aip_message_queue SET available_at=UTC_TIMESTAMP(6) WHERE id='{}'", first.id)).await;
    let mut second = store.claim(&mut conn, "owner-a", "backoff", "worker-2", 30_000).await.unwrap().unwrap();
    second.deliveries = i32::MIN;
    assert!(!store.nack(&mut conn, &first, "STALE").await.unwrap());
    assert!(store.nack(&mut conn, &second, "TEMPORARY").await.unwrap());
    let second_delay: Option<i64> = conn
        .exec_first(
            format!("SELECT deliveries=2 AND TIMESTAMPDIFF(MICROSECOND,UTC_TIMESTAMP(6),available_at) BETWEEN 1500000 AND 2100000 FROM `{META}`.aip_message_queue WHERE id=?"),
            (&second.id,),
        )
        .await
        .unwrap();
    assert_eq!(second_delay, Some(1));

    // A nack retries until the delivery budget is spent, then the message is dead and listed.
    store.enqueue(&mut conn, message("owner-a", "retry", "r1", json!({"r": 1}))).await.unwrap();
    let lease = store.claim(&mut conn, "owner-a", "retry", "worker-1", 30_000).await.unwrap().unwrap();
    assert!(store.nack_after(&mut conn, &lease, "TEMPORARY", 0).await.unwrap());
    let lease = store.claim(&mut conn, "owner-a", "retry", "worker-1", 30_000).await.unwrap().unwrap();
    assert_eq!((lease.deliveries, lease.epoch), (2, 2));
    assert!(store.nack_after(&mut conn, &lease, "TEMPORARY", 0).await.unwrap());
    assert!(store.claim(&mut conn, "owner-a", "retry", "worker-1", 30_000).await.unwrap().is_none());
    let dead = store.dead_letters_after(&mut conn, "owner-a", "retry", None, 10).await.unwrap();
    assert_eq!((dead.items.len(), dead.items[0].last_error.clone(), dead.next_cursor.clone()), (1, Some("TEMPORARY".into()), None));
    assert!(store.dead_letters_after(&mut conn, "owner-b", "retry", None, 10).await.unwrap().items.is_empty(), "the dead-letter set is owner-scoped");
    // Redrive reopens it with a fresh budget and the original payload.
    assert!(store.redrive(&mut conn, "owner-a", "retry", &dead.items[0].id, 3).await.unwrap());
    assert!(!store.redrive(&mut conn, "owner-a", "retry", &dead.items[0].id, 3).await.unwrap(), "only a dead message can be redriven");
    let lease = store.claim(&mut conn, "owner-a", "retry", "worker-1", 30_000).await.unwrap().unwrap();
    assert_eq!((lease.deliveries, lease.max_deliveries, lease.payload.clone()), (1, 3, json!({"r": 1})));

    // An expired lease returns the message to the queue, or kills it when the budget is gone; the old lease cannot ack.
    store.enqueue(&mut conn, message("owner-a", "lapse", "l1", json!({"l": 1}))).await.unwrap();
    let old = store.claim(&mut conn, "owner-a", "lapse", "worker-1", 100).await.unwrap().unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    assert!(!store.ack(&mut conn, &old).await.unwrap(), "an expired lease cannot commit");
    let fresh = store.claim(&mut conn, "owner-a", "lapse", "worker-2", 30_000).await.unwrap().unwrap();
    assert_eq!((fresh.deliveries, fresh.epoch), (2, 2));
    assert!(!store.ack(&mut conn, &old).await.unwrap(), "a stale epoch cannot commit after the takeover");
    harness
        .sql(format!("UPDATE `{META}`.aip_message_queue SET lease_until = DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE id = '{}'", fresh.id))
        .await;
    assert!(store.claim(&mut conn, "owner-a", "lapse", "worker-3", 30_000).await.unwrap().is_none(), "the budget is spent, so it goes dead");
    let dead = store.dead_letters_after(&mut conn, "owner-a", "lapse", None, 10).await.unwrap();
    assert_eq!(dead.items[0].last_error.as_deref(), Some("LEASE_EXPIRED"));

    // Dead letters page by id.
    for n in 0..5 {
        let key = format!("d{n}");
        let mut dying = message("owner-a", "pages", &key, json!({"n": n}));
        dying.max_deliveries = 1;
        store.enqueue(&mut conn, dying).await.unwrap();
        let lease = store.claim(&mut conn, "owner-a", "pages", "w", 30_000).await.unwrap().unwrap();
        assert!(store.nack_after(&mut conn, &lease, "X", 0).await.unwrap());
    }
    let page = store.dead_letters_after(&mut conn, "owner-a", "pages", None, 2).await.unwrap();
    assert_eq!(page.items.len(), 2);
    let cursor = page.next_cursor.clone().expect("more pages");
    let rest = store.dead_letters_after(&mut conn, "owner-a", "pages", Some(&cursor), 10).await.unwrap();
    assert_eq!((rest.items.len(), rest.next_cursor), (3, None));
    assert!(rest.items.iter().all(|item| item.id > cursor));

    // Expired rows are deleted in bounded batches.
    harness
        .sql(format!("UPDATE `{META}`.aip_message_queue SET expires_at = DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE queue = 'pages'"))
        .await;
    assert_eq!(store.cleanup_expired(&mut conn, 3).await.unwrap().len(), 3);
    assert_eq!(store.cleanup_expired(&mut conn, 10).await.unwrap().len(), 2);
    assert!(store.cleanup_expired(&mut conn, 10).await.unwrap().is_empty());

    // SQL applies the byte budget before returning payloads. Continue at
    // the last returned id without duplicates or dropping the remaining rows.
    let mut expected = std::collections::BTreeSet::new();
    for n in 0..7 {
        let mut input = message("owner-a", "large-pages", &format!("large-{n}"), json!({"blob":"x".repeat(400_000)}));
        input.max_deliveries = 1;
        expected.insert(store.enqueue(&mut conn, input).await.unwrap().id);
        let lease = store.claim(&mut conn, "owner-a", "large-pages", "w", 30_000).await.unwrap().unwrap();
        assert!(store.nack_after(&mut conn, &lease, "POISON", 0).await.unwrap());
    }
    let mut cursor = None;
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..4 {
        let page = store.dead_letters_after(&mut conn, "owner-a", "large-pages", cursor.as_deref(), 100).await.unwrap();
        assert!(serde_json::to_vec(&page).unwrap().len() <= 1 << 20);
        for item in page.items {
            assert!(seen.insert(item.id));
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert!(cursor.is_none());
    assert_eq!(seen, expected);
    assert!(store.dead_letters_after(&mut conn, "owner-b", "large-pages", None, 100).await.unwrap().items.is_empty());

    // JSON null is a real payload, while an oversized stored row must not
    // appear to be an empty queue or bypass the page's byte limit.
    let mut input = message("owner-a", "corrupt", "large", json!(null));
    input.max_deliveries = 1;
    store.enqueue(&mut conn, input).await.unwrap();
    let lease = store.claim(&mut conn, "owner-a", "corrupt", "w", 30_000).await.unwrap().unwrap();
    assert!(store.nack_after(&mut conn, &lease, "POISON", 0).await.unwrap());
    let page = store.dead_letters_after(&mut conn, "owner-a", "corrupt", None, 100).await.unwrap();
    assert_eq!(page.items[0].payload, serde_json::Value::Null);
    harness.sql(format!("UPDATE `{META}`.aip_message_queue SET payload=JSON_OBJECT('blob',REPEAT('x',1048576)) WHERE id='{}'", lease.id)).await;
    assert_eq!(store.dead_letters_after(&mut conn, "owner-a", "corrupt", None, 100).await.unwrap_err(), MessageError::PayloadTooLarge);

    // A caller-owned transaction must not publish a lease if its enclosing write rolls back.
    let transactional = store.enqueue(&mut conn, message("owner-c", "tx", "rollback", json!({}))).await.unwrap();
    let mut tx = conn.start_transaction(aip_migrate::mysql_driver::mysql_async::TxOpts::default()).await.unwrap();
    let rolled_back = store.claim(&mut tx, "owner-c", "tx", "worker-1", 30_000).await.unwrap().unwrap();
    assert_eq!(rolled_back.id, transactional.id);
    tx.rollback().await.unwrap();
    let live = store.claim_autocommit(&mut conn, "owner-c", "tx", "worker-2", 30_000).await.unwrap().unwrap();
    assert_eq!((live.id.as_str(), live.deliveries, live.epoch), (transactional.id.as_str(), 1, 1));
    assert!(!store.ack(&mut conn, &rolled_back).await.unwrap());
    assert!(store.ack(&mut conn, &live).await.unwrap());

    // Concurrent claimers never take one message twice and together take all of them.
    for n in 0..40 {
        store.enqueue(&mut conn, message("owner-c", "load", &format!("m{n}"), json!({"n": n}))).await.unwrap();
    }
    let mut delayed = message("owner-c", "load", "delayed", json!({}));
    delayed.delay_ms = 60_000;
    store.enqueue(&mut conn, delayed).await.unwrap();
    store.enqueue(&mut conn, message("owner-c", "load", "expired", json!({}))).await.unwrap();
    harness
        .sql(format!(
            "UPDATE `{META}`.aip_message_queue SET expires_at=DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE idempotency_key='expired'"
        ))
        .await;
    assert!(store.claim_autocommit(&mut conn, "owner-c ", "load", "wrong-scope", 30_000).await.unwrap().is_none());
    drop(conn);
    let mut tasks = vec![];
    let start = std::sync::Arc::new(tokio::sync::Barrier::new(8));
    for task in 0..8 {
        let (driver, store, start) = (harness.driver.clone(), store.clone(), start.clone());
        tasks.push(tokio::spawn(async move {
            start.wait().await;
            let mut conn = driver.pool().get_conn().await.unwrap();
            let mut taken = vec![];
            while let Some(lease) = store.claim_autocommit(&mut conn, "owner-c", "load", &format!("worker-{task}"), 30_000).await.unwrap() {
                assert_eq!(lease.deliveries, 1);
                assert!(store.ack(&mut conn, &lease).await.unwrap());
                taken.push(lease.id);
            }
            taken
        }));
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut total = 0;
    for task in tasks {
        for id in task.await.unwrap() {
            total += 1;
            assert!(seen.insert(id), "a message was handed to two consumers");
        }
    }
    assert_eq!((total, seen.len()), (40, 40));
    let mut conn = harness.conn().await;
    assert!(store.claim_autocommit(&mut conn, "owner-c", "load", "after-drain", 30_000).await.unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_file_store_is_owner_scoped_idempotent_and_expires() {
    use aip_execution::files::Error as FileError;
    use aip_migrate::mysql_files::MysqlFileStore;
    let harness = Harness::new().await;
    let store = MysqlFileStore::new(META).unwrap();
    let mut conn = harness.conn().await;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let bytes = vec![0u8, 1, 2, 255, 254, 0];

    // Backend-specific owner byte bound, object-key ASCII and SQL timestamp
    // bounds intentionally differ from the PostgreSQL file adapter.
    let boundary_owner = "a".repeat(255);
    let boundary_bucket = "b".repeat(128);
    let boundary_name = "n".repeat(128);
    let boundary_key = "k".repeat(100);
    let boundary =
        store.put_scoped(&mut conn, &boundary_owner, &boundary_bucket, &boundary_name, "text/plain", b"x", None, &boundary_key).await.unwrap();
    assert_eq!(store.get(&mut conn, &boundary_owner, &boundary.handle, Some(&boundary_bucket)).await.unwrap(), Some(boundary));
    for (owner, bucket, name, key, expiry) in [
        ("a".repeat(256), boundary_bucket.clone(), boundary_name.clone(), boundary_key.clone(), None),
        (boundary_owner.clone(), "b".repeat(129), boundary_name.clone(), boundary_key.clone(), None),
        (boundary_owner.clone(), boundary_bucket.clone(), "n".repeat(129), boundary_key.clone(), None),
        (boundary_owner.clone(), boundary_bucket.clone(), boundary_name.clone(), "k".repeat(101), None),
        (boundary_owner.clone(), boundary_bucket.clone(), boundary_name.clone(), "한".into(), None),
        (boundary_owner.clone(), boundary_bucket.clone(), boundary_name.clone(), boundary_key.clone(), Some(253_402_300_800)),
    ] {
        assert_eq!(store.put_scoped(&mut conn, &owner, &bucket, &name, "text/plain", b"x", expiry, &key).await.unwrap_err(), FileError::InvalidFile);
    }

    // A put stores the bytes under an opaque handle; the same bytes under the same name are the same file.
    let file = store.put_scoped(&mut conn, "owner-a", "docs", "a.bin", "application/octet-stream", &bytes, Some(now + 3600), "").await.unwrap();
    assert_eq!((file.bucket.as_str(), file.name.as_str(), file.expires_at), ("docs", "a.bin", Some(now + 3600)));
    let again = store.put_scoped(&mut conn, "owner-a", "docs", "a.bin", "application/octet-stream", &bytes, Some(now + 3600), "").await.unwrap();
    assert_eq!(again.handle, file.handle);
    // Different bytes, type or deadline under the name are a conflict, never an overwrite.
    for (media, content, expires) in [
        ("text/plain", &bytes[..], now + 3600),
        ("application/octet-stream", &[9u8][..], now + 3600),
        ("application/octet-stream", &bytes[..], now + 7200),
    ] {
        assert_eq!(
            store.put_scoped(&mut conn, "owner-a", "docs", "a.bin", media, content, Some(expires), "").await.unwrap_err(),
            FileError::FileConflict
        );
    }
    // Names are scoped by owner, bucket and object key.
    let other_owner = store.put_scoped(&mut conn, "owner-b", "docs", "a.bin", "text/plain", b"b", Some(now + 3600), "").await.unwrap();
    let other_key = store.put_scoped(&mut conn, "owner-a", "docs", "a.bin", "text/plain", b"k", Some(now + 3600), "scope-1").await.unwrap();
    assert!(other_owner.handle != file.handle && other_key.handle != file.handle);
    // Names, types and sizes are validated before anything is stored.
    for (bucket, name, media, size) in [
        ("docs", "..", "text/plain", 1),
        ("bad bucket", "a", "text/plain", 1),
        ("docs", "a", "nope", 1),
        ("docs", "a", "text/plain/extra", 1),
        ("docs", "a", "text//plain", 1),
        ("docs", "big", "text/plain", 1024 * 1024 + 1),
    ] {
        assert_eq!(
            store.put_scoped(&mut conn, "owner-a", bucket, name, media, &vec![0u8; size], None, "").await.unwrap_err(),
            FileError::InvalidFile
        );
    }
    // PAD SPACE aliases must never return another scope's existing handle.
    assert_eq!(
        store.put_scoped(&mut conn, "owner-a ", "docs", "a.bin", "application/octet-stream", &bytes, Some(now + 3600), "").await.unwrap_err(),
        FileError::FileConflict
    );
    assert_eq!(
        store.put_scoped(&mut conn, "owner-a", "docs", "a.bin", "text/plain", b"k", Some(now + 3600), "scope-1 ").await.unwrap_err(),
        FileError::FileConflict
    );
    assert_eq!(
        store.put_scoped(&mut conn, "owner-a", "docs", "invalid-expiry", "text/plain", b"x", Some(i64::MAX), "").await.unwrap_err(),
        FileError::InvalidFile
    );
    assert_eq!(
        store.put_scoped(&mut conn, "owner-a", "docs", "invalid-key", "text/plain", b"x", None, "한").await.unwrap_err(),
        FileError::InvalidFile
    );
    let biggest = store.put_scoped(&mut conn, "owner-a", "docs", "max.bin", "text/plain", &vec![7u8; 1024 * 1024], None, "").await.unwrap();

    // Reads check the owner, the bucket and the deadline on every call.
    let read = store.get(&mut conn, "owner-a", &file.handle, None).await.unwrap().unwrap();
    assert_eq!((read.bytes.clone(), read.media_type.as_str(), read.expires_at), (bytes.clone(), "application/octet-stream", Some(now + 3600)));
    assert_eq!(store.get(&mut conn, "owner-a", &file.handle, Some("docs")).await.unwrap().unwrap().handle, file.handle);
    assert!(store.get(&mut conn, "owner-b", &file.handle, None).await.unwrap().is_none(), "another owner cannot read it");
    assert!(store.get(&mut conn, "owner-a", &file.handle, Some("other")).await.unwrap().is_none(), "the bucket must match");
    assert_eq!(store.get(&mut conn, "owner-a", &biggest.handle, None).await.unwrap().unwrap().bytes.len(), 1024 * 1024);
    assert_eq!(store.expiry_of(&mut conn, "owner-a", "docs", "a.bin", "").await.unwrap(), Some(now + 3600));
    assert_eq!(store.expiry_of(&mut conn, "owner-a", "docs", "max.bin", "").await.unwrap(), None);

    // Usage counts the owner's own live files and says whether a name already exists.
    assert_eq!(store.usage(&mut conn, "owner-a", "docs", "a.bin", "").await.unwrap(), (3, 6 + 1 + 1024 * 1024, true));
    assert!(!store.usage(&mut conn, "owner-a", "docs", "new.bin", "").await.unwrap().2);

    // A deleted file is gone for its owner only; an expired one is neither readable nor counted, and cleanup removes it.
    assert!(!store.delete(&mut conn, "owner-b", &file.handle).await.unwrap());
    assert!(store.delete(&mut conn, "owner-a", &other_key.handle).await.unwrap());
    assert!(store.get(&mut conn, "owner-a", &other_key.handle, None).await.unwrap().is_none());
    harness
        .sql(format!(
            "UPDATE `{META}`.aip_managed_files SET expires_at = DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE handle = '{}'",
            file.handle
        ))
        .await;
    assert!(store.get(&mut conn, "owner-a", &file.handle, None).await.unwrap().is_none(), "an expired file is not readable");
    store.expire_owner(&mut conn, "owner-a").await.unwrap();
    assert_eq!(store.usage(&mut conn, "owner-a", "docs", "a.bin", "").await.unwrap().0, 1, "only the file without a deadline is left");
    harness
        .sql(format!("UPDATE `{META}`.aip_managed_files SET expires_at = DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE owner = 'owner-b'"))
        .await;
    assert_eq!(store.cleanup_expired(&mut conn, 10).await.unwrap(), 1);
    assert_eq!(store.cleanup_expired(&mut conn, 10).await.unwrap(), 0);
    drop(conn);

    // Concurrent identical puts converge on one file and a different body under the same name is a conflict.
    let mut tasks = vec![];
    for task in 0..8 {
        let (driver, store) = (harness.driver.clone(), store.clone());
        tasks.push(tokio::spawn(async move {
            let mut conn = driver.pool().get_conn().await.unwrap();
            let same = store.put_scoped(&mut conn, "owner-c", "docs", "race.bin", "text/plain", b"same", None, "").await;
            let different =
                store.put_scoped(&mut conn, "owner-c", "docs", "race2.bin", "text/plain", format!("body-{task}").as_bytes(), None, "").await;
            (same.map(|file| file.handle), different.map(|file| file.handle))
        }));
    }
    let mut same = std::collections::BTreeSet::new();
    let mut winners = 0;
    for task in tasks {
        let (same_result, different_result) = task.await.unwrap();
        same.insert(same_result.unwrap());
        match different_result {
            Ok(_) => winners += 1,
            Err(error) => assert_eq!(error, FileError::FileConflict),
        }
    }
    assert_eq!(same.len(), 1, "identical concurrent puts are one file");
    assert_eq!(winners, 1, "exactly one body wins the name");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: needs a dedicated MySQL 8.4 or MariaDB 11.4 container"]
async fn mysql_job_store_distinguishes_json_null_from_absent_result() {
    let h = Harness::new().await;
    let mut c = h.conn().await;
    let job = h.store.enqueue(&mut c, run("json-null-result")).await.unwrap();
    assert!(job.output.is_none());
    assert!(h.store.result(&mut c, &job.id, "owner-1").await.unwrap().is_none());
    let lease = h.store.claim(&mut c, "worker-a").await.unwrap().unwrap();
    assert_eq!(lease.input, json!({"order": 1, "note": "한글"}));
    assert!(h.store.finish(&mut c, &lease, serde_json::Value::Null).await.unwrap());
    assert_eq!(h.store.status(&mut c, &job.id, "owner-1").await.unwrap().unwrap().output, Some(serde_json::Value::Null));
    assert_eq!(h.store.result(&mut c, &job.id, "owner-1").await.unwrap().unwrap().output, serde_json::Value::Null);
    assert!(h.store.result(&mut c, &job.id, "owner-2").await.unwrap().is_none());
    h.sql(format!("UPDATE `{META}`.aip_jobs SET result_expires_at=DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE id='{}'", job.id)).await;
    assert!(h.store.status(&mut c, &job.id, "owner-1").await.unwrap().unwrap().output.is_none());
    assert!(h.store.result(&mut c, &job.id, "owner-1").await.unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: needs a dedicated MySQL 8.4 or MariaDB 11.4 container"]
async fn mysql_expiry_redacts_receipts_without_erasing_unsettled_effects() {
    let h = Harness::new().await;
    let mut c = h.conn().await;
    let accepted = h.store.enqueue(&mut c, run("unsettled-expiry")).await.unwrap();
    let lease = h.store.claim(&mut c, "worker").await.unwrap().unwrap();
    assert!(h.store.fail(&mut c, &lease, "WIRE.EFFECT_UNKNOWN").await.unwrap());
    for (i, state) in ["PENDING", "UNKNOWN", "SUCCEEDED", "FAILED"].into_iter().enumerate() {
        h.sql(format!(
            "INSERT INTO `{META}`.aip_effects(run_id,effect_key,request_digest,state,result) VALUES('{}','{:064x}','{}','{state}','{{\"private\":true}}')",
            accepted.id, i, "d".repeat(64)
        )).await;
    }
    // An already redacted job must not make its retained effect payloads
    // invisible to cleanup. Before expiry, however, preserve every receipt.
    h.sql(format!("UPDATE `{META}`.aip_jobs SET input=JSON_OBJECT(),grant_data=JSON_OBJECT(),output=NULL WHERE id='{}'", accepted.id)).await;
    assert!(h.store.expire_payloads(&mut c).await.unwrap().is_empty());
    let count: Option<u64> =
        c.query_first(format!("SELECT COUNT(*) FROM `{META}`.aip_effects WHERE run_id='{}' AND result IS NOT NULL", accepted.id)).await.unwrap();
    assert_eq!(count, Some(4));
    h.sql(format!("UPDATE `{META}`.aip_jobs SET result_expires_at=DATE_SUB(UTC_TIMESTAMP(6),INTERVAL 1 SECOND) WHERE id='{}'", accepted.id)).await;
    assert!(h.store.expire_payloads(&mut c).await.unwrap().contains(&accepted.id));
    let rows: Vec<(String, Option<String>)> =
        c.query(format!("SELECT state,CAST(result AS CHAR) FROM `{META}`.aip_effects WHERE run_id='{}' ORDER BY state", accepted.id)).await.unwrap();
    assert_eq!(rows, vec![("PENDING".to_owned(), None), ("UNKNOWN".to_owned(), None)]);
    assert_eq!(h.store.redrive(&mut c, &accepted.id, &"d".repeat(64)).await.unwrap(), Redrive::Expired);
    assert!(h.store.expire_payloads(&mut c).await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: needs a dedicated MySQL/MariaDB fixture; run with -- --ignored"]
async fn mysql_attempt_deadline_fences_reclaim_and_cancellation_checks_all_deadlines() {
    let h = Harness::new().await;
    let mut c = h.conn().await;
    let job = h.store.enqueue(&mut c, run("attempt-expiry")).await.unwrap();
    let old = h.store.claim(&mut c, "old").await.unwrap().unwrap();
    let jobs = format!("`{META}`.`aip_jobs`");
    h.sql(format!("UPDATE {jobs} SET attempt_deadline=DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE id='{}'", job.id)).await;
    assert!(!h.store.heartbeat(&mut c, &old).await.unwrap());
    let fresh = h.store.claim(&mut c, "fresh").await.unwrap().unwrap();
    assert_eq!(fresh.run_id, old.run_id);
    assert!(fresh.epoch > old.epoch);
    assert!(!h.store.finish(&mut c, &old, json!(null)).await.unwrap());
    assert_eq!(h.store.cancel(&mut c, &job.id, "owner-1").await.unwrap().unwrap().state, "CANCEL_REQUESTED");
    h.sql(format!("UPDATE {jobs} SET run_deadline=DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE id='{}'", job.id)).await;
    assert!(!h.store.acknowledge_cancel(&mut c, &fresh).await.unwrap());
    assert!(!h.store.reject_cancel(&mut c, &fresh, "late").await.unwrap());
    assert!(h.store.claim(&mut c, "other").await.unwrap().is_none());
    let status = h.store.status(&mut c, &job.id, "owner-1").await.unwrap().unwrap();
    assert_eq!(status.state, "FAILED");
    assert_eq!(status.error.as_deref(), Some("WIRE.CANCELLATION_UNCONFIRMED"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: needs a dedicated MySQL/MariaDB fixture; run with -- --ignored"]
async fn mysql_redrive_requires_valid_policy_and_retained_grant_object() {
    let h = Harness::new().await;
    let mut c = h.conn().await;
    let job = h.store.enqueue(&mut c, NewRun { input: json!([]), ..run("redrive-invalid") }).await.unwrap();
    let lease = h.store.claim(&mut c, "worker").await.unwrap().unwrap();
    assert!(h.store.fail(&mut c, &lease, "failed").await.unwrap());
    let jobs = format!("`{META}`.`aip_jobs`");
    h.sql(format!("UPDATE {jobs} SET max_attempts=11 WHERE id='{}'", job.id)).await;
    assert!(!h.store.list(&mut c, Some("FAILED"), None, 10).await.unwrap()[0].redrivable);
    assert!(matches!(h.store.redrive(&mut c, &job.id, &"d".repeat(64)).await, Err(Error::Database(_))));
    // Another connection must be able to update immediately, without a new
    // command on c to implicitly flush a dropped transaction.
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        h.sql(format!("UPDATE {jobs} SET max_attempts=3,grant_data=JSON_ARRAY(1) WHERE id='{}'", job.id)),
    )
    .await
    .expect("invalid redrive releases its row lock before returning");
    assert!(!h.store.list(&mut c, Some("FAILED"), None, 10).await.unwrap()[0].redrivable);
    assert_eq!(h.store.redrive(&mut c, &job.id, &"d".repeat(64)).await.unwrap(), Redrive::Expired);
    h.sql(format!("UPDATE {jobs} SET grant_data=JSON_OBJECT(),result_expires_at=DATE_SUB(UTC_TIMESTAMP(6),INTERVAL 1 SECOND) WHERE id='{}'", job.id))
        .await;
    assert!(h.store.expire_payloads(&mut c).await.unwrap().contains(&job.id));
    assert!(h.store.expire_payloads(&mut c).await.unwrap().is_empty());
}

/// JOB-12: priority first, then the owner with the fewest leased jobs, then oldest. Same contract as the PostgreSQL store.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_job_store_claims_by_priority_then_fair_share_then_age() {
    let h = Harness::new().await;
    let mut c = h.conn().await;
    let queue =
        |owner: &str, operation: &str, key: &str| NewRun { owner: owner.into(), operation: operation.into(), input: json!({"k": key}), ..run(key) };
    // A backlog of one owner, queued before another owner's two jobs.
    for n in 0..6 {
        h.store.enqueue(&mut c, queue("flood", "plain", &format!("flood-{n}"))).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    for n in 0..2 {
        h.store.enqueue(&mut c, queue("small", "plain", &format!("small-{n}"))).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let mut order = vec![];
    for _ in 0..4 {
        let lease = h.store.claim(&mut c, "worker").await.unwrap().expect("runnable");
        order.push((lease.owner.clone(), lease.input["k"].as_str().unwrap().to_string()));
    }
    let expected: Vec<(String, String)> =
        [("flood", "flood-0"), ("small", "small-0"), ("flood", "flood-1"), ("small", "small-1")].map(|(a, b)| (a.to_string(), b.to_string())).into();
    assert_eq!(order, expected, "slots alternate between owners while both have work");
    // Drain, then check priority across levels with an unlisted operation as normal.
    while h.store.claim(&mut c, "worker").await.unwrap().is_some() {}
    for (owner, operation, key) in [
        ("a", "batch", "a-batch"),
        ("a", "plain", "a-plain"),
        ("a", "urgent", "a-urgent-0"),
        ("a", "urgent", "a-urgent-1"),
        ("b", "urgent", "b-urgent"),
    ] {
        h.store.enqueue(&mut c, queue(owner, operation, key)).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let priorities = vec![("urgent".to_string(), 2), ("batch".to_string(), 0)];
    let mut keys = vec![];
    while let Some(lease) = h.store.claim_with_priorities(&mut c, "worker", &priorities).await.unwrap() {
        keys.push(lease.input["k"].as_str().unwrap().to_string());
    }
    assert_eq!(keys, ["a-urgent-0", "b-urgent", "a-urgent-1", "a-plain", "a-batch"]);
    assert_eq!(h.store.claim_with_priorities(&mut c, "worker", &[("x".into(), 3)]).await.unwrap_err(), Error::InvalidRun);
}

/// SEC-11: an `aip_audit` table made before the `trace_id` column existed gains it on adopt (and a re-run changes nothing), and the rows it
/// already holds keep a NULL trace instead of an invented one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: needs a dedicated MySQL 8.4 or MariaDB 11.4 container"]
async fn mysql_audit_table_made_before_the_trace_column_gains_it_on_adopt() {
    let h = Harness::new().await;
    let audit = format!("`{META}`.`aip_audit`");
    h.sql(format!("ALTER TABLE {audit} DROP COLUMN trace_id")).await;
    h.sql(format!(
        "INSERT INTO {audit} (actor_id, via, request_key, resource, transition, target_id, before_values, after_values) VALUES (1,'apply','old','Order','pay','7','null','{{}}')"
    ))
    .await;
    let trace_columns = || async {
        h.conn()
            .await
            .query::<String, _>(format!(
                "SELECT column_name FROM information_schema.columns WHERE table_schema='{META}' AND table_name='aip_audit' AND column_name = 'trace_id'"
            ))
            .await
            .unwrap()
    };
    assert!(trace_columns().await.is_empty());
    for _ in 0..2 {
        h.driver.ensure_meta_schema_bootstrap(META, SOURCE, FACTS).await.expect("adopt re-run upgrades the audit table");
        assert_eq!(trace_columns().await, vec!["trace_id".to_owned()]);
    }
    let kept: Option<(Option<String>,)> =
        h.conn().await.query_first(format!("SELECT trace_id FROM {audit} WHERE request_key = 'old'")).await.unwrap();
    assert_eq!(kept, Some((None,)), "an old row has no trace");
    h.sql(format!(
        "INSERT INTO {audit} (actor_id, via, request_key, resource, transition, target_id, before_values, after_values, trace_id) VALUES (1,'apply','new','Order','pay','8','null','{{}}','{}')",
        "a".repeat(32)
    ))
    .await;
    // Append-only still holds with the new column.
    assert!(h.conn().await.query_drop(format!("UPDATE {audit} SET trace_id = NULL")).await.is_err());
}

/// EXEC-08 residual: the business reason of `ctx.reject` is part of a failed run's status, bounded again on read, hidden once the result
/// window ends, removed by payload expiry and redrive, and an `aip_jobs` table made before the columns existed gains them on adopt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: needs a dedicated MySQL 8.4 or MariaDB 11.4 container"]
async fn mysql_job_store_exposes_a_business_rejection_and_upgrades_older_job_tables() {
    let h = Harness::new().await;
    let jobs = format!("`{META}`.`aip_jobs`");

    // An older table: the bootstrap adds exactly the two columns, and running it again changes nothing.
    h.sql(format!("ALTER TABLE {jobs} DROP COLUMN reject_code, DROP COLUMN reject_message")).await;
    let columns = || async {
        h.conn()
            .await
            .query::<String, _>(format!(
                "SELECT column_name FROM information_schema.columns WHERE table_schema='{META}' AND table_name='aip_jobs' AND column_name LIKE 'reject%' ORDER BY column_name"
            ))
            .await
            .unwrap()
    };
    assert!(columns().await.is_empty());
    for _ in 0..2 {
        h.driver.ensure_meta_schema_bootstrap(META, SOURCE, FACTS).await.expect("adopt re-run upgrades the job table");
        assert_eq!(columns().await, vec!["reject_code".to_owned(), "reject_message".to_owned()]);
    }

    let mut c = h.conn().await;
    let reason = aip_execution::Rejection { app_code: "NOT_ALLOWED".into(), message: "business rule refused".into() };
    let rejected = h.store.enqueue(&mut c, run("rejected")).await.unwrap();
    let lease = h.store.claim(&mut c, "worker").await.unwrap().unwrap();
    assert!(h.store.fail_rejected(&mut c, &lease, "WIRE.EXTENSION_REJECTED", &reason).await.unwrap());
    let status = h.store.status(&mut c, &rejected.id, "owner-1").await.unwrap().unwrap();
    assert_eq!((status.state.as_str(), status.error.as_deref()), ("FAILED", Some("WIRE.EXTENSION_REJECTED")));
    assert_eq!(status.rejection, Some(reason.clone()));
    assert_eq!(serde_json::to_value(&status).unwrap()["rejection"], json!({"appCode":"NOT_ALLOWED","message":"business rule refused"}));
    // Another owner cannot read it, and a stale lease cannot write it.
    assert!(h.store.status(&mut c, &rejected.id, "owner-2").await.unwrap().is_none());
    assert!(!h.store.fail_rejected(&mut c, &lease, "WIRE.EXTENSION_REJECTED", &reason).await.unwrap());

    // A run that failed any other way carries no reason, even if a column was filled by hand; a damaged value is not passed on.
    let other = h.store.enqueue(&mut c, run("other")).await.unwrap();
    let lease = h.store.claim(&mut c, "worker").await.unwrap().unwrap();
    assert!(h.store.fail(&mut c, &lease, "WIRE.EXTENSION_ERROR").await.unwrap());
    h.sql(format!("UPDATE {jobs} SET reject_code='NOT_ALLOWED',reject_message='worker text' WHERE id='{}'", other.id)).await;
    assert_eq!(h.store.status(&mut c, &other.id, "owner-1").await.unwrap().unwrap().rejection, None);
    h.sql(format!("UPDATE {jobs} SET reject_code='lower case',reject_message=CONCAT('a', CHAR(7)) WHERE id='{}'", rejected.id)).await;
    assert_eq!(h.store.status(&mut c, &rejected.id, "owner-1").await.unwrap().unwrap().rejection, None);
    h.sql(format!("UPDATE {jobs} SET reject_code='NOT_ALLOWED',reject_message='business rule refused' WHERE id='{}'", rejected.id)).await;

    // After the result window the reason is hidden at once, and payload expiry removes it.
    h.sql(format!("UPDATE {jobs} SET result_expires_at=DATE_SUB(UTC_TIMESTAMP(6),INTERVAL 1 SECOND) WHERE id='{}'", rejected.id)).await;
    assert_eq!(h.store.status(&mut c, &rejected.id, "owner-1").await.unwrap().unwrap().rejection, None);
    assert!(h.store.expire_payloads(&mut c).await.unwrap().contains(&rejected.id));
    assert_eq!(h.cell(format!("SELECT reject_message FROM {jobs} WHERE id='{}'", rejected.id)).await, None);

    // An operator redrive starts the run over without the old reason.
    let again = h.store.enqueue(&mut c, run("redriven")).await.unwrap();
    let lease = h.store.claim(&mut c, "worker").await.unwrap().unwrap();
    assert!(h.store.fail_rejected(&mut c, &lease, "WIRE.EXTENSION_REJECTED", &reason).await.unwrap());
    assert_eq!(h.store.redrive(&mut c, &again.id, &"d".repeat(64)).await.unwrap(), Redrive::Queued);
    assert_eq!(h.cell(format!("SELECT reject_code FROM {jobs} WHERE id='{}'", again.id)).await, None);
    assert_eq!(h.store.status(&mut c, &again.id, "owner-1").await.unwrap().unwrap().rejection, None);
}

/// JOB-12 queues on MySQL: the same scoping as the PostgreSQL store, fairness counted inside the queue, plus the contention and
/// reclaim signals.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_job_store_claims_inside_a_queue_with_fairness_priority_and_contention_signals() {
    use aip_execution::QueueScope;
    let h = Harness::new().await;
    let mut c = h.conn().await;
    let queue =
        |owner: &str, operation: &str, key: &str| NewRun { owner: owner.into(), operation: operation.into(), input: json!({"k": key}), ..run(key) };
    for n in 0..3 {
        h.store.enqueue(&mut c, queue("flood", "report", &format!("flood-report-{n}"))).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    for n in 0..3 {
        h.store.enqueue(&mut c, queue("flood", "charge", &format!("flood-charge-{n}"))).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    for n in 0..2 {
        h.store.enqueue(&mut c, queue("small", "charge", &format!("small-charge-{n}"))).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    h.store.enqueue(&mut c, queue("small", "email", "small-email")).await.unwrap();
    let payments = QueueScope::Only(vec!["charge".into(), "refund".into()]);
    let default = QueueScope::Except(vec!["charge".into(), "refund".into(), "email".into()]);
    for _ in 0..3 {
        let lease = h.store.claim_scoped(&mut c, "worker", &[], &default).await.unwrap().lease.expect("default work");
        assert!(lease.input["k"].as_str().unwrap().starts_with("flood-report"), "only operations without a queue");
        assert!(!lease.reclaimed);
    }
    assert!(h.store.claim_scoped(&mut c, "worker", &[], &default).await.unwrap().lease.is_none());
    // flood holds 3 default-queue leases; inside payments nobody holds anything, so the oldest job goes first and owners alternate.
    let mut order = vec![];
    while let Some(lease) = h.store.claim_scoped(&mut c, "worker", &[], &payments).await.unwrap().lease {
        order.push(lease.input["k"].as_str().unwrap().to_string());
    }
    assert_eq!(order, ["flood-charge-0", "small-charge-0", "flood-charge-1", "small-charge-1", "flood-charge-2"]);
    assert!(h.store.claim_scoped(&mut c, "worker", &[], &QueueScope::Only(vec![])).await.unwrap().lease.is_none(), "empty matches nothing");
    assert_eq!(
        h.store.claim_scoped(&mut c, "worker", &[], &QueueScope::Only(vec!["email".into()])).await.unwrap().lease.unwrap().input["k"],
        "small-email"
    );

    // Priority inside a queue.
    h.store.enqueue(&mut c, queue("a", "refund", "a-refund")).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    h.store.enqueue(&mut c, queue("a", "charge", "a-charge")).await.unwrap();
    let priorities = vec![("charge".to_string(), 2), ("refund".to_string(), 0)];
    let first = h.store.claim_scoped(&mut c, "worker", &priorities, &payments).await.unwrap().lease.unwrap();
    assert_eq!(first.input["k"], "a-charge");

    // Contention: the only runnable run is locked by another claimant's open transaction.
    let mut holder = h.conn().await;
    let mut tx = holder.start_transaction(mysql_async::TxOpts::default()).await.unwrap();
    use mysql_async::prelude::Queryable;
    let locked: Option<String> = tx.exec_first(format!("SELECT id FROM `{META}`.`aip_jobs` WHERE state = 'QUEUED' FOR UPDATE"), ()).await.unwrap();
    assert!(locked.is_some());
    let lost = h.store.claim_scoped(&mut c, "worker", &priorities, &payments).await.unwrap();
    assert!(lost.lease.is_none() && lost.contended, "work existed, another claimant held it");
    tx.rollback().await.unwrap();
    let empty = h.store.claim_scoped(&mut c, "worker", &[], &QueueScope::Only(vec!["nobody".into()])).await.unwrap();
    assert!(empty.lease.is_none() && !empty.contended);

    // Reclaim: the lease runs out and the next claim says it took the run over.
    h.sql(format!("UPDATE `{META}`.`aip_jobs` SET lease_until = DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE id = '{}'", first.run_id)).await;
    let taken = h.store.claim_scoped(&mut c, "worker-2", &priorities, &payments).await.unwrap().lease;
    let taken = taken.expect("an expired lease is claimable");
    assert!(taken.reclaimed, "a run taken over from an expired lease is reported as reclaimed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_portable_job_admission_and_invalid_output_are_deterministic() {
    let h = Harness::new().await;
    let mut c = h.conn().await;
    for payload in [json!({"nested":["bad\0value"]}), json!({"bad\0key":1})] {
        let mut request = run("portable");
        request.input = payload;
        assert_eq!(h.store.enqueue(&mut c, request).await, Err(Error::InvalidRun));
    }
    let mut invalid = run("portable");
    invalid.grant = json!({"scope":"bad\0grant"});
    assert_eq!(h.store.enqueue(&mut c, invalid).await, Err(Error::InvalidRun));
    let mut invalid = run("portable");
    invalid.trace_id = Some("bad\0trace".into());
    assert_eq!(h.store.enqueue(&mut c, invalid).await, Err(Error::InvalidRun));
    let mut request = run("portable");
    request.input = json!({"literal":"\\u0000"});
    let accepted = h.store.enqueue(&mut c, request.clone()).await.unwrap();
    assert_eq!(h.store.enqueue(&mut c, request).await.unwrap().id, accepted.id);
    assert_eq!(h.store.claim(&mut c, "bad\0worker").await, Err(Error::InvalidRun));
    assert_eq!(h.store.claim_with_priorities(&mut c, "worker", &[("bad\0operation".into(), 2)]).await, Err(Error::InvalidRun));
    let lease = h.store.claim(&mut c, "worker").await.unwrap().unwrap();
    let output = json!({"nested":{"bad\0key":1}});
    assert_eq!(h.store.finish(&mut c, &lease, output.clone()).await, Err(Error::InvalidRun));
    assert_eq!(h.store.finish_or_fail_oversized(&mut c, &lease, output.clone()).await.unwrap(), Some("FAILED"));
    assert_eq!(h.store.finish_or_fail_oversized(&mut c, &lease, output).await.unwrap(), None);
    let terminal = h.store.status(&mut c, &accepted.id, "owner-1").await.unwrap().unwrap();
    assert_eq!(terminal.state, "FAILED");
    assert_eq!(terminal.error.as_deref(), Some("WIRE.OUTPUT_INVALID"));
    assert_eq!(terminal.attempt, 1);
    assert!(terminal.output.is_none());
    assert!(h.store.claim(&mut c, "next-worker").await.unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_portable_message_admission_does_not_consume_invalid_key() {
    use aip_execution::messages::Error as MessageError;
    use aip_migrate::mysql_messages::MysqlMessageStore;
    let h = Harness::new().await;
    let store = if h.is_mariadb { MysqlMessageStore::new(META).unwrap().for_mariadb() } else { MysqlMessageStore::new(META).unwrap() };
    let mut c = h.conn().await;
    for payload in [json!({"nested":["a\0b"]}), json!({"bad\0key":1})] {
        assert_eq!(store.enqueue(&mut c, message("owner-a", "portable", "key", payload)).await, Err(MessageError::InvalidMessage));
    }
    let accepted = store.enqueue(&mut c, message("owner-a", "portable", "key", json!({"literal":"\\u0000"}))).await.unwrap();
    let lease = store.claim(&mut c, "owner-a", "portable", "worker", 30_000).await.unwrap().unwrap();
    assert_eq!(lease.id, accepted.id);
    assert_eq!(lease.deliveries, 1);
    assert!(store.ack(&mut c, &lease).await.unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: needs a dedicated MySQL 8.4 or MariaDB 11.4 fixture; run with -- --ignored"]
async fn mysql_job_replay_sees_committed_duplicate_after_repeatable_read_snapshot() {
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
    let request = run("snapshot-replay");
    let committed = h.store.enqueue(&mut other, request.clone()).await.unwrap();
    let mut changed = request.clone();
    changed.actor += 1;
    let rejected = h.store.enqueue(&mut old, changed.clone()).await;
    let mut replay_request = request;
    replay_request.max_attempts = 5;
    let replay = if strict {
        assert_eq!(rejected, Err(Error::SnapshotConflict));
        old.rollback().await.unwrap();
        let mut fresh = connection.start_transaction(TxOpts::default()).await.unwrap();
        assert_eq!(h.store.enqueue(&mut fresh, changed).await, Err(Error::IdempotencyConflict));
        let replay = h.store.enqueue(&mut fresh, replay_request).await.unwrap();
        fresh.commit().await.unwrap();
        replay
    } else {
        assert_eq!(rejected, Err(Error::IdempotencyConflict));
        let replay = h.store.enqueue(&mut old, replay_request).await.unwrap();
        old.commit().await.unwrap();
        replay
    };
    assert_eq!(replay.id, committed.id);
    assert!(replay.replayed);
    let count: Option<u64> = other.query_first(format!("SELECT COUNT(*) FROM {META}.aip_jobs")).await.unwrap();
    assert_eq!(count, Some(1));
    let lease = h.store.claim(&mut other, "worker").await.unwrap().unwrap();
    assert_eq!(lease.run_id.to_string(), committed.id);
    assert!(h.store.fail(&mut other, &lease, "WIRE.TEST_FAILURE").await.unwrap());
    assert_eq!(h.store.redrive(&mut other, &committed.id, &"d".repeat(64)).await.unwrap(), Redrive::Queued);
    assert!(!h.store.finish(&mut other, &lease, json!({"old":true})).await.unwrap());
}
