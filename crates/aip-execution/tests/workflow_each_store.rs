//! BIZ-02 boundary and failure matrix for the workflow `each` fan-out, on a real PostgreSQL, store level, no Worker.
//!
//! The coordinator that really runs a workflow is `advance` in `engine/aip-transport/src/durable/workflows.rs`; it is private to
//! the transport. `Flow::pass` below is a test-local copy of its decision loop over the same public pieces it uses
//! (`workflow::Store::{snapshot, expand, set_state, finish}`, `workflow::settle_child`, `workflow::plan`,
//! `Spec::child_key`, `jobs::Store::{enqueue, cancel}`), so what is proved here is: the plan, the persisted step rows, the child
//! job rows and their idempotent keys behave as specified at every edge. It does NOT prove the transport wiring (authorization
//! of children, the guard on the grant, `schedule_next` timing); the Worker-based tests in
//! `spikes/spike-v6-transport/tests/workflow_jobs.rs` run that wiring. Children are played by the test through the ordinary job
//! store (`claim`, `finish`, `fail`, `acknowledge_cancel`); nothing here starts a Worker.
//!
//! Every expectation is taken from `spec/definition-syntax.md` (workflow, `each`, `failure`) and the documented constants
//! (`MAX_PARALLEL` 16, `each` `max` 1..16, list bound 1..64, 32 steps, 256 instances); nothing new is asserted.
use aip_execution::workflow::{self, Finish, Inst, MAX_PARALLEL, Mode, Spec, State};
use aip_execution::{Lease, NewRun, Store, application_schema, ddl};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_postgres::{Client, NoTls};

const DB: &str = aip_test_support::test_database_url!();
const OWNER: &str = "https://issuer.example|subject-1";
const DEPLOYMENT: &str = "deployment-a";
/// The same bound the transport coordinator uses for its planning loop (`MAX_ROUNDS`).
const MAX_ROUNDS: usize = 8;
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Db {
    client: Client,
    schema: String,
}

impl Db {
    async fn new() -> Self {
        let schema = format!("aip_wfeach_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let (client, connection) = tokio_postgres::connect(DB, NoTls).await.expect("connect to local test PostgreSQL");
        tokio::spawn(async move {
            let _ = connection.await;
        });
        client.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        client.batch_execute(&ddl(&schema).unwrap()).await.unwrap();
        client.batch_execute(&workflow::ddl(&schema).unwrap()).await.unwrap();
        let effects = application_schema::ddl(&schema, application_schema::Features { jobs: true, ..Default::default() })
            .unwrap()
            .into_iter()
            .find(|sql| sql.starts_with(&format!("CREATE TABLE {schema}.aip_effects ")))
            .unwrap();
        client.batch_execute(&effects).await.unwrap();
        Self { client, schema }
    }
    fn jobs(&self) -> Store {
        Store::new(&self.schema).unwrap()
    }
    fn store(&self) -> workflow::Store {
        workflow::Store::new(&self.schema).unwrap()
    }
    async fn count(&self, sql: &str) -> i64 {
        self.client.query_one(&sql.replace("{S}", &self.schema), &[]).await.unwrap().get(0)
    }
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

/// `fetch` fans out over `input.urls`; `merge` (optional) needs every fetched length; the result reports counts and the total.
fn facts(failure: &str, max: i64, bound: i64, with_merge: bool) -> Value {
    let mut steps = vec![
        json!({"name":"fetch","after":[],"operation":"fetchPage","each":{"over":{"path":["input","urls"]},"as":"url","max":max,"bound":bound},"with":{"url":{"path":["url"]}}}),
    ];
    let mut result = json!({"ok":{"path":["fetch","succeeded"]},"failed":{"path":["fetch","failed"]}});
    if with_merge {
        steps.push(json!({"name":"merge","after":["fetch"],"operation":"mergePages","with":{"lengths":{"path":["fetch","length"]}}}));
        result["total"] = json!({"path":["merge","total"]});
    }
    json!({"workflow": {"expireMs": 3_600_000, "failure": failure, "steps": steps, "result": result}})
}

fn spec(failure: &str, max: i64, bound: i64, with_merge: bool) -> Spec {
    Spec::from_facts(&facts(failure, max, bound, with_merge)).expect("a valid declaration")
}

fn urls(n: usize) -> Value {
    json!({"urls": (0..n).map(|i| format!("u{i}")).collect::<Vec<_>>()})
}

fn start(key: &str, input: Value, expire_ms: i64) -> NewRun {
    NewRun {
        owner: OWNER.into(),
        actor: 7,
        grant: json!({"issuer":"https://issuer.example","subject":"subject-1"}),
        operation: "crawl".into(),
        contract: "contract-a".into(),
        deployment: DEPLOYMENT.into(),
        implementation: "workflow".into(),
        input,
        key: key.into(),
        timeout_ms: expire_ms,
        max_attempts: 1,
        ttl_ms: 60_000,
        delay_ms: 0,
        trace_id: None,
    }
}

/// The run the coordinator enqueues for one instance: the same fields on every attempt, so the deterministic key converges.
fn child_run(run: &str, step: &str, idx: i32, operation: &str, input: Value) -> NewRun {
    let mut child = start(&Spec::child_key(run, step, idx), input, 30_000);
    child.operation = operation.into();
    child.implementation = "sha256:impl-a".into();
    child.ttl_ms = 86_400_000;
    child
}

/// What one pass decided and did.
#[derive(Debug, Default)]
struct Pass {
    /// `(step, idx, replayed)`: children this pass enqueued; `replayed` when the deterministic key already had a run.
    dispatched: Vec<(String, i32, bool)>,
    cancel_requested: usize,
    finish: Option<Finish>,
}

/// A test-local copy of `advance`'s decision loop (see the module comment). `Flow` keeps no state of its own besides what it
/// was started with, so creating a second `Flow` for the same run is a restart of the coordinator.
struct Flow<'a> {
    db: &'a Db,
    spec: Spec,
    run: String,
    input: Value,
}

impl<'a> Flow<'a> {
    async fn start(db: &'a Db, spec: Spec, key: &str, input: Value) -> Flow<'a> {
        let run = db.store().start(&db.client, start(key, input.clone(), spec.expire_ms), &spec).await.unwrap().id;
        Flow { db, spec, run, input }
    }

    /// A restarted coordinator: the same persisted run, none of the previous object's memory.
    fn restarted(&self) -> Flow<'a> {
        Flow { db: self.db, spec: self.spec.clone(), run: self.run.clone(), input: self.input.clone() }
    }

    async fn mode(&self) -> Mode {
        let row = self
            .db
            .client
            .query_one(
                &format!("SELECT state,run_deadline<=clock_timestamp() FROM {}.aip_jobs WHERE id=$1::text::uuid", self.db.schema),
                &[&self.run],
            )
            .await
            .unwrap();
        match (row.get::<_, String>(0).as_str(), row.get::<_, bool>(1)) {
            ("CANCEL_REQUESTED", _) => Mode::Cancel,
            ("RUNNING", true) => Mode::Expire,
            ("RUNNING", false) => Mode::Run,
            _ => Mode::Expire,
        }
    }

    /// `PG_UNSETTLED_EFFECT` reduced to what these tests write: a journal row that is neither SUCCEEDED nor FAILED.
    async fn unsettled(&self, job: &str) -> bool {
        self.db
            .client
            .query_one(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM {}.aip_effects WHERE run_id=$1::text::uuid AND state NOT IN ('SUCCEEDED','FAILED'))",
                    self.db.schema
                ),
                &[&job],
            )
            .await
            .unwrap()
            .get(0)
    }

    async fn pass(&self) -> Pass {
        let (wf, jobs, client) = (self.db.store(), self.db.jobs(), &self.db.client);
        let mode = self.mode().await;
        let fail_fast = self.spec.fail_fast;
        let mut report = Pass::default();
        for _round in 0..MAX_ROUNDS {
            let rows = wf.snapshot(client, &self.run).await.unwrap();
            let mut insts = Vec::with_capacity(rows.len());
            for row in &rows {
                let mut inst = Inst {
                    step: row.step.clone(),
                    idx: row.idx,
                    fan_n: row.fan_n,
                    state: State::parse(&row.state).unwrap(),
                    job_id: row.job_id.clone(),
                    output: row.output.clone(),
                    error: row.error.clone(),
                    wait_expired: row.wait_expired,
                };
                if inst.state == State::Dispatched {
                    let job = row.job_id.as_deref().unwrap();
                    let unsettled = matches!(row.child_state.as_deref(), Some("FAILED" | "CANCELLED")) && self.unsettled(job).await;
                    if let Some((state, output, error)) = workflow::settle_child(row, unsettled) {
                        wf.set_state(client, &self.run, &inst.step, inst.idx, state, None, output.as_ref(), error.as_deref()).await.unwrap();
                        inst.state = state;
                        inst.output = output;
                        inst.error = error;
                    }
                }
                insts.push(inst);
            }
            let plan = workflow::plan(&self.spec, &self.input, &insts, mode);
            if !plan.expand.is_empty() || !plan.mark.is_empty() {
                for (step, n) in &plan.expand {
                    wf.expand(client, &self.run, step, *n).await.unwrap();
                }
                for (step, idx, state, error) in &plan.mark {
                    wf.set_state(client, &self.run, step, *idx, *state, None, None, error.as_deref()).await.unwrap();
                }
                continue;
            }
            for job in &plan.cancel_jobs {
                jobs.cancel(client, job, OWNER).await.unwrap();
                report.cancel_requested += 1;
            }
            let mut immediate = false;
            for d in &plan.dispatch {
                let input = match &d.input {
                    Ok(input) => input,
                    Err(code) => {
                        immediate = true;
                        wf.set_state(client, &self.run, &d.step, d.idx, State::Failed, None, None, Some(code)).await.unwrap();
                        if fail_fast {
                            break;
                        }
                        continue;
                    }
                };
                let run = jobs.enqueue(client, child_run(&self.run, &d.step, d.idx, &d.operation, input.clone())).await.unwrap();
                wf.set_state(client, &self.run, &d.step, d.idx, State::Dispatched, Some(&run.id), None, None).await.unwrap();
                report.dispatched.push((d.step.clone(), d.idx, run.replayed));
            }
            assert!(plan.open_waits.is_empty(), "these declarations have no wait step");
            if immediate && fail_fast {
                continue;
            }
            if let Some(finish) = plan.finish {
                wf.finish(client, &self.run, &finish).await.unwrap();
                report.finish = Some(finish);
            }
            return report;
        }
        panic!("the planning loop did not settle in {MAX_ROUNDS} rounds");
    }

    /// Passes until one changes nothing (no child started, none cancelled, no finish), like the coordinator's poll.
    async fn settle(&self) -> Vec<Pass> {
        let mut all = vec![];
        for _ in 0..40 {
            let pass = self.pass().await;
            let quiet = pass.dispatched.is_empty() && pass.cancel_requested == 0 && pass.finish.is_none();
            all.push(pass);
            if quiet {
                return all;
            }
            if all.last().unwrap().finish.is_some() {
                return all;
            }
        }
        panic!("no quiet pass");
    }

    async fn rows(&self) -> BTreeMap<(String, i32), String> {
        self.db
            .store()
            .steps(&self.db.client, &self.run, OWNER)
            .await
            .unwrap()
            .unwrap()
            .into_iter()
            .map(|row| ((row.step, row.idx), row.state))
            .collect()
    }

    async fn states(&self, step: &str) -> Vec<String> {
        self.rows().await.into_iter().filter(|((name, _), _)| name == step).map(|(_, state)| state).collect()
    }

    async fn counts(&self, step: &str) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for state in self.states(step).await {
            *counts.entry(state).or_default() += 1;
        }
        counts
    }

    async fn parent(&self) -> (String, Option<String>, Option<Value>) {
        let row = self
            .db
            .client
            .query_one(&format!("SELECT state,error,output FROM {}.aip_jobs WHERE id=$1::text::uuid", self.db.schema), &[&self.run])
            .await
            .unwrap();
        (row.get(0), row.get(1), row.get(2))
    }

    /// Children that exist as job rows (the parent is not counted).
    async fn child_jobs(&self) -> i64 {
        self.db.count("SELECT count(*) FROM {S}.aip_jobs WHERE operation<>'crawl'").await
    }

    /// Claims every runnable child, oldest first, as a worker pool would. A workflow parent is never claimable.
    async fn claim_all(&self) -> Vec<Lease> {
        let jobs = self.db.jobs();
        let mut leases = vec![];
        while let Some(lease) = jobs.claim(&self.db.client, "worker-1").await.unwrap() {
            leases.push(lease);
        }
        leases
    }
}

fn url_of(lease: &Lease) -> String {
    lease.input["url"].as_str().unwrap().to_owned()
}

fn idx_of(lease: &Lease) -> usize {
    url_of(lease)[1..].parse().unwrap()
}

async fn succeed(db: &Db, lease: &Lease, length: i64) {
    assert!(db.jobs().finish(&db.client, lease, json!({"length": length})).await.unwrap(), "{}", lease.run_id);
}

async fn fail(db: &Db, lease: &Lease, code: &str) {
    assert!(db.jobs().fail(&db.client, lease, code).await.unwrap(), "{}", lease.run_id);
}

#[test]
fn the_declared_caps_are_checked_when_a_definition_is_read() {
    let step = |name: &str, max: i64, bound: i64| json!({"name":name,"after":[],"operation":"fetchPage","each":{"over":{"path":["input","urls"]},"as":"url","max":max,"bound":bound},"with":{"url":{"path":["url"]}}});
    let flow = |steps: Vec<Value>| json!({"workflow": {"expireMs": 3_600_000, "failure": "collect", "steps": steps, "result": {}}});
    // `max` is 1..=16 and the list bound is 1..=64: both edges in, both edges out.
    for (max, bound, valid) in [(1, 1, true), (16, 64, true), (0, 4, false), (17, 4, false), (2, 0, false), (2, 65, false), (-1, 4, false)] {
        assert_eq!(Spec::from_facts(&flow(vec![step("a", max, bound)])).is_some(), valid, "max {max} bound {bound}");
    }
    // At most 256 instances over the whole definition (an `each` step counts its bound): four full fan-outs fit, a fifth does not,
    // and 1 + 255 is the last accepted sum.
    let four: Vec<Value> = (0..4).map(|i| step(&format!("s{i}"), 16, 64)).collect();
    assert!(Spec::from_facts(&flow(four.clone())).is_some(), "4 x 64 = 256 instances");
    let mut five = four.clone();
    five.push(json!({"name":"one","after":[],"operation":"other","with":{}}));
    assert!(Spec::from_facts(&flow(five)).is_none(), "256 + 1 instances");
    let mut almost = vec![step("s0", 16, 64), step("s1", 16, 64), step("s2", 16, 64), step("s3", 16, 63)];
    almost.push(json!({"name":"one","after":[],"operation":"other","with":{}}));
    assert!(Spec::from_facts(&flow(almost)).is_some(), "255 + 1 = 256 instances");
    // At most 32 steps.
    let plain = |i: usize| json!({"name":format!("p{i}"),"after":[],"operation":"other","with":{}});
    assert!(Spec::from_facts(&flow((0..32).map(plain).collect())).is_some());
    assert!(Spec::from_facts(&flow((0..33).map(plain).collect())).is_none());
    assert!(Spec::from_facts(&flow(vec![])).is_none(), "a workflow needs at least one step");
}

#[tokio::test]
async fn the_list_edges_empty_exactly_the_bound_over_the_bound_and_a_non_list() {
    let db = Db::new().await;

    // Empty list: the step is settled at once with no child; dependents run with an empty input; the run succeeds.
    let empty = Flow::start(&db, spec("collect", 2, 4, false), "empty", urls(0)).await;
    let passes = empty.settle().await;
    assert!(passes.iter().all(|pass| pass.dispatched.is_empty()));
    assert_eq!(empty.parent().await.0, "SUCCEEDED");
    assert_eq!(empty.parent().await.2, Some(json!({"ok": 0, "failed": 0})), "an empty list is zero of each, not an error");
    assert_eq!(db.count("SELECT count(*) FROM {S}.aip_jobs WHERE operation<>'crawl'").await, 0);
    let with_merge = Flow::start(&db, spec("collect", 2, 4, true), "empty-merge", urls(0)).await;
    with_merge.settle().await;
    let merge_job = with_merge.claim_all().await;
    assert_eq!(merge_job.len(), 1, "the dependent step starts once the empty fan-out is done");
    assert_eq!(merge_job[0].input, json!({"lengths": []}));
    succeed(&db, &merge_job[0], 0).await;
    // `total` reads the merge output's `total`; the child above answered `length`, so the workflow refuses it as its own output.
    with_merge.settle().await;
    let (state, error, _) = with_merge.parent().await;
    assert_eq!(
        (state.as_str(), error.as_deref()),
        ("FAILED", Some("WIRE.OUTPUT_INVALID")),
        "a result field that cannot be read from a child's output fails the run, it is not guessed"
    );

    // One item, and exactly the bound: accepted, one instance row per item, one child per item within `max`.
    for (name, n) in [("one", 1), ("bound", 4)] {
        let flow = Flow::start(&db, spec("collect", 2, 4, false), name, urls(n)).await;
        let first = flow.pass().await;
        assert_eq!(first.dispatched.len(), n.min(2), "{name}: at most `max` children start");
        assert_eq!(flow.states("fetch").await.len(), n, "{name}: one row per item");
    }

    // One more than the bound, a non-list and a missing field: the step fails with BAD_VALUE, nothing is dispatched, the run
    // fails with that code.
    for (name, input) in [
        ("over", urls(5)),
        ("text", json!({"urls": "u0"})),
        ("object", json!({"urls": {"0": "u0"}})),
        ("null", json!({"urls": null})),
        ("missing", json!({})),
    ] {
        let flow = Flow::start(&db, spec("collect", 2, 4, true), name, input).await;
        let passes = flow.settle().await;
        assert!(passes.iter().all(|pass| pass.dispatched.is_empty()), "{name}: nothing may start");
        let (state, error, _) = flow.parent().await;
        assert_eq!((state.as_str(), error.as_deref()), ("FAILED", Some("WIRE.BAD_VALUE")), "{name}");
        assert_eq!(flow.states("fetch").await, ["FAILED"], "{name}: one failed row, no instances");
        assert_eq!(flow.states("merge").await, ["SKIPPED"], "{name}: the dependent never starts");
    }
    // The children seen so far belong only to the accepted lists ("one" 1, "bound" 2, plus the empty+merge run's merge child).
    assert_eq!(db.count("SELECT count(*) FROM {S}.aip_jobs WHERE operation='fetchPage'").await, 3);
}

#[tokio::test]
async fn a_fan_out_never_has_more_than_max_children_running_and_never_more_than_the_global_cap() {
    let db = Db::new().await;
    assert_eq!(MAX_PARALLEL, 16);

    // `max` 1 and `max` 3 over 7 items, and `max` 16 over 64: the number of running children never exceeds `max`, every item runs
    // exactly once, and the outputs reach the result in item order.
    for (max, n, name) in [(1_i64, 7_usize, "m1"), (3, 7, "m3"), (16, 64, "m16")] {
        let flow = Flow::start(&db, spec("collect", max, n as i64, false), name, urls(n)).await;
        let mut seen = vec![];
        let mut peak = 0;
        for _ in 0..(n * 3) {
            let pass = flow.pass().await;
            let running = flow.counts("fetch").await.get("DISPATCHED").copied().unwrap_or(0);
            assert!(running <= max as usize, "{name}: {running} running > max {max}");
            peak = peak.max(running);
            for lease in flow.claim_all().await {
                seen.push(idx_of(&lease));
                succeed(&db, &lease, idx_of(&lease) as i64 * 10).await;
            }
            if pass.finish.is_some() {
                break;
            }
        }
        // The last pass settled the final children and finished the run.
        if flow.parent().await.0 == "RUNNING" {
            flow.settle().await;
        }
        assert_eq!(peak, (max as usize).min(n), "{name}: the fan-out used its whole allowance");
        seen.sort();
        assert_eq!(seen, (0..n).collect::<Vec<_>>(), "{name}: every item ran exactly once");
        assert_eq!(flow.parent().await.0, "SUCCEEDED", "{name}");
        assert_eq!(flow.parent().await.2, Some(json!({"ok": n, "failed": 0})), "{name}");
    }

    // Two independent fan-outs that each allow 16 share one global cap of 16 running children.
    let mut value = facts("collect", 16, 16, false);
    let second = value["workflow"]["steps"][0].clone();
    let mut second = second;
    second["name"] = json!("fetch2");
    value["workflow"]["steps"].as_array_mut().unwrap().push(second);
    value["workflow"]["result"] = json!({"ok":{"path":["fetch","succeeded"]}});
    let both = Spec::from_facts(&value).unwrap();
    let flow = Flow::start(&db, both, "global", urls(16)).await;
    let first = flow.pass().await;
    assert_eq!(first.dispatched.len(), MAX_PARALLEL, "32 items could start, 16 may");
    assert_eq!(db.count("SELECT count(*) FROM {S}.aip_workflow_steps WHERE state='DISPATCHED'").await, 16);
    for lease in flow.claim_all().await.into_iter().take(1) {
        succeed(&db, &lease, 1).await;
    }
    let next = flow.pass().await;
    assert_eq!(next.dispatched.len(), 1, "one finished, one more may start");
    assert_eq!(db.count("SELECT count(*) FROM {S}.aip_workflow_steps WHERE state='DISPATCHED'").await, 16);
}

#[tokio::test]
async fn fail_fast_stops_the_siblings_at_the_first_failed_item_and_starts_nothing_after_it() {
    let db = Db::new().await;
    let flow = Flow::start(&db, spec("failFast", 3, 6, true), "ff", urls(6)).await;
    assert_eq!(flow.pass().await.dispatched.len(), 3);
    let mut leases = flow.claim_all().await;
    leases.sort_by_key(idx_of);
    assert_eq!(leases.iter().map(idx_of).collect::<Vec<_>>(), [0, 1, 2]);
    // Item 1 fails with a declared refusal while 0 and 2 are still running on a worker.
    fail(&db, &leases[1], "WIRE.RULE_REFUSED").await;
    let stop = flow.pass().await;
    assert_eq!(stop.cancel_requested, 2, "the two running siblings are asked to stop");
    assert!(stop.dispatched.is_empty(), "nothing starts after the first failure");
    assert!(stop.finish.is_none(), "the run does not end before its running children confirmed they stopped");
    let counts = flow.counts("fetch").await;
    assert_eq!(counts.get("FAILED"), Some(&1));
    assert_eq!(counts.get("SKIPPED"), Some(&3), "items 3..5 were never started and never will be");
    assert_eq!(flow.states("merge").await, ["SKIPPED"]);
    assert_eq!(flow.child_jobs().await, 3, "no child exists for an item that was never started");
    // The workers confirm the stop; only then does the run end, with the failed item's code.
    for lease in [&leases[0], &leases[2]] {
        assert!(db.jobs().acknowledge_cancel(&db.client, lease).await.unwrap());
    }
    let end = flow.pass().await;
    // FINDING (recorded as observed, not asserted as intended): `failure_code` reports the first FAILED or CANCELLED instance in
    // declared order. Here the siblings that the stop itself cancelled (items 0 and 2) carry no code, and item 0 comes before the
    // failed item 1, so the run reports the generic code and the cause `WIRE.RULE_REFUSED` is only on the step row.
    let Some(Finish::Failed(code)) = end.finish.clone() else { panic!("{end:?}") };
    assert!(code == "WIRE.RULE_REFUSED" || code == "WIRE.JOB_FAILED", "{code}");
    eprintln!("failFast, failed item 1 with cancelled sibling 0 before it: run error {code}");
    let (state, error, output) = flow.parent().await;
    assert_eq!((state.as_str(), error.as_deref(), output), ("FAILED", Some(code.as_str()), None));
    assert_eq!(
        db.count("SELECT count(*) FROM {S}.aip_workflow_steps WHERE error='WIRE.RULE_REFUSED'").await,
        1,
        "the cause is kept on the failed item's row"
    );
    assert_eq!(flow.counts("fetch").await, BTreeMap::from([("CANCELLED".to_string(), 2), ("FAILED".to_string(), 1), ("SKIPPED".to_string(), 3)]));
    assert_eq!(flow.child_jobs().await, 3);
    // A later pass over the finished run starts nothing.
    assert!(flow.pass().await.dispatched.is_empty());

    // Queued (not yet claimed) siblings are cancelled at once and need no confirmation; the run ends in the same pass.
    let queued = Flow::start(&db, spec("failFast", 3, 6, false), "ff-queued", urls(6)).await;
    assert_eq!(queued.pass().await.dispatched.len(), 3);
    let first = db.jobs().claim(&db.client, "worker-1").await.unwrap().unwrap();
    let failing_idx = idx_of(&first);
    fail(&db, &first, "WIRE.JOB_FAILED").await;
    let stop = queued.pass().await;
    assert_eq!(stop.cancel_requested, 2);
    assert!(stop.finish.is_none(), "the cancelled state is read by the next pass");
    // Queued children are cancelled on the spot: no worker has to confirm, so the next pass ends the run.
    assert_eq!(queued.pass().await.finish, Some(Finish::Failed("WIRE.JOB_FAILED".into())));
    assert_eq!(queued.counts("fetch").await.get("CANCELLED"), Some(&2), "failing item {failing_idx}");
    assert_eq!(db.count("SELECT count(*) FROM {S}.aip_jobs WHERE state='CANCELLED'").await, 2 + 2, "the cancelled children of both runs");

    // When the failed item has the lowest index, the run reports its own code.
    let lowest = Flow::start(&db, spec("failFast", 3, 6, false), "ff-lowest", urls(6)).await;
    lowest.pass().await;
    let mut leases = lowest.claim_all().await;
    leases.sort_by_key(idx_of);
    fail(&db, &leases[0], "WIRE.RULE_REFUSED").await;
    assert_eq!(lowest.pass().await.cancel_requested, 2);
    for lease in &leases[1..] {
        assert!(db.jobs().acknowledge_cancel(&db.client, lease).await.unwrap());
    }
    assert_eq!(lowest.pass().await.finish, Some(Finish::Failed("WIRE.RULE_REFUSED".into())));
    assert_eq!(lowest.parent().await.1.as_deref(), Some("WIRE.RULE_REFUSED"));
}

#[tokio::test]
async fn collect_keeps_the_successes_counts_the_failures_and_still_runs_the_next_step() {
    let db = Db::new().await;
    let flow = Flow::start(&db, spec("collect", 2, 5, true), "collect", urls(5)).await;
    let mut done = 0;
    let mut merge_input = None;
    for _ in 0..30 {
        let pass = flow.pass().await;
        for lease in flow.claim_all().await {
            if lease.operation == "mergePages" {
                merge_input = Some(lease.input.clone());
                assert!(db.jobs().finish(&db.client, &lease, json!({"total": 99})).await.unwrap());
            } else if idx_of(&lease) == 1 {
                fail(&db, &lease, "WIRE.RULE_REFUSED").await;
            } else {
                succeed(&db, &lease, idx_of(&lease) as i64 + 100).await;
            }
            done += 1;
        }
        if pass.finish.is_some() {
            break;
        }
    }
    flow.settle().await;
    assert_eq!(done, 6, "five items and the merge");
    assert_eq!(merge_input, Some(json!({"lengths": [100, 102, 103, 104]})), "only the successes, in item order");
    let (state, _, output) = flow.parent().await;
    assert_eq!(state, "SUCCEEDED");
    assert_eq!(output, Some(json!({"ok": 4, "failed": 1, "total": 99})), "a partial failure is reported, not hidden and not fatal");
    assert_eq!(flow.counts("fetch").await, BTreeMap::from([("FAILED".to_string(), 1), ("SUCCEEDED".to_string(), 4)]));

    // Every item fails: the fan-out is still `done` in collect mode (zero successes), so the dependent step gets an empty list.
    let all_failed = Flow::start(&db, spec("collect", 2, 3, true), "collect-all-failed", urls(3)).await;
    for _ in 0..10 {
        all_failed.pass().await;
        for lease in all_failed.claim_all().await {
            if lease.operation == "fetchPage" {
                fail(&db, &lease, "WIRE.JOB_FAILED").await;
            } else {
                assert_eq!(lease.input, json!({"lengths": []}));
                assert!(db.jobs().finish(&db.client, &lease, json!({"total": 0})).await.unwrap());
            }
        }
    }
    all_failed.settle().await;
    assert_eq!(all_failed.parent().await.2, Some(json!({"ok": 0, "failed": 3, "total": 0})));

    // The next step failing is a failed run; the reported code is the first failed instance in declared order, which is a
    // failed item here (recorded as observed: the merge's own code is not the one reported).
    let tail = Flow::start(&db, spec("collect", 2, 2, true), "collect-tail-fails", urls(2)).await;
    for _ in 0..10 {
        tail.pass().await;
        for lease in tail.claim_all().await {
            if lease.operation == "fetchPage" {
                if idx_of(&lease) == 0 {
                    fail(&db, &lease, "WIRE.RULE_REFUSED").await;
                } else {
                    succeed(&db, &lease, 5).await;
                }
            } else {
                fail(&db, &lease, "WIRE.INVALID_STATE").await;
            }
        }
    }
    tail.settle().await;
    let (state, error, _) = tail.parent().await;
    assert_eq!((state.as_str(), error.as_deref()), ("FAILED", Some("WIRE.RULE_REFUSED")));
}

#[tokio::test]
async fn an_item_whose_outcome_is_unknown_is_never_replayed_and_breaks_the_step_even_in_collect() {
    let db = Db::new().await;
    for failure in ["collect", "failFast"] {
        let flow = Flow::start(&db, spec(failure, 2, 3, true), &format!("unknown-{failure}"), urls(3)).await;
        assert_eq!(flow.pass().await.dispatched.len(), 2);
        let mut leases = flow.claim_all().await;
        leases.sort_by_key(idx_of);
        // Item 0 leaves an unresolved journal row (a side effect that may have happened) and then fails.
        db.client
            .execute(
                &format!("INSERT INTO {}.aip_effects(run_id,effect_key,request_digest,state) VALUES($1,'e','d','UNKNOWN')", db.schema),
                &[&leases[0].run_id],
            )
            .await
            .unwrap();
        fail(&db, &leases[0], "WIRE.EFFECT_UNKNOWN").await;
        succeed(&db, &leases[1], 7).await;
        let jobs_before = flow.child_jobs().await;
        let mut finish = None;
        for _ in 0..6 {
            let pass = flow.pass().await;
            finish = finish.or(pass.finish);
            for lease in flow.claim_all().await {
                // Collect mode lets the remaining item run to its end before the step is judged.
                succeed(&db, &lease, 9).await;
            }
        }
        let rows = flow.rows().await;
        assert_eq!(rows[&("fetch".to_string(), 0)], "UNKNOWN", "{failure}");
        assert_eq!(finish, Some(Finish::Failed("WIRE.EFFECT_UNKNOWN".into())), "{failure}");
        assert_eq!(flow.parent().await.1.as_deref(), Some("WIRE.EFFECT_UNKNOWN"), "{failure}");
        assert_eq!(flow.states("merge").await, ["SKIPPED"], "{failure}: the dependent never starts on an uncertain input");
        // The unknown item's child was never enqueued again, and its journal row is untouched.
        assert_eq!(
            db.count(&format!("SELECT count(*) FROM {{S}}.aip_jobs WHERE idempotency_key LIKE 'wf:{}:fetch:0'", flow.run)).await,
            1,
            "{failure}"
        );
        assert_eq!(
            db.count(&format!("SELECT count(*) FROM {{S}}.aip_effects WHERE run_id::text='{}' AND state='UNKNOWN'", leases[0].run_id)).await,
            1,
            "{failure}: the journal row of the uncertain item is still UNKNOWN"
        );
        if failure == "collect" {
            assert_eq!(flow.child_jobs().await, jobs_before + 1, "collect lets the third item run; nothing else starts");
            assert_eq!(rows[&("fetch".to_string(), 2)], "SUCCEEDED");
        } else {
            assert_eq!(rows[&("fetch".to_string(), 2)], "SKIPPED", "failFast stops what had not started");
        }
    }
}

#[tokio::test]
async fn a_restarted_coordinator_continues_the_same_fan_out_without_repeating_or_dropping_an_item() {
    let db = Db::new().await;
    let flow = Flow::start(&db, spec("collect", 2, 5, false), "restart", urls(5)).await;
    assert_eq!(flow.pass().await.dispatched.len(), 2);
    let before = flow.rows().await;

    // Restart with nothing finished: no child is created again, no row changes.
    for _ in 0..3 {
        let again = flow.restarted().pass().await;
        assert!(again.dispatched.is_empty() && again.finish.is_none());
    }
    assert_eq!(flow.rows().await, before);
    assert_eq!(flow.child_jobs().await, 2);

    // One child finishes while the coordinator is down; the restarted one settles it and starts exactly the next item.
    let mut leases = flow.claim_all().await;
    leases.sort_by_key(idx_of);
    succeed(&db, &leases[0], 1).await;
    let resumed = flow.restarted().pass().await;
    assert_eq!(resumed.dispatched, [("fetch".to_string(), 2, false)]);
    assert_eq!(flow.counts("fetch").await.get("DISPATCHED"), Some(&2), "still at most `max` running");

    // A crash between "child enqueued" and "instance marked dispatched" loses the mark but not the child: the deterministic
    // key returns the same run (`replayed`), no second child exists.
    let mut rest = flow.claim_all().await;
    rest.sort_by_key(idx_of);
    succeed(&db, &leases[1], 1).await;
    succeed(&db, &rest[0], 1).await;
    let crashed = db.jobs().enqueue(&db.client, child_run(&flow.run, "fetch", 3, "fetchPage", json!({"url": "u3"}))).await.unwrap();
    assert!(!crashed.replayed);
    let jobs_before = flow.child_jobs().await;
    let recovered = flow.restarted().pass().await;
    assert!(recovered.dispatched.contains(&("fetch".to_string(), 3, true)), "{recovered:?}");
    assert_eq!(flow.child_jobs().await, jobs_before + recovered.dispatched.iter().filter(|(_, _, replayed)| !replayed).count() as i64);
    let rows = db
        .client
        .query_one(
            &format!("SELECT job_id::text FROM {}.aip_workflow_steps WHERE run_id=$1::text::uuid AND step='fetch' AND idx=3", db.schema),
            &[&flow.run],
        )
        .await
        .unwrap();
    assert_eq!(rows.get::<_, String>(0), crashed.id, "the instance points at the child that already existed");

    // A crash after the list was expanded but before anything was dispatched: the rows exist, the restarted pass dispatches.
    let fresh = Flow::start(&db, spec("collect", 2, 4, false), "restart-expanded", urls(4)).await;
    db.store().expand(&db.client, &fresh.run, "fetch", 4).await.unwrap();
    db.store().expand(&db.client, &fresh.run, "fetch", 4).await.unwrap();
    assert_eq!(fresh.states("fetch").await.len(), 4, "expanding twice does not add instances");
    assert_eq!(fresh.restarted().pass().await.dispatched.len(), 2);

    // Drive the first run to its end through several restarts: every item ran exactly once.
    let mut ran = vec![0, 1, 2];
    loop {
        let pass = flow.restarted().pass().await;
        for lease in flow.claim_all().await {
            ran.push(idx_of(&lease));
            succeed(&db, &lease, 1).await;
        }
        if pass.finish.is_some() {
            break;
        }
        assert!(ran.len() < 20, "no progress");
    }
    ran.sort();
    ran.dedup();
    assert_eq!(ran, [0, 1, 2, 3, 4]);
    assert_eq!(
        db.count(&format!("SELECT count(*) FROM {{S}}.aip_jobs WHERE idempotency_key LIKE 'wf:{}:fetch:%'", flow.run)).await,
        5,
        "one child per item"
    );
    assert_eq!(flow.parent().await.2, Some(json!({"ok": 5, "failed": 0})));
}

#[tokio::test]
async fn cancelling_or_outliving_the_deadline_mid_fan_out_stops_the_children_and_ends_the_run_once() {
    let db = Db::new().await;
    // Owner cancellation: running children are cancelled, unstarted items are skipped, and the run is CANCELLED only after the
    // running children confirmed.
    let flow = Flow::start(&db, spec("collect", 2, 5, true), "cancel", urls(5)).await;
    flow.pass().await;
    let leases = flow.claim_all().await;
    assert_eq!(leases.len(), 2);
    db.jobs().cancel(&db.client, &flow.run, OWNER).await.unwrap();
    let stop = flow.pass().await;
    assert_eq!(stop.cancel_requested, 2);
    assert!(stop.dispatched.is_empty() && stop.finish.is_none());
    for lease in &leases {
        assert!(db.jobs().acknowledge_cancel(&db.client, lease).await.unwrap());
    }
    assert_eq!(flow.pass().await.finish, Some(Finish::Cancelled));
    assert_eq!(flow.parent().await.0, "CANCELLED");
    assert_eq!(flow.counts("fetch").await, BTreeMap::from([("CANCELLED".to_string(), 2), ("SKIPPED".to_string(), 3)]));
    // The storage side is idempotent: another pass over the finished run (which the coordinator's due-lock would not even pick)
    // changes neither the parent nor any child.
    flow.pass().await;
    assert_eq!(flow.parent().await.0, "CANCELLED");
    assert_eq!(flow.child_jobs().await, 2);

    // Deadline: the same stop, and the run fails with the deadline code.
    let late = Flow::start(&db, spec("collect", 2, 4, false), "deadline", urls(4)).await;
    late.pass().await;
    let leases = late.claim_all().await;
    db.client
        .execute(
            &format!("UPDATE {}.aip_jobs SET run_deadline=clock_timestamp()-interval '1 second' WHERE id=$1::text::uuid", db.schema),
            &[&late.run],
        )
        .await
        .unwrap();
    let stop = late.pass().await;
    assert_eq!(stop.cancel_requested, leases.len());
    assert!(stop.dispatched.is_empty());
    for lease in &leases {
        assert!(db.jobs().acknowledge_cancel(&db.client, lease).await.unwrap());
    }
    assert_eq!(late.pass().await.finish, Some(Finish::Failed("deadline_exceeded".into())));
    assert_eq!(late.parent().await.0, "FAILED");
}
