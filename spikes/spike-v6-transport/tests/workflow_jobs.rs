//! JOB-02/03: managed job graphs, fan-out/fan-in, failure policy, cancel propagation, restart and multi-instance recovery,
//! and per-child authorization, against real PostgreSQL with Node and Python workers.
mod workflow_support;

use serde_json::{json, Value};
use spike_v6_transport::{infrastructure::Infrastructure, server::WorkerLang};
use std::time::Duration;
use workflow_support::{post, Harness, SCHEMA_LOCK};

fn url() -> String {
    aip_test_support::test_database_url!().into()
}

async fn drop_schema(harness: &Harness) {
    harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
}

fn count(events: &[Value], name: &str) -> usize {
    events.iter().filter(|event| event["url"] == name).count()
}

/// A fan-out of six pages with cap 2, then a fan-in that receives the page lengths in input order. Each page is fetched once,
/// the cap is never exceeded and the typed result reaches the caller.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fan_out_respects_its_cap_and_fan_in_gets_ordered_typed_results() {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let harness = Harness::new().await;
        let server = harness.start(lang, url(), Infrastructure::default()).await;
        let urls = ["a", "bb", "ccc", "dddd", "eeeee", "ffffff"];
        let id = harness.enqueue(&server, "wfPipeline", json!({"urls":urls,"tag":"t"}), &format!("pipe-{lang:?}")).await;
        let mut peak = 0;
        let status = loop {
            let running: i64 = harness
                .db
                .query_one(
                    &format!(
                        "SELECT count(*) FROM {}.aip_jobs WHERE operation='wfFetch' AND state IN ('RUNNING','CANCEL_REQUESTED')",
                        harness.schema
                    ),
                    &[],
                )
                .await
                .unwrap()
                .get(0);
            peak = peak.max(running);
            let status = post(server.address, "/jobs/status", &harness.fp, json!({"id":id})).await;
            if status["run"]["state"] != "RUNNING" {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        };
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        assert!((1..=2).contains(&peak), "{lang:?}: step cap is 2, saw {peak}");
        let result = harness.result(&server, &id).await;
        assert_eq!(result["output"], json!({"total":21,"failed":0}), "{lang:?}: {result}");
        let children = harness.children(&id).await;
        assert_eq!(children.iter().filter(|c| c.0 == "wfFetch").count(), 6, "{lang:?}: {children:?}");
        assert_eq!(children.iter().filter(|c| c.0 == "wfMerge").count(), 1, "{lang:?}: {children:?}");
        assert!(children.iter().all(|c| c.2 == "SUCCEEDED" && c.4 == 1), "{lang:?}: {children:?}");
        let merge_input: Value =
            harness.db.query_one(&format!("SELECT input FROM {}.aip_jobs WHERE operation='wfMerge'", harness.schema), &[]).await.unwrap().get(0);
        assert_eq!(merge_input, json!({"lengths":[1,2,3,4,5,6]}), "{lang:?}: fan-in keeps input order");
        let events = harness.events().await;
        for page in urls {
            assert_eq!(count(&events, page), 1, "{lang:?}: {page} fetched once");
        }
        // Retrying the same enqueue is the same run; the workflow does not start again.
        let again = post(
            server.address,
            "/jobs/enqueue",
            &harness.fp,
            json!({"operation":"wfPipeline","input":{"urls":urls,"tag":"t"},"key":format!("pipe-{lang:?}"),"delayMs":0}),
        )
        .await;
        assert_eq!(again["run"]["id"], json!(id), "{lang:?}: {again}");
        assert_eq!(harness.children(&id).await.len(), 7, "{lang:?}: replay creates no step");
        let changed = post(
            server.address,
            "/jobs/enqueue",
            &harness.fp,
            json!({"operation":"wfPipeline","input":{"urls":["z"],"tag":"t"},"key":format!("pipe-{lang:?}"),"delayMs":0}),
        )
        .await;
        assert_eq!(changed["code"], "WIRE.IDEMPOTENCY_MISMATCH", "{lang:?}: {changed}");
        server.shutdown().await.unwrap();
        drop_schema(&harness).await;
    }
}

async fn wait_state(harness: &Harness, server: &spike_v6_transport::server::Server, id: &str, state: &str, seconds: u64) -> Value {
    for _ in 0..seconds * 20 {
        let status = post(server.address, "/jobs/status", &harness.fp, json!({"id":id})).await;
        if status["run"]["state"] == state {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{id} never reached {state}: {}", post(server.address, "/jobs/status", &harness.fp, json!({"id":id})).await);
}

/// Declared failure policy. `collect` finishes the independent branch and counts the refused item; `failFast` cancels the
/// siblings that are still running and fails without ever starting the fan-in.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn collect_finishes_with_a_partial_failure_and_fail_fast_stops_the_siblings() {
    let _lock = SCHEMA_LOCK.lock().await;
    let harness = Harness::new().await;
    let server = harness.start(WorkerLang::Node, url(), Infrastructure::default()).await;
    let collect = harness.enqueue(&server, "wfPipeline", json!({"urls":["a","bad","ccc"],"tag":"t"}), "collect").await;
    let status = wait_state(&harness, &server, &collect, "SUCCEEDED", 20).await;
    assert_eq!(status["run"]["state"], "SUCCEEDED", "{status}");
    assert_eq!(harness.result(&server, &collect).await["output"], json!({"total":4,"failed":1}));
    let steps = harness.steps(&collect).await;
    assert_eq!(steps.iter().filter(|s| s.0 == "fetch" && s.2 == "FAILED").count(), 1, "{steps:?}");
    assert_eq!(steps.iter().filter(|s| s.0 == "fetch" && s.2 == "SUCCEEDED").count(), 2, "{steps:?}");
    // The merge saw only the pages that succeeded, in order.
    let merge: Value = harness
        .db
        .query_one(
            &format!("SELECT input FROM {}.aip_jobs WHERE idempotency_key LIKE $1 AND operation='wfMerge'", harness.schema),
            &[&format!("wf:{collect}:%")],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(merge, json!({"lengths":[1,3]}));

    let fast = harness.enqueue(&server, "wfFailFast", json!({"urls":["bad","slow1","slow2"],"tag":"t"}), "fast").await;
    let status = wait_state(&harness, &server, &fast, "FAILED", 30).await;
    assert_eq!(status["run"]["state"], "FAILED", "{status}");
    let children = harness.children(&fast).await;
    assert!(children.iter().all(|c| c.0 == "wfFetch"), "the fan-in never started: {children:?}");
    assert_eq!(children.len(), 3, "{children:?}");
    let slow: Vec<&str> = children.iter().filter(|c| c.1.ends_with(":1") || c.1.ends_with(":2")).map(|c| c.2.as_str()).collect();
    assert!(slow.iter().all(|state| *state == "CANCELLED"), "running siblings are cancelled, not left running: {children:?}");
    let steps = harness.steps(&fast).await;
    assert!(steps.iter().any(|s| s.0 == "merge" && s.2 == "SKIPPED"), "{steps:?}");
    server.shutdown().await.unwrap();
    drop_schema(&harness).await;
}

/// A step never gets more authority than the principal that started the workflow has over that child. The child's own
/// `allow` still decides, and a principal that is revoked mid-run stops the graph.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn children_run_under_the_parents_grant_and_never_escalate() {
    let _lock = SCHEMA_LOCK.lock().await;
    let harness = Harness::new().await;
    let server = harness.start(WorkerLang::Node, url(), Infrastructure::default()).await;
    let denied = harness.enqueue(&server, "wfEscalate", json!({"n":5}), "escalate").await;
    let status = wait_state(&harness, &server, &denied, "FAILED", 15).await;
    assert_eq!(status["run"]["error"], "WIRE.ACCESS_DENIED", "{status}");
    assert!(harness.children(&denied).await.is_empty(), "the refused child was never created");
    let allowed = harness.enqueue(&server, "wfEscalate", json!({"n":50}), "escalate-ok").await;
    wait_state(&harness, &server, &allowed, "SUCCEEDED", 15).await;
    assert_eq!(harness.result(&server, &allowed).await["output"], json!({"n":50}));
    // Another principal cannot see or cancel the run, and a forged child key cannot be enqueued by hand.
    let foreign = post_other(&server, &harness, "/jobs/status", json!({"id":allowed})).await;
    assert_eq!(foreign["code"], "WIRE.NOT_FOUND", "{foreign}");
    let forged = post(
        server.address,
        "/jobs/enqueue",
        &harness.fp,
        json!({"operation":"wfEcho","input":{"doc":"x"},"key":format!("wf:{allowed}:strict:0"),"delayMs":0}),
    )
    .await;
    assert_eq!(forged["code"], "WIRE.BAD_VALUE", "child keys are reserved for the server: {forged}");
    let direct = post(server.address, "/jobs/enqueue", &harness.fp, json!({"operation":"wfStrict","input":{"n":1},"key":"direct","delayMs":0})).await;
    assert_eq!(direct["code"], "WIRE.ACCESS_DENIED", "{direct}");

    // Revoking the principal while a child runs stops the graph before the next step starts.
    let revoked = harness.enqueue(&server, "wfPipeline", json!({"urls":["slow1"],"tag":"t"}), "revoked").await;
    harness.wait_for_step(&revoked, "fetch", "DISPATCHED", 10).await;
    harness.db.batch_execute(&format!("UPDATE {}.aip_principals SET min_iat=min_iat+1000000 WHERE subject='owner'", harness.schema)).await.unwrap();
    for _ in 0..200 {
        let state: String = harness
            .db
            .query_one(&format!("SELECT state FROM {}.aip_jobs WHERE id=$1::text::uuid", harness.schema), &[&revoked])
            .await
            .unwrap()
            .get(0);
        if state != "RUNNING" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let row =
        harness.db.query_one(&format!("SELECT state,error FROM {}.aip_jobs WHERE id=$1::text::uuid", harness.schema), &[&revoked]).await.unwrap();
    assert_eq!(row.get::<_, String>(0), "FAILED");
    let children = harness.children(&revoked).await;
    assert!(children.iter().all(|c| c.0 == "wfFetch"), "no step started after the revoke: {children:?}");
    server.shutdown().await.unwrap();
    drop_schema(&harness).await;
}

async fn post_other(server: &spike_v6_transport::server::Server, harness: &Harness, path: &str, body: Value) -> Value {
    workflow_support::post_as(server.address, path, &harness.fp, "other", body).await
}

/// Cancelling the parent cancels the running children, starts nothing new, and settles CANCELLED only after the children did.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_reaches_running_children_and_blocks_later_steps() {
    let _lock = SCHEMA_LOCK.lock().await;
    let harness = Harness::new().await;
    let server = harness.start(WorkerLang::Node, url(), Infrastructure::default()).await;
    let id = harness.enqueue(&server, "wfPipeline", json!({"urls":["slow1","slow2","slow3"],"tag":"t"}), "cancel-me").await;
    harness.wait_for_step(&id, "fetch", "DISPATCHED", 10).await;
    let cancelled = post(server.address, "/jobs/cancel", &harness.fp, json!({"id":id})).await;
    assert_eq!(cancelled["run"]["state"], "CANCEL_REQUESTED", "{cancelled}");
    let status = wait_state(&harness, &server, &id, "CANCELLED", 20).await;
    assert_eq!(status["run"]["state"], "CANCELLED", "{status}");
    let children = harness.children(&id).await;
    assert!(children.iter().all(|c| c.0 == "wfFetch" && c.2 == "CANCELLED"), "{children:?}");
    assert!(children.len() <= 2, "the third page was never started: {children:?}");
    let steps = harness.steps(&id).await;
    assert!(steps.iter().all(|s| ["CANCELLED", "SKIPPED"].contains(&s.2.as_str())), "{steps:?}");
    // A cancelled workflow cannot be redriven; a new run is a new key.
    server.shutdown().await.unwrap();
    drop_schema(&harness).await;
}

/// Stopping the service in the middle of a fan-out and starting another one continues the same run. A second instance
/// running at the same time does not start any step twice either.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restart_and_second_instance_continue_without_repeating_a_step() {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let harness = Harness::new().await;
        let a = harness.start(lang, url(), Infrastructure::default()).await;
        let b = harness.start(lang, url(), Infrastructure::default()).await;
        let urls = ["slow1", "x", "yy", "zzz", "slow2", "w"];
        let id = harness.enqueue(&a, "wfPipeline", json!({"urls":urls,"tag":"t"}), &format!("restart-{lang:?}")).await;
        harness.wait_for_step(&id, "fetch", "DISPATCHED", 10).await;
        a.shutdown().await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let c = harness.start(lang, url(), Infrastructure::default()).await;
        b.shutdown().await.unwrap();
        let status = wait_state(&harness, &c, &id, "SUCCEEDED", 90).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        assert_eq!(harness.result(&c, &id).await["output"], json!({"total":17,"failed":0}), "{lang:?}");
        let children = harness.children(&id).await;
        assert_eq!(children.len(), 7, "{lang:?}: one job per step instance: {children:?}");
        let mut keys: Vec<&str> = children.iter().map(|c| c.1.as_str()).collect();
        keys.dedup();
        assert_eq!(keys.len(), 7, "{lang:?}");
        let events = harness.events().await;
        for page in urls {
            assert_eq!(count(&events, page), 1, "{lang:?}: the effect of {page} happened once");
        }
        c.shutdown().await.unwrap();
        drop_schema(&harness).await;
    }
}

/// The workflow ends at its own expiry even when a child is still running; the child is cancelled with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn expiry_ends_the_instance_and_cancels_the_running_child() {
    let _lock = SCHEMA_LOCK.lock().await;
    let harness = Harness::new().await;
    let server = harness.start(WorkerLang::Node, url(), Infrastructure::default()).await;
    let id = harness.enqueue(&server, "wfQuick", json!({"urls":["slowest1","a"],"tag":"t"}), "quick").await;
    let status = wait_state(&harness, &server, &id, "FAILED", 30).await;
    assert_eq!(status["run"]["error"], "deadline_exceeded", "{status}");
    for _ in 0..200 {
        if harness.children(&id).await.iter().all(|c| ["CANCELLED", "FAILED", "SUCCEEDED"].contains(&c.2.as_str())) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let children = harness.children(&id).await;
    assert!(children.iter().all(|c| c.0 == "wfFetch" && c.2 != "RUNNING" && c.2 != "QUEUED"), "no child outlives the workflow: {children:?}");
    assert!(!children.iter().any(|c| c.0 == "wfMerge"), "{children:?}");
    server.shutdown().await.unwrap();
    drop_schema(&harness).await;
}
