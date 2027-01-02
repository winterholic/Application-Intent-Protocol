//! BIZ-01 native proof: a workflow step `when` on a real PostgreSQL, through the exact private host `advance`/`signal`
//! functions and the real job store. No listener and no Worker process: a child job is claimed and finished through the same
//! `Store::claim`/`Store::finish` a Worker would call, so the coordinator sees genuine durable child rows.
//!
//! One branch executes and the other is bypassed (`SKIPPED` with the `when_false` marker), the steps after a bypass still
//! run, a service restart (a fresh runtime and connection over the same rows) continues to the same end state, and a stored
//! condition this build does not know holds the workflow instead of running the step unconditionally.
use super::*;
use crate::auth::{AuthError, Authenticator, Session};
use crate::server::{DeploymentFence, ReadExtensions, ServerOptions, WorkerLang};
use std::{future::Future, path::PathBuf, pin::Pin};
use tokio_postgres::Transaction;

const DB: &str = aip_test_support::test_database_url!();
const SOURCE: &str = include_str!("../../../../spikes/spike-v6-transport/tests/fixtures/workflow-when-branch.aip");
const WIRE: IdWire = IdWire::SafeNumber;
/// `(step, idx, state, error)`.
type Row = (String, i32, String, Option<String>);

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

struct Fixture {
    schema: String,
    facts: Value,
    rt: Runtime,
    db: spike_v2_read::OwnedConnection,
    grant: DurablePrincipal,
    approver: DurablePrincipal,
    contract: String,
    deployment: String,
}

fn load(source: &str) -> Value {
    spike_v1_fixture::load_str(source, spike_v1_fixture::Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution
}

impl Fixture {
    /// A service over `schema`. `create` builds the schema; a restart attaches to the rows that are already there.
    async fn open(schema: String, facts: Value, create: bool) -> Self {
        if create {
            aip_migrate::init_with_wire(DB, &schema, &facts, "safe").await.unwrap();
        }
        let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
        if create {
            db.batch_execute(&format!("INSERT INTO {schema}.aip_actors VALUES(1),(2); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1),('test','approver',2)")).await.unwrap();
        }
        let issued: i64 = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
        let deployment = spike_v1_fixture::digest(&facts);
        let contract = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, WIRE);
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
            db_pool: None,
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
            deployment: Some(DeploymentFence::new(schema.clone(), deployment.clone()).unwrap()),
            otlp: None,
        };
        Self { schema, facts, rt, db, grant, approver, contract, deployment }
    }
    async fn new(tag: &str) -> Self {
        Self::open(format!("aip_wf_when_{tag}_{}", std::process::id()), load(SOURCE), true).await
    }
    /// A service restart: a new connection, runtime and coordinator state over the same database rows.
    async fn restart(self) -> Self {
        let (schema, facts) = (self.schema.clone(), self.facts.clone());
        drop(self);
        Self::open(schema, facts, false).await
    }
    async fn start(&mut self, input: Value, key: &str) -> String {
        let spec = spec_of(&self.facts, "fulfil").unwrap();
        self.start_with(input, key, spec).await
    }
    async fn start_with(&mut self, input: Value, key: &str, spec: Spec) -> String {
        let store = wf::Store::new(&self.schema).unwrap();
        let tx = self.db.transaction().await.unwrap();
        guard(&tx, &self.rt, &self.grant).await.unwrap();
        authorize(&tx, &self.facts, "fulfil", &input, self.grant.actor_id, WIRE).await.unwrap();
        let run = store
            .start(
                &tx,
                NewRun {
                    owner: owner(&self.grant),
                    actor: self.grant.actor_id,
                    grant: serde_json::to_value(&self.grant).unwrap(),
                    operation: "fulfil".into(),
                    contract: self.contract.clone(),
                    deployment: self.deployment.clone(),
                    implementation: "workflow".into(),
                    input,
                    key: key.into(),
                    timeout_ms: spec.expire_ms,
                    max_attempts: 1,
                    ttl_ms: 86_400_000,
                    delay_ms: 0,
                    trace_id: None,
                },
                &spec,
            )
            .await
            .unwrap();
        tx.commit().await.unwrap();
        run.id
    }
    async fn pass(&mut self, id: &str) {
        let store = wf::Store::new(&self.schema).unwrap();
        let tx = self.db.transaction().await.unwrap();
        store.wake(&tx, id).await.unwrap();
        let due = store.lock_due(&tx).await.unwrap().expect("workflow due");
        assert_eq!(due.run_id, id);
        advance(&tx, &self.rt, &self.facts, WIRE, &self.schema, &store, &due).await.unwrap();
        tx.commit().await.unwrap();
    }
    /// What a Worker does with one queued child: claim it through the job store and finish it with `output(input)`.
    async fn work(&mut self, output: impl Fn(&Value) -> Value) -> String {
        let jobs = Store::new(&self.schema).unwrap();
        let tx = self.db.transaction().await.unwrap();
        let lease = jobs.claim(&tx, "test-worker").await.unwrap().expect("a queued child job");
        let operation = lease.operation.clone();
        let produced = output(&lease.input);
        assert!(jobs.finish(&tx, &lease, produced).await.unwrap());
        tx.commit().await.unwrap();
        operation
    }
    async fn signal(&mut self, id: &str, key: &str, payload: Value) -> std::result::Result<Value, &'static str> {
        let tx = self.db.transaction().await.unwrap();
        guard(&tx, &self.rt, &self.approver).await.unwrap();
        let result =
            signal(&tx, &self.rt, &self.facts, WIRE, &self.schema, &self.approver, &json!({"id":id,"signal":"approve","key":key,"payload":payload}))
                .await;
        tx.commit().await.unwrap();
        result
    }
    async fn rows(&self, id: &str) -> Vec<Row> {
        self.db
            .query(
                &format!("SELECT step,idx,state,error FROM {}.aip_workflow_steps WHERE run_id=$1::text::uuid ORDER BY step,idx", self.schema),
                &[&id],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)))
            .collect()
    }
    async fn jobs(&self, id: &str) -> Vec<(String, String, Value)> {
        self.db
            .query(
                &format!(
                    "SELECT operation,state,input FROM {}.aip_jobs WHERE idempotency_key LIKE $1 ORDER BY created_at,idempotency_key",
                    self.schema
                ),
                &[&format!("wf:{id}:%")],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| (r.get(0), r.get(1), r.get(2)))
            .collect()
    }
    async fn state(&self, id: &str) -> (String, Option<Value>, Option<String>) {
        let run = Store::new(&self.schema).unwrap().status(&*self.db, id, &owner(&self.grant)).await.unwrap().unwrap();
        let output = Store::new(&self.schema).unwrap().result(&*self.db, id, &owner(&self.grant)).await.unwrap().map(|result| result.output);
        (run.state, output, run.error)
    }
}

fn row(step: &str, state: &str, error: Option<&str>) -> Row {
    (step.into(), 0, state.into(), error.map(str::to_owned))
}
fn bypassed(step: &str) -> Row {
    row(step, "SKIPPED", Some("when_false"))
}
fn echo(input: &Value) -> Value {
    json!({"n": input["n"]})
}

#[tokio::test]
async fn native_workflow_bypasses_a_false_branch_continues_after_it_and_survives_a_restart() {
    let mut f = Fixture::new("off").await;
    let id = f.start(json!({"n": 12, "express": false, "approver": 2}), "off").await;
    assert_eq!(f.start(json!({"n": 12, "express": false, "approver": 2}), "off").await, id, "same key, same run");

    f.pass(&id).await;
    assert_eq!(
        f.rows(&id).await,
        vec![row("confirm", "PENDING", None), row("reserve", "DISPATCHED", None), row("rush", "PENDING", None), row("ship", "PENDING", None)],
        "the guard of rush is not asked while reserve still runs"
    );
    assert_eq!(f.work(echo).await, "stock");

    // Restart mid-flow: a new connection, runtime and coordinator over the same rows.
    let mut f = f.restart().await;
    f.pass(&id).await;
    assert_eq!(
        f.rows(&id).await,
        vec![row("confirm", "PENDING", None), row("reserve", "SUCCEEDED", None), bypassed("rush"), row("ship", "DISPATCHED", None)],
        "rush is bypassed in the SKIPPED state with the marker, and ship (which follows it) starts"
    );
    let jobs = f.jobs(&id).await;
    assert_eq!(jobs.iter().map(|j| (j.0.as_str(), j.1.as_str())).collect::<Vec<_>>(), [("stock", "SUCCEEDED"), ("shipOrder", "QUEUED")]);
    assert_eq!(jobs[1].2, json!({"n": 12}), "the bypassed step's job was never created; ship got reserve's output");
    // A replayed pass neither re-decides nor enqueues a second copy.
    f.pass(&id).await;
    f.pass(&id).await;
    assert_eq!(f.jobs(&id).await.len(), 2);
    assert_eq!(f.rows(&id).await[2], bypassed("rush"));

    assert_eq!(f.work(echo).await, "shipOrder");
    f.pass(&id).await;
    assert_eq!(
        f.rows(&id).await,
        vec![bypassed("confirm"), row("reserve", "SUCCEEDED", None), bypassed("rush"), row("ship", "SUCCEEDED", None)],
        "a bypassed wait step never opens"
    );
    assert_eq!(f.state(&id).await, ("SUCCEEDED".into(), Some(json!({"n": 12})), None), "bypassed steps do not fail the workflow");
    assert_eq!(f.jobs(&id).await.len(), 2, "no expedite job at any time");
}

#[tokio::test]
async fn native_workflow_runs_the_true_branch_and_the_guard_can_read_an_ancestor_output() {
    let mut f = Fixture::new("on").await;
    let executed = f.start(json!({"n": 12, "express": true, "approver": 2}), "on").await;
    f.pass(&executed).await;
    assert_eq!(f.work(echo).await, "stock");
    f.pass(&executed).await;
    assert_eq!(f.rows(&executed).await[2], row("rush", "DISPATCHED", None), "guard true: the step runs as an ordinary job");
    assert_eq!(f.work(echo).await, "expedite");
    f.pass(&executed).await;
    assert_eq!(f.work(echo).await, "shipOrder");
    f.pass(&executed).await;
    assert_eq!(f.rows(&executed).await[0], row("confirm", "WAITING", None), "express is true, so the wait step opens");
    f.signal(&executed, "s1", json!({"approved": true})).await.unwrap();
    f.pass(&executed).await;
    assert_eq!(f.state(&executed).await, ("SUCCEEDED".into(), Some(json!({"n": 12})), None));
    assert_eq!(f.jobs(&executed).await.iter().map(|j| j.0.clone()).collect::<Vec<_>>(), ["stock", "expedite", "shipOrder"]);

    // The same input, but reserve reports 5: the output of the ancestor (5 < 10) bypasses rush although express is true.
    let small = f.start(json!({"n": 5, "express": true, "approver": 2}), "small").await;
    f.pass(&small).await;
    assert_eq!(f.work(echo).await, "stock");
    f.pass(&small).await;
    assert_eq!(f.rows(&small).await[2], bypassed("rush"));
    assert_eq!(f.work(echo).await, "shipOrder");
    f.pass(&small).await;
    assert_eq!(f.rows(&small).await[0], row("confirm", "WAITING", None));
    f.signal(&small, "s2", json!({"approved": false})).await.unwrap();
    f.pass(&small).await;
    assert_eq!(f.state(&small).await, ("SUCCEEDED".into(), Some(json!({"n": 5})), None));
    assert_eq!(f.jobs(&small).await.iter().map(|j| j.0.clone()).collect::<Vec<_>>(), ["stock", "shipOrder"]);
}

#[tokio::test]
async fn native_workflow_is_held_when_the_stored_condition_is_not_one_this_build_knows() {
    let good = spec_of(&load(SOURCE), "fulfil").unwrap();
    let mut facts = load(SOURCE);
    facts["operations"]["fulfil"]["workflow"]["steps"][1]["when"] = json!({"xor": []});
    assert!(spec_of(&facts, "fulfil").is_none(), "the reader refuses the shape");
    let mut f = Fixture::open(format!("aip_wf_when_held_{}", std::process::id()), facts, true).await;
    let id = f.start_with(json!({"n": 12, "express": true, "approver": 2}), "held", good).await;
    for _ in 0..3 {
        f.pass(&id).await;
    }
    assert_eq!(
        f.rows(&id).await,
        vec![row("confirm", "PENDING", None), row("reserve", "PENDING", None), row("rush", "PENDING", None), row("ship", "PENDING", None)],
        "nothing starts, in particular not rush unconditionally"
    );
    assert!(f.jobs(&id).await.is_empty());
    assert_eq!(f.state(&id).await.0, "RUNNING");
}
