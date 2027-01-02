//! MySQL host of managed workflows (JOB-02/03/04): the orchestrator lane, the child-authorization path and `/jobs/signal`.
//! The decisions are pure and live in `aip_execution::workflow`; the rows are `aip_migrate::mysql_workflows`. This module adds
//! what needs the running service, the same way the PostgreSQL host does: the pin to the accepted definition and deployment,
//! authorization of every child under the parent's grant, the enqueue, and the signal route.
use super::*;
use aip_execution::workflow::{self as wf, Inst, Mode, State};
use aip_migrate::mysql_workflows::MysqlWorkflowStore;

/// A pass over one instance that cannot proceed backs off this long, so a poisoned instance does not spin.
const RETRY_AFTER_MS: i64 = wf::WORKFLOW_PASS_BACKOFF_MS;
/// Children are polled at this period while any is running. A signal or a cancel wakes the instance immediately.
const POLL_MS: i64 = 500;
const PASSES_PER_TICK: usize = 16;
const MAX_ROUNDS: usize = 8;

enum PassOutcome {
    Idle,
    Advanced,
    Deferred(&'static str),
}

impl MysqlJobs {
    pub(super) fn workflows_declared(&self) -> bool {
        self.facts["operations"].as_object().is_some_and(|ops| ops.values().any(|op| op.get("workflow").is_some_and(|w| !w.is_null())))
    }

    pub(super) fn workflow_store(&self) -> Result<MysqlWorkflowStore> {
        MysqlWorkflowStore::new(&self.schema).map_err(store_error)
    }

    /// Advances due instances. Each instance runs in its own fenced transaction under a row lock other service instances skip.
    pub(super) async fn workflow_sweep(&self) -> Result<()> {
        let mut first_failure = None;
        for _ in 0..PASSES_PER_TICK {
            match self.workflow_pass().await? {
                PassOutcome::Idle => break,
                PassOutcome::Advanced => {}
                PassOutcome::Deferred(code) => {
                    first_failure.get_or_insert(code);
                }
            }
        }
        first_failure.map_or(Ok(()), Err)
    }

    async fn workflow_pass(&self) -> Result<PassOutcome> {
        let store = self.workflow_store()?;
        {
            let mut conn = self.driver.get_conn_with_timeout().await.map_err(db)?;
            if !store.any_due(&mut conn).await.map_err(store_error)? {
                return Ok(PassOutcome::Idle);
            }
        }
        // Read committed: the candidate scan must not take shared range locks that other instances' passes would queue behind.
        let mut fenced = self.driver.begin_fenced_write_transaction(&self.fence, false).await.map_err(fence_error)?;
        let outcome: Result<PassOutcome> = async {
            let tx = fenced.as_mut().map_err(db)?;
            tx.query_drop("SET SESSION time_zone = '+00:00', SESSION innodb_lock_wait_timeout = 2, SESSION max_execution_time = 5000")
                .await
                .map_err(db)?;
            let Some(due) = store.lock_due(tx).await.map_err(store_error)? else {
                return Ok(PassOutcome::Idle);
            };
            // The workflow row is locked before the savepoint. Recovery
            // retains both this lock and the deployment fence until commit.
            tx.query_drop("SAVEPOINT aip_workflow_attempt").await.map_err(db)?;
            let result = match self.workflow_advance(tx, &store, &due).await {
                Ok(()) => {
                    tx.query_drop("RELEASE SAVEPOINT aip_workflow_attempt").await.map_err(db)?;
                    PassOutcome::Advanced
                }
                Err(code) => {
                    spike_v6_transport::log_line!("{}", json!({"event":"workflow_pass_failed","code":code}));
                    // A deadlock may have invalidated the whole transaction.
                    // In that case rollback-to fails, no backoff is written,
                    // and the connection is not used to claim a success.
                    tx.query_drop("ROLLBACK TO SAVEPOINT aip_workflow_attempt").await.map_err(db)?;
                    tx.query_drop("RELEASE SAVEPOINT aip_workflow_attempt").await.map_err(db)?;
                    store.defer_failed_pass(tx, &due.run_id).await.map_err(store_error)?;
                    PassOutcome::Deferred(code)
                }
            };
            Ok(result)
        }
        .await;
        match outcome {
            Ok(worked) => {
                Self::commit(fenced).await?;
                Ok(worked)
            }
            Err(code) => {
                let _ = fenced.rollback().await;
                Err(code)
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    async fn workflow_advance(&self, tx: &mut Transaction<'static>, store: &MysqlWorkflowStore, due: &wf::Due) -> Result<()> {
        let jobs = self.store()?;
        let contract = self.contract();
        // An instance runs only against the definition and deployment it was accepted under. Otherwise it holds: children already
        // running finish and are recorded, a cancel or the expiry still ends it, and nothing new starts or opens.
        let pinned = due.contract == contract && due.deployment == self.deployment;
        let spec = if pinned { wf::Spec::from_facts(&self.facts["operations"][&due.operation]) } else { None };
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
                    let unsettled = matches!(row.child_state.as_deref(), Some("FAILED" | "CANCELLED")) && self.pending(tx, id).await?;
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
                let grant: DurablePrincipal = serde_json::from_value(due.grant.clone()).map_err(db)?;
                match self.check_grant(tx, &grant).await {
                    Ok(()) => {}
                    Err("WIRE.UNAUTHENTICATED") => {
                        mode = Mode::Revoked;
                        continue;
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
                if let Some(code) = self.workflow_child_refusal(tx, &d.operation, input, due.actor).await? {
                    immediate = true;
                    store.set_state(tx, &due.run_id, &d.step, d.idx, State::Failed, None, None, Some(&code)).await.map_err(store_error)?;
                    if fail_fast {
                        break;
                    }
                    continue;
                }
                if implementation.is_none() {
                    implementation = Some(self.bundle()?);
                }
                let op = &self.facts["operations"][&d.operation];
                let run = jobs
                    .enqueue(
                        tx,
                        aip_execution::NewRun {
                            owner: due.owner.clone(),
                            actor: due.actor,
                            grant: due.grant.clone(),
                            operation: d.operation.clone(),
                            contract: contract.clone(),
                            deployment: self.deployment.clone(),
                            implementation: implementation.clone().unwrap_or_default(),
                            input: input.clone(),
                            key: wf::Spec::child_key(&due.run_id, &d.step, d.idx),
                            timeout_ms: op["deadlineMs"].as_i64().ok_or("WIRE.BAD_CONFIGURATION")?,
                            max_attempts: self.policy(&d.operation).max_attempts,
                            ttl_ms: 86_400_000,
                            delay_ms: 0,
                            trace_id: due.trace_id.clone(),
                        },
                    )
                    .await
                    .map_err(store_error)?;
                store.set_state(tx, &due.run_id, &d.step, d.idx, State::Dispatched, Some(&run.id), None, None).await.map_err(store_error)?;
            }
            // Match PostgreSQL: a synchronous refusal must run failFast
            // cancellation/closure before another sibling or wait starts.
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
                let finish = spike_v6_transport::relational_jobs::checked_workflow_finish(&self.facts, self.wire, &due.operation, finish);
                store.finish(tx, &due.run_id, &finish).await.map_err(store_error)?;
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
    /// request from that principal would be: the child's own `allow`, its input contract, and the same restriction that keeps a
    /// caller from enqueueing a trigger-only operation. The workflow gains nothing the principal did not have.
    async fn workflow_child_refusal(&self, tx: &mut Transaction<'static>, operation: &str, input: &Value, actor: i64) -> Result<Option<String>> {
        let op = &self.facts["operations"][operation];
        if op["kind"] != "job" || op.get("workflow").is_some_and(|w| !w.is_null()) {
            return Ok(Some("WIRE.NOT_EXPOSED".into()));
        }
        if self.triggers.targets_operation(operation) {
            return Ok(Some("WIRE.ACCESS_DENIED".into()));
        }
        if let Err(reject) = spike_v4_worker::validate_job(&self.facts, operation, input, self.wire) {
            return Ok(Some(reject.code.into()));
        }
        let caller = match self.authorize(tx, operation, input, actor).await {
            Ok(caller) => caller,
            Err("WIRE.DB_UNAVAILABLE") => return Err("WIRE.DB_UNAVAILABLE"),
            Err(code) => return Ok(Some(code.into())),
        };
        // BIZ-03: the child's declared requirements, after its `allow`. A declared refusal fails the step as `WIRE.RULE_REFUSED <NAME>`;
        // the run's own error is the code alone.
        Ok(self.requirement_refusal(tx, operation, input, &caller).await?.map(|refusal| match spike_v3_write::refusal::untag(&refusal.msg) {
            Some((app_code, _)) => format!("{} {app_code}", refusal.code),
            None => refusal.code.into(),
        }))
    }

    /// `POST /jobs/signal`. The addressed workflow is found by id alone (the signer is usually not its owner), so a refusal of
    /// any kind before the signal is accepted looks the same as an unknown id.
    pub(super) async fn workflow_signal(&self, tx: &mut Transaction<'static>, grant: &DurablePrincipal, body: &Value) -> Result<Value> {
        if !exact(body, &["id", "signal", "key", "payload"]) {
            return Err("WIRE.BAD_REQUEST");
        }
        let id = text(body, "id")?;
        let signal_name = text(body, "signal")?;
        let key = text(body, "key")?;
        if !valid_key(key) || signal_name.is_empty() || signal_name.len() > 100 {
            return Err("WIRE.BAD_VALUE");
        }
        let payload = &body["payload"];
        if !payload.is_object() {
            return Err("WIRE.BAD_VALUE");
        }
        let store = self.workflow_store()?;
        let target = store.signal_target(tx, id).await.map_err(store_error)?.ok_or("WIRE.NOT_FOUND")?;
        if target.deployment != self.deployment || target.contract != self.contract() {
            return Err("WIRE.DEPLOYMENT_CHANGED");
        }
        let operation = &self.facts["operations"][&target.operation];
        let flow = operation.get("workflow").filter(|flow| !flow.is_null()).ok_or("WIRE.NOT_FOUND")?;
        let step = flow["steps"]
            .as_array()
            .and_then(|steps| steps.iter().find(|step| step["wait"]["signal"] == json!(signal_name)))
            .ok_or("WIRE.NOT_FOUND")?;
        let step_name = step["name"].as_str().ok_or("WIRE.NOT_FOUND")?;
        // The payload contract comes first so that a malformed body is a request error, but it reveals nothing about the run.
        spike_v4_worker::validate_record(&self.facts, &step["payload"], payload, self.wire).map_err(|reject| reject.code)?;
        let mut merged = target.input.as_object().cloned().ok_or("WIRE.DB_UNAVAILABLE")?;
        for (field, value) in payload.as_object().ok_or("WIRE.BAD_VALUE")? {
            merged.insert(field.clone(), value.clone());
        }
        let contract = json!({"input": step["signal"]["input"], "allow": step["signal"]["allow"]});
        let now: String =
            tx.query_first("SELECT DATE_FORMAT(UTC_TIMESTAMP(6),'%Y-%m-%dT%H:%i:%s.%fZ')").await.map_err(db)?.ok_or("WIRE.DB_UNAVAILABLE")?;
        let caller = Caller { actor_id: Some(grant.actor_id), now };
        let plan = spike_v2_read::plan::plan_operation_authorization_for(
            sqlgen::Dialect::MySql,
            &self.facts,
            &contract,
            &Value::Object(merged),
            &caller,
            self.wire,
        )
        .map_err(|_| "WIRE.NOT_FOUND")?;
        let params: Vec<SqlValue> = plan.params.into_iter().map(|value| value.map_or(SqlValue::NULL, Into::into)).collect();
        let allowed: Option<i64> = tx.exec_first(plan.sql, params).await.map_err(db)?;
        if allowed != Some(1) {
            return Err("WIRE.NOT_FOUND");
        }
        match store.record_signal(tx, id, step_name, key, payload, grant.actor_id).await.map_err(store_error)? {
            wf::SignalOutcome::Accepted => Ok(json!({"ok":true,"accepted":true,"replayed":false})),
            wf::SignalOutcome::Replayed => Ok(json!({"ok":true,"accepted":true,"replayed":true})),
            wf::SignalOutcome::KeyMismatch => Err("WIRE.IDEMPOTENCY_MISMATCH"),
            wf::SignalOutcome::NotOpen => Err("WIRE.JOB_NOT_READY"),
            wf::SignalOutcome::Closed | wf::SignalOutcome::AlreadySignalled => Err("WIRE.CONFLICT"),
        }
    }
}
