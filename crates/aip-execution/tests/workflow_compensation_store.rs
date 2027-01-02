//! FLOW-02 storage: the compensation table and its store on a real PostgreSQL. The decisions over these rows are the pure unit
//! tests of `aip_execution::workflow_compensate`; the host that drives them is proven in `engine/aip-transport`.
//! Hand-written facts stand in for the compiler: they still pass the fail-closed reader of `Spec::from_facts`.
use aip_execution::workflow::{self, Finish, Inst, Spec, State};
use aip_execution::workflow_compensate::{self as comp, CompState, StepResolution};
use aip_execution::{NewRun, Store, ddl};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_postgres::{Client, NoTls};

const DB: &str = aip_test_support::test_database_url!();
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Db {
    client: Client,
    schema: String,
}

impl Db {
    async fn new() -> Self {
        Self::with_table(true).await
    }
    async fn with_table(compensation: bool) -> Self {
        let schema = format!("aip_wfcomp_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let client = connect().await;
        client.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        client.batch_execute(&ddl(&schema).unwrap()).await.unwrap();
        client.batch_execute(&workflow::ddl(&schema).unwrap()).await.unwrap();
        if compensation {
            client.batch_execute(&comp::ddl(&schema).unwrap()).await.unwrap();
        }
        Self { client, schema }
    }
    fn wf(&self) -> workflow::Store {
        workflow::Store::new(&self.schema).unwrap()
    }
    fn comp(&self) -> comp::Store {
        comp::Store::new(&self.schema).unwrap()
    }
    async fn text(&self, sql: &str) -> Option<String> {
        self.client.query_one(sql, &[]).await.unwrap().get(0)
    }
    async fn states(&self, run: &str) -> Vec<(String, String, Option<String>)> {
        self.client
            .query(
                &format!("SELECT step,state,error FROM {}.aip_workflow_compensations WHERE run_id=$1::text::uuid ORDER BY ord DESC", self.schema),
                &[&run],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| (row.get(0), row.get(1), row.get(2)))
            .collect()
    }
}

async fn connect() -> Client {
    let (client, connection) = tokio_postgres::connect(DB, NoTls).await.expect("connect to local test PostgreSQL");
    tokio::spawn(async move {
        let _ = connection.await;
    });
    client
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

/// `reserve -> charge -> ship -> notify`; everything but `notify` is undone, declared in this order.
fn spec() -> Spec {
    let undo = |operation: &str, reads: Value| json!({"operation": operation, "with": reads});
    let facts = json!({"workflow": {"expireMs": 3_600_000, "failure": "failFast", "steps": [
        {"name":"reserve","after":[],"operation":"reserveStock","with":{"orderId":{"path":["input","orderId"]}},
         "compensate": undo("releaseStock", json!({"orderId":{"path":["input","orderId"]}}))},
        {"name":"charge","after":["reserve"],"operation":"chargeCard","with":{"orderId":{"path":["input","orderId"]}},
         "compensate": undo("refundCard", json!({"chargeId":{"path":["charge","id"]}}))},
        {"name":"ship","after":["charge"],"operation":"shipOrder","with":{},
         "compensate": undo("recallShipment", json!({}))},
        {"name":"notify","after":["ship"],"operation":"notifyUser","with":{}}
    ], "result": {"chargeId":{"path":["charge","id"]}}}});
    Spec::from_facts(&facts).unwrap()
}

fn plain_spec() -> Spec {
    let facts = json!({"workflow": {"expireMs": 3_600_000, "failure": "failFast", "steps": [
        {"name":"reserve","after":[],"operation":"reserveStock","with":{}}], "result": {}}});
    Spec::from_facts(&facts).unwrap()
}

fn start(key: &str) -> NewRun {
    NewRun {
        owner: "owner-1".into(),
        actor: 7,
        grant: json!({"issuer":"https://issuer.example","subject":"s"}),
        operation: "placeOrder".into(),
        contract: "contract-a".into(),
        deployment: "deployment-a".into(),
        implementation: "workflow".into(),
        input: json!({"orderId": 12}),
        key: key.into(),
        timeout_ms: 3_600_000,
        max_attempts: 1,
        ttl_ms: 60_000,
        delay_ms: 0,
        trace_id: None,
    }
}

fn inst(step: &str, state: State, output: Option<Value>) -> Inst {
    Inst { step: step.into(), idx: 0, fan_n: None, state, job_id: Some(uuid_for(step)), output, error: None, wait_expired: false }
}

fn uuid_for(step: &str) -> String {
    let hex: String = step.bytes().map(|byte| format!("{byte:02x}")).collect::<String>() + "00000000000000000000000000000000";
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

/// The run ended as a failed workflow: the parent is terminal, and the rows are decided from the final instances.
async fn fail_run(db: &Db, run: &str, insts: &[Inst], unsettled: &BTreeSet<String>) -> comp::Begun {
    db.wf().finish(&db.client, run, &Finish::Failed("WIRE.JOB_FAILED".into())).await.unwrap();
    db.comp().begin(&db.client, run, insts, unsettled).await.unwrap()
}

#[tokio::test]
async fn accepting_a_saga_arms_one_row_per_compensating_step_with_the_declaration_frozen_and_replay_adds_none() {
    let db = Db::new().await;
    let run = db.wf().start(&db.client, start("k"), &spec()).await.unwrap().id;
    assert_eq!(
        db.states(&run).await,
        [("ship", "ARMED", None), ("charge", "ARMED", None), ("reserve", "ARMED", None)].map(|(a, b, c): (&str, &str, Option<&str>)| (
            a.to_string(),
            b.to_string(),
            c.map(str::to_string)
        )),
        "one row per declared step, in reverse declaration order; notify declares none"
    );
    let replay = db.wf().start(&db.client, start("k"), &spec()).await.unwrap();
    assert!(replay.replayed && replay.id == run);
    assert_eq!(db.states(&run).await.len(), 3, "a replayed start arms nothing twice");
    let decl: Value =
        db.client.query_one(&format!("SELECT decl FROM {}.aip_workflow_compensations WHERE step='charge'", db.schema), &[]).await.unwrap().get(0);
    assert_eq!(decl, json!({"operation":"refundCard","with":{"chargeId":{"path":["charge","id"]}}}), "frozen in the canonical facts form");
    let ord: Vec<i32> = db
        .client
        .query(&format!("SELECT ord FROM {}.aip_workflow_compensations ORDER BY step", db.schema), &[])
        .await
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(ord, [1, 0, 2], "ord is the declaration index (charge, reserve, ship)");
    // A workflow that declares nothing arms nothing, and works without the table's rows.
    let other = db.wf().start(&db.client, start("plain"), &plain_spec()).await.unwrap().id;
    assert!(db.states(&other).await.is_empty());
}

#[tokio::test]
async fn a_deployment_without_the_table_only_fails_a_saga_and_never_a_plain_workflow() {
    let db = Db::with_table(false).await;
    assert!(!db.comp().table_exists(&db.client).await.unwrap());
    let plain = db.wf().start(&db.client, start("plain"), &plain_spec()).await.unwrap();
    assert_eq!(plain.state, "RUNNING", "a workflow without compensation never touches the table");
    db.wf().finish(&db.client, &plain.id, &Finish::Failed("WIRE.JOB_FAILED".into())).await.unwrap();
    // A saga into a schema that was never given the table fails loudly at acceptance; nothing is half-accepted.
    let mut tx_client = connect().await;
    let tx = tx_client.transaction().await.unwrap();
    assert!(db.wf().start(&tx, start("saga"), &spec()).await.is_err());
    drop(tx);
    assert_eq!(db.text(&format!("SELECT count(*)::text FROM {}.aip_jobs WHERE idempotency_key='saga'", db.schema)).await.as_deref(), Some("0"));
    let with_table = Db::new().await;
    assert!(with_table.comp().table_exists(&with_table.client).await.unwrap());
}

#[tokio::test]
async fn success_removes_the_armed_rows_and_leaves_no_residue() {
    let db = Db::new().await;
    let run = db.wf().start(&db.client, start("ok"), &spec()).await.unwrap().id;
    assert_eq!(db.comp().disarm(&db.client, &run).await.unwrap(), 3);
    assert!(db.states(&run).await.is_empty());
    assert_eq!(db.comp().disarm(&db.client, &run).await.unwrap(), 0, "idempotent");
    assert!(db.comp().status(&db.client, &run, "owner-1").await.unwrap().is_none());
}

#[tokio::test]
async fn the_end_of_the_run_decides_each_armed_row_from_the_final_instances() {
    let db = Db::new().await;
    let run = db.wf().start(&db.client, start("v"), &spec()).await.unwrap().id;
    // reserve succeeded, charge outcome unknown, ship never reached.
    let insts = [
        inst("reserve", State::Succeeded, Some(json!({}))),
        inst("charge", State::Unknown, None),
        inst("ship", State::Skipped, None),
        inst("notify", State::Skipped, None),
    ];
    let begun = fail_run(&db, &run, &insts, &BTreeSet::new()).await;
    assert_eq!(begun, comp::Begun { pending: 1, step_unknown: 1, skipped: 1 });
    assert_eq!(
        db.states(&run).await,
        [("ship", "SKIPPED", Some("not_reached")), ("charge", "STEP_UNKNOWN", None), ("reserve", "PENDING", None)]
            .map(|(a, b, c): (&str, &str, Option<&str>)| (a.to_string(), b.to_string(), c.map(str::to_string)))
    );
    let rows = db.comp().rows(&db.client, &run).await.unwrap();
    let charge = rows.iter().find(|row| row.step == "charge").unwrap();
    assert_eq!(charge.step_job_id, Some(uuid_for("charge")), "the forward child is the operator's evidence");
    assert_eq!(comp::compensation_plan(&rows), comp::CompPlan::Halted { step: "charge".into(), halt: comp::Halt::StepUnknown });
    // Begin is decided once: a second call (a replayed finish) changes nothing.
    assert_eq!(db.comp().begin(&db.client, &run, &[inst("reserve", State::Failed, None)], &BTreeSet::new()).await.unwrap(), comp::Begun::default());
    assert_eq!(db.states(&run).await[2], ("reserve".into(), "PENDING".into(), None));
}

#[tokio::test]
async fn a_succeeded_step_with_an_unresolved_effect_is_treated_as_unknown_not_undone_on_a_guess() {
    let db = Db::new().await;
    let run = db.wf().start(&db.client, start("u"), &spec()).await.unwrap().id;
    let insts = [
        inst("reserve", State::Succeeded, Some(json!({}))),
        inst("charge", State::Succeeded, Some(json!({"id":"ch"}))),
        inst("ship", State::Failed, None),
    ];
    let unsettled = BTreeSet::from([uuid_for("charge")]);
    let begun = fail_run(&db, &run, &insts, &unsettled).await;
    assert_eq!(begun, comp::Begun { pending: 1, step_unknown: 1, skipped: 1 });
    assert_eq!(db.states(&run).await[0], ("ship".into(), "SKIPPED".into(), Some("step_failed".into())));
    assert_eq!(db.states(&run).await[1].1, "STEP_UNKNOWN");
}

#[tokio::test]
async fn the_database_allows_one_running_compensation_per_run() {
    let db = Db::new().await;
    let run = db.wf().start(&db.client, start("one"), &spec()).await.unwrap().id;
    let all = [
        inst("reserve", State::Succeeded, Some(json!({}))),
        inst("charge", State::Succeeded, Some(json!({"id":"c"}))),
        inst("ship", State::Succeeded, Some(json!({}))),
    ];
    assert_eq!(fail_run(&db, &run, &all, &BTreeSet::new()).await.pending, 3);
    assert!(db.comp().dispatched(&db.client, &run, "ship", &uuid_for("ship-undo")).await.unwrap());
    let second = db.comp().dispatched(&db.client, &run, "charge", &uuid_for("charge-undo")).await;
    assert!(second.is_err(), "the partial unique index refuses a second DISPATCHED row: {second:?}");
    assert_eq!(db.states(&run).await[1], ("charge".into(), "PENDING".into(), None), "the refused row is untouched");
    // Another run may run its own compensation at the same time.
    let other = db.wf().start(&db.client, start("two"), &spec()).await.unwrap().id;
    assert_eq!(fail_run(&db, &other, &all, &BTreeSet::new()).await.pending, 3);
    assert!(db.comp().dispatched(&db.client, &other, "ship", &uuid_for("other-undo")).await.unwrap());
    // Transitions are guarded by the state they expect: a replayed move changes nothing.
    assert!(db.comp().mark(&db.client, &run, "ship", &[CompState::Dispatched], CompState::Succeeded, None).await.unwrap());
    assert!(!db.comp().mark(&db.client, &run, "ship", &[CompState::Dispatched], CompState::Failed, Some("late")).await.unwrap());
    assert_eq!(db.states(&run).await[0].1, "SUCCEEDED");
    assert!(db.comp().dispatched(&db.client, &run, "charge", &uuid_for("charge-undo")).await.unwrap());
}

/// A second connection for the lock test: its transaction holds the run lock until it ends.
struct Second(Client);
impl Second {
    async fn new() -> Self {
        Self(connect().await)
    }
    async fn tx(&mut self) -> tokio_postgres::Transaction<'_> {
        self.0.transaction().await.unwrap()
    }
}

#[tokio::test]
async fn a_run_with_due_work_is_locked_to_one_sweeper_and_a_halted_run_is_not_due() {
    let db = Db::new().await;
    let run = db.wf().start(&db.client, start("lock"), &spec()).await.unwrap().id;
    assert!(db.comp().lock_due_run(&db.client).await.unwrap().is_none(), "an accepted run is not due (its rows are only armed)");
    let all = [
        inst("reserve", State::Succeeded, Some(json!({}))),
        inst("charge", State::Succeeded, Some(json!({"id":"c"}))),
        inst("ship", State::Succeeded, Some(json!({}))),
    ];
    // The workflow is still ACTIVE: even after an early decision nothing is picked up before the run ends.
    db.comp().begin(&db.client, &run, &all, &BTreeSet::new()).await.unwrap();
    assert!(db.comp().lock_due_run(&db.client).await.unwrap().is_none(), "an ACTIVE workflow is never a compensation run");
    db.wf().finish(&db.client, &run, &Finish::Failed("WIRE.JOB_FAILED".into())).await.unwrap();
    let (mut a, mut b) = (Second::new().await, Second::new().await);
    let first = a.tx().await;
    let due = db.comp().lock_due_run(&first).await.unwrap().expect("due at once after the run ended");
    assert_eq!((due.run_id.as_str(), due.operation.as_str(), due.owner.as_str(), due.actor), (run.as_str(), "placeOrder", "owner-1", 7));
    assert!(due.payload_live);
    assert_eq!(due.input, json!({"orderId": 12}));
    let second = b.tx().await;
    assert!(db.comp().lock_due_run(&second).await.unwrap().is_none(), "another service instance skips a locked run");
    second.rollback().await.unwrap();
    db.comp().clear_due(&first, &run).await.unwrap();
    first.commit().await.unwrap();
    assert!(db.comp().lock_due_run(&db.client).await.unwrap().is_none(), "a halted run is not due until something wakes it");
    db.comp().wake(&db.client, &run).await.unwrap();
    assert!(db.comp().lock_due_run(&db.client).await.unwrap().is_some());
    db.comp().defer_due(&db.client, &run, 60_000).await.unwrap();
    assert!(db.comp().lock_due_run(&db.client).await.unwrap().is_none(), "deferred into the future");
}

#[tokio::test]
async fn the_parent_keeps_its_payload_while_an_undo_is_pending_and_gets_its_result_window_back_afterwards() {
    let db = Db::new().await;
    let jobs = Store::new(&db.schema).unwrap();
    let run = db.wf().start(&db.client, start("ret"), &spec()).await.unwrap().id;
    db.wf().set_state(&db.client, &run, "reserve", 0, State::Succeeded, None, Some(&json!({"holdId":"h1"})), None).await.unwrap();
    let insts = [inst("reserve", State::Succeeded, Some(json!({"holdId":"h1"}))), inst("charge", State::Failed, None)];
    let begun = fail_run(&db, &run, &insts, &BTreeSet::new()).await;
    assert_eq!(begun.pending, 1);
    assert_eq!(
        db.text(&format!("SELECT (result_expires_at IS NULL)::text FROM {}.aip_jobs WHERE id='{run}'::uuid", db.schema)).await.as_deref(),
        Some("true")
    );
    // The generic payload expiry ignores a parent without an expiry: grant, input and step outputs stay.
    jobs.expire_payloads(&db.client).await.unwrap();
    db.wf().expire_payloads(&db.client).await.unwrap();
    assert_eq!(
        db.text(&format!("SELECT (grant_data<>'{{}}'::jsonb AND input<>'{{}}'::jsonb)::text FROM {}.aip_jobs WHERE id='{run}'::uuid", db.schema))
            .await
            .as_deref(),
        Some("true")
    );
    assert_eq!(db.text(&format!("SELECT count(*)::text FROM {}.aip_workflow_steps WHERE output IS NOT NULL", db.schema)).await.as_deref(), Some("1"));
    // The status of the failed parent still answers, with its error and without an expiry.
    let status = jobs.status(&db.client, &run, "owner-1").await.unwrap().unwrap();
    assert_eq!((status.state.as_str(), status.error.as_deref(), status.output), ("FAILED", Some("WIRE.JOB_FAILED"), None));
    // The window comes back only when every row is finished.
    assert!(!db.comp().finalize(&db.client, &run).await.unwrap(), "a pending row keeps the payload");
    assert!(db.comp().dispatched(&db.client, &run, "reserve", &uuid_for("undo")).await.unwrap());
    assert!(!db.comp().finalize(&db.client, &run).await.unwrap(), "a running row keeps the payload");
    db.comp().mark(&db.client, &run, "reserve", &[CompState::Dispatched], CompState::Succeeded, None).await.unwrap();
    assert!(db.comp().finalize(&db.client, &run).await.unwrap());
    assert_eq!(
        db.text(&format!(
            "SELECT (result_expires_at>clock_timestamp()+interval '30 seconds')::text FROM {}.aip_jobs WHERE id='{run}'::uuid",
            db.schema
        ))
        .await
        .as_deref(),
        Some("true")
    );
    assert!(!db.comp().finalize(&db.client, &run).await.unwrap(), "restored once");
    // From here on the normal expiry applies.
    db.client
        .batch_execute(&format!("UPDATE {}.aip_jobs SET result_expires_at=now()-interval '1 second' WHERE id='{run}'::uuid", db.schema))
        .await
        .unwrap();
    jobs.expire_payloads(&db.client).await.unwrap();
    db.wf().expire_payloads(&db.client).await.unwrap();
    assert_eq!(
        db.text(&format!("SELECT (grant_data='{{}}'::jsonb)::text FROM {}.aip_jobs WHERE id='{run}'::uuid", db.schema)).await.as_deref(),
        Some("true")
    );
    assert_eq!(db.text(&format!("SELECT count(*)::text FROM {}.aip_workflow_steps WHERE output IS NOT NULL", db.schema)).await.as_deref(), Some("0"));
    // A run whose undo has nothing to do never had its window touched.
    let idle = db.wf().start(&db.client, start("idle"), &spec()).await.unwrap().id;
    let begun = fail_run(&db, &idle, &[inst("reserve", State::Failed, None)], &BTreeSet::new()).await;
    assert_eq!((begun.pending, begun.step_unknown, begun.skipped), (0, 0, 3));
    assert_eq!(
        db.text(&format!("SELECT (result_expires_at IS NOT NULL)::text FROM {}.aip_jobs WHERE id='{idle}'::uuid", db.schema)).await.as_deref(),
        Some("true")
    );
}

#[tokio::test]
async fn operator_primitives_settle_waive_and_hold_only_what_they_may() {
    let db = Db::new().await;
    let run = db.wf().start(&db.client, start("op"), &spec()).await.unwrap().id;
    let insts =
        [inst("reserve", State::Succeeded, Some(json!({}))), inst("charge", State::Unknown, None), inst("ship", State::Succeeded, Some(json!({})))];
    fail_run(&db, &run, &insts, &BTreeSet::new()).await;
    let comp = db.comp();
    // Only a STEP_UNKNOWN row can be settled, and only once.
    assert!(!comp.resolve_step_unknown(&db.client, &run, "ship", &StepResolution::NotApplied, "ops", "n").await.unwrap());
    assert!(
        comp.resolve_step_unknown(
            &db.client,
            &run,
            "charge",
            &StepResolution::Applied { own_output: Some(json!({"id":"ch_9"})) },
            "ops",
            "settled applied"
        )
        .await
        .unwrap()
    );
    assert!(!comp.resolve_step_unknown(&db.client, &run, "charge", &StepResolution::NotApplied, "ops", "n").await.unwrap());
    let rows = comp.rows(&db.client, &run).await.unwrap();
    let charge = rows.iter().find(|row| row.step == "charge").unwrap();
    assert_eq!((charge.state, charge.own_output.clone()), (CompState::Pending, Some(json!({"id":"ch_9"}))));
    let row: (String, String) = {
        let r = db
            .client
            .query_one(&format!("SELECT resolved_by,resolution FROM {}.aip_workflow_compensations WHERE step='charge'", db.schema), &[])
            .await
            .unwrap();
        (r.get(0), r.get(1))
    };
    assert_eq!(row, ("ops".into(), "settled applied".into()));
    // A hold keeps the head PENDING and out of the sweep until it is waived.
    comp.set_hold(&db.client, &run, "ship", comp::HOLD_UNAUTHENTICATED).await.unwrap();
    let rows = comp.rows(&db.client, &run).await.unwrap();
    assert_eq!(
        comp::compensation_plan(&rows),
        comp::CompPlan::Halted { step: "ship".into(), halt: comp::Halt::Held(comp::HOLD_UNAUTHENTICATED.into()) }
    );
    assert!(
        !comp.waive(&db.client, &run, "charge", "ops", "not the head but also not held").await.unwrap(),
        "a pending row without a hold is not waivable"
    );
    assert!(comp.waive(&db.client, &run, "ship", "ops", "handled by hand").await.unwrap());
    assert!(!comp.waive(&db.client, &run, "ship", "ops", "twice").await.unwrap());
    assert_eq!(db.states(&run).await[0].1, "WAIVED");
    // A running row cannot be waived.
    assert!(comp.dispatched(&db.client, &run, "charge", &uuid_for("charge-undo")).await.unwrap());
    assert!(!comp.waive(&db.client, &run, "charge", "ops", "running").await.unwrap());
}

#[tokio::test]
async fn settling_or_waiving_the_last_open_row_restores_the_result_window_without_any_sweep() {
    let db = Db::new().await;
    let comp = db.comp();
    let expiry_is_null = |run: String| {
        let db = &db;
        async move {
            db.text(&format!("SELECT (result_expires_at IS NULL)::text FROM {}.aip_jobs WHERE id='{run}'::uuid", db.schema)).await.as_deref()
                == Some("true")
        }
    };
    // Waive: reserve is the only row with work (charge failed, ship succeeded and nothing else ran).
    let waived = db.wf().start(&db.client, start("w"), &spec()).await.unwrap().id;
    fail_run(&db, &waived, &[inst("reserve", State::Succeeded, Some(json!({}))), inst("charge", State::Failed, None)], &BTreeSet::new()).await;
    assert!(expiry_is_null(waived.clone()).await);
    assert!(comp.dispatched(&db.client, &waived, "reserve", &uuid_for("w-undo")).await.unwrap());
    comp.mark(&db.client, &waived, "reserve", &[CompState::Dispatched], CompState::Failed, Some("WIRE.JOB_FAILED")).await.unwrap();
    assert!(expiry_is_null(waived.clone()).await, "a failed undo keeps the payload");
    assert!(comp.waive(&db.client, &waived, "reserve", "ops", "by hand").await.unwrap());
    assert!(!expiry_is_null(waived.clone()).await, "nothing is due after the last waive, so the waive itself gives the window back");

    // NotApplied on the last unknown step ends the undo the same way.
    let settled = db.wf().start(&db.client, start("s"), &spec()).await.unwrap().id;
    fail_run(&db, &settled, &[inst("reserve", State::Unknown, None), inst("charge", State::Failed, None)], &BTreeSet::new()).await;
    assert!(expiry_is_null(settled.clone()).await);
    assert!(comp.resolve_step_unknown(&db.client, &settled, "reserve", &StepResolution::NotApplied, "ops", "n").await.unwrap());
    assert!(!expiry_is_null(settled.clone()).await);

    // While another row still has work the window stays closed.
    let open = db.wf().start(&db.client, start("o"), &spec()).await.unwrap().id;
    fail_run(&db, &open, &[inst("reserve", State::Succeeded, Some(json!({}))), inst("charge", State::Unknown, None)], &BTreeSet::new()).await;
    assert!(comp.waive(&db.client, &open, "charge", "ops", "by hand").await.unwrap());
    assert!(expiry_is_null(open).await, "reserve is still to be undone");
}

#[tokio::test]
async fn the_operator_reads_open_runs_without_a_lock_and_a_row_that_never_got_a_job_is_dispatched_again() {
    let db = Db::new().await;
    let comp = db.comp();
    let idle = db.wf().start(&db.client, start("i"), &spec()).await.unwrap().id;
    let busy = db.wf().start(&db.client, start("b"), &spec()).await.unwrap().id;
    let quiet = db.wf().start(&db.client, start("q"), &spec()).await.unwrap().id;
    // A running workflow has only armed rows: it is not an undo yet.
    assert!(comp.open_runs(&db.client, 10, None).await.unwrap().is_empty());
    assert_eq!(comp.run_info(&db.client, &idle).await.unwrap().unwrap().state, "ACTIVE");
    fail_run(&db, &busy, &[inst("reserve", State::Succeeded, Some(json!({})))], &BTreeSet::new()).await;
    fail_run(&db, &quiet, &[inst("reserve", State::Failed, None)], &BTreeSet::new()).await;
    assert_eq!(comp.open_runs(&db.client, 10, None).await.unwrap(), [busy.clone()], "finished and skipped-only runs are not open");
    assert!(comp.open_runs(&db.client, 0, None).await.unwrap().is_empty());
    let info = comp.lock_run(&db.client, &busy).await.unwrap().unwrap();
    assert_eq!((info.operation.as_str(), info.state.as_str(), info.owner.as_str(), info.payload_live), ("placeOrder", "FAILED", "owner-1", true));
    assert!(comp.lock_run(&db.client, &uuid_for("missing")).await.unwrap().is_none());

    // A row that failed before its job existed goes back to PENDING; one that has a job never does.
    comp.mark(&db.client, &busy, "reserve", &[CompState::Pending], CompState::Failed, Some("WIRE.NOT_EXPOSED")).await.unwrap();
    assert!(comp.retry_dispatch(&db.client, &busy, "reserve").await.unwrap());
    let row = comp.rows(&db.client, &busy).await.unwrap().into_iter().find(|row| row.step == "reserve").unwrap();
    assert_eq!((row.state, row.error), (CompState::Pending, None));
    assert!(comp.lock_due_run(&db.client).await.unwrap().is_some_and(|due| due.run_id == busy));
    assert!(!comp.retry_dispatch(&db.client, &busy, "reserve").await.unwrap(), "only a FAILED row");
    assert!(comp.dispatched(&db.client, &busy, "reserve", &uuid_for("undo")).await.unwrap());
    comp.mark(&db.client, &busy, "reserve", &[CompState::Dispatched], CompState::Failed, Some("WIRE.JOB_FAILED")).await.unwrap();
    assert!(!comp.retry_dispatch(&db.client, &busy, "reserve").await.unwrap(), "a row with a job is redriven, never replaced");
}

#[tokio::test]
async fn status_is_the_owners_and_only_after_the_run_has_ended() {
    let db = Db::new().await;
    let run = db.wf().start(&db.client, start("st"), &spec()).await.unwrap().id;
    assert!(db.comp().status(&db.client, &run, "owner-1").await.unwrap().is_none(), "an active run has no compensation section");
    let insts = [inst("reserve", State::Succeeded, Some(json!({}))), inst("charge", State::Failed, None)];
    fail_run(&db, &run, &insts, &BTreeSet::new()).await;
    let section = db.comp().status(&db.client, &run, "owner-1").await.unwrap().unwrap();
    assert_eq!(section["state"], "RUNNING");
    assert_eq!(
        section["steps"].as_array().unwrap().iter().map(|s| (s["step"].as_str().unwrap(), s["state"].as_str().unwrap())).collect::<Vec<_>>(),
        [("ship", "SKIPPED"), ("charge", "SKIPPED"), ("reserve", "PENDING")]
    );
    assert!(db.comp().status(&db.client, &run, "someone-else").await.unwrap().is_none(), "another owner sees nothing");
    assert!(db.comp().status(&db.client, "00000000-0000-0000-0000-000000000000", "owner-1").await.unwrap().is_none());
}

#[tokio::test]
async fn compensation_rows_go_with_their_run() {
    let db = Db::new().await;
    let run = db.wf().start(&db.client, start("gone"), &spec()).await.unwrap().id;
    assert_eq!(db.states(&run).await.len(), 3);
    db.client.batch_execute(&format!("DELETE FROM {}.aip_jobs WHERE id='{run}'::uuid", db.schema)).await.unwrap();
    assert_eq!(db.text(&format!("SELECT count(*)::text FROM {}.aip_workflow_compensations", db.schema)).await.as_deref(), Some("0"));
    let other = db.wf().start(&db.client, start("check"), &spec()).await.unwrap().id;
    let bad =
        db.client.batch_execute(&format!("UPDATE {}.aip_workflow_compensations SET state='BOGUS' WHERE run_id='{other}'::uuid", db.schema)).await;
    assert!(bad.is_err(), "the state CHECK keeps the public vocabulary closed");
    // The existing step-state CHECK is untouched by this feature.
    let steps =
        db.client.batch_execute(&format!("UPDATE {}.aip_workflow_steps SET state='STEP_UNKNOWN' WHERE run_id='{other}'::uuid", db.schema)).await;
    assert!(steps.is_err());
}

// ---------------------------------------------------------------------------------------------------------------------
// Review fixes (M1, M2, L1, L3, L8)
// ---------------------------------------------------------------------------------------------------------------------

/// A forward step that declares no undo and whose outcome is unknown still stops the walk: its guard row sorts ahead of every declared
/// row, is never dispatchable, and only an operator's evidence (or a waive) resolves it. An `each` instance is a guard row of its own.
#[tokio::test]
async fn an_unknown_step_without_an_undo_halts_the_walk_before_anything_is_dispatched_until_an_operator_resolves_it() {
    let db = Db::new().await;
    let run = db.wf().start(&db.client, start("g"), &spec()).await.unwrap().id;
    let mut fan = inst("fan", State::Unknown, None);
    fan.idx = 2;
    fan.fan_n = Some(3);
    let insts = [
        inst("reserve", State::Succeeded, Some(json!({}))),
        inst("charge", State::Succeeded, Some(json!({"id":"c"}))),
        inst("ship", State::Succeeded, Some(json!({}))),
        inst("notify", State::Unknown, None),
        fan,
    ];
    let begun = fail_run(&db, &run, &insts, &BTreeSet::new()).await;
    assert_eq!(begun, comp::Begun { pending: 3, step_unknown: 2, skipped: 0 });
    let rows = db.comp().rows(&db.client, &run).await.unwrap();
    assert_eq!(
        rows.iter().map(|row| (row.step.as_str(), row.state, row.guard)).collect::<Vec<_>>(),
        [
            ("notify", CompState::StepUnknown, true),
            ("fan#2", CompState::StepUnknown, true),
            ("ship", CompState::Pending, false),
            ("charge", CompState::Pending, false),
            ("reserve", CompState::Pending, false),
        ]
    );
    assert_eq!(rows[0].step_job_id, Some(uuid_for("notify")), "the forward child is the operator's evidence");
    assert!(rows[0].decl.is_none(), "a guard row has no declaration, so it can never be dispatched");
    assert_eq!(comp::compensation_plan(&rows), comp::CompPlan::Halted { step: "notify".into(), halt: comp::Halt::StepUnknown });
    assert_eq!(comp::status_section(&rows)["reason"], "UNKNOWN");
    // Evidence: not applied -> skipped. Applied -> skipped too (the definition declared no undo), with its own reason.
    let comp = db.comp();
    assert!(comp.resolve_step_unknown(&db.client, &run, "notify", &StepResolution::NotApplied, "ops", "n").await.unwrap());
    assert!(
        comp.resolve_step_unknown(&db.client, &run, "fan#2", &StepResolution::Applied { own_output: Some(json!({"x": 1})) }, "ops", "a")
            .await
            .unwrap()
    );
    let rows = comp.rows(&db.client, &run).await.unwrap();
    assert_eq!(
        rows.iter().take(2).map(|row| (row.step.as_str(), row.state, row.error.as_deref(), row.own_output.clone())).collect::<Vec<_>>(),
        [("notify", CompState::Skipped, Some("settled_not_applied"), None), ("fan#2", CompState::Skipped, Some(comp::SETTLED_APPLIED_NO_UNDO), None)]
    );
    assert_eq!(comp::compensation_plan(&rows), comp::CompPlan::Dispatch("ship".into()), "now the declared rows walk in reverse order");
    // A replayed finish adds no second guard row.
    assert_eq!(db.comp().begin(&db.client, &run, &insts, &BTreeSet::new()).await.unwrap().step_unknown, 0);
    assert_eq!(db.states(&run).await.len(), 5);
}

/// A finished step that still carries an unresolved effect is unknown whatever its state (succeeded, failed, cancelled), declared undo
/// or not, and whether or not it has one.
#[tokio::test]
async fn a_finished_step_with_an_unresolved_effect_is_unknown_in_every_terminal_state() {
    let db = Db::new().await;
    let run = db.wf().start(&db.client, start("fin"), &spec()).await.unwrap().id;
    let insts = [
        inst("reserve", State::Succeeded, Some(json!({}))),
        inst("charge", State::Failed, None),
        inst("ship", State::Cancelled, None),
        inst("notify", State::Failed, None),
    ];
    let unsettled = BTreeSet::from([uuid_for("charge"), uuid_for("ship"), uuid_for("notify")]);
    let begun = fail_run(&db, &run, &insts, &unsettled).await;
    assert_eq!(begun, comp::Begun { pending: 1, step_unknown: 3, skipped: 0 });
    let states: Vec<_> = db.states(&run).await.into_iter().map(|(step, state, _)| (step, state)).collect();
    assert_eq!(
        states,
        [("notify", "STEP_UNKNOWN"), ("ship", "STEP_UNKNOWN"), ("charge", "STEP_UNKNOWN"), ("reserve", "PENDING")]
            .map(|(a, b)| (a.to_string(), b.to_string()))
    );
}

/// M2: an outcome of the unknown class (`WIRE.EFFECT_UNKNOWN` and its kin) stays unresolved after the job's result window for a
/// compensation decision. The generic predicate forgives it then; a pruned receipt (no result at all) is forgiven by both.
#[tokio::test]
async fn an_unknown_class_outcome_is_still_unknown_after_the_result_window_for_a_compensation_decision() {
    let db = Db::new().await;
    let run = db.wf().start(&db.client, start("m2"), &spec()).await.unwrap().id;
    // The journal of the application schema (the store-level schema of this file does not build it).
    db.client
        .batch_execute(&format!(
            "CREATE TABLE {s}.aip_effects (run_id uuid NOT NULL REFERENCES {s}.aip_jobs(id), effect_key text NOT NULL, request_digest text NOT NULL, state text NOT NULL CHECK(state IN ('PENDING','SUCCEEDED','UNKNOWN','FAILED')), result jsonb, PRIMARY KEY(run_id,effect_key))",
            s = db.schema
        ))
        .await
        .unwrap();
    let past = |sql: String| {
        let db = &db;
        async move { db.client.batch_execute(&sql).await.unwrap() }
    };
    past(format!("UPDATE {}.aip_jobs SET result_expires_at=clock_timestamp()-interval '1 hour' WHERE id='{run}'::uuid", db.schema)).await;
    let effect = |key: &str, state: &str, result: &str| {
        format!(
            "INSERT INTO {}.aip_effects(run_id,effect_key,request_digest,state,result) VALUES('{run}'::uuid,'{key}','d','{state}',{result})",
            db.schema
        )
    };
    async fn generic(db: &Db, run: &str) -> String {
        let sql = format!(
            "SELECT count(*)::text FROM {s}.aip_effects e JOIN {s}.aip_jobs j ON j.id=e.run_id WHERE e.run_id='{run}'::uuid AND {}",
            aip_execution::durable_lifecycle::PG_UNSETTLED_EFFECT,
            s = db.schema
        );
        db.text(&sql).await.unwrap()
    }
    async fn strict(db: &Db, run: &str) -> usize {
        db.comp().unsettled_jobs(&db.client, &[run.to_string()], None).await.unwrap().len()
    }
    // A pruned receipt after the window is resolved for both.
    past(effect("pruned", "FAILED", "NULL")).await;
    assert_eq!((generic(&db, &run).await.as_str(), strict(&db, &run).await), ("0", 0));
    for code in ["WIRE.EFFECT_UNKNOWN", "WIRE.COMMIT_UNKNOWN", "WIRE.CANCELLATION_UNCONFIRMED"] {
        past(format!("DELETE FROM {}.aip_effects", db.schema)).await;
        past(effect("k", "FAILED", &format!("'{{\"code\":\"{code}\"}}'::jsonb"))).await;
        assert_eq!(generic(&db, &run).await, "0", "{code}: the generic predicate forgives it after the window");
        assert_eq!(strict(&db, &run).await, 1, "{code}: a compensation never does");
    }
    // A settled outcome (a known code) is resolved for both, in the window or not.
    past(format!("DELETE FROM {}.aip_effects", db.schema)).await;
    past(effect("k", "FAILED", "'{\"code\":\"WIRE.PROVIDER_REFUSED\"}'::jsonb")).await;
    assert_eq!((generic(&db, &run).await.as_str(), strict(&db, &run).await), ("0", 0));
    // Inside the window nothing changes for either.
    past(format!("UPDATE {}.aip_jobs SET result_expires_at=clock_timestamp()+interval '1 hour' WHERE id='{run}'::uuid", db.schema)).await;
    past(format!("DELETE FROM {}.aip_effects", db.schema)).await;
    past(effect("k", "FAILED", "'{\"code\":\"WIRE.EFFECT_UNKNOWN\"}'::jsonb")).await;
    assert_eq!((generic(&db, &run).await.as_str(), strict(&db, &run).await), ("1", 1));
    // An effect that never resolved is unresolved for both, window or not.
    past(format!("UPDATE {}.aip_jobs SET result_expires_at=clock_timestamp()-interval '1 hour' WHERE id='{run}'::uuid", db.schema)).await;
    past(format!("DELETE FROM {}.aip_effects", db.schema)).await;
    past(effect("k", "UNKNOWN", "NULL")).await;
    assert_eq!((generic(&db, &run).await.as_str(), strict(&db, &run).await), ("1", 1));
}

/// L1: a row whose compensating job (or forward job) was put back in flight by a plain `jobs retry` cannot be waived: the job is about
/// to act, so "handled by hand" would be false.
#[tokio::test]
async fn waive_is_refused_while_the_rows_job_is_queued_or_running() {
    let db = Db::new().await;
    let comp = db.comp();
    let run = db.wf().start(&db.client, start("l1"), &spec()).await.unwrap().id;
    fail_run(&db, &run, &[inst("reserve", State::Succeeded, Some(json!({}))), inst("charge", State::Unknown, None)], &BTreeSet::new()).await;
    // The forward child of the unknown step: put it in flight.
    let forward = uuid_for("charge");
    db.client
        .batch_execute(&format!(
            "INSERT INTO {s}.aip_jobs(id,owner,actor_id,grant_data,operation,contract_digest,deployment_digest,implementation_digest,input,input_digest,idempotency_key,state,max_attempts,timeout_ms,run_deadline,result_ttl_ms,initial_delay_ms) \
             VALUES('{forward}','owner-1',7,'{{}}','chargeCard','c','d','i','{{}}','x','fwd','QUEUED',3,1000,clock_timestamp()+interval '1 hour',86400000,0)",
            s = db.schema
        ))
        .await
        .unwrap();
    for state in ["QUEUED", "RUNNING", "CANCEL_REQUESTED"] {
        db.client.batch_execute(&format!("UPDATE {}.aip_jobs SET state='{state}' WHERE id='{forward}'::uuid", db.schema)).await.unwrap();
        assert!(!comp.waive(&db.client, &run, "charge", "ops", "by hand").await.unwrap(), "forward job {state}");
    }
    db.client.batch_execute(&format!("UPDATE {}.aip_jobs SET state='FAILED' WHERE id='{forward}'::uuid", db.schema)).await.unwrap();
    assert!(comp.waive(&db.client, &run, "charge", "ops", "by hand").await.unwrap(), "a finished job does not stand in the way");

    // The compensating job of a failed row.
    let undo = uuid_for("reserve-undo");
    db.client
        .batch_execute(&format!(
            "INSERT INTO {s}.aip_jobs(id,owner,actor_id,grant_data,operation,contract_digest,deployment_digest,implementation_digest,input,input_digest,idempotency_key,state,max_attempts,timeout_ms,run_deadline,result_ttl_ms,initial_delay_ms) \
             VALUES('{undo}','owner-1',7,'{{}}','releaseStock','c','d','i','{{}}','x','wf:{run}:reserve:c','FAILED',3,1000,clock_timestamp()+interval '1 hour',86400000,0)",
            s = db.schema
        ))
        .await
        .unwrap();
    assert!(comp.dispatched(&db.client, &run, "reserve", &undo).await.unwrap());
    comp.mark(&db.client, &run, "reserve", &[CompState::Dispatched], CompState::Failed, Some("WIRE.JOB_FAILED")).await.unwrap();
    db.client.batch_execute(&format!("UPDATE {}.aip_jobs SET state='QUEUED' WHERE id='{undo}'::uuid", db.schema)).await.unwrap();
    assert!(!comp.waive(&db.client, &run, "reserve", "ops", "by hand").await.unwrap(), "the undo job was redriven: it is about to act");
    db.client.batch_execute(&format!("UPDATE {}.aip_jobs SET state='FAILED' WHERE id='{undo}'::uuid", db.schema)).await.unwrap();
    assert!(comp.waive(&db.client, &run, "reserve", "ops", "by hand").await.unwrap());
}

/// L3: the listing filters by the head row in SQL and pages there, with one more row than asked telling `truncated`.
#[tokio::test]
async fn open_runs_filter_on_the_head_row_in_sql() {
    let db = Db::new().await;
    let comp = db.comp();
    let mut halted = vec![];
    for key in ["h1", "h2"] {
        let run = db.wf().start(&db.client, start(key), &spec()).await.unwrap().id;
        fail_run(&db, &run, &[inst("reserve", State::Succeeded, Some(json!({}))), inst("charge", State::Unknown, None)], &BTreeSet::new()).await;
        halted.push(run);
    }
    let running = db.wf().start(&db.client, start("r1"), &spec()).await.unwrap().id;
    fail_run(&db, &running, &[inst("reserve", State::Succeeded, Some(json!({})))], &BTreeSet::new()).await;
    let held = db.wf().start(&db.client, start("hold"), &spec()).await.unwrap().id;
    fail_run(&db, &held, &[inst("reserve", State::Succeeded, Some(json!({})))], &BTreeSet::new()).await;
    comp.set_hold(&db.client, &held, "reserve", comp::HOLD_UNAUTHENTICATED).await.unwrap();
    let sorted = |mut ids: Vec<String>| {
        ids.sort();
        ids
    };
    let mut expected_halted = halted.clone();
    expected_halted.push(held.clone());
    assert_eq!(
        sorted(comp.open_runs(&db.client, 10, Some(true)).await.unwrap()),
        sorted(expected_halted),
        "unknown heads and a held head are halted"
    );
    assert_eq!(comp.open_runs(&db.client, 10, Some(false)).await.unwrap(), std::slice::from_ref(&running), "a pending unheld head is the sweeper's");
    assert_eq!(comp.open_runs(&db.client, 10, None).await.unwrap().len(), 4);
    assert_eq!(comp.open_runs(&db.client, 2, Some(true)).await.unwrap().len(), 2, "the page is cut in SQL");
    // The rows of every listed run come back in one read, each in execution order.
    let all = comp.rows_for(&db.client, &[halted[0].clone(), running.clone(), uuid_for("none")]).await.unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[&halted[0]].iter().map(|row| row.step.as_str()).collect::<Vec<_>>(), ["ship", "charge", "reserve"]);
    assert_eq!(comp.run_infos(&db.client, &[halted[0].clone(), running.clone()]).await.unwrap().len(), 2);
}

/// L8: a row that became `SUCCEEDED` after a failure does not keep the failure's error.
#[tokio::test]
async fn a_row_that_succeeds_after_a_failure_loses_the_stale_error() {
    let db = Db::new().await;
    let comp = db.comp();
    let run = db.wf().start(&db.client, start("l8"), &spec()).await.unwrap().id;
    fail_run(&db, &run, &[inst("reserve", State::Succeeded, Some(json!({})))], &BTreeSet::new()).await;
    assert!(comp.dispatched(&db.client, &run, "reserve", &uuid_for("l8-undo")).await.unwrap());
    comp.mark(&db.client, &run, "reserve", &[CompState::Dispatched], CompState::Failed, Some("WIRE.JOB_FAILED")).await.unwrap();
    assert_eq!(db.states(&run).await[2], ("reserve".into(), "FAILED".into(), Some("WIRE.JOB_FAILED".into())));
    comp.mark(&db.client, &run, "reserve", &[CompState::Failed], CompState::Dispatched, None).await.unwrap();
    comp.mark(&db.client, &run, "reserve", &[CompState::Dispatched], CompState::Succeeded, None).await.unwrap();
    assert_eq!(db.states(&run).await[2], ("reserve".into(), "SUCCEEDED".into(), None), "the stale WIRE.JOB_FAILED is gone");
    // Every other move still keeps an error it was not given a new one for.
    let other = db.wf().start(&db.client, start("l8b"), &spec()).await.unwrap().id;
    fail_run(&db, &other, &[inst("reserve", State::Succeeded, Some(json!({})))], &BTreeSet::new()).await;
    assert!(comp.dispatched(&db.client, &other, "reserve", &uuid_for("l8b-undo")).await.unwrap());
    comp.mark(&db.client, &other, "reserve", &[CompState::Dispatched], CompState::Failed, Some("WIRE.JOB_FAILED")).await.unwrap();
    comp.mark(&db.client, &other, "reserve", &[CompState::Failed], CompState::Unknown, None).await.unwrap();
    assert_eq!(db.states(&other).await[2].2.as_deref(), Some("WIRE.JOB_FAILED"));
}
