//! JOB-04: durable wait and signal. A wait step holds only database state; who may signal is declared per wait step and
//! decided on the server; timeout, redeploy and restart behave as documented.
mod workflow_support;

use serde_json::{json, Value};
use spike_v6_transport::{infrastructure::Infrastructure, server::WorkerLang};
use std::time::Duration;
use workflow_support::{post, post_as, Harness, SCHEMA_LOCK};

fn url() -> String {
    aip_test_support::test_database_url!().into()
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

/// Approver is actor 2 (the principal named `approver`). The caller and the owner of the run are not the signer.
async fn approval(harness: &Harness, server: &spike_v6_transport::server::Server, doc: &str, key: &str) -> String {
    let approver: i64 =
        harness.db.query_one(&format!("SELECT actor_id FROM {}.aip_principals WHERE subject='approver'", harness.schema), &[]).await.unwrap().get(0);
    harness.enqueue(server, "wfApprove", json!({"approver":approver,"doc":doc}), key).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_declared_signer_can_satisfy_a_wait_and_the_signal_is_idempotent() {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let harness = Harness::new().await;
        let server = harness.start(lang, url(), Infrastructure::default()).await;
        let id = approval(&harness, &server, "slow-doc", &format!("approve-{lang:?}")).await;
        // The wait step has not opened yet while the first step runs.
        let early = harness.signal(&server, "approver", &id, "approve", "k1", json!({"approved":true})).await;
        assert_eq!(early["code"], "WIRE.JOB_NOT_READY", "{lang:?}: {early}");
        harness.wait_for_step(&id, "approval", "WAITING", 15).await;
        let status = post(server.address, "/jobs/status", &harness.fp, json!({"id":id})).await;
        assert_eq!(status["run"]["state"], "RUNNING", "{lang:?}: a waiting workflow holds no worker, it stays RUNNING: {status}");
        let held: i64 = harness
            .db
            .query_one(
                &format!("SELECT count(*) FROM {}.aip_jobs WHERE state IN ('QUEUED','RUNNING') AND operation<>'wfApprove'", harness.schema),
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(held, 0, "{lang:?}: no job runs while the workflow waits");

        // Fail closed: every refusal is the same NOT_FOUND, whether the run exists or not.
        for (who, what) in
            [("outsider", "not the declared signer"), ("owner", "the owner is not automatically the signer"), ("other", "another principal")]
        {
            let denied = harness.signal(&server, who, &id, "approve", "k1", json!({"approved":true})).await;
            assert_eq!(denied["code"], "WIRE.NOT_FOUND", "{lang:?}: {what}: {denied}");
        }
        let unknown = harness.signal(&server, "approver", "00000000-0000-4000-8000-000000000000", "approve", "k1", json!({"approved":true})).await;
        assert_eq!(unknown["code"], "WIRE.NOT_FOUND", "{lang:?}: {unknown}");
        let wrong_signal = harness.signal(&server, "approver", &id, "other", "k1", json!({"approved":true})).await;
        assert_eq!(wrong_signal["code"], "WIRE.NOT_FOUND", "{lang:?}: {wrong_signal}");
        let bad_payload = harness.signal(&server, "approver", &id, "approve", "k1", json!({"approved":"yes"})).await;
        assert_eq!(bad_payload["code"], "WIRE.BAD_VALUE", "{lang:?}: {bad_payload}");
        let extra = harness.signal(&server, "approver", &id, "approve", "k1", json!({"approved":true,"doc":"x"})).await;
        assert_eq!(extra["code"], "WIRE.BAD_VALUE", "{lang:?}: payload cannot override workflow input: {extra}");
        assert_eq!(harness.step_state(&id, "approval").await.as_deref(), Some("WAITING"), "{lang:?}: nothing above changed the wait");
        let no_signal_rows: i64 =
            harness.db.query_one(&format!("SELECT count(*) FROM {}.aip_workflow_signals", harness.schema), &[]).await.unwrap().get(0);
        assert_eq!(no_signal_rows, 0, "{lang:?}");

        let ok = harness.signal(&server, "approver", &id, "approve", "k1", json!({"approved":true})).await;
        assert_eq!(ok["ok"], true, "{lang:?}: {ok}");
        assert_eq!(ok["replayed"], false, "{lang:?}: {ok}");
        let replay = harness.signal(&server, "approver", &id, "approve", "k1", json!({"approved":true})).await;
        assert_eq!(replay["replayed"], true, "{lang:?}: {replay}");
        let mismatch = harness.signal(&server, "approver", &id, "approve", "k1", json!({"approved":false})).await;
        assert_eq!(mismatch["code"], "WIRE.IDEMPOTENCY_MISMATCH", "{lang:?}: {mismatch}");
        let second = harness.signal(&server, "approver", &id, "approve", "k2", json!({"approved":true})).await;
        assert_eq!(second["code"], "WIRE.CONFLICT", "{lang:?}: a different key after the wait was satisfied: {second}");
        wait_state(&harness, &server, &id, "SUCCEEDED", 15).await;
        assert_eq!(harness.result(&server, &id).await["output"], json!({"doc":"slow-doc","approved":true}), "{lang:?}");
        let late = harness.signal(&server, "approver", &id, "approve", "k3", json!({"approved":true})).await;
        assert_eq!(late["code"], "WIRE.NOT_FOUND", "{lang:?}: a finished run accepts no signal: {late}");
        server.shutdown().await.unwrap();
        harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wait_that_times_out_fails_the_step_and_the_run() {
    let _lock = SCHEMA_LOCK.lock().await;
    let harness = Harness::new().await;
    let server = harness.start(WorkerLang::Node, url(), Infrastructure::default()).await;
    let approver: i64 =
        harness.db.query_one(&format!("SELECT actor_id FROM {}.aip_principals WHERE subject='approver'", harness.schema), &[]).await.unwrap().get(0);
    let id = harness.enqueue(&server, "wfShortWait", json!({"approver":approver}), "short").await;
    harness.wait_for_step(&id, "approval", "WAITING", 5).await;
    let status = wait_state(&harness, &server, &id, "FAILED", 20).await;
    assert_eq!(status["run"]["error"], "WIRE.DEADLINE_EXCEEDED", "{status}");
    assert_eq!(harness.step_state(&id, "approval").await.as_deref(), Some("FAILED"));
    let late = harness.signal(&server, "approver", &id, "approve", "late", json!({"approved":true})).await;
    assert_eq!(late["code"], "WIRE.NOT_FOUND", "{late}");
    // A signal sent before the bound wins, even if the sweep looks at the instance later.
    let ok = harness.enqueue(&server, "wfShortWait", json!({"approver":approver}), "short-ok").await;
    harness.wait_for_step(&ok, "approval", "WAITING", 5).await;
    let accepted = harness.signal(&server, "approver", &ok, "approve", "k", json!({"approved":false})).await;
    assert_eq!(accepted["ok"], true, "{accepted}");
    wait_state(&harness, &server, &ok, "SUCCEEDED", 10).await;
    assert_eq!(harness.result(&server, &ok).await["output"], json!({"approved":false}));
    server.shutdown().await.unwrap();
    harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
}

/// A wait survives a restart (its state is a row), and a service started from a changed contract holds the instance: the
/// signal is refused as DEPLOYMENT_CHANGED instead of continuing under a definition that differs from the one accepted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wait_survives_restart_and_a_changed_contract_holds_it() {
    let _lock = SCHEMA_LOCK.lock().await;
    let harness = Harness::new().await;
    let a = harness.start(WorkerLang::Node, url(), Infrastructure::default()).await;
    let id = approval(&harness, &a, "doc", "restart-wait").await;
    harness.wait_for_step(&id, "approval", "WAITING", 15).await;
    a.shutdown().await.unwrap();

    let mut changed = harness.facts.clone();
    changed["operations"]["wfApprove"]["output"] = json!([["doc", "Text", [1, 50]], ["approved", "Bool", null], ["extra", "Bool", null]]);
    let held = harness.start_with(changed, WorkerLang::Node, url(), Infrastructure::default()).await;
    let fp_changed =
        spike_v5_sdk::contract_fingerprint_with_all_extensions(&harness.facts_with_extra_output(), spike_v2_read::id_wire::IdWire::SafeNumber);
    let refused =
        post_as(held.address, "/jobs/signal", &fp_changed, "approver", json!({"id":id,"signal":"approve","key":"k","payload":{"approved":true}}))
            .await;
    assert_eq!(refused["code"], "WIRE.DEPLOYMENT_CHANGED", "{refused}");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(harness.step_state(&id, "approval").await.as_deref(), Some("WAITING"), "a held instance keeps its wait");
    held.shutdown().await.unwrap();

    let b = harness.start(WorkerLang::Node, url(), Infrastructure::default()).await;
    let accepted = harness.signal(&b, "approver", &id, "approve", "k", json!({"approved":true})).await;
    assert_eq!(accepted["ok"], true, "{accepted}");
    wait_state(&harness, &b, &id, "SUCCEEDED", 15).await;
    assert_eq!(harness.result(&b, &id).await["output"], json!({"doc":"doc","approved":true}));
    b.shutdown().await.unwrap();
    harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
}
