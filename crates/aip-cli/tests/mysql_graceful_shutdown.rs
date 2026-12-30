#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! FINAL-06 on MySQL 8.4 through the real `aip service serve` process (the twin of
//! `spike-v6-transport/tests/graceful_shutdown.rs`): SIGTERM drains instead of aborting.
//!  - a running job finishes inside the grace and the process exits 0;
//!  - a job still running when a short grace ends is left RUNNING with its lease, its worker is gone, and a second instance takes it
//!    over after the lease expires without repeating the journaled effect.
//!
//! Run with `-- --ignored --test-threads=1` against a run-owned MySQL 8.4 (`AIP_TEST_MYSQL_URL`).
mod mysql_worker_harness;

use mysql_worker_harness::{Harness, Spec};
use serde_json::json;
use std::{process::Command, time::Duration};

const APP: &str = r#"
resource Member { fields { id: Id } }
actor Member
operation job hold { input { n: Int; holdMs: Int } output { n: Int } allow actor != null access events.notifications effect managed deadline 60s implementation "stop.hold" }
operation job count { input { text: Text(1..1000) } output { length: Int } allow actor != null effect none deadline 10s implementation "stop.count" }
"#;
// The effect key is journaled: it must publish once however many attempts the run takes. Only attempt 1 holds.
const WORKER: &str = r#"
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
export function count(input) { return {length:[...input.text].length}; }
export async function hold(input, ctx) {
  await ctx.events.publish("notifications", `hold-effect-${input.n}`, {effect: input.n});
  if (ctx.job.attempt === 1) await sleep(input.holdMs);
  return {n: input.n};
}
"#;
const OWNER: &str = "owner";

async fn harness() -> Harness {
    Harness::new(Spec {
        tag: "stop",
        app: APP.into(),
        source_sql: "CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB;\nINSERT INTO member (id) VALUES (1);\n",
        mapping_tables: json!({"Member": {"table": "member", "columns": {"id": "id"}}}),
        extensions: vec![("stop.mjs", WORKER.to_string())],
        subjects: vec![(OWNER, 1)],
    })
    .await
}

fn children(pid: u32) -> usize {
    let output = Command::new("pgrep").args(["-P", &pid.to_string()]).output().expect("pgrep");
    String::from_utf8_lossy(&output.stdout).lines().filter(|line| !line.trim().is_empty()).count()
}

async fn state(h: &Harness, id: &str) -> String {
    h.strings(&format!(
        "SELECT CONCAT(state,'|',attempt,'|',IF(lease_owner IS NULL,'free','leased')) FROM {} WHERE id='{id}'",
        h.meta_table("aip_jobs")
    ))
    .await
    .remove(0)
}

/// Waits until the job's body is executing in its worker. `RUNNING` in `aip_jobs` only says the run was claimed: the worker process
/// is launched after the claim, and on a busy host that gap is long enough for a SIGTERM to land before there is any worker to drain
/// or any child process to count. The body publishes its effect first thing, so the event is the proof that the worker is up.
async fn running(h: &Harness, id: &str, effect: i64) {
    for _ in 0..600 {
        if state(h, id).await.starts_with("RUNNING") && h.events("notifications").await.iter().any(|e| e["effect"] == effect) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("job {id} never started its body: {}", state(h, id).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and a Node worker under the platform sandbox"]
async fn sigterm_lets_a_running_job_finish_and_the_service_exit_cleanly_on_mysql() {
    let h = harness().await;
    let server = h.start("node", json!({})).await;
    let id = h.enqueue_id(&server, OWNER, "hold", json!({"n":1,"holdMs":6000}), "stop-finish").await;
    running(&h, &id, 1).await;
    let (status, took) = server.terminate(Duration::from_secs(30)).await;
    assert!(status.success(), "a drained stop exits 0: {status:?}");
    assert!(took >= Duration::from_millis(1200), "the stop waited for the job instead of aborting it: {took:?}");
    assert_eq!(state(&h, &id).await, "SUCCEEDED|1|free", "the job settled before the service exited");
    assert_eq!(h.events("notifications").await.iter().filter(|e| e["effect"] == 1).count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and a Node worker under the platform sandbox"]
async fn a_job_past_a_short_grace_is_aborted_and_taken_over_on_mysql() {
    let h = harness().await;
    let a = h.start("node", json!({"limits":{"shutdown_grace_ms":800}})).await;
    let pid = a.pid();
    let id = h.enqueue_id(&a, OWNER, "hold", json!({"n":2,"holdMs":30000}), "stop-takeover").await;
    running(&h, &id, 2).await;
    assert!(children(pid) > 0, "the job runs in a worker process");
    let (status, took) = a.terminate(Duration::from_secs(20)).await;
    assert!(status.success(), "{status:?}");
    assert!(took < Duration::from_secs(10), "bounded by the grace, not by the job: {took:?}");
    assert_eq!(state(&h, &id).await, "RUNNING|1|leased", "the run is left for a takeover, not failed");
    assert_eq!(children(pid), 0, "no worker process outlives the service");
    h.expire_lease("state='RUNNING'").await;
    let b = h.start("node", json!({})).await;
    let done = h.settled(&b, OWNER, &id, 60).await;
    assert_eq!(done["run"]["state"], "SUCCEEDED", "{done}");
    assert_eq!(done["run"]["attempt"], 2, "{done}");
    assert_eq!(h.events("notifications").await.iter().filter(|e| e["effect"] == 2).count(), 1, "the journaled effect was not repeated");
}
