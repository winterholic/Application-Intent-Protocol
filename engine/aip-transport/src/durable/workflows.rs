//! PostgreSQL host of managed workflows (JOB-02/03/04). The decisions are pure and live in `aip_execution::workflow`; this
//! module adds what needs the running service: the principal and deployment checks, authorization of every child under the
//! parent's grant, the actual enqueue, and the signal endpoint.
use super::*;
use aip_execution::workflow::{self as wf, Inst, Mode, Spec, State};

mod compensation;

/// A pass over one instance that cannot proceed backs off this long, so a poisoned instance does not spin.
const RETRY_AFTER_MS: i64 = wf::WORKFLOW_PASS_BACKOFF_MS;
/// Children are polled at this period while any is running. A signal or a cancel wakes the instance immediately.
const POLL_MS: i64 = 500;
const PASSES_PER_TICK: usize = 16;
const MAX_ROUNDS: usize = 8;

pub(super) fn declared(facts: &Value) -> bool {
    facts["operations"].as_object().is_some_and(|ops| ops.values().any(|op| op.get("workflow").is_some_and(|w| !w.is_null())))
}

/// `run.compensation` of a workflow parent's status (FLOW-02), attached at the JSON level; absent when the run has none.
pub(super) async fn attach_compensation(tx: &tokio_postgres::Transaction<'_>, s: &str, owner: &str, run: &mut Value) -> Result<()> {
    compensation::attach_status(tx, s, owner, run).await
}

/// A compensating child of a saga (see `compensation::is_child`): the owner cannot cancel it over the wire.
pub(super) async fn is_compensation_child(tx: &tokio_postgres::Transaction<'_>, s: &str, id: &str, owner: &str) -> Result<bool> {
    compensation::is_child(tx, s, id, owner).await
}

pub(super) fn spec_of(facts: &Value, operation: &str) -> Option<Spec> {
    Spec::from_facts(&facts["operations"][operation])
}

/// Advances due instances. Each instance runs in its own transaction under a row lock that other service instances skip.
pub(super) async fn sweep(rt: &Runtime, facts: &Value, wire: IdWire) -> Result<()> {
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
    // FLOW-02: the undo of runs that ended without success, in the same maintenance lane.
    let compensation_failure = compensation::sweep(rt, facts, wire).await.err();
    first_failure.or(compensation_failure).map_or(Ok(()), Err)
}

enum PassOutcome {
    Idle,
    Advanced,
    Deferred(&'static str),
}

async fn pass(rt: &Runtime, facts: &Value, wire: IdWire) -> Result<PassOutcome> {
    let s = schema(rt)?;
    let store = wf::Store::new(s).map_err(store_error)?;
    let mut db = connect(rt).await?;
    let outcome: Result<PassOutcome> = async {
        let mut tx = db.transaction().await.map_err(db_error)?;
        tx.batch_execute("SET LOCAL lock_timeout='2s'; SET LOCAL statement_timeout='5s'").await.map_err(db_error)?;
        tx.query_one("SELECT pg_advisory_xact_lock_shared(1095323725,hashtext($1))", &[&s]).await.map_err(db_error)?;
        let Some(due) = store.lock_due(&tx).await.map_err(store_error)? else {
            return Ok(PassOutcome::Idle);
        };

        // Acquire the due lock before the savepoint. On a refused pass the
        // child/step mutations roll back under that same lock. Another
        // coordinator or signal cannot race an unlocked backoff update.
        let attempt = tx.transaction().await.map_err(db_error)?;
        let result = match advance(&attempt, rt, facts, wire, s, &store, &due).await {
            Ok(()) => {
                attempt.commit().await.map_err(db_error)?;
                PassOutcome::Advanced
            }
            Err(code) => {
                crate::log_line!("{}", json!({"event":"workflow_pass_failed","code":code}));
                // No recovery mutation unless rollback is acknowledged.
                attempt.rollback().await.map_err(db_error)?;
                store.defer_failed_pass(&tx, &due.run_id).await.map_err(store_error)?;
                PassOutcome::Deferred(code)
            }
        };
        // An unknown COMMIT is never treated as rollback or followed by a
        // second mutation; a later sweep reads the durable state.
        commit_request(tx).await?;
        Ok(result)
    }
    .await;
    let _ = db.release().await;
    outcome
}

async fn advance(
    tx: &tokio_postgres::Transaction<'_>,
    rt: &Runtime,
    facts: &Value,
    wire: IdWire,
    s: &str,
    store: &wf::Store,
    due: &wf::Due,
) -> Result<()> {
    let jobs = Store::new(s).map_err(store_error)?;
    let deployment = &rt.deployment.as_ref().ok_or("WIRE.NOT_AVAILABLE")?.expected_digest;
    let contract = spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire);
    // An instance runs only against the definition and deployment it was accepted under. Otherwise it holds: children already
    // running finish and are recorded, a cancel or the expiry still ends it, and nothing new starts or opens.
    let pinned = due.contract == contract && &due.deployment == deployment;
    let spec = if pinned { spec_of(facts, &due.operation) } else { None };
    let mut mode = match due.parent_state.as_str() {
        "CANCEL_REQUESTED" => Mode::Cancel,
        "RUNNING" if due.parent_expired => Mode::Expire,
        "RUNNING" => Mode::Run,
        _ => Mode::Expire,
    };
    let mut revoked_checked = false;
    for _round in 0..MAX_ROUNDS {
        let rows = store.snapshot(tx, &due.run_id).await.map_err(store_error)?;
        let mut insts = Vec::with_capacity(rows.len());
        for row in &rows {
            let mut inst = Inst {
                step: row.step.clone(),
                idx: row.idx,
                fan_n: row.fan_n,
                state: State::parse(&row.state).ok_or("WIRE.DB_UNAVAILABLE")?,
                job_id: row.job_id.clone(),
                output: row.output.clone(),
                error: row.error.clone(),
                wait_expired: row.wait_expired,
            };
            if inst.state == State::Dispatched {
                let id = row.job_id.as_deref().ok_or("WIRE.DB_UNAVAILABLE")?;
                let unsettled =
                    matches!(row.child_state.as_deref(), Some("FAILED" | "CANCELLED")) && run_has_unsettled_effect(tx, s, id, &due.owner).await?;
                if let Some((state, output, error)) = wf::settle_child(row, unsettled) {
                    store
                        .set_state(tx, &due.run_id, &inst.step, inst.idx, state, None, output.as_ref(), error.as_deref())
                        .await
                        .map_err(store_error)?;
                    inst.state = state;
                    inst.output = output;
                    inst.error = error;
                }
            }
            insts.push(inst);
        }
        let plan = match (&spec, mode) {
            (Some(spec), _) => wf::plan(spec, &due.input, &insts, mode),
            (None, Mode::Run) => {
                // Held: children settle above, nothing else moves.
                store.schedule_next(tx, &due.run_id, Some(RETRY_AFTER_MS)).await.map_err(store_error)?;
                return Ok(());
            }
            (None, mode) => wf::stop_plan(&insts, mode, || "WIRE.DEPLOYMENT_CHANGED".into()),
        };
        // Expansion and marks change what is ready; apply them and plan again before starting anything.
        if !plan.expand.is_empty() || !plan.mark.is_empty() {
            for (step, n) in &plan.expand {
                store.expand(tx, &due.run_id, step, *n).await.map_err(store_error)?;
            }
            for (step, idx, state, error) in &plan.mark {
                store.set_state(tx, &due.run_id, step, *idx, *state, None, None, error.as_deref()).await.map_err(store_error)?;
            }
            continue;
        }
        if !plan.dispatch.is_empty() && !revoked_checked {
            revoked_checked = true;
            let grant: DurablePrincipal = serde_json::from_value(due.grant.clone()).map_err(db_error)?;
            match guard(tx, rt, &grant).await {
                Ok(()) => {}
                Err("WIRE.UNAUTHENTICATED") => {
                    mode = Mode::Revoked;
                    continue;
                }
                Err("WIRE.DEPLOYMENT_CHANGED") => {
                    store.schedule_next(tx, &due.run_id, Some(RETRY_AFTER_MS)).await.map_err(store_error)?;
                    return Ok(());
                }
                Err(code) => return Err(code),
            }
        }
        let mut immediate = false;
        let fail_fast = spec.as_ref().is_some_and(|spec| spec.fail_fast);
        for job in &plan.cancel_jobs {
            jobs.cancel(tx, job, &due.owner).await.map_err(store_error)?;
        }
        let mut implementation: Option<String> = None;
        for d in &plan.dispatch {
            let input = match &d.input {
                Ok(input) => input,
                Err(code) => {
                    immediate = true;
                    store.set_state(tx, &due.run_id, &d.step, d.idx, State::Failed, None, None, Some(code)).await.map_err(store_error)?;
                    if fail_fast {
                        break;
                    }
                    continue;
                }
            };
            let refusal = child_refusal(tx, rt, facts, wire, &d.operation, input, due.actor).await?;
            if let Some(code) = refusal {
                immediate = true;
                store.set_state(tx, &due.run_id, &d.step, d.idx, State::Failed, None, None, Some(&code)).await.map_err(store_error)?;
                if fail_fast {
                    break;
                }
                continue;
            }
            if implementation.is_none() {
                implementation = Some(bundle(rt)?);
            }
            let op = &facts["operations"][&d.operation];
            let run = jobs
                .enqueue_with_backoff(
                    tx,
                    NewRun {
                        owner: due.owner.clone(),
                        actor: due.actor,
                        grant: due.grant.clone(),
                        operation: d.operation.clone(),
                        contract: contract.clone(),
                        deployment: deployment.clone(),
                        implementation: implementation.clone().unwrap_or_default(),
                        input: input.clone(),
                        key: Spec::child_key(&due.run_id, &d.step, d.idx),
                        timeout_ms: op["deadlineMs"].as_i64().ok_or("WIRE.BAD_CONFIGURATION")?,
                        max_attempts: policy(rt, &d.operation).max_attempts,
                        ttl_ms: 86_400_000,
                        delay_ms: 0,
                        trace_id: due.trace_id.clone(),
                    },
                    super::backoff(rt, &d.operation),
                )
                .await
                .map_err(store_error)?;
            store.set_state(tx, &due.run_id, &d.step, d.idx, State::Dispatched, Some(&run.id), None, None).await.map_err(store_error)?;
        }
        // A synchronous refusal is already a recorded failure. Let the
        // failFast planner cancel admitted children and close pending steps
        // in this transaction before another sibling or wait can start.
        if immediate && fail_fast {
            continue;
        }
        if let Some(spec) = &spec {
            for step in &plan.open_waits {
                if let Some(wf::Kind::Wait { timeout_ms, .. }) = spec.step(step).map(|step| &step.kind) {
                    store.open_wait(tx, &due.run_id, step, *timeout_ms).await.map_err(store_error)?;
                }
            }
        }
        if let Some(finish) = plan.finish {
            let finish = crate::relational_jobs::checked_workflow_finish(facts, wire, &due.operation, finish);
            store.finish(tx, &due.run_id, &finish).await.map_err(store_error)?;
            compensation::after_finish(tx, s, due, spec.as_ref(), &insts, &finish).await?;
            return Ok(());
        }
        // A refused child changes what is ready (it can trip failFast), so look again at once; otherwise poll while children
        // run, and sleep until the nearest wait bound or the expiry when nothing is running.
        let busy = insts.iter().any(|inst| inst.state == State::Dispatched) || !plan.dispatch.is_empty() || !plan.cancel_jobs.is_empty();
        let soon = if immediate { Some(0) } else { busy.then_some(POLL_MS) };
        store.schedule_next(tx, &due.run_id, soon).await.map_err(store_error)?;
        return Ok(());
    }
    // Rounds exhausted with work still changing: come back at once.
    store.wake(tx, &due.run_id).await.map_err(store_error)?;
    Ok(())
}

/// Why a child may not start, or `None` when it may. Every child is authorized under the parent's grant exactly like a
/// request from that principal would be: the child's own `allow`, its input contract, and the same restrictions that keep a
/// caller from enqueueing a trigger-only operation. The workflow gains nothing the principal did not have.
async fn child_refusal(
    db: &impl GenericClient,
    rt: &Runtime,
    facts: &Value,
    wire: IdWire,
    operation: &str,
    input: &Value,
    actor: i64,
) -> Result<Option<String>> {
    if facts["operations"][operation]["kind"] != "job" || facts["operations"][operation].get("workflow").is_some_and(|w| !w.is_null()) {
        return Ok(Some("WIRE.NOT_EXPOSED".into()));
    }
    if rt.infrastructure.triggers.targets_operation(operation) {
        return Ok(Some("WIRE.ACCESS_DENIED".into()));
    }
    if let Err(reject) = spike_v4_worker::validate_job(facts, operation, input, wire) {
        return Ok(Some(reject.code.into()));
    }
    let caller = match authorize(db, facts, operation, input, actor, wire).await {
        Ok(caller) => caller,
        Err("WIRE.DB_UNAVAILABLE") => return Err("WIRE.DB_UNAVAILABLE"),
        Err(code) => return Ok(Some(code.into())),
    };
    // BIZ-03: the child's declared requirements, after its `allow`. A declared refusal fails the step as `WIRE.RULE_REFUSED <NAME>`:
    // the run's own error is the code alone (`wf::failure_code`), the step keeps the declared name.
    match crate::rule_refusal::check(db, facts, operation, input, &caller, wire).await {
        Ok(()) => Ok(None),
        Err(reject) if reject.code == crate::rule_refusal::CODE => Ok(Some(match spike_v3_write::refusal::untag(&reject.msg) {
            Some((app_code, _)) => format!("{} {app_code}", reject.code),
            None => reject.code.into(),
        })),
        Err(reject) => Err(crate::durable::data_error(reject.code)),
    }
}

/// `POST /jobs/signal`. The addressed workflow is found by id alone (the signer is usually not its owner), so a refusal of
/// any kind before the signal is accepted looks the same as an unknown id.
pub(super) async fn signal(
    tx: &tokio_postgres::Transaction<'_>,
    rt: &Runtime,
    facts: &Value,
    wire: IdWire,
    s: &str,
    grant: &DurablePrincipal,
    body: &Value,
) -> Result<Value> {
    if !exact(body, &["id", "signal", "key", "payload"]) {
        return Err("WIRE.BAD_REQUEST");
    }
    let id = text(body, "id")?;
    let signal_name = text(body, "signal")?;
    let key = text(body, "key")?;
    if !crate::valid_key(key) || signal_name.is_empty() || signal_name.len() > 100 {
        return Err("WIRE.BAD_VALUE");
    }
    let payload = &body["payload"];
    if !payload.is_object() {
        return Err("WIRE.BAD_VALUE");
    }
    let store = wf::Store::new(s).map_err(store_error)?;
    let target = store.signal_target(tx, id).await.map_err(store_error)?.ok_or("WIRE.NOT_FOUND")?;
    let deployment = &rt.deployment.as_ref().ok_or("WIRE.NOT_AVAILABLE")?.expected_digest;
    if &target.deployment != deployment || target.contract != spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire) {
        return Err("WIRE.DEPLOYMENT_CHANGED");
    }
    let operation = &facts["operations"][&target.operation];
    let flow = operation.get("workflow").filter(|flow| !flow.is_null()).ok_or("WIRE.NOT_FOUND")?;
    let step =
        flow["steps"].as_array().and_then(|steps| steps.iter().find(|step| step["wait"]["signal"] == json!(signal_name))).ok_or("WIRE.NOT_FOUND")?;
    let step_name = step["name"].as_str().ok_or("WIRE.NOT_FOUND")?;
    // The payload contract comes first so that a malformed body is a request error, but it reveals nothing about the run.
    spike_v4_worker::validate_record(facts, &step["payload"], payload, wire).map_err(|reject| reject.code)?;
    let mut merged = target.input.as_object().cloned().ok_or("WIRE.DB_UNAVAILABLE")?;
    for (field, value) in payload.as_object().ok_or("WIRE.BAD_VALUE")? {
        merged.insert(field.clone(), value.clone());
    }
    let contract = json!({"input": step["signal"]["input"], "allow": step["signal"]["allow"]});
    let now: String = tx.query_one("SELECT clock_timestamp()::text", &[]).await.map_err(db_error)?.try_get(0).map_err(db_error)?;
    let caller = Caller { actor_id: Some(grant.actor_id), now };
    let plan = spike_v2_read::plan::plan_operation_authorization_for(
        spike_v2_read::sqlgen::Dialect::Postgres,
        facts,
        &contract,
        &Value::Object(merged),
        &caller,
        wire,
    )
    .map_err(|_| "WIRE.NOT_FOUND")?;
    let params: Vec<&(dyn ToSql + Sync)> = plan.params.iter().map(|p| p as _).collect();
    if !tx.query_one(&plan.sql, &params).await.map_err(db_error)?.try_get::<_, bool>(0).map_err(db_error)? {
        return Err("WIRE.NOT_FOUND");
    }
    let outcome = store.record_signal(tx, id, step_name, key, payload, grant.actor_id).await.map_err(store_error)?;
    match outcome {
        wf::SignalOutcome::Accepted => Ok(json!({"ok":true,"accepted":true,"replayed":false})),
        wf::SignalOutcome::Replayed => Ok(json!({"ok":true,"accepted":true,"replayed":true})),
        wf::SignalOutcome::KeyMismatch => Err("WIRE.IDEMPOTENCY_MISMATCH"),
        wf::SignalOutcome::NotOpen => Err("WIRE.JOB_NOT_READY"),
        wf::SignalOutcome::Closed | wf::SignalOutcome::AlreadySignalled => Err("WIRE.CONFLICT"),
    }
}

#[cfg(test)]
#[path = "workflows_admission_tests.rs"]
mod admission_tests;

#[cfg(test)]
#[path = "workflows_when_tests.rs"]
mod when_tests;
