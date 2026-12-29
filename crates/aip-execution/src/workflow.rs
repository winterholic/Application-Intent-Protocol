//! Server-owned workflows (JOB-02 job DAG, JOB-03 fan-out/fan-in, JOB-04 durable wait/signal).
//!
//! A workflow is declared on an `operation job` (`workflow { ... }`). Accepting it creates one parent job row that no worker
//! ever claims (it is `RUNNING` under the marker lease owner [`LEASE_OWNER`] with every deadline at the workflow's expiry) plus
//! one row per static step in `aip_workflow_steps`. An orchestrator sweep advances each instance in its own transaction:
//! it settles finished child jobs, evaluates the declared bindings, enqueues ready steps as ordinary durable jobs under a
//! deterministic idempotency key, opens wait steps and finishes the parent. All state lives in the database, so a restart or
//! a second server instance continues from the same rows, and a replayed sweep cannot enqueue a step twice.
//!
//! This module holds the pure decision logic (`plan`) and the PostgreSQL store. The host adds what needs runtime facts:
//! principal and deployment checks, authorization of each child and the actual enqueue.
use crate::jobs::{Error, NewRun, Run, Store as JobStore};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use tokio_postgres::GenericClient;
use uuid::Uuid;

/// `lease_owner` of a parent workflow row. Worker leases are `<pid>-<nanos>`, so the marker cannot collide and the claim
/// statement can leave these rows out of its fair-share count.
pub const LEASE_OWNER: &str = "aip-workflow";
/// `implementation_digest` of a parent workflow row (no worker implementation exists for it).
pub const IMPLEMENTATION: &str = "workflow";
/// Running children of one workflow at a time, across all its steps.
pub const MAX_PARALLEL: usize = 16;
pub const MAX_WORKFLOW_MS: i64 = 7 * 24 * 60 * 60 * 1000;
// Same existing limits as definition workflow_facts; cross-crate admission tests
// compile the boundary definitions, without adding a product compiler dependency.
const MAX_WORKFLOW_STEPS: usize = 32;
const MAX_WORKFLOW_INSTANCES: usize = 256;
const STEP_STATES: &str = "'PENDING','DISPATCHED','WAITING','SUCCEEDED','FAILED','CANCELLED','SKIPPED','UNKNOWN'";

pub fn ddl(schema: &str) -> Result<String, Error> {
    JobStore::new(schema)?;
    Ok(format!(
        "CREATE TABLE {schema}.aip_workflows (\
           run_id uuid PRIMARY KEY REFERENCES {schema}.aip_jobs(id) ON DELETE CASCADE, \
           operation text NOT NULL, contract_digest text NOT NULL, deployment_digest text NOT NULL, \
           state text NOT NULL CHECK(state IN ('ACTIVE','SUCCEEDED','FAILED','CANCELLED')), \
           next_check_at timestamptz NOT NULL DEFAULT clock_timestamp(), created_at timestamptz NOT NULL DEFAULT clock_timestamp()); \
         CREATE TABLE {schema}.aip_workflow_steps (\
           run_id uuid NOT NULL REFERENCES {schema}.aip_workflows(run_id) ON DELETE CASCADE, \
           step text NOT NULL, idx integer NOT NULL CHECK(idx>=0), fan_n integer CHECK(fan_n>=0), \
           state text NOT NULL CHECK(state IN ({STEP_STATES})), job_id uuid, output jsonb, error text, wait_until timestamptz, \
           updated_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(run_id,step,idx)); \
         CREATE TABLE {schema}.aip_workflow_signals (\
           run_id uuid NOT NULL REFERENCES {schema}.aip_workflows(run_id) ON DELETE CASCADE, \
           step text NOT NULL, signal_key text NOT NULL, payload_digest text NOT NULL, payload jsonb NOT NULL, signer_actor bigint NOT NULL, \
           created_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(run_id,step)); \
         CREATE INDEX aip_workflows_due_idx ON {schema}.aip_workflows(next_check_at,run_id) WHERE state='ACTIVE'; \
         CREATE INDEX aip_workflow_steps_job_idx ON {schema}.aip_workflow_steps(job_id) WHERE job_id IS NOT NULL"
    ))
}

// ---------------------------------------------------------------------------------------------------------------------
// Declaration
// ---------------------------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Input(String),
    Var(String),
    Step { step: String, field: String },
    Literal(Value),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Each {
    pub over: Source,
    pub var: String,
    pub max: usize,
    /// Largest list the compiler proved (`List<_,N>`).
    pub bound: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Job { operation: String, with: Vec<(String, Source)>, each: Option<Each> },
    Wait { signal: String, timeout_ms: i64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct StepSpec {
    pub name: String,
    pub after: Vec<String>,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub expire_ms: i64,
    pub fail_fast: bool,
    pub steps: Vec<StepSpec>,
    pub result: Vec<(String, Source)>,
}

fn source(fact: &Value) -> Option<Source> {
    if let Some(literal) = fact.get("literal") {
        return Some(Source::Literal(literal.clone()));
    }
    let path: Vec<&str> = fact.get("path")?.as_array()?.iter().map(Value::as_str).collect::<Option<_>>()?;
    match path.as_slice() {
        ["input", field] => Some(Source::Input((*field).into())),
        [var] => Some(Source::Var((*var).into())),
        [step, field] => Some(Source::Step { step: (*step).into(), field: (*field).into() }),
        _ => None,
    }
}

impl Spec {
    /// Reads the `workflow` facts of one operation. A shape the compiler does not produce is refused, never guessed.
    pub fn from_facts(operation: &Value) -> Option<Spec> {
        let flow = operation.get("workflow")?;
        let expire_ms = flow["expireMs"].as_i64().filter(|ms| (1000..=MAX_WORKFLOW_MS).contains(ms))?;
        let fail_fast = match flow["failure"].as_str()? {
            "failFast" => true,
            "collect" => false,
            _ => return None,
        };
        let declarations = flow["steps"].as_array()?;
        if !(1..=MAX_WORKFLOW_STEPS).contains(&declarations.len()) {
            return None;
        }
        let mut steps = vec![];
        let mut prior = BTreeSet::new();
        let mut signals = BTreeSet::new();
        let mut instances = 0usize;
        for step in declarations {
            let name = step["name"].as_str()?.to_string();
            if name.is_empty() || name == "input" || name.len() > 64 || prior.contains(&name) {
                return None;
            }
            let after = step["after"].as_array()?.iter().map(|a| a.as_str().map(str::to_string)).collect::<Option<Vec<_>>>()?;
            // Compiled facts preserve declaration order: dependencies must be
            // earlier, distinct steps. Refuse malformed graphs before planning.
            let mut dependencies = BTreeSet::new();
            if after.iter().any(|dependency| !prior.contains(dependency) || !dependencies.insert(dependency)) {
                return None;
            }
            let operation = step.get("operation").filter(|value| !value.is_null());
            let wait = step.get("wait").filter(|value| !value.is_null());
            let kind = match (operation, wait) {
                (Some(operation), None) => {
                    let operation = operation.as_str().filter(|name| !name.is_empty())?;
                    let mut with = vec![];
                    for (field, fact) in step["with"].as_object()? {
                        with.push((field.clone(), source(fact)?));
                    }
                    let each = match step.get("each") {
                        None | Some(Value::Null) => None,
                        Some(each) => Some(Each {
                            over: source(&each["over"])?,
                            var: each["as"].as_str()?.to_string(),
                            max: usize::try_from(each["max"].as_i64()?).ok().filter(|n| (1..=MAX_PARALLEL).contains(n))?,
                            bound: usize::try_from(each["bound"].as_i64()?).ok().filter(|n| (1..=64).contains(n))?,
                        }),
                    };
                    instances += each.as_ref().map_or(1, |each| each.bound);
                    Kind::Job { operation: operation.to_string(), with, each }
                }
                (None, Some(wait)) => {
                    if step.get("each").is_some_and(|value| !value.is_null()) {
                        return None;
                    }
                    let signal = wait["signal"].as_str().filter(|name| !name.is_empty())?.to_string();
                    if !signals.insert(signal.clone()) {
                        return None;
                    }
                    let timeout_ms = wait["timeoutMs"].as_i64().filter(|ms| (1000..=expire_ms).contains(ms))?;
                    instances += 1;
                    Kind::Wait { signal, timeout_ms }
                }
                _ => return None,
            };
            if instances > MAX_WORKFLOW_INSTANCES {
                return None;
            }
            prior.insert(name.clone());
            steps.push(StepSpec { name, after, kind });
        }
        let mut result = vec![];
        for (field, fact) in flow["result"].as_object()? {
            result.push((field.clone(), source(fact)?));
        }
        Some(Spec { expire_ms, fail_fast, steps, result })
    }

    pub fn step(&self, name: &str) -> Option<&StepSpec> {
        self.steps.iter().find(|step| step.name == name)
    }

    /// The deterministic idempotency key of one child job. Server-minted, never accepted from a client.
    pub fn child_key(run_id: &str, step: &str, idx: i32) -> String {
        format!("wf:{run_id}:{step}:{idx}")
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Pure decision
// ---------------------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Pending,
    Dispatched,
    Waiting,
    Succeeded,
    Failed,
    Cancelled,
    Skipped,
    Unknown,
}

impl State {
    pub fn parse(value: &str) -> Option<State> {
        Some(match value {
            "PENDING" => State::Pending,
            "DISPATCHED" => State::Dispatched,
            "WAITING" => State::Waiting,
            "SUCCEEDED" => State::Succeeded,
            "FAILED" => State::Failed,
            "CANCELLED" => State::Cancelled,
            "SKIPPED" => State::Skipped,
            "UNKNOWN" => State::Unknown,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            State::Pending => "PENDING",
            State::Dispatched => "DISPATCHED",
            State::Waiting => "WAITING",
            State::Succeeded => "SUCCEEDED",
            State::Failed => "FAILED",
            State::Cancelled => "CANCELLED",
            State::Skipped => "SKIPPED",
            State::Unknown => "UNKNOWN",
        }
    }
    fn terminal(self) -> bool {
        !matches!(self, State::Pending | State::Dispatched | State::Waiting)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Inst {
    pub step: String,
    pub idx: i32,
    /// For an `each` step, the expanded list length once known (stored on instance 0).
    pub fan_n: Option<i32>,
    pub state: State,
    pub job_id: Option<String>,
    pub output: Option<Value>,
    pub error: Option<String>,
    /// A wait step whose bound has passed.
    pub wait_expired: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Dispatch {
    pub step: String,
    pub idx: i32,
    pub operation: String,
    /// The child's input, or the code of the value refusal that fails this instance without creating a job.
    pub input: Result<Value, &'static str>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Finish {
    Succeeded(Value),
    Failed(String),
    Cancelled,
}

#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// `(step, n)`: create instances 0..n of an `each` step (n may be 0).
    pub expand: Vec<(String, usize)>,
    pub dispatch: Vec<Dispatch>,
    /// Wait steps that open now.
    pub open_waits: Vec<String>,
    /// `(step, idx, state, error)` terminal marks that need no job: skips, cancellations, wait expiry.
    pub mark: Vec<(String, i32, State, Option<String>)>,
    /// Running children to cancel (workflow stopping).
    pub cancel_jobs: Vec<String>,
    pub finish: Option<Finish>,
}

/// How the surrounding row asks the instance to behave this pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Run,
    /// The owner asked for cancellation, or the parent row went terminal underneath.
    Cancel,
    /// The instance outlived its expiry.
    Expire,
    /// The owner's principal is no longer valid; nothing may start under its authority.
    Revoked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    /// Still has work or is waiting for a signal.
    Active,
    /// Satisfied: dependents may start.
    Done,
    /// Failed, cancelled, skipped or uncertain: dependents never start.
    Broken,
}

/// One ordered view of the locked snapshot for an entire pure planning pass.
/// Grouping once prevents repeated full-snapshot scans and preserves the former
/// stable index order, including input order for equal indices.
struct InstanceIndex<'a> {
    by_step: BTreeMap<&'a str, Vec<&'a Inst>>,
}

impl<'a> InstanceIndex<'a> {
    fn new(insts: &'a [Inst]) -> Self {
        let mut by_step: BTreeMap<&str, Vec<&Inst>> = BTreeMap::new();
        for inst in insts {
            by_step.entry(inst.step.as_str()).or_default().push(inst);
        }
        for rows in by_step.values_mut() {
            rows.sort_by_key(|inst| inst.idx);
        }
        Self { by_step }
    }

    fn get(&self, step: &str) -> &[&'a Inst] {
        self.by_step.get(step).map(Vec::as_slice).unwrap_or_default()
    }
}

fn classify(spec: &Spec, step: &StepSpec, index: &InstanceIndex<'_>) -> Class {
    let found = index.get(&step.name);
    let each = matches!(&step.kind, Kind::Job { each: Some(_), .. });
    if each {
        let Some(n) = found.first().and_then(|inst| inst.fan_n) else {
            // Not expanded yet. A first instance that ended anyway (the list was invalid, or the step was skipped) ends the step.
            return match found.first().map(|inst| inst.state) {
                Some(State::Failed | State::Cancelled | State::Skipped | State::Unknown) => Class::Broken,
                _ => Class::Active,
            };
        };
        if n == 0 {
            return Class::Done;
        }
        if found.len() < n as usize {
            return Class::Active;
        }
        if found.iter().any(|inst| !inst.state.terminal()) {
            return Class::Active;
        }
        if found.iter().any(|inst| inst.state == State::Unknown) {
            return Class::Broken;
        }
        if spec.fail_fast && found.iter().any(|inst| inst.state != State::Succeeded) {
            return Class::Broken;
        }
        return Class::Done;
    }
    match found.first().map(|inst| inst.state) {
        Some(State::Succeeded) => Class::Done,
        Some(State::Failed | State::Cancelled | State::Skipped | State::Unknown) => Class::Broken,
        _ => Class::Active,
    }
}

/// The first recorded refusal of a broken step in declared order, `EFFECT_UNKNOWN` first when any outcome is uncertain.
fn failure_code(spec: &Spec, insts: &[Inst], index: &InstanceIndex<'_>) -> String {
    if insts.iter().any(|inst| inst.state == State::Unknown) {
        return "WIRE.EFFECT_UNKNOWN".into();
    }
    for step in &spec.steps {
        for inst in index.get(&step.name) {
            if matches!(inst.state, State::Failed | State::Cancelled) {
                return match inst.error.as_deref() {
                    Some(code) if code.starts_with("WIRE.") => code.to_string(),
                    _ => "WIRE.JOB_FAILED".into(),
                };
            }
        }
    }
    "WIRE.JOB_FAILED".into()
}

/// Stops every instance: running children are cancelled, open waits and unstarted steps are closed. The workflow finishes
/// only when no child is running any more, so a cancellation is never reported before the children confirmed it.
pub fn stop_plan(insts: &[Inst], mode: Mode, run_failure: impl FnOnce() -> String) -> Plan {
    let mut plan = Plan::default();
    for inst in insts {
        match inst.state {
            State::Dispatched => {
                if let Some(job) = &inst.job_id {
                    plan.cancel_jobs.push(job.clone());
                }
            }
            State::Waiting => plan.mark.push((inst.step.clone(), inst.idx, State::Cancelled, None)),
            State::Pending => plan.mark.push((inst.step.clone(), inst.idx, State::Skipped, None)),
            _ => {}
        }
    }
    if !insts.iter().any(|inst| inst.state == State::Dispatched) {
        plan.finish = Some(match mode {
            Mode::Cancel => {
                if insts.iter().any(|inst| inst.state == State::Unknown) {
                    Finish::Failed("WIRE.CANCELLATION_UNCONFIRMED".into())
                } else {
                    Finish::Cancelled
                }
            }
            Mode::Expire => Finish::Failed("deadline_exceeded".into()),
            Mode::Revoked => Finish::Failed("WIRE.UNAUTHENTICATED".into()),
            Mode::Run => Finish::Failed(run_failure()),
        });
    }
    plan
}

struct Ctx<'a, 'inst> {
    spec: &'a Spec,
    input: &'a Value,
    index: &'a InstanceIndex<'inst>,
}

impl Ctx<'_, '_> {
    fn eval(&self, source: &Source, var: Option<&Value>) -> Result<Value, &'static str> {
        match source {
            Source::Literal(value) => Ok(value.clone()),
            Source::Input(field) => self.input.get(field).cloned().ok_or("WIRE.BAD_VALUE"),
            Source::Var(_) => var.cloned().ok_or("WIRE.BAD_VALUE"),
            Source::Step { step, field } => {
                let spec = self.spec.step(step).ok_or("WIRE.BAD_VALUE")?;
                let mut found = self.index.get(step);
                if matches!(&spec.kind, Kind::Job { each: Some(_), .. }) {
                    // An empty list is stored as one settled placeholder row; it is not an item.
                    if found.first().and_then(|inst| inst.fan_n) == Some(0) {
                        found = &[];
                    }
                    let succeeded = found.iter().filter(|inst| inst.state == State::Succeeded);
                    return match field.as_str() {
                        "failed" => {
                            Ok(json!(found.iter().filter(|inst| matches!(inst.state, State::Failed | State::Cancelled | State::Skipped)).count()))
                        }
                        "succeeded" => Ok(json!(succeeded.count())),
                        field => {
                            let mut values = vec![];
                            for inst in succeeded {
                                values.push(inst.output.as_ref().and_then(|output| output.get(field)).cloned().ok_or("WIRE.BAD_VALUE")?);
                            }
                            Ok(Value::Array(values))
                        }
                    };
                }
                let inst = found.first().filter(|inst| inst.state == State::Succeeded).ok_or("WIRE.BAD_VALUE")?;
                inst.output.as_ref().and_then(|output| output.get(field)).cloned().ok_or("WIRE.BAD_VALUE")
            }
        }
    }

    fn child_input(&self, with: &[(String, Source)], var: Option<&Value>) -> Result<Value, &'static str> {
        let mut input = Map::new();
        for (field, source) in with {
            input.insert(field.clone(), self.eval(source, var)?);
        }
        Ok(Value::Object(input))
    }
}

/// Decides one orchestration pass from a complete snapshot. Pure: no clock, no I/O. The caller persists the plan in the
/// same transaction that locked the instance.
pub fn plan(spec: &Spec, input: &Value, insts: &[Inst], mode: Mode) -> Plan {
    let mut plan = Plan::default();
    let index = InstanceIndex::new(insts);
    let ctx = Ctx { spec, input, index: &index };
    let classes: BTreeMap<&str, Class> = spec.steps.iter().map(|step| (step.name.as_str(), classify(spec, step, &index))).collect();
    // One failed, cancelled or uncertain instance trips failFast at once, even inside a fan-out that still has running items.
    let broken = classes.values().any(|class| *class == Class::Broken)
        || insts.iter().any(|inst| matches!(inst.state, State::Failed | State::Cancelled | State::Unknown));
    let stopping = mode != Mode::Run || (spec.fail_fast && broken);

    // A wait whose bound passed fails the step (the signal handler and this sweep race on the row lock, first writer wins).
    let mut expired_waits = BTreeSet::new();
    for inst in insts {
        if inst.state == State::Waiting && inst.wait_expired && !stopping {
            plan.mark.push((inst.step.clone(), inst.idx, State::Failed, Some("WIRE.DEADLINE_EXCEEDED".into())));
            expired_waits.insert((inst.step.as_str(), inst.idx));
        }
    }

    if stopping {
        return stop_plan(insts, mode, || failure_code(spec, insts, &index));
    }

    // Steps that can no longer run because an ancestor is broken are skipped (collect mode).
    let mut skipped = BTreeSet::new();
    let mut effective: BTreeMap<&str, Class> = classes.clone();
    for step in &spec.steps {
        let blocked = step.after.iter().any(|dep| effective[dep.as_str()] == Class::Broken);
        if blocked && effective[step.name.as_str()] == Class::Active {
            let started = index.get(&step.name).iter().any(|inst| inst.state != State::Pending);
            if !started {
                effective.insert(step.name.as_str(), Class::Broken);
                skipped.insert(step.name.as_str());
                for inst in index.get(&step.name) {
                    plan.mark.push((step.name.clone(), inst.idx, State::Skipped, None));
                }
            }
        }
    }

    let mut running = insts.iter().filter(|inst| inst.state == State::Dispatched).count();
    for step in &spec.steps {
        if effective[step.name.as_str()] != Class::Active || skipped.contains(step.name.as_str()) {
            continue;
        }
        if !step.after.iter().all(|dep| effective[dep.as_str()] == Class::Done) {
            continue;
        }
        let found = index.get(&step.name);
        match &step.kind {
            Kind::Wait { .. } => {
                if let Some(inst) = found.first().filter(|inst| inst.state == State::Pending) {
                    let _ = inst;
                    plan.open_waits.push(step.name.clone());
                }
            }
            Kind::Job { operation, with, each: None } => {
                if found.first().is_some_and(|inst| inst.state == State::Pending) && running < MAX_PARALLEL {
                    running += 1;
                    plan.dispatch.push(Dispatch {
                        step: step.name.clone(),
                        idx: 0,
                        operation: operation.clone(),
                        input: ctx.child_input(with, None),
                    });
                }
            }
            Kind::Job { operation, with, each: Some(each) } => {
                let fan_n = found.first().and_then(|inst| inst.fan_n);
                let Some(n) = fan_n else {
                    // First visit: the list is known now that every ancestor is done.
                    match ctx.eval(&each.over, None) {
                        Ok(Value::Array(items)) if items.len() <= each.bound => plan.expand.push((step.name.clone(), items.len())),
                        _ => plan.mark.push((step.name.clone(), 0, State::Failed, Some("WIRE.BAD_VALUE".into()))),
                    }
                    continue;
                };
                let Ok(Value::Array(items)) = ctx.eval(&each.over, None) else {
                    plan.mark.push((step.name.clone(), 0, State::Failed, Some("WIRE.BAD_VALUE".into())));
                    continue;
                };
                let mut active = found.iter().filter(|inst| inst.state == State::Dispatched).count();
                #[allow(clippy::explicit_counter_loop)]
                for inst in found.iter().filter(|inst| inst.state == State::Pending) {
                    if active >= each.max || running >= MAX_PARALLEL || inst.idx >= n {
                        break;
                    }
                    let Some(item) = items.get(inst.idx as usize) else { break };
                    active += 1;
                    running += 1;
                    plan.dispatch.push(Dispatch {
                        step: step.name.clone(),
                        idx: inst.idx,
                        operation: operation.clone(),
                        input: ctx.child_input(with, Some(item)),
                    });
                }
            }
        }
    }

    // Finish only when nothing can change any more.
    let nothing_pending = plan.expand.is_empty() && plan.dispatch.is_empty() && plan.open_waits.is_empty();
    let all_terminal = spec.steps.iter().all(|step| effective[step.name.as_str()] != Class::Active);
    if nothing_pending && all_terminal && !insts.iter().any(|inst| inst.state == State::Dispatched || inst.state == State::Waiting) {
        let every_done = spec.steps.iter().all(|step| effective[step.name.as_str()] == Class::Done);
        plan.finish = Some(if every_done {
            let mut output = Map::new();
            let mut refusal = None;
            for (field, source) in &spec.result {
                match ctx.eval(source, None) {
                    Ok(value) => {
                        output.insert(field.clone(), value);
                    }
                    Err(code) => refusal = Some(code),
                }
            }
            match refusal {
                None => Finish::Succeeded(Value::Object(output)),
                Some(_) => Finish::Failed("WIRE.OUTPUT_INVALID".into()),
            }
        } else {
            Finish::Failed(failure_code(spec, insts, &index))
        });
    }
    plan
}

// ---------------------------------------------------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------------------------------------------------

/// What a signal attempt found.
#[derive(Clone, Debug, PartialEq)]
pub enum SignalOutcome {
    /// The wait step now succeeded with the payload as its output.
    Accepted,
    /// The same signal key and payload were already recorded.
    Replayed,
    /// Same key, different payload.
    KeyMismatch,
    /// The wait step has not opened yet (an earlier step is still running).
    NotOpen,
    /// The wait step ended without this signal: timed out, cancelled, skipped or the workflow is stopping.
    Closed,
    /// A different signal already satisfied the step.
    AlreadySignalled,
}

#[derive(Clone, Debug)]
pub struct Target {
    pub run_id: String,
    pub operation: String,
    pub contract: String,
    pub deployment: String,
    pub input: Value,
    pub state: String,
}

#[derive(Clone, Debug)]
pub struct Due {
    pub run_id: String,
    pub operation: String,
    pub contract: String,
    pub deployment: String,
    pub owner: String,
    pub actor: i64,
    pub grant: Value,
    pub input: Value,
    pub trace_id: Option<String>,
    pub parent_state: String,
    pub parent_expired: bool,
    pub ttl_ms: i64,
}

#[derive(Clone, Debug)]
pub struct StepRow {
    pub step: String,
    pub idx: i32,
    pub state: String,
    pub job_id: Option<String>,
    pub error: Option<String>,
}

pub struct Store {
    schema: String,
}

pub fn payload_digest(payload: &Value) -> String {
    let bytes = serde_json::to_vec(payload).unwrap_or_default();
    Sha256::digest(&bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Store {
    pub fn new(schema: impl Into<String>) -> Result<Self, Error> {
        let schema = schema.into();
        JobStore::new(schema.clone())?;
        Ok(Self { schema })
    }

    fn jobs(&self) -> String {
        format!("{}.aip_jobs", self.schema)
    }

    /// Accepts a workflow: the parent job row (running under the marker lease, never claimed) plus one row per static step.
    /// Idempotent on the same key as an ordinary job; a different request under the key is a conflict.
    pub async fn start(&self, client: &impl GenericClient, new: NewRun, spec: &Spec) -> Result<Run, Error> {
        if new.owner.is_empty()
            || new.actor <= 0
            || new.operation.is_empty()
            || new.contract.is_empty()
            || new.deployment.is_empty()
            || new.key.is_empty()
            || new.key.len() > 256
            || new.ttl_ms <= 0
            || new.delay_ms != 0
            || [&new.owner, &new.operation, &new.contract, &new.deployment, &new.key].iter().any(|value| value.contains('\0'))
            || !crate::messages::valid_message_payload(&new.input)
            || !crate::messages::valid_message_payload(&new.grant)
        {
            return Err(Error::InvalidRun);
        }
        let input_bytes = serde_json::to_vec(&new.input).map_err(|error| Error::Database(error.to_string()))?;
        if input_bytes.len() > 1 << 20 {
            return Err(Error::PayloadTooLarge);
        }
        let input_digest: String = Sha256::digest(&input_bytes).iter().map(|byte| format!("{byte:02x}")).collect();
        let jobs = self.jobs();
        let id = Uuid::new_v4();
        let inserted = client
            .query_opt(
                &format!(
                    "WITH t AS (SELECT clock_timestamp() AS now, clock_timestamp()+($11::bigint*interval '1 millisecond') AS due) \
                     INSERT INTO {jobs} (id,owner,actor_id,grant_data,operation,contract_digest,deployment_digest,implementation_digest,input,input_digest,idempotency_key,state,attempt,max_attempts,lease_epoch,lease_owner,lease_until,attempt_deadline,timeout_ms,result_ttl_ms,initial_delay_ms,next_run_at,run_deadline,trace_id) \
                     SELECT $1,$2,$3,$4,$5,$6,$7,'workflow',$8,$9,$10,'RUNNING',1,1,1,'{LEASE_OWNER}',t.due,t.due,$11,$12,0,t.now,t.due,$13 FROM t \
                     ON CONFLICT (owner,operation,contract_digest,deployment_digest,idempotency_key) DO NOTHING RETURNING id"
                ),
                &[&id, &new.owner, &new.actor, &new.grant, &new.operation, &new.contract, &new.deployment, &new.input, &input_digest, &new.key, &spec.expire_ms, &new.ttl_ms, &new.trace_id],
            )
            .await?;
        let replayed = inserted.is_none();
        let run_id = match inserted {
            Some(row) => {
                let run_id: Uuid = row.try_get(0)?;
                client
                    .execute(
                        &format!(
                            "INSERT INTO {s}.aip_workflows(run_id,operation,contract_digest,deployment_digest,state) VALUES($1,$2,$3,$4,'ACTIVE')",
                            s = self.schema
                        ),
                        &[&run_id, &new.operation, &new.contract, &new.deployment],
                    )
                    .await?;
                for step in &spec.steps {
                    client
                        .execute(
                            &format!("INSERT INTO {s}.aip_workflow_steps(run_id,step,idx,state) VALUES($1,$2,0,'PENDING')", s = self.schema),
                            &[&run_id, &step.name],
                        )
                        .await?;
                }
                run_id
            }
            None => {
                let row = client
                    .query_one(
                        &format!(
                            "SELECT id,input_digest,actor_id,timeout_ms,result_ttl_ms,implementation_digest FROM {jobs} \
                             WHERE owner=$1 AND operation=$2 AND contract_digest=$3 AND deployment_digest=$4 AND idempotency_key=$5"
                        ),
                        &[&new.owner, &new.operation, &new.contract, &new.deployment, &new.key],
                    )
                    .await?;
                let same = row.try_get::<_, String>(1)? == input_digest
                    && row.try_get::<_, i64>(2)? == new.actor
                    && row.try_get::<_, i64>(3)? == spec.expire_ms
                    && row.try_get::<_, i64>(4)? == new.ttl_ms
                    && row.try_get::<_, String>(5)? == "workflow";
                if !same {
                    return Err(Error::IdempotencyConflict);
                }
                row.try_get(0)?
            }
        };
        let mut run = JobStore::new(self.schema.clone())?
            .status(client, &run_id.to_string(), &new.owner)
            .await?
            .ok_or_else(|| Error::Database("inserted workflow disappeared".into()))?;
        run.replayed = replayed;
        Ok(run)
    }

    /// The next instance that is due, locked for this transaction. Other instances skip it.
    pub async fn lock_due(&self, client: &impl GenericClient) -> Result<Option<Due>, Error> {
        let jobs = self.jobs();
        let row = client
            .query_opt(
                &format!(
                    "SELECT w.run_id,w.operation,w.contract_digest,w.deployment_digest,j.owner,j.actor_id,j.grant_data,j.input,j.trace_id,j.state,j.run_deadline<=clock_timestamp(),j.result_ttl_ms \
                     FROM {s}.aip_workflows w JOIN {jobs} j ON j.id=w.run_id \
                     WHERE w.state='ACTIVE' AND w.next_check_at<=clock_timestamp() ORDER BY w.next_check_at,w.run_id FOR UPDATE OF w SKIP LOCKED LIMIT 1",
                    s = self.schema
                ),
                &[],
            )
            .await?;
        row.map(|row| {
            Ok(Due {
                run_id: row.try_get::<_, Uuid>(0)?.to_string(),
                operation: row.try_get(1)?,
                contract: row.try_get(2)?,
                deployment: row.try_get(3)?,
                owner: row.try_get(4)?,
                actor: row.try_get(5)?,
                grant: row.try_get(6)?,
                input: row.try_get(7)?,
                trace_id: row.try_get(8)?,
                parent_state: row.try_get(9)?,
                parent_expired: row.try_get(10)?,
                ttl_ms: row.try_get(11)?,
            })
        })
        .transpose()
    }

    /// Instances with their child job's current state folded in. `settled` tells which child states are final.
    pub async fn snapshot(&self, client: &impl GenericClient, run_id: &str) -> Result<Vec<SnapshotRow>, Error> {
        let id = Uuid::parse_str(run_id).map_err(|_| Error::InvalidRun)?;
        let rows = client
            .query(
                &format!(
                    "SELECT s.step,s.idx,s.fan_n,s.state,s.job_id,s.output,s.error,COALESCE(s.wait_until<=clock_timestamp(),false), \
                       j.state,j.output,j.error,j.result_expires_at IS NOT NULL AND j.result_expires_at<=clock_timestamp() \
                     FROM {s}.aip_workflow_steps s LEFT JOIN {jobs} j ON j.id=s.job_id WHERE s.run_id=$1 ORDER BY s.step,s.idx",
                    s = self.schema,
                    jobs = self.jobs()
                ),
                &[&id],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                Ok(SnapshotRow {
                    step: row.try_get(0)?,
                    idx: row.try_get(1)?,
                    fan_n: row.try_get(2)?,
                    state: row.try_get(3)?,
                    job_id: row.try_get::<_, Option<Uuid>>(4)?.map(|id| id.to_string()),
                    output: row.try_get(5)?,
                    error: row.try_get(6)?,
                    wait_expired: row.try_get(7)?,
                    child_state: row.try_get(8)?,
                    child_output: row.try_get(9)?,
                    child_error: row.try_get(10)?,
                    child_output_expired: row.try_get::<_, Option<bool>>(11)?.unwrap_or(false),
                })
            })
            .collect()
    }

    pub async fn expand(&self, client: &impl GenericClient, run_id: &str, step: &str, n: usize) -> Result<(), Error> {
        let id = Uuid::parse_str(run_id).map_err(|_| Error::InvalidRun)?;
        let count = i32::try_from(n).map_err(|_| Error::InvalidRun)?;
        let table = format!("{}.aip_workflow_steps", self.schema);
        if n == 0 {
            client
                .execute(
                    &format!("UPDATE {table} SET fan_n=0,state='SUCCEEDED',updated_at=clock_timestamp() WHERE run_id=$1 AND step=$2 AND idx=0 AND fan_n IS NULL AND state='PENDING'"),
                    &[&id, &step],
                )
                .await?;
            return Ok(());
        }
        client
            .execute(
                &format!("UPDATE {table} SET fan_n=$3,updated_at=clock_timestamp() WHERE run_id=$1 AND step=$2 AND idx=0 AND fan_n IS NULL"),
                &[&id, &step, &count],
            )
            .await?;
        client
            .execute(
                &format!("INSERT INTO {table}(run_id,step,idx,state) SELECT $1,$2,g,'PENDING' FROM generate_series(1,$3-1) g ON CONFLICT DO NOTHING"),
                &[&id, &step, &count],
            )
            .await?;
        Ok(())
    }

    /// Records the observed or decided state of one instance. Only moves forward: a terminal row is never rewritten.
    #[allow(clippy::too_many_arguments)]
    pub async fn set_state(
        &self,
        client: &impl GenericClient,
        run_id: &str,
        step: &str,
        idx: i32,
        state: State,
        job_id: Option<&str>,
        output: Option<&Value>,
        error: Option<&str>,
    ) -> Result<(), Error> {
        let id = Uuid::parse_str(run_id).map_err(|_| Error::InvalidRun)?;
        let job = job_id.map(Uuid::parse_str).transpose().map_err(|_| Error::InvalidRun)?;
        client
            .execute(
                &format!(
                    "UPDATE {s}.aip_workflow_steps SET state=$4,job_id=COALESCE($5,job_id),output=COALESCE($6,output),error=COALESCE($7,error),updated_at=clock_timestamp() \
                     WHERE run_id=$1 AND step=$2 AND idx=$3 AND state IN ('PENDING','DISPATCHED','WAITING')",
                    s = self.schema
                ),
                &[&id, &step, &idx, &state.name(), &job, &output, &error],
            )
            .await?;
        Ok(())
    }

    pub async fn open_wait(&self, client: &impl GenericClient, run_id: &str, step: &str, timeout_ms: i64) -> Result<(), Error> {
        let id = Uuid::parse_str(run_id).map_err(|_| Error::InvalidRun)?;
        client
            .execute(
                &format!(
                    "UPDATE {s}.aip_workflow_steps SET state='WAITING',wait_until=clock_timestamp()+($3::bigint*interval '1 millisecond'),updated_at=clock_timestamp() \
                     WHERE run_id=$1 AND step=$2 AND idx=0 AND state='PENDING'",
                    s = self.schema
                ),
                &[&id, &step, &timeout_ms],
            )
            .await?;
        Ok(())
    }

    /// The earliest moment the sweep has to look at this instance again.
    pub async fn schedule_next(&self, client: &impl GenericClient, run_id: &str, soon_ms: Option<i64>) -> Result<(), Error> {
        let id = Uuid::parse_str(run_id).map_err(|_| Error::InvalidRun)?;
        // With children in flight look again soon; with only open waits sleep until the nearest bound; never past the expiry.
        client
            .execute(
                &format!(
                    "UPDATE {s}.aip_workflows w SET next_check_at=LEAST( \
                       COALESCE(clock_timestamp()+($2::bigint*interval '1 millisecond'),'infinity'::timestamptz), \
                       COALESCE((SELECT min(wait_until) FROM {s}.aip_workflow_steps WHERE run_id=w.run_id AND state='WAITING'),'infinity'::timestamptz), \
                       (SELECT run_deadline FROM {jobs} WHERE id=w.run_id)) \
                     WHERE w.run_id=$1",
                    s = self.schema,
                    jobs = self.jobs()
                ),
                &[&id, &soon_ms],
            )
            .await?;
        Ok(())
    }

    /// Wake an instance now (a signal arrived, the owner cancelled).
    pub async fn wake(&self, client: &impl GenericClient, run_id: &str) -> Result<(), Error> {
        let id = Uuid::parse_str(run_id).map_err(|_| Error::InvalidRun)?;
        client
            .execute(
                &format!("UPDATE {s}.aip_workflows SET next_check_at=clock_timestamp() WHERE run_id=$1 AND state='ACTIVE'", s = self.schema),
                &[&id],
            )
            .await?;
        Ok(())
    }

    /// Settles the parent job row and the workflow row together. A parent that already went terminal (expiry sweep) is left as it is.
    pub async fn finish(&self, client: &impl GenericClient, run_id: &str, finish: &Finish) -> Result<(), Error> {
        let id = Uuid::parse_str(run_id).map_err(|_| Error::InvalidRun)?;
        let jobs = self.jobs();
        let (state, output, error): (&str, Option<&Value>, Option<&str>) = match finish {
            Finish::Succeeded(output) => ("SUCCEEDED", Some(output), None),
            Finish::Failed(code) => ("FAILED", None, Some(code.as_str())),
            Finish::Cancelled => ("CANCELLED", None, None),
        };
        client
            .execute(
                &format!(
                    "UPDATE {jobs} SET state=$2,output=$3,error=$4,lease_owner=NULL,lease_until=NULL,result_expires_at=clock_timestamp()+(result_ttl_ms::text||' milliseconds')::interval \
                     WHERE id=$1 AND lease_owner='{LEASE_OWNER}' AND state IN ('RUNNING','CANCEL_REQUESTED')"
                ),
                &[&id, &state, &output, &error],
            )
            .await?;
        client.execute(&format!("UPDATE {s}.aip_workflows SET state=$2 WHERE run_id=$1 AND state='ACTIVE'", s = self.schema), &[&id, &state]).await?;
        Ok(())
    }

    /// The instance a signal addresses, regardless of owner. Locks the workflow row so a racing sweep or signal waits.
    pub async fn signal_target(&self, client: &impl GenericClient, run_id: &str) -> Result<Option<Target>, Error> {
        let Ok(id) = Uuid::parse_str(run_id) else { return Ok(None) };
        let row = client
            .query_opt(
                &format!(
                    "SELECT w.operation,w.contract_digest,w.deployment_digest,j.input,j.state FROM {s}.aip_workflows w JOIN {jobs} j ON j.id=w.run_id \
                     WHERE w.run_id=$1 AND w.state='ACTIVE' FOR UPDATE OF w",
                    s = self.schema,
                    jobs = self.jobs()
                ),
                &[&id],
            )
            .await?;
        row.map(|row| {
            Ok(Target {
                run_id: id.to_string(),
                operation: row.try_get(0)?,
                contract: row.try_get(1)?,
                deployment: row.try_get(2)?,
                input: row.try_get(3)?,
                state: row.try_get(4)?,
            })
        })
        .transpose()
    }

    /// Satisfies an open wait. Call with the workflow row locked (`signal_target`) so the sweep and the signal serialize.
    pub async fn record_signal(
        &self,
        client: &impl GenericClient,
        run_id: &str,
        step: &str,
        key: &str,
        payload: &Value,
        signer_actor: i64,
    ) -> Result<SignalOutcome, Error> {
        let id = Uuid::parse_str(run_id).map_err(|_| Error::InvalidRun)?;
        let digest = payload_digest(payload);
        let existing = client
            .query_opt(
                &format!("SELECT signal_key,payload_digest FROM {s}.aip_workflow_signals WHERE run_id=$1 AND step=$2", s = self.schema),
                &[&id, &step],
            )
            .await?;
        if let Some(row) = existing {
            let (stored_key, stored_digest): (String, String) = (row.try_get(0)?, row.try_get(1)?);
            return Ok(match (stored_key == key, stored_digest == digest) {
                (true, true) => SignalOutcome::Replayed,
                (true, false) => SignalOutcome::KeyMismatch,
                (false, _) => SignalOutcome::AlreadySignalled,
            });
        }
        // The bound is checked under the row lock, in the database clock: a signal at or after the bound loses to expiry.
        let changed = client
            .execute(
                &format!(
                    "UPDATE {s}.aip_workflow_steps SET state='SUCCEEDED',output=$3,updated_at=clock_timestamp() \
                     WHERE run_id=$1 AND step=$2 AND idx=0 AND state='WAITING' AND wait_until>clock_timestamp()",
                    s = self.schema
                ),
                &[&id, &step, payload],
            )
            .await?;
        if changed != 1 {
            let state = client
                .query_opt(&format!("SELECT state FROM {s}.aip_workflow_steps WHERE run_id=$1 AND step=$2 AND idx=0", s = self.schema), &[&id, &step])
                .await?;
            return Ok(match state.map(|row| row.try_get::<_, String>(0)).transpose()?.as_deref() {
                Some("PENDING") => SignalOutcome::NotOpen,
                _ => SignalOutcome::Closed,
            });
        }
        client
            .execute(
                &format!(
                    "INSERT INTO {s}.aip_workflow_signals(run_id,step,signal_key,payload_digest,payload,signer_actor) VALUES($1,$2,$3,$4,$5,$6)",
                    s = self.schema
                ),
                &[&id, &step, &key, &digest, payload, &signer_actor],
            )
            .await?;
        self.wake(client, run_id).await?;
        Ok(SignalOutcome::Accepted)
    }

    /// Operator and test view of the instances of one workflow, for its owner only.
    pub async fn steps(&self, client: &impl GenericClient, run_id: &str, owner: &str) -> Result<Option<Vec<StepRow>>, Error> {
        let id = Uuid::parse_str(run_id).map_err(|_| Error::InvalidRun)?;
        let allowed = client
            .query_opt(
                &format!(
                    "SELECT 1 FROM {s}.aip_workflows w JOIN {jobs} j ON j.id=w.run_id WHERE w.run_id=$1 AND j.owner=$2",
                    s = self.schema,
                    jobs = self.jobs()
                ),
                &[&id, &owner],
            )
            .await?;
        if allowed.is_none() {
            return Ok(None);
        }
        let rows = client
            .query(
                &format!("SELECT step,idx,state,job_id,error FROM {s}.aip_workflow_steps WHERE run_id=$1 ORDER BY step,idx", s = self.schema),
                &[&id],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                Ok(StepRow {
                    step: row.try_get(0)?,
                    idx: row.try_get(1)?,
                    state: row.try_get(2)?,
                    job_id: row.try_get::<_, Option<Uuid>>(3)?.map(|id| id.to_string()),
                    error: row.try_get(4)?,
                })
            })
            .collect::<Result<Vec<_>, Error>>()
            .map(Some)
    }

    /// Clears signal payloads and step outputs of workflows whose result window ended; the rows themselves go with the parent.
    pub async fn expire_payloads(&self, client: &impl GenericClient) -> Result<u64, Error> {
        Ok(client
            .execute(
                &format!(
                    "UPDATE {s}.aip_workflow_steps t SET output=NULL WHERE t.output IS NOT NULL AND t.run_id IN ( \
                       SELECT w.run_id FROM {s}.aip_workflows w JOIN {jobs} j ON j.id=w.run_id \
                       WHERE w.state<>'ACTIVE' AND j.result_expires_at<=clock_timestamp() LIMIT 200)",
                    s = self.schema,
                    jobs = self.jobs()
                ),
                &[],
            )
            .await?
            + client
                .execute(
                    &format!(
                        "UPDATE {s}.aip_workflow_signals t SET payload='{{}}'::jsonb WHERE t.payload<>'{{}}'::jsonb AND t.run_id IN ( \
                           SELECT w.run_id FROM {s}.aip_workflows w JOIN {jobs} j ON j.id=w.run_id \
                           WHERE w.state<>'ACTIVE' AND j.result_expires_at<=clock_timestamp() LIMIT 200)",
                        s = self.schema,
                        jobs = self.jobs()
                    ),
                    &[],
                )
                .await?)
    }

    pub async fn is_workflow(&self, client: &impl GenericClient, run_id: &str) -> Result<bool, Error> {
        let id = Uuid::parse_str(run_id).map_err(|_| Error::InvalidRun)?;
        Ok(client.query_opt(&format!("SELECT 1 FROM {s}.aip_workflows WHERE run_id=$1", s = self.schema), &[&id]).await?.is_some())
    }
}

#[derive(Clone, Debug)]
pub struct SnapshotRow {
    pub step: String,
    pub idx: i32,
    pub fan_n: Option<i32>,
    pub state: String,
    pub job_id: Option<String>,
    pub output: Option<Value>,
    pub error: Option<String>,
    pub wait_expired: bool,
    pub child_state: Option<String>,
    pub child_output: Option<Value>,
    pub child_error: Option<String>,
    pub child_output_expired: bool,
}

/// A child's output is copied into the workflow's own tables before the child's result window ends. Larger outputs are not
/// carried between steps.
pub const MAX_STEP_OUTPUT_BYTES: usize = 64 * 1024;

/// A child job's end state as seen by the workflow.
pub fn settle_child(row: &SnapshotRow, unsettled_effect: bool) -> Option<(State, Option<Value>, Option<String>)> {
    let child = row.child_state.as_deref();
    match child {
        None => Some((State::Failed, None, Some("WIRE.RESULT_EXPIRED".into()))),
        Some("QUEUED" | "RUNNING" | "CANCEL_REQUESTED") => None,
        Some("SUCCEEDED") => {
            let output = row.child_output.clone().filter(|_| !row.child_output_expired);
            Some(match output {
                Some(output) if serde_json::to_vec(&output).map_or(usize::MAX, |bytes| bytes.len()) <= MAX_STEP_OUTPUT_BYTES => {
                    (State::Succeeded, Some(output), None)
                }
                Some(_) => (State::Failed, None, Some("WIRE.OUTPUT_TOO_LARGE".into())),
                None => (State::Failed, None, Some("WIRE.RESULT_EXPIRED".into())),
            })
        }
        Some("FAILED" | "CANCELLED") if unsettled_effect => Some((State::Unknown, None, Some("WIRE.EFFECT_UNKNOWN".into()))),
        Some("CANCELLED") => Some((State::Cancelled, None, None)),
        Some(_) => Some((State::Failed, None, Some(row.child_error.clone().unwrap_or_else(|| "WIRE.JOB_FAILED".into())))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(fail_fast: bool) -> Spec {
        let facts = json!({"workflow": {"expireMs": 3_600_000, "failure": if fail_fast {"failFast"} else {"collect"}, "steps": [
            {"name":"fetch","after":[],"operation":"fetchPage","each":{"over":{"path":["input","urls"]},"as":"url","max":2,"bound":8},"with":{"url":{"path":["url"]}}},
            {"name":"merge","after":["fetch"],"operation":"mergePages","with":{"lengths":{"path":["fetch","length"]}}},
            {"name":"approval","after":["merge"],"wait":{"signal":"approve","timeoutMs":60_000},"payload":[["approved","Bool",null]]},
            {"name":"side","after":[],"operation":"other","with":{}}
        ], "result": {"total":{"path":["merge","total"]},"failed":{"path":["fetch","failed"]},"approved":{"path":["approval","approved"]}}}});
        Spec::from_facts(&facts).unwrap()
    }

    fn inst(step: &str, idx: i32, fan_n: Option<i32>, state: State, output: Option<Value>) -> Inst {
        Inst { step: step.into(), idx, fan_n, state, job_id: Some(format!("job-{step}-{idx}")), output, error: None, wait_expired: false }
    }

    fn fresh() -> Vec<Inst> {
        ["fetch", "merge", "approval", "side"].iter().map(|s| Inst { job_id: None, ..inst(s, 0, None, State::Pending, None) }).collect()
    }

    #[test]
    fn first_pass_expands_the_fan_out_and_starts_independent_steps() {
        let spec = spec(true);
        let plan = plan(&spec, &json!({"urls":["a","b","c"]}), &fresh(), Mode::Run);
        assert_eq!(plan.expand, vec![("fetch".to_string(), 3)]);
        assert_eq!(plan.dispatch.len(), 1);
        assert_eq!(plan.dispatch[0].step, "side");
        assert_eq!(plan.dispatch[0].input, Ok(json!({})));
        assert!(plan.finish.is_none());
    }

    #[test]
    fn fan_out_respects_the_per_step_cap_and_orders_by_index() {
        let spec = spec(true);
        let mut insts = vec![
            inst("fetch", 0, Some(3), State::Dispatched, None),
            inst("fetch", 1, None, State::Pending, None),
            inst("fetch", 2, None, State::Pending, None),
        ];
        insts.extend(["merge", "approval"].iter().map(|s| Inst { job_id: None, ..inst(s, 0, None, State::Pending, None) }));
        insts.push(inst("side", 0, None, State::Succeeded, Some(json!({}))));
        let plan = plan(&spec, &json!({"urls":["a","b","c"]}), &insts, Mode::Run);
        // max 2: one running, so exactly one more starts and it is the lowest pending index.
        assert_eq!(plan.dispatch.iter().map(|d| (d.step.as_str(), d.idx)).collect::<Vec<_>>(), vec![("fetch", 1)]);
        assert_eq!(plan.dispatch[0].input, Ok(json!({"url":"b"})));
    }

    #[test]
    fn fan_in_receives_ordered_outputs_and_collect_mode_counts_failures() {
        let spec = spec(false);
        let mut insts = vec![
            inst("fetch", 0, Some(3), State::Succeeded, Some(json!({"length":10}))),
            inst("fetch", 1, None, State::Failed, None),
            inst("fetch", 2, None, State::Succeeded, Some(json!({"length":30}))),
            Inst { job_id: None, ..inst("merge", 0, None, State::Pending, None) },
            Inst { job_id: None, ..inst("approval", 0, None, State::Pending, None) },
            inst("side", 0, None, State::Succeeded, Some(json!({}))),
        ];
        let first = plan(&spec, &json!({"urls":["a","b","c"]}), &insts, Mode::Run);
        assert_eq!(first.dispatch.len(), 1);
        assert_eq!(first.dispatch[0].input, Ok(json!({"lengths":[10,30]})), "failed items are left out, order is kept");
        insts[3] = inst("merge", 0, None, State::Succeeded, Some(json!({"total":40})));
        let second = plan(&spec, &json!({"urls":["a","b","c"]}), &insts, Mode::Run);
        assert_eq!(second.open_waits, vec!["approval".to_string()]);
        insts[4] = inst("approval", 0, None, State::Succeeded, Some(json!({"approved":true})));
        let done = plan(&spec, &json!({"urls":["a","b","c"]}), &insts, Mode::Run);
        assert_eq!(done.finish, Some(Finish::Succeeded(json!({"total":40,"failed":1,"approved":true}))));
    }

    #[test]
    fn fail_fast_cancels_running_siblings_and_fails_once_they_settle() {
        let spec = spec(true);
        let insts = vec![
            inst("fetch", 0, Some(2), State::Failed, None),
            inst("fetch", 1, None, State::Dispatched, None),
            Inst { job_id: None, ..inst("merge", 0, None, State::Pending, None) },
            Inst { job_id: None, ..inst("approval", 0, None, State::Pending, None) },
            inst("side", 0, None, State::Dispatched, None),
        ];
        let stopping = plan(&spec, &json!({"urls":["a","b"]}), &insts, Mode::Run);
        assert_eq!(stopping.cancel_jobs, vec!["job-fetch-1".to_string(), "job-side-0".to_string()]);
        assert!(stopping.finish.is_none(), "not finished while children are still running");
        assert!(stopping.dispatch.is_empty());
        let settled: Vec<Inst> = insts
            .into_iter()
            .map(|mut i| {
                if i.state == State::Dispatched {
                    i.state = State::Cancelled;
                }
                i
            })
            .collect();
        let done = plan(&spec, &json!({"urls":["a","b"]}), &settled, Mode::Run);
        assert_eq!(done.finish, Some(Finish::Failed("WIRE.JOB_FAILED".into())));
    }

    #[test]
    fn uncertain_outcomes_never_unlock_dependents_and_win_the_error() {
        let spec = spec(false);
        let insts = vec![
            inst("fetch", 0, Some(1), State::Unknown, None),
            Inst { job_id: None, ..inst("merge", 0, None, State::Pending, None) },
            Inst { job_id: None, ..inst("approval", 0, None, State::Pending, None) },
            inst("side", 0, None, State::Succeeded, Some(json!({}))),
        ];
        let plan = plan(&spec, &json!({"urls":["a"]}), &insts, Mode::Run);
        assert!(plan.dispatch.is_empty() && plan.open_waits.is_empty());
        assert_eq!(plan.mark.iter().filter(|m| m.2 == State::Skipped).count(), 2, "merge and approval are skipped");
        assert_eq!(plan.finish, Some(Finish::Failed("WIRE.EFFECT_UNKNOWN".into())));
    }

    #[test]
    fn cancel_and_expiry_stop_every_instance_and_report_honestly() {
        let spec = spec(true);
        let mut insts = fresh();
        insts[0] = inst("fetch", 0, Some(1), State::Dispatched, None);
        let cancelling = plan(&spec, &json!({"urls":["a"]}), &insts, Mode::Cancel);
        assert_eq!(cancelling.cancel_jobs, vec!["job-fetch-0".to_string()]);
        assert!(cancelling.finish.is_none());
        insts[0].state = State::Cancelled;
        assert_eq!(plan(&spec, &json!({"urls":["a"]}), &insts, Mode::Cancel).finish, Some(Finish::Cancelled));
        assert_eq!(plan(&spec, &json!({"urls":["a"]}), &insts, Mode::Expire).finish, Some(Finish::Failed("deadline_exceeded".into())));
        insts[0].state = State::Unknown;
        assert_eq!(
            plan(&spec, &json!({"urls":["a"]}), &insts, Mode::Cancel).finish,
            Some(Finish::Failed("WIRE.CANCELLATION_UNCONFIRMED".into())),
            "an uncertain child is never reported as a confirmed cancellation"
        );
    }

    #[test]
    fn an_expired_wait_fails_the_step_and_the_workflow() {
        let spec = spec(true);
        let mut insts = vec![
            inst("fetch", 0, Some(0), State::Succeeded, None),
            inst("merge", 0, None, State::Succeeded, Some(json!({"total":0}))),
            Inst { job_id: None, wait_expired: true, ..inst("approval", 0, None, State::Waiting, None) },
            inst("side", 0, None, State::Succeeded, Some(json!({}))),
        ];
        let first = plan(&spec, &json!({"urls":[]}), &insts, Mode::Run);
        assert_eq!(first.mark, vec![("approval".to_string(), 0, State::Failed, Some("WIRE.DEADLINE_EXCEEDED".to_string()))]);
        insts[2].state = State::Failed;
        insts[2].error = Some("WIRE.DEADLINE_EXCEEDED".into());
        assert_eq!(plan(&spec, &json!({"urls":[]}), &insts, Mode::Run).finish, Some(Finish::Failed("WIRE.DEADLINE_EXCEEDED".into())));
    }

    #[test]
    fn empty_fan_out_succeeds_with_empty_results() {
        let spec = spec(true);
        let insts = vec![
            inst("fetch", 0, Some(0), State::Succeeded, None),
            Inst { job_id: None, ..inst("merge", 0, None, State::Pending, None) },
            Inst { job_id: None, ..inst("approval", 0, None, State::Pending, None) },
            inst("side", 0, None, State::Succeeded, Some(json!({}))),
        ];
        let plan = plan(&spec, &json!({"urls":[]}), &insts, Mode::Run);
        assert_eq!(plan.dispatch[0].input, Ok(json!({"lengths":[]})));
    }

    #[test]
    fn a_value_that_does_not_resolve_is_a_refusal_not_a_guess() {
        let spec = spec(true);
        let insts = vec![
            inst("fetch", 0, Some(1), State::Succeeded, Some(json!({"unexpected":1}))),
            Inst { job_id: None, ..inst("merge", 0, None, State::Pending, None) },
            Inst { job_id: None, ..inst("approval", 0, None, State::Pending, None) },
            inst("side", 0, None, State::Succeeded, Some(json!({}))),
        ];
        let plan = plan(&spec, &json!({"urls":["a"]}), &insts, Mode::Run);
        assert_eq!(plan.dispatch[0].input, Err("WIRE.BAD_VALUE"));
    }

    #[test]
    fn ordered_fan_in_at_the_instance_limit_preserves_original_input_indices() {
        let steps = (0..4)
            .map(|n| StepSpec {
                name: format!("measure{n}"),
                after: vec![],
                kind: Kind::Job {
                    operation: "measure".into(),
                    with: vec![("item".into(), Source::Var("item".into()))],
                    each: Some(Each { over: Source::Input("items".into()), var: "item".into(), max: 16, bound: 64 }),
                },
            })
            .collect::<Vec<_>>();
        let spec = Spec {
            expire_ms: 60_000,
            fail_fast: false,
            result: vec![("readings".into(), Source::Step { step: "measure0".into(), field: "reading".into() })],
            steps,
        };
        // Four independent 64-item steps fill the compiler's 256-instance
        // limit. The persisted snapshot need not arrive in index order.
        let mut rows = vec![];
        for n in 0..4 {
            for idx in 0..64 {
                rows.push(inst(&format!("measure{n}"), idx, (idx == 0).then_some(64), State::Succeeded, Some(json!({"reading":idx}))));
            }
        }
        rows.reverse();
        let input = json!({"items": (0..64).collect::<Vec<_>>()});
        let result = plan(&spec, &input, &rows, Mode::Run);
        assert_eq!(result.finish, Some(Finish::Succeeded(json!({"readings": (0..64).collect::<Vec<_>>()}))));
        assert!(result.dispatch.is_empty());
        // Equal indices preserve source order even for a defensive snapshot
        // that the database's primary key would ordinarily prohibit.
        rows.push(inst("measure0", 0, Some(64), State::Succeeded, Some(json!({"reading":999}))));
        let found = InstanceIndex::new(&rows);
        assert_eq!(found.get("measure0")[0].output, Some(json!({"reading":0})));
        assert_eq!(found.get("measure0")[1].output, Some(json!({"reading":999})));
    }

    #[test]
    fn child_keys_are_deterministic_and_reserved() {
        assert_eq!(Spec::child_key("run", "fetch", 3), "wf:run:fetch:3");
    }

    #[test]
    fn malformed_facts_are_not_a_workflow() {
        assert!(Spec::from_facts(&json!({"workflow": {"expireMs": 10, "failure": "collect", "steps": [], "result": {}}})).is_none());
        assert!(Spec::from_facts(&json!({"kind":"job"})).is_none());
    }
}
