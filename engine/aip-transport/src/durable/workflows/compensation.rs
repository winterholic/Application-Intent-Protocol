//! FLOW-02 (PostgreSQL host): the saga compensation phase of a workflow run. The contract, the pure decisions and the table
//! are `aip_execution::workflow_compensate`; this module adds what needs the running service.
//!
//! - At accept time the store arms one row per compensating step (`wf::Store::start`).
//! - When a run ends (`advance` reaches `store.finish`): a success drops the armed rows, anything else decides them from the
//!   final step instances ([`after_finish`]). The parent keeps its result code and terminal state; the undo is a phase after it.
//! - The compensation sweep ([`sweep`]) walks one run at a time under the run's `aip_workflows` row lock: it settles the running
//!   head from its child job, then starts the next compensating job, stops at anything uncertain, and finishes by restoring the
//!   parent's result window.
//!
//! A compensating job is an ordinary durable job of its operation, authorized under the workflow owner's stored grant through
//! the same `child_refusal` gate as a forward child. It never resends or undoes an unresolved effect: nothing behind an
//! uncertain, failed or held step runs until an operator acts.
use super::*;
use aip_execution::workflow_compensate::{self as comp, CompPlan, CompState};
use std::collections::BTreeSet;
use std::time::Instant;

/// A deployment that does not declare compensation still drains work left by an earlier declaration, but asks the catalog
/// whether the table exists at most this often.
const TABLE_PROBE_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

pub(super) fn compensation_declared(facts: &Value) -> bool {
    spike_v1_fixture::jobs::declares_compensation_storage(facts)
}

fn probe_due(schema: &str) -> bool {
    static LAST: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeMap<String, Instant>>> = std::sync::OnceLock::new();
    let Ok(mut last) = LAST.get_or_init(Default::default).lock() else { return true };
    let due = last.get(schema).is_none_or(|at| at.elapsed() >= TABLE_PROBE_EVERY);
    if due {
        last.insert(schema.to_owned(), Instant::now());
    }
    due
}

/// The run just finished. Success: the armed rows go. Anything else: decide every armed row from the final instances, in the
/// same transaction and under the same workflow row lock that finished the run. `spec` is `None` when the run is held under
/// another definition (only `decl` and the instances are read, so that is enough).
pub(super) async fn after_finish(
    tx: &tokio_postgres::Transaction<'_>,
    s: &str,
    due: &wf::Due,
    spec: Option<&Spec>,
    insts: &[Inst],
    finish: &wf::Finish,
) -> Result<()> {
    // A definition that declares no compensation never armed a row: no compensation SQL at all on its finish path.
    if spec.is_some_and(|spec| !spec.has_compensation()) {
        return Ok(());
    }
    let store = comp::Store::new(s).map_err(store_error)?;
    if spec.is_none() && !store.table_exists(tx).await.map_err(store_error)? {
        return Ok(());
    }
    if matches!(finish, wf::Finish::Succeeded(_)) {
        store.disarm(tx, &due.run_id).await.map_err(store_error)?;
        return Ok(());
    }
    let armed = store.armed_steps(tx, &due.run_id).await.map_err(store_error)?;
    if armed.is_empty() {
        return Ok(());
    }
    // A succeeded step whose effect journal is still unresolved is not undone on a guess.
    let mut unsettled = BTreeSet::new();
    for inst in insts.iter().filter(|inst| inst.state == State::Succeeded && armed.contains(&inst.step)) {
        if let Some(job) = &inst.job_id {
            if run_has_unsettled_effect(tx, s, job, &due.owner).await? {
                unsettled.insert(job.clone());
            }
        }
    }
    store.begin(tx, &due.run_id, insts, &unsettled).await.map_err(store_error)?;
    Ok(())
}

/// `run.compensation` of a workflow parent's status, attached at the JSON level for the owner's own run only.
pub(super) async fn attach_status(tx: &tokio_postgres::Transaction<'_>, s: &str, owner: &str, run: &mut Value) -> Result<()> {
    let store = comp::Store::new(s).map_err(store_error)?;
    if !store.table_exists(tx).await.map_err(store_error)? {
        return Ok(());
    }
    let Some(id) = run["id"].as_str().map(str::to_owned) else { return Ok(()) };
    if let Some(section) = store.status(tx, &id, owner).await.map_err(store_error)? {
        run["compensation"] = section;
    }
    Ok(())
}

/// Advances due compensations, one run per pass, in the maintenance lane of the workflow sweep.
pub(super) async fn sweep(rt: &Runtime, facts: &Value, wire: IdWire) -> Result<()> {
    let s = schema(rt)?;
    if !compensation_declared(facts) && !probe_due(s) {
        return Ok(());
    }
    let mut first_failure = None;
    for _ in 0..PASSES_PER_TICK {
        match pass(rt, facts, wire).await? {
            PassOutcome::Idle => break,
            PassOutcome::Advanced => {}
            PassOutcome::Deferred(code) => {
                first_failure.get_or_insert(code);
            }
        }
    }
    first_failure.map_or(Ok(()), Err)
}

async fn pass(rt: &Runtime, facts: &Value, wire: IdWire) -> Result<PassOutcome> {
    let s = schema(rt)?;
    let store = comp::Store::new(s).map_err(store_error)?;
    let mut db = connect(rt).await?;
    let outcome: Result<PassOutcome> = async {
        let mut tx = db.transaction().await.map_err(db_error)?;
        tx.batch_execute("SET LOCAL lock_timeout='2s'; SET LOCAL statement_timeout='5s'").await.map_err(db_error)?;
        tx.query_one("SELECT pg_advisory_xact_lock_shared(1095323725,hashtext($1))", &[&s]).await.map_err(db_error)?;
        if !store.table_exists(&tx).await.map_err(store_error)? {
            return Ok(PassOutcome::Idle);
        }
        let Some(due) = store.lock_due_run(&tx).await.map_err(store_error)? else {
            return Ok(PassOutcome::Idle);
        };
        // As in the forward sweep: the run lock is taken before the savepoint, so a refused pass rolls its writes back and the
        // backoff below is written under that same lock.
        let attempt = tx.transaction().await.map_err(db_error)?;
        let result = match advance(&attempt, rt, facts, wire, s, &store, &due).await {
            Ok(()) => {
                attempt.commit().await.map_err(db_error)?;
                PassOutcome::Advanced
            }
            Err(code) => {
                crate::log_line!("{}", json!({"event":"workflow_compensation_pass_failed","code":code}));
                attempt.rollback().await.map_err(db_error)?;
                store.defer_due(&tx, &due.run_id, comp::COMP_RETRY_MS).await.map_err(store_error)?;
                PassOutcome::Deferred(code)
            }
        };
        commit_request(tx).await?;
        Ok(result)
    }
    .await;
    let _ = db.release().await;
    outcome
}

/// One decision for one run: settle the running head from its child, then plan. Replaying it changes nothing.
pub(super) async fn advance(
    tx: &tokio_postgres::Transaction<'_>,
    rt: &Runtime,
    facts: &Value,
    wire: IdWire,
    s: &str,
    store: &comp::Store,
    due: &comp::DueComp,
) -> Result<()> {
    let mut rows = store.rows(tx, &due.run_id).await.map_err(store_error)?;
    for row in rows.iter_mut().filter(|row| row.state == CompState::Dispatched) {
        let job = row.job_id.clone().ok_or("WIRE.DB_UNAVAILABLE")?;
        let finished = matches!(row.child_state.as_deref(), Some("SUCCEEDED" | "FAILED" | "CANCELLED"));
        let unsettled = finished && run_has_unsettled_effect(tx, s, &job, &due.owner).await?;
        if let Some((state, error)) = comp::settle_comp_child(row.child_state.as_deref(), row.child_error.as_deref(), unsettled) {
            store.mark(tx, &due.run_id, &row.step, &[CompState::Dispatched], state, error.as_deref()).await.map_err(store_error)?;
            row.state = state;
            row.error = error;
        }
    }
    match comp::compensation_plan(&rows) {
        CompPlan::Done => {
            store.finalize(tx, &due.run_id).await.map_err(store_error)?;
            store.clear_due(tx, &due.run_id).await.map_err(store_error)?;
        }
        CompPlan::Wait => store.defer_due(tx, &due.run_id, comp::COMP_POLL_MS).await.map_err(store_error)?,
        CompPlan::Halted { .. } => store.clear_due(tx, &due.run_id).await.map_err(store_error)?,
        CompPlan::Dispatch(step) => dispatch(tx, rt, facts, wire, s, store, due, &rows, &step).await?,
    }
    Ok(())
}

/// Starts the compensating job of the head row, or records why it cannot start. The values come from the frozen declaration
/// and the run's stored outputs; the result is validated against the **current** definition by the same gate a forward child
/// passes, so an operation that was removed or changed incompatibly fails this row loudly and never runs unvalidated.
#[allow(clippy::too_many_arguments)]
async fn dispatch(
    tx: &tokio_postgres::Transaction<'_>,
    rt: &Runtime,
    facts: &Value,
    wire: IdWire,
    s: &str,
    store: &comp::Store,
    due: &comp::DueComp,
    rows: &[comp::Row],
    step: &str,
) -> Result<()> {
    let run_id = due.run_id.as_str();
    let fail = |code: String| async move {
        store.mark(tx, run_id, step, &[CompState::Pending], CompState::Failed, Some(&code)).await.map_err(store_error).map(|_| ())
    };
    let row = rows.iter().find(|row| row.step == step).ok_or("WIRE.DB_UNAVAILABLE")?;
    // The parent's grant and input are needed to authorize the undo. They are kept while compensation is pending; if the payload
    // window was lost anyway (a late pass after expiry) the row fails closed and an operator decides.
    let grant = if due.payload_live { serde_json::from_value::<DurablePrincipal>(due.grant.clone()).ok() } else { None };
    let Some(grant) = grant else { return fail("WIRE.RESULT_EXPIRED".into()).await };
    let Some(decl) = &row.decl else { return fail("WIRE.BAD_CONFIGURATION".into()).await };
    match guard(tx, rt, &grant).await {
        Ok(()) => {}
        // A revoked principal never authorizes the undo; there is no operator override. The head stays PENDING with a hold.
        Err("WIRE.UNAUTHENTICATED") => {
            store.set_hold(tx, run_id, step, comp::HOLD_UNAUTHENTICATED).await.map_err(store_error)?;
            return store.clear_due(tx, run_id).await.map_err(store_error);
        }
        // The server fence, not the run's own pin: a redeploy must not stall an undo for good, so look again later.
        Err("WIRE.DEPLOYMENT_CHANGED") => return store.defer_due(tx, run_id, comp::COMP_RETRY_MS).await.map_err(store_error),
        Err(code) => return Err(code),
    }
    let forward = wf::Store::new(s).map_err(store_error)?.snapshot(tx, run_id).await.map_err(store_error)?;
    let mut insts = Vec::with_capacity(forward.len());
    for inst in &forward {
        insts.push(Inst {
            step: inst.step.clone(),
            idx: inst.idx,
            fan_n: inst.fan_n,
            state: State::parse(&inst.state).ok_or("WIRE.DB_UNAVAILABLE")?,
            job_id: inst.job_id.clone(),
            output: inst.output.clone(),
            error: inst.error.clone(),
            wait_expired: false,
        });
    }
    let own = row.own_output.as_ref().map(|output| (step, output));
    let input = match comp::child_input(decl, &due.input, &insts, own) {
        Ok(input) => input,
        Err(code) => return fail(code.into()).await,
    };
    if let Some(code) = child_refusal(tx, rt, facts, wire, &decl.operation, &input, due.actor).await? {
        return fail(code).await;
    }
    let deployment = &rt.deployment.as_ref().ok_or("WIRE.NOT_AVAILABLE")?.expected_digest;
    let contract = spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire);
    let op = &facts["operations"][&decl.operation];
    let run = Store::new(s)
        .map_err(store_error)?
        .enqueue(
            tx,
            NewRun {
                owner: due.owner.clone(),
                actor: due.actor,
                grant: due.grant.clone(),
                operation: decl.operation.clone(),
                contract,
                deployment: deployment.clone(),
                implementation: bundle(rt)?,
                input,
                key: Spec::comp_key(run_id, step),
                timeout_ms: op["deadlineMs"].as_i64().ok_or("WIRE.BAD_CONFIGURATION")?,
                max_attempts: policy(rt, &decl.operation).max_attempts,
                ttl_ms: comp::COMP_CHILD_TTL_MS,
                delay_ms: 0,
                trace_id: due.trace_id.clone(),
            },
        )
        .await
        .map_err(store_error)?;
    if !store.dispatched(tx, run_id, step, &run.id).await.map_err(store_error)? {
        return Err("WIRE.DB_UNAVAILABLE");
    }
    Ok(())
}

#[cfg(test)]
#[path = "compensation_tests.rs"]
mod tests;
