use aip_execution::{Error, NewRun, Redrive, Store, ddl};
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_postgres::{Client, NoTls};

const DB: &str = aip_test_support::test_database_url!();
const OWNER: &str = "https://issuer.example|subject-1";
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Db {
    client: Client,
    schema: String,
}

impl Db {
    async fn new() -> Self {
        let schema = format!("aip_execution_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let (client, connection) = tokio_postgres::connect(DB, NoTls).await.expect("connect to local test PostgreSQL");
        tokio::spawn(async move {
            let _ = connection.await;
        });
        client.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        client.batch_execute(&ddl(&schema).unwrap()).await.unwrap();
        Self { client, schema }
    }

    fn store(&self) -> Store {
        Store::new(&self.schema).unwrap()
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

fn new_run(key: &str, input: serde_json::Value) -> NewRun {
    NewRun {
        owner: "https://issuer.example|subject-1".into(),
        actor: 17,
        grant: json!({"scope":"operation:normalize"}),
        operation: "normalize".into(),
        contract: "contract-a".into(),
        deployment: "deployment-a".into(),
        implementation: "sha256:impl-a".into(),
        input,
        key: key.into(),
        timeout_ms: 30_000,
        max_attempts: 3,
        ttl_ms: 60_000,
        delay_ms: 0,
        trace_id: None,
    }
}

#[tokio::test]
async fn enqueue_reuses_same_idempotency_key_and_rejects_changed_input() {
    let db = Db::new().await;
    let store = db.store();
    let first = store.enqueue(&db.client, new_run("k1", json!({"x":1}))).await.unwrap();
    let mut refreshed = new_run("k1", json!({"x":1}));
    refreshed.grant = json!({"scope":"refreshed-grant","issuedAt":2});
    let replay = store.enqueue(&db.client, refreshed).await.unwrap();
    assert_eq!(first.id, replay.id);
    let lease = store.claim(&db.client, "worker-a").await.unwrap().unwrap();
    assert_eq!(lease.grant, json!({"scope":"operation:normalize"}));
    assert_eq!(store.enqueue(&db.client, new_run("k1", json!({"x":2}))).await.unwrap_err(), Error::IdempotencyConflict);
}

#[tokio::test]
async fn concurrent_claims_skip_locked_rows_and_stale_epoch_cannot_finish() {
    let db = Db::new().await;
    let store = db.store();
    store.enqueue(&db.client, new_run("k1", json!({"x":1}))).await.unwrap();
    store.enqueue(&db.client, new_run("k2", json!({"x":2}))).await.unwrap();

    let (one, two) = tokio::join!(store.claim(&db.client, "worker-a"), store.claim(&db.client, "worker-b"));
    let (one, two) = (one.unwrap().unwrap(), two.unwrap().unwrap());
    assert_ne!(one.run_id, two.run_id);

    db.client
        .execute(&format!("UPDATE {}.aip_jobs SET lease_until=clock_timestamp()-interval '1 second' WHERE id=$1", db.schema), &[&one.run_id])
        .await
        .unwrap();
    let replacement = store.claim(&db.client, "worker-c").await.unwrap().unwrap();
    assert_eq!(one.run_id, replacement.run_id);
    assert!(replacement.epoch > one.epoch);
    assert!(!store.finish(&db.client, &one, json!({"stale":true})).await.unwrap());
    assert!(store.finish(&db.client, &replacement, json!({"ok":true})).await.unwrap());
}

#[tokio::test]
async fn owner_checks_hide_run_and_result_and_cancel_from_other_owner() {
    let db = Db::new().await;
    let store = db.store();
    let owner = "https://issuer.example|subject-1";
    let run = store.enqueue(&db.client, new_run("k1", json!({"x":1}))).await.unwrap();
    assert_eq!(store.status(&db.client, &run.id, "other-owner").await.unwrap(), None);
    assert_eq!(store.result(&db.client, &run.id, "other-owner").await.unwrap(), None);
    assert_eq!(store.cancel(&db.client, &run.id, "other-owner").await.unwrap(), None);
    assert_eq!(store.status(&db.client, &run.id, owner).await.unwrap().unwrap().state, "QUEUED");
}

#[tokio::test]
async fn retry_limit_and_run_deadline_make_run_terminal() {
    let db = Db::new().await;
    let store = db.store();
    let mut input = new_run("k1", json!({"x":1}));
    input.max_attempts = 1;
    let run = store.enqueue(&db.client, input).await.unwrap();
    let lease = store.claim(&db.client, "worker-a").await.unwrap().unwrap();
    assert_eq!(store.retry_after_state(&db.client, &lease, "worker crashed", None).await.unwrap(), Some("FAILED"));
    assert_eq!(store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap().state, "FAILED");
    assert_eq!(store.retry_after_state(&db.client, &lease, "worker crashed", None).await.unwrap(), None);
    assert!(store.claim(&db.client, "worker-b").await.unwrap().is_none());

    let queued = store.enqueue(&db.client, new_run("k2", json!({"x":2}))).await.unwrap();
    let lease = store.claim(&db.client, "worker-b").await.unwrap().unwrap();
    assert_eq!(store.retry_after_state(&db.client, &lease, "temporary failure", None).await.unwrap(), Some("QUEUED"));
    assert_eq!(store.status(&db.client, &queued.id, OWNER).await.unwrap().unwrap().state, "QUEUED");
}

/// Milliseconds from now until the next attempt and the extra run budget, read from the row.
async fn next_attempt(db: &Db, id: &str) -> (i64, i64, String) {
    let row = db
        .client
        .query_one(
            &format!(
                "SELECT (extract(epoch FROM next_run_at - clock_timestamp())*1000)::bigint, \
                        (extract(epoch FROM run_deadline - clock_timestamp())*1000)::bigint, state FROM {}.aip_jobs WHERE id=$1::text::uuid",
                db.schema
            ),
            &[&id],
        )
        .await
        .unwrap();
    (row.get(0), row.get(1), row.get(2))
}

#[tokio::test]
async fn an_extension_can_choose_the_wait_before_the_next_attempt() {
    let db = Db::new().await;
    let store = db.store();

    // Without a requested wait the first retry waits the default one second.
    let plain = store.enqueue(&db.client, new_run("plain", json!({"x":1}))).await.unwrap();
    let lease = store.claim(&db.client, "w").await.unwrap().unwrap();
    assert!(store.retry(&db.client, &lease, "WIRE.RETRY_LATER").await.unwrap());
    let (plain_wait, plain_budget, state) = next_attempt(&db, &plain.id).await;
    assert_eq!(state, "QUEUED");
    assert!((0..=1000).contains(&plain_wait), "{plain_wait}");

    // A requested wait replaces it, and the run budget grows by the extra wait so the retry is not born expired.
    let asked = store.enqueue(&db.client, new_run("asked", json!({"x":2}))).await.unwrap();
    let lease = store.claim(&db.client, "w").await.unwrap().unwrap();
    assert!(store.retry_after(&db.client, &lease, "WIRE.RETRY_LATER", Some(20_000)).await.unwrap());
    let (wait, budget, state) = next_attempt(&db, &asked.id).await;
    assert_eq!(state, "QUEUED");
    assert!((19_000..=20_000).contains(&wait), "{wait}");
    assert!(budget >= plain_budget + 18_000, "the run budget follows the wait: {budget} vs {plain_budget}");

    // Too short a wait is raised to one second, too long a one is cut to an hour.
    let short = store.enqueue(&db.client, new_run("short", json!({"x":3}))).await.unwrap();
    let lease = store.claim(&db.client, "w").await.unwrap().unwrap();
    assert!(store.retry_after(&db.client, &lease, "WIRE.RETRY_LATER", Some(5)).await.unwrap());
    let (wait, _, _) = next_attempt(&db, &short.id).await;
    assert!((0..=1000).contains(&wait) && wait > 0, "{wait}");
    let long = store.enqueue(&db.client, new_run("long", json!({"x":4}))).await.unwrap();
    let lease = store.claim(&db.client, "w").await.unwrap().unwrap();
    assert!(store.retry_after(&db.client, &lease, "WIRE.RETRY_LATER", Some(i64::MAX)).await.unwrap());
    let (wait, _, _) = next_attempt(&db, &long.id).await;
    assert!((3_599_000..=3_600_000).contains(&wait), "{wait}");

    // The attempt limit still wins over a requested wait.
    let mut last = new_run("last", json!({"x":5}));
    last.max_attempts = 1;
    let run = store.enqueue(&db.client, last).await.unwrap();
    let lease = store.claim(&db.client, "w").await.unwrap().unwrap();
    store.retry_after(&db.client, &lease, "WIRE.RETRY_LATER", Some(20_000)).await.unwrap();
    assert_eq!(next_attempt(&db, &run.id).await.2, "FAILED");
}

#[tokio::test]
async fn expired_result_payload_is_hidden_while_status_tombstone_remains() {
    let db = Db::new().await;
    let store = db.store();
    let mut input = new_run("k1", json!({"x":1}));
    // A 25ms TTL could expire between finish and the first read on a loaded CI runner.
    // Keep the live side observable, then advance the stored DB deadline explicitly.
    input.ttl_ms = 60_000;
    let run = store.enqueue(&db.client, input).await.unwrap();
    let lease = store.claim(&db.client, "worker-a").await.unwrap().unwrap();
    assert!(store.finish(&db.client, &lease, json!({"secret":"result"})).await.unwrap());
    let result = store.result(&db.client, &run.id, "https://issuer.example|subject-1").await.unwrap().unwrap();
    assert_eq!(result.operation, "normalize");
    assert_eq!(result.output, json!({"secret":"result"}));
    db.client
        .execute(
            &format!("UPDATE {}.aip_jobs SET result_expires_at=clock_timestamp()-interval '1 second' WHERE id=$1", db.schema),
            &[&uuid::Uuid::parse_str(&run.id).unwrap()],
        )
        .await
        .unwrap();
    assert_eq!(store.result(&db.client, &run.id, "https://issuer.example|subject-1").await.unwrap(), None);
    assert_eq!(store.status(&db.client, &run.id, "https://issuer.example|subject-1").await.unwrap().unwrap().state, "SUCCEEDED");
    let cancelled = store.cancel(&db.client, &run.id, "https://issuer.example|subject-1").await.unwrap().unwrap();
    assert_eq!(cancelled.output, None);
}

#[tokio::test]
async fn payload_expiry_scrubs_secrets_and_keeps_idempotency_tombstone() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.enqueue(&db.client, new_run("scrub-me", json!({"secret":"input"}))).await.unwrap();
    let lease = store.claim(&db.client, "worker-a").await.unwrap().unwrap();
    assert!(store.finish(&db.client, &lease, json!({"secret":"output"})).await.unwrap());
    assert!(store.result(&db.client, &run.id, OWNER).await.unwrap().is_some());

    let mut active = new_run("active-payload", json!({"secret":"active-input"}));
    active.grant = json!({"secret":"active-grant"});
    let active_run = store.enqueue(&db.client, active).await.unwrap();
    db.client
        .execute(
            &format!("UPDATE {}.aip_jobs SET result_expires_at=clock_timestamp()-interval '1 second' WHERE id=$1", db.schema),
            &[&uuid::Uuid::parse_str(&run.id).unwrap()],
        )
        .await
        .unwrap();

    assert_eq!(store.result(&db.client, &run.id, OWNER).await.unwrap(), None);
    let expired = store.expire_payloads(&db.client).await.unwrap();
    assert_eq!(expired, vec![uuid::Uuid::parse_str(&run.id).unwrap()]);
    assert_eq!(store.result(&db.client, &run.id, OWNER).await.unwrap(), None);
    let status = store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap();
    assert_eq!(status.state, "SUCCEEDED");
    assert_eq!(status.operation, "normalize");
    assert_eq!(status.output, None);

    let scrubbed = db
        .client
        .query_one(
            &format!("SELECT input,grant_data,output,owner,operation,idempotency_key,input_digest,state FROM {}.aip_jobs WHERE id=$1", db.schema),
            &[&uuid::Uuid::parse_str(&run.id).unwrap()],
        )
        .await
        .unwrap();
    assert_eq!(scrubbed.get::<_, serde_json::Value>(0), json!({}));
    assert_eq!(scrubbed.get::<_, serde_json::Value>(1), json!({}));
    assert_eq!(scrubbed.get::<_, Option<serde_json::Value>>(2), None);
    assert_eq!(scrubbed.get::<_, String>(3), OWNER);
    assert_eq!(scrubbed.get::<_, String>(4), "normalize");
    assert_eq!(scrubbed.get::<_, String>(5), "scrub-me");
    assert_ne!(scrubbed.get::<_, String>(6), "");
    assert_eq!(scrubbed.get::<_, String>(7), "SUCCEEDED");

    let mut replay = new_run("scrub-me", json!({"secret":"input"}));
    replay.grant = json!({"refreshed":true});
    assert_eq!(store.enqueue(&db.client, replay).await.unwrap().id, run.id);
    let active_payload = db
        .client
        .query_one(
            &format!("SELECT input,grant_data,output FROM {}.aip_jobs WHERE id=$1", db.schema),
            &[&uuid::Uuid::parse_str(&active_run.id).unwrap()],
        )
        .await
        .unwrap();
    assert_eq!(active_payload.get::<_, serde_json::Value>(0), json!({"secret":"active-input"}));
    assert_eq!(active_payload.get::<_, serde_json::Value>(1), json!({"secret":"active-grant"}));
    assert_eq!(active_payload.get::<_, Option<serde_json::Value>>(2), None);
    assert!(store.expire_payloads(&db.client).await.unwrap().is_empty());

    let missing_output = store.enqueue(&db.client, new_run("null-output", json!({"x":3}))).await.unwrap();
    let missing_output_lease = store.claim(&db.client, "worker-b").await.unwrap().unwrap();
    assert!(store.finish(&db.client, &missing_output_lease, json!({"ok":true})).await.unwrap());
    db.client
        .execute(&format!("UPDATE {}.aip_jobs SET output=NULL WHERE id=$1", db.schema), &[&uuid::Uuid::parse_str(&missing_output.id).unwrap()])
        .await
        .unwrap();
    assert_eq!(store.result(&db.client, &missing_output.id, OWNER).await.unwrap(), None);
}

#[tokio::test]
async fn expired_run_deadline_rejects_completion() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.enqueue(&db.client, new_run("k1", json!({"x":1}))).await.unwrap();
    let lease = store.claim(&db.client, "worker-a").await.unwrap().unwrap();
    db.client
        .execute(&format!("UPDATE {}.aip_jobs SET run_deadline=clock_timestamp()-interval '1 second' WHERE id=$1", db.schema), &[&lease.run_id])
        .await
        .unwrap();
    assert!(!store.heartbeat(&db.client, &lease).await.unwrap());
    assert!(!store.finish(&db.client, &lease, json!({"tooLate":true})).await.unwrap());
    assert_eq!(store.status(&db.client, &run.id, "https://issuer.example|subject-1").await.unwrap().unwrap().state, "RUNNING");
    assert_eq!(store.claim(&db.client, "worker-b").await.unwrap(), None);
    let status = store.status(&db.client, &run.id, "https://issuer.example|subject-1").await.unwrap().unwrap();
    assert_eq!(status.state, "FAILED");
    assert_eq!(status.error.as_deref(), Some("deadline_exceeded"));
}

#[tokio::test]
async fn running_cancel_is_a_request_until_worker_acknowledges_exit() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.enqueue(&db.client, new_run("k1", json!({"x":1}))).await.unwrap();
    let lease = store.claim(&db.client, "worker-a").await.unwrap().unwrap();
    let requested = store.cancel(&db.client, &run.id, "https://issuer.example|subject-1").await.unwrap().unwrap();
    assert_eq!(requested.state, "CANCEL_REQUESTED");
    assert!(!store.finish(&db.client, &lease, json!({"lostRace":true})).await.unwrap());
    let mut stale = lease.clone();
    stale.epoch += 1;
    assert!(!store.acknowledge_cancel(&db.client, &stale).await.unwrap());
    assert!(store.acknowledge_cancel(&db.client, &lease).await.unwrap());
    assert_eq!(store.status(&db.client, &run.id, "https://issuer.example|subject-1").await.unwrap().unwrap().state, "CANCELLED");
}

#[tokio::test]
async fn uncertain_external_cancel_is_terminal_only_for_the_current_lease() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.enqueue(&db.client, new_run("uncertain-cancel", json!({"x":1}))).await.unwrap();
    let lease = store.claim(&db.client, "worker-a").await.unwrap().unwrap();
    assert_eq!(store.cancel(&db.client, &run.id, OWNER).await.unwrap().unwrap().state, "CANCEL_REQUESTED");

    let mut stale = lease.clone();
    stale.epoch += 1;
    assert!(!store.reject_cancel(&db.client, &stale, "WIRE.CANCELLATION_UNCONFIRMED").await.unwrap());
    assert_eq!(store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap().state, "CANCEL_REQUESTED");

    assert!(store.reject_cancel(&db.client, &lease, "WIRE.CANCELLATION_UNCONFIRMED").await.unwrap());
    let status = store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap();
    assert_eq!(status.state, "FAILED");
    assert_eq!(status.error.as_deref(), Some("WIRE.CANCELLATION_UNCONFIRMED"));
    assert!(!store.check_lease(&db.client, &lease).await.unwrap());
    assert_eq!(store.claim(&db.client, "worker-b").await.unwrap(), None);
}

#[tokio::test]
async fn execution_store_methods_accept_the_callers_transaction() {
    let mut db = Db::new().await;
    let store = db.store();
    let tx = db.client.transaction().await.unwrap();
    let run = store.enqueue(&tx, new_run("tx-success", json!({"x":1}))).await.unwrap();
    let lease = store.claim(&tx, "worker-tx").await.unwrap().unwrap();
    assert!(store.check_lease(&tx, &lease).await.unwrap());
    assert!(store.heartbeat(&tx, &lease).await.unwrap());
    assert!(store.finish(&tx, &lease, json!({"ok":true})).await.unwrap());
    assert_eq!(store.status(&tx, &run.id, OWNER).await.unwrap().unwrap().state, "SUCCEEDED");
    assert_eq!(store.result(&tx, &run.id, OWNER).await.unwrap().unwrap().output, json!({"ok":true}));

    let failed_run = store.enqueue(&tx, new_run("tx-fail", json!({"x":2}))).await.unwrap();
    let failed_lease = store.claim(&tx, "worker-tx").await.unwrap().unwrap();
    assert!(store.fail(&tx, &failed_lease, "FAILED_TEST").await.unwrap());
    assert_eq!(store.status(&tx, &failed_run.id, OWNER).await.unwrap().unwrap().state, "FAILED");

    let retry_run = store.enqueue(&tx, new_run("tx-retry", json!({"x":3}))).await.unwrap();
    let retry_lease = store.claim(&tx, "worker-tx").await.unwrap().unwrap();
    assert!(store.retry(&tx, &retry_lease, "TEMPORARY_TEST").await.unwrap());
    assert_eq!(store.status(&tx, &retry_run.id, OWNER).await.unwrap().unwrap().state, "QUEUED");
    assert!(store.cancel(&tx, &retry_run.id, OWNER).await.unwrap().is_some());
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn expired_cancel_lease_fails_as_unconfirmed_and_is_never_reclaimed() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.enqueue(&db.client, new_run("cancel-crash", json!({"x":1}))).await.unwrap();
    let lease = store.claim(&db.client, "worker-a").await.unwrap().unwrap();
    assert_eq!(store.cancel(&db.client, &run.id, OWNER).await.unwrap().unwrap().state, "CANCEL_REQUESTED");
    db.client
        .execute(&format!("UPDATE {}.aip_jobs SET lease_until=clock_timestamp()-interval '1 second' WHERE id=$1", db.schema), &[&lease.run_id])
        .await
        .unwrap();

    assert_eq!(store.claim(&db.client, "worker-b").await.unwrap(), None);
    let state = store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap();
    assert_eq!(state.state, "FAILED");
    assert_eq!(state.error.as_deref(), Some("WIRE.CANCELLATION_UNCONFIRMED"));
    assert!(!store.acknowledge_cancel(&db.client, &lease).await.unwrap());
}

#[tokio::test]
async fn initial_delay_defers_first_claim() {
    let db = Db::new().await;
    let store = db.store();
    let mut run = new_run("delayed", json!({"x":1}));
    run.delay_ms = 200;
    store.enqueue(&db.client, run).await.unwrap();
    assert_eq!(store.claim(&db.client, "worker-a").await.unwrap(), None);
    tokio::time::sleep(std::time::Duration::from_millis(220)).await;
    assert!(store.claim(&db.client, "worker-a").await.unwrap().is_some());
}

#[tokio::test]
async fn permanent_failure_is_a_terminal_lease_cas() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.enqueue(&db.client, new_run("permanent", json!({"x":1}))).await.unwrap();
    let lease = store.claim(&db.client, "worker-a").await.unwrap().unwrap();
    assert!(store.check_lease(&db.client, &lease).await.unwrap());
    assert!(store.fail(&db.client, &lease, "WIRE.OUTPUT_INVALID").await.unwrap());
    assert!(!store.check_lease(&db.client, &lease).await.unwrap());
    let status = store.status(&db.client, &run.id, "https://issuer.example|subject-1").await.unwrap().unwrap();
    assert_eq!(status.state, "FAILED");
    assert_eq!(status.operation, "normalize");
    assert_eq!(status.error.as_deref(), Some("WIRE.OUTPUT_INVALID"));
}

#[tokio::test]
async fn payload_and_budget_limits_are_enforced() {
    let db = Db::new().await;
    let store = db.store();
    let oversized = new_run("large", json!({"data":"x".repeat((1 << 20) + 1)}));
    assert_eq!(store.enqueue(&db.client, oversized).await.unwrap_err(), Error::PayloadTooLarge);

    let mut invalid_budget = new_run("budget", json!({"x":1}));
    invalid_budget.timeout_ms = 24 * 60 * 60 * 1000 + 1;
    assert_eq!(store.enqueue(&db.client, invalid_budget).await.unwrap_err(), Error::InvalidRun);
}

#[tokio::test]
async fn oversized_result_is_rejected_without_finishing_lease() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.enqueue(&db.client, new_run("large-result", json!({"x":1}))).await.unwrap();
    let lease = store.claim(&db.client, "worker-a").await.unwrap().unwrap();
    let output = json!({"data":"x".repeat((1 << 20) + 1)});
    assert_eq!(store.finish(&db.client, &lease, output).await.unwrap_err(), Error::PayloadTooLarge);
    assert!(store.check_lease(&db.client, &lease).await.unwrap());
    assert_eq!(store.status(&db.client, &run.id, "https://issuer.example|subject-1").await.unwrap().unwrap().state, "RUNNING");
}

#[tokio::test]
async fn oversized_completed_invocation_is_terminal_without_another_attempt() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.enqueue(&db.client, new_run("large-completed", json!({}))).await.unwrap();
    let lease = store.claim(&db.client, "worker-a").await.unwrap().unwrap();
    let output = json!({"data":"x".repeat(1 << 20)});
    assert_eq!(store.finish_or_fail_oversized(&db.client, &lease, output.clone()).await.unwrap(), Some("FAILED"));
    let status = store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap();
    assert_eq!(status.state, "FAILED");
    assert_eq!(status.error.as_deref(), Some("WIRE.OUTPUT_TOO_LARGE"));
    assert_eq!(status.attempt, 1);
    assert!(status.output.is_none());
    assert_eq!(store.finish_or_fail_oversized(&db.client, &lease, output).await.unwrap(), None);
    assert!(store.claim(&db.client, "worker-b").await.unwrap().is_none());
    let run = store.enqueue(&db.client, new_run("small-completed", json!({}))).await.unwrap();
    let lease = store.claim(&db.client, "worker-b").await.unwrap().unwrap();
    assert_eq!(store.finish_or_fail_oversized(&db.client, &lease, json!({"ok":true})).await.unwrap(), Some("SUCCEEDED"));
    assert_eq!(store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap().output, Some(json!({"ok":true})));
}

#[tokio::test]
async fn invalid_completed_output_is_terminal_only_for_the_live_lease() {
    let db = Db::new().await;
    let store = db.store();
    for (key, output) in [("nul-value", json!({"nested":["bad\0value"]})), ("nul-key", json!({"bad\0key":1}))] {
        let run = store.enqueue(&db.client, new_run(key, json!({}))).await.unwrap();
        let lease = store.claim(&db.client, "worker-a").await.unwrap().unwrap();
        let mut stale = lease.clone();
        stale.epoch -= 1;
        assert_eq!(store.finish_or_fail_oversized(&db.client, &stale, output.clone()).await.unwrap(), None);
        assert!(store.check_lease(&db.client, &lease).await.unwrap());
        assert_eq!(store.finish_or_fail_oversized(&db.client, &lease, output.clone()).await.unwrap(), Some("FAILED"));
        let terminal = store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap();
        assert_eq!(terminal.state, "FAILED");
        assert_eq!(terminal.error.as_deref(), Some("WIRE.OUTPUT_INVALID"));
        assert_eq!(terminal.attempt, 1);
        assert!(terminal.output.is_none());
        assert!(store.result(&db.client, &run.id, OWNER).await.unwrap().is_none());
        assert_eq!(store.finish_or_fail_oversized(&db.client, &lease, output).await.unwrap(), None);
        assert!(store.claim(&db.client, "worker-b").await.unwrap().is_none());
    }
}

#[tokio::test]
async fn operator_lists_without_payloads_and_redrives_a_failed_run_as_the_same_fenced_run() {
    let db = Db::new().await;
    let store = db.store();
    let mut input = new_run("dead", json!({"secret":"payload"}));
    input.max_attempts = 1;
    let run = store.enqueue(&db.client, input).await.unwrap();
    store.enqueue(&db.client, new_run("alive", json!({"x":1}))).await.unwrap();
    let first = store.claim(&db.client, "worker-a").await.unwrap().unwrap();
    assert_eq!(first.run_id.to_string(), run.id);
    assert!(store.fail(&db.client, &first, "WIRE.EXTENSION_ERROR").await.unwrap());

    let failed = store.list(&db.client, Some("FAILED"), None, 50).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!((failed[0].id.as_str(), failed[0].error.as_deref(), failed[0].redrivable), (run.id.as_str(), Some("WIRE.EXTENSION_ERROR"), true));
    assert!(!serde_json::to_string(&failed).unwrap().contains("payload"), "operator listing must not expose job input");
    assert_eq!(store.list(&db.client, None, Some("normalize"), 50).await.unwrap().len(), 2);
    assert!(store.list(&db.client, Some("DONE"), None, 50).await.is_err());

    assert_eq!(store.redrive(&db.client, &run.id, "deployment-b").await.unwrap(), Redrive::DeploymentChanged);
    assert_eq!(store.redrive(&db.client, &uuid_like(), "deployment-a").await.unwrap(), Redrive::NotFound);
    assert_eq!(store.redrive(&db.client, &run.id, "deployment-a").await.unwrap(), Redrive::Queued);
    assert_eq!(store.redrive(&db.client, &run.id, "deployment-a").await.unwrap(), Redrive::NotFailed);
    let status = store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap();
    assert_eq!((status.state.as_str(), status.attempt, status.error), ("QUEUED", 0, None));

    // The redriven run is claimable again with a newer epoch, so the earlier lease can no longer settle it.
    let mut again = None;
    for _ in 0..2 {
        let lease = store.claim(&db.client, "worker-b").await.unwrap().unwrap();
        if lease.run_id == first.run_id {
            again = Some(lease);
            break;
        }
    }
    let again = again.expect("redriven run claimed");
    assert!(again.epoch > first.epoch);
    assert_eq!(again.input, json!({"secret":"payload"}));
    assert!(!store.finish(&db.client, &first, json!({"stale":true})).await.unwrap());
    assert!(store.finish(&db.client, &again, json!({"ok":true})).await.unwrap());

    // Once the payload is collected, the run is a tombstone and cannot be redriven.
    let mut gone = new_run("gone", json!({"x":2}));
    gone.max_attempts = 1;
    gone.ttl_ms = 60_000;
    let gone = store.enqueue(&db.client, gone).await.unwrap();
    let lease = store.claim(&db.client, "worker-c").await.unwrap().unwrap();
    assert_eq!(lease.run_id.to_string(), gone.id);
    assert!(store.fail(&db.client, &lease, "WIRE.EXTENSION_ERROR").await.unwrap());
    db.client
        .execute(
            &format!("UPDATE {}.aip_jobs SET result_expires_at=clock_timestamp()-interval '1 second' WHERE id=$1", db.schema),
            &[&uuid::Uuid::parse_str(&gone.id).unwrap()],
        )
        .await
        .unwrap();
    store.expire_payloads(&db.client).await.unwrap();
    assert_eq!(store.redrive(&db.client, &gone.id, "deployment-a").await.unwrap(), Redrive::Expired);
}

fn uuid_like() -> String {
    "00000000-0000-4000-8000-000000000000".into()
}

#[tokio::test]
async fn trace_id_is_preserved_across_enqueue_and_claim() {
    let db = Db::new().await;
    let store = db.store();
    let mut run = new_run("traced-job", json!({"x": 10}));
    run.trace_id = Some("4bf92f3577b34da6a3ce929d0e0e4736".to_string());
    let enqueued = store.enqueue(&db.client, run).await.unwrap();
    let lease = store.claim(&db.client, "worker-trace").await.unwrap().expect("claimed lease");
    assert_eq!(lease.run_id.to_string(), enqueued.id);
    assert_eq!(lease.trace_id.as_deref(), Some("4bf92f3577b34da6a3ce929d0e0e4736"));
}

#[tokio::test]
async fn concurrent_redrives_only_one_reports_success() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.enqueue(&db.client, new_run("redrive-race", json!({"x":1}))).await.unwrap();
    let lease = store.claim(&db.client, "worker-a").await.unwrap().unwrap();
    assert!(store.fail(&db.client, &lease, "WIRE.EXTENSION_ERROR").await.unwrap());
    let (other, driver) = tokio_postgres::connect(DB, NoTls).await.unwrap();
    let task = tokio::spawn(driver);
    let (a, b) = tokio::join!(store.redrive(&db.client, &run.id, "deployment-a"), store.redrive(&other, &run.id, "deployment-a"));
    let results = [a.unwrap(), b.unwrap()];
    assert_eq!(results.iter().filter(|result| **result == Redrive::Queued).count(), 1);
    assert_eq!(results.iter().filter(|result| **result == Redrive::NotFailed).count(), 1);
    assert_eq!(store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap().state, "QUEUED");
    task.abort();
}

#[tokio::test]
async fn locked_expired_run_does_not_block_claiming_independent_work() {
    let db = Db::new().await;
    let store = db.store();
    let expired = store.enqueue(&db.client, new_run("expired", json!({}))).await.unwrap();
    let ready = store.enqueue(&db.client, new_run("ready", json!({}))).await.unwrap();
    let expired_id = uuid::Uuid::parse_str(&expired.id).unwrap();
    db.client
        .execute(&format!("UPDATE {}.aip_jobs SET run_deadline=clock_timestamp()-interval '1 second' WHERE id=$1", db.schema), &[&expired_id])
        .await
        .unwrap();
    let (mut blocker, driver) = tokio_postgres::connect(DB, NoTls).await.unwrap();
    let task = tokio::spawn(driver);
    let tx = blocker.transaction().await.unwrap();
    tx.query_one(&format!("SELECT id FROM {}.aip_jobs WHERE id=$1 FOR UPDATE", db.schema), &[&expired_id]).await.unwrap();
    let claimed = tokio::time::timeout(std::time::Duration::from_secs(2), store.claim(&db.client, "worker-a")).await;
    tx.rollback().await.unwrap();
    task.abort();
    let lease = claimed.expect("locked expired row must not block claim").unwrap().unwrap();
    assert_eq!(lease.run_id.to_string(), ready.id);
    assert!(store.claim(&db.client, "worker-b").await.unwrap().is_none());
    assert_eq!(store.status(&db.client, &expired.id, OWNER).await.unwrap().unwrap().state, "FAILED");
}

#[tokio::test]
async fn expired_queued_job_does_not_consume_an_attempt_or_lease_epoch() {
    let db = Db::new().await;
    let store = db.store();
    let expired = store.enqueue(&db.client, new_run("expired-before-claim", json!({}))).await.unwrap();
    let ready = store.enqueue(&db.client, new_run("ready-after-expiry", json!({}))).await.unwrap();
    let id = uuid::Uuid::parse_str(&expired.id).unwrap();
    db.client
        .execute(&format!("UPDATE {}.aip_jobs SET run_deadline=clock_timestamp()-interval '1 second' WHERE id=$1", db.schema), &[&id])
        .await
        .unwrap();
    let lease = store.claim(&db.client, "worker").await.unwrap().unwrap();
    assert_eq!(lease.run_id.to_string(), ready.id);
    let row =
        db.client.query_one(&format!("SELECT state,attempt,lease_epoch,lease_owner FROM {}.aip_jobs WHERE id=$1", db.schema), &[&id]).await.unwrap();
    assert_eq!(row.get::<_, String>(0), "FAILED");
    assert_eq!(row.get::<_, i32>(1), 0);
    assert_eq!(row.get::<_, i64>(2), 0);
    assert_eq!(row.get::<_, Option<String>>(3), None);
}

#[tokio::test]
async fn postgres_job_store_distinguishes_json_null_from_absent_result() {
    let db = Db::new().await;
    let store = db.store();
    let job = store.enqueue(&db.client, new_run("json-null-result", json!({}))).await.unwrap();
    assert!(job.output.is_none());
    assert!(store.result(&db.client, &job.id, OWNER).await.unwrap().is_none());
    let lease = store.claim(&db.client, "worker-a").await.unwrap().unwrap();
    assert!(store.finish(&db.client, &lease, serde_json::Value::Null).await.unwrap());
    assert_eq!(store.status(&db.client, &job.id, OWNER).await.unwrap().unwrap().output, Some(serde_json::Value::Null));
    assert_eq!(store.result(&db.client, &job.id, OWNER).await.unwrap().unwrap().output, serde_json::Value::Null);
    assert!(store.result(&db.client, &job.id, "other-owner").await.unwrap().is_none());
    db.client
        .execute(&format!("UPDATE {}.aip_jobs SET result_expires_at=clock_timestamp()-interval '1 second' WHERE id=$1", db.schema), &[&lease.run_id])
        .await
        .unwrap();
    assert!(store.status(&db.client, &job.id, OWNER).await.unwrap().unwrap().output.is_none());
    assert!(store.result(&db.client, &job.id, OWNER).await.unwrap().is_none());
}

#[tokio::test]
async fn attempt_deadline_fences_reclaim_and_cancellation_checks_all_deadlines() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.enqueue(&db.client, new_run("attempt-expiry", json!({}))).await.unwrap();
    let old = store.claim(&db.client, "old").await.unwrap().unwrap();
    db.client
        .execute(&format!("UPDATE {}.aip_jobs SET attempt_deadline=clock_timestamp()-interval '1 second' WHERE id=$1", db.schema), &[&old.run_id])
        .await
        .unwrap();
    assert!(!store.heartbeat(&db.client, &old).await.unwrap());
    let fresh = store.claim(&db.client, "fresh").await.unwrap().unwrap();
    assert_eq!(fresh.run_id, old.run_id);
    assert!(fresh.epoch > old.epoch);
    assert!(!store.finish(&db.client, &old, json!(null)).await.unwrap());
    assert_eq!(store.cancel(&db.client, &run.id, OWNER).await.unwrap().unwrap().state, "CANCEL_REQUESTED");
    db.client
        .execute(&format!("UPDATE {}.aip_jobs SET run_deadline=clock_timestamp()-interval '1 second' WHERE id=$1", db.schema), &[&fresh.run_id])
        .await
        .unwrap();
    assert!(!store.acknowledge_cancel(&db.client, &fresh).await.unwrap());
    assert!(!store.reject_cancel(&db.client, &fresh, "late").await.unwrap());
    assert!(store.claim(&db.client, "other").await.unwrap().is_none());
    let status = store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap();
    assert_eq!(status.state, "FAILED");
    assert_eq!(status.error.as_deref(), Some("WIRE.CANCELLATION_UNCONFIRMED"));
}

#[tokio::test]
async fn redrive_requires_a_retained_grant_object_and_valid_retry_policy() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.enqueue(&db.client, new_run("redrive-invalid", json!([]))).await.unwrap();
    let lease = store.claim(&db.client, "worker").await.unwrap().unwrap();
    assert!(store.fail(&db.client, &lease, "failed").await.unwrap());
    db.client.execute(&format!("UPDATE {}.aip_jobs SET max_attempts=11 WHERE id=$1", db.schema), &[&lease.run_id]).await.unwrap();
    assert!(!store.list(&db.client, Some("FAILED"), None, 10).await.unwrap()[0].redrivable);
    assert!(matches!(store.redrive(&db.client, &run.id, "deployment-a").await, Err(Error::Database(_))));
    db.client
        .execute(&format!("UPDATE {}.aip_jobs SET max_attempts=3,grant_data='[]'::jsonb WHERE id=$1", db.schema), &[&lease.run_id])
        .await
        .unwrap();
    assert!(!store.list(&db.client, Some("FAILED"), None, 10).await.unwrap()[0].redrivable);
    assert_eq!(store.redrive(&db.client, &run.id, "deployment-a").await.unwrap(), Redrive::Expired);
    db.client
        .execute(
            &format!(
                "UPDATE {}.aip_jobs SET grant_data='{{}}'::jsonb,result_expires_at=clock_timestamp()-interval '1 second' WHERE id=$1",
                db.schema
            ),
            &[&lease.run_id],
        )
        .await
        .unwrap();
    assert!(store.expire_payloads(&db.client).await.unwrap().contains(&lease.run_id));
    assert!(store.expire_payloads(&db.client).await.unwrap().is_empty());
}

#[tokio::test]
async fn incompatible_job_metadata_is_not_a_success_or_worker_lease() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.enqueue(&db.client, new_run("corrupt", json!({"x":1}))).await.unwrap();
    db.client.batch_execute(&format!("ALTER TABLE {}.aip_jobs ALTER COLUMN error TYPE bigint USING NULL::bigint", db.schema)).await.unwrap();
    assert!(matches!(store.status(&db.client, &run.id, OWNER).await, Err(Error::Database(_))));
    assert!(matches!(store.list(&db.client, None, None, 10).await, Err(Error::Database(_))));
    assert_eq!(store.status(&db.client, &run.id, "other-owner").await.unwrap(), None);
    db.client.batch_execute(&format!("ALTER TABLE {0}.aip_jobs ALTER COLUMN error TYPE text USING error::text; ALTER TABLE {0}.aip_jobs DROP CONSTRAINT aip_jobs_actor_id_check; ALTER TABLE {0}.aip_jobs ALTER COLUMN actor_id TYPE text USING actor_id::text", db.schema)).await.unwrap();
    assert!(matches!(store.claim(&db.client, "worker").await, Err(Error::Database(_))));
}

#[tokio::test]
async fn postgres_incompatible_job_input_and_output_are_deterministic_refusals() {
    let db = Db::new().await;
    let store = db.store();
    for input in [json!({"nested":["a\0b"]}), json!({"nested":{"bad\0key":1}})] {
        assert_eq!(store.enqueue(&db.client, new_run("same-key", input)).await, Err(Error::InvalidRun));
    }
    let mut invalid_grant = new_run("same-key", json!({}));
    invalid_grant.grant = json!({"scope":"bad\0grant"});
    assert_eq!(store.enqueue(&db.client, invalid_grant).await, Err(Error::InvalidRun));
    let run = store.enqueue(&db.client, new_run("same-key", json!({"literal":"\\u0000"}))).await.unwrap();
    assert_eq!(store.claim(&db.client, "worker\0bad").await, Err(Error::InvalidRun));
    let lease = store.claim(&db.client, "worker-a").await.unwrap().unwrap();
    assert_eq!(store.finish(&db.client, &lease, json!({"result":"bad\0value"})).await, Err(Error::InvalidRun));
    assert!(store.check_lease(&db.client, &lease).await.unwrap());
    assert_eq!(store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap().attempt, 1);
    assert!(store.fail(&db.client, &lease, "WIRE.OUTPUT_INVALID").await.unwrap());
    assert!(store.claim(&db.client, "worker-b").await.unwrap().is_none());
    let terminal = store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap();
    assert_eq!(terminal.state, "FAILED");
    assert_eq!(terminal.error.as_deref(), Some("WIRE.OUTPUT_INVALID"));
    assert_eq!(terminal.attempt, 1);
}

#[tokio::test]
async fn observed_job_chain_reconstruction_blocks_failed_or_cancelled_dependencies_and_reuses_step_keys() {
    use aip_execution::workflow_plan::{Error as PlanError, Plan, State, Step};
    use std::collections::BTreeMap;

    async fn reconnect() -> Client {
        let (client, connection) = tokio_postgres::connect(DB, NoTls).await.unwrap();
        tokio::spawn(async move {
            let _ = connection.await;
        });
        client
    }

    fn graph() -> Plan {
        Plan::new(
            &[
                Step { id: "root".into(), after: vec![] },
                Step { id: "middle".into(), after: vec!["root".into()] },
                Step { id: "leaf".into(), after: vec!["middle".into()] },
            ],
            1,
        )
        .unwrap()
    }

    // Fixture observation mapping, not a new persisted workflow state or adapter.
    // A running cancellation request is unresolved until the worker acknowledges.
    fn observed(run: &aip_execution::Run) -> State {
        match run.state.as_str() {
            "RUNNING" => State::Running,
            "CANCEL_REQUESTED" => State::Unknown,
            "SUCCEEDED" => State::Succeeded,
            "FAILED" => State::Failed,
            "CANCELLED" => State::Cancelled,
            state => panic!("fixture expected claimed or terminal run, got {state}"),
        }
    }

    for outcome in ["success", "failure", "cancel"] {
        let db = Db::new().await;
        let store = db.store();
        let plan = graph();
        let mut snapshot = BTreeMap::from([("root".into(), State::Pending), ("middle".into(), State::Pending), ("leaf".into(), State::Pending)]);
        assert_eq!(plan.decide(&snapshot).unwrap().ready, ["root"]);
        assert_eq!(plan.validate_batch(&snapshot, &["middle"]), Err(PlanError::InvalidState));
        let caller = reconnect().await;
        // The fixture caller explicitly chooses when to enqueue through the normal
        // JobStore. No dependency rows, automatic dispatcher or claim fence added.
        let root = store.enqueue(&caller, new_run("chain-root", json!({"value":1}))).await.unwrap();
        let root_lease = store.claim(&caller, "root-fixture").await.unwrap().unwrap();
        snapshot.insert("root".into(), observed(&store.status(&caller, &root.id, OWNER).await.unwrap().unwrap()));
        assert_eq!(plan.validate_batch(&snapshot, &["root"]), Err(PlanError::InvalidState));
        assert_eq!(plan.validate_batch(&snapshot, &["middle"]), Err(PlanError::InvalidState));
        assert!(store.finish(&caller, &root_lease, json!({"value":2})).await.unwrap());
        drop(caller);

        // A fresh connection and freshly built Plan observe the actual persisted
        // result. This is caller reconstruction, not actual DAG persistence.
        let caller = reconnect().await;
        let plan = graph();
        snapshot.insert("root".into(), observed(&store.status(&caller, &root.id, OWNER).await.unwrap().unwrap()));
        assert_eq!(plan.decide(&snapshot).unwrap().ready, ["middle"]);
        assert_eq!(plan.validate_batch(&snapshot, &["root"]), Err(PlanError::InvalidState));
        assert_eq!(plan.validate_batch(&snapshot, &["middle", "middle"]), Err(PlanError::InvalidState));
        assert_eq!(plan.validate_batch(&snapshot, &["leaf"]), Err(PlanError::InvalidState));
        assert_eq!(store.enqueue(&caller, new_run("chain-root", json!({"value":1}))).await.unwrap().id, root.id);
        assert_eq!(store.enqueue(&caller, new_run("chain-root", json!({"value":99}))).await.unwrap_err(), Error::IdempotencyConflict);
        let root_value = store.result(&caller, &root.id, OWNER).await.unwrap().unwrap().output["value"].as_i64().unwrap();
        assert_eq!(root_value, 2);
        let middle_run = new_run("chain-middle", json!({"value":root_value}));
        let middle = store.enqueue(&caller, middle_run.clone()).await.unwrap();
        let middle_lease = store.claim(&caller, "middle-fixture").await.unwrap().unwrap();
        assert_eq!(middle_lease.input, json!({"value":2}));
        assert_eq!(store.enqueue(&caller, middle_run).await.unwrap().id, middle.id);
        snapshot.insert("middle".into(), observed(&store.status(&caller, &middle.id, OWNER).await.unwrap().unwrap()));
        assert_eq!(plan.validate_batch(&snapshot, &["leaf"]), Err(PlanError::InvalidState));
        match outcome {
            "success" => assert!(store.finish(&caller, &middle_lease, json!({"value":3})).await.unwrap()),
            "failure" => assert!(store.fail(&caller, &middle_lease, "WIRE.EXTENSION_ERROR").await.unwrap()),
            "cancel" => {
                let cancel = store.cancel(&caller, &middle.id, OWNER).await.unwrap().unwrap();
                assert_eq!(cancel.state, "CANCEL_REQUESTED");
                snapshot.insert("middle".into(), observed(&cancel));
                let progress = plan.inspect(&snapshot).unwrap();
                assert_eq!(progress.unknown, ["middle"]);
                assert_eq!(progress.waiting_on_unknown, ["leaf"]);
                assert!(!progress.quiescent);
                assert_eq!(plan.validate_batch(&snapshot, &["leaf"]), Err(PlanError::InvalidState));
                assert!(store.acknowledge_cancel(&caller, &middle_lease).await.unwrap());
            }
            _ => unreachable!(),
        }
        drop(caller);

        let caller = reconnect().await;
        let plan = graph();
        snapshot.insert("root".into(), observed(&store.status(&caller, &root.id, OWNER).await.unwrap().unwrap()));
        snapshot.insert("middle".into(), observed(&store.status(&caller, &middle.id, OWNER).await.unwrap().unwrap()));
        if outcome == "success" {
            assert_eq!(plan.decide(&snapshot).unwrap().ready, ["leaf"]);
            assert!(plan.validate_batch(&snapshot, &["leaf"]).is_ok());
            let middle_value = store.result(&caller, &middle.id, OWNER).await.unwrap().unwrap().output["value"].as_i64().unwrap();
            assert_eq!(middle_value, 3);
            let leaf_run = new_run("chain-leaf", json!({"value":middle_value}));
            let leaf = store.enqueue(&caller, leaf_run.clone()).await.unwrap();
            assert_eq!(store.enqueue(&caller, leaf_run).await.unwrap().id, leaf.id);
            assert_eq!(store.enqueue(&caller, new_run("chain-leaf", json!({"value":99}))).await.unwrap_err(), Error::IdempotencyConflict);
            let lease = store.claim(&caller, "leaf-fixture").await.unwrap().unwrap();
            assert_eq!(lease.input, json!({"value":3}));
            assert!(store.finish(&caller, &lease, json!({"value":4})).await.unwrap());
            snapshot.insert("leaf".into(), observed(&store.status(&caller, &leaf.id, OWNER).await.unwrap().unwrap()));
            assert!(plan.inspect(&snapshot).unwrap().all_succeeded);
            assert_eq!(store.result(&caller, &leaf.id, OWNER).await.unwrap().unwrap().output, json!({"value":4}));
        } else {
            assert!(store.result(&caller, &middle.id, OWNER).await.unwrap().is_none());
            let progress = plan.inspect(&snapshot).unwrap();
            assert_eq!(progress.decision.blocked, ["leaf"]);
            assert!(progress.decision.ready.is_empty() && progress.quiescent && !progress.all_succeeded);
            assert_eq!(plan.validate_batch(&snapshot, &["leaf"]), Err(PlanError::InvalidState));
        }
        assert!(store.claim(&caller, "empty-fixture").await.unwrap().is_none());
        let count: i64 = caller.query_one(&format!("SELECT count(*) FROM {}.aip_jobs", db.schema), &[]).await.unwrap().get(0);
        assert_eq!(count, if outcome == "success" { 3 } else { 2 });
    }
}

/// EXEC-08 residual: the business reason of `ctx.reject` is part of a failed run's status, bounded again on read, hidden once the result
/// window ends, removed by payload expiry and redrive. Nothing else a worker said can reach the status.
#[tokio::test]
async fn a_business_rejection_is_readable_by_its_owner_only_and_only_for_its_run() {
    let db = Db::new().await;
    let store = db.store();
    let jobs = format!("{}.aip_jobs", db.schema);
    let reason = aip_execution::Rejection { app_code: "NOT_ALLOWED".into(), message: "business rule refused".into() };

    let rejected = store.enqueue(&db.client, new_run("rejected", json!({"x":1}))).await.unwrap();
    let lease = store.claim(&db.client, "worker").await.unwrap().unwrap();
    assert!(store.fail_rejected(&db.client, &lease, "WIRE.EXTENSION_REJECTED", &reason).await.unwrap());
    let status = store.status(&db.client, &rejected.id, OWNER).await.unwrap().unwrap();
    assert_eq!((status.state.as_str(), status.error.as_deref()), ("FAILED", Some("WIRE.EXTENSION_REJECTED")));
    assert_eq!(status.rejection, Some(reason.clone()));
    assert_eq!(serde_json::to_value(&status).unwrap()["rejection"], json!({"appCode":"NOT_ALLOWED","message":"business rule refused"}));
    assert!(store.status(&db.client, &rejected.id, "https://issuer.example|other").await.unwrap().is_none());
    assert!(!store.fail_rejected(&db.client, &lease, "WIRE.EXTENSION_REJECTED", &reason).await.unwrap(), "a settled lease cannot write again");

    // Another failure carries no reason, even if a column was filled by hand; a damaged value is dropped, not passed on.
    let other = store.enqueue(&db.client, new_run("other", json!({"x":2}))).await.unwrap();
    let lease = store.claim(&db.client, "worker").await.unwrap().unwrap();
    assert!(store.fail(&db.client, &lease, "WIRE.EXTENSION_ERROR").await.unwrap());
    db.client
        .execute(&format!("UPDATE {jobs} SET reject_code='NOT_ALLOWED',reject_message='worker text' WHERE id=$1::text::uuid"), &[&other.id])
        .await
        .unwrap();
    assert_eq!(store.status(&db.client, &other.id, OWNER).await.unwrap().unwrap().rejection, None);
    db.client
        .execute(&format!("UPDATE {jobs} SET reject_code='lower case',reject_message=E'a\\x07' WHERE id=$1::text::uuid"), &[&rejected.id])
        .await
        .unwrap();
    assert_eq!(store.status(&db.client, &rejected.id, OWNER).await.unwrap().unwrap().rejection, None);
    db.client
        .execute(
            &format!("UPDATE {jobs} SET reject_code='NOT_ALLOWED',reject_message='business rule refused' WHERE id=$1::text::uuid"),
            &[&rejected.id],
        )
        .await
        .unwrap();

    // The result window ends: hidden at once, then removed by payload expiry.
    db.client
        .execute(&format!("UPDATE {jobs} SET result_expires_at=clock_timestamp()-interval '1 second' WHERE id=$1::text::uuid"), &[&rejected.id])
        .await
        .unwrap();
    assert_eq!(store.status(&db.client, &rejected.id, OWNER).await.unwrap().unwrap().rejection, None);
    assert!(store.expire_payloads(&db.client).await.unwrap().iter().any(|id| id.to_string() == rejected.id));
    let left: Option<String> =
        db.client.query_one(&format!("SELECT reject_message FROM {jobs} WHERE id=$1::text::uuid"), &[&rejected.id]).await.unwrap().get(0);
    assert_eq!(left, None);

    // An operator redrive starts the run over without the old reason.
    let again = store.enqueue(&db.client, new_run("redriven", json!({"x":3}))).await.unwrap();
    let lease = store.claim(&db.client, "worker").await.unwrap().unwrap();
    assert!(store.fail_rejected(&db.client, &lease, "WIRE.EXTENSION_REJECTED", &reason).await.unwrap());
    assert_eq!(store.redrive(&db.client, &again.id, "deployment-a").await.unwrap(), Redrive::Queued);
    let code: Option<String> =
        db.client.query_one(&format!("SELECT reject_code FROM {jobs} WHERE id=$1::text::uuid"), &[&again.id]).await.unwrap().get(0);
    assert_eq!(code, None);
    assert_eq!(store.status(&db.client, &again.id, OWNER).await.unwrap().unwrap().rejection, None);
}

#[tokio::test]
async fn operator_settlement_uses_portable_documents_and_atomic_ledger_receipts() {
    use aip_execution::{application_schema, effect_settlement as settlement};
    let mut db = Db::new().await;
    let store = db.store();
    let schema = db.schema.clone();
    let effects = application_schema::ddl(&schema, application_schema::Features { jobs: true, ..Default::default() })
        .unwrap()
        .into_iter()
        .find(|sql| sql.starts_with(&format!("CREATE TABLE {schema}.aip_effects ")))
        .unwrap();
    db.client.batch_execute(&effects).await.unwrap();
    db.client.batch_execute(&settlement::ddl(&schema)).await.unwrap();
    let run = store.enqueue(&db.client, new_run("settlement", json!({}))).await.unwrap();
    let lease = store.claim(&db.client, "worker").await.unwrap().unwrap();
    assert!(store.fail(&db.client, &lease, "WIRE.DELIVERY_FAILED").await.unwrap());
    let id = run.id.to_string();
    let key = "http.provider:fixture";
    db.client
        .execute(
            &format!("INSERT INTO {schema}.aip_effects(run_id,effect_key,request_digest,state) VALUES($1::text::uuid,$2,'fixture-digest','UNKNOWN')"),
            &[&id, &key],
        )
        .await
        .unwrap();

    let mut request = settlement::Settlement {
        run_id: &id,
        effect_key: key,
        outcome: settlement::Outcome::Applied,
        operator: "fixture-operator",
        reason: "provider fixture confirmed",
        status: Some(200),
        body: Some(json!({"text":"bad\0value"})),
        evidence: None,
    };
    let tx = db.client.transaction().await.unwrap();
    assert_eq!(settlement::settle(&tx, &schema, &schema, &request).await, Err(settlement::SettleError::Invalid("body")));
    // Deterministic admission refusal leaves the transaction usable and no audit row behind.
    let count: i64 = tx.query_one(&format!("SELECT count(*) FROM {schema}.aip_effect_settlements"), &[]).await.unwrap().get(0);
    assert_eq!(count, 0);
    tx.commit().await.unwrap();

    request.body = Some(json!({"value":null,"text":"정상"}));
    request.evidence = Some(json!({"status":200}));
    let tx = db.client.transaction().await.unwrap();
    let first = settlement::settle(&tx, &schema, &schema, &request).await.unwrap();
    assert_eq!(first.prior_state, "UNKNOWN");
    tx.commit().await.unwrap();
    let row = db
        .client
        .query_one(&format!("SELECT state,result FROM {schema}.aip_effects WHERE run_id=$1::text::uuid AND effect_key=$2"), &[&id, &key])
        .await
        .unwrap();
    assert_eq!(row.get::<_, String>(0), "SUCCEEDED");
    assert_eq!(row.get::<_, serde_json::Value>(1), settlement::applied_receipt(200, request.body.clone().unwrap()));
    let ledger = settlement::history(&db.client, &schema, Some(&id), 10).await.unwrap();
    assert_eq!(ledger.len(), 1);
    assert_eq!(ledger[0]["receipt"], row.get::<_, serde_json::Value>(1));
    assert_eq!(ledger[0]["evidence"], request.evidence.clone().unwrap());

    let tx = db.client.transaction().await.unwrap();
    assert_eq!(settlement::settle(&tx, &schema, &schema, &request).await, Err(settlement::SettleError::EffectNotUnresolved));
    tx.rollback().await.unwrap();
    assert_eq!(settlement::history(&db.client, &schema, Some(&id), 10).await.unwrap().len(), 1);
}

#[tokio::test]
async fn postgres_job_snapshot_conflict_requires_fresh_transaction() {
    let mut db = Db::new().await;
    let store = db.store();
    let schema = db.schema.clone();
    let (other, connection) = tokio_postgres::connect(DB, NoTls).await.unwrap();
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let request = new_run("snapshot-replay", json!({"value":1}));
    let old = db.client.build_transaction().isolation_level(tokio_postgres::IsolationLevel::RepeatableRead).start().await.unwrap();
    assert_eq!(old.query_one(&format!("SELECT count(*) FROM {schema}.aip_jobs"), &[]).await.unwrap().get::<_, i64>(0), 0);
    let committed = store.enqueue(&other, request.clone()).await.unwrap();
    assert_eq!(store.enqueue(&old, request.clone()).await, Err(Error::SnapshotConflict));
    old.rollback().await.unwrap();
    let fresh = db.client.transaction().await.unwrap();
    let mut changed = request.clone();
    changed.actor += 1;
    assert_eq!(store.enqueue(&fresh, changed).await, Err(Error::IdempotencyConflict));
    let replay = store.enqueue(&fresh, request).await.unwrap();
    assert_eq!(replay.id, committed.id);
    assert!(replay.replayed);
    fresh.commit().await.unwrap();
    assert_eq!(other.query_one(&format!("SELECT count(*) FROM {schema}.aip_jobs"), &[]).await.unwrap().get::<_, i64>(0), 1);
}
