//! FLOW-02 native proof: saga compensation on a real PostgreSQL through the exact private host functions (`handle` for
//! enqueue/status/cancel, the workflow `advance`, the compensation `advance`/`pass`) and the real job store. No listener and no
//! Worker process: a child job is claimed and finished (or failed) through the same `Store::claim_scoped`/`finish`/`fail` a
//! Worker would call, and an unknown outcome is an unresolved `aip_effects` row on a failed child.
//!
//! The P2 tests patch the compiled base definition with the hand-written golden shape (`workflow-saga.facts.json`); the tests at the
//! end of the file (P4) use facts compiled from `compensate` text instead. Both pass the fail-closed reader and create the
//! compensation table through the normal migration path. NOT covered: a Worker executing the compensating job with a real
//! effect (F5), live MySQL.
use super::*;
use crate::auth::{AuthError, Authenticator, Session};
use crate::server::{DeploymentFence, ReadExtensions, ServerOptions, WorkerLang};
use aip_execution::QueueScope;
use std::{future::Future, path::PathBuf, pin::Pin};
use tokio_postgres::Transaction;

const DB: &str = aip_test_support::test_database_url!();
const BASE: &str = include_str!("../../../../../spikes/spike-v6-transport/tests/fixtures/workflow-saga-base.aip");
const GOLDEN: &str = include_str!("../../../../../spikes/spike-v6-transport/tests/fixtures/workflow-saga.facts.json");
const FLOW: &str = include_str!("../../../../../spikes/spike-v6-transport/tests/fixtures/workflow-saga-flow-base.aip");
const WIRE: IdWire = IdWire::SafeNumber;
/// `(step, state, error)`.
type Row = (String, String, Option<String>);

struct FixtureAuth {
    schema: String,
}
impl Authenticator for FixtureAuth {
    fn verify_session<'a>(&'a self, _token: &'a str) -> Pin<Box<dyn Future<Output = std::result::Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async { Err(AuthError::BadSignature) })
    }
    fn verify_durable_in<'a>(
        &'a self,
        g: &'a DurablePrincipal,
        tx: &'a Transaction<'_>,
    ) -> Pin<Box<dyn Future<Output = std::result::Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let row = tx
                .query_opt(
                    &format!("SELECT enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 AND actor_id=$3", self.schema),
                    &[&g.issuer, &g.subject, &g.actor_id],
                )
                .await
                .map_err(|_| AuthError::Unavailable)?;
            if row.is_some_and(|r| r.get::<_, bool>(0) && r.get::<_, i64>(1) == g.min_iat && g.issued_at >= g.min_iat) {
                Ok(())
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}

fn load(source: &str) -> Value {
    spike_v1_fixture::load_str(source, spike_v1_fixture::Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution
}

/// The compiled saga without `compensate`: what a definition that does not use the feature produces today.
fn plain_facts() -> Value {
    load(BASE)
}

/// The same definition with the hand-written declarations of the golden facts.
fn saga_facts() -> Value {
    let mut facts = plain_facts();
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    facts["operations"]["placeOrder"]["workflow"] = golden["workflow"].clone();
    facts
}

fn steps_mut(facts: &mut Value) -> &mut Vec<Value> {
    facts["operations"]["placeOrder"]["workflow"]["steps"].as_array_mut().unwrap()
}

fn step_index(facts: &Value, name: &str) -> usize {
    facts["operations"]["placeOrder"]["workflow"]["steps"].as_array().unwrap().iter().position(|step| step["name"] == name).unwrap()
}

struct Fixture {
    schema: String,
    facts: Value,
    operation: &'static str,
    rt: Runtime,
    db: spike_v2_read::OwnedConnection,
    grant: DurablePrincipal,
    approver: DurablePrincipal,
}

impl Fixture {
    /// A service over `schema`. `create` builds the schema through the migration path; a restart attaches to the rows already there.
    async fn open(schema: String, facts: Value, operation: &'static str, create: bool) -> Self {
        if create {
            aip_migrate::init_with_wire(DB, &schema, &facts, "safe").await.unwrap();
        }
        let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
        if create {
            db.batch_execute(&format!("INSERT INTO {schema}.aip_actors VALUES(1),(2); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1),('test','approver',2)")).await.unwrap();
        }
        let issued: i64 = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
        let deployment = spike_v1_fixture::digest(&facts);
        let grant = DurablePrincipal { issuer: "test".into(), subject: "owner".into(), actor_id: 1, issued_at: issued, min_iat: 0 };
        let approver = DurablePrincipal { issuer: "test".into(), subject: "approver".into(), actor_id: 2, issued_at: issued, min_iat: 0 };
        let extensions = ReadExtensions {
            lang: WorkerLang::Node,
            dir: PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../spikes/spike-v6-transport/tests/fixtures/workflow")),
        }
        .validate(&facts, WIRE)
        .unwrap();
        let rt = Runtime {
            infrastructure: crate::infrastructure::Infrastructure::default(),
            db_pool: Some(Arc::new(crate::pool::ConnectionPool::new(DB, crate::pool::PoolOptions::default()).unwrap())),
            admission: None,
            realtime_slots: tokio::sync::Semaphore::new(1),
            realtime_preauth: tokio::sync::Semaphore::new(1),
            object_slots: tokio::sync::Semaphore::new(1),
            db_url: DB.into(),
            broker: None,
            enable_file_uploads: false,
            fault_injection: false,
            extensions: Some(extensions),
            write_extensions: false,
            extension_slots: tokio::sync::Semaphore::new(1),
            principal_slots: crate::slots::PrincipalSlotSet::unlimited(),
            options: ServerOptions::default(),
            authenticator: Some(Arc::new(FixtureAuth { schema: schema.clone() })),
            deployment: Some(DeploymentFence::new(schema.clone(), deployment).unwrap()),
            otlp: None,
        };
        Self { schema, facts, operation, rt, db, grant, approver }
    }
    async fn saga(tag: &str) -> Self {
        Self::open(format!("aip_wf_comp_{tag}_{}", std::process::id()), saga_facts(), "placeOrder", true).await
    }
    async fn with_facts(tag: &str, facts: Value) -> Self {
        Self::open(format!("aip_wf_comp_{tag}_{}", std::process::id()), facts, "placeOrder", true).await
    }
    async fn plain(tag: &str) -> Self {
        Self::open(format!("aip_wf_comp_{tag}_{}", std::process::id()), plain_facts(), "placeOrder", true).await
    }
    /// A service restart: a new connection, runtime and coordinator state over the same database rows.
    async fn restart(self) -> Self {
        let (schema, facts, operation) = (self.schema.clone(), self.facts.clone(), self.operation);
        drop(self);
        Self::open(schema, facts, operation, false).await
    }
    /// A redeploy: the migration marker and the service fence now carry `facts`; existing runs keep their own pins.
    async fn redeploy(self, facts: Value) -> Self {
        let (schema, operation) = (self.schema.clone(), self.operation);
        self.db
            .execute(
                &format!("UPDATE {schema}.aip_migrate_meta SET facts_digest=$1,facts=$2 WHERE singleton=true"),
                &[&spike_v1_fixture::digest(&facts), &facts],
            )
            .await
            .unwrap();
        drop(self);
        Self::open(schema, facts, operation, false).await
    }

    async fn request(&mut self, path: &str, body: Value, grant: DurablePrincipal) -> Value {
        handle(&mut self.db, &self.rt, &self.facts, WIRE, path, &body, &grant).await
    }
    async fn enqueue(&mut self, input: Value, key: &str) -> String {
        let body = json!({"operation": self.operation, "input": input, "key": key, "delayMs": 0});
        let grant = self.grant.clone();
        let reply = self.request("/jobs/enqueue", body, grant).await;
        assert_eq!(reply["ok"], true, "{reply}");
        reply["run"]["id"].as_str().unwrap().to_owned()
    }
    async fn status(&mut self, id: &str) -> Value {
        let grant = self.grant.clone();
        self.request("/jobs/status", json!({"id": id}), grant).await
    }
    async fn cancel(&mut self, id: &str) -> Value {
        let grant = self.grant.clone();
        self.request("/jobs/cancel", json!({"id": id}), grant).await
    }

    /// One coordinator pass of the forward workflow, as the sweep would run it.
    async fn forward(&mut self, id: &str) {
        let store = wf::Store::new(&self.schema).unwrap();
        let tx = self.db.transaction().await.unwrap();
        store.wake(&tx, id).await.unwrap();
        let due = store.lock_due(&tx).await.unwrap().expect("workflow due");
        assert_eq!(due.run_id, id);
        super::super::advance(&tx, &self.rt, &self.facts, WIRE, &self.schema, &store, &due).await.unwrap();
        tx.commit().await.unwrap();
    }
    /// One compensation pass for `id`. Returns false when nothing was due (a halted or held run is not looked at).
    async fn undo(&mut self, id: &str) -> bool {
        self.undo_from(id, true).await
    }
    /// `wake`: stand in for the poll interval elapsing. Without it only what the store itself made due runs (a held run stays put).
    async fn undo_from(&mut self, id: &str, wake: bool) -> bool {
        let store = comp::Store::new(&self.schema).unwrap();
        let tx = self.db.transaction().await.unwrap();
        if wake {
            store.wake(&tx, id).await.unwrap();
        }
        let Some(due) = store.lock_due_run(&tx).await.unwrap() else {
            tx.commit().await.unwrap();
            return false;
        };
        assert_eq!(due.run_id, id);
        advance(&tx, &self.rt, &self.facts, WIRE, &self.schema, &store, &due).await.unwrap();
        tx.commit().await.unwrap();
        // One at a time: after every pass at most one compensating job of this run is not terminal.
        let open = self.undo_jobs(id).await.iter().filter(|job| matches!(job.2.as_str(), "QUEUED" | "RUNNING" | "CANCEL_REQUESTED")).count();
        assert!(open <= 1, "{open} compensating jobs in flight");
        true
    }
    /// What a Worker does with one queued job of `operation`: claim it through the job store and finish it.
    async fn work(&mut self, operation: &str, output: Value) -> Value {
        let jobs = Store::new(&self.schema).unwrap();
        let tx = self.db.transaction().await.unwrap();
        let lease = jobs
            .claim_scoped(&tx, "test-worker", &[], &QueueScope::Only(vec![operation.into()]))
            .await
            .unwrap()
            .lease
            .unwrap_or_else(|| panic!("a queued {operation}"));
        assert!(jobs.finish(&tx, &lease, output).await.unwrap());
        tx.commit().await.unwrap();
        lease.input
    }
    /// A Worker that fails the job. `unknown`: its effect was started and never resolved (an unresolved `aip_effects` row).
    async fn work_fail(&mut self, operation: &str, unknown: bool) -> String {
        let jobs = Store::new(&self.schema).unwrap();
        let tx = self.db.transaction().await.unwrap();
        let lease = jobs
            .claim_scoped(&tx, "test-worker", &[], &QueueScope::Only(vec![operation.into()]))
            .await
            .unwrap()
            .lease
            .unwrap_or_else(|| panic!("a queued {operation}"));
        if unknown {
            tx.execute(
                &format!(
                    "INSERT INTO {}.aip_effects(run_id,effect_key,request_digest,state) VALUES($1,'provider-call','digest','UNKNOWN')",
                    self.schema
                ),
                &[&lease.run_id],
            )
            .await
            .unwrap();
        }
        assert!(jobs.fail(&tx, &lease, "WIRE.JOB_FAILED").await.unwrap());
        tx.commit().await.unwrap();
        lease.run_id.to_string()
    }
    /// The operator settled the unresolved effect of this job (the journal row is no longer pending).
    async fn settle_effect(&self, job: &str) {
        self.db
            .execute(
                &format!(
                    "UPDATE {}.aip_effects SET state='FAILED',result='{{\"code\":\"WIRE.PROVIDER_REFUSED\"}}'::jsonb WHERE run_id=$1::text::uuid",
                    self.schema
                ),
                &[&job],
            )
            .await
            .unwrap();
    }

    async fn rows(&self, id: &str) -> Vec<Row> {
        self.db
            .query(&format!("SELECT step,state,error FROM {}.aip_workflow_steps WHERE run_id=$1::text::uuid ORDER BY step,idx", self.schema), &[&id])
            .await
            .unwrap()
            .iter()
            .map(|r| (r.get(0), r.get(1), r.get(2)))
            .collect()
    }
    /// Compensation rows in execution order (reverse declaration).
    async fn comp_rows(&self, id: &str) -> Vec<Row> {
        self.db
            .query(
                &format!("SELECT step,state,error FROM {}.aip_workflow_compensations WHERE run_id=$1::text::uuid ORDER BY ord DESC", self.schema),
                &[&id],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| (r.get(0), r.get(1), r.get(2)))
            .collect()
    }
    /// `(step from the key, operation, state, input, id)` of the compensating jobs of this run, oldest first.
    async fn undo_jobs(&self, id: &str) -> Vec<(String, String, String, Value, String)> {
        self.db
            .query(
                &format!(
                    "SELECT split_part(idempotency_key,':',3),operation,state,input,id::text FROM {}.aip_jobs WHERE idempotency_key LIKE $1 ORDER BY created_at,idempotency_key",
                    self.schema
                ),
                &[&format!("wf:{id}:%:c")],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4)))
            .collect()
    }
    async fn all_jobs(&self) -> i64 {
        self.db.query_one(&format!("SELECT count(*) FROM {}.aip_jobs", self.schema), &[]).await.unwrap().get(0)
    }
    async fn expiry_is_null(&self, id: &str) -> bool {
        self.db
            .query_one(&format!("SELECT result_expires_at IS NULL FROM {}.aip_jobs WHERE id=$1::text::uuid", self.schema), &[&id])
            .await
            .unwrap()
            .get(0)
    }
    /// `(state, error)` of the parent as the job store reports it.
    async fn parent(&self, id: &str) -> (String, Option<String>) {
        let run = Store::new(&self.schema).unwrap().status(&*self.db, id, &owner(&self.grant)).await.unwrap().unwrap();
        (run.state, run.error)
    }
    async fn comp_section(&self, id: &str) -> Option<Value> {
        comp::Store::new(&self.schema).unwrap().status(&*self.db, id, &owner(&self.grant)).await.unwrap()
    }
    async fn table_exists(&self) -> bool {
        comp::Store::new(&self.schema).unwrap().table_exists(&*self.db).await.unwrap()
    }
}

fn row(step: &str, state: &str, error: Option<&str>) -> Row {
    (step.into(), state.into(), error.map(str::to_owned))
}
fn order() -> Value {
    json!({"orderId": 12})
}

/// reserve and charge succeed, ship's job fails: the run ends `FAILED` / `WIRE.JOB_FAILED`.
async fn fail_at_ship(f: &mut Fixture, id: &str) {
    f.forward(id).await;
    f.work("reserveStock", json!({"holdId": 5})).await;
    f.forward(id).await;
    f.work("chargeCard", json!({"chargeId": 77})).await;
    f.forward(id).await;
    f.work_fail("shipOrder", false).await;
    f.forward(id).await;
}

#[tokio::test]
async fn the_golden_facts_are_the_compiled_saga_plus_the_declared_undo_and_create_the_table_only_then() {
    let plain = plain_facts();
    let mut stripped = saga_facts();
    for step in steps_mut(&mut stripped) {
        step.as_object_mut().unwrap().remove("compensate");
    }
    assert_eq!(stripped, plain, "the golden differs from the compiled base only by the compensate objects");
    assert!(spec_of(&plain, "placeOrder").is_some_and(|spec| !spec.has_compensation()));
    assert!(spec_of(&saga_facts(), "placeOrder").is_some_and(|spec| spec.has_compensation()));
    assert!(!spike_v1_fixture::jobs::declares_compensation_storage(&plain));
    assert!(spike_v1_fixture::jobs::declares_compensation_storage(&saga_facts()));
    let with = Fixture::saga("golden_on").await;
    assert!(with.table_exists().await, "declaring it creates the table through the migration path");
    let without = Fixture::plain("golden_off").await;
    assert!(!without.table_exists().await, "a definition that does not declare it never gets the table");
    assert_ne!(spike_v1_fixture::digest(&plain), spike_v1_fixture::digest(&saga_facts()), "the deployment digest pins the declaration");
}

#[tokio::test]
async fn a_failed_workflow_is_undone_in_reverse_order_one_job_at_a_time_and_its_own_result_never_changes() {
    let mut f = Fixture::saga("order").await;
    let mut baseline = Fixture::plain("order_base").await;
    let (id, base_id) = (f.enqueue(order(), "k1").await, baseline.enqueue(order(), "k1").await);
    assert!(f.status(&id).await["run"].get("compensation").is_none(), "an active run has no compensation section");
    assert_eq!(f.comp_rows(&id).await, [row("ship", "ARMED", None), row("charge", "ARMED", None), row("reserve", "ARMED", None)]);
    fail_at_ship(&mut f, &id).await;
    fail_at_ship(&mut baseline, &base_id).await;

    // The workflow itself ends exactly as it does without the feature.
    assert_eq!(f.parent(&id).await, ("FAILED".into(), Some("WIRE.JOB_FAILED".into())));
    assert_eq!(f.parent(&id).await, baseline.parent(&base_id).await);
    assert_eq!(f.rows(&id).await, baseline.rows(&base_id).await);
    assert_eq!(
        f.rows(&id).await,
        [
            row("charge", "SUCCEEDED", None),
            row("notify", "SKIPPED", None),
            row("reserve", "SUCCEEDED", None),
            row("ship", "FAILED", Some("WIRE.JOB_FAILED"))
        ]
    );
    let failed = f.status(&id).await["run"].clone();
    let plain_failed = baseline.status(&base_id).await["run"].clone();
    assert_eq!((failed["state"].clone(), failed["error"].clone()), (json!("FAILED"), json!("WIRE.JOB_FAILED")));
    assert!(plain_failed.get("compensation").is_none());

    // Begin: the failed step is skipped, the two that succeeded wait, and the parent keeps its payload.
    assert_eq!(
        f.comp_rows(&id).await,
        [row("ship", "SKIPPED", Some("step_failed")), row("charge", "PENDING", None), row("reserve", "PENDING", None)]
    );
    assert!(f.expiry_is_null(&id).await, "the result window is held open while the undo is pending");
    assert!(!baseline.expiry_is_null(&base_id).await);
    assert_eq!(failed["state"], f.status(&id).await["run"]["state"]);
    assert_eq!(f.status(&id).await["run"]["compensation"]["state"], "RUNNING");

    // Reverse declaration order: charge is undone first, with its own recorded output.
    assert!(f.undo(&id).await);
    let jobs = f.undo_jobs(&id).await;
    assert_eq!(jobs.iter().map(|j| (j.0.as_str(), j.1.as_str(), j.2.as_str())).collect::<Vec<_>>(), [("charge", "refundCard", "QUEUED")]);
    assert_eq!(jobs[0].3, json!({"chargeId": 77, "orderId": 12}));
    assert_eq!(f.comp_rows(&id).await[1], row("charge", "DISPATCHED", None));
    // Replayed passes while the child runs neither dispatch a second job nor move anything.
    for _ in 0..3 {
        f.undo(&id).await;
    }
    assert_eq!(f.undo_jobs(&id).await.len(), 1);
    assert_eq!(f.work("refundCard", json!({"refunded": true})).await, json!({"chargeId": 77, "orderId": 12}));
    assert!(f.undo(&id).await);
    assert_eq!(
        f.comp_rows(&id).await,
        [row("ship", "SKIPPED", Some("step_failed")), row("charge", "SUCCEEDED", None), row("reserve", "DISPATCHED", None)]
    );
    let jobs = f.undo_jobs(&id).await;
    assert_eq!(jobs.iter().map(|j| (j.0.as_str(), j.1.as_str())).collect::<Vec<_>>(), [("charge", "refundCard"), ("reserve", "releaseStock")]);
    assert_eq!(jobs[1].3, json!({"orderId": 12}));
    assert!(f.expiry_is_null(&id).await, "still pending");
    f.work("releaseStock", json!({"released": true})).await;
    assert!(f.undo(&id).await);

    // Done: every row terminal, the result window is back, and the parent still reports the original failure.
    assert_eq!(
        f.comp_rows(&id).await,
        [row("ship", "SKIPPED", Some("step_failed")), row("charge", "SUCCEEDED", None), row("reserve", "SUCCEEDED", None)]
    );
    assert!(!f.expiry_is_null(&id).await);
    let done = f.status(&id).await;
    assert_eq!((done["run"]["state"].clone(), done["run"]["error"].clone()), (json!("FAILED"), json!("WIRE.JOB_FAILED")));
    let section = &done["run"]["compensation"];
    assert_eq!(section["state"], "COMPLETED");
    let jobs = f.undo_jobs(&id).await;
    assert_eq!(
        *section,
        json!({"state":"COMPLETED","steps":[
            {"step":"ship","state":"SKIPPED","reason":"step_failed","job":null},
            {"step":"charge","state":"SUCCEEDED","job":jobs[0].4},
            {"step":"reserve","state":"SUCCEEDED","job":jobs[1].4}]})
    );
    assert!(!f.undo(&id).await, "a finished undo is never due again");
    assert_eq!(f.undo_jobs(&id).await.len(), 2, "exactly one compensating job per step, keys wf:<run>:<step>:c");
    assert_eq!(f.all_jobs().await, 1 + 3 + 2, "the parent, three forward children, two compensating jobs");
}

#[tokio::test]
async fn a_cancelled_workflow_is_undone_too_and_the_owner_cannot_cancel_the_undo() {
    let mut f = Fixture::saga("cancel").await;
    let id = f.enqueue(order(), "c1").await;
    f.forward(&id).await;
    f.work("reserveStock", json!({"holdId": 5})).await;
    f.forward(&id).await;
    assert_eq!(f.rows(&id).await[0], row("charge", "DISPATCHED", None));
    assert_eq!(f.cancel(&id).await["ok"], true);
    f.forward(&id).await;
    f.forward(&id).await;
    assert_eq!(f.parent(&id).await, ("CANCELLED".into(), None));
    assert_eq!(
        f.comp_rows(&id).await,
        [row("ship", "SKIPPED", Some("not_reached")), row("charge", "SKIPPED", Some("step_cancelled")), row("reserve", "PENDING", None)]
    );
    assert!(f.expiry_is_null(&id).await);
    assert!(f.undo(&id).await);
    assert_eq!(f.undo_jobs(&id).await.iter().map(|j| j.1.clone()).collect::<Vec<_>>(), ["releaseStock"]);
    // Cancelling a terminal parent changes nothing and still reports the undo.
    let again = f.cancel(&id).await;
    assert_eq!(again["run"]["state"], "CANCELLED");
    assert_eq!(again["run"]["compensation"]["state"], "RUNNING");
    f.work("releaseStock", json!({"released": true})).await;
    f.undo(&id).await;
    assert_eq!(f.status(&id).await["run"]["compensation"]["state"], "COMPLETED");
    assert_eq!(f.parent(&id).await, ("CANCELLED".into(), None));
}

#[tokio::test]
async fn a_cancelled_compensating_job_halts_the_undo_in_place_and_an_operator_waives_it() {
    let mut f = Fixture::saga("owner_cancel").await;
    let id = f.enqueue(order(), "oc").await;
    fail_at_ship(&mut f, &id).await;
    f.undo(&id).await;
    let child = f.undo_jobs(&id).await[0].4.clone();
    // The compensating child is an ordinary job of the owner: a direct cancel turns the undo into a failed row.
    assert_eq!(f.cancel(&child).await["run"]["state"], "CANCELLED");
    f.undo(&id).await;
    assert_eq!(
        f.comp_rows(&id).await,
        [row("ship", "SKIPPED", Some("step_failed")), row("charge", "FAILED", Some("cancelled")), row("reserve", "PENDING", None)]
    );
    let section = f.status(&id).await["run"]["compensation"].clone();
    assert_eq!(
        (section["state"].as_str(), section["reason"].as_str(), section["code"].as_str()),
        (Some("HALTED"), Some("FAILED"), Some("WIRE.COMPENSATION_FAILED"))
    );
    assert_eq!(f.undo_jobs(&id).await.len(), 1, "nothing behind the failed head ran");
    // Operator exit: waive the failed row; the undo then continues with the next one.
    let cs = comp::Store::new(&f.schema).unwrap();
    assert!(cs.waive(&*f.db, &id, "charge", "ops", "refunded by hand").await.unwrap());
    assert!(f.undo(&id).await);
    assert_eq!(f.undo_jobs(&id).await.iter().map(|j| j.1.clone()).collect::<Vec<_>>(), ["refundCard", "releaseStock"]);
    f.work("releaseStock", json!({"released": true})).await;
    f.undo(&id).await;
    let section = f.status(&id).await["run"]["compensation"].clone();
    assert_eq!(section["state"], "COMPLETED");
    assert_eq!(section["steps"][1]["state"], "WAIVED");
}

#[tokio::test]
async fn a_bypassed_step_is_skipped_with_its_reason_and_a_read_of_a_bypassable_ancestor_cannot_be_built() {
    let mut facts = saga_facts();
    let ship = step_index(&facts, "ship");
    steps_mut(&mut facts)[ship]["when"] = json!({"compare": {"op": "=", "left": {"path": ["input", "orderId"]}, "right": {"literal": 999}}});
    let mut f = Fixture::with_facts("when", facts).await;
    let id = f.enqueue(order(), "w1").await;
    f.forward(&id).await;
    f.work("reserveStock", json!({"holdId": 5})).await;
    f.forward(&id).await;
    f.work("chargeCard", json!({"chargeId": 77})).await;
    f.forward(&id).await;
    assert_eq!(f.rows(&id).await[3], row("ship", "SKIPPED", Some("when_false")), "bypassed");
    f.work_fail("notifyUser", false).await;
    f.forward(&id).await;
    assert_eq!(f.parent(&id).await, ("FAILED".into(), Some("WIRE.JOB_FAILED".into())));
    assert_eq!(f.comp_rows(&id).await, [row("ship", "SKIPPED", Some("when_false")), row("charge", "PENDING", None), row("reserve", "PENDING", None)]);
    assert!(f.undo(&id).await);
    assert_eq!(f.undo_jobs(&id).await[0].1, "refundCard");

    // A compensation that reads an ancestor a `when` may have bypassed is not a workflow this build accepts.
    let mut bad = saga_facts();
    let (reserve, charge) = (step_index(&bad, "reserve"), step_index(&bad, "charge"));
    steps_mut(&mut bad)[reserve]["when"] = json!({"compare": {"op": "=", "left": {"path": ["input", "orderId"]}, "right": {"literal": 12}}});
    steps_mut(&mut bad)[charge]["compensate"]["with"]["orderId"] = json!({"path": ["reserve", "holdId"]});
    assert!(spec_of(&bad, "placeOrder").is_none());
}

#[tokio::test]
async fn a_restart_between_begin_and_dispatch_and_between_dispatches_creates_one_job_per_step() {
    let mut f = Fixture::saga("restart").await;
    let id = f.enqueue(order(), "r1").await;
    fail_at_ship(&mut f, &id).await;
    assert_eq!(f.comp_rows(&id).await[1], row("charge", "PENDING", None));
    let mut f = f.restart().await;
    for _ in 0..3 {
        f.undo(&id).await;
    }
    assert_eq!(f.undo_jobs(&id).await.iter().map(|j| j.0.clone()).collect::<Vec<_>>(), ["charge"]);
    f.work("refundCard", json!({"refunded": true})).await;
    let mut f = f.restart().await;
    for _ in 0..3 {
        f.undo(&id).await;
    }
    assert_eq!(f.undo_jobs(&id).await.iter().map(|j| j.0.clone()).collect::<Vec<_>>(), ["charge", "reserve"]);
    assert_eq!(f.comp_rows(&id).await[1], row("charge", "SUCCEEDED", None));
    f.work("releaseStock", json!({"released": true})).await;
    let mut f = f.restart().await;
    f.undo(&id).await;
    assert_eq!(f.status(&id).await["run"]["compensation"]["state"], "COMPLETED");
    assert_eq!(f.undo_jobs(&id).await.len(), 2);
}

#[tokio::test]
async fn two_sweepers_on_one_run_start_exactly_one_compensating_job() {
    let mut f = Fixture::saga("twosweep").await;
    let id = f.enqueue(order(), "s1").await;
    fail_at_ship(&mut f, &id).await;
    let (a, b) = tokio::join!(pass(&f.rt, &f.facts, WIRE), pass(&f.rt, &f.facts, WIRE));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert!(matches!(a, PassOutcome::Advanced) || matches!(b, PassOutcome::Advanced), "one of the two did the work");
    assert_eq!(f.undo_jobs(&id).await.len(), 1);
    assert_eq!(f.comp_rows(&id).await[1], row("charge", "DISPATCHED", None));
    // Later passes (either sweeper) find the head running and do not start a second job.
    let _ = tokio::join!(pass(&f.rt, &f.facts, WIRE), pass(&f.rt, &f.facts, WIRE));
    assert_eq!(f.undo_jobs(&id).await.len(), 1);
}

#[tokio::test]
async fn a_failed_compensating_job_stops_in_place_and_later_rows_stay_untouched() {
    let mut f = Fixture::saga("compfail").await;
    let id = f.enqueue(order(), "cf").await;
    fail_at_ship(&mut f, &id).await;
    f.undo(&id).await;
    f.work_fail("refundCard", false).await;
    assert!(f.undo(&id).await);
    assert_eq!(
        f.comp_rows(&id).await,
        [row("ship", "SKIPPED", Some("step_failed")), row("charge", "FAILED", Some("WIRE.JOB_FAILED")), row("reserve", "PENDING", None)]
    );
    assert_eq!(f.undo_jobs(&id).await.len(), 1, "no job was created behind the failed head");
    let section = f.status(&id).await["run"]["compensation"].clone();
    assert_eq!(
        (section["state"].as_str(), section["reason"].as_str(), section["code"].as_str()),
        (Some("HALTED"), Some("FAILED"), Some("WIRE.COMPENSATION_FAILED"))
    );
    assert_eq!(section["steps"][1], json!({"step":"charge","state":"FAILED","error":"WIRE.JOB_FAILED","job":f.undo_jobs(&id).await[0].4}));
    assert_eq!(f.parent(&id).await, ("FAILED".into(), Some("WIRE.JOB_FAILED".into())), "the workflow's own code is unchanged");
    // A halted run is not due until something wakes it; a spurious wake changes nothing.
    let cs = comp::Store::new(&f.schema).unwrap();
    assert!(cs.lock_due_run(&*f.db).await.unwrap().is_none());
    for _ in 0..3 {
        f.undo(&id).await;
    }
    assert_eq!(f.comp_rows(&id).await[2], row("reserve", "PENDING", None));
    assert_eq!(f.undo_jobs(&id).await.len(), 1);
    assert!(f.expiry_is_null(&id).await, "the payload stays while the undo is not over");
}

#[tokio::test]
async fn an_unknown_forward_step_is_never_undone_and_blocks_everything_behind_it_until_an_operator_settles_it() {
    // reserve, then charge and ship in parallel, notify after both. charge's outcome becomes unknown, ship succeeds.
    let mut facts = saga_facts();
    let (ship, notify) = (step_index(&facts, "ship"), step_index(&facts, "notify"));
    steps_mut(&mut facts)[ship]["after"] = json!(["reserve"]);
    steps_mut(&mut facts)[notify]["after"] = json!(["charge", "ship"]);
    let mut f = Fixture::with_facts("stepunknown", facts).await;
    let id = f.enqueue(order(), "u1").await;
    f.forward(&id).await;
    f.work("reserveStock", json!({"holdId": 5})).await;
    f.forward(&id).await;
    f.work("shipOrder", json!({"trackingId": 3})).await;
    let charge_job = f.work_fail("chargeCard", true).await;
    f.forward(&id).await;
    assert_eq!(
        f.rows(&id).await,
        [
            row("charge", "UNKNOWN", Some("WIRE.EFFECT_UNKNOWN")),
            row("notify", "SKIPPED", None),
            row("reserve", "SUCCEEDED", None),
            row("ship", "SUCCEEDED", None)
        ]
    );
    assert_eq!(f.parent(&id).await, ("FAILED".into(), Some("WIRE.EFFECT_UNKNOWN".into())), "the workflow's code is today's code");
    assert_eq!(f.comp_rows(&id).await, [row("ship", "PENDING", None), row("charge", "STEP_UNKNOWN", None), row("reserve", "PENDING", None)]);

    // Rows ahead of the uncertain step run first, in reverse declaration order (charge, declared before ship, is not skipped over).
    assert!(f.undo(&id).await);
    assert_eq!(f.undo_jobs(&id).await.iter().map(|j| j.1.clone()).collect::<Vec<_>>(), ["recallShipment"]);
    f.work("recallShipment", json!({"recalled": true})).await;
    f.undo(&id).await;
    assert_eq!(f.comp_rows(&id).await, [row("ship", "SUCCEEDED", None), row("charge", "STEP_UNKNOWN", None), row("reserve", "PENDING", None)]);
    // It stops at the uncertain step. Nothing is resent, nothing behind it runs, whatever the sweeper does.
    for _ in 0..3 {
        f.undo(&id).await;
    }
    assert_eq!(f.undo_jobs(&id).await.len(), 1, "no job for charge (unknown) or reserve (behind it)");
    let section = f.status(&id).await["run"]["compensation"].clone();
    assert_eq!(
        (section["state"].as_str(), section["reason"].as_str(), section["code"].as_str()),
        (Some("HALTED"), Some("UNKNOWN"), Some("WIRE.EFFECT_UNKNOWN"))
    );
    assert_eq!(section["steps"][1], json!({"step":"charge","state":"UNKNOWN","unknown":"step","job":null}));
    assert!(f.expiry_is_null(&id).await);
    let cs = comp::Store::new(&f.schema).unwrap();
    assert!(cs.lock_due_run(&*f.db).await.unwrap().is_none(), "nothing is due: only an operator moves a halted run");
    // Settled by an operator: the effect journal is resolved and the step is recorded as not applied; the walk then continues.
    f.settle_effect(&charge_job).await;
    assert!(cs.resolve_step_unknown(&*f.db, &id, "charge", &comp::StepResolution::NotApplied, "ops", "settled not-applied").await.unwrap());
    assert!(f.undo(&id).await);
    assert_eq!(f.undo_jobs(&id).await.iter().map(|j| j.1.clone()).collect::<Vec<_>>(), ["recallShipment", "releaseStock"]);
    f.work("releaseStock", json!({"released": true})).await;
    f.undo(&id).await;
    assert_eq!(
        f.comp_rows(&id).await,
        [row("ship", "SUCCEEDED", None), row("charge", "SKIPPED", Some("settled_not_applied")), row("reserve", "SUCCEEDED", None)]
    );
    assert_eq!(f.status(&id).await["run"]["compensation"]["state"], "COMPLETED");
    assert!(!f.expiry_is_null(&id).await);
}

#[tokio::test]
async fn an_unknown_compensating_job_is_not_retried_and_blocks_the_rest() {
    let mut f = Fixture::saga("compunknown").await;
    let id = f.enqueue(order(), "cu").await;
    fail_at_ship(&mut f, &id).await;
    f.undo(&id).await;
    f.work_fail("refundCard", true).await;
    f.undo(&id).await;
    assert_eq!(
        f.comp_rows(&id).await,
        [row("ship", "SKIPPED", Some("step_failed")), row("charge", "UNKNOWN", Some("WIRE.EFFECT_UNKNOWN")), row("reserve", "PENDING", None)]
    );
    let section = f.status(&id).await["run"]["compensation"].clone();
    assert_eq!((section["reason"].as_str(), section["code"].as_str()), (Some("UNKNOWN"), Some("WIRE.EFFECT_UNKNOWN")));
    assert_eq!(section["steps"][1]["unknown"], "compensation");
    for _ in 0..3 {
        f.undo(&id).await;
    }
    assert_eq!(f.undo_jobs(&id).await.len(), 1, "never resent, and nothing behind it");
    assert_eq!(f.parent(&id).await, ("FAILED".into(), Some("WIRE.JOB_FAILED".into())));
}

#[tokio::test]
async fn a_revoked_principal_holds_the_undo_and_a_re_enabled_one_continues_it() {
    let mut f = Fixture::saga("revoked").await;
    let id = f.enqueue(order(), "rv").await;
    fail_at_ship(&mut f, &id).await;
    f.db.batch_execute(&format!("UPDATE {}.aip_principals SET enabled=false WHERE subject='owner'", f.schema)).await.unwrap();
    assert!(f.undo(&id).await);
    assert_eq!(f.comp_rows(&id).await[1], row("charge", "PENDING", None));
    assert!(f.undo_jobs(&id).await.is_empty(), "compensation never runs under a revoked grant");
    let hold: Option<String> =
        f.db.query_one(&format!("SELECT hold FROM {}.aip_workflow_compensations WHERE step='charge'", f.schema), &[]).await.unwrap().get(0);
    assert_eq!(hold.as_deref(), Some("WIRE.UNAUTHENTICATED"));
    let section = f.comp_section(&id).await.unwrap();
    assert_eq!(
        (section["state"].as_str(), section["reason"].as_str(), section["code"].as_str()),
        (Some("HALTED"), Some("HELD"), Some("WIRE.UNAUTHENTICATED"))
    );
    assert!(!f.undo_from(&id, false).await, "a held run is not looked at again");
    assert_eq!(f.parent(&id).await, ("FAILED".into(), Some("WIRE.JOB_FAILED".into())));
    // Re-enabled and released: the same head is tried again under the stored grant.
    f.db.batch_execute(&format!("UPDATE {}.aip_principals SET enabled=true WHERE subject='owner'", f.schema)).await.unwrap();
    let cs = comp::Store::new(&f.schema).unwrap();
    assert!(cs.release_hold(&*f.db, &id).await.unwrap());
    assert!(f.undo(&id).await);
    assert_eq!(f.undo_jobs(&id).await.iter().map(|j| j.1.clone()).collect::<Vec<_>>(), ["refundCard"]);
}

#[tokio::test]
async fn an_unrelated_redeploy_does_not_stall_the_undo_and_a_removed_operation_fails_its_row_loudly() {
    let mut f = Fixture::saga("redeploy").await;
    let id = f.enqueue(order(), "d1").await;
    fail_at_ship(&mut f, &id).await;
    // Something unrelated changes: the deployment digest differs from the one the run was accepted under.
    let mut facts = saga_facts();
    facts["operations"]["notifyUser"]["deadlineMs"] = json!(40_000);
    assert_ne!(spike_v1_fixture::digest(&facts), spike_v1_fixture::digest(&f.facts));
    let mut f = f.redeploy(facts.clone()).await;
    assert!(f.undo(&id).await);
    let jobs = f.undo_jobs(&id).await;
    assert_eq!(jobs.iter().map(|j| j.1.as_str()).collect::<Vec<_>>(), ["refundCard"], "the undo runs from the frozen declaration");
    let deployment: String =
        f.db.query_one(&format!("SELECT deployment_digest FROM {}.aip_jobs WHERE id=$1::text::uuid", f.schema), &[&jobs[0].4]).await.unwrap().get(0);
    assert_eq!(deployment, spike_v1_fixture::digest(&facts), "but it is enqueued under the current deployment");
    f.work("refundCard", json!({"refunded": true})).await;

    // The next undo operation disappears in a later deployment: its row fails with a code and nothing unvalidated runs.
    let mut removed = facts;
    removed["operations"].as_object_mut().unwrap().remove("releaseStock");
    let mut f = f.redeploy(removed).await;
    f.undo(&id).await;
    assert_eq!(
        f.comp_rows(&id).await,
        [row("ship", "SKIPPED", Some("step_failed")), row("charge", "SUCCEEDED", None), row("reserve", "FAILED", Some("WIRE.NOT_EXPOSED"))]
    );
    assert_eq!(f.undo_jobs(&id).await.len(), 1);
    let section = f.comp_section(&id).await.unwrap();
    assert_eq!((section["state"].as_str(), section["code"].as_str()), (Some("HALTED"), Some("WIRE.COMPENSATION_FAILED")));
}

#[tokio::test]
async fn a_succeeded_saga_leaves_no_compensation_rows_and_an_undeclared_deployment_has_no_table_at_all() {
    let mut f = Fixture::saga("success").await;
    let id = f.enqueue(order(), "ok").await;
    assert_eq!(f.comp_rows(&id).await.len(), 3);
    f.forward(&id).await;
    f.work("reserveStock", json!({"holdId": 5})).await;
    f.forward(&id).await;
    f.work("chargeCard", json!({"chargeId": 77})).await;
    f.forward(&id).await;
    f.work("shipOrder", json!({"trackingId": 3})).await;
    f.forward(&id).await;
    f.work("notifyUser", json!({"sent": true})).await;
    f.forward(&id).await;
    assert_eq!(f.parent(&id).await, ("SUCCEEDED".into(), None));
    assert!(f.comp_rows(&id).await.is_empty(), "no residue on the happy path");
    assert!(!f.expiry_is_null(&id).await);
    assert!(f.status(&id).await["run"].get("compensation").is_none());
    assert!(!f.undo(&id).await);

    // A deployment that declares nothing: no table; the finish path, the sweep and the status never touch it.
    let mut plain = Fixture::plain("nodecl").await;
    assert!(!plain.table_exists().await);
    let ok = plain.enqueue(order(), "ok").await;
    plain.forward(&ok).await;
    plain.work("reserveStock", json!({"holdId": 5})).await;
    plain.forward(&ok).await;
    plain.work("chargeCard", json!({"chargeId": 77})).await;
    plain.forward(&ok).await;
    plain.work("shipOrder", json!({"trackingId": 3})).await;
    plain.forward(&ok).await;
    plain.work("notifyUser", json!({"sent": true})).await;
    plain.forward(&ok).await;
    assert_eq!(plain.parent(&ok).await, ("SUCCEEDED".into(), None));
    let failed = plain.enqueue(order(), "bad").await;
    fail_at_ship(&mut plain, &failed).await;
    assert_eq!(plain.parent(&failed).await, ("FAILED".into(), Some("WIRE.JOB_FAILED".into())));
    assert!(plain.status(&failed).await["run"].get("compensation").is_none());
    assert!(!plain.table_exists().await, "still no table");
    // The real sweep entry points tolerate the missing table: nothing is attempted, nothing fails.
    compensation::sweep(&plain.rt, &plain.facts, WIRE).await.unwrap();
    super::super::sweep(&plain.rt, &plain.facts, WIRE).await.unwrap();
    assert!(!plain.table_exists().await);
}

#[tokio::test]
async fn each_and_wait_steps_are_not_compensated_and_a_compensation_may_read_fan_out_outputs() {
    let mut facts = load(FLOW);
    let flow = facts["operations"]["placeFlow"]["workflow"]["steps"].as_array_mut().unwrap();
    let index = |flow: &Vec<Value>, name: &str| flow.iter().position(|step| step["name"] == name).unwrap();
    let (reserve, book, fan, confirm) = (index(flow, "reserve"), index(flow, "book"), index(flow, "fan"), index(flow, "confirm"));
    flow[reserve]["compensate"] = json!({"operation":"releaseStock","with":{"orderId":{"path":["input","orderId"]}}});
    flow[book]["compensate"] = json!({"operation":"cancelBooking","with":{"bookingId":{"path":["book","bookingId"]},"lens":{"path":["fan","len"]}}});
    assert!(Spec::from_facts(&facts["operations"]["placeFlow"]).is_some_and(|spec| spec.has_compensation()));
    // Neither an `each` step nor a wait step can declare one.
    for (step, label) in [(fan, "each"), (confirm, "wait")] {
        let mut bad = facts.clone();
        bad["operations"]["placeFlow"]["workflow"]["steps"][step]["compensate"] =
            json!({"operation":"releaseStock","with":{"orderId":{"path":["input","orderId"]}}});
        assert!(Spec::from_facts(&bad["operations"]["placeFlow"]).is_none(), "{label}");
    }
    let mut f = Fixture::open(format!("aip_wf_comp_flow_{}", std::process::id()), facts, "placeFlow", true).await;
    let id = f.enqueue(json!({"orderId": 12, "items": [3, 4], "approver": 2}), "f1").await;
    assert_eq!(f.comp_rows(&id).await, [row("book", "ARMED", None), row("reserve", "ARMED", None)], "only job steps that declare one are armed");
    f.forward(&id).await;
    f.work("reserveStock", json!({"holdId": 5})).await;
    f.forward(&id).await;
    assert_eq!(f.work("fetchItem", json!({"len": 3})).await, json!({"n": 3}));
    assert_eq!(f.work("fetchItem", json!({"len": 4})).await, json!({"n": 4}));
    f.forward(&id).await;
    f.work("bookAll", json!({"bookingId": 9})).await;
    f.forward(&id).await;
    assert_eq!(f.rows(&id).await.iter().find(|r| r.0 == "confirm").unwrap().1, "WAITING");
    // The wait runs out: the run fails, and only the job steps that declared an undo are compensated.
    f.db.batch_execute(&format!("UPDATE {}.aip_workflow_steps SET wait_until=clock_timestamp()-interval '1 second' WHERE step='confirm'", f.schema))
        .await
        .unwrap();
    f.forward(&id).await;
    assert_eq!(f.parent(&id).await, ("FAILED".into(), Some("WIRE.DEADLINE_EXCEEDED".into())));
    assert_eq!(f.comp_rows(&id).await, [row("book", "PENDING", None), row("reserve", "PENDING", None)]);
    assert!(f.undo(&id).await);
    let jobs = f.undo_jobs(&id).await;
    assert_eq!(jobs[0].1, "cancelBooking");
    assert_eq!(jobs[0].3, json!({"bookingId": 9, "lens": [3, 4]}), "the undo read its own step's output and the ordered fan-out outputs");
    f.work("cancelBooking", json!({"cancelled": true})).await;
    f.undo(&id).await;
    f.work("releaseStock", json!({"released": true})).await;
    f.undo(&id).await;
    let section = f.status(&id).await["run"]["compensation"].clone();
    assert_eq!(section["state"], "COMPLETED");
    assert_eq!(
        section["steps"].as_array().unwrap().iter().map(|s| s["step"].as_str().unwrap()).collect::<Vec<_>>(),
        ["book", "reserve"],
        "the fan-out instances are not undone (recorded product gap)"
    );
    assert_eq!(f.undo_jobs(&id).await.iter().map(|j| j.1.clone()).collect::<Vec<_>>(), ["cancelBooking", "releaseStock"]);
}

#[tokio::test]
async fn the_status_section_belongs_to_the_owner_and_is_absent_for_everyone_else() {
    let mut f = Fixture::saga("owner").await;
    let id = f.enqueue(order(), "o1").await;
    fail_at_ship(&mut f, &id).await;
    assert_eq!(f.status(&id).await["run"]["compensation"]["state"], "RUNNING");
    let other = f.approver.clone();
    let reply = f.request("/jobs/status", json!({"id": id}), other).await;
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["code"], "WIRE.NOT_FOUND", "another principal learns nothing about the run or its undo");
    assert!(f.comp_section(&id).await.is_some());
    let cs = comp::Store::new(&f.schema).unwrap();
    assert!(cs.status(&*f.db, &id, "someone-else").await.unwrap().is_none());
}

// ---------------------------------------------------------------------------------------------------------------------
// P4: the same proof over facts compiled from `compensate` text (no hand-patched facts).
// ---------------------------------------------------------------------------------------------------------------------

/// The base saga with its three undo declarations written in the definition language.
fn compiled_source() -> String {
    let with = "with { orderId: input.orderId }";
    let text = BASE
        .replace(
            &format!("step reserve {{ operation reserveStock; {with} }}"),
            &format!("step reserve {{ operation reserveStock; {with}; compensate releaseStock {with} }}"),
        )
        .replace(
            &format!("step charge {{ after reserve; operation chargeCard; {with} }}"),
            &format!("step charge {{ after reserve; operation chargeCard; {with}; compensate refundCard with {{ chargeId: charge.chargeId; orderId: input.orderId }} }}"),
        )
        .replace(
            &format!("step ship {{ after charge; operation shipOrder; {with} }}"),
            &format!("step ship {{ after charge; operation shipOrder; {with}; compensate recallShipment {with} }}"),
        );
    assert_eq!(text.matches("compensate ").count(), 3, "{text}");
    text
}

#[tokio::test]
async fn the_compiler_reproduces_the_golden_facts_and_the_reader_and_the_schema_accept_them() {
    let source = compiled_source();
    assert!(source.contains("compensate refundCard with {"), "{source}");
    let facts = load(&source);
    assert_eq!(facts, saga_facts(), "definition text -> facts is exactly the shape the executor reader and the table were built for");
    let spec = spec_of(&facts, "placeOrder").expect("the fail-closed reader accepts compiled facts");
    assert!(spec.has_compensation());
    let declared: Vec<_> = spec.steps.iter().map(|step| step.compensate.as_ref().map(|c| c.operation.clone())).collect();
    assert_eq!(declared, [Some("releaseStock".into()), Some("refundCard".into()), Some("recallShipment".into()), None]);
    assert!(spike_v1_fixture::jobs::declares_compensation_storage(&facts));
    assert_eq!(spike_v1_fixture::digest(&facts), spike_v1_fixture::digest(&saga_facts()));
    // Only a definition that writes `compensate` gets the table; the text without it is the plain facts.
    assert!(Fixture::with_facts("compiled_table", facts).await.table_exists().await);
    let stripped = source
        .replace("; compensate releaseStock with { orderId: input.orderId }", "")
        .replace("; compensate refundCard with { chargeId: charge.chargeId; orderId: input.orderId }", "")
        .replace("; compensate recallShipment with { orderId: input.orderId }", "");
    assert_eq!(load(&stripped), plain_facts());
    assert!(!Fixture::with_facts("compiled_plain", load(&stripped)).await.table_exists().await);
}

#[tokio::test]
async fn a_compiled_saga_that_fails_is_undone_in_reverse_order_and_reports_it() {
    let mut f = Fixture::with_facts("c_fail", load(&compiled_source())).await;
    let id = f.enqueue(order(), "pk1").await;
    assert_eq!(f.comp_rows(&id).await, [row("ship", "ARMED", None), row("charge", "ARMED", None), row("reserve", "ARMED", None)]);
    fail_at_ship(&mut f, &id).await;
    assert_eq!(f.parent(&id).await, ("FAILED".into(), Some("WIRE.JOB_FAILED".into())), "the workflow result code is the one it always was");
    assert_eq!(
        f.comp_rows(&id).await,
        [row("ship", "SKIPPED", Some("step_failed")), row("charge", "PENDING", None), row("reserve", "PENDING", None)]
    );
    assert!(f.undo(&id).await);
    let jobs = f.undo_jobs(&id).await;
    assert_eq!(jobs.iter().map(|j| (j.0.as_str(), j.1.as_str())).collect::<Vec<_>>(), [("charge", "refundCard")]);
    assert_eq!(jobs[0].3, json!({"chargeId": 77, "orderId": 12}), "the undo input is evaluated from the declaration: own output and workflow input");
    f.work("refundCard", json!({"refunded": true})).await;
    f.undo(&id).await;
    assert_eq!(f.undo_jobs(&id).await.iter().map(|j| j.1.clone()).collect::<Vec<_>>(), ["refundCard", "releaseStock"]);
    f.work("releaseStock", json!({"released": true})).await;
    f.undo(&id).await;
    let section = f.status(&id).await["run"]["compensation"].clone();
    assert_eq!(section["state"], "COMPLETED");
    assert_eq!(f.undo_jobs(&id).await.len(), 2);
    assert!(!f.expiry_is_null(&id).await);
}

#[tokio::test]
async fn a_compiled_saga_that_is_cancelled_is_undone_and_a_successful_one_leaves_no_rows() {
    let mut f = Fixture::with_facts("c_cancel", load(&compiled_source())).await;
    let id = f.enqueue(order(), "pk2").await;
    f.forward(&id).await;
    f.work("reserveStock", json!({"holdId": 5})).await;
    f.forward(&id).await;
    assert_eq!(f.cancel(&id).await["ok"], true);
    f.forward(&id).await;
    f.forward(&id).await;
    assert_eq!(f.parent(&id).await, ("CANCELLED".into(), None));
    assert!(f.undo(&id).await);
    assert_eq!(f.undo_jobs(&id).await.iter().map(|j| j.1.clone()).collect::<Vec<_>>(), ["releaseStock"]);
    f.work("releaseStock", json!({"released": true})).await;
    f.undo(&id).await;
    assert_eq!(f.status(&id).await["run"]["compensation"]["state"], "COMPLETED");

    // The happy path: the workflow succeeds, the armed rows are deleted, no compensating job exists.
    let ok = f.enqueue(order(), "pk3").await;
    f.forward(&ok).await;
    f.work("reserveStock", json!({"holdId": 5})).await;
    f.forward(&ok).await;
    f.work("chargeCard", json!({"chargeId": 77})).await;
    f.forward(&ok).await;
    f.work("shipOrder", json!({"trackingId": 3})).await;
    f.forward(&ok).await;
    f.work("notifyUser", json!({"sent": true})).await;
    f.forward(&ok).await;
    assert_eq!(f.parent(&ok).await.0, "SUCCEEDED");
    assert!(f.comp_rows(&ok).await.is_empty());
    assert!(f.undo_jobs(&ok).await.is_empty());
    assert!(f.status(&ok).await["run"].get("compensation").is_none());
}

#[tokio::test]
async fn a_compiled_saga_stops_at_an_unknown_step_and_continues_after_the_operator_settles_it() {
    // reserve, then charge and ship in parallel, notify after both: written in the language, not patched into the facts.
    let source = compiled_source()
        .replace("step ship { after charge;", "step ship { after reserve;")
        .replace("step notify { after ship;", "step notify { after charge, ship;");
    assert_ne!(source, compiled_source());
    let mut f = Fixture::with_facts("c_unknown", load(&source)).await;
    let id = f.enqueue(order(), "pk4").await;
    f.forward(&id).await;
    f.work("reserveStock", json!({"holdId": 5})).await;
    f.forward(&id).await;
    f.work("shipOrder", json!({"trackingId": 3})).await;
    let charge_job = f.work_fail("chargeCard", true).await;
    f.forward(&id).await;
    assert_eq!(f.parent(&id).await, ("FAILED".into(), Some("WIRE.EFFECT_UNKNOWN".into())));
    assert_eq!(f.comp_rows(&id).await, [row("ship", "PENDING", None), row("charge", "STEP_UNKNOWN", None), row("reserve", "PENDING", None)]);
    assert!(f.undo(&id).await);
    f.work("recallShipment", json!({"recalled": true})).await;
    f.undo(&id).await;
    for _ in 0..3 {
        f.undo(&id).await;
    }
    assert_eq!(f.undo_jobs(&id).await.len(), 1, "nothing is undone past the uncertain step");
    let section = f.status(&id).await["run"]["compensation"].clone();
    assert_eq!((section["state"].as_str(), section["reason"].as_str()), (Some("HALTED"), Some("UNKNOWN")));
    let cs = comp::Store::new(&f.schema).unwrap();
    f.settle_effect(&charge_job).await;
    assert!(cs.resolve_step_unknown(&*f.db, &id, "charge", &comp::StepResolution::NotApplied, "ops", "settled not-applied").await.unwrap());
    assert!(f.undo(&id).await);
    f.work("releaseStock", json!({"released": true})).await;
    f.undo(&id).await;
    assert_eq!(f.status(&id).await["run"]["compensation"]["state"], "COMPLETED");
}
