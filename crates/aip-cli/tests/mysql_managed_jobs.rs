#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! JOB-01 / JOB-12 on MySQL 8.4: nested durable job recovery and two service instances on one meta schema, through the real
//! `aip service serve` binary with real Node and Python workers (see `mysql_worker_harness`). These are the MySQL twins of the
//! PostgreSQL suites `durable_nested_recovery.rs` and `durable_multi_instance.rs` of `spike-v6-transport`; they use the same
//! definition and the same worker files (`tests/fixtures/nested-recovery*`), so both adapters run one contract.
//!
//! Differences from the PostgreSQL suites that are real product differences, not shortcuts:
//!  * The service config has no way to turn the OS sandbox off. A runtime that vanishes under Seatbelt or Bubblewrap is an early
//!    exit of the wrapper, which cannot prove the worker never saw an invoke, so it is deliberately NOT retryable on either
//!    adapter. The MySQL case asserts exactly that: the child is recorded as a plain failure and never runs.
//!  * The commit-loss cases cut the MySQL wire protocol (`FaultProxy`) instead of the PostgreSQL one.
//!
//! Run with `-- --ignored --test-threads=1` against a run-owned MySQL 8.4 (`AIP_TEST_MYSQL_URL`).
mod mysql_worker_harness;

use mysql_worker_harness::{CommitFault, FaultProxy, Harness, Server, Spec};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

const NESTED_APP: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/nested-recovery.aip");
const NESTED_MJS: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/nested-recovery/nested.mjs");
const NESTED_PY: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/nested-recovery/nested.py");
const LANGUAGES: [&str; 2] = ["node", "python"];
const OWNER: &str = "owner";

async fn harness() -> Harness {
    // The PostgreSQL fixture declares `actor principal`; an adopted MySQL deployment needs a mapped actor resource.
    assert!(NESTED_APP.starts_with("actor principal\n"));
    let app = NESTED_APP.replacen("actor principal\n", "resource Member { fields { id: Id } }\nactor Member\n", 1);
    Harness::new(Spec {
        tag: "nest",
        app,
        source_sql: "CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB;\nINSERT INTO member (id) VALUES (1);\n",
        mapping_tables: json!({"Member": {"table": "member", "columns": {"id": "id"}}}),
        extensions: vec![("nested.mjs", NESTED_MJS.to_string()), ("nested.py", NESTED_PY.to_string())],
        subjects: vec![(OWNER, 1)],
    })
    .await
}

fn live_guard() {
    // `--ignored` is the opt-in; this only makes a missing fixture fail with the instruction instead of a connection error.
    assert!(std::env::var_os("AIP_TEST_MYSQL_URL").is_some(), "set AIP_TEST_MYSQL_URL to a run-owned MySQL 8.4 container");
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

/// A private runtime the test can remove while an attempt is running. Bubblewrap mounts the grandparent directory of a custom
/// runtime and refuses a broad one such as /tmp, so the runtime lives at `<own dir>/bin/<program>`. Node is a copy of the real
/// binary on Linux (a symlink would dangle inside the sandbox); Python is a venv, the documented way to name an interpreter.
fn removable_runtime(language: &str) -> (PathBuf, PathBuf) {
    let program = if language == "node" { "node" } else { "python3" };
    let which = std::process::Command::new("sh").args(["-c", &format!("command -v {program}")]).output().unwrap();
    let real = PathBuf::from(String::from_utf8(which.stdout).unwrap().trim());
    let dir = std::env::temp_dir().join(format!("aip-mysql-nested-runtime-{}-{program}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    if language == "node" {
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let real = real.canonicalize().unwrap();
        if cfg!(target_os = "linux") {
            std::fs::copy(&real, dir.join("bin").join(program)).unwrap();
        } else {
            // A Homebrew node finds its dylibs relative to its real location, so a copy cannot run; the Seatbelt profile has no
            // mount of its own and follows the link.
            std::os::unix::fs::symlink(&real, dir.join("bin").join(program)).unwrap();
        }
    } else {
        let status = std::process::Command::new(&real).args(["-m", "venv", "--without-pip"]).arg(&dir).status().unwrap();
        assert!(status.success(), "python -m venv failed");
    }
    let path = dir.join("bin").join(program);
    (dir, path)
}

async fn wait_until<F: std::future::Future<Output = bool>>(mut condition: impl FnMut() -> F, tries: usize, pause_ms: u64) -> bool {
    for _ in 0..tries {
        if condition().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(pause_ms)).await;
    }
    false
}

/// The child worker cannot be launched while the parent runs. The service config has no switch to turn the OS sandbox off, so
/// the PostgreSQL suite's unwrapped spawn failure cannot be produced here, and what the host can prove depends on the platform:
/// a failure before any process exists is retryable-before-invoke (the same key and digest reopen and the child runs once on the
/// next attempt), while an early exit of the sandbox wrapper cannot prove the worker never saw an invoke and is a plain recorded
/// failure that later attempts replay. Both outcomes are safe, and each is asserted in full. What may never happen on either:
/// the child body running while its runtime is missing, or more than once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn nested_launch_failure_is_retried_once_or_recorded_as_a_plain_failure_and_never_runs_twice() {
    live_guard();
    let h = harness().await;
    for language in LANGUAGES {
        h.reset_events().await;
        let (runtime_dir, runtime) = removable_runtime(language);
        let server = h.start(language, json!({"workers": {"runtime_executable": runtime}})).await;
        let id = h.enqueue_id(&server, OWNER, "nestRoot", json!({"n":7,"holdMs":4000}), &format!("launch-{language}")).await;
        assert!(wait_until(|| async { root_started(&h.events("notifications").await) }, 200, 50).await, "{language}: parent never started");
        let moved = runtime_dir.join("moved");
        std::fs::rename(&runtime, &moved).unwrap();
        let mut marker = None;
        for _ in 0..400 {
            if let Some(row) = h.child_journal(&id, "nestLeaf", "child").await.into_iter().find(|row| row.0 == "FAILED") {
                marker = Some(row);
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let marker = marker.unwrap_or_else(|| panic!("{language}: no failed nested journal entry"));
        assert!(runs(&h.events("notifications").await).is_empty(), "{language}: the child body ran while its runtime was missing");
        std::fs::rename(&moved, &runtime).unwrap();
        let status = h.settled(&server, OWNER, &id, 60).await;
        let events = h.events("notifications").await;
        let journal = h.child_journal(&id, "nestLeaf", "child").await;
        assert_eq!(journal.len(), 1, "{language}: the entry is reused, never duplicated: {journal:?}");
        if marker.1 == Some(json!({"code":"WIRE.WORKER_FAILED","retryableBeforeInvoke":true})) {
            assert_eq!(status["run"]["state"], "SUCCEEDED", "{language}: {status}");
            assert_eq!(status["run"]["attempt"], 2, "{language}: exactly one retry: {status}");
            assert_eq!(h.result(&server, OWNER, &id).await["output"], json!({"n":7}), "{language}");
            assert_eq!(journal[0].0, "SUCCEEDED", "{language}");
            assert_eq!(runs(&events), vec![2], "{language}: the child body ran once, on the retry only: {events:?}");
            assert_eq!(effects(&events), 1, "{language}");
        } else {
            assert_eq!(marker.1, Some(json!({"code":"WIRE.WORKER_FAILED"})), "{language}: unexpected journal marker");
            assert_eq!(status["run"]["state"], "FAILED", "{language}: {status}");
            assert_eq!(status["run"]["error"], "WIRE.WORKER_FAILED", "{language}: {status}");
            assert!(runs(&events).is_empty(), "{language}: a plain failure is replayed, the child body never runs: {events:?}");
            assert_eq!(journal[0].0, "FAILED", "{language}");
        }
        server.crash().await;
        let _ = std::fs::remove_dir_all(&runtime_dir);
    }
}

/// The child performed its effect and its worker died before answering. The journal entry becomes a recorded failure, so a
/// later attempt replays it and never runs the child body (and its effects) again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn crashed_managed_child_is_not_executed_again_by_later_attempts() {
    live_guard();
    let h = harness().await;
    for language in LANGUAGES {
        h.reset_events().await;
        let server = h.start(language, json!({})).await;
        let id = h.enqueue_id(&server, OWNER, "nestCrashRoot", json!({"n":3}), &format!("crash-{language}")).await;
        let status = h.settled(&server, OWNER, &id, 60).await;
        let events = h.events("notifications").await;
        let journal = h.child_journal(&id, "nestCrashLeaf", "child").await;
        assert_eq!(runs(&events), vec![1], "{language}: {status}; {events:?}; {journal:?}");
        assert_eq!(effects(&events), 1, "{language}: {events:?}");
        assert_eq!(journal.len(), 1, "{language}: {journal:?}");
        assert_eq!(journal[0].0, "FAILED", "{language}: a crashed child is a failure, never succeeded: {journal:?}");
        assert_eq!(journal[0].1, Some(json!({"code":"WIRE.WORKER_FAILED"})), "{language}: no retryable marker: the child may have acted");
        assert_eq!(status["run"]["state"], "FAILED", "{language}: {status}");
        assert_eq!(status["run"]["error"], "WIRE.WORKER_FAILED", "{language}: {status}");
        assert!(status["run"]["attempt"].as_i64().unwrap() >= 2, "{language}: the replay path must have been exercised: {status}");
        server.crash().await;
    }
}

/// The host dies while a child intent is PENDING. After the lease expires another server reclaims the job: the pending
/// journal entry is resumed under the same effect key and the child's recorded effects replay instead of repeating.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn pending_nested_intent_resumes_after_host_restart_without_repeating_child_effects() {
    live_guard();
    let h = harness().await;
    for language in LANGUAGES {
        h.reset_events().await;
        let first = h.start(language, json!({})).await;
        let id = h.enqueue_id(&first, OWNER, "nestSlowRoot", json!({"n":5}), &format!("pending-{language}")).await;
        assert!(wait_until(|| async { effects(&h.events("notifications").await) > 0 }, 400, 25).await, "{language}: child never ran");
        let before = h.child_journal(&id, "nestSlowLeaf", "child").await;
        assert_eq!(before.len(), 1, "{language}: {before:?}");
        assert_eq!(before[0].0, "PENDING", "{language}: the child intent is committed before its worker starts: {before:?}");
        let key = Harness::nested_effect_key("nestSlowLeaf", "child");
        let digest_sql = format!("SELECT request_digest FROM {} WHERE run_id='{id}' AND effect_key='{key}'", h.meta_table("aip_effects"));
        let digest_before = h.strings(&digest_sql).await;
        // Host crash: SIGKILL the service and its workers, then let the lease run out.
        first.crash().await;
        assert_eq!(h.expire_lease(&format!("id='{id}'")).await, 1, "{language}");
        let second = h.start(language, json!({})).await;
        let status = h.settled(&second, OWNER, &id, 90).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{language}: {status}");
        let after = h.child_journal(&id, "nestSlowLeaf", "child").await;
        assert_eq!(after.len(), 1, "{language}: {after:?}");
        assert_eq!(after[0].0, "SUCCEEDED", "{language}");
        assert_eq!(h.strings(&digest_sql).await, digest_before, "{language}: the verified request digest is kept across the restart");
        let events = h.events("notifications").await;
        assert_eq!(effects(&events), 1, "{language}: stable-key effect replays: {events:?}");
        let unresolved = h.all_journal(&id).await.iter().filter(|row| row.1 != "SUCCEEDED").count();
        assert_eq!(unresolved, 0, "{language}: nothing left unresolved");
        second.crash().await;
    }
}

/// The same nested key reused with a different child input is refused with the journal's digest check, and the child does
/// not run for the changed input.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn reused_nested_key_with_changed_input_is_refused_without_running_the_child() {
    live_guard();
    let h = harness().await;
    for language in LANGUAGES {
        h.reset_events().await;
        let server = h.start(language, json!({})).await;
        let id = h.enqueue_id(&server, OWNER, "nestDriftRoot", json!({"n":10}), &format!("drift-{language}")).await;
        let status = h.settled(&server, OWNER, &id, 60).await;
        assert_eq!(status["run"]["state"], "FAILED", "{language}: {status}");
        assert_eq!(status["run"]["error"], "WIRE.IDEMPOTENCY_MISMATCH", "{language}: {status}");
        assert_eq!(status["run"]["attempt"], 2, "{language}: {status}");
        let events = h.events("notifications").await;
        assert_eq!(runs(&events), vec![1], "{language}: the changed input never reached the child: {events:?}");
        let journal = h.child_journal(&id, "nestLeaf", "child").await;
        assert_eq!(journal.len(), 1, "{language}: {journal:?}");
        assert_eq!(journal[0].0, "SUCCEEDED", "{language}: the original child result is untouched");
        server.crash().await;
    }
}

/// The COMMIT of the child's journal settlement is lost. `DropAck` means MySQL committed; `Withhold` means it did not.
/// Either way the host cannot know, so the job ends WIRE.COMMIT_UNKNOWN, is not retried, and the child body never runs twice.
async fn child_journal_commit_loss(fault: CommitFault, committed: bool) {
    live_guard();
    let h = harness().await;
    let upstream: std::net::SocketAddr = {
        let host = h.admin_url.split_once('@').unwrap().1.split('/').next().unwrap().to_string();
        host.parse().unwrap_or_else(|_| host.replace("localhost", "127.0.0.1").parse().unwrap())
    };
    for language in LANGUAGES {
        h.reset_events().await;
        // The nested child's settlement is the only statement of this shape in the fixture (no ctx apply/create there).
        let mut proxy = FaultProxy::start(
            upstream,
            "SET state=?,result=CAST(? AS JSON) WHERE run_id=? AND effect_key=? AND request_digest=? AND state IN",
            fault,
        )
        .await;
        let url = h.runtime_url_via(proxy.address);
        let server = h.start_via(language, json!({}), Some(&url)).await;
        let id = h.enqueue_id(&server, OWNER, "nestRoot", json!({"n":9,"holdMs":0}), &format!("ack-{fault:?}-{language}")).await;
        let status = h.settled(&server, OWNER, &id, 60).await;
        let fired = proxy.wait_fired(2).await;
        assert_eq!(fired, Some(fault), "{language}: the proxy never injected its fault; {status}");
        assert_eq!(status["run"]["state"], "FAILED", "{language}/{fault:?}: {status}");
        assert_eq!(status["run"]["error"], "WIRE.COMMIT_UNKNOWN", "{language}/{fault:?}: {status}");
        assert_eq!(status["run"]["attempt"], 1, "{language}/{fault:?}: an unknown COMMIT is not retried: {status}");
        let events = h.events("notifications").await;
        assert_eq!(runs(&events), vec![1], "{language}/{fault:?}: {events:?}");
        let journal = h.child_journal(&id, "nestLeaf", "child").await;
        assert_eq!(journal.len(), 1, "{language}/{fault:?}: {journal:?}");
        assert_eq!(journal[0].0, if committed { "SUCCEEDED" } else { "PENDING" }, "{language}/{fault:?}: {journal:?}");
        server.crash().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn nested_child_ends_commit_unknown_when_its_journal_commit_ack_is_lost() {
    child_journal_commit_loss(CommitFault::DropAck, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn nested_child_ends_commit_unknown_when_its_journal_commit_never_reaches_mysql() {
    child_journal_commit_loss(CommitFault::Withhold, false).await;
}

/// Bounded fan-out and ordered fan-in inside one durable lease. Five children run concurrently, one refuses; the parent's
/// partial-failure policy is its own code. The retried attempt replays every recorded child outcome, including the refusal,
/// in declared order, and no child body runs a second time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn nested_fan_out_collects_ordered_results_and_replays_them_without_rerunning_children() {
    live_guard();
    let h = harness().await;
    for language in LANGUAGES {
        h.reset_events().await;
        let server = h.start(language, json!({})).await;
        let id = h.enqueue_id(&server, OWNER, "fanRoot", json!({"count":5}), &format!("fan-{language}")).await;
        let status = h.settled(&server, OWNER, &id, 90).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{language}: {status}");
        assert_eq!(status["run"]["attempt"], 2, "{language}: {status}");
        let result = h.result(&server, OWNER, &id).await;
        assert_eq!(result["output"], json!({"total":80,"failed":1,"order":"0,10,WIRE.EXTENSION_REJECTED,30,40"}), "{language}: {result}");
        let events = h.events("notifications").await;
        let mut ran: Vec<(i64, i64)> = events.iter().filter_map(|event| Some((event["fan"].as_i64()?, event["attempt"].as_i64()?))).collect();
        ran.sort();
        assert_eq!(ran, (0..5).map(|n| (n, 1)).collect::<Vec<_>>(), "{language}: every child body ran once, none on the replay attempt");
        let mut states = Vec::new();
        for index in 0..5 {
            let journal = h.child_journal(&id, "fanChild", &format!("fan-{index}")).await;
            assert_eq!(journal.len(), 1, "{language}: child {index}: {journal:?}");
            states.push(journal[0].0.clone());
        }
        assert_eq!(states.iter().filter(|state| *state == "FAILED").count(), 1, "{language}: only the refused child fails: {states:?}");
        assert_eq!(states[2], "FAILED", "{language}: {states:?}");
        server.crash().await;
    }
}

// ----- two service instances on one meta schema (JOB-12) -----

async fn running(h: &Harness) -> Vec<(String, String)> {
    h.strings(&format!("SELECT CONCAT(id,'|',IFNULL(lease_owner,'')) FROM {} WHERE state='RUNNING'", h.meta_table("aip_jobs")))
        .await
        .into_iter()
        .map(|row| row.split_once('|').map(|(id, owner)| (id.to_string(), owner.to_string())).unwrap())
        .collect()
}

fn executions(events: &[Value], n: i64) -> Vec<i64> {
    events.iter().filter(|event| event["hold"] == n).filter_map(|event| event["attempt"].as_i64()).collect()
}

/// Six queued jobs, two instances: concurrency passes one instance's cap but never the sum of both caps, every job is
/// executed exactly once and no job is claimed twice (lease epoch and attempt stay 1).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn two_instances_share_one_queue_within_their_summed_job_caps() {
    live_guard();
    let h = harness().await;
    for language in LANGUAGES {
        h.reset_events().await;
        let limits = json!({"limits": {"jobs": 2}});
        let a = h.start(language, limits.clone()).await;
        let b = h.start(language, limits).await;
        let mut ids = Vec::new();
        for n in 0..6 {
            ids.push(h.enqueue_id(&a, OWNER, "holdJob", json!({"n":n,"holdMs":2500}), &format!("multi-{language}-{n}")).await);
        }
        let mut peak = 0;
        let mut owners = std::collections::BTreeSet::new();
        for _ in 0..1200 {
            let now = running(&h).await;
            peak = peak.max(now.len());
            owners.extend(now.into_iter().map(|row| row.1));
            // The meta schema is shared by both language passes, so count only this pass's jobs.
            let done = h
                .count(&format!(
                    "SELECT COUNT(*) FROM {} WHERE state='SUCCEEDED' AND idempotency_key LIKE 'multi-{language}-%'",
                    h.meta_table("aip_jobs")
                ))
                .await;
            if done == 6 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!((3..=4).contains(&peak), "{language}: two instances with a cap of 2 each must run 3 or 4 jobs at once, saw {peak}");
        assert_eq!(owners.len(), 2, "{language}: both instances must have claimed work: {owners:?}");
        let events = h.events("notifications").await;
        for (n, id) in ids.iter().enumerate() {
            let status = h.status(&a, OWNER, id).await;
            assert_eq!(status["run"]["state"], "SUCCEEDED", "{language}: {status}");
            assert_eq!(status["run"]["attempt"], 1, "{language}: a job is claimed by exactly one instance, once: {status}");
            assert_eq!(executions(&events, n as i64), vec![1], "{language}: job {n} ran once");
        }
        a.crash().await;
        b.crash().await;
    }
}

/// Instance A holds two running jobs and dies. Instance B holds two others. After A's leases lapse B reclaims A's jobs under
/// a new lease epoch and finishes them; B's own jobs are untouched, and no journaled effect repeats.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn surviving_instance_reclaims_jobs_leased_by_a_dead_instance() {
    live_guard();
    let h = harness().await;
    for language in LANGUAGES {
        h.reset_events().await;
        let a = h.start(language, json!({})).await;
        let mut ids = Vec::new();
        for n in 0..2 {
            ids.push(h.enqueue_id(&a, OWNER, "holdJob", json!({"n":n,"holdMs":6000}), &format!("reclaim-{language}-{n}")).await);
        }
        let mut owner_a = String::new();
        for _ in 0..400 {
            let now = running(&h).await;
            if now.len() == 2 {
                owner_a = now[0].1.clone();
                assert_eq!(now[0].1, now[1].1, "{language}: a single instance holds both");
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(!owner_a.is_empty(), "{language}: instance A never claimed its jobs");
        let b: Server = h.start(language, json!({})).await;
        for n in 2..4 {
            ids.push(h.enqueue_id(&b, OWNER, "holdJob", json!({"n":n,"holdMs":6000}), &format!("reclaim-{language}-{n}")).await);
        }
        assert!(wait_until(|| async { running(&h).await.len() == 4 }, 400, 25).await, "{language}: {:?}", running(&h).await);
        let now = running(&h).await;
        let owner_b = now.iter().map(|row| row.1.clone()).find(|owner| *owner != owner_a).expect("B claimed the other two");
        // RUNNING only means claimed; wait until every attempt-1 body has started, or A could die before its worker ran.
        let started = wait_until(
            || async {
                let events = h.events("notifications").await;
                (0..4).all(|n| executions(&events, n) == vec![1])
            },
            400,
            25,
        )
        .await;
        assert!(started, "{language}: attempt-1 bodies did not all start before the simulated death");
        // Instance A dies (SIGKILL of the process group); its leases lapse (shortened here instead of waiting for the TTL).
        a.crash().await;
        let lapsed = h.expire_lease(&format!("state='RUNNING' AND lease_owner='{owner_a}'")).await;
        assert_eq!(lapsed, 2, "{language}");
        for id in &ids {
            let mut settled = false;
            for _ in 0..1600 {
                let status = h.status(&b, OWNER, id).await;
                if status["run"]["state"] == "SUCCEEDED" {
                    settled = true;
                    break;
                }
                assert!(["QUEUED", "RUNNING"].contains(&status["run"]["state"].as_str().unwrap()), "{language}: {status}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(settled, "{language}: job {id} never finished after the reclaim");
        }
        let events = h.events("notifications").await;
        for (n, id) in ids.iter().enumerate() {
            let row = h.strings(&format!("SELECT CONCAT(attempt,'|',lease_epoch) FROM {} WHERE id='{id}'", h.meta_table("aip_jobs"))).await;
            let (attempt, epoch) = row[0].split_once('|').map(|(a, e)| (a.parse::<i64>().unwrap(), e.parse::<i64>().unwrap())).unwrap();
            if n < 2 {
                assert_eq!((attempt, epoch), (2, 2), "{language}: A's job {n} was reclaimed once under a new epoch");
                assert_eq!(executions(&events, n as i64), vec![1, 2], "{language}: A's job {n} ran once per attempt");
            } else {
                assert_eq!((attempt, epoch), (1, 1), "{language}: B's own job {n} was never disturbed");
                assert_eq!(executions(&events, n as i64), vec![1], "{language}");
            }
            let effect = events.iter().filter(|event| event["effect"] == n as i64).count();
            assert_eq!(effect, 1, "{language}: the journaled effect of job {n} is not repeated by the reclaim");
        }
        assert_ne!(owner_b, owner_a);
        b.crash().await;
    }
}

/// Regression for a MySQL-only defect found by the two-instance case: job effect transactions are SERIALIZABLE, and reading a
/// missing journal key before inserting it took a shared gap lock, so two jobs journaling their first effect at once deadlocked
/// on the INSERT. MySQL killed one, and the job lost an attempt to `WIRE.DB_UNAVAILABLE`. The journal now inserts its intent
/// first. Twelve jobs start together on one instance with room for six at once; every one must finish on attempt 1.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn concurrent_first_effects_of_different_jobs_do_not_deadlock_on_the_journal() {
    live_guard();
    let h = harness().await;
    for language in LANGUAGES {
        h.reset_events().await;
        let server = h.start(language, json!({"limits": {"jobs": 6, "workers": 8}})).await;
        let mut ids = Vec::new();
        for n in 0..12 {
            ids.push(h.enqueue_id(&server, OWNER, "holdJob", json!({"n":n,"holdMs":200}), &format!("burst-{language}-{n}")).await);
        }
        for (n, id) in ids.iter().enumerate() {
            let status = h.settled(&server, OWNER, id, 90).await;
            assert_eq!(status["run"]["state"], "SUCCEEDED", "{language}: job {n}: {status}");
            assert_eq!(status["run"]["attempt"], 1, "{language}: job {n} lost an attempt to a journal deadlock: {status}");
        }
        let events = h.events("notifications").await;
        for n in 0..12 {
            assert_eq!(executions(&events, n), vec![1], "{language}: job {n} ran once");
        }
        server.crash().await;
    }
}

// ----- named queues, per-queue pools and queue metrics (JOB-12) -----

const SCRAPE: &str = "queue-metrics-token-0123456789abcdef";

async fn scrape(server: &Server) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut socket = tokio::net::TcpStream::connect(&server.address).await.unwrap();
    socket
        .write_all(format!("GET /metrics HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer {SCRAPE}\r\nconnection: close\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut out = String::new();
    tokio::time::timeout(Duration::from_secs(10), socket.read_to_string(&mut out)).await.unwrap().unwrap();
    out
}

fn series(metrics: &str, name: &str) -> Option<f64> {
    metrics.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(' ')?.parse().ok())
}

fn pools(pools: Value) -> Value {
    json!({"job_pools": pools, "metrics": {"token_env": "AIP_QJ_SCRAPE"}})
}

async fn running_operations(h: &Harness) -> Vec<(String, String)> {
    h.strings(&format!("SELECT CONCAT(operation,'|',IFNULL(lease_owner,'')) FROM {} WHERE state='RUNNING'", h.meta_table("aip_jobs")))
        .await
        .into_iter()
        .map(|row| row.split_once('|').map(|(operation, owner)| (operation.to_string(), owner.to_string())).unwrap())
        .collect()
}

/// Two instances with disjoint pools on one meta schema: each job runs on the instance that serves its queue, each pool stays under its
/// cap while its queue has more work than slots, and the metrics report depth, claims and pool occupancy per queue. `holdJob` declares
/// `queue slow`; `fanChild` declares none and is in `default`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn pools_confine_each_instance_to_its_queue_and_cap_and_the_metrics_say_so() {
    live_guard();
    let h = harness().await;
    h.reset_events().await;
    h.set_env(&[("AIP_QJ_SCRAPE", SCRAPE)]);
    let slow = h.start("node", pools(json!({"slow": 3}))).await;
    let default = h.start("node", pools(json!({"default": 2}))).await;
    let mut ids = Vec::new();
    for n in 0..7 {
        ids.push(h.enqueue_id(&slow, OWNER, "holdJob", json!({"n":n,"holdMs":2500}), &format!("pool-slow-{n}")).await);
    }
    for n in [0, 1, 3, 4, 5, 6] {
        ids.push(h.enqueue_id(&default, OWNER, "fanChild", json!({"n":n}), &format!("pool-fast-{n}")).await);
    }
    let mut peak: std::collections::BTreeMap<String, usize> = Default::default();
    let mut owners: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> = Default::default();
    let mut depth_seen = false;
    for _ in 0..1200 {
        let mut per_operation: std::collections::BTreeMap<String, usize> = Default::default();
        for (operation, owner) in running_operations(&h).await {
            *per_operation.entry(operation.clone()).or_default() += 1;
            owners.entry(operation).or_default().insert(owner);
        }
        for (operation, n) in per_operation {
            let seen = peak.entry(operation).or_default();
            *seen = (*seen).max(n);
        }
        if !depth_seen {
            let metrics = scrape(&slow).await;
            depth_seen = series(&metrics, r#"aip_job_queue_depth{backend="mysql",queue="slow",state="running"}"#) == Some(3.0)
                && series(&metrics, r#"aip_job_queue_depth{backend="mysql",queue="slow",state="ready"}"#).is_some_and(|n| n >= 1.0)
                && series(&metrics, r#"aip_job_queue_oldest_ready_seconds{backend="mysql",queue="slow"}"#).is_some_and(|age| age > 0.0);
        }
        let done =
            h.count(&format!("SELECT COUNT(*) FROM {} WHERE state='SUCCEEDED' AND idempotency_key LIKE 'pool-%'", h.meta_table("aip_jobs"))).await;
        if done == ids.len() as i64 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(peak.get("holdJob"), Some(&3), "the slow pool fills its cap of 3 and never passes it: {peak:?}");
    assert!(peak.get("fanChild").is_some_and(|n| (1..=2).contains(n)), "the default pool stays within its cap of 2: {peak:?}");
    assert_eq!(owners["holdJob"].len(), 1, "one instance serves the slow queue: {owners:?}");
    assert_eq!(owners["fanChild"].len(), 1, "one instance serves the default queue: {owners:?}");
    assert_ne!(owners["holdJob"], owners["fanChild"]);
    for id in &ids {
        let status = h.status(&slow, OWNER, id).await;
        assert_eq!((status["run"]["state"].as_str(), status["run"]["attempt"].as_i64()), (Some("SUCCEEDED"), Some(1)), "{status}");
    }
    assert!(depth_seen, "the depth gauge showed 3 running, a ready backlog and an aging head in the slow queue while it was busy");
    let mut metrics = String::new();
    for _ in 0..200 {
        metrics = scrape(&slow).await;
        if series(&metrics, r#"aip_job_queue_depth{backend="mysql",queue="slow",state="running"}"#) == Some(0.0)
            && series(&metrics, r#"aip_job_pool_running{backend="mysql",pool="slow"}"#) == Some(0.0)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(series(&metrics, r#"aip_job_pool_capacity{backend="mysql",pool="slow"}"#), Some(3.0), "{metrics}");
    assert!(series(&metrics, r#"aip_job_claims_total{backend="mysql",pool="slow",outcome="claimed"}"#).is_some_and(|n| n >= 7.0), "{metrics}");
    assert!(series(&metrics, r#"aip_job_claims_total{backend="mysql",pool="slow",outcome="empty"}"#).is_some_and(|n| n >= 1.0), "{metrics}");
    let other = scrape(&default).await;
    assert_eq!(series(&other, r#"aip_job_pool_capacity{backend="mysql",pool="default"}"#), Some(2.0), "{other}");
    assert!(series(&other, r#"aip_job_claims_total{backend="mysql",pool="default",outcome="claimed"}"#).is_some_and(|n| n >= 6.0), "{other}");
    slow.crash().await;
    default.crash().await;
}

/// A lapsed lease is counted as lost for the worker that still runs and as reclaimed by the claim that takes the run over; a pool for a
/// queue nothing declares stops the service at start.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn a_lapsed_lease_is_counted_as_lost_and_reclaimed_and_an_unknown_queue_refuses_to_start() {
    live_guard();
    let h = harness().await;
    h.reset_events().await;
    h.set_env(&[("AIP_QJ_SCRAPE", SCRAPE)]);
    let refusal = h.start_refused("node", pools(json!({"slwo": 1}))).await;
    assert!(refusal.contains("job_pools"), "{refusal}");
    let server = h.start("node", pools(json!({"slow": 1}))).await;
    let id = h.enqueue_id(&server, OWNER, "holdJob", json!({"n":0,"holdMs":4000}), "pool-lapse").await;
    for _ in 0..400 {
        if !running_operations(&h).await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(h.expire_lease("state='RUNNING'").await, 1);
    let event = |event: &str| format!(r#"aip_job_lease_events_total{{backend="mysql",queue="slow",event="{event}"}}"#);
    let mut metrics = String::new();
    for _ in 0..400 {
        metrics = scrape(&server).await;
        if series(&metrics, &event("lost")).is_some_and(|n| n >= 1.0) && series(&metrics, &event("reclaimed")).is_some_and(|n| n >= 1.0) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(series(&metrics, &event("lost")).is_some_and(|n| n >= 1.0), "{metrics}");
    assert!(series(&metrics, &event("reclaimed")).is_some_and(|n| n >= 1.0), "{metrics}");
    let status = h.settled(&server, OWNER, &id, 60).await;
    assert_eq!(status["run"]["state"], "SUCCEEDED", "{status}");
    server.crash().await;
}
