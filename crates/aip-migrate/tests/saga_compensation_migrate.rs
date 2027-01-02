//! FLOW-02: what a migration may do to a saga's compensation storage. A declaration or an undo operation that an open compensation
//! row still needs cannot be removed; an idle table is dropped as a reviewed destructive step; a table that is still there when a
//! declaration comes back is reused, never created twice.
use aip_migrate::{apply, init_with_wire, plan, preflight};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_postgres::Client;

const DB: &str = aip_test_support::test_database_url!();
const BASE: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/workflow-saga-base.aip");
const GOLDEN: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/workflow-saga.facts.json");
static NEXT: AtomicU64 = AtomicU64::new(0);

struct OwnedSchema(String);
impl OwnedSchema {
    fn new() -> Self {
        Self(format!("aip_saga_mig_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)))
    }
}
impl Drop for OwnedSchema {
    fn drop(&mut self) {
        let name = self.0.clone();
        std::thread::spawn(move || {
            let _ = std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {name} CASCADE")]).output();
        })
        .join()
        .ok();
    }
}

fn plain() -> Value {
    spike_v1_fixture::load_str(BASE, spike_v1_fixture::Form::A).unwrap().execution
}
fn saga() -> Value {
    let mut facts = plain();
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    facts["operations"]["placeOrder"]["workflow"] = golden["workflow"].clone();
    facts
}

async fn connect() -> Client {
    let (db, connection) = tokio_postgres::connect(DB, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(async move {
        let _ = connection.await;
    });
    db
}

async fn table_exists(db: &Client, schema: &str) -> bool {
    db.query_one("SELECT to_regclass($1) IS NOT NULL", &[&format!("{schema}.aip_workflow_compensations")]).await.unwrap().get(0)
}

/// One run of the saga with one compensation row in `state` whose undo is `operation`.
async fn open_row(db: &Client, schema: &str, state: &str, operation: &str) {
    db.batch_execute(&format!(
        "INSERT INTO {schema}.aip_actors(id) VALUES(1) ON CONFLICT DO NOTHING; \
         INSERT INTO {schema}.aip_jobs(id,owner,actor_id,grant_data,operation,contract_digest,deployment_digest,implementation_digest,input,input_digest,idempotency_key,state,max_attempts,timeout_ms,run_deadline,result_ttl_ms,initial_delay_ms) \
           VALUES('00000000-0000-4000-8000-0000000000a1','o',1,'{{}}','placeOrder','c','d','i','{{}}','x','saga-run','FAILED',1,1000,clock_timestamp()+interval '1 hour',86400000,0); \
         INSERT INTO {schema}.aip_workflows(run_id,operation,contract_digest,deployment_digest,state) VALUES('00000000-0000-4000-8000-0000000000a1','placeOrder','c','d','FAILED'); \
         INSERT INTO {schema}.aip_workflow_compensations(run_id,step,ord,decl,state) \
           VALUES('00000000-0000-4000-8000-0000000000a1','reserve',0,'{{\"operation\":\"{operation}\",\"with\":{{}}}}'::jsonb,'{state}')"
    ))
    .await
    .unwrap();
}

fn reasons(report: &Value) -> String {
    report["changes"]
        .as_array()
        .map(|changes| changes.iter().filter_map(|c| c["reason"].as_str()).collect::<Vec<_>>().join(" | "))
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_the_last_compensate_while_a_compensation_row_is_open_is_refused_and_nothing_is_changed() {
    for state in ["ARMED", "PENDING", "DISPATCHED", "FAILED", "UNKNOWN", "STEP_UNKNOWN"] {
        let schema = OwnedSchema::new();
        init_with_wire(DB, &schema.0, &saga(), "safe").await.unwrap();
        let db = connect().await;
        open_row(&db, &schema.0, state, "releaseStock").await;
        let report = plan(DB, &schema.0, &plain(), &None).await.unwrap();
        assert_eq!(report["blocked"], true, "{state}: {report}");
        assert!(reasons(&report).contains("열린 보상 행 1개"), "{state}: {report}");
        assert!(table_exists(&db, &schema.0).await, "{state}: a plan changes nothing");
        // The refusal is the plan's: apply with its digest must not run it either.
        let digest = report["digest"].as_str().map(str::to_string);
        if let Some(digest) = digest {
            assert!(apply(DB, &schema.0, &plain(), &None, &digest).await.is_err(), "{state}");
        }
        assert!(table_exists(&db, &schema.0).await, "{state}");
        assert_eq!(db.query_one(&format!("SELECT count(*) FROM {}.aip_workflow_compensations", schema.0), &[]).await.unwrap().get::<_, i64>(0), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_the_last_compensate_with_only_finished_rows_drops_the_table_as_a_reviewed_destructive_step() {
    let schema = OwnedSchema::new();
    init_with_wire(DB, &schema.0, &saga(), "safe").await.unwrap();
    let db = connect().await;
    open_row(&db, &schema.0, "SUCCEEDED", "releaseStock").await;
    let report = plan(DB, &schema.0, &plain(), &None).await.unwrap();
    assert_eq!(report["blocked"], false, "{report}");
    assert_eq!(report["requiresReview"], true, "{report}");
    let steps = report["steps"].as_array().unwrap();
    let drops: Vec<&Value> = steps
        .iter()
        .filter(|step| step["sql"].as_str().is_some_and(|sql| sql.contains("DROP TABLE") && sql.contains("aip_workflow_compensations")))
        .collect();
    assert_eq!(drops.len(), 1, "{report}");
    assert_eq!(drops[0]["class"], "Destructive", "{report}");
    assert!(reasons(&report).contains("끝난 보상 기록 1개"), "{report}");
    apply(DB, &schema.0, &plain(), &None, report["digest"].as_str().unwrap()).await.unwrap();
    assert!(!table_exists(&db, &schema.0).await);
    preflight(DB, &schema.0, &plain()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removed_and_re_added_declaration_never_creates_the_table_twice() {
    let schema = OwnedSchema::new();
    init_with_wire(DB, &schema.0, &saga(), "safe").await.unwrap();
    let db = connect().await;
    // Path 1: the declaration goes while the table has no rows, and comes back afterwards.
    let removal = plan(DB, &schema.0, &plain(), &None).await.unwrap();
    apply(DB, &schema.0, &plain(), &None, removal["digest"].as_str().unwrap()).await.unwrap();
    assert!(!table_exists(&db, &schema.0).await);
    let readd = plan(DB, &schema.0, &saga(), &None).await.unwrap();
    assert_eq!(readd["blocked"], false, "{readd}");
    assert_eq!(
        readd["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|step| step["sql"].as_str().is_some_and(|sql| sql.starts_with("CREATE TABLE") && sql.contains("aip_workflow_compensations")))
            .count(),
        1,
        "{readd}"
    );
    apply(DB, &schema.0, &saga(), &None, readd["digest"].as_str().unwrap()).await.unwrap();
    assert!(table_exists(&db, &schema.0).await);
    preflight(DB, &schema.0, &saga()).await.unwrap();

    // Path 2: a table left behind by a build that removed the declaration without dropping it is drift against the recorded
    // definition. The existing structure check refuses to plan over it, so a second CREATE TABLE can never be planned.
    let leftover = OwnedSchema::new();
    init_with_wire(DB, &leftover.0, &plain(), "safe").await.unwrap();
    db.batch_execute(&aip_execution::workflow_compensate::ddl(&leftover.0).unwrap()).await.unwrap();
    assert!(table_exists(&db, &leftover.0).await);
    let refused = plan(DB, &leftover.0, &saga(), &None).await.unwrap_err();
    assert_eq!(refused["code"], "WIRE.SCHEMA_MISMATCH", "{refused}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_or_changing_the_undo_operation_an_open_row_still_needs_is_refused() {
    let schema = OwnedSchema::new();
    init_with_wire(DB, &schema.0, &saga(), "safe").await.unwrap();
    let db = connect().await;
    open_row(&db, &schema.0, "FAILED", "releaseStock").await;

    // The declaration stays on a later step, but the undo operation an open row names is gone from the new definition.
    let mut without_undo = saga();
    without_undo["operations"].as_object_mut().unwrap().remove("releaseStock");
    let steps = without_undo["operations"]["placeOrder"]["workflow"]["steps"].as_array_mut().unwrap();
    steps[0].as_object_mut().unwrap().remove("compensate"); // `reserve` no longer declares it; charge and ship still do
    let report = plan(DB, &schema.0, &without_undo, &None).await.unwrap();
    assert_eq!(report["blocked"], true, "{report}");
    assert!(reasons(&report).contains("releaseStock"), "{report}");

    // Turned into something that is not a plain job: also refused.
    let mut workflow_now = saga();
    workflow_now["operations"]["releaseStock"]["workflow"] = json!({"expireMs": 1000, "failure": "failFast", "steps": [], "result": {}});
    let report = plan(DB, &schema.0, &workflow_now, &None).await.unwrap();
    assert_eq!(report["blocked"], true, "{report}");

    // Nothing open for that operation (its row finished): the same plan is accepted.
    db.execute(&format!("UPDATE {}.aip_workflow_compensations SET state='SUCCEEDED'", schema.0), &[]).await.unwrap();
    let report = plan(DB, &schema.0, &without_undo, &None).await.unwrap();
    assert_eq!(report["blocked"], false, "{report}");

    // An unrelated change is unaffected while a row is open.
    db.execute(&format!("UPDATE {}.aip_workflow_compensations SET state='PENDING'", schema.0), &[]).await.unwrap();
    let mut unrelated = saga();
    unrelated["operations"]["shipOrder"]["deadlineMs"] = json!(45_000);
    let report = plan(DB, &schema.0, &unrelated, &None).await.unwrap();
    assert_eq!(report["blocked"], false, "{report}");
}
