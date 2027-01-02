//! FLOW-02 with real Worker processes: a saga compiled from `compensate` text runs against the served runtime (listener, workflow
//! coordinator, compensation lane) on real PostgreSQL, with a Node and a Python Worker executing the forward steps and the undo.
//! Each Worker call leaves one event, so the order the Workers really ran in is read back from the database.
//! NOT covered: a compensating job with a real provider effect (F5, BLOCKED_ENV), a service restart in the middle (the
//! in-crate tests cover that over the same tables), live MySQL (refused by the feature registry).
mod workflow_support;

use serde_json::{json, Value};
use spike_v6_transport::{
    infrastructure::Infrastructure,
    server::{Server, WorkerLang},
};
use std::time::Duration;
use workflow_support::{post, Harness, SCHEMA_LOCK};

const SOURCE: &str = include_str!("fixtures/workflow-saga-worker.aip");

fn url() -> String {
    aip_test_support::test_database_url!().into()
}

/// `(op, order, extra)` of the events of one order, in publish order.
fn trail(events: &[Value], order: i64) -> Vec<(String, Value)> {
    events.iter().filter(|event| event["order"] == order).map(|event| (event["op"].as_str().unwrap().to_owned(), event.clone())).collect()
}

/// Polls `/jobs/status` until the compensation section reports `state`.
async fn compensation(harness: &Harness, server: &Server, id: &str, state: &str) -> Value {
    for _ in 0..50 * 20 {
        let status = post(server.address, "/jobs/status", &harness.fp, json!({"id":id})).await;
        if status["run"]["compensation"]["state"] == state {
            return status["run"].clone();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("compensation of {id} never reached {state}: {}", post(server.address, "/jobs/status", &harness.fp, json!({"id":id})).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_workers_undo_a_failed_saga_in_reverse_order_and_halt_at_a_failed_undo() {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let harness = Harness::new_with_source(SOURCE).await;
        assert!(harness.facts["operations"]["sgPlace"]["workflow"]["steps"][0]["compensate"].is_object(), "compiled from text, not patched");
        let server = harness.start(lang, url(), Infrastructure::default()).await;

        // A saga that succeeds is never undone and leaves no compensation trace.
        let ok = harness.enqueue(&server, "sgPlace", json!({"order": 7}), &format!("ok-{lang:?}")).await;
        let done = harness.settled(&server, &ok, 30).await;
        assert_eq!(done["run"]["state"], "SUCCEEDED", "{lang:?}: {done}");
        assert!(done["run"].get("compensation").is_none(), "{lang:?}: {done}");
        assert_eq!(harness.result(&server, &ok).await["output"], json!({"chargeId": 70}), "{lang:?}");
        let rows: i64 =
            harness.db.query_one(&format!("SELECT count(*) FROM {}.aip_workflow_compensations", harness.schema), &[]).await.unwrap().get(0);
        assert_eq!(rows, 0, "{lang:?}: the happy path deletes its armed rows");

        // Order 13: reserve and pay run, ship is refused by the Worker. The server undoes pay, then reserve, one at a time.
        let id = harness.enqueue(&server, "sgPlace", json!({"order": 13}), &format!("fail-{lang:?}")).await;
        let failed = harness.settled(&server, &id, 30).await;
        assert_eq!(failed["run"]["state"], "FAILED", "{lang:?}: {failed}");
        let run = compensation(&harness, &server, &id, "COMPLETED").await;
        assert_eq!(run["state"], "FAILED", "{lang:?}: the workflow keeps its own terminal state");
        assert_eq!(run["error"], failed["run"]["error"], "{lang:?}: and its own error code");
        let events = harness.events().await;
        let ops: Vec<String> = trail(&events, 13).into_iter().map(|(op, _)| op).collect();
        assert_eq!(ops, ["reserve", "pay", "refund", "release"], "{lang:?}: forward order, then the undo in reverse declaration order");
        let undo = trail(&events, 13);
        assert_eq!(undo[2].1["chargeId"], 130, "{lang:?}: the undo got the step's own output");
        assert_eq!(undo[3].1["hold"], 1300, "{lang:?}: and the output of the ancestor it names");
        let jobs = harness.children(&id).await;
        let states = |suffix: &str| jobs.iter().find(|job| job.1.ends_with(suffix)).map(|job| (job.0.clone(), job.2.clone()));
        assert_eq!(states(":pay:c"), Some(("sgRefund".into(), "SUCCEEDED".into())), "{lang:?}: {jobs:?}");
        assert_eq!(states(":reserve:c"), Some(("sgRelease".into(), "SUCCEEDED".into())), "{lang:?}: {jobs:?}");
        assert_eq!(jobs.iter().filter(|job| job.1.ends_with(":c")).count(), 2, "{lang:?}: one undo job per succeeded step, none for ship");
        let steps: Vec<(&str, &str)> =
            run["compensation"]["steps"].as_array().unwrap().iter().map(|s| (s["step"].as_str().unwrap(), s["state"].as_str().unwrap())).collect();
        assert_eq!(steps, [("pay", "SUCCEEDED"), ("reserve", "SUCCEEDED")], "{lang:?}: only steps that declared an undo appear, in execution order");

        // Order 14: the refund itself is refused by the provider. The undo halts there and never touches `reserve`.
        let halted_id = harness.enqueue(&server, "sgPlace", json!({"order": 14}), &format!("halt-{lang:?}")).await;
        harness.settled(&server, &halted_id, 30).await;
        let run = compensation(&harness, &server, &halted_id, "HALTED").await;
        assert_eq!(run["compensation"]["code"], "WIRE.COMPENSATION_FAILED", "{lang:?}: {run}");
        assert_eq!(run["state"], "FAILED", "{lang:?}");
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let events = harness.events().await;
        let ops: Vec<String> = trail(&events, 14).into_iter().map(|(op, _)| op).collect();
        assert_eq!(ops, ["reserve", "pay"], "{lang:?}: the refund failed and nothing behind it (release) ran");
        assert!(harness.children(&halted_id).await.iter().all(|job| !job.1.ends_with(":reserve:c")), "{lang:?}: no job behind the failed head");

        server.shutdown().await.unwrap();
        harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
    }
}
