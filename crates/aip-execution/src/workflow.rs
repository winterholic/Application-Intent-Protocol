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
use crate::durable_admission::{prepare_workflow, validate_workflow_delay};
use crate::durable_lifecycle::{RunReplay, signal_not_accepted, signal_replay};
use crate::jobs::{Error, NewRun, Run, Store as JobStore};
use crate::workflow_compensate::Compensate;
use crate::workflow_when::{BYPASS_MARKER, Cond, Verdict};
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
/// Bounded poison-instance retry after a confirmed savepoint rollback.
pub const WORKFLOW_PASS_BACKOFF_MS: i64 = 5_000;
// Same existing limits as definition workflow_facts; cross-crate admission tests
// compile the boundary definitions, without adding a product compiler dependency.
const MAX_WORKFLOW_STEPS: usize = 32;
const MAX_WORKFLOW_INSTANCES: usize = 256;
const STEP_STATES: &str = "'PENDING','DISPATCHED','WAITING','SUCCEEDED','FAILED','CANCELLED','SKIPPED','UNKNOWN'";

pub(crate) const WORKFLOWS_TABLE: &str = "aip_workflows";
pub(crate) const STEPS_TABLE: &str = "aip_workflow_steps";
pub(crate) const SIGNALS_TABLE: &str = "aip_workflow_signals";

pub fn ddl(schema: &str) -> Result<String, Error> {
    JobStore::new(schema)?;
    Ok(format!(
        "CREATE TABLE {schema}.{WORKFLOWS_TABLE} (\
           run_id uuid PRIMARY KEY REFERENCES {schema}.aip_jobs(id) ON DELETE CASCADE, \
           operation text NOT NULL, contract_digest text NOT NULL, deployment_digest text NOT NULL, \
           state text NOT NULL CHECK(state IN ('ACTIVE','SUCCEEDED','FAILED','CANCELLED')), \
           next_check_at timestamptz NOT NULL DEFAULT clock_timestamp(), created_at timestamptz NOT NULL DEFAULT clock_timestamp()); \
         CREATE TABLE {schema}.{STEPS_TABLE} (\
           run_id uuid NOT NULL REFERENCES {schema}.{WORKFLOWS_TABLE}(run_id) ON DELETE CASCADE, \
           step text NOT NULL, idx integer NOT NULL CHECK(idx>=0), fan_n integer CHECK(fan_n>=0), \
           state text NOT NULL CHECK(state IN ({STEP_STATES})), job_id uuid, output jsonb, error text, wait_until timestamptz, \
           updated_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(run_id,step,idx)); \
         CREATE TABLE {schema}.{SIGNALS_TABLE} (\
           run_id uuid NOT NULL REFERENCES {schema}.{WORKFLOWS_TABLE}(run_id) ON DELETE CASCADE, \
           step text NOT NULL, signal_key text NOT NULL, payload_digest text NOT NULL, payload jsonb NOT NULL, signer_actor bigint NOT NULL, \
           created_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(run_id,step)); \
         CREATE INDEX aip_workflows_due_idx ON {schema}.{WORKFLOWS_TABLE}(next_check_at,run_id) WHERE state='ACTIVE'; \
         CREATE INDEX aip_workflow_steps_job_idx ON {schema}.{STEPS_TABLE}(job_id) WHERE job_id IS NOT NULL"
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
    /// BIZ-02: the failed items of a `failure collect` fan-out, `"<item index>:<code>"` (plus `":<appCode>"` for a declared refusal) in item order.
    /// Compiled only when a definition reads `step.failures`; every other definition keeps its facts and digests.
    Failures(String),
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
    /// BIZ-01: the step runs only when this holds; `None` for every step of a definition that does not use `when`.
    pub when: Option<Cond>,
    /// FLOW-02: the undo of this step when the run ends without success; `None` for every step of a definition that does not use it.
    pub compensate: Option<Compensate>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub expire_ms: i64,
    pub fail_fast: bool,
    pub steps: Vec<StepSpec>,
    pub result: Vec<(String, Source)>,
}

pub(crate) fn source(fact: &Value) -> Option<Source> {
    if let Some(literal) = fact.get("literal") {
        return Some(Source::Literal(literal.clone()));
    }
    let path: Vec<&str> = fact.get("path")?.as_array()?.iter().map(Value::as_str).collect::<Option<_>>()?;
    match path.as_slice() {
        ["input", field] => Some(Source::Input((*field).into())),
        [step, "failures"] if fact.get("failures") == Some(&Value::Bool(true)) => Some(Source::Failures((*step).into())),
        [var] => Some(Source::Var((*var).into())),
        [step, field] => Some(Source::Step { step: (*step).into(), field: (*field).into() }),
        _ => None,
    }
}

fn step_of(source: &Source) -> Option<&str> {
    match source {
        Source::Step { step, .. } | Source::Failures(step) => Some(step),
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
        // BIZ-01: steps a `when` may bypass (their outputs are never readable) and every step's transitive `after` ancestors.
        let mut conditional = BTreeSet::new();
        let mut ancestors: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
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
            let when = match step.get("when") {
                None => None,
                // A present but unreadable condition holds the workflow (fail closed): never run the step unconditionally.
                Some(fact) => Some(Cond::from_facts(fact)?),
            };
            let mut visible = BTreeSet::new();
            for dependency in &after {
                visible.extend(ancestors.get(dependency).into_iter().flatten().cloned());
                visible.insert(dependency.clone());
            }
            let mut reads: Vec<&str> = when.as_ref().map(Cond::step_reads).unwrap_or_default();
            match &kind {
                Kind::Job { with, each, .. } => {
                    reads.extend(with.iter().map(|(_, source)| source).chain(each.iter().map(|each| &each.over)).filter_map(step_of));
                }
                Kind::Wait { .. } => {}
            }
            if reads.iter().any(|read| !visible.contains(*read) || conditional.contains(*read)) {
                return None;
            }
            // FLOW-02: a compensation is only ever read for a step that succeeded, so it may read that step's own output even when
            // the step carries a `when`; an ancestor a `when` may have bypassed is unreadable, and a shape this reader does not
            // know holds the workflow (fail closed) instead of starting it without its undo.
            let compensate = match step.get("compensate") {
                None => None,
                Some(fact) => {
                    if !matches!(&kind, Kind::Job { each: None, .. }) {
                        return None;
                    }
                    let compensate = Compensate::from_fact(fact)?;
                    if compensate.step_reads().any(|read| read != name && (!visible.contains(read) || conditional.contains(read))) {
                        return None;
                    }
                    Some(compensate)
                }
            };
            if when.is_some() {
                conditional.insert(name.clone());
            }
            ancestors.insert(name.clone(), visible);
            prior.insert(name.clone());
            steps.push(StepSpec { name, after, kind, when, compensate });
        }
        let mut result = vec![];
        for (field, fact) in flow["result"].as_object()? {
            let fact = source(fact)?;
            if step_of(&fact).is_some_and(|step| conditional.contains(step)) {
                return None;
            }
            result.push((field.clone(), fact));
        }
        // A failure list exists only for a collecting fan-out: anything else is a shape the compiler does not produce.
        let reads_failures = |source: &Source| match source {
            Source::Failures(step) => !fail_fast && steps.iter().any(|s| &s.name == step && matches!(s.kind, Kind::Job { each: Some(_), .. })),
            _ => true,
        };
        let sources = steps.iter().flat_map(|step| match &step.kind {
            Kind::Job { with, each, .. } => with.iter().map(|(_, source)| source).chain(each.iter().map(|each| &each.over)).collect::<Vec<_>>(),
            Kind::Wait { .. } => vec![],
        });
        if !sources.chain(result.iter().map(|(_, source)| source)).all(reads_failures) {
            return None;
        }
        Some(Spec { expire_ms, fail_fast, steps, result })
    }

    pub fn step(&self, name: &str) -> Option<&StepSpec> {
        self.steps.iter().find(|step| step.name == name)
    }

    /// Some step declares a compensation: only then does the run arm, and later drain, compensation rows.
    pub fn has_compensation(&self) -> bool {
        self.steps.iter().any(|step| step.compensate.is_some())
    }

    /// The deterministic idempotency key of one compensating child. Distinct from every forward key (`..:<idx>` is numeric).
    pub fn comp_key(run_id: &str, step: &str) -> String {
        format!("wf:{run_id}:{step}:c")
    }

    /// Whether a job key is a compensating child's (`wf:<run>:<step>:c`). `wf:` is a reserved prefix no caller can submit.
    pub fn is_comp_key(key: &str) -> bool {
        key.strip_prefix("wf:").is_some_and(|rest| rest.ends_with(":c") && rest.matches(':').count() >= 2)
    }

    /// `(run, step, idx)` of a forward child's key (`wf:<run>:<step>:<idx>`), `None` for any other key.
    pub fn parse_child_key(key: &str) -> Option<(&str, &str, i32)> {
        let rest = key.strip_prefix("wf:")?;
        let (run, rest) = rest.split_once(':')?;
        let (step, idx) = rest.rsplit_once(':')?;
        Some((run, step, idx.parse().ok().filter(|idx| *idx >= 0)?))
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

fn instances<'a>(insts: &'a [Inst], step: &str) -> Vec<&'a Inst> {
    let mut found: Vec<&Inst> = insts.iter().filter(|inst| inst.step == step).collect();
    found.sort_by_key(|inst| inst.idx);
    found
}

/// A step its `when` bypassed: `SKIPPED` with the bypass marker. Unlike a skip caused by a broken ancestor it is done.
fn bypassed(inst: &Inst) -> bool {
    inst.state == State::Skipped && inst.error.as_deref() == Some(BYPASS_MARKER)
}

fn classify(spec: &Spec, step: &StepSpec, insts: &[Inst]) -> Class {
    let found = instances(insts, &step.name);
    if found.first().is_some_and(|inst| bypassed(inst)) {
        return Class::Done;
    }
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
/// A FAILED instance wins over a CANCELLED one: under `failFast` the siblings that the stop itself cancelled carry no code of
/// their own and may sit before the failed item, so the run reports the root cause rather than a generic code.
fn failure_code(spec: &Spec, insts: &[Inst]) -> String {
    if insts.iter().any(|inst| inst.state == State::Unknown) {
        return "WIRE.EFFECT_UNKNOWN".into();
    }
    for wanted in [State::Failed, State::Cancelled] {
        for step in &spec.steps {
            for inst in instances(insts, &step.name) {
                if inst.state == wanted {
                    return match inst.error.as_deref() {
                        // A declared refusal keeps its name after a space (`WIRE.RULE_REFUSED NOT_READY`); the run fails with the code alone.
                        Some(code) if code.starts_with("WIRE.") => code.split(' ').next().unwrap_or(code).to_string(),
                        _ => "WIRE.JOB_FAILED".into(),
                    };
                }
            }
        }
    }
    "WIRE.JOB_FAILED".into()
}

/// One entry of `step.failures`: the item index and what the item ended with. A failed item carries the code its job ended with, and a
/// declared refusal keeps its name (`WIRE.RULE_REFUSED NOT_READY` is stored, and listed as `3:WIRE.RULE_REFUSED:NOT_READY`). Any other
/// failure without a recorded `WIRE.` code is `WIRE.JOB_FAILED`. An item whose job was cancelled from outside, or that never ran, has no
/// code to report (no wire code means "cancelled"), so it is listed by state: `4:CANCELLED`, `5:SKIPPED`.
fn item_failure(inst: &Inst) -> String {
    let wire_code = |word: &str| {
        word.strip_prefix("WIRE.").is_some_and(|rest| {
            rest.starts_with(|c: char| c.is_ascii_uppercase()) && rest.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        })
    };
    let app_name = |word: &str| {
        word.len() <= 48
            && word.starts_with(|c: char| c.is_ascii_uppercase())
            && word.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    };
    match inst.state {
        State::Cancelled => return format!("{}:CANCELLED", inst.idx),
        State::Skipped => return format!("{}:SKIPPED", inst.idx),
        _ => {}
    }
    let stored = inst.error.as_deref().unwrap_or("");
    match stored.split_once(' ') {
        // The one stored form with a second word: exactly `WIRE.RULE_REFUSED NAME`.
        Some(("WIRE.RULE_REFUSED", name)) if app_name(name) => format!("{}:WIRE.RULE_REFUSED:{name}", inst.idx),
        Some((code, _)) if wire_code(code) => format!("{}:{code}", inst.idx),
        None if wire_code(stored) => format!("{}:{stored}", inst.idx),
        _ => format!("{}:WIRE.JOB_FAILED", inst.idx),
    }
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

struct Ctx<'a> {
    spec: &'a Spec,
    input: &'a Value,
    insts: &'a [Inst],
}

impl Ctx<'_> {
    fn eval(&self, source: &Source, var: Option<&Value>) -> Result<Value, &'static str> {
        match source {
            Source::Literal(value) => Ok(value.clone()),
            Source::Input(field) => self.input.get(field).cloned().ok_or("WIRE.BAD_VALUE"),
            Source::Var(_) => var.cloned().ok_or("WIRE.BAD_VALUE"),
            Source::Failures(step) => {
                let mut found = instances(self.insts, step);
                if found.first().and_then(|inst| inst.fan_n) == Some(0) {
                    found.clear();
                }
                let failed = found.iter().filter(|inst| matches!(inst.state, State::Failed | State::Cancelled | State::Skipped));
                Ok(Value::Array(failed.map(|inst| Value::String(item_failure(inst))).collect()))
            }
            Source::Step { step, field } => {
                let spec = self.spec.step(step).ok_or("WIRE.BAD_VALUE")?;
                let mut found = instances(self.insts, step);
                if matches!(&spec.kind, Kind::Job { each: Some(_), .. }) {
                    // An empty list is stored as one settled placeholder row; it is not an item.
                    if found.first().and_then(|inst| inst.fan_n) == Some(0) {
                        found.clear();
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
    let ctx = Ctx { spec, input, insts };
    let classes: BTreeMap<&str, Class> = spec.steps.iter().map(|step| (step.name.as_str(), classify(spec, step, insts))).collect();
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
        return stop_plan(insts, mode, || failure_code(spec, insts));
    }

    // Steps that can no longer run because an ancestor is broken are skipped (collect mode).
    let mut skipped = BTreeSet::new();
    let mut effective: BTreeMap<&str, Class> = classes.clone();
    for step in &spec.steps {
        let blocked = step.after.iter().any(|dep| effective[dep.as_str()] == Class::Broken);
        if blocked && effective[step.name.as_str()] == Class::Active {
            let started = instances(insts, &step.name).iter().any(|inst| inst.state != State::Pending);
            if !started {
                effective.insert(step.name.as_str(), Class::Broken);
                skipped.insert(step.name.as_str());
                for inst in instances(insts, &step.name) {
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
        let found = instances(insts, &step.name);
        // BIZ-01: decided once, before the step first starts (an `each` step that was expanded has started). The inputs are
        // immutable and the ancestors are done, so a restart reaches the same verdict.
        if let Some(when) = step.when.as_ref().filter(|_| found.first().is_some_and(|inst| inst.state == State::Pending && inst.fan_n.is_none())) {
            match when.verdict(&|source| ctx.eval(source, None)) {
                Verdict::Run => {}
                Verdict::Bypass => {
                    plan.mark.push((step.name.clone(), 0, State::Skipped, Some(BYPASS_MARKER.into())));
                    // Done without an output: the steps after it may start in this same decision.
                    effective.insert(step.name.as_str(), Class::Done);
                    continue;
                }
                Verdict::Refuse(code) => {
                    plan.mark.push((step.name.clone(), 0, State::Failed, Some(code.into())));
                    continue;
                }
            }
        }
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
            Finish::Failed(failure_code(spec, insts))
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
        let input_digest = prepare_workflow(&new)?.digest;
        validate_workflow_delay(new.delay_ms, spec.expire_ms)?;
        let jobs = self.jobs();
        let id = Uuid::new_v4();
        let inserted = client
            .query_opt(
                &format!(
                    "WITH t AS (SELECT clock_timestamp() AS now, clock_timestamp()+($11::bigint*interval '1 millisecond') AS due) \
                     INSERT INTO {jobs} (id,owner,actor_id,grant_data,operation,contract_digest,deployment_digest,implementation_digest,input,input_digest,idempotency_key,state,attempt,max_attempts,lease_epoch,lease_owner,lease_until,attempt_deadline,timeout_ms,result_ttl_ms,initial_delay_ms,next_run_at,run_deadline,trace_id) \
                     SELECT $1,$2,$3,$4,$5,$6,$7,'workflow',$8,$9,$10,'RUNNING',1,1,1,'{LEASE_OWNER}',t.due,t.due,$11,$12,$13,t.now+($13::bigint*interval '1 millisecond'),t.due,$14 FROM t \
                     ON CONFLICT (owner,operation,contract_digest,deployment_digest,idempotency_key) DO NOTHING RETURNING id"
                ),
                &[&id, &new.owner, &new.actor, &new.grant, &new.operation, &new.contract, &new.deployment, &new.input, &input_digest, &new.key, &spec.expire_ms, &new.ttl_ms, &new.delay_ms, &new.trace_id],
            )
            .await?;
        let replayed = inserted.is_none();
        let run_id = match inserted {
            Some(row) => {
                let run_id: Uuid = row.try_get(0)?;
                client
                    .execute(
                        &format!(
                            "INSERT INTO {s}.aip_workflows(run_id,operation,contract_digest,deployment_digest,state,next_check_at) SELECT $1,$2,$3,$4,'ACTIVE',next_run_at FROM {jobs} WHERE id=$1",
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
                // The declaration is frozen with the run, so the undo does not depend on which definition is loaded later.
                if spec.has_compensation() {
                    crate::workflow_compensate::Store::new(self.schema.clone())?.arm(client, &run_id.to_string(), spec).await?;
                }
                run_id
            }
            None => {
                let row = client
                    .query_one(
                        &format!(
                            "SELECT id,input_digest,actor_id,timeout_ms,result_ttl_ms,implementation_digest,initial_delay_ms FROM {jobs} \
                             WHERE owner=$1 AND operation=$2 AND contract_digest=$3 AND deployment_digest=$4 AND idempotency_key=$5"
                        ),
                        &[&new.owner, &new.operation, &new.contract, &new.deployment, &new.key],
                    )
                    .await?;
                let replay = RunReplay {
                    input_digest: Some(row.try_get(1)?),
                    implementation: Some(row.try_get(5)?),
                    actor: Some(row.try_get(2)?),
                    timeout_ms: Some(row.try_get(3)?),
                    ttl_ms: Some(row.try_get(4)?),
                    delay_ms: Some(row.try_get(6)?),
                };
                let same = replay.matches_workflow(&new, &input_digest, spec.expire_ms);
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
                     WHERE w.state='ACTIVE' AND w.next_check_at<=clock_timestamp() AND (j.state<>'RUNNING' OR j.next_run_at<=clock_timestamp() OR j.run_deadline<=clock_timestamp()) ORDER BY w.next_check_at,w.run_id FOR UPDATE OF w SKIP LOCKED LIMIT 1",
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

    /// Delay a failed pass while the original due-row lock is still held and
    /// its nested writes have been confirmed rolled back. A later committed
    /// signal/cancel can wake this row; no post-commit or unlocked overwrite.
    pub async fn defer_failed_pass(&self, client: &impl GenericClient, run_id: &str) -> Result<(), Error> {
        let id = Uuid::parse_str(run_id).map_err(|_| Error::InvalidRun)?;
        let changed = client.execute(
            &format!("WITH t AS (SELECT clock_timestamp() AS now) UPDATE {s}.aip_workflows w SET next_check_at=CASE WHEN j.run_deadline>t.now THEN LEAST(t.now+($2::bigint*interval '1 millisecond'),j.run_deadline) ELSE t.now+($2::bigint*interval '1 millisecond') END FROM {jobs} j,t WHERE w.run_id=$1 AND w.state='ACTIVE' AND j.id=w.run_id", s=self.schema,jobs=self.jobs()),
            &[&id, &WORKFLOW_PASS_BACKOFF_MS],
        ).await?;
        if changed != 1 {
            return Err(Error::Database("active workflow disappeared during failed pass".into()));
        }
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
            return Ok(signal_replay(&stored_key, &stored_digest, key, &digest));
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
            return Ok(signal_not_accepted(state.map(|row| row.try_get::<_, String>(0)).transpose()?.as_deref()));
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

    fn failures_spec(fail_fast: bool, each: bool) -> Option<Spec> {
        let over = if each { json!({"over":{"path":["input","urls"]},"as":"url","max":2,"bound":8}) } else { Value::Null };
        let mut fetch = json!({"name":"fetch","after":[],"operation":"fetchPage","with":{"url":{"path":["input","url"]}}});
        if each {
            fetch["each"] = over;
            fetch["with"] = json!({"url":{"path":["url"]}});
        }
        let facts = json!({"workflow": {"expireMs": 3_600_000, "failure": if fail_fast {"failFast"} else {"collect"}, "steps": [fetch],
            "result": {"failures":{"path":["fetch","failures"],"failures":true},"failed":{"path":["fetch","failed"]}}}});
        Spec::from_facts(&facts)
    }

    #[test]
    fn biz02_collected_failures_list_item_index_code_and_declared_refusal_name_in_item_order() {
        let spec = failures_spec(false, true).unwrap();
        let mut insts = vec![
            inst("fetch", 0, Some(6), State::Succeeded, Some(json!({"length":10}))),
            Inst { error: Some("WIRE.RULE_REFUSED NOT_READY".into()), ..inst("fetch", 1, None, State::Failed, None) },
            Inst { error: Some("WIRE.EXTENSION_REJECTED".into()), ..inst("fetch", 2, None, State::Failed, None) },
            Inst { error: Some("boom".into()), ..inst("fetch", 3, None, State::Failed, None) },
            inst("fetch", 4, None, State::Cancelled, None),
            inst("fetch", 5, None, State::Skipped, None),
        ];
        let input = json!({"urls":["a","b","c","d","e","f"]});
        let done = plan(&spec, &input, &insts, Mode::Run);
        assert_eq!(
            done.finish,
            Some(Finish::Succeeded(json!({
                "failures": ["1:WIRE.RULE_REFUSED:NOT_READY", "2:WIRE.EXTENSION_REJECTED", "3:WIRE.JOB_FAILED", "4:CANCELLED", "5:SKIPPED"],
                "failed": 5
            })))
        );
        // Only the exact stored form carries a name: free text, other codes' tails and a name on another code never leak.
        for (stored, entry) in [
            ("WIRE.RULE_REFUSED not a name", "1:WIRE.RULE_REFUSED"),
            ("WIRE.RULE_REFUSED NOT_READY extra", "1:WIRE.RULE_REFUSED"),
            ("WIRE.EXTENSION_REJECTED CUSTOM", "1:WIRE.EXTENSION_REJECTED"),
            ("wire.lower", "1:WIRE.JOB_FAILED"),
            ("", "1:WIRE.JOB_FAILED"),
        ] {
            insts[1].error = Some(stored.into());
            let Some(Finish::Succeeded(out)) = plan(&spec, &input, &insts, Mode::Run).finish else { panic!("{stored}") };
            assert_eq!(out["failures"][0], entry, "stored {stored:?}");
        }
    }

    #[test]
    fn biz02_failures_are_empty_when_nothing_failed_or_the_list_was_empty() {
        let spec = failures_spec(false, true).unwrap();
        let all_ok = vec![
            inst("fetch", 0, Some(2), State::Succeeded, Some(json!({"length":1}))),
            inst("fetch", 1, None, State::Succeeded, Some(json!({"length":2}))),
        ];
        assert_eq!(plan(&spec, &json!({"urls":["a","b"]}), &all_ok, Mode::Run).finish, Some(Finish::Succeeded(json!({"failures": [], "failed": 0}))));
        let none = vec![inst("fetch", 0, Some(0), State::Succeeded, None)];
        assert_eq!(plan(&spec, &json!({"urls":[]}), &none, Mode::Run).finish, Some(Finish::Succeeded(json!({"failures": [], "failed": 0}))));
    }

    #[test]
    fn biz02_failures_source_is_refused_unless_it_reads_a_collecting_fan_out() {
        assert!(failures_spec(false, true).is_some());
        assert!(failures_spec(true, true).is_none(), "failFast stops at the first failure: there is no list to read");
        assert!(failures_spec(false, false).is_none(), "a single job has no item failures");
        // A definition that does not read the list keeps the exact old facts: the marker is absent and the source is the old one.
        let old = json!({"path":["fetch","length"]});
        assert_eq!(source(&old), Some(Source::Step { step: "fetch".into(), field: "length".into() }));
        assert_eq!(source(&json!({"path":["fetch","failures"]})), Some(Source::Step { step: "fetch".into(), field: "failures".into() }));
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
    fn a_failed_item_names_the_run_error_even_when_a_lower_index_sibling_was_cancelled_by_the_stop() {
        let spec = spec(true);
        let failed = Inst { error: Some("WIRE.RULE_REFUSED NOT_READY".into()), ..inst("fetch", 1, Some(3), State::Failed, None) };
        let insts = vec![
            inst("fetch", 0, None, State::Cancelled, None),
            failed,
            inst("fetch", 2, None, State::Cancelled, None),
            Inst { job_id: None, ..inst("merge", 0, None, State::Skipped, None) },
            Inst { job_id: None, ..inst("approval", 0, None, State::Skipped, None) },
            Inst { job_id: None, ..inst("side", 0, None, State::Skipped, None) },
        ];
        assert_eq!(failure_code(&spec, &insts), "WIRE.RULE_REFUSED");
        let only_cancelled: Vec<Inst> = insts
            .into_iter()
            .map(|mut i| {
                if i.state == State::Failed {
                    i.state = State::Cancelled;
                    i.error = None;
                }
                i
            })
            .collect();
        assert_eq!(failure_code(&spec, &only_cancelled), "WIRE.JOB_FAILED", "a run that only has cancelled instances keeps the generic code");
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
    fn child_keys_are_deterministic_and_reserved() {
        assert_eq!(Spec::child_key("run", "fetch", 3), "wf:run:fetch:3");
    }

    // ---- BIZ-01: step `when` ----------------------------------------------------------------------------------------------

    fn branch_facts(fail_fast: bool) -> Value {
        let express = json!({"compare": {"op": "=", "left": {"path": ["input", "express"]}, "right": {"literal": true}}});
        let big = json!({"compare": {"op": ">=", "left": {"path": ["reserve", "qty"]}, "right": {"literal": 10}}});
        json!({"workflow": {"expireMs": 3_600_000, "failure": if fail_fast {"failFast"} else {"collect"}, "steps": [
            {"name":"reserve","after":[],"operation":"reserveStock","with":{"id":{"path":["input","id"]}}},
            {"name":"rush","after":["reserve"],"when":{"all":[express, big]},"operation":"expedite","with":{"id":{"path":["input","id"]}}},
            {"name":"ship","after":["reserve","rush"],"operation":"shipOrder","with":{"n":{"path":["reserve","qty"]}}}
        ], "result": {"qty":{"path":["reserve","qty"]}}}})
    }

    fn branch(fail_fast: bool) -> Spec {
        Spec::from_facts(&branch_facts(fail_fast)).unwrap()
    }

    fn pending(step: &str) -> Inst {
        Inst { job_id: None, ..inst(step, 0, None, State::Pending, None) }
    }

    fn bypass_mark(step: &str) -> (String, i32, State, Option<String>) {
        (step.into(), 0, State::Skipped, Some("when_false".into()))
    }

    fn with_step(mut insts: Vec<Inst>, replacement: Inst) -> Vec<Inst> {
        let at = insts.iter().position(|inst| inst.step == replacement.step && inst.idx == replacement.idx).unwrap();
        insts[at] = replacement;
        insts
    }

    fn branch_fresh() -> Vec<Inst> {
        vec![pending("reserve"), pending("rush"), pending("ship")]
    }

    fn bypassed_inst(step: &str) -> Inst {
        Inst { error: Some("when_false".into()), ..inst(step, 0, None, State::Skipped, None) }
    }

    #[test]
    fn a_guard_is_not_asked_before_its_ancestors_are_done() {
        let spec = branch(true);
        let input = json!({"id": 1, "express": true});
        let first = plan(&spec, &input, &branch_fresh(), Mode::Run);
        assert_eq!(first.dispatch.iter().map(|d| d.step.as_str()).collect::<Vec<_>>(), vec!["reserve"]);
        assert!(first.mark.is_empty(), "rush waits for reserve, so no verdict yet");
        let running = with_step(branch_fresh(), inst("reserve", 0, None, State::Dispatched, None));
        let plan = plan(&spec, &input, &running, Mode::Run);
        assert!(plan.mark.is_empty() && plan.dispatch.is_empty());
    }

    #[test]
    fn a_true_guard_runs_the_step_and_a_false_guard_bypasses_it_in_the_skipped_state() {
        let spec = branch(true);
        let done = with_step(branch_fresh(), inst("reserve", 0, None, State::Succeeded, Some(json!({"qty": 12}))));
        let run = plan(&spec, &json!({"id": 1, "express": true}), &done, Mode::Run);
        assert!(run.mark.is_empty(), "{run:?}");
        assert_eq!(run.dispatch.iter().map(|d| d.step.as_str()).collect::<Vec<_>>(), vec!["rush"]);
        assert!(run.finish.is_none());

        // The input decides.
        let by_input = plan(&spec, &json!({"id": 1, "express": false}), &done, Mode::Run);
        assert_eq!(by_input.mark, vec![bypass_mark("rush")]);
        // An ancestor output decides (qty 5 < 10), even though the input says express.
        let small = with_step(branch_fresh(), inst("reserve", 0, None, State::Succeeded, Some(json!({"qty": 5}))));
        let by_output = plan(&spec, &json!({"id": 1, "express": true}), &small, Mode::Run);
        assert_eq!(by_output.mark, vec![bypass_mark("rush")]);
        assert!(by_output.finish.is_none(), "the workflow is not finished while ship has not run");
    }

    #[test]
    fn a_bypassed_step_is_done_without_output_so_later_steps_run_and_failfast_is_not_tripped() {
        let spec = branch(true);
        let input = json!({"id": 1, "express": false});
        let insts = with_step(with_step(branch_fresh(), inst("reserve", 0, None, State::Succeeded, Some(json!({"qty": 12})))), bypassed_inst("rush"));
        let next = plan(&spec, &input, &insts, Mode::Run);
        assert!(next.mark.is_empty(), "a persisted bypass is not decided again: {next:?}");
        assert_eq!(next.dispatch.iter().map(|d| (d.step.as_str(), d.input.clone())).collect::<Vec<_>>(), vec![("ship", Ok(json!({"n": 12})))]);
        assert!(next.cancel_jobs.is_empty() && next.finish.is_none());
        let finished = with_step(insts, inst("ship", 0, None, State::Succeeded, Some(json!({}))));
        assert_eq!(plan(&spec, &input, &finished, Mode::Run).finish, Some(Finish::Succeeded(json!({"qty": 12}))));
    }

    #[test]
    fn a_restart_reaches_the_same_verdict_and_a_skip_without_the_marker_is_still_a_block() {
        let spec = branch(false);
        let input = json!({"id": 1, "express": false});
        let done = with_step(branch_fresh(), inst("reserve", 0, None, State::Succeeded, Some(json!({"qty": 12}))));
        // The pass that decided the bypass may be replayed from the same rows any number of times, with the same outcome.
        assert_eq!(plan(&spec, &input, &done, Mode::Run), plan(&spec, &input, &done, Mode::Run));
        // A step skipped because an ancestor broke carries no marker and keeps blocking its dependents (collect mode).
        let broken = with_step(
            with_step(branch_fresh(), inst("reserve", 0, None, State::Succeeded, Some(json!({"qty": 12})))),
            Inst { error: None, ..inst("rush", 0, None, State::Skipped, None) },
        );
        let blocked = plan(&spec, &input, &broken, Mode::Run);
        assert!(blocked.dispatch.is_empty(), "ship must not start behind a broken (not bypassed) step: {blocked:?}");
        assert_eq!(blocked.mark, vec![("ship".to_string(), 0, State::Skipped, None)]);
    }

    #[test]
    fn a_guard_value_that_does_not_resolve_fails_the_step_instead_of_guessing() {
        let spec = branch(true);
        let done = with_step(branch_fresh(), inst("reserve", 0, None, State::Succeeded, Some(json!({"unexpected": 1}))));
        let refused = plan(&spec, &json!({"id": 1, "express": true}), &done, Mode::Run);
        assert_eq!(refused.mark, vec![("rush".to_string(), 0, State::Failed, Some("WIRE.BAD_VALUE".to_string()))]);
        assert!(refused.dispatch.is_empty());
    }

    #[test]
    fn an_each_and_a_wait_step_can_be_bypassed_before_they_expand_or_open() {
        let facts = json!({"workflow": {"expireMs": 3_600_000, "failure": "failFast", "steps": [
            {"name":"fan","after":[],"when":{"compare":{"op":">","left":{"path":["input","n"]},"right":{"literal":0}}},
             "operation":"fetchPage","each":{"over":{"path":["input","urls"]},"as":"url","max":2,"bound":4},"with":{"url":{"path":["url"]}}},
            {"name":"gate","after":[],"when":{"truth":{"path":["input","ask"]}},"wait":{"signal":"ok","timeoutMs":60_000},"payload":[["approved","Bool",null]]}
        ], "result": {}}});
        let spec = Spec::from_facts(&facts).unwrap();
        let insts = vec![pending("fan"), pending("gate")];
        let off = plan(&spec, &json!({"n": 0, "urls": ["a"], "ask": false}), &insts, Mode::Run);
        assert_eq!(off.mark, vec![bypass_mark("fan"), bypass_mark("gate")]);
        assert!(off.expand.is_empty() && off.open_waits.is_empty() && off.dispatch.is_empty());
        let settled = vec![bypassed_inst("fan"), bypassed_inst("gate")];
        assert_eq!(plan(&spec, &json!({"n": 0, "urls": ["a"], "ask": false}), &settled, Mode::Run).finish, Some(Finish::Succeeded(json!({}))));
        let on = plan(&spec, &json!({"n": 1, "urls": ["a"], "ask": true}), &insts, Mode::Run);
        assert!(on.mark.is_empty());
        assert_eq!(on.expand, vec![("fan".to_string(), 1)]);
        assert_eq!(on.open_waits, vec!["gate".to_string()]);
        // Once an `each` step has expanded it has started: its guard is not asked again.
        let started = vec![inst("fan", 0, Some(1), State::Pending, None), pending("gate")];
        let later = plan(&spec, &json!({"n": 0, "urls": ["a"], "ask": true}), &started, Mode::Run);
        assert!(later.mark.is_empty(), "{later:?}");
    }

    #[test]
    fn facts_with_a_condition_this_reader_does_not_know_or_an_illegal_read_hold_the_workflow() {
        let mut unknown = branch_facts(true);
        unknown["workflow"]["steps"][1]["when"] = json!({"xor": []});
        assert!(Spec::from_facts(&unknown).is_none(), "unknown when shape");
        let mut null_when = branch_facts(true);
        null_when["workflow"]["steps"][1]["when"] = Value::Null;
        assert!(Spec::from_facts(&null_when).is_none(), "a present when is never silently dropped");
        // A guard may read only steps it follows: `ship` is later than `rush`, not an ancestor of it.
        let mut not_ancestor = branch_facts(true);
        not_ancestor["workflow"]["steps"][1]["when"] = json!({"compare":{"op":"=","left":{"path":["ship","n"]},"right":{"literal":1}}});
        assert!(Spec::from_facts(&not_ancestor).is_none(), "non-ancestor read");
        // Nothing may read the output of a step that can be bypassed.
        let mut reads_rush = branch_facts(true);
        reads_rush["workflow"]["steps"][2]["with"] = json!({"n":{"path":["rush","n"]}});
        assert!(Spec::from_facts(&reads_rush).is_none(), "with reads a bypassable output");
        let mut result_reads = branch_facts(true);
        result_reads["workflow"]["result"] = json!({"qty":{"path":["rush","n"]}});
        assert!(Spec::from_facts(&result_reads).is_none(), "result reads a bypassable output");
        assert!(Spec::from_facts(&branch_facts(true)).is_some());
    }

    /// FLOW-02: the hand-written shape of a saga. `reserve -> charge -> confirm`, `charge` and `reserve` undo themselves.
    fn saga_facts() -> Value {
        json!({"workflow": {"expireMs": 3_600_000, "failure": "failFast", "steps": [
            {"name":"reserve","after":[],"operation":"reserveStock","with":{"orderId":{"path":["input","orderId"]}},
             "compensate":{"operation":"releaseStock","with":{"orderId":{"path":["input","orderId"]}}}},
            {"name":"charge","after":["reserve"],"operation":"chargeCard","with":{"orderId":{"path":["input","orderId"]}},
             "compensate":{"operation":"refundCard","with":{"chargeId":{"path":["charge","id"]},"orderId":{"path":["input","orderId"]},"hold":{"path":["reserve","holdId"]}}}},
            {"name":"confirm","after":["charge"],"operation":"confirmOrder","with":{"orderId":{"path":["input","orderId"]}}}
        ], "result": {"chargeId":{"path":["charge","id"]}}}})
    }

    #[test]
    fn compensation_facts_are_read_per_step_and_absent_means_none() {
        let spec = Spec::from_facts(&saga_facts()).unwrap();
        assert!(spec.has_compensation());
        let declared: Vec<_> = spec.steps.iter().map(|step| step.compensate.as_ref().map(|c| c.operation.as_str())).collect();
        assert_eq!(declared, [Some("releaseStock"), Some("refundCard"), None]);
        assert_eq!(Spec::comp_key("run", "charge"), "wf:run:charge:c");
        assert_ne!(Spec::comp_key("run", "charge"), Spec::child_key("run", "charge", 0));
        assert!(Spec::is_comp_key(&Spec::comp_key("run", "charge")));
        assert!(!Spec::is_comp_key(&Spec::child_key("run", "charge", 0)) && !Spec::is_comp_key("outbox:x:c") && !Spec::is_comp_key("wf:c"));
        assert_eq!(Spec::parse_child_key(&Spec::child_key("run", "charge", 3)), Some(("run", "charge", 3)));
        assert_eq!(Spec::parse_child_key(&Spec::comp_key("run", "charge")), None);
        // The same workflow without the key is the workflow that existed before the feature.
        let mut plain = saga_facts();
        for step in plain["workflow"]["steps"].as_array_mut().unwrap() {
            step.as_object_mut().unwrap().remove("compensate");
        }
        let plain = Spec::from_facts(&plain).unwrap();
        assert!(!plain.has_compensation());
        assert!(plain.steps.iter().all(|step| step.compensate.is_none()));
    }

    #[test]
    fn compensation_facts_outside_the_supported_shape_hold_the_workflow() {
        let mut cases: Vec<(&str, Value)> = vec![];
        let mut with = |label: &'static str, edit: &dyn Fn(&mut Value)| {
            let mut facts = saga_facts();
            edit(&mut facts["workflow"]["steps"][1]);
            cases.push((label, facts));
        };
        with("null compensate", &|step| step["compensate"] = Value::Null);
        with("not an object", &|step| step["compensate"] = json!("refundCard"));
        with("missing with", &|step| step["compensate"] = json!({"operation":"refundCard"}));
        with("extra key", &|step| step["compensate"]["extra"] = json!(1));
        with("empty operation", &|step| step["compensate"]["operation"] = json!(""));
        with("bad source", &|step| step["compensate"]["with"]["chargeId"] = json!("charge.id"));
        with("loop variable", &|step| step["compensate"]["with"]["chargeId"] = json!({"path":["url"]}));
        with("reads a later step", &|step| step["compensate"]["with"]["chargeId"] = json!({"path":["confirm","id"]}));
        with("reads an unknown step", &|step| step["compensate"]["with"]["chargeId"] = json!({"path":["nothing","id"]}));
        with("on a wait step", &|step| {
            *step = json!({"name":"charge","after":["reserve"],"wait":{"signal":"ok","timeoutMs":60_000},"payload":[["approved","Bool",null]],
                           "compensate":{"operation":"refundCard","with":{}}});
        });
        with("on an each step", &|step| {
            step["each"] = json!({"over":{"path":["input","items"]},"as":"item","max":2,"bound":4});
        });
        for (label, facts) in &cases {
            assert!(Spec::from_facts(facts).is_none(), "{label}");
        }
        // A compensation may not read an ancestor that a `when` can bypass (the output may not exist).
        let mut conditional_ancestor = saga_facts();
        conditional_ancestor["workflow"]["steps"][0]["when"] = json!({"truth":{"path":["input","flag"]}});
        assert!(Spec::from_facts(&conditional_ancestor).is_none(), "reads the output of a conditional ancestor");
        // A step with a `when` may read its own output: the undo only runs for a step that ran.
        let mut own = saga_facts();
        own["workflow"]["steps"][1]["when"] = json!({"truth":{"path":["input","flag"]}});
        own["workflow"]["result"] = json!({});
        assert!(Spec::from_facts(&own).is_some(), "own output of a conditional step");
        // Transitive ancestors are readable, siblings are not.
        let mut sibling = saga_facts();
        sibling["workflow"]["steps"].as_array_mut().unwrap().push(json!({"name":"audit","after":["reserve"],"operation":"audit","with":{}}));
        sibling["workflow"]["steps"][1]["compensate"]["with"]["hold"] = json!({"path":["audit","x"]});
        assert!(Spec::from_facts(&sibling).is_none(), "reads a parallel branch");
    }

    #[test]
    fn malformed_facts_are_not_a_workflow() {
        assert!(Spec::from_facts(&json!({"workflow": {"expireMs": 10, "failure": "collect", "steps": [], "result": {}}})).is_none());
        assert!(Spec::from_facts(&json!({"kind":"job"})).is_none());
    }
}
