//! FLOW-02 P3: `aip service jobs compensation list|show|resume|waive` on a real PostgreSQL, driven through the library entry the
//! binary uses. No server and no Worker: the workflow rows, the forward and compensating child jobs and the unresolved effects are
//! written through the same job and workflow stores the host uses (a Worker's claim/finish/fail), and the journal settlements go
//! through the real `jobs effects settle`. The host that dispatches and settles the rows is proven in `engine/aip-transport`;
//! here every test ends by checking what the sweeper would see (`lock_due_run`) and what the operator left behind (audit rows).
//! The definition compiler cannot write `compensate` yet (P4), so the saga facts are the compiled base definition patched with the
//! hand-written golden shape. NOT covered: a Worker executing the compensating job with a real effect (F5), live MySQL.
use aip_execution::workflow::{self, Finish, Inst, Spec, State};
use aip_execution::workflow_compensate::{self as comp, CompState};
use aip_execution::{NewRun, QueueScope, Store};
use aip_service::{Command, Compensation, Effects, Jobs, SettleEffect};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};

const DB: &str = aip_test_support::test_database_url!();
const DB_ENV: &str = "AIP_COMP_CLI_TEST_DATABASE";
const BASE: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/workflow-saga-base.aip");
const GOLDEN: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/workflow-saga.facts.json");
const SECRET: &str = "business payload that must never be printed";
static NEXT: AtomicU64 = AtomicU64::new(0);

fn plain_facts() -> Value {
    spike_v1_fixture::load_str(BASE, spike_v1_fixture::Form::A).unwrap().execution
}

fn saga_facts() -> Value {
    let mut facts = plain_facts();
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    facts["operations"]["placeOrder"]["workflow"] = golden["workflow"].clone();
    facts
}

fn spec() -> Spec {
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    Spec::from_facts(&json!({"workflow": golden["workflow"]})).unwrap()
}

/// How a forward step ended before the run failed.
enum Fwd {
    Ok(Value),
    Failed,
    /// Failed with an effect whose outcome nobody observed (an unresolved journal row).
    Unknown,
}

struct Saga {
    run: String,
    /// The forward child of each step that has one.
    jobs: HashMap<&'static str, String>,
}

struct Fx {
    schema: String,
    infra: String,
    config: std::path::PathBuf,
    db: spike_v2_read::OwnedConnection,
    digest: String,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.config);
        for schema in [&self.schema, &self.infra] {
            let _ =
                std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).output();
        }
    }
}

const EFFECT_KEY: &str = "http.crm:abababababababababababababababababababababababababababababababab";

impl Fx {
    async fn new(tag: &str, facts: Value, provision: bool) -> Self {
        aip_test_support::validate_database_url(DB).expect("exclusive dedicated fixture database");
        // SAFETY: set before any thread of this test binary reads them; every test sets the same values.
        unsafe {
            std::env::set_var(DB_ENV, DB);
            std::env::set_var("AIP_OPERATOR", "ops-alice");
        }
        let schema = format!("aip_compcli_{tag}_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let infra = aip_execution::infrastructure_schema(&schema).unwrap();
        let config = std::env::temp_dir().join(format!("{schema}.json"));
        std::fs::write(
            &config,
            json!({"schema":schema,"database_url_env":DB_ENV,"auth":{"issuer":"test","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}})
                .to_string(),
        )
        .unwrap();
        aip_migrate::init_with_wire(DB, &schema, &facts, "safe").await.unwrap();
        let fx =
            Self { schema, infra, config, db: spike_v2_read::connect_owned_with_url(DB).await.unwrap(), digest: spike_v1_fixture::digest(&facts) };
        if provision {
            aip_service::run(Command::Provision { config: fx.config.clone() }).await.unwrap();
        }
        fx
    }
    async fn saga(tag: &str) -> Self {
        Self::new(tag, saga_facts(), true).await
    }

    fn wf(&self) -> workflow::Store {
        workflow::Store::new(&self.schema).unwrap()
    }
    fn comp(&self) -> comp::Store {
        comp::Store::new(&self.schema).unwrap()
    }
    fn jobs(&self) -> Store {
        Store::new(&self.schema).unwrap()
    }

    async fn compensation(&self, command: Compensation) -> Result<Value, Value> {
        aip_service::run(Command::Jobs { config: self.config.clone(), command: Jobs::Compensation { command } }).await
    }
    async fn list(&self, state: Option<&str>) -> Value {
        self.compensation(Compensation::List { state: state.map(Into::into), limit: 50 }).await.unwrap()
    }
    async fn show(&self, run: &str) -> Value {
        self.compensation(Compensation::Show { id: run.into() }).await.unwrap()
    }
    async fn resume(&self, run: &str) -> Result<Value, Value> {
        self.compensation(Compensation::Resume { id: run.into(), operator: "ops-bob".into(), reason: None, repin: false }).await
    }
    async fn waive(&self, run: &str, step: &str, reason: &str) -> Result<Value, Value> {
        self.compensation(Compensation::Waive { id: run.into(), step: step.into(), operator: "ops-bob".into(), reason: reason.into() }).await
    }
    async fn settle(&self, job: &str, outcome: &str) -> Value {
        aip_service::run(Command::Jobs {
            config: self.config.clone(),
            command: Jobs::Effects {
                command: Effects::Settle(SettleEffect {
                    run: job.into(),
                    key: EFFECT_KEY.into(),
                    outcome: Some(outcome.into()),
                    lookup: false,
                    operator: "ops-alice".into(),
                    reason: Some("provider console checked".into()),
                    status: (outcome == "applied").then_some(200),
                    body: (outcome == "applied").then(|| json!({"id": "ch_1"}).to_string()),
                    endpoint: None,
                    effect_name: None,
                    prefix: None,
                }),
            },
        })
        .await
        .unwrap()
    }
    async fn retry(&self, job: &str) -> Result<Value, Value> {
        aip_service::run(Command::Jobs { config: self.config.clone(), command: Jobs::Retry { id: job.into() } }).await
    }

    fn new_run(&self, operation: &str, key: &str, ttl_ms: i64) -> NewRun {
        NewRun {
            owner: "test|svc".into(),
            actor: 1,
            grant: json!({"issuer":"test","subject":"svc"}),
            operation: operation.into(),
            contract: "contract".into(),
            deployment: self.digest.clone(),
            implementation: "impl".into(),
            input: json!({"orderId": 12, "note": SECRET}),
            key: key.into(),
            timeout_ms: 10_000,
            max_attempts: 1,
            ttl_ms,
            delay_ms: 0,
            trace_id: None,
        }
    }

    /// One Worker turn on the next queued job of `operation`: `Some(output)` finishes it, `None` fails it. Returns the job id.
    async fn worker(&mut self, operation: &str, output: Option<Value>) -> String {
        let jobs = self.jobs();
        let tx = self.db.transaction().await.unwrap();
        let lease = jobs
            .claim_scoped(&tx, "test-worker", &[], &QueueScope::Only(vec![operation.into()]))
            .await
            .unwrap()
            .lease
            .unwrap_or_else(|| panic!("a queued {operation}"));
        match output {
            Some(output) => assert!(jobs.finish(&tx, &lease, output).await.unwrap()),
            None => assert!(jobs.fail(&tx, &lease, "WIRE.JOB_FAILED").await.unwrap()),
        }
        tx.commit().await.unwrap();
        lease.run_id.to_string()
    }
    async fn unresolved_effect(&self, job: &str) {
        self.db
            .execute(
                &format!(
                    "INSERT INTO {}.aip_effects(run_id,effect_key,request_digest,state) VALUES($1::text::uuid,$2,'digest','UNKNOWN')",
                    self.schema
                ),
                &[&job, &EFFECT_KEY],
            )
            .await
            .unwrap();
    }

    /// A saga run that failed after the given forward steps: reserve, charge, ship, notify in that order; steps not listed were
    /// never reached. The parent is FAILED and the undo rows are decided, as the host does at the end of a run.
    async fn failed_run(&mut self, plan: &[(&'static str, Fwd)]) -> Saga {
        let spec = spec();
        let operations = HashMap::from([("reserve", "reserveStock"), ("charge", "chargeCard"), ("ship", "shipOrder"), ("notify", "notifyUser")]);
        let key = format!("run-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        let run = self.wf().start(&*self.db, self.new_run("placeOrder", &key, 60_000), &spec).await.unwrap().id;
        let mut jobs = HashMap::new();
        for (step, outcome) in plan {
            let operation = operations[step];
            let child = self.jobs().enqueue(&*self.db, self.new_run(operation, &format!("wf:{run}:{step}:0"), 86_400_000)).await.unwrap().id;
            let (state, output) = match outcome {
                Fwd::Ok(output) => {
                    self.worker(operation, Some(output.clone())).await;
                    (State::Succeeded, Some(output))
                }
                Fwd::Failed => {
                    self.worker(operation, None).await;
                    (State::Failed, None)
                }
                Fwd::Unknown => {
                    self.worker(operation, None).await;
                    self.unresolved_effect(&child).await;
                    (State::Unknown, None)
                }
            };
            self.wf().set_state(&*self.db, &run, step, 0, state, Some(&child), output, None).await.unwrap();
            jobs.insert(*step, child);
        }
        self.wf().finish(&*self.db, &run, &Finish::Failed("WIRE.JOB_FAILED".into())).await.unwrap();
        let insts: Vec<Inst> = self
            .wf()
            .snapshot(&*self.db, &run)
            .await
            .unwrap()
            .iter()
            .map(|row| Inst {
                step: row.step.clone(),
                idx: row.idx,
                fan_n: row.fan_n,
                state: State::parse(&row.state).unwrap(),
                job_id: row.job_id.clone(),
                output: row.output.clone(),
                error: row.error.clone(),
                wait_expired: false,
            })
            .collect();
        self.comp().begin(&*self.db, &run, &insts, &BTreeSet::new()).await.unwrap();
        Saga { run, jobs }
    }

    /// The host dispatched the head step's compensating job and a Worker ran it: `Some(output)` succeeds, `None` fails.
    async fn undo(&mut self, saga: &Saga, step: &str, operation: &str, output: Option<Value>) -> String {
        let job =
            self.jobs().enqueue(&*self.db, self.new_run(operation, &Spec::comp_key(&saga.run, step), comp::COMP_CHILD_TTL_MS)).await.unwrap().id;
        assert!(self.comp().dispatched(&*self.db, &saga.run, step, &job).await.unwrap());
        let succeeded = output.is_some();
        self.worker(operation, output).await;
        let (state, error) = if succeeded { (CompState::Succeeded, None) } else { (CompState::Failed, Some("WIRE.JOB_FAILED")) };
        assert!(self.comp().mark(&*self.db, &saga.run, step, &[CompState::Dispatched], state, error).await.unwrap());
        job
    }
    /// The host looked at the run and found it halted: nothing is due until an operator acts.
    async fn halt(&self, saga: &Saga) {
        self.comp().clear_due(&*self.db, &saga.run).await.unwrap();
    }

    async fn rows(&self, run: &str) -> Vec<(String, String, Option<String>)> {
        self.db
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
    async fn row_of(&self, run: &str, step: &str) -> (String, Option<String>, Option<Value>) {
        let row = self
            .db
            .query_one(
                &format!("SELECT state,error,own_output FROM {}.aip_workflow_compensations WHERE run_id=$1::text::uuid AND step=$2", self.schema),
                &[&run, &step],
            )
            .await
            .unwrap();
        (row.get(0), row.get(1), row.get(2))
    }
    async fn job_state(&self, job: &str) -> (String, i32) {
        let row = self.db.query_one(&format!("SELECT state,attempt FROM {}.aip_jobs WHERE id=$1::text::uuid", self.schema), &[&job]).await.unwrap();
        (row.get(0), row.get(1))
    }
    /// The stored input of a compensating job as the host would have built it from the declaration (`refundCard`).
    async fn fit_input(&self, job: &str) {
        self.db
            .execute(
                &format!("UPDATE {}.aip_jobs SET input='{{\"chargeId\":77,\"orderId\":12}}'::jsonb WHERE id=$1::text::uuid", self.schema),
                &[&job],
            )
            .await
            .unwrap();
    }
    async fn job_count(&self) -> i64 {
        self.db.query_one(&format!("SELECT count(*) FROM {}.aip_jobs", self.schema), &[]).await.unwrap().get(0)
    }
    async fn expiry_is_null(&self, run: &str) -> bool {
        self.db
            .query_one(&format!("SELECT result_expires_at IS NULL FROM {}.aip_jobs WHERE id=$1::text::uuid", self.schema), &[&run])
            .await
            .unwrap()
            .get(0)
    }
    /// Whether the sweeper's own query would pick this run up now.
    async fn due(&mut self, run: &str) -> bool {
        let store = self.comp();
        let tx = self.db.transaction().await.unwrap();
        let due = store.lock_due_run(&tx).await.unwrap().is_some_and(|due| due.run_id == run);
        tx.rollback().await.unwrap();
        due
    }
    /// `(transition, request_key, operator, detail)` of the operator audit rows, oldest first.
    async fn audit(&self) -> Vec<(String, Option<String>, Option<String>, Value)> {
        self.db
            .query(&format!("SELECT transition,request_key,operator,after FROM {}.aip_audit WHERE via='operator' ORDER BY id", self.infra), &[])
            .await
            .unwrap()
            .iter()
            .map(|row| (row.get(0), row.get(1), row.get(2), row.get(3)))
            .collect()
    }
}

fn code(result: Result<Value, Value>) -> String {
    let error = result.expect_err("the command refuses");
    error["code"].as_str().unwrap_or_default().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn list_and_show_tell_the_operator_where_each_undo_stopped_without_any_payload() {
    let mut fx = Fx::saga("list").await;
    let ok = |n| Fwd::Ok(json!({ "chargeId": n }));
    // reserve, charge, ship done; notify failed. Undo order: ship, charge, reserve. `ship` is undone, `charge`'s undo fails.
    let saga = fx
        .failed_run(&[
            ("reserve", Fwd::Ok(json!({"holdId": 1}))),
            ("charge", ok(77)),
            ("ship", Fwd::Ok(json!({"trackingId": 5}))),
            ("notify", Fwd::Failed),
        ])
        .await;
    fx.undo(&saga, "ship", "recallShipment", Some(json!({"recalled": true, "secret": SECRET}))).await;
    let failing = fx.undo(&saga, "charge", "refundCard", None).await;
    fx.halt(&saga).await;
    // A run that is still being undone is listed as RUNNING.
    let running = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 2})))]).await;
    // A run with nothing to undo (its only succeeded step declared none) is not listed.
    let quiet = fx.failed_run(&[("notify", Fwd::Ok(json!({"sent": true})))]).await;

    let listed = fx.list(None).await;
    assert!(!listed.to_string().contains(SECRET), "a listing never prints job input or output: {listed}");
    let items = listed["compensations"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{listed}");
    let halted = items.iter().find(|item| item["runId"] == saga.run).unwrap();
    assert_eq!(halted["state"], "HALTED", "{halted}");
    assert_eq!((halted["reason"].as_str(), halted["code"].as_str()), (Some("FAILED"), Some("WIRE.COMPENSATION_FAILED")));
    assert_eq!(halted["head"]["step"], "charge");
    assert_eq!(halted["head"]["state"], "FAILED");
    assert_eq!(halted["compensationJob"], failing);
    assert_eq!(halted["operation"], "placeOrder");
    assert_eq!(items.iter().find(|item| item["runId"] == running.run).unwrap()["state"], "RUNNING");
    assert!(items.iter().all(|item| item["runId"] != quiet.run));
    assert_eq!(fx.list(Some("halted")).await["compensations"].as_array().unwrap().len(), 1);
    assert_eq!(fx.list(Some("RUNNING")).await["compensations"][0]["runId"], running.run);
    assert_eq!(code(fx.compensation(Compensation::List { state: Some("DONE".into()), limit: 50 }).await), "BAD_COMPENSATION_QUERY");
    assert_eq!(code(fx.compensation(Compensation::List { state: None, limit: 0 }).await), "BAD_COMPENSATION_QUERY");

    let shown = fx.show(&saga.run).await;
    assert!(!shown.to_string().contains(SECRET), "{shown}");
    let steps: Vec<(&str, &str)> =
        shown["steps"].as_array().unwrap().iter().map(|s| (s["step"].as_str().unwrap(), s["state"].as_str().unwrap())).collect();
    assert_eq!(steps, [("ship", "SUCCEEDED"), ("charge", "FAILED"), ("reserve", "PENDING")], "execution order is reverse declaration: {shown}");
    assert_eq!(shown["steps"][1]["operation"], "refundCard");
    assert_eq!(shown["steps"][1]["error"], "WIRE.JOB_FAILED");
    assert!(shown["next"].as_str().unwrap().contains("resume") && shown["next"].as_str().unwrap().contains("waive"), "{shown}");

    assert_eq!(code(fx.compensation(Compensation::Show { id: "not-a-uuid".into() }).await), "BAD_JOB_ID");
    assert_eq!(code(fx.compensation(Compensation::Show { id: uuid::Uuid::new_v4().to_string() }).await), "COMPENSATION_NOT_FOUND");
    // Nothing to undo is a finished undo, not a missing one.
    let finished = fx.show(&quiet.run).await;
    assert_eq!(finished["state"], "COMPLETED", "{finished}");
    // Reading leaves nothing behind.
    assert!(fx.audit().await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_redrives_the_same_failed_compensating_job_and_leaves_an_audit_row() {
    let mut fx = Fx::saga("redrive").await;
    let saga =
        fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Ok(json!({"chargeId": 77}))), ("ship", Fwd::Failed)]).await;
    // ship failed (not undone), so charge is the head and its undo fails.
    let child = fx.undo(&saga, "charge", "refundCard", None).await;
    fx.halt(&saga).await;
    // The effect journal of the failed job must survive the redrive (replay, not resend).
    fx.db
        .execute(
            &format!("INSERT INTO {}.aip_effects(run_id,effect_key,request_digest,state,result) VALUES($1::text::uuid,'http.crm:done','digest','SUCCEEDED','{{\"status\":200}}'::jsonb)", fx.schema),
            &[&child],
        )
        .await
        .unwrap();
    let jobs_before = fx.job_count().await;
    assert!(!fx.due(&saga.run).await, "a halted run is not due on its own");

    // The operator name and reason are validated before anything is touched.
    assert_eq!(
        code(fx.compensation(Compensation::Resume { id: saga.run.clone(), operator: " ".into(), reason: None, repin: false }).await),
        "BAD_COMPENSATION_INPUT"
    );
    assert_eq!(
        code(
            fx.compensation(Compensation::Resume { id: saga.run.clone(), operator: "ops".into(), reason: Some("x".repeat(1001)), repin: false })
                .await
        ),
        "BAD_COMPENSATION_INPUT"
    );
    assert_eq!(code(fx.resume("nope").await), "BAD_JOB_ID");
    assert_eq!(code(fx.resume(&uuid::Uuid::new_v4().to_string()).await), "COMPENSATION_NOT_FOUND");

    let resumed = fx.resume(&saga.run).await.unwrap();
    assert_eq!(
        (resumed["action"].as_str(), resumed["step"].as_str(), resumed["priorState"].as_str()),
        (Some("redriven"), Some("charge"), Some("FAILED")),
        "{resumed}"
    );
    assert_eq!(resumed["audited"], true);
    assert_eq!(fx.job_count().await, jobs_before, "the same job is redriven, no second compensating job exists");
    assert_eq!(fx.job_state(&child).await, ("QUEUED".into(), 0));
    assert_eq!(fx.row_of(&saga.run, "charge").await.0, "DISPATCHED");
    assert_eq!(
        fx.db
            .query_one(&format!("SELECT state FROM {}.aip_effects WHERE run_id=$1::text::uuid AND effect_key='http.crm:done'", fx.schema), &[&child])
            .await
            .unwrap()
            .get::<_, String>(0),
        "SUCCEEDED"
    );
    assert!(fx.due(&saga.run).await, "the sweeper picks the redriven job up");
    assert_eq!(fx.row_of(&saga.run, "reserve").await.0, "PENDING", "nothing behind the head moved");

    let audit = fx.audit().await;
    assert_eq!(audit.len(), 1, "{audit:?}");
    let (transition, request_key, operator, detail) = &audit[0];
    assert_eq!(transition, "$compensation.resume");
    assert_eq!(request_key.as_deref(), Some(format!("{}:charge", saga.run).as_str()));
    assert_eq!(operator.as_deref(), Some("ops-alice"), "the process identity; the declared name is in the detail");
    assert_eq!(
        (detail["runId"].as_str(), detail["step"].as_str(), detail["action"].as_str()),
        (Some(saga.run.as_str()), Some("charge"), Some("redriven"))
    );
    assert_eq!(detail["declaredOperator"], "ops-bob");
    assert!(!detail.to_string().contains(SECRET));

    // Running it again while the job is running changes nothing.
    assert_eq!(code(fx.resume(&saga.run).await), "COMPENSATION_NOT_HALTED");
    assert_eq!(fx.audit().await.len(), 1, "a refused command leaves no audit row");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_compensating_job_that_cannot_be_redriven_sends_the_operator_to_waive() {
    let mut fx = Fx::saga("noredrive").await;
    // Cancelled child.
    let cancelled = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1})))]).await;
    let child = fx.undo(&cancelled, "reserve", "releaseStock", None).await;
    fx.db.execute(&format!("UPDATE {}.aip_jobs SET state='CANCELLED' WHERE id=$1::text::uuid", fx.schema), &[&child]).await.unwrap();
    fx.halt(&cancelled).await;
    let refused = fx.resume(&cancelled.run).await.unwrap_err();
    assert_eq!(refused["code"], "COMPENSATION_NOT_REDRIVABLE", "{refused}");
    assert!(refused["message"].as_str().unwrap().contains("waive --step reserve"), "{refused}");

    // A child accepted by another deployment.
    let other = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1})))]).await;
    let child = fx.undo(&other, "reserve", "releaseStock", None).await;
    fx.db.execute(&format!("UPDATE {}.aip_jobs SET deployment_digest='older' WHERE id=$1::text::uuid", fx.schema), &[&child]).await.unwrap();
    fx.halt(&other).await;
    assert_eq!(code(fx.resume(&other.run).await), "WIRE.DEPLOYMENT_CHANGED");

    // A child whose retention window ended.
    let expired = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1})))]).await;
    let child = fx.undo(&expired, "reserve", "releaseStock", None).await;
    fx.db
        .execute(
            &format!("UPDATE {}.aip_jobs SET result_expires_at=clock_timestamp()-interval '1 minute' WHERE id=$1::text::uuid", fx.schema),
            &[&child],
        )
        .await
        .unwrap();
    fx.halt(&expired).await;
    assert_eq!(code(fx.resume(&expired.run).await), "JOB_EXPIRED");
    for saga in [&cancelled, &other, &expired] {
        assert_eq!(fx.row_of(&saga.run, "reserve").await.0, "FAILED", "a refused resume changes nothing");
        assert!(fx.expiry_is_null(&saga.run).await);
    }
    assert!(fx.audit().await.is_empty());

    // The exit is waive: the reason is mandatory, the row is recorded as handled by hand, and the last open row ends the undo.
    assert_eq!(code(fx.waive(&cancelled.run, "reserve", "  ").await), "BAD_COMPENSATION_INPUT");
    assert_eq!(code(fx.waive(&cancelled.run, "nonsense", "handled").await), "COMPENSATION_NOT_FOUND");
    assert!(fx.expiry_is_null(&cancelled.run).await);
    let waived = fx.waive(&cancelled.run, "reserve", "refunded by hand in the provider console, ticket 812").await.unwrap();
    assert_eq!((waived["action"].as_str(), waived["priorState"].as_str()), (Some("waived"), Some("FAILED")), "{waived}");
    assert_eq!(fx.row_of(&cancelled.run, "reserve").await.0, "WAIVED");
    assert!(!fx.expiry_is_null(&cancelled.run).await, "waiving the last open row gives the parent its normal result window back");
    let shown = fx.show(&cancelled.run).await;
    assert_eq!(shown["state"], "COMPLETED");
    let step = shown["steps"].as_array().unwrap().iter().find(|step| step["step"] == "reserve").unwrap();
    assert_eq!(
        (step["resolvedBy"].as_str(), step["resolution"].as_str()),
        (Some("ops-bob"), Some("refunded by hand in the provider console, ticket 812"))
    );
    // Waiving twice is refused; nothing is left to waive.
    assert_eq!(code(fx.waive(&cancelled.run, "reserve", "again").await), "COMPENSATION_NOT_WAIVABLE");
    assert_eq!(code(fx.resume(&cancelled.run).await), "COMPENSATION_NOT_HALTED");
    let audit = fx.audit().await;
    assert_eq!(audit.len(), 1, "{audit:?}");
    assert_eq!((audit[0].0.as_str(), audit[0].3["action"].as_str()), ("$compensation.waive", Some("waived")));
    assert_eq!(audit[0].1.as_deref(), Some(format!("{}:reserve", cancelled.run).as_str()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unknown_compensating_job_is_never_resent_until_the_operator_settles_its_effect() {
    let mut fx = Fx::saga("unknown_undo").await;
    let saga =
        fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Ok(json!({"chargeId": 77}))), ("ship", Fwd::Failed)]).await;
    let child = fx.undo(&saga, "charge", "refundCard", None).await;
    // The refund started a provider call and nobody observed the answer.
    fx.unresolved_effect(&child).await;
    assert!(fx.comp().mark(&*fx.db, &saga.run, "charge", &[CompState::Failed], CompState::Unknown, Some("WIRE.EFFECT_UNKNOWN")).await.unwrap());
    fx.halt(&saga).await;

    let listed = fx.list(Some("HALTED")).await;
    assert_eq!(listed["compensations"][0]["code"], "WIRE.EFFECT_UNKNOWN");
    assert_eq!(listed["compensations"][0]["unsettledEffects"], 1);
    let refused = fx.resume(&saga.run).await.unwrap_err();
    assert_eq!(refused["code"], "WIRE.EFFECT_UNKNOWN", "{refused}");
    assert!(refused["message"].as_str().unwrap().contains(&format!("effects settle --run {child}")), "{refused}");
    assert_eq!(fx.row_of(&saga.run, "charge").await.0, "UNKNOWN");
    assert_eq!(fx.job_state(&child).await.0, "FAILED");
    assert!(fx.audit().await.is_empty());

    // `effects settle` on a compensating child points at `compensation resume` as well as `jobs retry`.
    let settled = fx.settle(&child, "not-applied").await;
    assert_eq!(settled["nextCompensation"], format!("aip service jobs compensation resume --id {}", saga.run), "{settled}");
    assert!(settled["next"].as_str().unwrap().contains("jobs retry"), "{settled}");
    let jobs_before = fx.job_count().await;
    let resumed = fx.resume(&saga.run).await.unwrap();
    assert_eq!((resumed["action"].as_str(), resumed["priorState"].as_str()), (Some("redriven"), Some("UNKNOWN")), "{resumed}");
    assert_eq!(fx.job_count().await, jobs_before);
    assert_eq!(fx.job_state(&child).await.0, "QUEUED");
    assert_eq!(fx.row_of(&saga.run, "charge").await.0, "DISPATCHED");
    assert!(fx.due(&saga.run).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unknown_compensating_job_that_finished_after_settlement_completes_the_row_and_restores_retention() {
    let mut fx = Fx::saga("unknown_done").await;
    let saga = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1})))]).await;
    // The undo's job succeeded but its journal was left unresolved: the row is UNKNOWN, not done.
    let child = fx.undo(&saga, "reserve", "releaseStock", Some(json!({"released": true}))).await;
    fx.unresolved_effect(&child).await;
    fx.db
        .execute(
            &format!(
                "UPDATE {}.aip_workflow_compensations SET state='UNKNOWN',error='WIRE.EFFECT_UNKNOWN' WHERE run_id=$1::text::uuid AND step='reserve'",
                fx.schema
            ),
            &[&saga.run],
        )
        .await
        .unwrap();
    assert_eq!(code(fx.resume(&saga.run).await), "WIRE.EFFECT_UNKNOWN");
    fx.db
        .execute(
            &format!("UPDATE {}.aip_effects SET state='SUCCEEDED',result='{{\"status\":200}}'::jsonb WHERE run_id=$1::text::uuid", fx.schema),
            &[&child],
        )
        .await
        .unwrap();
    assert!(fx.expiry_is_null(&saga.run).await);
    let resumed = fx.resume(&saga.run).await.unwrap();
    assert_eq!(resumed["action"], "marked_succeeded", "{resumed}");
    assert_eq!(fx.row_of(&saga.run, "reserve").await.0, "SUCCEEDED");
    assert!(!fx.expiry_is_null(&saga.run).await, "the last undo finished: the parent has its result window again");
    assert_eq!(fx.show(&saga.run).await["state"], "COMPLETED");
    assert_eq!(fx.job_count().await, 3, "no job was created: parent, forward child, compensating child");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_step_whose_outcome_is_unknown_is_never_settled_without_settlement_evidence() {
    let mut fx = Fx::saga("evidence").await;
    // reserve ok, charge unknown (its undo reads charge's own output), ship and notify never ran.
    let saga = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Unknown)]).await;
    let forward = saga.jobs["charge"].clone();
    fx.halt(&saga).await;
    assert_eq!(
        fx.rows(&saga.run).await.iter().map(|(s, st, _)| (s.as_str(), st.as_str())).collect::<Vec<_>>(),
        [("ship", "SKIPPED"), ("charge", "STEP_UNKNOWN"), ("reserve", "PENDING")]
    );
    let listed = fx.list(None).await;
    assert_eq!(
        (listed["compensations"][0]["reason"].as_str(), listed["compensations"][0]["forwardJob"].as_str()),
        (Some("UNKNOWN"), Some(forward.as_str()))
    );
    assert!(fx.show(&saga.run).await["next"].as_str().unwrap().contains(&format!("effects settle --run {forward}")));

    // 1. The effect is still unresolved.
    assert_eq!(code(fx.resume(&saga.run).await), "WIRE.EFFECT_UNKNOWN");
    // 2. The journal row was resolved by some other means, leaving no settlement record: no evidence, no guess.
    fx.db
        .execute(
            &format!(
                "UPDATE {}.aip_effects SET state='FAILED',result='{{\"code\":\"WIRE.DELIVERY_FAILED\"}}'::jsonb WHERE run_id=$1::text::uuid",
                fx.schema
            ),
            &[&forward],
        )
        .await
        .unwrap();
    let refused = fx.resume(&saga.run).await.unwrap_err();
    assert_eq!(refused["code"], "COMPENSATION_EVIDENCE_REQUIRED", "{refused}");
    assert_eq!(fx.row_of(&saga.run, "charge").await.0, "STEP_UNKNOWN");
    assert!(fx.audit().await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_step_settled_not_applied_is_skipped_and_the_walk_continues_behind_it() {
    let mut fx = Fx::saga("notapplied").await;
    let saga = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Unknown)]).await;
    fx.halt(&saga).await;
    fx.settle(&saga.jobs["charge"], "not-applied").await;
    let resumed = fx.resume(&saga.run).await.unwrap();
    assert_eq!((resumed["action"].as_str(), resumed["step"].as_str()), (Some("step_settled_not_applied"), Some("charge")), "{resumed}");
    assert!(resumed["evidence"].as_str().unwrap().contains("not-applied"), "{resumed}");
    assert_eq!(fx.row_of(&saga.run, "charge").await, ("SKIPPED".into(), Some("settled_not_applied".into()), None));
    assert_eq!(fx.row_of(&saga.run, "reserve").await.0, "PENDING");
    assert!(fx.due(&saga.run).await, "the rows behind the settled step are now the sweeper's");
    let shown = fx.show(&saga.run).await;
    assert_eq!(shown["steps"][1]["resolvedBy"], "ops-bob");
    assert!(shown["steps"][1]["resolution"].as_str().unwrap().contains("settled not-applied"), "{shown}");
    let audit = fx.audit().await;
    assert_eq!(audit.len(), 1);
    assert_eq!((audit[0].0.as_str(), audit[0].3["action"].as_str()), ("$compensation.resume", Some("step_settled_not_applied")));
    assert_eq!(fx.job_count().await, 3, "parent + reserve + charge forward children; no undo job was created by the command");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_applied_step_whose_undo_reads_its_own_output_needs_the_job_retried_first() {
    let mut fx = Fx::saga("applied").await;
    let saga = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Unknown)]).await;
    let forward = saga.jobs["charge"].clone();
    fx.halt(&saga).await;
    fx.settle(&forward, "applied").await;
    let refused = fx.resume(&saga.run).await.unwrap_err();
    assert_eq!(refused["code"], "COMPENSATION_OWN_OUTPUT_REQUIRED", "{refused}");
    assert!(refused["message"].as_str().unwrap().contains(&format!("jobs retry --id {forward}")), "{refused}");
    assert_eq!(fx.row_of(&saga.run, "charge").await.0, "STEP_UNKNOWN");

    // The operator follows the guidance. Until the job has finished there is still no evidence.
    fx.retry(&forward).await.unwrap();
    let waiting = fx.resume(&saga.run).await.unwrap_err();
    assert_eq!(waiting["code"], "COMPENSATION_EVIDENCE_REQUIRED", "{waiting}");
    assert!(waiting["message"].as_str().unwrap().contains("QUEUED"), "{waiting}");
    fx.worker("chargeCard", Some(json!({"chargeId": 77}))).await;
    let resumed = fx.resume(&saga.run).await.unwrap();
    assert_eq!(resumed["action"], "step_settled_applied", "{resumed}");
    assert_eq!(fx.row_of(&saga.run, "charge").await, ("PENDING".into(), None, Some(json!({"chargeId": 77}))), "the undo gets the real output");
    assert!(fx.due(&saga.run).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_applied_step_whose_undo_does_not_read_its_output_is_undone_without_a_retry() {
    let mut fx = Fx::saga("applied_plain").await;
    // reserve is unknown; its undo reads only the input.
    let saga = fx.failed_run(&[("reserve", Fwd::Unknown)]).await;
    fx.halt(&saga).await;
    fx.settle(&saga.jobs["reserve"], "applied").await;
    let resumed = fx.resume(&saga.run).await.unwrap();
    assert_eq!(resumed["action"], "step_settled_applied", "{resumed}");
    assert_eq!(fx.row_of(&saga.run, "reserve").await, ("PENDING".into(), None, None));
    assert!(fx.due(&saga.run).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_step_that_stays_unknown_can_be_waived_and_its_effect_stays_visible() {
    let mut fx = Fx::saga("waive_unknown").await;
    let saga = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Unknown)]).await;
    fx.halt(&saga).await;
    let waived = fx.waive(&saga.run, "charge", "checked with the provider by phone: not charged").await.unwrap();
    assert_eq!(waived["priorState"], "STEP_UNKNOWN");
    assert!(waived["note"].as_str().unwrap().contains("effects list"), "{waived}");
    assert_eq!(fx.row_of(&saga.run, "charge").await.0, "WAIVED");
    assert!(fx.due(&saga.run).await, "reserve is next");
    let still = aip_service::run(Command::Jobs {
        config: fx.config.clone(),
        command: Jobs::Effects { command: Effects::List { run: Some(saga.jobs["charge"].clone()), limit: 10, lookup: false } },
    })
    .await
    .unwrap();
    assert_eq!(still["effects"].as_array().unwrap().len(), 1, "waive does not touch the effect journal: {still}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_head_held_for_a_revoked_principal_is_released_by_resume_or_waived_and_never_overridden() {
    let mut fx = Fx::saga("held").await;
    let saga = fx
        .failed_run(&[
            ("reserve", Fwd::Ok(json!({"holdId": 1}))),
            ("charge", Fwd::Ok(json!({"chargeId": 77}))),
            ("ship", Fwd::Ok(json!({"trackingId": 5}))),
        ])
        .await;
    // The host found the owner's principal revoked: the head `ship` is held, nothing is due.
    fx.comp().set_hold(&*fx.db, &saga.run, "ship", comp::HOLD_UNAUTHENTICATED).await.unwrap();
    fx.halt(&saga).await;
    assert!(!fx.due(&saga.run).await);
    let listed = fx.list(Some("HALTED")).await;
    assert_eq!(
        (listed["compensations"][0]["reason"].as_str(), listed["compensations"][0]["code"].as_str()),
        (Some("HELD"), Some("WIRE.UNAUTHENTICATED"))
    );
    assert_eq!(listed["compensations"][0]["head"]["hold"], "WIRE.UNAUTHENTICATED");
    assert!(fx.show(&saga.run).await["next"].as_str().unwrap().contains("principal"));

    // The principal was restored: resume releases the hold and the sweeper tries the head again.
    let resumed = fx.resume(&saga.run).await.unwrap();
    assert_eq!((resumed["action"].as_str(), resumed["step"].as_str()), (Some("hold_released"), Some("ship")), "{resumed}");
    assert_eq!(fx.row_of(&saga.run, "ship").await.0, "PENDING");
    assert!(fx.due(&saga.run).await);
    assert_eq!(fx.job_count().await, 4, "parent and three forward children: the command creates no job, the sweeper does");

    // It is still revoked: the host holds it again. The operator cannot force the undo, only record that it was handled by hand.
    fx.comp().set_hold(&*fx.db, &saga.run, "ship", comp::HOLD_UNAUTHENTICATED).await.unwrap();
    fx.halt(&saga).await;
    let waived = fx.waive(&saga.run, "ship", "recalled through the carrier's portal").await.unwrap();
    assert_eq!(waived["priorState"], "PENDING");
    assert_eq!(fx.row_of(&saga.run, "ship").await.0, "WAIVED");
    assert!(fx.due(&saga.run).await, "charge is next");
    // A step that is not stopped cannot be waived.
    assert_eq!(code(fx.waive(&saga.run, "charge", "no").await), "COMPENSATION_NOT_WAIVABLE");
    assert_eq!(fx.row_of(&saga.run, "charge").await.0, "PENDING");
    let audit = fx.audit().await;
    assert_eq!(
        audit.iter().map(|a| (a.0.as_str(), a.3["action"].as_str().unwrap())).collect::<Vec<_>>(),
        [("$compensation.resume", "hold_released"), ("$compensation.waive", "waived")]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_head_that_failed_before_its_job_existed_is_dispatched_again_and_never_gets_a_second_job() {
    let mut fx = Fx::saga("nojob").await;
    let saga = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1})))]).await;
    // The host could not build the job (the compensating operation was gone): FAILED with no job.
    assert!(fx.comp().mark(&*fx.db, &saga.run, "reserve", &[CompState::Pending], CompState::Failed, Some("WIRE.NOT_EXPOSED")).await.unwrap());
    fx.halt(&saga).await;
    let jobs_before = fx.job_count().await;
    let resumed = fx.resume(&saga.run).await.unwrap();
    assert_eq!(resumed["action"], "re_dispatched", "{resumed}");
    assert_eq!(fx.row_of(&saga.run, "reserve").await, ("PENDING".into(), None, None));
    assert!(fx.due(&saga.run).await);
    assert_eq!(fx.job_count().await, jobs_before, "the command never creates the job");
    // Once the parent's payload window is gone the undo cannot be built at all.
    let late = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1})))]).await;
    assert!(fx.comp().mark(&*fx.db, &late.run, "reserve", &[CompState::Pending], CompState::Failed, Some("WIRE.RESULT_EXPIRED")).await.unwrap());
    fx.db.execute(&format!("UPDATE {}.aip_jobs SET grant_data='{{}}'::jsonb WHERE id=$1::text::uuid", fx.schema), &[&late.run]).await.unwrap();
    fx.halt(&late).await;
    assert_eq!(code(fx.resume(&late.run).await), "COMPENSATION_NOT_REDRIVABLE");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pending_head_is_only_woken_and_a_finished_or_unstarted_undo_has_nothing_to_resume() {
    let mut fx = Fx::saga("wake").await;
    let saga = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1})))]).await;
    // Not yet looked at by the sweeper: due already, and resume only shortens the wait.
    let woken = fx.resume(&saga.run).await.unwrap();
    assert_eq!(woken["action"], "woken", "{woken}");
    assert_eq!(fx.row_of(&saga.run, "reserve").await.0, "PENDING");
    // Once its undo has finished there is nothing to resume.
    fx.undo(&saga, "reserve", "releaseStock", Some(json!({"released": true}))).await;
    assert_eq!(code(fx.resume(&saga.run).await), "COMPENSATION_NOT_HALTED");
    // A run that is still ACTIVE has armed rows only.
    let run = fx.wf().start(&*fx.db, fx.new_run("placeOrder", "active", 60_000), &spec()).await.unwrap().id;
    assert_eq!(code(fx.resume(&run).await), "COMPENSATION_NOT_FOUND");
    assert_eq!(code(fx.waive(&run, "reserve", "no").await), "COMPENSATION_NOT_WAIVABLE");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deployment_without_compensation_or_without_an_audit_table_says_so() {
    // No `compensate` declared: no table, every subcommand says so instead of failing on a missing relation.
    let fx = Fx::new("plain", plain_facts(), false).await;
    for command in [
        Compensation::List { state: None, limit: 5 },
        Compensation::Show { id: uuid::Uuid::new_v4().to_string() },
        Compensation::Resume { id: uuid::Uuid::new_v4().to_string(), operator: "ops".into(), reason: None, repin: false },
        Compensation::Waive { id: uuid::Uuid::new_v4().to_string(), step: "reserve".into(), operator: "ops".into(), reason: "r".into() },
    ] {
        assert_eq!(code(fx.compensation(command).await), "COMPENSATION_UNAVAILABLE");
    }

    // A saga deployment where no server ever started and nobody provisioned: the write happens and reports it was not audited.
    let mut fx = Fx::new("unaudited", saga_facts(), false).await;
    let saga = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1})))]).await;
    let child = fx.undo(&saga, "reserve", "releaseStock", None).await;
    fx.halt(&saga).await;
    let waived = fx.waive(&saga.run, "reserve", "handled").await.unwrap();
    assert_eq!(waived["audited"], false, "{waived}");
    assert_eq!(fx.row_of(&saga.run, "reserve").await.0, "WAIVED");
    let _ = child;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_audit_table_that_lacks_the_operator_columns_refuses_the_write_and_rolls_it_back() {
    let mut fx = Fx::saga("audit_refuse").await;
    let saga = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1})))]).await;
    fx.undo(&saga, "reserve", "releaseStock", None).await;
    fx.halt(&saga).await;
    fx.db.execute(&format!("ALTER TABLE {}.aip_audit DROP COLUMN operator", fx.infra), &[]).await.unwrap();
    let refused = fx.waive(&saga.run, "reserve", "handled").await.unwrap_err();
    assert_eq!(refused["code"], "AUDIT_FAILED", "{refused}");
    assert_eq!(fx.row_of(&saga.run, "reserve").await.0, "FAILED", "an unrecorded write is not made");
}

// ---------------------------------------------------------------------------------------------------------------------
// Review fixes: H2, M1, M2, M3, M5, L1, L2, L3
// ---------------------------------------------------------------------------------------------------------------------

/// H2: a plain `jobs retry` of a forward child of an ended saga ran the step's effect again, with nothing left to undo it. Only the
/// designed path (a step whose row is STEP_UNKNOWN and that declares an undo) may be redriven.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn jobs_retry_of_a_forward_step_of_an_ended_saga_is_refused_unless_its_row_is_step_unknown() {
    let mut fx = Fx::saga("retry_guard").await;
    // ship failed: the run ended, reserve and charge are to be undone, ship's forward job is FAILED and retryable by every other rule.
    let failed =
        fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Ok(json!({"chargeId": 77}))), ("ship", Fwd::Failed)]).await;
    let ship = failed.jobs["ship"].clone();
    let untouched = fx.job_state(&ship).await;
    let refused = fx.retry(&ship).await.unwrap_err();
    assert_eq!(refused["code"], "COMPENSATION_NOT_REDRIVABLE", "{refused}");
    let message = refused["message"].as_str().unwrap();
    assert!(
        message.contains(&failed.run) && message.contains("compensation resume") && message.contains("waive"),
        "guidance names the way on: {message}"
    );
    assert_eq!(fx.job_state(&ship).await, untouched, "the job was not touched");
    // A succeeded forward step (its row is PENDING) is refused the same way, before any other rule speaks.
    assert_eq!(code(fx.retry(&failed.jobs["reserve"]).await), "COMPENSATION_NOT_REDRIVABLE");
    assert!(fx.audit().await.is_empty(), "a refusal leaves no audit row");

    // A step with an unknown outcome and a declared undo: the designed path. Unsettled it is refused by the existing rule, settled it
    // is redriven.
    let unknown = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Unknown)]).await;
    fx.halt(&unknown).await;
    let forward = unknown.jobs["charge"].clone();
    assert_eq!(code(fx.retry(&forward).await), "WIRE.EFFECT_UNKNOWN", "unsettled: the existing rule, not the new one");
    fx.settle(&forward, "applied").await;
    fx.retry(&forward).await.unwrap();
    assert_eq!(fx.job_state(&forward).await.0, "QUEUED");

    // A step with an unknown outcome and NO declared undo (notify): redriving it could only apply an effect nothing will undo.
    let guard = fx
        .failed_run(&[
            ("reserve", Fwd::Ok(json!({"holdId": 1}))),
            ("charge", Fwd::Ok(json!({"chargeId": 77}))),
            ("ship", Fwd::Ok(json!({"trackingId": 5}))),
            ("notify", Fwd::Unknown),
        ])
        .await;
    fx.halt(&guard).await;
    fx.settle(&guard.jobs["notify"], "not-applied").await;
    let refused = fx.retry(&guard.jobs["notify"]).await.unwrap_err();
    assert_eq!(refused["code"], "COMPENSATION_NOT_REDRIVABLE", "{refused}");
    assert!(refused["message"].as_str().unwrap().contains("보상이 없어"), "{refused}");
    assert_eq!(fx.job_state(&guard.jobs["notify"]).await.0, "FAILED");

    // A workflow that is still running is not an ended saga: its forward children are unaffected (the guard reads the workflow state).
    let spec = spec();
    let active = fx.wf().start(&*fx.db, fx.new_run("placeOrder", "still-active", 60_000), &spec).await.unwrap().id;
    let child = fx.jobs().enqueue(&*fx.db, fx.new_run("reserveStock", &format!("wf:{active}:reserve:0"), 86_400_000)).await.unwrap().id;
    fx.worker("reserveStock", None).await;
    fx.retry(&child).await.unwrap();
    assert_eq!(fx.job_state(&child).await.0, "QUEUED");
}

/// `effects settle` on a job that belongs to a compensation row says where to continue, not only `jobs retry`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn effects_settle_of_a_forward_step_points_at_compensation_resume() {
    let mut fx = Fx::saga("settle_next").await;
    let saga = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Unknown)]).await;
    fx.halt(&saga).await;
    let settled = fx.settle(&saga.jobs["charge"], "not-applied").await;
    let next = settled["next"].as_str().unwrap();
    assert!(next.starts_with(&format!("aip service jobs compensation resume --id {}", saga.run)), "{settled}");
    assert!(!next.starts_with("aip service jobs retry"), "{settled}");
    assert_eq!(settled["nextCompensation"], format!("aip service jobs compensation resume --id {}", saga.run));
}

/// M1 (operator side): the halt of a step that declares no undo is resolved with the same evidence rules as any STEP_UNKNOWN row, and
/// the guidance never offers a `jobs retry` that could not undo anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unknown_step_without_an_undo_needs_settlement_evidence_and_is_then_skipped_whatever_the_answer() {
    for outcome in ["not-applied", "applied"] {
        let mut fx = Fx::saga(&format!("guard_{}", outcome.replace('-', "_"))).await;
        let saga = fx
            .failed_run(&[
                ("reserve", Fwd::Ok(json!({"holdId": 1}))),
                ("charge", Fwd::Ok(json!({"chargeId": 77}))),
                ("ship", Fwd::Ok(json!({"trackingId": 5}))),
                ("notify", Fwd::Unknown),
            ])
            .await;
        fx.halt(&saga).await;
        let forward = saga.jobs["notify"].clone();
        assert_eq!(
            fx.rows(&saga.run).await.iter().map(|(s, st, _)| (s.as_str(), st.as_str())).collect::<Vec<_>>(),
            [("notify", "STEP_UNKNOWN"), ("ship", "PENDING"), ("charge", "PENDING"), ("reserve", "PENDING")],
            "the walk halts before ship"
        );
        let listed = fx.list(Some("HALTED")).await;
        assert_eq!(
            (
                listed["compensations"][0]["reason"].as_str(),
                listed["compensations"][0]["head"]["step"].as_str(),
                listed["compensations"][0]["forwardJob"].as_str()
            ),
            (Some("UNKNOWN"), Some("notify"), Some(forward.as_str())),
            "{listed}"
        );
        let shown = fx.show(&saga.run).await;
        let next = shown["next"].as_str().unwrap();
        assert!(next.contains(&format!("effects settle --run {forward}")) && !next.contains("jobs retry --id"), "{shown}");
        // Unsettled, then resolved by other means without a record: refused; only a recorded settlement decides.
        assert_eq!(code(fx.resume(&saga.run).await), "WIRE.EFFECT_UNKNOWN");
        fx.settle(&forward, outcome).await;
        let resumed = fx.resume(&saga.run).await.unwrap();
        assert_eq!(resumed["step"], "notify", "{resumed}");
        let (state, error, own) = fx.row_of(&saga.run, "notify").await;
        assert_eq!((state.as_str(), own), ("SKIPPED", None), "{outcome}");
        assert_eq!(error.as_deref(), Some(if outcome == "applied" { "settled_applied_no_undo" } else { "settled_not_applied" }));
        assert_eq!(fx.row_of(&saga.run, "ship").await.0, "PENDING", "the declared rows are next, in reverse order");
        assert!(fx.due(&saga.run).await);
        assert_eq!(fx.job_count().await, 5, "parent and four forward children; the command made no job");
    }
}

/// M2 (operator side): a compensating job whose recorded outcome is of the unknown class is unresolved whatever its result window.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unknown_class_outcome_of_a_compensating_job_stays_unresolved_after_its_result_window() {
    let mut fx = Fx::saga("m2_cli").await;
    let saga =
        fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Ok(json!({"chargeId": 77}))), ("ship", Fwd::Failed)]).await;
    let child = fx.undo(&saga, "charge", "refundCard", None).await;
    fx.db
        .batch_execute(&format!(
            "INSERT INTO {s}.aip_effects(run_id,effect_key,request_digest,state,result) VALUES('{child}'::uuid,'http.crm:k','d','FAILED','{{\"code\":\"WIRE.COMMIT_UNKNOWN\"}}'::jsonb); \
             UPDATE {s}.aip_jobs SET result_expires_at=clock_timestamp()-interval '1 hour' WHERE id='{child}'::uuid",
            s = fx.schema
        ))
        .await
        .unwrap();
    assert!(fx.comp().mark(&*fx.db, &saga.run, "charge", &[CompState::Failed], CompState::Unknown, Some("WIRE.EFFECT_UNKNOWN")).await.unwrap());
    fx.halt(&saga).await;
    let listed = fx.list(Some("HALTED")).await;
    assert_eq!(listed["compensations"][0]["unsettledEffects"], 1, "{listed}");
    let refused = fx.resume(&saga.run).await.unwrap_err();
    assert_eq!(refused["code"], "WIRE.EFFECT_UNKNOWN", "a window that is over does not make a provider's unknown answer known: {refused}");
    assert_eq!(fx.row_of(&saga.run, "charge").await.0, "UNKNOWN");
    assert!(fx.audit().await.is_empty());
}

/// M3: `resume --repin` moves a FAILED compensating job onto the current deployment when the undo operation still exists with a
/// compatible input contract; the sweeper then does the pinning (`engine/aip-transport`, proven there). Otherwise it refuses.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_repin_is_explicit_audited_and_refused_when_the_undo_operation_is_gone_or_the_input_does_not_fit() {
    let mut fx = Fx::saga("repin").await;
    let saga =
        fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Ok(json!({"chargeId": 77}))), ("ship", Fwd::Failed)]).await;
    let child = fx.undo(&saga, "charge", "refundCard", None).await;
    fx.fit_input(&child).await;
    fx.halt(&saga).await;
    let repin =
        |reason: Option<&str>| Compensation::Resume { id: saga.run.clone(), operator: "ops-bob".into(), reason: reason.map(Into::into), repin: true };

    // Redeployed with a changed undo operation: the job's pinned deployment is gone, so a plain resume cannot redrive it.
    let mut facts = saga_facts();
    facts["operations"]["refundCard"]["deadlineMs"] = json!(45_000);
    redeploy(&fx, &facts).await;
    assert_eq!(code(fx.resume(&saga.run).await), "WIRE.DEPLOYMENT_CHANGED", "without the explicit flag nothing moves");
    assert!(fx.audit().await.is_empty());
    let before = fx.job_count().await;
    let done = fx.compensation(repin(Some("fixed refund worker rolled out"))).await.unwrap();
    assert_eq!(
        (done["action"].as_str(), done["step"].as_str(), done["priorState"].as_str()),
        (Some("repin_requested"), Some("charge"), Some("FAILED")),
        "{done}"
    );
    assert_eq!(fx.job_count().await, before, "the same job, no second compensating job");
    let (state, _, _) = fx.row_of(&saga.run, "charge").await;
    assert_eq!(state, "PENDING", "the sweeper picks the row up and pins its job");
    let row_job: Option<String> = fx
        .db
        .query_one(
            &format!("SELECT job_id::text FROM {}.aip_workflow_compensations WHERE run_id=$1::text::uuid AND step='charge'", fx.schema),
            &[&saga.run],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(row_job.as_deref(), Some(child.as_str()), "the row keeps its job");
    assert_eq!(fx.job_state(&child).await.0, "FAILED", "the command itself never touches the job");
    assert!(fx.due(&saga.run).await);
    let audit = fx.audit().await;
    assert_eq!(audit.len(), 1, "{audit:?}");
    assert_eq!(audit[0].3["action"], "repin_requested");
    assert_eq!(audit[0].3["reason"], "fixed refund worker rolled out");

    // The flag is only for a halt on a failed or unknown undo job.
    let mut other = Fx::saga("repin_other").await;
    let unknown = other.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Unknown)]).await;
    other.halt(&unknown).await;
    let refused = other
        .compensation(Compensation::Resume { id: unknown.run.clone(), operator: "ops-bob".into(), reason: None, repin: true })
        .await
        .unwrap_err();
    assert_eq!(refused["code"], "BAD_COMPENSATION_INPUT", "{refused}");

    // The undo operation no longer exists: refuse and point at waive.
    let mut gone = Fx::saga("repin_gone").await;
    let saga =
        gone.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Ok(json!({"chargeId": 77}))), ("ship", Fwd::Failed)]).await;
    let child = gone.undo(&saga, "charge", "refundCard", None).await;
    gone.fit_input(&child).await;
    gone.halt(&saga).await;
    let mut facts = saga_facts();
    facts["operations"].as_object_mut().unwrap().remove("refundCard");
    redeploy(&gone, &facts).await;
    let refused =
        gone.compensation(Compensation::Resume { id: saga.run.clone(), operator: "ops-bob".into(), reason: None, repin: true }).await.unwrap_err();
    assert_eq!(refused["code"], "COMPENSATION_NOT_REDRIVABLE", "{refused}");
    assert!(refused["message"].as_str().unwrap().contains("waive"), "{refused}");
    assert_eq!(gone.row_of(&saga.run, "charge").await.0, "FAILED");
    assert!(gone.audit().await.is_empty());

    // The undo operation's input changed and the stored input no longer fits.
    let mut shape = Fx::saga("repin_shape").await;
    let saga =
        shape.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Ok(json!({"chargeId": 77}))), ("ship", Fwd::Failed)]).await;
    let child = shape.undo(&saga, "charge", "refundCard", None).await;
    shape.fit_input(&child).await;
    shape.halt(&saga).await;
    let mut facts = saga_facts();
    facts["operations"]["refundCard"]["input"].as_array_mut().unwrap().push(json!(["reason", "Text"]));
    redeploy(&shape, &facts).await;
    let refused =
        shape.compensation(Compensation::Resume { id: saga.run.clone(), operator: "ops-bob".into(), reason: None, repin: true }).await.unwrap_err();
    assert_eq!(refused["code"], "COMPENSATION_NOT_REDRIVABLE", "{refused}");
    assert!(refused["message"].as_str().unwrap().contains("입력 계약"), "{refused}");
    assert_eq!(shape.row_of(&saga.run, "charge").await.0, "FAILED");
}

/// The migration marker and the deployed facts, as a redeploy leaves them.
async fn redeploy(fx: &Fx, facts: &Value) {
    fx.db
        .execute(
            &format!("UPDATE {}.aip_migrate_meta SET facts_digest=$1,facts=$2 WHERE singleton=true", fx.schema),
            &[&spike_v1_fixture::digest(facts), facts],
        )
        .await
        .unwrap();
}

/// M5: a job with two effects applied one before the other was left unknown. Settling the second as not-applied says nothing about the
/// first: the journal says it was applied, so the step is undone, not skipped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_step_whose_journal_shows_an_applied_effect_is_undone_even_when_the_unknown_one_was_not_applied() {
    let mut fx = Fx::saga("multi_effect").await;
    let saga = fx.failed_run(&[("reserve", Fwd::Unknown)]).await;
    fx.halt(&saga).await;
    let forward = saga.jobs["reserve"].clone();
    fx.db
        .execute(
            &format!("INSERT INTO {}.aip_effects(run_id,effect_key,request_digest,state,result) VALUES($1::text::uuid,'http.crm:first','digest','SUCCEEDED','{{\"status\":200}}'::jsonb)", fx.schema),
            &[&forward],
        )
        .await
        .unwrap();
    fx.settle(&forward, "not-applied").await;
    let resumed = fx.resume(&saga.run).await.unwrap();
    assert_eq!(resumed["action"], "step_settled_applied", "{resumed}");
    assert_eq!(fx.row_of(&saga.run, "reserve").await, ("PENDING".into(), None, None), "undone, not skipped");
    assert!(fx.due(&saga.run).await);
}

/// L1: a row whose job a plain `jobs retry` put back in flight cannot be waived.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn waive_is_refused_while_the_rows_job_is_queued_again_and_allowed_once_it_has_ended() {
    let mut fx = Fx::saga("waive_inflight").await;
    let saga =
        fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Ok(json!({"chargeId": 77}))), ("ship", Fwd::Failed)]).await;
    let child = fx.undo(&saga, "charge", "refundCard", None).await;
    fx.halt(&saga).await;
    fx.retry(&child).await.unwrap();
    assert_eq!(fx.job_state(&child).await.0, "QUEUED");
    let refused = fx.waive(&saga.run, "charge", "by hand").await.unwrap_err();
    assert_eq!(refused["code"], "COMPENSATION_NOT_WAIVABLE", "{refused}");
    assert!(refused["message"].as_str().unwrap().contains("실행 중"), "{refused}");
    assert_eq!(fx.row_of(&saga.run, "charge").await.0, "FAILED");
    assert!(fx.audit().await.is_empty());
    fx.worker("refundCard", None).await;
    fx.waive(&saga.run, "charge", "by hand").await.unwrap();
    assert_eq!(fx.row_of(&saga.run, "charge").await.0, "WAIVED");
}

/// L2: the operator's reason is kept on the row and in the audit detail for every resume action, not only for a settlement.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_reason_of_every_resume_action_is_stored_on_the_row_and_in_the_audit_detail() {
    let mut fx = Fx::saga("reason").await;
    let with =
        |reason: &str, run: &str| Compensation::Resume { id: run.into(), operator: "ops-bob".into(), reason: Some(reason.into()), repin: false };
    // redriven
    let saga =
        fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Ok(json!({"chargeId": 77}))), ("ship", Fwd::Failed)]).await;
    fx.undo(&saga, "charge", "refundCard", None).await;
    fx.halt(&saga).await;
    assert_eq!(fx.compensation(with("provider fixed their outage", &saga.run)).await.unwrap()["action"], "redriven");
    let shown = fx.show(&saga.run).await;
    let step = shown["steps"].as_array().unwrap().iter().find(|s| s["step"] == "charge").unwrap();
    assert!(step["resolution"].as_str().unwrap().contains("provider fixed their outage"), "{shown}");
    assert_eq!(step["resolvedBy"], "ops-bob");
    // settled not-applied
    let unknown = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Unknown)]).await;
    fx.halt(&unknown).await;
    fx.settle(&unknown.jobs["charge"], "not-applied").await;
    assert_eq!(fx.compensation(with("console says no charge", &unknown.run)).await.unwrap()["action"], "step_settled_not_applied");
    // hold released
    let held = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1})))]).await;
    fx.comp().set_hold(&*fx.db, &held.run, "reserve", comp::HOLD_UNAUTHENTICATED).await.unwrap();
    assert_eq!(fx.compensation(with("principal re-enabled", &held.run)).await.unwrap()["action"], "hold_released");
    // re-dispatched (the row failed before its job existed)
    let fresh = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1})))]).await;
    assert!(fx.comp().mark(&*fx.db, &fresh.run, "reserve", &[CompState::Pending], CompState::Failed, Some("WIRE.NOT_EXPOSED")).await.unwrap());
    fx.halt(&fresh).await;
    assert_eq!(fx.compensation(with("operation exposed again", &fresh.run)).await.unwrap()["action"], "re_dispatched");

    let audit = fx.audit().await;
    let reasons: Vec<(&str, &str)> = audit.iter().map(|a| (a.3["action"].as_str().unwrap(), a.3["reason"].as_str().unwrap_or("-"))).collect();
    assert_eq!(
        reasons,
        [
            ("redriven", "provider fixed their outage"),
            ("step_settled_not_applied", "console says no charge"),
            ("hold_released", "principal re-enabled"),
            ("re_dispatched", "operation exposed again")
        ]
    );
    for (run, step) in [(&unknown.run, "charge"), (&held.run, "reserve"), (&fresh.run, "reserve")] {
        let shown = fx.show(run).await;
        let row = shown["steps"].as_array().unwrap().iter().find(|s| s["step"] == step).unwrap();
        assert!(row["resolution"].as_str().is_some_and(|text| text.contains("operator: ")), "{shown}");
    }
}

/// L3: the state filter and the page are decided in SQL, so a filtered listing is not cut by unrelated runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn list_filters_by_state_before_it_pages_and_says_when_more_exist() {
    let mut fx = Fx::saga("list_sql").await;
    let mut halted = vec![];
    for _ in 0..3 {
        let saga = fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 1}))), ("charge", Fwd::Unknown)]).await;
        fx.halt(&saga).await;
        halted.push(saga.run);
    }
    // More running runs than the page, created after the halted ones (a newest-first read would have filled the page with them).
    let mut running = vec![];
    for _ in 0..3 {
        running.push(fx.failed_run(&[("reserve", Fwd::Ok(json!({"holdId": 2})))]).await.run);
    }
    let page = fx.compensation(Compensation::List { state: Some("halted".into()), limit: 2 }).await.unwrap();
    assert_eq!(page["compensations"].as_array().unwrap().len(), 2, "{page}");
    assert_eq!(page["truncated"], true);
    assert!(
        page["compensations"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["state"] == "HALTED" && halted.contains(&item["runId"].as_str().unwrap().to_string()))
    );
    let all = fx.compensation(Compensation::List { state: Some("halted".into()), limit: 3 }).await.unwrap();
    assert_eq!((all["compensations"].as_array().unwrap().len(), all["truncated"].clone()), (3, json!(false)), "{all}");
    let run = fx.compensation(Compensation::List { state: Some("running".into()), limit: 50 }).await.unwrap();
    let mut listed: Vec<String> = run["compensations"].as_array().unwrap().iter().map(|item| item["runId"].as_str().unwrap().to_string()).collect();
    listed.sort();
    running.sort();
    assert_eq!(listed, running);
    assert_eq!(fx.list(None).await["compensations"].as_array().unwrap().len(), 6);
}
