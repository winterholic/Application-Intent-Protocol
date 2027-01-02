//! JOB-02 regression net on a real PostgreSQL, store level, no Worker: attempt counting against the configured maximum, the
//! exponential backoff curve (asserted as exact bounds taken from the database clock, never as wall-clock sleeps), the wait an
//! extension may choose, the run budget, crash recovery, the FAILED listing and the same-run redrive, and the guarantee that
//! none of this bookkeeping ever resolves or drops an effect whose outcome is unknown.
//!
//! What this file does NOT prove: which failure code the transport maps to "retry" and which to "fail" (`durable.rs`
//! `retryable`), because that decision is made after a Worker ran. Those paths are exercised by
//! `spikes/spike-v6-transport/tests/job_retry.rs` and `crates/aip-service/tests/job_effects_cli.rs`, which need a Worker.
use aip_execution::{Error, NewRun, Redrive, Store, application_schema, ddl};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_postgres::{Client, NoTls};

const DB: &str = aip_test_support::test_database_url!();
const OWNER: &str = "https://issuer.example|subject-1";
const DEPLOYMENT: &str = "deployment-a";
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Db {
    client: Client,
    schema: String,
}

impl Db {
    async fn new() -> Self {
        let schema = format!("aip_retrymx_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let (client, connection) = tokio_postgres::connect(DB, NoTls).await.expect("connect to local test PostgreSQL");
        tokio::spawn(async move {
            let _ = connection.await;
        });
        client.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        client.batch_execute(&ddl(&schema).unwrap()).await.unwrap();
        // The effect journal is a sibling application table; the bookkeeping under test must leave its rows alone.
        let effects = application_schema::ddl(&schema, application_schema::Features { jobs: true, ..Default::default() })
            .unwrap()
            .into_iter()
            .find(|sql| sql.starts_with(&format!("CREATE TABLE {schema}.aip_effects ")))
            .unwrap();
        client.batch_execute(&effects).await.unwrap();
        Self { client, schema }
    }

    fn store(&self) -> Store {
        Store::new(&self.schema).unwrap()
    }

    /// Database clock in microseconds, so that bounds are exact and independent of how slow the test host is.
    async fn now_us(&self) -> i64 {
        self.client.query_one("SELECT (extract(epoch FROM clock_timestamp())*1000000)::bigint", &[]).await.unwrap().get(0)
    }

    async fn column_us(&self, id: &str, column: &str) -> i64 {
        self.client
            .query_one(
                &format!("SELECT (extract(epoch FROM {column})*1000000)::bigint FROM {}.aip_jobs WHERE id=$1::text::uuid", self.schema),
                &[&id],
            )
            .await
            .unwrap()
            .get(0)
    }

    async fn make_due(&self, id: &str) {
        self.client
            .execute(
                &format!(
                    "UPDATE {}.aip_jobs SET next_run_at=clock_timestamp()-interval '1 second' WHERE id=$1::text::uuid AND state='QUEUED'",
                    self.schema
                ),
                &[&id],
            )
            .await
            .unwrap();
    }

    async fn expire_lease(&self, id: &str) {
        self.client
            .execute(
                &format!("UPDATE {}.aip_jobs SET lease_until=clock_timestamp()-interval '1 second' WHERE id=$1::text::uuid", self.schema),
                &[&id],
            )
            .await
            .unwrap();
    }

    async fn effect(&self, id: &str, key: &str, state: &str, result: Option<Value>) {
        self.client
            .execute(
                &format!(
                    "INSERT INTO {}.aip_effects(run_id,effect_key,request_digest,state,result) VALUES($1::text::uuid,$2,'digest-1',$3,$4)",
                    self.schema
                ),
                &[&id, &key, &state, &result],
            )
            .await
            .unwrap();
    }

    async fn effects(&self, id: &str) -> Vec<(String, String, Option<Value>, String)> {
        self.client
            .query(
                &format!(
                    "SELECT effect_key,state,result,request_digest FROM {}.aip_effects WHERE run_id=$1::text::uuid ORDER BY effect_key",
                    self.schema
                ),
                &[&id],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| (row.get(0), row.get(1), row.get(2), row.get(3)))
            .collect()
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

fn new_run(key: &str, max_attempts: i32) -> NewRun {
    NewRun {
        owner: OWNER.into(),
        actor: 17,
        grant: json!({"scope":"operation:normalize"}),
        operation: "normalize".into(),
        contract: "contract-a".into(),
        deployment: DEPLOYMENT.into(),
        implementation: "sha256:impl-a".into(),
        input: json!({"secret":"payload"}),
        key: key.into(),
        timeout_ms: 30_000,
        max_attempts,
        ttl_ms: 86_400_000,
        delay_ms: 0,
        trace_id: None,
    }
}

/// The documented curve (`product/MANAGED-EXECUTION.md` "재시도 정책"): one second, doubling, at most thirty seconds.
fn documented_wait_ms(attempt: i32) -> i64 {
    (1000_i64 << (attempt - 1)).min(30_000)
}

#[tokio::test]
async fn the_attempt_limit_is_one_to_ten_and_a_run_fails_on_exactly_its_last_attempt_with_the_last_code() {
    let db = Db::new().await;
    let store = db.store();
    for refused in [0, 11, -1, i32::MAX] {
        assert_eq!(
            store.enqueue(&db.client, new_run(&format!("bad-{refused}"), refused)).await.unwrap_err(),
            Error::InvalidRun,
            "max_attempts {refused}"
        );
    }
    for max in [1, 2, 3, 10] {
        let run = store.enqueue(&db.client, new_run(&format!("max-{max}"), max)).await.unwrap();
        let mut previous_epoch = 0;
        for attempt in 1..=max {
            db.make_due(&run.id).await;
            let lease =
                store.claim(&db.client, "worker-a").await.unwrap().unwrap_or_else(|| panic!("max {max}: attempt {attempt} must be claimable"));
            assert_eq!(lease.run_id.to_string(), run.id);
            assert_eq!(lease.attempt, attempt, "max {max}: attempts are counted at claim, from one");
            assert!(lease.epoch > previous_epoch, "every claim fences the earlier lease");
            previous_epoch = lease.epoch;
            let code = ["WIRE.WORKER_FAILED", "WIRE.DB_UNAVAILABLE", "WIRE.RETRY_LATER"][attempt as usize % 3];
            let state = store.retry_after_state(&db.client, &lease, code, None).await.unwrap();
            let status = store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap();
            assert_eq!(status.attempt, attempt);
            assert_eq!(status.error.as_deref(), Some(code), "the reason of the latest attempt is kept while the run waits");
            if attempt < max {
                assert_eq!((state, status.state.as_str()), (Some("QUEUED"), "QUEUED"), "max {max}, attempt {attempt}");
            } else {
                assert_eq!((state, status.state.as_str()), (Some("FAILED"), "FAILED"), "max {max}: the last attempt ends the run");
                // A stale lease cannot retry, finish or fail the run after the decision.
                assert_eq!(store.retry_after_state(&db.client, &lease, code, None).await.unwrap(), None);
                assert!(!store.finish(&db.client, &lease, json!({})).await.unwrap());
                assert!(!store.fail(&db.client, &lease, "WIRE.JOB_FAILED").await.unwrap());
            }
        }
        db.make_due(&run.id).await;
        assert!(store.claim(&db.client, "worker-a").await.unwrap().is_none(), "max {max}: a FAILED run is never claimed again");
        let status = store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap();
        assert_eq!((status.attempt, status.state.as_str()), (max, "FAILED"));
    }
}

#[tokio::test]
async fn the_default_wait_doubles_from_one_second_and_stops_at_thirty_seconds() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.enqueue(&db.client, new_run("curve", 10)).await.unwrap();
    let deadline = db.column_us(&run.id, "run_deadline").await;
    for attempt in 1..=9 {
        db.make_due(&run.id).await;
        let lease = store.claim(&db.client, "w").await.unwrap().unwrap();
        assert_eq!(lease.attempt, attempt);
        let before = db.now_us().await;
        assert_eq!(store.retry_after_state(&db.client, &lease, "WIRE.WORKER_FAILED", None).await.unwrap(), Some("QUEUED"));
        let after = db.now_us().await;
        let next = db.column_us(&run.id, "next_run_at").await;
        let wait = documented_wait_ms(attempt) * 1000;
        assert!(
            before + wait <= next && next <= after + wait,
            "attempt {attempt}: next_run_at must be exactly {wait}us after the decision ({before}..{after} -> {next})"
        );
        assert_eq!(db.column_us(&run.id, "run_deadline").await, deadline, "the default curve is already inside the admitted budget");
        if wait >= 30_000_000 {
            // Thirty seconds is far beyond any scheduling delay of this test: the run must not be claimable yet.
            assert!(store.claim(&db.client, "w").await.unwrap().is_none(), "attempt {attempt}: a retry is not claimable before its wait");
        }
    }
}

#[tokio::test]
async fn an_extension_chosen_wait_replaces_the_default_for_that_decision_only() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.enqueue(&db.client, new_run("later", 10)).await.unwrap();
    let base_deadline = db.column_us(&run.id, "run_deadline").await;
    let decide = |attempt: i32, after: Option<i64>| {
        let (store, db, id) = (&store, &db, run.id.clone());
        async move {
            db.make_due(&id).await;
            let lease = store.claim(&db.client, "w").await.unwrap().unwrap();
            assert_eq!(lease.attempt, attempt);
            let before = db.now_us().await;
            assert_eq!(store.retry_after_state(&db.client, &lease, "WIRE.RETRY_LATER", after).await.unwrap(), Some("QUEUED"));
            let after_us = db.now_us().await;
            (before, after_us, db.column_us(&id, "next_run_at").await, db.column_us(&id, "run_deadline").await)
        }
    };
    let within = |(before, after, next, _): (i64, i64, i64, i64), wait_ms: i64| before + wait_ms * 1000 <= next && next <= after + wait_ms * 1000;

    // Attempt 1, ask for 7 s: replaces the 1 s default, and the run budget grows by exactly the excess (7 s - 1 s).
    let first = decide(1, Some(7_000)).await;
    assert!(within(first, 7_000), "{first:?}");
    assert_eq!(first.3, base_deadline + 6_000_000, "the run deadline is extended by what the wait adds over the default");

    // Attempt 2 without a request goes back to the curve at attempt 2 (2 s), not on from the 7 s.
    let second = decide(2, None).await;
    assert!(within(second, 2_000), "{second:?}");
    assert_eq!(second.3, first.3);

    // Attempt 5, ask for less than the default (16 s): the request wins, raised to the one second floor, and nothing is extended.
    let third = decide(3, None).await;
    assert!(within(third, 4_000), "{third:?}");
    let fourth = decide(4, None).await;
    assert!(within(fourth, 8_000), "{fourth:?}");
    let fifth = decide(5, Some(200)).await;
    assert!(within(fifth, 1_000), "a request below one second is raised to one second: {fifth:?}");
    assert_eq!(fifth.3, fourth.3, "a wait shorter than the default never extends the run budget");

    // Attempt 6 (default 30 s), ask for an hour: cut to one hour, budget grows by 3600 s - 30 s.
    let sixth = decide(6, Some(i64::MAX)).await;
    assert!(within(sixth, 3_600_000), "{sixth:?}");
    assert_eq!(sixth.3, fifth.3 + (3_600_000 - 30_000) * 1000);

    // At store level a negative request is raised to the one second floor like any value under one second (the transport layer
    // decides earlier whether a non-integer or negative `afterMs` is passed on at all).
    let seventh = decide(7, Some(-5)).await;
    assert!(within(seventh, 1_000), "{seventh:?}");
}

#[tokio::test]
async fn the_admitted_run_budget_covers_every_attempt_timeout_plus_the_whole_backoff_curve() {
    let db = Db::new().await;
    let store = db.store();
    for max in 1..=10 {
        let mut request = new_run(&format!("budget-{max}"), max);
        request.timeout_ms = 20_000;
        request.delay_ms = 3_000;
        let before = db.now_us().await;
        let run = store.enqueue(&db.client, request).await.unwrap();
        let after = db.now_us().await;
        let waits: i64 = (1..max).map(documented_wait_ms).sum();
        let expected = 3_000 + i64::from(max) * 20_000 + waits;
        let deadline = db.column_us(&run.id, "run_deadline").await;
        assert!(before + expected * 1000 <= deadline && deadline <= after + expected * 1000, "max {max}: budget must be {expected}ms");
    }
}

#[tokio::test]
async fn an_expired_lease_is_a_crash_that_consumes_an_attempt_and_the_last_one_ends_the_run() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.enqueue(&db.client, new_run("crash", 3)).await.unwrap();
    let mut leases = vec![];
    for attempt in 1..=3 {
        let lease = store.claim(&db.client, &format!("worker-{attempt}")).await.unwrap().unwrap_or_else(|| panic!("attempt {attempt}"));
        assert_eq!((lease.attempt, lease.reclaimed), (attempt, attempt > 1), "a takeover of an expired lease is marked as such");
        // The worker of the previous lease is fenced off the moment the next one is granted.
        for earlier in &leases {
            assert!(!store.finish(&db.client, earlier, json!({"late":true})).await.unwrap());
            assert!(!store.retry(&db.client, earlier, "WIRE.WORKER_FAILED").await.unwrap());
        }
        leases.push(lease);
        db.expire_lease(&run.id).await;
    }
    assert!(store.claim(&db.client, "worker-4").await.unwrap().is_none(), "no fourth attempt");
    let status = store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap();
    assert_eq!((status.state.as_str(), status.attempt, status.error.as_deref()), ("FAILED", 3, Some("attempts_exhausted")));
    assert!(!store.finish(&db.client, &leases[2], json!({})).await.unwrap(), "the crashed attempt cannot finish after the run was failed");
}

#[tokio::test]
async fn failed_runs_are_listed_without_payloads_and_a_redrive_is_the_same_run_with_a_fresh_attempt_budget() {
    let db = Db::new().await;
    let store = db.store();
    assert!(store.list(&db.client, None, None, 0).await.is_err(), "limit 0 is refused");
    assert!(store.list(&db.client, None, None, 501).await.is_err(), "limit 501 is refused");
    assert!(store.list(&db.client, Some("DONE"), None, 10).await.is_err());
    assert!(store.list(&db.client, None, None, 1).await.is_ok() && store.list(&db.client, None, None, 500).await.is_ok());

    let run = store.enqueue(&db.client, new_run("dead-letter", 2)).await.unwrap();
    let mut other = new_run("other-op", 1);
    other.operation = "other".into();
    let other = store.enqueue(&db.client, other).await.unwrap();
    let mut epochs = vec![];
    for attempt in 1..=2 {
        db.make_due(&run.id).await;
        let lease = store.claim(&db.client, "w").await.unwrap().unwrap();
        assert_eq!(lease.run_id.to_string(), run.id);
        epochs.push(lease.epoch);
        assert_eq!(lease.attempt, attempt);
        store.retry(&db.client, &lease, "WIRE.WORKER_FAILED").await.unwrap();
    }
    let lease = store.claim(&db.client, "w").await.unwrap().unwrap();
    assert_eq!(lease.run_id.to_string(), other.id);
    assert!(store.fail(&db.client, &lease, "WIRE.ACCESS_DENIED").await.unwrap());

    let failed = store.list(&db.client, Some("FAILED"), None, 50).await.unwrap();
    assert_eq!(failed.len(), 2);
    assert!(!serde_json::to_string(&failed).unwrap().contains("payload"), "the operator listing never shows job input");
    let listed = failed.iter().find(|item| item.id == run.id).unwrap();
    assert_eq!((listed.attempt, listed.max_attempts, listed.error.as_deref(), listed.redrivable), (2, 2, Some("WIRE.WORKER_FAILED"), true));
    assert_eq!(store.list(&db.client, Some("FAILED"), Some("other"), 50).await.unwrap().len(), 1);
    assert_eq!(store.list(&db.client, Some("QUEUED"), None, 50).await.unwrap().len(), 0);
    assert_eq!(store.list(&db.client, Some("FAILED"), None, 1).await.unwrap().len(), 1, "limit bounds the page");

    // Redrive: same id, same key, attempts reset, error cleared, epoch keeps growing so the old worker stays fenced.
    assert_eq!(store.redrive(&db.client, &run.id, DEPLOYMENT).await.unwrap(), Redrive::Queued);
    let replay = store.enqueue(&db.client, new_run("dead-letter", 2)).await.unwrap();
    assert_eq!((replay.id.as_str(), replay.replayed), (run.id.as_str(), true), "the idempotency key still names the redriven run");
    let status = store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap();
    assert_eq!((status.state.as_str(), status.attempt, status.error), ("QUEUED", 0, None));
    for attempt in 1..=2 {
        let lease = store.claim(&db.client, "w2").await.unwrap().unwrap();
        assert_eq!((lease.run_id.to_string(), lease.attempt), (run.id.clone(), attempt), "the redriven run gets the whole attempt budget again");
        assert!(lease.epoch > *epochs.last().unwrap());
        epochs.push(lease.epoch);
        store.retry_after_state(&db.client, &lease, "WIRE.WORKER_FAILED", None).await.unwrap();
        db.make_due(&run.id).await;
    }
    assert_eq!(store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap().state, "FAILED");
    assert_eq!(store.redrive(&db.client, &run.id, "another-deployment").await.unwrap(), Redrive::DeploymentChanged);
}

#[tokio::test]
async fn retry_reclaim_failure_and_redrive_bookkeeping_never_resolve_or_drop_an_unknown_effect() {
    let db = Db::new().await;
    let store = db.store();
    let run = store.enqueue(&db.client, new_run("uncertain", 3)).await.unwrap();
    let journal = [
        ("http.crm:unknown", "UNKNOWN", None),
        ("http.crm:pending", "PENDING", None),
        ("http.crm:applied", "SUCCEEDED", Some(json!({"status":200,"body":{"id":"x"},"retryAfterSeconds":null}))),
    ];
    for (key, state, result) in &journal {
        db.effect(&run.id, key, state, result.clone()).await;
    }
    let snapshot = db.effects(&run.id).await;
    assert_eq!(snapshot.len(), 3);

    // Attempt 1 ends in a retry, attempt 2 crashes (lease expiry) and is reclaimed, attempt 3 fails permanently; then an operator redrive.
    let lease = store.claim(&db.client, "w").await.unwrap().unwrap();
    assert_eq!(store.retry_after_state(&db.client, &lease, "WIRE.RETRY_LATER", Some(1_000)).await.unwrap(), Some("QUEUED"));
    assert_eq!(db.effects(&run.id).await, snapshot, "a retry does not touch the journal");
    db.make_due(&run.id).await;
    let lease = store.claim(&db.client, "w").await.unwrap().unwrap();
    db.expire_lease(&run.id).await;
    let lease_after_crash = store.claim(&db.client, "w2").await.unwrap().unwrap();
    assert!(lease_after_crash.reclaimed && lease_after_crash.epoch > lease.epoch);
    assert_eq!(db.effects(&run.id).await, snapshot, "a takeover does not touch the journal");
    assert!(store.fail(&db.client, &lease_after_crash, "WIRE.EFFECT_UNKNOWN").await.unwrap());
    assert_eq!(db.effects(&run.id).await, snapshot, "ending the run does not touch the journal");
    let status = store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap();
    assert_eq!((status.state.as_str(), status.error.as_deref()), ("FAILED", Some("WIRE.EFFECT_UNKNOWN")));

    // The store's own redrive refuses while the journal holds an unresolved outcome, whoever calls it (the operator command checks first
    // as well). The run stays FAILED and the journal is exactly as it was.
    assert_eq!(store.redrive(&db.client, &run.id, DEPLOYMENT).await.unwrap(), Redrive::UnresolvedEffect);
    assert_eq!(db.effects(&run.id).await, snapshot, "a refused redrive does not touch the journal");
    let status = store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap();
    assert_eq!((status.state.as_str(), status.attempt), ("FAILED", 3));
    assert!(store.claim(&db.client, "w3").await.unwrap().is_none(), "a refused redrive queued nothing");

    // Payload expiry collects inputs and results, never a journal row that still says the outcome is unknown.
    db.client
        .execute(
            &format!(
                "UPDATE {}.aip_jobs SET state='FAILED',result_expires_at=clock_timestamp()-interval '1 second' WHERE id=$1::text::uuid",
                db.schema
            ),
            &[&run.id],
        )
        .await
        .unwrap();
    store.expire_payloads(&db.client).await.unwrap();
    assert_eq!(db.effects(&run.id).await, snapshot, "payload expiry does not resolve or drop an unknown effect");
    let input: Value =
        db.client.query_one(&format!("SELECT input FROM {}.aip_jobs WHERE id=$1::text::uuid", db.schema), &[&run.id]).await.unwrap().get(0);
    assert_eq!(input, json!({}), "while the job payload itself is gone");
}

/// The store's redrive guard follows the same journal rules as the operator command (`PG_UNSETTLED_EFFECT`): the same table as
/// `job_unknown_guarantee_cli` asserts through the CLI, here straight on `Store::redrive` so that no other caller can bypass it.
#[tokio::test]
async fn the_store_redrive_refuses_exactly_the_journals_the_operator_command_refuses() {
    let db = Db::new().await;
    let store = db.store();
    let receipt = Some(json!({"status":200,"body":{},"retryAfterSeconds":null}));
    let cases: [(&str, &str, Option<Value>, bool); 10] = [
        ("pending", "PENDING", None, true),
        ("unknown", "UNKNOWN", None, true),
        ("unknown-with-result", "UNKNOWN", Some(json!({"status":200})), true),
        ("applied-no-receipt", "SUCCEEDED", None, true),
        ("failed-no-receipt", "FAILED", None, true),
        ("failed-effect-unknown", "FAILED", Some(json!({"code":"WIRE.EFFECT_UNKNOWN"})), true),
        ("failed-commit-unknown", "FAILED", Some(json!({"code":"WIRE.COMMIT_UNKNOWN"})), true),
        ("applied-receipt", "SUCCEEDED", receipt, false),
        ("failed-not-sent", "FAILED", Some(json!({"code":"WIRE.CIRCUIT_OPEN","retryableHttp":true})), false),
        ("failed-auth-refused", "FAILED", Some(json!({"code":"WIRE.INTEGRATION_AUTH_FAILED"})), false),
    ];
    for (name, state, result, refused) in cases {
        let run = store.enqueue(&db.client, new_run(&format!("guard-{name}"), 1)).await.unwrap();
        db.effect(&run.id, "http.crm:call", state, result).await;
        let lease = store.claim(&db.client, "w").await.unwrap().unwrap();
        assert!(store.fail(&db.client, &lease, "WIRE.WORKER_FAILED").await.unwrap());
        let before = db.effects(&run.id).await;
        let expected = if refused { Redrive::UnresolvedEffect } else { Redrive::Queued };
        assert_eq!(store.redrive(&db.client, &run.id, DEPLOYMENT).await.unwrap(), expected, "{name}");
        assert_eq!(db.effects(&run.id).await, before, "{name}: the journal is never edited");
        let status = store.status(&db.client, &run.id, OWNER).await.unwrap().unwrap();
        assert_eq!(status.state, if refused { "FAILED" } else { "QUEUED" }, "{name}");
        if !refused {
            // Leave the queue empty for the next case.
            let lease = store.claim(&db.client, "w").await.unwrap().unwrap();
            assert!(store.fail(&db.client, &lease, "WIRE.WORKER_FAILED").await.unwrap());
        }
    }
    // A run that was never journalled, and a missing run, behave as before.
    let plain = store.enqueue(&db.client, new_run("guard-plain", 1)).await.unwrap();
    let lease = store.claim(&db.client, "w").await.unwrap().unwrap();
    assert!(store.fail(&db.client, &lease, "WIRE.WORKER_FAILED").await.unwrap());
    assert_eq!(store.redrive(&db.client, &plain.id, DEPLOYMENT).await.unwrap(), Redrive::Queued);
    assert_eq!(store.redrive(&db.client, "00000000-0000-4000-8000-000000000000", DEPLOYMENT).await.unwrap(), Redrive::NotFound);
}
