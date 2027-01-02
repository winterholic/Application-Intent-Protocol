//! FLOW-02 saga compensation (founder decisions D-5/D-6): the contract core and the PostgreSQL store.
//!
//! A workflow step may declare `compensate <operation> with {..}`. When the run ends without success, every step that
//! succeeded and declared one is undone in reverse declaration order, one at a time, as ordinary durable jobs. A step whose
//! outcome is unknown (an unresolved effect) stops the walk until an operator settles it.
//!
//! This module holds everything that needs no running service:
//! - the facts shape ([`Compensate`]) and its fail-closed reader; an unreadable shape is never guessed,
//! - the pure decisions ([`verdicts`], [`compensation_plan`], [`settle_comp_child`], the value evaluator) over a snapshot,
//! - the table ([`ddl`], created only for deployments that declare compensation) and the [`Store`] over it.
//!
//! Compensation is a phase *after* the parent workflow finishes: the parent keeps its result code and terminal state, and
//! this table carries the undo. The rows are armed when the run is accepted with the declaration frozen in `decl`, so the
//! undo never depends on the definition that is loaded later. The host (`engine/aip-transport`) drives the rows; the
//! database enforces the one-at-a-time rule with a partial unique index.
use crate::jobs::{Error, Store as JobStore};
use crate::workflow::{Inst, Source, Spec, State};
use crate::workflow_when::BYPASS_MARKER;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use tokio_postgres::GenericClient;
use uuid::Uuid;

pub const TABLE: &str = "aip_workflow_compensations";
/// The head compensation child is looked at again this soon.
pub const COMP_POLL_MS: i64 = 500;
/// A pass that could not proceed (database, deployment fence) backs off this long.
pub const COMP_RETRY_MS: i64 = 5_000;
/// A compensating child keeps its result window a full workflow lifetime, so an operator has a week to redrive it.
pub const COMP_CHILD_TTL_MS: i64 = crate::workflow::MAX_WORKFLOW_MS;

const STATES: &str = "'ARMED','PENDING','DISPATCHED','SUCCEEDED','FAILED','UNKNOWN','STEP_UNKNOWN','SKIPPED','WAIVED'";
/// Hold reason recorded when the run's principal can no longer authorize the undo.
pub const HOLD_UNAUTHENTICATED: &str = "WIRE.UNAUTHENTICATED";
/// Forward job states in which the child is still in flight (or about to be): nothing about it may be waived or skipped.
pub const IN_FLIGHT: &str = "'QUEUED','RUNNING','CANCEL_REQUESTED'";
/// `decl` of a guard row. A forward step that has no compensation of its own (no `compensate`, or one instance of an `each` step)
/// still stops the walk when its outcome is unknown; its row carries this marker instead of a declaration, so it can never be
/// dispatched and only an operator's evidence (or a waive) resolves it.
pub const GUARD_DECL: &str = r#"{"guard":"unknown_forward_step"}"#;
/// Reason of a guard row an operator settled as applied: the effect happened and the definition declared no undo for it.
pub const SETTLED_APPLIED_NO_UNDO: &str = "settled_applied_no_undo";

/// The table and its indexes, as `;`-separated statements that each start with `CREATE`. The caller adds this only for a
/// deployment that declares compensation, so every other deployment keeps exactly its previous schema.
pub fn ddl(schema: &str) -> Result<String, Error> {
    JobStore::new(schema)?;
    Ok(format!(
        "CREATE TABLE {schema}.{TABLE} (\
           run_id uuid NOT NULL REFERENCES {schema}.{wf}(run_id) ON DELETE CASCADE, \
           step text NOT NULL, ord integer NOT NULL CHECK(ord>=0), decl jsonb NOT NULL, \
           state text NOT NULL CHECK(state IN ({STATES})), \
           job_id uuid, step_job_id uuid, own_output jsonb, error text, hold text, \
           resolved_by text, resolved_at timestamptz, resolution text, due_at timestamptz, \
           updated_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(run_id,step)); \
         CREATE UNIQUE INDEX aip_workflow_compensations_one_running ON {schema}.{TABLE}(run_id) WHERE state='DISPATCHED'; \
         CREATE INDEX aip_workflow_compensations_due ON {schema}.{TABLE}(due_at,run_id) WHERE due_at IS NOT NULL AND state IN ('PENDING','DISPATCHED'); \
         CREATE INDEX aip_workflow_compensations_job ON {schema}.{TABLE}(job_id) WHERE job_id IS NOT NULL",
        wf = crate::workflow::WORKFLOWS_TABLE
    ))
}

// ---------------------------------------------------------------------------------------------------------------------
// Facts shape
// ---------------------------------------------------------------------------------------------------------------------

/// One step's declared undo: the operation to run and where each of its inputs comes from. Job operations only; a future
/// native step kind would be a new, closed shape that this reader refuses until it knows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Compensate {
    pub operation: String,
    pub with: Vec<(String, Source)>,
}

impl Compensate {
    /// Reads `{"operation": <name>, "with": {<field>: <source>}}`. Both keys are required (an operation without inputs has an
    /// empty `with`, so the shape has one reading) and no other key is allowed. A loop variable is not a source here: a
    /// compensation is not inside a fan-out.
    pub fn from_fact(fact: &Value) -> Option<Self> {
        let object = fact.as_object().filter(|object| object.len() == 2)?;
        let operation = object.get("operation")?.as_str().filter(|name| !name.is_empty())?.to_string();
        let mut with = vec![];
        for (field, source) in object.get("with")?.as_object()? {
            match crate::workflow::source(source)? {
                // A compensation reads input, literals and step outputs only; `step.failures` (BIZ-02) is not a compensation input.
                Source::Var(_) | Source::Failures(_) => return None,
                source => with.push((field.clone(), source)),
            }
        }
        Some(Self { operation, with })
    }

    /// The canonical facts form; [`Compensate::from_fact`] reads back exactly this.
    pub fn to_fact(&self) -> Value {
        let mut with = Map::new();
        for (field, source) in &self.with {
            let fact = match source {
                Source::Literal(value) => json!({"literal": value}),
                Source::Input(field) => json!({"path": ["input", field]}),
                Source::Var(var) => json!({"path": [var]}),
                Source::Step { step, field } => json!({"path": [step, field]}),
                Source::Failures(step) => json!({"path": [step, "failures"], "failures": true}),
            };
            with.insert(field.clone(), fact);
        }
        json!({"operation": self.operation, "with": with})
    }

    /// Names of the steps whose output this compensation reads.
    pub fn step_reads(&self) -> impl Iterator<Item = &str> {
        self.with.iter().filter_map(|(_, source)| match source {
            Source::Step { step, .. } | Source::Failures(step) => Some(step.as_str()),
            _ => None,
        })
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Pure decisions
// ---------------------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompState {
    /// Accepted with the run; nothing is decided until the run ends.
    Armed,
    Pending,
    Dispatched,
    Succeeded,
    Failed,
    /// The compensating job's own outcome is unknown.
    Unknown,
    /// The forward step's outcome is unknown, so it is neither undone nor skipped until an operator settles it.
    StepUnknown,
    Skipped,
    Waived,
}

impl CompState {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "ARMED" => Self::Armed,
            "PENDING" => Self::Pending,
            "DISPATCHED" => Self::Dispatched,
            "SUCCEEDED" => Self::Succeeded,
            "FAILED" => Self::Failed,
            "UNKNOWN" => Self::Unknown,
            "STEP_UNKNOWN" => Self::StepUnknown,
            "SKIPPED" => Self::Skipped,
            "WAIVED" => Self::Waived,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Armed => "ARMED",
            Self::Pending => "PENDING",
            Self::Dispatched => "DISPATCHED",
            Self::Succeeded => "SUCCEEDED",
            Self::Failed => "FAILED",
            Self::Unknown => "UNKNOWN",
            Self::StepUnknown => "STEP_UNKNOWN",
            Self::Skipped => "SKIPPED",
            Self::Waived => "WAIVED",
        }
    }
    /// Nothing is left to do for this row.
    pub fn done(self) -> bool {
        matches!(self, Self::Succeeded | Self::Skipped | Self::Waived)
    }
}

/// One stored row, with the compensating child's current state folded in.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub step: String,
    pub ord: i32,
    /// `None` when the stored declaration is no longer a shape this build reads: the row can never run.
    pub decl: Option<Compensate>,
    pub state: CompState,
    pub job_id: Option<String>,
    pub step_job_id: Option<String>,
    pub own_output: Option<Value>,
    pub error: Option<String>,
    pub hold: Option<String>,
    pub child_state: Option<String>,
    pub child_error: Option<String>,
    /// A guard row (see [`GUARD_DECL`]): it has no declaration because its step declared no undo.
    pub guard: bool,
}

/// What the end of the run decides for one armed step.
#[derive(Clone, Debug, PartialEq)]
pub enum Disposition {
    Pending,
    /// The forward step's effect is uncertain; `step_job` is the forward child (evidence for the operator).
    StepUnknown {
        step_job: Option<String>,
    },
    Skipped(&'static str),
}

/// Per armed step: undo it (it succeeded), stop at it (its outcome is unknown) or skip it (nothing to undo), in declaration
/// order. `unsettled` holds forward child ids that still carry an unresolved effect: a finished step among them is treated as
/// unknown rather than undone or skipped on a guess.
///
/// A failed step is not undone: the saga treats a step as one local unit whose failure leaves nothing to undo. That holds for
/// a step with one effect. A job with several effects that applied some and then failed is NOT compensated for the applied ones
/// (recorded product gap; see the design's section 14). Only a step whose outcome is unknown (an unresolved effect) stops the walk.
pub fn verdicts(armed: &[String], insts: &[Inst], unsettled: &BTreeSet<String>) -> Vec<(String, Disposition)> {
    armed
        .iter()
        .map(|step| {
            let inst = insts.iter().filter(|inst| inst.step == *step).min_by_key(|inst| inst.idx);
            let disposition = match inst {
                None => Disposition::Skipped("not_reached"),
                Some(inst) => match inst.state {
                    State::Succeeded | State::Failed | State::Cancelled if inst.job_id.as_ref().is_some_and(|job| unsettled.contains(job)) => {
                        Disposition::StepUnknown { step_job: inst.job_id.clone() }
                    }
                    State::Succeeded => Disposition::Pending,
                    State::Unknown => Disposition::StepUnknown { step_job: inst.job_id.clone() },
                    State::Skipped if inst.error.as_deref() == Some(BYPASS_MARKER) => Disposition::Skipped("when_false"),
                    State::Failed => Disposition::Skipped("step_failed"),
                    State::Cancelled => Disposition::Skipped("step_cancelled"),
                    State::Skipped | State::Pending | State::Waiting | State::Dispatched => Disposition::Skipped("not_reached"),
                },
            };
            (step.clone(), disposition)
        })
        .collect()
}

/// Forward instances of steps that declared no compensation (or instances of an `each` step) whose outcome is unknown: the
/// `(row step name, forward job)` of each. The row name is the step, or `step#idx` for an `each` instance. An instance is unknown
/// when its state is `UNKNOWN`, or when it finished and still carries an unresolved effect (`unsettled`, decided without the
/// job's result window). Sorted by row name, so replays agree.
pub fn unknown_unarmed(armed: &[String], insts: &[Inst], unsettled: &BTreeSet<String>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = insts
        .iter()
        .filter(|inst| !armed.contains(&inst.step))
        .filter_map(|inst| {
            let job = inst.job_id.as_ref()?;
            let unknown = inst.state == State::Unknown
                || (matches!(inst.state, State::Succeeded | State::Failed | State::Cancelled) && unsettled.contains(job));
            let name = if inst.fan_n.is_some() { format!("{}#{}", inst.step, inst.idx) } else { inst.step.clone() };
            unknown.then(|| (name, job.clone()))
        })
        .collect();
    out.sort();
    out
}

/// Why the walk stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Halt {
    /// A forward step's outcome is unknown.
    StepUnknown,
    /// A compensating job's own outcome is unknown.
    CompensationUnknown,
    /// A compensating job (or its dispatch) failed.
    Failed,
    /// The owner's principal is no longer valid; carries the hold code.
    Held(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompPlan {
    /// Every row is terminal.
    Done,
    /// The head is running (or the run has not begun): look again soon.
    Wait,
    /// Nothing behind `step` moves until an operator resolves it.
    Halted { step: String, halt: Halt },
    /// Start this step's compensating job now.
    Dispatch(String),
}

/// The head is the first row, in reverse declaration order, that is not finished. Nothing behind a halted head runs, so
/// nothing is undone "past" an uncertain or failed step.
pub fn compensation_plan(rows: &[Row]) -> CompPlan {
    let mut ordered: Vec<&Row> = rows.iter().collect();
    ordered.sort_by_key(|row| std::cmp::Reverse(row.ord));
    let Some(head) = ordered.into_iter().find(|row| !row.state.done()) else { return CompPlan::Done };
    let step = head.step.clone();
    match head.state {
        CompState::Armed | CompState::Dispatched => CompPlan::Wait,
        CompState::Failed => CompPlan::Halted { step, halt: Halt::Failed },
        CompState::Unknown => CompPlan::Halted { step, halt: Halt::CompensationUnknown },
        CompState::StepUnknown => CompPlan::Halted { step, halt: Halt::StepUnknown },
        CompState::Pending => match &head.hold {
            Some(hold) => CompPlan::Halted { step, halt: Halt::Held(hold.clone()) },
            None => CompPlan::Dispatch(step),
        },
        CompState::Succeeded | CompState::Skipped | CompState::Waived => CompPlan::Done,
    }
}

/// A compensating child's end state as seen by the run. `None` while the child is still running.
pub fn settle_comp_child(child_state: Option<&str>, child_error: Option<&str>, unsettled_effect: bool) -> Option<(CompState, Option<String>)> {
    match child_state {
        // The child row is gone: nothing can be learned about its outcome, so the operator decides.
        None => Some((CompState::Failed, Some("WIRE.RESULT_EXPIRED".into()))),
        Some("QUEUED" | "RUNNING" | "CANCEL_REQUESTED") => None,
        // A finished child whose effect journal is still unresolved is not a finished undo.
        Some("SUCCEEDED" | "FAILED" | "CANCELLED") if unsettled_effect => Some((CompState::Unknown, Some("WIRE.EFFECT_UNKNOWN".into()))),
        Some("SUCCEEDED") => Some((CompState::Succeeded, None)),
        Some("CANCELLED") => Some((CompState::Failed, Some("cancelled".into()))),
        Some(_) => Some((CompState::Failed, Some(child_error.unwrap_or("WIRE.JOB_FAILED").to_string()))),
    }
}

/// Evaluates one source over the run's stored input and step instances. Mirrors the forward evaluator of the planner (a
/// differential test keeps them equal) but needs no `Spec`: a step is a fan-out step exactly when its first instance carries
/// the expanded list length.
pub fn eval(source: &Source, input: &Value, insts: &[Inst]) -> Result<Value, &'static str> {
    match source {
        Source::Literal(value) => Ok(value.clone()),
        Source::Input(field) => input.get(field).cloned().ok_or("WIRE.BAD_VALUE"),
        Source::Var(_) | Source::Failures(_) => Err("WIRE.BAD_VALUE"),
        Source::Step { step, field } => {
            let mut found: Vec<&Inst> = insts.iter().filter(|inst| inst.step == *step).collect();
            found.sort_by_key(|inst| inst.idx);
            if found.first().is_some_and(|inst| inst.fan_n.is_some()) {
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

/// The compensating job's input. `own` overlays the output of the step whose compensation this is, for a step that an
/// operator resolved after its outcome was unknown (its step row was never rewritten, so the output lives in the
/// compensation row).
pub fn child_input(decl: &Compensate, input: &Value, insts: &[Inst], own: Option<(&str, &Value)>) -> Result<Value, &'static str> {
    let overlaid: Vec<Inst>;
    let insts = match own {
        Some((step, output)) => {
            overlaid = insts
                .iter()
                .map(|inst| {
                    if inst.step == step && inst.idx == 0 {
                        Inst { state: State::Succeeded, output: Some(output.clone()), ..inst.clone() }
                    } else {
                        inst.clone()
                    }
                })
                .collect();
            &overlaid[..]
        }
        None => insts,
    };
    let mut out = Map::new();
    for (field, source) in &decl.with {
        out.insert(field.clone(), eval(source, input, insts)?);
    }
    Ok(Value::Object(out))
}

/// The public `compensation` section of a run's status: codes and ids only, never payloads.
pub fn status_section(rows: &[Row]) -> Value {
    let mut ordered: Vec<&Row> = rows.iter().collect();
    ordered.sort_by_key(|row| std::cmp::Reverse(row.ord));
    let steps: Vec<Value> = ordered
        .iter()
        .map(|row| {
            let mut step = json!({"step": row.step, "state": public_state(row.state), "job": row.job_id});
            match row.state {
                CompState::Failed => step["error"] = json!(row.error),
                CompState::StepUnknown => step["unknown"] = json!("step"),
                CompState::Unknown => step["unknown"] = json!("compensation"),
                CompState::Skipped => step["reason"] = json!(row.error),
                _ => {}
            }
            step
        })
        .collect();
    let mut section = json!({"steps": steps});
    match compensation_plan(rows) {
        CompPlan::Done => section["state"] = json!("COMPLETED"),
        CompPlan::Wait | CompPlan::Dispatch(_) => section["state"] = json!("RUNNING"),
        CompPlan::Halted { halt, .. } => {
            let (reason, code) = match halt {
                Halt::StepUnknown | Halt::CompensationUnknown => ("UNKNOWN", "WIRE.EFFECT_UNKNOWN".to_string()),
                Halt::Failed => ("FAILED", "WIRE.COMPENSATION_FAILED".to_string()),
                Halt::Held(code) => ("HELD", code),
            };
            section["state"] = json!("HALTED");
            section["reason"] = json!(reason);
            section["code"] = json!(code);
        }
    }
    section
}

fn public_state(state: CompState) -> &'static str {
    match state {
        CompState::Armed | CompState::Pending => "PENDING",
        CompState::Dispatched => "RUNNING",
        CompState::Succeeded => "SUCCEEDED",
        CompState::Failed => "FAILED",
        CompState::Unknown | CompState::StepUnknown => "UNKNOWN",
        CompState::Skipped => "SKIPPED",
        CompState::Waived => "WAIVED",
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------------------------------------------------

/// A run that has compensation work due, locked for this transaction (its `aip_workflows` row). Other sweepers skip it.
#[derive(Clone, Debug)]
pub struct DueComp {
    pub run_id: String,
    pub operation: String,
    pub owner: String,
    pub actor: i64,
    pub grant: Value,
    pub input: Value,
    pub trace_id: Option<String>,
    /// The parent's stored grant and input are still retained (not wiped by payload expiry).
    pub payload_live: bool,
}

/// What `begin` did with the armed rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Begun {
    pub pending: usize,
    pub step_unknown: usize,
    pub skipped: usize,
}

/// How an operator settled a step whose outcome was unknown.
#[derive(Clone, Debug, PartialEq)]
pub enum StepResolution {
    /// The effect was not applied: nothing to undo.
    NotApplied,
    /// The effect was applied: undo it. `own_output` is the forward child's output when it finished after a retry.
    Applied { own_output: Option<Value> },
}

pub struct Store {
    schema: String,
}

fn parse_id(id: &str) -> Result<Uuid, Error> {
    Uuid::parse_str(id).map_err(|_| Error::InvalidRun)
}

impl Store {
    pub fn new(schema: impl Into<String>) -> Result<Self, Error> {
        let schema = schema.into();
        JobStore::new(schema.clone())?;
        Ok(Self { schema })
    }

    fn table(&self) -> String {
        format!("{}.{TABLE}", self.schema)
    }

    fn jobs(&self) -> String {
        format!("{}.aip_jobs", self.schema)
    }

    /// Whether this deployment has the table at all (only deployments that declare compensation do).
    pub async fn table_exists(&self, client: &impl GenericClient) -> Result<bool, Error> {
        let name = self.table();
        Ok(client.query_one("SELECT to_regclass($1) IS NOT NULL", &[&name]).await?.try_get(0)?)
    }

    /// Accept time: one `ARMED` row per step that declares a compensation, with the declaration frozen. Idempotent.
    pub async fn arm(&self, client: &impl GenericClient, run_id: &str, spec: &Spec) -> Result<u64, Error> {
        let id = parse_id(run_id)?;
        let table = self.table();
        let mut inserted = 0;
        for (ord, step) in spec.steps.iter().enumerate() {
            let Some(compensate) = &step.compensate else { continue };
            let ord = i32::try_from(ord).map_err(|_| Error::InvalidRun)?;
            inserted += client
                .execute(
                    &format!("INSERT INTO {table}(run_id,step,ord,decl,state) VALUES($1,$2,$3,$4,'ARMED') ON CONFLICT DO NOTHING"),
                    &[&id, &step.name, &ord, &compensate.to_fact()],
                )
                .await?;
        }
        Ok(inserted)
    }

    /// The run succeeded: nothing to undo, no residue.
    pub async fn disarm(&self, client: &impl GenericClient, run_id: &str) -> Result<u64, Error> {
        let id = parse_id(run_id)?;
        Ok(client.execute(&format!("DELETE FROM {} WHERE run_id=$1 AND state='ARMED'", self.table()), &[&id]).await?)
    }

    /// Steps of this run that still wait for the end-of-run decision, in declaration order.
    pub async fn armed_steps(&self, client: &impl GenericClient, run_id: &str) -> Result<Vec<String>, Error> {
        let id = parse_id(run_id)?;
        let rows = client.query(&format!("SELECT step FROM {} WHERE run_id=$1 AND state='ARMED' ORDER BY ord", self.table()), &[&id]).await?;
        rows.iter().map(|row| Ok(row.try_get(0)?)).collect()
    }

    /// The run ended without success: decide every armed row from the final step instances. Call with the workflow row
    /// locked, in the transaction that finished the run. While any row still has work the parent keeps its payload:
    /// `result_expires_at` is cleared, and [`Store::finalize`] restores it when the undo is over.
    pub async fn begin(&self, client: &impl GenericClient, run_id: &str, insts: &[Inst], unsettled: &BTreeSet<String>) -> Result<Begun, Error> {
        let id = parse_id(run_id)?;
        let armed = self.armed_steps(client, run_id).await?;
        let table = self.table();
        let mut begun = Begun::default();
        for (step, disposition) in verdicts(&armed, insts, unsettled) {
            let (state, error, step_job): (&str, Option<&str>, Option<Uuid>) = match &disposition {
                Disposition::Pending => {
                    begun.pending += 1;
                    ("PENDING", None, None)
                }
                Disposition::StepUnknown { step_job } => {
                    begun.step_unknown += 1;
                    ("STEP_UNKNOWN", None, step_job.as_deref().map(parse_id).transpose()?)
                }
                Disposition::Skipped(reason) => {
                    begun.skipped += 1;
                    ("SKIPPED", Some(*reason), None)
                }
            };
            client
                .execute(
                    &format!(
                        "UPDATE {table} SET state=$3,error=$4,step_job_id=$5,due_at=CASE WHEN $3='PENDING' THEN clock_timestamp() END,updated_at=clock_timestamp() \
                         WHERE run_id=$1 AND step=$2 AND state='ARMED'"
                    ),
                    &[&id, &step, &state, &error, &step_job],
                )
                .await?;
        }
        // A forward step with no undo of its own whose outcome is unknown halts the walk before anything further is dispatched: a guard
        // row sorts ahead of every declared row and only operator evidence (or a waive) resolves it.
        for (name, job) in unknown_unarmed(&armed, insts, unsettled) {
            let job = parse_id(&job)?;
            begun.step_unknown += client
                .execute(
                    &format!(
                        "INSERT INTO {table}(run_id,step,ord,decl,state,step_job_id) \
                         SELECT $1::uuid,$2::text,COALESCE(MAX(ord),-1)+1,$3::jsonb,'STEP_UNKNOWN',$4::uuid FROM {table} WHERE run_id=$1 ON CONFLICT DO NOTHING"
                    ),
                    &[&id, &name, &serde_json::from_str::<Value>(GUARD_DECL).map_err(|_| Error::InvalidRun)?, &job],
                )
                .await? as usize;
        }
        if begun.pending + begun.step_unknown > 0 {
            client
                .execute(&format!("UPDATE {} SET result_expires_at=NULL WHERE id=$1 AND state IN ('FAILED','CANCELLED')", self.jobs()), &[&id])
                .await?;
        }
        Ok(begun)
    }

    /// Which of these jobs still carry an unresolved effect, decided for a compensation (no result-window exemption for an outcome of
    /// the unknown class: see [`crate::durable_lifecycle::PG_UNSETTLED_EFFECT_FOR_COMPENSATION`]). `owner` narrows to one principal's jobs.
    pub async fn unsettled_jobs(&self, client: &impl GenericClient, jobs: &[String], owner: Option<&str>) -> Result<BTreeSet<String>, Error> {
        if jobs.is_empty() {
            return Ok(BTreeSet::new());
        }
        let ids = jobs.iter().map(|job| parse_id(job)).collect::<Result<Vec<_>, _>>()?;
        let rows = client
            .query(
                &format!(
                    "SELECT DISTINCT e.run_id::text FROM {s}.aip_effects e JOIN {jobs} j ON j.id=e.run_id \
                     WHERE e.run_id=ANY($1) AND ($2::text IS NULL OR j.owner=$2) AND {}",
                    crate::durable_lifecycle::PG_UNSETTLED_EFFECT_FOR_COMPENSATION,
                    s = self.schema,
                    jobs = self.jobs()
                ),
                &[&ids, &owner],
            )
            .await?;
        rows.iter().map(|row| Ok(row.try_get(0)?)).collect()
    }

    /// Every row of one run with the compensating child's state, in execution order (reverse declaration).
    pub async fn rows(&self, client: &impl GenericClient, run_id: &str) -> Result<Vec<Row>, Error> {
        Ok(self.rows_for(client, &[run_id.to_string()]).await?.remove(run_id).unwrap_or_default())
    }

    /// The rows of several runs in one query, each in execution order. A run without rows is absent from the map.
    pub async fn rows_for(&self, client: &impl GenericClient, run_ids: &[String]) -> Result<std::collections::BTreeMap<String, Vec<Row>>, Error> {
        let ids = run_ids.iter().map(|id| parse_id(id)).collect::<Result<Vec<_>, _>>()?;
        let rows = client
            .query(
                &format!(
                    "SELECT c.run_id::text,c.step,c.ord,c.decl,c.state,c.job_id,c.step_job_id,c.own_output,c.error,c.hold,j.state,j.error \
                     FROM {table} c LEFT JOIN {jobs} j ON j.id=c.job_id WHERE c.run_id=ANY($1) ORDER BY c.run_id,c.ord DESC,c.step",
                    table = self.table(),
                    jobs = self.jobs()
                ),
                &[&ids],
            )
            .await?;
        let mut out: std::collections::BTreeMap<String, Vec<Row>> = Default::default();
        for row in rows {
            let state: String = row.try_get(4)?;
            let decl: Value = row.try_get(3)?;
            let run: String = row.try_get(0)?;
            out.entry(run).or_default().push(Row {
                step: row.try_get(1)?,
                ord: row.try_get(2)?,
                guard: decl.get("guard").is_some(),
                decl: Compensate::from_fact(&decl),
                state: CompState::parse(&state).ok_or_else(|| Error::Database("unknown compensation state".into()))?,
                job_id: row.try_get::<_, Option<Uuid>>(5)?.map(|id| id.to_string()),
                step_job_id: row.try_get::<_, Option<Uuid>>(6)?.map(|id| id.to_string()),
                own_output: row.try_get(7)?,
                error: row.try_get(8)?,
                hold: row.try_get(9)?,
                child_state: row.try_get(10)?,
                child_error: row.try_get(11)?,
            });
        }
        Ok(out)
    }

    /// The next run with compensation work due, locked on its workflow row. Other sweepers and operator commands wait or skip.
    pub async fn lock_due_run(&self, client: &impl GenericClient) -> Result<Option<DueComp>, Error> {
        let row = client
            .query_opt(
                &format!(
                    "SELECT w.run_id,w.operation,j.owner,j.actor_id,j.grant_data,j.input,j.trace_id, \
                       jsonb_typeof(j.grant_data)='object' AND j.grant_data<>'{{}}'::jsonb \
                     FROM {table} c JOIN {s}.aip_workflows w ON w.run_id=c.run_id JOIN {jobs} j ON j.id=w.run_id \
                     WHERE c.state IN ('PENDING','DISPATCHED') AND c.due_at<=clock_timestamp() AND w.state<>'ACTIVE' \
                     ORDER BY c.due_at,c.run_id FOR UPDATE OF w SKIP LOCKED LIMIT 1",
                    table = self.table(),
                    s = self.schema,
                    jobs = self.jobs()
                ),
                &[],
            )
            .await?;
        row.map(|row| {
            Ok(DueComp {
                run_id: row.try_get::<_, Uuid>(0)?.to_string(),
                operation: row.try_get(1)?,
                owner: row.try_get(2)?,
                actor: row.try_get(3)?,
                grant: row.try_get(4)?,
                input: row.try_get(5)?,
                trace_id: row.try_get(6)?,
                payload_live: row.try_get(7)?,
            })
        })
        .transpose()
    }

    /// Moves one row forward. Only from one of the given states, so a replayed or raced pass changes nothing.
    pub async fn mark(
        &self,
        client: &impl GenericClient,
        run_id: &str,
        step: &str,
        from: &[CompState],
        to: CompState,
        error: Option<&str>,
    ) -> Result<bool, Error> {
        let id = parse_id(run_id)?;
        let from: Vec<&str> = from.iter().map(|state| state.name()).collect();
        let changed = client
            .execute(
                &format!(
                    "UPDATE {} SET state=$4,error=CASE WHEN $4='SUCCEEDED' THEN NULL ELSE COALESCE($5,error) END,due_at=NULL,updated_at=clock_timestamp() \
                     WHERE run_id=$1 AND step=$2 AND state=ANY($3::text[])",
                    self.table()
                ),
                &[&id, &step, &from, &to.name(), &error],
            )
            .await?;
        Ok(changed == 1)
    }

    /// `PENDING` to `DISPATCHED` with the compensating child. The partial unique index rejects a second running row.
    pub async fn dispatched(&self, client: &impl GenericClient, run_id: &str, step: &str, job_id: &str) -> Result<bool, Error> {
        let id = parse_id(run_id)?;
        let job = parse_id(job_id)?;
        let changed = client
            .execute(
                &format!(
                    "UPDATE {} SET state='DISPATCHED',job_id=$3,hold=NULL,due_at=clock_timestamp()+($4::bigint*interval '1 millisecond'),updated_at=clock_timestamp() \
                     WHERE run_id=$1 AND step=$2 AND state='PENDING'",
                    self.table()
                ),
                &[&id, &step, &job, &COMP_POLL_MS],
            )
            .await?;
        Ok(changed == 1)
    }

    /// The head cannot be authorized: keep it `PENDING` and stop looking until an operator acts.
    pub async fn set_hold(&self, client: &impl GenericClient, run_id: &str, step: &str, code: &str) -> Result<(), Error> {
        let id = parse_id(run_id)?;
        client
            .execute(
                &format!(
                    "UPDATE {} SET hold=$3,due_at=NULL,updated_at=clock_timestamp() WHERE run_id=$1 AND step=$2 AND state='PENDING'",
                    self.table()
                ),
                &[&id, &step, &code],
            )
            .await?;
        Ok(())
    }

    /// The next look at this run, for every row that still has work.
    pub async fn defer_due(&self, client: &impl GenericClient, run_id: &str, ms: i64) -> Result<(), Error> {
        let id = parse_id(run_id)?;
        client
            .execute(
                &format!(
                    "UPDATE {} SET due_at=clock_timestamp()+($2::bigint*interval '1 millisecond') WHERE run_id=$1 AND state IN ('PENDING','DISPATCHED') AND hold IS NULL",
                    self.table()
                ),
                &[&id, &ms],
            )
            .await?;
        Ok(())
    }

    /// Nothing moves until an operator acts: no row of this run is due.
    pub async fn clear_due(&self, client: &impl GenericClient, run_id: &str) -> Result<(), Error> {
        let id = parse_id(run_id)?;
        client.execute(&format!("UPDATE {} SET due_at=NULL WHERE run_id=$1 AND due_at IS NOT NULL", self.table()), &[&id]).await?;
        Ok(())
    }

    /// Look at this run now (new work, an operator command).
    pub async fn wake(&self, client: &impl GenericClient, run_id: &str) -> Result<(), Error> {
        self.defer_due(client, run_id, 0).await
    }

    /// The undo is over: give the parent back its normal result window. Only when no row has work left.
    pub async fn finalize(&self, client: &impl GenericClient, run_id: &str) -> Result<bool, Error> {
        let id = parse_id(run_id)?;
        let changed = client
            .execute(
                &format!(
                    "UPDATE {jobs} SET result_expires_at=clock_timestamp()+(result_ttl_ms::text||' milliseconds')::interval \
                     WHERE id=$1 AND result_expires_at IS NULL AND state IN ('FAILED','CANCELLED') \
                       AND NOT EXISTS (SELECT 1 FROM {table} WHERE run_id=$1 AND state NOT IN ('SKIPPED','SUCCEEDED','WAIVED'))",
                    jobs = self.jobs(),
                    table = self.table()
                ),
                &[&id],
            )
            .await?;
        Ok(changed == 1)
    }

    /// The owner's principal works again (or an operator re-checked it): clear the hold so the head is tried once more.
    pub async fn release_hold(&self, client: &impl GenericClient, run_id: &str) -> Result<bool, Error> {
        let id = parse_id(run_id)?;
        let changed = client
            .execute(
                &format!(
                    "UPDATE {} SET hold=NULL,due_at=clock_timestamp(),updated_at=clock_timestamp() WHERE run_id=$1 AND state='PENDING' AND hold IS NOT NULL",
                    self.table()
                ),
                &[&id],
            )
            .await?;
        Ok(changed > 0)
    }

    /// An operator recorded that the undo was handled by hand. Refused for a running row and for a finished one.
    ///
    /// Refused while the row's compensating child or forward child is still queued or running (for example a plain `jobs retry` put
    /// it back in flight): waiving then would record "handled by hand" for a job that is about to act.
    pub async fn waive(&self, client: &impl GenericClient, run_id: &str, step: &str, operator: &str, reason: &str) -> Result<bool, Error> {
        let id = parse_id(run_id)?;
        let changed = client
            .execute(
                &format!(
                    "UPDATE {table} c SET state='WAIVED',resolved_by=$3,resolved_at=clock_timestamp(),resolution=$4,due_at=NULL,hold=NULL,updated_at=clock_timestamp() \
                     WHERE c.run_id=$1 AND c.step=$2 AND (c.state IN ('FAILED','UNKNOWN','STEP_UNKNOWN') OR (c.state='PENDING' AND c.hold IS NOT NULL)) \
                       AND NOT EXISTS (SELECT 1 FROM {jobs} j WHERE j.id IN (c.job_id,c.step_job_id) AND j.state IN ({IN_FLIGHT}))",
                    table = self.table(),
                    jobs = self.jobs()
                ),
                &[&id, &step, &operator, &reason],
            )
            .await?;
        if changed == 1 {
            self.wake(client, run_id).await?;
            // Waiving the last open row leaves nothing due, so no sweep would ever look at the run again: give the parent its
            // normal result window back here (a no-op while any row still has work).
            self.finalize(client, run_id).await?;
        }
        Ok(changed == 1)
    }

    /// An operator settled a forward step whose outcome was unknown (the evidence is the operator command's business).
    pub async fn resolve_step_unknown(
        &self,
        client: &impl GenericClient,
        run_id: &str,
        step: &str,
        resolution: &StepResolution,
        operator: &str,
        note: &str,
    ) -> Result<bool, Error> {
        let id = parse_id(run_id)?;
        let (state, error, own_output) = match resolution {
            StepResolution::NotApplied => ("SKIPPED", Some("settled_not_applied"), None),
            StepResolution::Applied { own_output } => ("PENDING", None, own_output.as_ref()),
        };
        // A guard row has no undo to run: an applied effect that the definition declared no undo for is recorded and the walk goes on.
        let changed = client
            .execute(
                &format!(
                    "UPDATE {} SET state=CASE WHEN $3::text='PENDING' AND jsonb_exists(decl,'guard') THEN 'SKIPPED' ELSE $3::text END, \
                       error=CASE WHEN $3::text='PENDING' AND jsonb_exists(decl,'guard') THEN '{SETTLED_APPLIED_NO_UNDO}' ELSE $4::text END, \
                       own_output=CASE WHEN jsonb_exists(decl,'guard') THEN NULL ELSE $5::jsonb END,resolved_by=$6,resolved_at=clock_timestamp(),resolution=$7, \
                       due_at=CASE WHEN $3::text='PENDING' AND NOT jsonb_exists(decl,'guard') THEN clock_timestamp() END,updated_at=clock_timestamp() \
                     WHERE run_id=$1 AND step=$2 AND state='STEP_UNKNOWN'",
                    self.table()
                ),
                &[&id, &step, &state, &error, &own_output, &operator, &note],
            )
            .await?;
        if changed == 1 {
            self.wake(client, run_id).await?;
            // `NotApplied` on the last open row ends the undo without any due row: see `waive`.
            self.finalize(client, run_id).await?;
        }
        Ok(changed == 1)
    }

    /// Runs that still have undo work (a row that is neither finished nor waiting for the run to end), oldest activity first.
    /// For the operator listing; `limit` bounds the page. `halted` filters on the head row in SQL: `Some(true)` keeps the runs an
    /// operator must act on (head failed, unknown or held), `Some(false)` the ones the sweeper is on (head running or due).
    pub async fn open_runs(&self, client: &impl GenericClient, limit: i64, halted: Option<bool>) -> Result<Vec<String>, Error> {
        let rows = client
            .query(
                &format!(
                    "WITH head AS (SELECT DISTINCT ON (run_id) run_id,state,hold FROM {table} \
                                     WHERE state NOT IN ('SKIPPED','SUCCEEDED','WAIVED') ORDER BY run_id,ord DESC,step), \
                          activity AS (SELECT run_id,min(updated_at) AS since FROM {table} \
                                     WHERE state IN ('PENDING','DISPATCHED','FAILED','UNKNOWN','STEP_UNKNOWN') GROUP BY run_id) \
                     SELECT h.run_id::text FROM head h JOIN activity a USING (run_id) \
                     WHERE h.state<>'ARMED' AND ($2::bool IS NULL OR $2::bool=(h.state IN ('FAILED','UNKNOWN','STEP_UNKNOWN') OR (h.state='PENDING' AND h.hold IS NOT NULL))) \
                     ORDER BY a.since,h.run_id LIMIT $1",
                    table = self.table()
                ),
                &[&limit, &halted],
            )
            .await?;
        rows.iter().map(|row| Ok(row.try_get(0)?)).collect()
    }

    /// Keeps what an operator said on the row they acted on (who, when, and the reason with the action), so the reason of every
    /// `resume` action is on the record and not only that of a settled unknown step.
    pub async fn record_resolution(&self, client: &impl GenericClient, run_id: &str, step: &str, operator: &str, note: &str) -> Result<(), Error> {
        let id = parse_id(run_id)?;
        client
            .execute(
                &format!("UPDATE {} SET resolved_by=$3,resolved_at=clock_timestamp(),resolution=$4 WHERE run_id=$1 AND step=$2", self.table()),
                &[&id, &step, &operator, &note],
            )
            .await?;
        Ok(())
    }

    /// An operator asked to re-pin a failed compensating child to the current deployment (`resume --repin`): the row goes back to
    /// `PENDING` **with its job id**, which is what tells the sweeper to re-pin and redrive that same job instead of creating one.
    pub async fn request_repin(&self, client: &impl GenericClient, run_id: &str, step: &str, from: CompState) -> Result<bool, Error> {
        let id = parse_id(run_id)?;
        let changed = client
            .execute(
                &format!(
                    "UPDATE {} SET state='PENDING',error=NULL,hold=NULL,due_at=clock_timestamp(),updated_at=clock_timestamp() \
                     WHERE run_id=$1 AND step=$2 AND state=$3 AND job_id IS NOT NULL",
                    self.table()
                ),
                &[&id, &step, &from.name()],
            )
            .await?;
        Ok(changed == 1)
    }

    /// The operator facts of several runs in one query (see [`Store::run_info`]).
    pub async fn run_infos(&self, client: &impl GenericClient, run_ids: &[String]) -> Result<std::collections::BTreeMap<String, LockedRun>, Error> {
        let ids = run_ids.iter().map(|id| parse_id(id)).collect::<Result<Vec<_>, _>>()?;
        let rows = client
            .query(
                &format!(
                    "SELECT w.run_id::text,w.operation,w.state,j.owner,j.created_at::text, \
                       jsonb_typeof(j.grant_data)='object' AND j.grant_data<>'{{}}'::jsonb \
                     FROM {s}.aip_workflows w JOIN {jobs} j ON j.id=w.run_id WHERE w.run_id=ANY($1)",
                    s = self.schema,
                    jobs = self.jobs()
                ),
                &[&ids],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                Ok((
                    row.try_get(0)?,
                    LockedRun {
                        operation: row.try_get(1)?,
                        state: row.try_get(2)?,
                        owner: row.try_get(3)?,
                        created_at: row.try_get(4)?,
                        payload_live: row.try_get(5)?,
                    },
                ))
            })
            .collect()
    }

    /// Locks the run's workflow row (waits for a sweeper that holds it) and returns what an operator command needs to know about
    /// it: the workflow operation, its terminal state, the owner, when it was accepted, and whether its grant and input are
    /// still retained. `None` when the run is not a workflow.
    pub async fn lock_run(&self, client: &impl GenericClient, run_id: &str) -> Result<Option<LockedRun>, Error> {
        self.run_row(client, run_id, " FOR UPDATE OF w").await
    }

    /// The same facts without the lock, for the read-only operator commands.
    pub async fn run_info(&self, client: &impl GenericClient, run_id: &str) -> Result<Option<LockedRun>, Error> {
        self.run_row(client, run_id, "").await
    }

    async fn run_row(&self, client: &impl GenericClient, run_id: &str, lock: &str) -> Result<Option<LockedRun>, Error> {
        let id = parse_id(run_id)?;
        let row = client
            .query_opt(
                &format!(
                    "SELECT w.operation,w.state,j.owner,j.created_at::text, \
                       jsonb_typeof(j.grant_data)='object' AND j.grant_data<>'{{}}'::jsonb \
                     FROM {s}.aip_workflows w JOIN {jobs} j ON j.id=w.run_id WHERE w.run_id=$1{lock}",
                    s = self.schema,
                    jobs = self.jobs()
                ),
                &[&id],
            )
            .await?;
        row.map(|row| {
            Ok(LockedRun {
                operation: row.try_get(0)?,
                state: row.try_get(1)?,
                owner: row.try_get(2)?,
                created_at: row.try_get(3)?,
                payload_live: row.try_get(4)?,
            })
        })
        .transpose()
    }

    /// A head row that failed before its job existed (the operation was gone, the payload window had ended) goes back to
    /// `PENDING` so the sweeper dispatches it. Refused for a row that already has a child job: that child is redriven, never
    /// replaced, so one step never has two compensating jobs.
    pub async fn retry_dispatch(&self, client: &impl GenericClient, run_id: &str, step: &str) -> Result<bool, Error> {
        let id = parse_id(run_id)?;
        let changed = client
            .execute(
                &format!(
                    "UPDATE {} SET state='PENDING',error=NULL,hold=NULL,due_at=clock_timestamp(),updated_at=clock_timestamp() \
                     WHERE run_id=$1 AND step=$2 AND state='FAILED' AND job_id IS NULL",
                    self.table()
                ),
                &[&id, &step],
            )
            .await?;
        Ok(changed == 1)
    }
}

/// The workflow row an operator command holds while it acts on one run's compensation.
#[derive(Clone, Debug)]
pub struct LockedRun {
    pub operation: String,
    /// The workflow's terminal state (`ACTIVE` while it still runs).
    pub state: String,
    pub owner: String,
    pub created_at: String,
    pub payload_live: bool,
}

impl Store {
    /// The `compensation` section of one run's status, for its owner only; `None` when the run has no compensation rows.
    pub async fn status(&self, client: &impl GenericClient, run_id: &str, owner: &str) -> Result<Option<Value>, Error> {
        let id = parse_id(run_id)?;
        let allowed = client
            .query_opt(
                &format!(
                    "SELECT 1 FROM {s}.aip_workflows w JOIN {jobs} j ON j.id=w.run_id WHERE w.run_id=$1 AND j.owner=$2 AND w.state<>'ACTIVE'",
                    s = self.schema,
                    jobs = self.jobs()
                ),
                &[&id, &owner],
            )
            .await?;
        if allowed.is_none() {
            return Ok(None);
        }
        let rows = self.rows(client, run_id).await?;
        // A run that never ended without success has only `ARMED` rows: there is nothing to report yet.
        if rows.is_empty() || rows.iter().all(|row| row.state == CompState::Armed) {
            return Ok(None);
        }
        Ok(Some(status_section(&rows)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inst(step: &str, idx: i32, fan_n: Option<i32>, state: State, output: Option<Value>) -> Inst {
        Inst { step: step.into(), idx, fan_n, state, job_id: Some(format!("job-{step}-{idx}")), output, error: None, wait_expired: false }
    }

    fn row(step: &str, ord: i32, state: CompState) -> Row {
        Row {
            step: step.into(),
            ord,
            decl: Some(Compensate { operation: format!("undo_{step}"), with: vec![] }),
            state,
            job_id: None,
            step_job_id: None,
            own_output: None,
            error: None,
            hold: None,
            child_state: None,
            child_error: None,
            guard: false,
        }
    }

    fn names(steps: &[&str]) -> Vec<String> {
        steps.iter().map(|step| step.to_string()).collect()
    }

    #[test]
    fn every_forward_state_has_one_verdict() {
        let mut skipped_by_when = inst("bypassed", 0, None, State::Skipped, None);
        skipped_by_when.error = Some(BYPASS_MARKER.into());
        let insts = vec![
            inst("done", 0, None, State::Succeeded, Some(json!({}))),
            inst("uncertain", 0, None, State::Unknown, None),
            skipped_by_when,
            inst("failed", 0, None, State::Failed, None),
            inst("cancelled", 0, None, State::Cancelled, None),
            inst("skipped", 0, None, State::Skipped, None),
            inst("pending", 0, None, State::Pending, None),
            inst("waiting", 0, None, State::Waiting, None),
            inst("dispatched", 0, None, State::Dispatched, None),
            inst("unsettled", 0, None, State::Succeeded, Some(json!({}))),
        ];
        let armed =
            names(&["done", "uncertain", "bypassed", "failed", "cancelled", "skipped", "pending", "waiting", "dispatched", "unsettled", "absent"]);
        let unsettled = BTreeSet::from(["job-unsettled-0".to_string()]);
        let got = verdicts(&armed, &insts, &unsettled);
        assert_eq!(
            got.iter().map(|(_, verdict)| verdict.clone()).collect::<Vec<_>>(),
            vec![
                Disposition::Pending,
                Disposition::StepUnknown { step_job: Some("job-uncertain-0".into()) },
                Disposition::Skipped("when_false"),
                Disposition::Skipped("step_failed"),
                Disposition::Skipped("step_cancelled"),
                Disposition::Skipped("not_reached"),
                Disposition::Skipped("not_reached"),
                Disposition::Skipped("not_reached"),
                Disposition::Skipped("not_reached"),
                Disposition::StepUnknown { step_job: Some("job-unsettled-0".into()) },
                Disposition::Skipped("not_reached"),
            ]
        );
        assert_eq!(got.iter().map(|(step, _)| step.as_str()).collect::<Vec<_>>(), armed.iter().map(String::as_str).collect::<Vec<_>>());
    }

    #[test]
    fn a_finished_step_with_an_unresolved_effect_is_unknown_in_every_terminal_state() {
        let insts = vec![
            inst("ok", 0, None, State::Succeeded, Some(json!({}))),
            inst("bad", 0, None, State::Failed, None),
            inst("stopped", 0, None, State::Cancelled, None),
        ];
        let armed = names(&["ok", "bad", "stopped"]);
        let unsettled = BTreeSet::from(["job-ok-0".to_string(), "job-bad-0".to_string(), "job-stopped-0".to_string()]);
        let got: Vec<_> = verdicts(&armed, &insts, &unsettled).into_iter().map(|(_, verdict)| verdict).collect();
        assert_eq!(
            got,
            vec![
                Disposition::StepUnknown { step_job: Some("job-ok-0".into()) },
                Disposition::StepUnknown { step_job: Some("job-bad-0".into()) },
                Disposition::StepUnknown { step_job: Some("job-stopped-0".into()) },
            ],
            "a failed or cancelled step with an effect nobody observed is not a step that never ran"
        );
        assert_eq!(
            verdicts(&armed, &insts, &BTreeSet::new()).into_iter().map(|(_, verdict)| verdict).collect::<Vec<_>>(),
            vec![Disposition::Pending, Disposition::Skipped("step_failed"), Disposition::Skipped("step_cancelled")]
        );
    }

    #[test]
    fn a_step_without_an_undo_is_a_guard_when_its_outcome_is_unknown_and_an_each_instance_is_named_by_its_index() {
        let mut fan = inst("fan", 2, Some(3), State::Succeeded, Some(json!({})));
        fan.job_id = Some("job-fan-2".into());
        let insts = vec![
            inst("declared", 0, None, State::Unknown, None),
            inst("plain_unknown", 0, None, State::Unknown, None),
            inst("plain_ok", 0, None, State::Succeeded, Some(json!({}))),
            inst("plain_unsettled", 0, None, State::Failed, None),
            inst("plain_skipped", 0, None, State::Skipped, None),
            fan,
        ];
        let armed = names(&["declared"]);
        let unsettled = BTreeSet::from(["job-plain_unsettled-0".to_string(), "job-fan-2".to_string()]);
        assert_eq!(
            unknown_unarmed(&armed, &insts, &unsettled),
            [
                ("fan#2".to_string(), "job-fan-2".to_string()),
                ("plain_unknown".to_string(), "job-plain_unknown-0".to_string()),
                ("plain_unsettled".to_string(), "job-plain_unsettled-0".to_string())
            ],
            "sorted, armed steps are decided by their own row, a skipped or settled step is not unknown"
        );
        assert!(unknown_unarmed(&armed, &insts[..1], &BTreeSet::new()).is_empty());
    }

    #[test]
    fn the_head_is_the_first_unfinished_row_in_reverse_declaration_order() {
        // Rows are given out of order on purpose: the plan sorts by declaration index, not by position or name.
        let rows = vec![row("a", 0, CompState::Pending), row("c", 2, CompState::Pending), row("b", 1, CompState::Pending)];
        assert_eq!(compensation_plan(&rows), CompPlan::Dispatch("c".into()));
        let rows = vec![row("a", 0, CompState::Pending), row("c", 2, CompState::Succeeded), row("b", 1, CompState::Pending)];
        assert_eq!(compensation_plan(&rows), CompPlan::Dispatch("b".into()));
        let rows = vec![row("a", 0, CompState::Pending), row("c", 2, CompState::Skipped), row("b", 1, CompState::Waived)];
        assert_eq!(compensation_plan(&rows), CompPlan::Dispatch("a".into()));
        let rows = vec![row("a", 0, CompState::Succeeded), row("c", 2, CompState::Skipped), row("b", 1, CompState::Waived)];
        assert_eq!(compensation_plan(&rows), CompPlan::Done);
        assert_eq!(compensation_plan(&[]), CompPlan::Done);
    }

    #[test]
    fn a_running_head_waits_and_a_halted_head_stops_everything_behind_it() {
        let later = |state| vec![row("a", 0, CompState::Pending), row("b", 1, state)];
        assert_eq!(compensation_plan(&later(CompState::Dispatched)), CompPlan::Wait);
        assert_eq!(compensation_plan(&later(CompState::Armed)), CompPlan::Wait);
        for (state, halt) in
            [(CompState::Failed, Halt::Failed), (CompState::Unknown, Halt::CompensationUnknown), (CompState::StepUnknown, Halt::StepUnknown)]
        {
            assert_eq!(compensation_plan(&later(state)), CompPlan::Halted { step: "b".into(), halt }, "{state:?}");
        }
        let mut held = later(CompState::Pending);
        held[1].hold = Some(HOLD_UNAUTHENTICATED.into());
        assert_eq!(compensation_plan(&held), CompPlan::Halted { step: "b".into(), halt: Halt::Held(HOLD_UNAUTHENTICATED.into()) });
    }

    #[test]
    fn a_compensating_child_settles_from_its_job_state_and_effect_journal() {
        assert_eq!(settle_comp_child(Some("QUEUED"), None, false), None);
        assert_eq!(settle_comp_child(Some("RUNNING"), None, false), None);
        assert_eq!(settle_comp_child(Some("CANCEL_REQUESTED"), None, true), None, "still running: never decided on an open journal");
        assert_eq!(settle_comp_child(Some("SUCCEEDED"), None, false), Some((CompState::Succeeded, None)));
        assert_eq!(
            settle_comp_child(Some("FAILED"), Some("WIRE.RULE_REFUSED NAME"), false),
            Some((CompState::Failed, Some("WIRE.RULE_REFUSED NAME".into())))
        );
        assert_eq!(settle_comp_child(Some("FAILED"), None, false), Some((CompState::Failed, Some("WIRE.JOB_FAILED".into()))));
        assert_eq!(settle_comp_child(Some("CANCELLED"), None, false), Some((CompState::Failed, Some("cancelled".into()))));
        for state in ["SUCCEEDED", "FAILED", "CANCELLED"] {
            assert_eq!(settle_comp_child(Some(state), None, true), Some((CompState::Unknown, Some("WIRE.EFFECT_UNKNOWN".into()))), "{state}");
        }
        assert_eq!(settle_comp_child(None, None, false), Some((CompState::Failed, Some("WIRE.RESULT_EXPIRED".into()))));
    }

    #[test]
    fn the_facts_shape_round_trips_and_refuses_everything_else() {
        let fact = json!({"operation":"refundCard","with":{"chargeId":{"path":["charge","id"]},"orderId":{"path":["input","orderId"]},"note":{"literal":"undo"}}});
        let parsed = Compensate::from_fact(&fact).unwrap();
        assert_eq!(parsed.operation, "refundCard");
        assert_eq!(parsed.step_reads().collect::<Vec<_>>(), ["charge"]);
        assert_eq!(Compensate::from_fact(&parsed.to_fact()), Some(parsed.clone()));
        assert_eq!(parsed.to_fact(), fact, "the canonical form is the compiler's form");
        assert_eq!(Compensate::from_fact(&json!({"operation":"release","with":{}})).unwrap().with, vec![]);
        for bad in [
            json!(null),
            json!("release"),
            json!([]),
            json!({}),
            json!({"operation":"release"}),
            json!({"with":{}}),
            json!({"operation":"release","with":{},"extra":1}),
            json!({"operation":"","with":{}}),
            json!({"operation":7,"with":{}}),
            json!({"operation":"release","with":[]}),
            json!({"operation":"release","with":null}),
            json!({"operation":"release","with":{"a":"input.a"}}),
            json!({"operation":"release","with":{"a":{"path":["input"]}}}),
            json!({"operation":"release","with":{"a":{"path":["a","b","c"]}}}),
            json!({"operation":"release","with":{"a":{"path":["url"]}}}),
            // BIZ-02 `step.failures` is not a compensation input.
            json!({"operation":"release","with":{"a":{"path":["fan","failures"],"failures":true}}}),
        ] {
            assert_eq!(Compensate::from_fact(&bad), None, "{bad}");
        }
    }

    #[test]
    fn the_status_section_reports_codes_and_ids_only() {
        let mut done = row("charge", 2, CompState::Succeeded);
        done.job_id = Some("11111111-1111-1111-1111-111111111111".into());
        let mut stuck = row("reserve", 1, CompState::StepUnknown);
        stuck.step_job_id = Some("22222222-2222-2222-2222-222222222222".into());
        let mut skipped = row("audit", 0, CompState::Skipped);
        skipped.error = Some("when_false".into());
        let section = status_section(&[skipped.clone(), stuck.clone(), done.clone()]);
        assert_eq!(
            section,
            json!({"state":"HALTED","reason":"UNKNOWN","code":"WIRE.EFFECT_UNKNOWN","steps":[
                {"step":"charge","state":"SUCCEEDED","job":"11111111-1111-1111-1111-111111111111"},
                {"step":"reserve","state":"UNKNOWN","unknown":"step","job":null},
                {"step":"audit","state":"SKIPPED","reason":"when_false","job":null}]})
        );
        let mut failed = row("charge", 2, CompState::Failed);
        failed.error = Some("WIRE.JOB_FAILED".into());
        let section = status_section(&[failed]);
        assert_eq!(
            (section["state"].as_str(), section["reason"].as_str(), section["code"].as_str()),
            (Some("HALTED"), Some("FAILED"), Some("WIRE.COMPENSATION_FAILED"))
        );
        assert_eq!(section["steps"][0]["error"], "WIRE.JOB_FAILED");
        assert_eq!(status_section(&[row("a", 0, CompState::Unknown)])["steps"][0]["unknown"], "compensation");
        assert_eq!(status_section(&[row("a", 0, CompState::Dispatched)])["state"], "RUNNING");
        assert_eq!(status_section(&[row("a", 0, CompState::Dispatched)])["steps"][0]["state"], "RUNNING");
        assert_eq!(status_section(&[row("a", 0, CompState::Waived), row("b", 1, CompState::Succeeded)])["state"], "COMPLETED");
        let mut held = row("a", 0, CompState::Pending);
        held.hold = Some(HOLD_UNAUTHENTICATED.into());
        let section = status_section(&[held]);
        assert_eq!(
            (section["reason"].as_str(), section["code"].as_str(), section["steps"][0]["state"].as_str()),
            (Some("HELD"), Some("WIRE.UNAUTHENTICATED"), Some("PENDING"))
        );
    }

    /// The evaluator must equal the planner's own for every source kind it can reach. The planner is observed through the
    /// `with` of a probe step that follows every other step: its dispatch input is the planner's evaluation.
    #[test]
    fn the_evaluator_equals_the_planner_for_every_source_kind() {
        let sources = [
            ("literal", json!({"literal": 7})),
            ("input", json!({"path": ["input", "orderId"]})),
            ("missing_input", json!({"path": ["input", "nothing"]})),
            ("step", json!({"path": ["merge", "total"]})),
            ("missing_field", json!({"path": ["merge", "nothing"]})),
            ("fan_values", json!({"path": ["fetch", "length"]})),
            ("fan_missing_field", json!({"path": ["fetch", "nothing"]})),
            ("fan_failed", json!({"path": ["fetch", "failed"]})),
            ("fan_succeeded", json!({"path": ["fetch", "succeeded"]})),
            ("empty_values", json!({"path": ["empty", "length"]})),
            ("empty_failed", json!({"path": ["empty", "failed"]})),
            ("empty_succeeded", json!({"path": ["empty", "succeeded"]})),
        ];
        let mut with = Map::new();
        for (name, fact) in &sources {
            with.insert((*name).into(), fact.clone());
        }
        // One probe per source, so one refused source does not hide the others.
        let probes: Vec<Value> = sources
            .iter()
            .map(|(name, fact)| json!({"name": format!("probe_{name}"), "after": ["fetch", "merge", "empty"], "operation": "probe", "with": {"v": fact}}))
            .collect();
        let mut steps = vec![
            json!({"name":"fetch","after":[],"operation":"fetchPage","each":{"over":{"path":["input","urls"]},"as":"url","max":2,"bound":8},"with":{"url":{"path":["url"]}}}),
            json!({"name":"merge","after":["fetch"],"operation":"mergePages","with":{}}),
            json!({"name":"empty","after":[],"operation":"fetchPage","each":{"over":{"path":["input","none"]},"as":"url","max":2,"bound":8},"with":{"url":{"path":["url"]}}}),
        ];
        steps.extend(probes);
        let facts = json!({"workflow": {"expireMs": 3_600_000, "failure": "collect", "steps": steps, "result": {}}});
        let spec = Spec::from_facts(&facts).unwrap();
        let input = json!({"urls": ["a", "b", "c"], "none": [], "orderId": 12});
        let mut insts = vec![
            inst("fetch", 0, Some(3), State::Succeeded, Some(json!({"length": 10}))),
            inst("fetch", 1, None, State::Failed, None),
            inst("fetch", 2, None, State::Succeeded, Some(json!({"length": 30}))),
            inst("merge", 0, None, State::Succeeded, Some(json!({"total": 40}))),
            inst("empty", 0, Some(0), State::Succeeded, None),
        ];
        insts.extend(sources.iter().map(|(name, _)| Inst { job_id: None, ..inst(&format!("probe_{name}"), 0, None, State::Pending, None) }));
        let plan = crate::workflow::plan(&spec, &input, &insts, crate::workflow::Mode::Run);
        for (name, fact) in &sources {
            let mine = eval(&crate::workflow::source(fact).unwrap(), &input, &insts);
            let step = format!("probe_{name}");
            let theirs = plan.dispatch.iter().find(|d| d.step == step).map(|d| d.input.clone().map(|input| input["v"].clone()));
            let theirs = theirs.unwrap_or_else(|| panic!("{name}: probe dispatched"));
            assert_eq!(mine, theirs, "{name}");
        }
        assert_eq!(eval(&crate::workflow::source(&sources[5].1).unwrap(), &input, &insts), Ok(json!([10, 30])));
        assert_eq!(eval(&crate::workflow::source(&sources[7].1).unwrap(), &input, &insts), Ok(json!(1)));
        assert_eq!(eval(&crate::workflow::source(&sources[9].1).unwrap(), &input, &insts), Ok(json!([])));
    }

    #[test]
    fn a_step_that_did_not_succeed_has_no_output_and_the_own_overlay_supplies_a_settled_one() {
        let decl = Compensate { operation: "refund".into(), with: vec![("id".into(), Source::Step { step: "charge".into(), field: "id".into() })] };
        let mut insts = vec![inst("charge", 0, None, State::Unknown, None)];
        assert_eq!(child_input(&decl, &json!({}), &insts, None), Err("WIRE.BAD_VALUE"));
        let own = json!({"id": "ch_1"});
        assert_eq!(child_input(&decl, &json!({}), &insts, Some(("charge", &own))), Ok(json!({"id": "ch_1"})));
        assert_eq!(insts[0].state, State::Unknown, "the overlay never rewrites the snapshot");
        insts[0] = inst("charge", 0, None, State::Succeeded, Some(json!({"id": "ch_2"})));
        assert_eq!(child_input(&decl, &json!({}), &insts, None), Ok(json!({"id": "ch_2"})));
        assert_eq!(eval(&Source::Var("url".into()), &json!({}), &insts), Err("WIRE.BAD_VALUE"));
    }

    /// The hand-written facts of a saga that the definition compiler must reproduce once the syntax exists.
    #[test]
    fn the_saga_golden_facts_are_a_workflow_this_reader_accepts() {
        let golden: Value = serde_json::from_str(include_str!("../../../spikes/spike-v6-transport/tests/fixtures/workflow-saga.facts.json")).unwrap();
        let spec = Spec::from_facts(&golden).expect("fail-closed reader accepts the golden");
        assert!(spec.has_compensation());
        let undo: Vec<_> = spec.steps.iter().map(|step| step.compensate.as_ref().map(|c| c.operation.as_str())).collect();
        assert_eq!(undo, [Some("releaseStock"), Some("refundCard"), Some("recallShipment"), None]);
        // Everything in it is read back as written: the canonical form of each declaration is the golden object.
        for (step, fact) in spec.steps.iter().zip(golden["workflow"]["steps"].as_array().unwrap()) {
            assert_eq!(step.compensate.as_ref().map(Compensate::to_fact), fact.get("compensate").cloned(), "{}", step.name);
        }
    }

    #[test]
    fn the_ddl_is_one_table_and_three_indexes() {
        let statements: Vec<String> = ddl("aip_check").unwrap().split(';').map(|sql| sql.trim().to_string()).collect();
        assert_eq!(statements.len(), 4);
        assert!(statements[0].starts_with("CREATE TABLE aip_check.aip_workflow_compensations ("));
        assert!(statements[1].starts_with(
            "CREATE UNIQUE INDEX aip_workflow_compensations_one_running ON aip_check.aip_workflow_compensations(run_id) WHERE state='DISPATCHED'"
        ));
        assert!(statements[2..].iter().all(|sql| sql.starts_with("CREATE INDEX ")));
        assert!(ddl("not a schema").is_err());
    }
}
