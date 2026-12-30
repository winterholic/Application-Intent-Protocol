//! JOB-12 at service level: with every worker slot busy, the next claimed job follows declared priority first, then the
//! owner that holds the fewest slots, then age. Real PostgreSQL and Node workers.
mod workflow_support;

use serde_json::json;
use spike_v6_transport::{infrastructure::Infrastructure, server::WorkerLang};
use std::time::Duration;
use workflow_support::{Harness, SCHEMA_LOCK};

fn url() -> String {
    aip_test_support::test_database_url!().into()
}

/// Waits until every named job's body has started (its worker published the `run` event), so a blocker provably holds its slot.
async fn started(harness: &Harness, names: &[&str]) {
    for _ in 0..600 {
        let events = harness.events().await;
        if names.iter().all(|name| events.iter().any(|e| e["run"] == *name)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("not all of {names:?} started: {:?}", harness.events().await);
}

/// The jobs in the order the service claimed them. The claim stamps `attempt_deadline = claim time + timeout_ms` in the same statement
/// that picks the job, so the stamp minus the timeout is the claim's own time. The order of the worker events is not that order:
/// two slots that free together claim in order but start their Node processes in whatever order the host schedules them.
async fn claimed_in_order(harness: &Harness, names: &[&str]) -> Vec<String> {
    let sql = format!(
        "SELECT idempotency_key FROM {}.aip_jobs WHERE attempt>=1 ORDER BY attempt_deadline - timeout_ms * interval '1 millisecond', created_at",
        harness.schema
    );
    for _ in 0..600 {
        let claimed: Vec<String> = harness.db.query(&sql, &[]).await.unwrap().iter().map(|row| row.get(0)).collect();
        if names.iter().all(|name| claimed.iter().any(|c| c == name)) {
            return claimed;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("not all of {names:?} were claimed");
}

/// Two slots are held by the owner's slow jobs. Four more owner jobs queue up, then one job of another principal arrives last.
/// The freed slot goes to the principal that holds none, not to the oldest queued job.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_principal_with_a_deep_backlog_does_not_starve_another_principal() {
    let _lock = SCHEMA_LOCK.lock().await;
    let harness = Harness::new().await;
    let server = harness.start(WorkerLang::Node, url(), Infrastructure::default()).await;
    // The blockers hold their slots for different times (2.5 s and 6 s), so the slots free one after the other and each free slot is
    // one claim. Two slots freeing in the same instant would claim concurrently, and "which was claimed first" would be a race.
    for blocker in ["slow1", "slowest2"] {
        harness.enqueue(&server, "wfNormal", json!({"url":blocker}), blocker).await;
    }
    started(&harness, &["slow1", "slowest2"]).await;
    for n in 1..=4 {
        harness.enqueue(&server, "wfNormal", json!({"url":format!("n{n}")}), &format!("n{n}")).await;
    }
    harness.enqueue_as(&server, "other", "wfNormal", json!({"url":"theirs"}), "theirs").await;
    let seen = claimed_in_order(&harness, &["n1", "theirs"]).await;
    let position = |name: &str| seen.iter().position(|s| s == name).unwrap();
    assert!(position("theirs") < position("n1"), "the other principal is claimed before the owner's older backlog: {seen:?}");
    server.shutdown().await.unwrap();
    harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
}

/// `priority high` on wfFetch: queued behind four normal jobs of the same owner, it still starts first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_declared_high_priority_job_overtakes_older_normal_ones() {
    let _lock = SCHEMA_LOCK.lock().await;
    let harness = Harness::new().await;
    let server = harness.start(WorkerLang::Node, url(), Infrastructure::default()).await;
    for blocker in ["slow1", "slowest2"] {
        harness.enqueue(&server, "wfNormal", json!({"url":blocker}), blocker).await;
    }
    started(&harness, &["slow1", "slowest2"]).await;
    for n in 1..=3 {
        harness.enqueue(&server, "wfNormal", json!({"url":format!("n{n}")}), &format!("n{n}")).await;
    }
    harness.enqueue(&server, "wfFetch", json!({"url":"urgent","tag":"t"}), "urgent").await;
    let seen = claimed_in_order(&harness, &["n1", "urgent"]).await;
    let position = |name: &str| seen.iter().position(|s| s == name).unwrap();
    assert!(position("urgent") < position("n1"), "{seen:?}");
    // Within one level the owner's own jobs keep arrival order.
    let seen = claimed_in_order(&harness, &["n1", "n2", "n3"]).await;
    let position = |name: &str| seen.iter().position(|s| s == name).unwrap();
    assert!(position("n1") < position("n2") && position("n2") < position("n3"), "{seen:?}");
    server.shutdown().await.unwrap();
    harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
}
