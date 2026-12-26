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

async fn order(harness: &Harness, names: &[&str]) -> Vec<String> {
    for _ in 0..600 {
        let events = harness.events().await;
        let mut seen: Vec<String> = events.iter().filter_map(|e| e["run"].as_str().map(str::to_string)).collect();
        seen.dedup();
        if names.iter().all(|name| seen.iter().any(|s| s == name)) {
            return seen;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("not all of {names:?} ran: {:?}", harness.events().await);
}

/// Two slots are held by the owner's slow jobs. Four more owner jobs queue up, then one job of another principal arrives last.
/// The freed slot goes to the principal that holds none, not to the oldest queued job.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_principal_with_a_deep_backlog_does_not_starve_another_principal() {
    let _lock = SCHEMA_LOCK.lock().await;
    let harness = Harness::new().await;
    let server = harness.start(WorkerLang::Node, url(), Infrastructure::default()).await;
    for blocker in ["slowest1", "slowest2"] {
        harness.enqueue(&server, "wfNormal", json!({"url":blocker}), blocker).await;
    }
    tokio::time::sleep(Duration::from_millis(600)).await;
    for n in 1..=4 {
        harness.enqueue(&server, "wfNormal", json!({"url":format!("n{n}")}), &format!("n{n}")).await;
    }
    harness.enqueue_as(&server, "other", "wfNormal", json!({"url":"theirs"}), "theirs").await;
    let seen = order(&harness, &["n1", "theirs"]).await;
    let position = |name: &str| seen.iter().position(|s| s == name).unwrap();
    assert!(position("theirs") < position("n1"), "the other principal runs before the owner's older backlog: {seen:?}");
    server.shutdown().await.unwrap();
    harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
}

/// `priority high` on wfFetch: queued behind four normal jobs of the same owner, it still starts first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_declared_high_priority_job_overtakes_older_normal_ones() {
    let _lock = SCHEMA_LOCK.lock().await;
    let harness = Harness::new().await;
    let server = harness.start(WorkerLang::Node, url(), Infrastructure::default()).await;
    for blocker in ["slowest1", "slowest2"] {
        harness.enqueue(&server, "wfNormal", json!({"url":blocker}), blocker).await;
    }
    tokio::time::sleep(Duration::from_millis(600)).await;
    for n in 1..=3 {
        harness.enqueue(&server, "wfNormal", json!({"url":format!("n{n}")}), &format!("n{n}")).await;
    }
    harness.enqueue(&server, "wfFetch", json!({"url":"urgent","tag":"t"}), "urgent").await;
    let seen = order(&harness, &["n1", "urgent"]).await;
    let position = |name: &str| seen.iter().position(|s| s == name).unwrap();
    assert!(position("urgent") < position("n1"), "{seen:?}");
    // Within one level the owner's own jobs keep arrival order.
    let seen = order(&harness, &["n1", "n2", "n3"]).await;
    let position = |name: &str| seen.iter().position(|s| s == name).unwrap();
    assert!(position("n1") < position("n2") && position("n2") < position("n3"), "{seen:?}");
    server.shutdown().await.unwrap();
    harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
}
