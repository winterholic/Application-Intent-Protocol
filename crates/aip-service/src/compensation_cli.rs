//! FLOW-02 (founder decisions D-5/D-6): `aip service jobs compensation list|show|resume|waive`.
//!
//! A workflow that ended without success undoes its succeeded steps one at a time (see `aip_execution::workflow_compensate`). The
//! walk stops at a failed undo, at a step whose outcome is unknown and at a run whose principal is revoked; this is the audited way
//! out. Authority and wiring copy `jobs effects`: the migration role is the operator authority, writes need `--operator`, the
//! shared deployment lock keeps a migration from moving the digest mid-command, and every write leaves an SEC-11 audit row in the
//! transaction that makes it (ids and step names only, never an input, output or grant).
//!
//! Nothing here calls a provider and nothing creates a second compensating job for a step: `resume` redrives the same child
//! (`jobs retry` semantics: same run, same effect journal, replay instead of resend) or hands the row back to the sweeper.
use super::*;
use aip_execution::effect_settlement as settlement;
use aip_execution::workflow_compensate::{self as comp, CompPlan, CompState, Halt, Row, StepResolution};
use tokio_postgres::GenericClient;

const DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);
const OPEN_RUN_CAP: i64 = 2000;

#[derive(Subcommand)]
pub enum Compensation {
    /// Runs whose undo has not finished: the head step, why it stopped, ids of the compensating and the forward job. No payloads
    List {
        /// `HALTED` (an operator must act) or `RUNNING` (the sweeper is on it)
        #[arg(long)]
        state: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },
    /// Every undo step of one workflow run, in execution order (reverse declaration)
    Show {
        /// The workflow run id
        #[arg(long)]
        id: String,
    },
    /// Act once on the stopped head step: settle an unknown forward step from the settlement evidence, redrive the failed or unknown
    /// compensating job (the same job), release a principal hold, or re-dispatch a step whose job was never created
    Resume {
        #[arg(long)]
        id: String,
        /// Who is acting. Stored as asserted by the invoking operator.
        #[arg(long)]
        operator: String,
        /// Free text up to 1000 characters kept with the resolution
        #[arg(long)]
        reason: Option<String>,
    },
    /// Record that the undo of one step was handled by hand, so the walk continues behind it. Never calls a provider
    Waive {
        #[arg(long)]
        id: String,
        #[arg(long)]
        step: String,
        #[arg(long)]
        operator: String,
        /// The evidence behind the decision, free text up to 1000 characters
        #[arg(long)]
        reason: String,
    },
}

/// A command's outcome: the JSON it prints, and the audit row it leaves when it wrote something.
struct Outcome {
    result: Value,
    audit: Option<(&'static str, String, Value)>,
}

impl Outcome {
    fn read(result: Value) -> Self {
        Self { result, audit: None }
    }
}

fn failed(message: &str) -> Value {
    error("COMPENSATION_COMMAND_FAILED", message)
}

fn input_error(field: &'static str) -> Value {
    error("BAD_COMPENSATION_INPUT", &format!("입력 오류: {field}"))
}

fn canonical_run(id: &str) -> Result<String, Value> {
    uuid::Uuid::parse_str(id).map(|id| id.to_string()).map_err(|_| error("BAD_JOB_ID", "job id는 UUID여야 함"))
}

pub(crate) async fn run(config: Config, command: Compensation) -> Result<Value, Value> {
    let schema = config.schema.clone();
    let infra = aip_execution::infrastructure_schema(&schema).map_err(|_| failed("schema 이름 오류"))?;
    let store = comp::Store::new(&schema).map_err(|_| failed("schema 이름 오류"))?;
    let mutating = matches!(command, Compensation::Resume { .. } | Compensation::Waive { .. });
    // Everything the caller can get wrong is refused before the database is touched.
    match &command {
        Compensation::List { state, limit } => {
            if !(1..=500).contains(limit)
                || state.as_deref().is_some_and(|state| !matches!(state.to_ascii_uppercase().as_str(), "HALTED" | "RUNNING"))
            {
                return Err(error("BAD_COMPENSATION_QUERY", "state는 HALTED 또는 RUNNING, limit은 1에서 500"));
            }
        }
        Compensation::Show { id } => {
            canonical_run(id)?;
        }
        Compensation::Resume { id, operator, reason } => {
            canonical_run(id)?;
            settlement::validate_operator_reason(operator, reason.as_deref()).map_err(settle_input)?;
        }
        Compensation::Waive { id, step, operator, reason } => {
            canonical_run(id)?;
            if step.is_empty() || step.len() > 128 || step.chars().any(char::is_control) {
                return Err(input_error("step"));
            }
            settlement::validate_operator_reason(operator, Some(reason)).map_err(settle_input)?;
        }
    }
    let url = migrate_database_url(&config)?;
    let mut db = tokio::time::timeout(std::time::Duration::from_secs(5), spike_v2_read::connect_owned_with_url(&url))
        .await
        .map_err(|_| error("DB_CONNECT", "DB 연결 기한 초과"))?
        .map_err(|_| error("DB_CONNECT", "DB 연결 실패"))?;
    let operation = async {
        let tx = db.transaction().await.map_err(|_| failed("트랜잭션 시작 실패"))?;
        // A sweeper holds the run's workflow row for the length of one pass; waiting longer than this means something is wrong.
        tx.batch_execute("SET LOCAL lock_timeout='3s'; SET LOCAL statement_timeout='8s'").await.map_err(|_| failed("트랜잭션 설정 실패"))?;
        tx.execute("SELECT pg_advisory_xact_lock_shared(1095323725, hashtext($1))", &[&schema]).await.map_err(|_| failed("배포 잠금 실패"))?;
        let present: (bool, bool) = {
            let row = tx
                .query_one(
                    "SELECT to_regclass($1) IS NOT NULL AND to_regclass($2) IS NOT NULL AND to_regclass($3) IS NOT NULL, to_regclass($4) IS NOT NULL",
                    &[
                        &format!("{schema}.aip_jobs"),
                        &format!("{schema}.aip_effects"),
                        &format!("{schema}.aip_workflows"),
                        &format!("{schema}.{}", comp::TABLE),
                    ],
                )
                .await
                .map_err(|_| failed("job 테이블 확인 실패"))?;
            (row.try_get(0).map_err(|_| failed("job 테이블 확인 결과 오류"))?, row.try_get(1).map_err(|_| failed("job 테이블 확인 결과 오류"))?)
        };
        if !present.0 {
            return Err(error("JOBS_UNAVAILABLE", "이 배포에는 durable job이 없음"));
        }
        if !present.1 {
            return Err(error("COMPENSATION_UNAVAILABLE", "이 배포의 정의에는 saga 보상(compensate)이 없어 보상 테이블이 없음"));
        }
        let outcome = match command {
            Compensation::List { state, limit } => list(&tx, &schema, &store, state, limit).await?,
            Compensation::Show { id } => show(&tx, &schema, &store, &canonical_run(&id)?).await?,
            Compensation::Resume { id, operator, reason } => {
                resume(&tx, &config, &schema, &infra, &store, &canonical_run(&id)?, &operator, reason.as_deref()).await?
            }
            Compensation::Waive { id, step, operator, reason } => waive(&tx, &store, &canonical_run(&id)?, &step, &operator, &reason).await?,
        };
        let mut result = outcome.result;
        if let Some((transition, run, detail)) = outcome.audit {
            // Same transaction as the write: a deployment whose audit cannot be written is not touched. A deployment with no audit
            // table yet (no server ever started on it) is not audited, and the command says so.
            let operation = result["operation"].as_str().unwrap_or("$compensation").to_string();
            let step = detail["step"].as_str().unwrap_or_default().to_string();
            let trace = aip_execution::operator_audit::command_trace();
            let audited = aip_execution::operator_audit::record(
                &tx,
                &schema,
                &operation,
                transition,
                Some(&format!("{run}:{step}")),
                &detail,
                trace.trace_id(),
            )
            .await
            .map_err(|why| error("AUDIT_FAILED", &format!("감사 기록 실패; 명령을 되돌림: {why}")))?;
            result["audited"] = json!(audited);
            result["traceId"] = json!(trace.trace_id());
        }
        tx.commit().await.map_err(|_| {
            if mutating {
                error("COMPENSATION_UNSETTLED", "커밋 결과 불명; `jobs compensation show`로 확인 필요")
            } else {
                failed("조회 완료 확인 실패")
            }
        })?;
        Ok(result)
    };
    tokio::time::timeout(DEADLINE, operation).await.map_err(|_| {
        if mutating {
            error("COMPENSATION_UNSETTLED", "명령 결과 불명; `jobs compensation show`로 확인 필요")
        } else {
            failed("조회 기한 초과")
        }
    })?
}

fn settle_input(error: settlement::SettleError) -> Value {
    match error {
        settlement::SettleError::Invalid(field) => input_error(field),
        _ => failed("입력 검사 실패"),
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------------------------------------

/// The first row, in execution order, that is not finished.
fn head(rows: &[Row]) -> Option<&Row> {
    let mut ordered: Vec<&Row> = rows.iter().collect();
    ordered.sort_by_key(|row| std::cmp::Reverse(row.ord));
    ordered.into_iter().find(|row| !row.state.done())
}

/// `true` when the run has an undo that was decided (not only rows waiting for the run to end).
fn begun(rows: &[Row]) -> bool {
    rows.iter().any(|row| row.state != CompState::Armed)
}

/// The job whose effects decide what the head needs: the forward child of an unknown step, otherwise the compensating child.
fn evidence_job(row: &Row) -> Option<&str> {
    match row.state {
        CompState::StepUnknown => row.step_job_id.as_deref(),
        _ => row.job_id.as_deref(),
    }
}

async fn unsettled_effects(db: &impl GenericClient, schema: &str, job: &str) -> Result<bool, Value> {
    db.query_one(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM {schema}.aip_effects e JOIN {schema}.aip_jobs j ON j.id=e.run_id WHERE e.run_id=$1::text::uuid AND {})",
            spike_v6_transport::relational_jobs::PG_UNSETTLED_EFFECT
        ),
        &[&job],
    )
    .await
    .and_then(|row| row.try_get(0))
    .map_err(|_| failed("effect 조회 실패"))
}

fn summary(run: &comp::LockedRun, id: &str, rows: &[Row]) -> Value {
    let section = comp::status_section(rows);
    let mut out = json!({"runId": id, "operation": run.operation, "owner": run.owner, "parentState": run.state, "state": section["state"]});
    for key in ["reason", "code"] {
        if !section[key].is_null() {
            out[key] = section[key].clone();
        }
    }
    out
}

async fn list(db: &impl GenericClient, schema: &str, store: &comp::Store, state: Option<String>, limit: i64) -> Result<Outcome, Value> {
    let wanted = state.map(|state| state.to_ascii_uppercase());
    let ids = store.open_runs(db, OPEN_RUN_CAP + 1).await.map_err(|_| failed("보상 목록 조회 실패"))?;
    let truncated = ids.len() as i64 > OPEN_RUN_CAP;
    let mut out = Vec::new();
    for id in ids.iter().take(OPEN_RUN_CAP as usize) {
        if out.len() as i64 >= limit {
            break;
        }
        // Not locked: a listing is an observation. A run that moved on between the two reads is simply not listed.
        let Some(run) = store.run_info(db, id).await.map_err(|_| failed("워크플로 조회 실패"))? else { continue };
        let rows = store.rows(db, id).await.map_err(|_| failed("보상 행 조회 실패"))?;
        if !begun(&rows) {
            continue;
        }
        let mut item = summary(&run, id, &rows);
        if wanted.as_deref().is_some_and(|wanted| item["state"] != wanted) {
            continue;
        }
        if let Some(head) = head(&rows) {
            item["head"] = json!({"step": head.step, "state": head.state.name(), "hold": head.hold, "error": head.error,
                "operation": head.decl.as_ref().map(|decl| decl.operation.clone())});
            item["compensationJob"] = json!(head.job_id);
            item["forwardJob"] = json!(head.step_job_id);
            if let Some(job) = evidence_job(head) {
                item["unsettledEffects"] = json!(i64::from(unsettled_effects(db, schema, job).await?));
            }
        }
        out.push(item);
    }
    Ok(Outcome::read(json!({"ok": true, "compensations": out, "truncated": truncated})))
}

async fn show(db: &impl GenericClient, schema: &str, store: &comp::Store, id: &str) -> Result<Outcome, Value> {
    let Some(run) = store.run_info(db, id).await.map_err(|_| failed("워크플로 조회 실패"))? else {
        return Err(error("COMPENSATION_NOT_FOUND", "그 id의 워크플로 run이 없음"));
    };
    let rows = store.rows(db, id).await.map_err(|_| failed("보상 행 조회 실패"))?;
    if rows.is_empty() {
        return Err(error("COMPENSATION_NOT_FOUND", "이 run에는 보상 단계가 없음"));
    }
    let resolved = db
        .query(
            &format!(
                "SELECT step,resolved_by,resolved_at::text,resolution FROM {schema}.{} WHERE run_id=$1::text::uuid AND resolved_by IS NOT NULL",
                comp::TABLE
            ),
            &[&id],
        )
        .await
        .map_err(|_| failed("보상 해결 기록 조회 실패"))?;
    let mut steps = Vec::with_capacity(rows.len());
    for row in &rows {
        let mut step = json!({
            "step": row.step, "ord": row.ord, "state": row.state.name(),
            "operation": row.decl.as_ref().map(|decl| decl.operation.clone()),
            "compensationJob": row.job_id, "forwardJob": row.step_job_id, "childState": row.child_state,
            "hold": row.hold, "error": row.error,
        });
        if let Some(found) = resolved.iter().find(|found| found.get::<_, String>(0) == row.step) {
            step["resolvedBy"] = json!(found.get::<_, String>(1));
            step["resolvedAt"] = json!(found.get::<_, Option<String>>(2));
            step["resolution"] = json!(found.get::<_, Option<String>>(3));
        }
        if !row.state.done()
            && let Some(job) = evidence_job(row)
        {
            step["unsettledEffects"] = json!(i64::from(unsettled_effects(db, schema, job).await?));
        }
        steps.push(step);
    }
    let mut result = summary(&run, id, &rows);
    result["ok"] = json!(true);
    result["steps"] = json!(steps);
    if let Some(next) = next_hint(id, &rows) {
        result["next"] = json!(next);
    }
    Ok(Outcome::read(result))
}

/// What the operator does next, by why the walk stopped.
fn next_hint(id: &str, rows: &[Row]) -> Option<String> {
    let CompPlan::Halted { step, halt } = comp::compensation_plan(rows) else { return None };
    let row = rows.iter().find(|row| row.step == step)?;
    Some(match halt {
        Halt::StepUnknown => format!(
            "forward step `{step}` has an unknown outcome: `aip service jobs effects settle --run {}` with the provider's evidence, then `aip service jobs compensation resume --id {id}` \
             (or `jobs retry --id {}` first when the undo needs the step's own output), or `waive --id {id} --step {step}`",
            row.step_job_id.as_deref().unwrap_or("<forward job>"),
            row.step_job_id.as_deref().unwrap_or("<forward job>"),
        ),
        Halt::CompensationUnknown => format!(
            "the undo job of `{step}` has an unknown outcome: `aip service jobs effects settle --run {}`, then `aip service jobs compensation resume --id {id}`, or `waive --id {id} --step {step}`",
            row.job_id.as_deref().unwrap_or("<compensating job>"),
        ),
        Halt::Failed => format!(
            "the undo of `{step}` failed: `aip service jobs compensation resume --id {id}` redrives the same job, or `waive --id {id} --step {step}` after handling it by hand"
        ),
        Halt::Held(_) => format!(
            "the run's principal can no longer authorize the undo: restore the principal and run `aip service jobs compensation resume --id {id}`, or `waive --id {id} --step {step}`"
        ),
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Decisions (pure, so every evidence case is a unit test)
// ---------------------------------------------------------------------------------------------------------------------

/// What an operator's evidence says about a forward step whose outcome was unknown.
#[derive(Debug, Default)]
struct Forward {
    /// State of the forward child job; `None` when the row is gone.
    state: Option<String>,
    unsettled: bool,
    /// The child's output when it finished and is still retained and within the carry limit.
    output: Option<Value>,
    /// The output already stored on the forward step instance (it finished before the run ended).
    step_output: Option<Value>,
    /// Effect keys whose latest settlement says the provider did the work / did not.
    applied: usize,
    not_applied: usize,
}

fn decide_step_unknown(step: &str, job: &str, reads_own: bool, forward: &Forward) -> Result<(StepResolution, String), Value> {
    let waive_hint = format!("`jobs compensation waive --step {step}` after handling it by hand");
    let Some(state) = forward.state.as_deref() else {
        return Err(error(
            "COMPENSATION_EVIDENCE_REQUIRED",
            &format!("전진 단계의 job {job}이 더는 없어 결과를 판정할 근거가 없음; provider에서 확인한 뒤 {waive_hint}"),
        ));
    };
    if forward.unsettled {
        return Err(error(
            "WIRE.EFFECT_UNKNOWN",
            &format!(
                "전진 단계의 job {job}에 결과를 모르는 외부 효과가 있음; `aip service jobs effects settle --run {job}`으로 provider 근거를 기록한 뒤 다시 실행"
            ),
        ));
    }
    match state {
        "QUEUED" | "RUNNING" | "CANCEL_REQUESTED" => {
            Err(error("COMPENSATION_EVIDENCE_REQUIRED", &format!("전진 단계의 job {job}이 아직 {state}; 끝난 뒤 다시 실행")))
        }
        "SUCCEEDED" => {
            let own = forward.output.clone().or_else(|| forward.step_output.clone());
            if reads_own && own.is_none() {
                return Err(error(
                    "COMPENSATION_OWN_OUTPUT_REQUIRED",
                    &format!("보상 입력이 이 단계의 출력을 읽는데 job {job}의 출력이 더는 없음; provider에서 확인한 뒤 {waive_hint}"),
                ));
            }
            Ok((StepResolution::Applied { own_output: own }, format!("evidence: forward job {job} SUCCEEDED after its effects were settled")))
        }
        "FAILED" | "CANCELLED" => {
            if forward.applied + forward.not_applied == 0 {
                return Err(error(
                    "COMPENSATION_EVIDENCE_REQUIRED",
                    &format!(
                        "전진 단계의 job {job}에 기록된 정산 근거가 없음; `aip service jobs effects history --run {job}`을 확인하고 필요하면 `effects settle`로 기록한 뒤 다시 실행"
                    ),
                ));
            }
            if forward.applied == 0 {
                return Ok((
                    StepResolution::NotApplied,
                    format!("evidence: forward job {job} {state}; {} effect(s) settled not-applied, none applied", forward.not_applied),
                ));
            }
            if reads_own && forward.step_output.is_none() {
                return Err(error(
                    "COMPENSATION_OWN_OUTPUT_REQUIRED",
                    &format!(
                        "provider가 작업을 적용했고(정산 APPLIED) 보상 입력이 이 단계의 출력을 읽지만 출력이 없음; `aip service jobs retry --id {job}`으로 job이 출력을 내게 한 뒤 다시 실행, \
                         출력을 만들 수 없으면 {waive_hint}"
                    ),
                ));
            }
            Ok((
                StepResolution::Applied { own_output: forward.step_output.clone() },
                format!("evidence: forward job {job} {state}; {} effect(s) settled applied, {} not-applied", forward.applied, forward.not_applied),
            ))
        }
        other => Err(failed(&format!("전진 단계 job의 알 수 없는 상태: {other}"))),
    }
}

/// What `resume` does with a `FAILED` or `UNKNOWN` compensating row.
#[derive(Debug, PartialEq)]
enum Undo {
    /// The child finished cleanly after its effect was settled: the undo is done.
    MarkSucceeded,
    /// The child failed: requeue the same job.
    Redrive,
    /// The child was already requeued by `jobs retry`: the row follows it again.
    MarkRunning,
    /// The row failed before its job existed: dispatch it again.
    ReDispatch,
    Refuse(&'static str, String),
}

fn decide_undo(row: &Row, unsettled: bool, payload_live: bool) -> Undo {
    let step = &row.step;
    let waive = format!("`jobs compensation waive --step {step}`로 손으로 처리했음을 기록해야 함");
    if unsettled {
        return Undo::Refuse(
            "WIRE.EFFECT_UNKNOWN",
            format!(
                "보상 job {}에 결과를 모르는 외부 효과가 있어 다시 보내지 않음; `aip service jobs effects settle --run {}`으로 근거를 기록한 뒤 다시 실행",
                row.job_id.as_deref().unwrap_or("?"),
                row.job_id.as_deref().unwrap_or("?")
            ),
        );
    }
    if row.job_id.is_none() {
        return if payload_live {
            Undo::ReDispatch
        } else {
            Undo::Refuse("COMPENSATION_NOT_REDRIVABLE", format!("입력·grant 보존 기간이 지나 보상 job을 만들 수 없음; {waive}"))
        };
    }
    match row.child_state.as_deref() {
        None => Undo::Refuse("COMPENSATION_NOT_REDRIVABLE", format!("보상 job의 기록이 더는 없음; {waive}")),
        Some("QUEUED" | "RUNNING" | "CANCEL_REQUESTED") => Undo::MarkRunning,
        Some("SUCCEEDED") => Undo::MarkSucceeded,
        Some("FAILED") => Undo::Redrive,
        Some(_) => Undo::Refuse("COMPENSATION_NOT_REDRIVABLE", format!("보상 job이 취소돼 재처리할 수 없음; {waive}")),
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------------------------------------

fn audit_detail(id: &str, step: &str, action: &str, operator: &str, row: &Row) -> Value {
    json!({"runId": id, "step": step, "action": action, "priorState": row.state.name(), "declaredOperator": operator,
           "compensationJob": row.job_id, "forwardJob": row.step_job_id})
}

#[allow(clippy::too_many_arguments)]
async fn resume(
    tx: &tokio_postgres::Transaction<'_>,
    config: &Config,
    schema: &str,
    infra: &str,
    store: &comp::Store,
    id: &str,
    operator: &str,
    reason: Option<&str>,
) -> Result<Outcome, Value> {
    let run = store
        .lock_run(tx, id)
        .await
        .map_err(|_| failed("워크플로 잠금 실패"))?
        .ok_or_else(|| error("COMPENSATION_NOT_FOUND", "그 id의 워크플로 run이 없음"))?;
    let rows = store.rows(tx, id).await.map_err(|_| failed("보상 행 조회 실패"))?;
    if rows.is_empty() || !begun(&rows) {
        return Err(error("COMPENSATION_NOT_FOUND", "이 run에는 시작된 보상이 없음(보상 단계가 없거나 워크플로가 아직 끝나지 않음)"));
    }
    let not_halted = |why: &str| error("COMPENSATION_NOT_HALTED", why);
    let (step, halt) = match comp::compensation_plan(&rows) {
        CompPlan::Done => return Err(not_halted("멈춘 단계가 없음: 모든 보상 단계가 끝났음")),
        CompPlan::Wait => return Err(not_halted("멈춘 단계가 없음: 보상 job이 실행 중이며 sweeper가 이어감")),
        CompPlan::Dispatch(step) => {
            // Due and unheld: the sweeper owns it. Waking only shortens the wait; it decides nothing.
            store.wake(tx, id).await.map_err(|_| failed("깨우기 실패"))?;
            let row = rows.iter().find(|row| row.step == step).ok_or_else(|| failed("head 단계 없음"))?;
            return Ok(written(&run, id, &step, "woken", row, operator, json!({"next": "sweeper가 곧 이어감"})));
        }
        CompPlan::Halted { step, halt } => (step, halt),
    };
    let row = rows.iter().find(|row| row.step == step).ok_or_else(|| failed("head 단계 없음"))?.clone();
    let changed_under_us = || not_halted("그 사이 단계 상태가 바뀜; `jobs compensation show`로 확인한 뒤 다시 실행");
    let note = |evidence: &str| match reason {
        Some(reason) => format!("{evidence}; operator: {reason}"),
        None => evidence.to_string(),
    };
    let (action, extra) = match halt {
        Halt::Held(_) => {
            if !store.release_hold(tx, id).await.map_err(|_| failed("hold 해제 실패"))? {
                return Err(changed_under_us());
            }
            ("hold_released", json!({"next": "principal이 여전히 무효면 sweeper가 다시 hold함"}))
        }
        Halt::StepUnknown => {
            let job = row.step_job_id.clone().ok_or_else(|| failed("전진 단계 job id가 기록되지 않음"))?;
            let reads_own = row.decl.as_ref().is_some_and(|decl| decl.step_reads().any(|read| read == row.step));
            let forward = gather_forward(tx, schema, infra, id, &row.step, &job).await?;
            let (resolution, evidence) = decide_step_unknown(&row.step, &job, reads_own, &forward)?;
            let applied = matches!(resolution, StepResolution::Applied { .. });
            if !store
                .resolve_step_unknown(tx, id, &row.step, &resolution, operator, &note(&evidence))
                .await
                .map_err(|_| failed("단계 판정 기록 실패"))?
            {
                return Err(changed_under_us());
            }
            (
                if applied { "step_settled_applied" } else { "step_settled_not_applied" },
                json!({"evidence": evidence, "next": if applied { "sweeper가 이 단계의 보상을 이어감" } else { "되돌릴 것이 없어 이 단계를 건너뜀" }}),
            )
        }
        Halt::Failed | Halt::CompensationUnknown => {
            let unsettled = match row.job_id.as_deref() {
                Some(job) => unsettled_effects(tx, schema, job).await?,
                None => false,
            };
            match decide_undo(&row, unsettled, run.payload_live) {
                Undo::Refuse(code, message) => return Err(error(code, &message)),
                Undo::MarkSucceeded => {
                    if !store.mark(tx, id, &row.step, &[row.state], CompState::Succeeded, None).await.map_err(|_| failed("단계 기록 실패"))? {
                        return Err(changed_under_us());
                    }
                    store.wake(tx, id).await.map_err(|_| failed("깨우기 실패"))?;
                    store.finalize(tx, id).await.map_err(|_| failed("결과 보존 복원 실패"))?;
                    ("marked_succeeded", json!({"next": "보상 job이 정산 뒤 정상 종료했음"}))
                }
                Undo::MarkRunning => {
                    if !store.mark(tx, id, &row.step, &[row.state], CompState::Dispatched, None).await.map_err(|_| failed("단계 기록 실패"))? {
                        return Err(changed_under_us());
                    }
                    store.wake(tx, id).await.map_err(|_| failed("깨우기 실패"))?;
                    ("following_retried_job", json!({"next": "이미 재처리된 같은 job을 sweeper가 따라감"}))
                }
                Undo::ReDispatch => {
                    if !store.retry_dispatch(tx, id, &row.step).await.map_err(|_| failed("재전달 기록 실패"))? {
                        return Err(changed_under_us());
                    }
                    ("re_dispatched", json!({"next": "sweeper가 보상 job을 새로 만듦(이 단계의 job은 아직 없었음)"}))
                }
                Undo::Redrive => {
                    let job = row.job_id.clone().ok_or_else(|| failed("보상 job id 없음"))?;
                    let jobs = aip_execution::Store::new(schema).map_err(|_| failed("schema 이름 오류"))?;
                    // Same lock order as `jobs retry`: the job row before its journal.
                    let operation: String = tx
                        .query_opt(&format!("SELECT operation FROM {schema}.aip_jobs WHERE id=$1::text::uuid FOR UPDATE"), &[&job])
                        .await
                        .map_err(|_| failed("job 잠금 실패"))?
                        .ok_or_else(|| error("COMPENSATION_NOT_REDRIVABLE", "보상 job의 기록이 더는 없음"))?
                        .try_get(0)
                        .map_err(|_| failed("job operation 조회 실패"))?;
                    let facts =
                        deployed::read(tx, schema, true, deployed::Caller { code: "COMPENSATION_COMMAND_FAILED", unreadable: "배포 정의 조회 실패" })
                            .await?;
                    let policies = triggers::build_job_backoffs(&config.job_policies).map_err(|message| error("JOB_POLICY_CONFIG", message))?;
                    let policy = policies.get(&operation).copied().unwrap_or_default();
                    let waive = format!("`jobs compensation waive --step {}`로 손으로 처리했음을 기록해야 함", row.step);
                    match jobs
                        .redrive_with_backoff(tx, &job, &spike_v1_fixture::digest(&facts), policy)
                        .await
                        .map_err(|_| failed("보상 job 재처리 실패"))?
                    {
                        aip_execution::Redrive::Queued => {}
                        aip_execution::Redrive::NotFound => {
                            return Err(error("COMPENSATION_NOT_REDRIVABLE", &format!("보상 job의 기록이 더는 없음; {waive}")));
                        }
                        aip_execution::Redrive::NotFailed => {
                            return Err(error("JOB_NOT_FAILED", &format!("FAILED 상태의 보상 job만 재처리할 수 있음; {waive}")));
                        }
                        aip_execution::Redrive::Expired => {
                            return Err(error("JOB_EXPIRED", &format!("입력 보존 기간이 지나 보상 job을 재처리할 수 없음; {waive}")));
                        }
                        aip_execution::Redrive::DeploymentChanged => {
                            return Err(error("WIRE.DEPLOYMENT_CHANGED", &format!("다른 배포에서 만든 보상 job이라 재처리할 수 없음; {waive}")));
                        }
                        aip_execution::Redrive::UnresolvedEffect => {
                            return Err(error(
                                "WIRE.EFFECT_UNKNOWN",
                                "보상 job에 결과를 모르는 효과가 남아 있음; 먼저 `jobs effects settle --run <보상 job>`",
                            ));
                        }
                    }
                    if !store.mark(tx, id, &row.step, &[row.state], CompState::Dispatched, None).await.map_err(|_| failed("단계 기록 실패"))? {
                        return Err(changed_under_us());
                    }
                    store.wake(tx, id).await.map_err(|_| failed("깨우기 실패"))?;
                    ("redriven", json!({"next": "같은 보상 job을 다시 큐에 넣음(효과 journal은 재생, 재전송 없음)"}))
                }
            }
        }
    };
    Ok(written(&run, id, &row.step, action, &row, operator, extra))
}

fn written(run: &comp::LockedRun, id: &str, step: &str, action: &str, row: &Row, operator: &str, extra: Value) -> Outcome {
    let mut result = json!({"ok": true, "runId": id, "operation": run.operation, "step": step, "action": action, "priorState": row.state.name()});
    if let (Some(object), Value::Object(extra)) = (result.as_object_mut(), extra) {
        object.extend(extra);
    }
    Outcome { result, audit: Some(("$compensation.resume", id.to_string(), audit_detail(id, step, action, operator, row))) }
}

async fn waive(
    tx: &tokio_postgres::Transaction<'_>,
    store: &comp::Store,
    id: &str,
    step: &str,
    operator: &str,
    reason: &str,
) -> Result<Outcome, Value> {
    let run = store
        .lock_run(tx, id)
        .await
        .map_err(|_| failed("워크플로 잠금 실패"))?
        .ok_or_else(|| error("COMPENSATION_NOT_FOUND", "그 id의 워크플로 run이 없음"))?;
    let rows = store.rows(tx, id).await.map_err(|_| failed("보상 행 조회 실패"))?;
    let Some(row) = rows.iter().find(|row| row.step == step) else {
        return Err(error("COMPENSATION_NOT_FOUND", &format!("이 run에 보상 단계 `{step}`가 없음")));
    };
    if !store.waive(tx, id, step, operator, reason).await.map_err(|_| failed("waive 기록 실패"))? {
        let why = match row.state {
            CompState::Dispatched => "보상 job이 실행 중이라 waive할 수 없음(끝나거나 실패한 뒤 다시)".to_string(),
            CompState::Pending => "아직 멈추지 않은 단계(보상 job을 보내는 중)라 waive할 수 없음".to_string(),
            state => format!("{} 상태의 단계는 waive할 수 없음(FAILED·UNKNOWN·STEP_UNKNOWN 또는 principal hold로 멈춘 단계만)", state.name()),
        };
        return Err(error("COMPENSATION_NOT_WAIVABLE", &why));
    }
    let mut result = json!({"ok": true, "runId": id, "operation": run.operation, "step": step, "action": "waived", "priorState": row.state.name()});
    if matches!(row.state, CompState::Unknown | CompState::StepUnknown) {
        result["note"] = json!("불확실한 효과는 journal에 그대로 남아 `jobs effects list`에 계속 보임");
    }
    Ok(Outcome { result, audit: Some(("$compensation.waive", id.to_string(), audit_detail(id, step, "waived", operator, row))) })
}

/// The forward child's state, unresolved effects, output and the latest settlement per effect key. Read-only.
async fn gather_forward(db: &impl GenericClient, schema: &str, infra: &str, run: &str, step: &str, job: &str) -> Result<Forward, Value> {
    let child = db
        .query_opt(
            &format!("SELECT state,CASE WHEN result_expires_at>clock_timestamp() THEN output END FROM {schema}.aip_jobs WHERE id=$1::text::uuid"),
            &[&job],
        )
        .await
        .map_err(|_| failed("전진 단계 job 조회 실패"))?;
    let mut forward = Forward::default();
    let Some(child) = child else { return Ok(forward) };
    forward.state = Some(child.try_get(0).map_err(|_| failed("전진 단계 job 조회 결과 오류"))?);
    let carried = |output: Option<Value>| {
        output.filter(|output| serde_json::to_vec(output).is_ok_and(|bytes| bytes.len() <= aip_execution::workflow::MAX_STEP_OUTPUT_BYTES))
    };
    forward.output = carried(child.try_get(1).map_err(|_| failed("전진 단계 job 출력 조회 결과 오류"))?);
    forward.unsettled = unsettled_effects(db, schema, job).await?;
    forward.step_output = carried(
        db.query_opt(
            &format!("SELECT output FROM {schema}.aip_workflow_steps WHERE run_id=$1::text::uuid AND step=$2 AND idx=0 AND state='SUCCEEDED'"),
            &[&run, &step],
        )
        .await
        .map_err(|_| failed("단계 출력 조회 실패"))?
        .and_then(|row| row.get::<_, Option<Value>>(0)),
    );
    // The ledger is installed on first use of `effects settle`; without it there is simply no evidence.
    let ledger: bool = db
        .query_one("SELECT to_regclass($1) IS NOT NULL", &[&format!("{infra}.aip_effect_settlements")])
        .await
        .and_then(|row| row.try_get(0))
        .map_err(|_| failed("정산 기록 테이블 확인 실패"))?;
    if ledger {
        let rows = db
            .query(
                &format!(
                    "SELECT outcome FROM (SELECT DISTINCT ON (effect_key) outcome FROM {infra}.aip_effect_settlements \
                     WHERE run_id=$1::text::uuid ORDER BY effect_key,id DESC) latest"
                ),
                &[&job],
            )
            .await
            .map_err(|_| failed("정산 기록 조회 실패"))?;
        for row in rows {
            match row.try_get::<_, String>(0).map_err(|_| failed("정산 기록 형식 오류"))?.as_str() {
                "APPLIED" => forward.applied += 1,
                _ => forward.not_applied += 1,
            }
        }
    }
    Ok(forward)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn forward(state: &str) -> Forward {
        Forward { state: Some(state.into()), ..Forward::default() }
    }

    fn code(result: Result<(StepResolution, String), Value>) -> String {
        result.unwrap_err()["code"].as_str().unwrap().to_string()
    }

    #[test]
    fn a_missing_or_unsettled_forward_job_is_never_guessed() {
        assert_eq!(code(decide_step_unknown("reserve", "j", false, &Forward::default())), "COMPENSATION_EVIDENCE_REQUIRED");
        assert_eq!(code(decide_step_unknown("reserve", "j", false, &Forward { unsettled: true, ..forward("FAILED") })), "WIRE.EFFECT_UNKNOWN");
        for running in ["QUEUED", "RUNNING", "CANCEL_REQUESTED"] {
            assert_eq!(code(decide_step_unknown("reserve", "j", false, &forward(running))), "COMPENSATION_EVIDENCE_REQUIRED", "{running}");
        }
    }

    #[test]
    fn a_failed_forward_job_needs_a_settlement_and_only_an_applied_one_is_undone() {
        assert_eq!(code(decide_step_unknown("reserve", "j", false, &forward("FAILED"))), "COMPENSATION_EVIDENCE_REQUIRED");
        let (resolution, _) = decide_step_unknown("reserve", "j", false, &Forward { not_applied: 2, ..forward("FAILED") }).unwrap();
        assert_eq!(resolution, StepResolution::NotApplied);
        let (resolution, _) = decide_step_unknown("reserve", "j", false, &Forward { applied: 1, not_applied: 1, ..forward("CANCELLED") }).unwrap();
        assert_eq!(resolution, StepResolution::Applied { own_output: None });
    }

    #[test]
    fn an_applied_step_whose_undo_reads_its_own_output_is_refused_with_the_retry_guidance() {
        let refused = decide_step_unknown("charge", "job-1", true, &Forward { applied: 1, ..forward("FAILED") }).unwrap_err();
        assert_eq!(refused["code"], "COMPENSATION_OWN_OUTPUT_REQUIRED");
        assert!(refused["message"].as_str().unwrap().contains("jobs retry --id job-1"), "{refused}");
    }

    #[test]
    fn a_succeeded_forward_job_supplies_its_output_and_a_vanished_output_is_refused_only_when_it_is_read() {
        let with = Forward { output: Some(json!({"id": "ch_1"})), ..forward("SUCCEEDED") };
        let (resolution, _) = decide_step_unknown("charge", "j", true, &with).unwrap();
        assert_eq!(resolution, StepResolution::Applied { own_output: Some(json!({"id": "ch_1"})) });
        assert_eq!(code(decide_step_unknown("charge", "j", true, &forward("SUCCEEDED"))), "COMPENSATION_OWN_OUTPUT_REQUIRED");
        let (resolution, _) = decide_step_unknown("charge", "j", false, &forward("SUCCEEDED")).unwrap();
        assert_eq!(resolution, StepResolution::Applied { own_output: None });
        // A step that had finished before the run ended keeps its stored output.
        let stored = Forward { step_output: Some(json!({"id": "ch_2"})), ..forward("SUCCEEDED") };
        assert_eq!(decide_step_unknown("charge", "j", true, &stored).unwrap().0, StepResolution::Applied { own_output: Some(json!({"id": "ch_2"})) });
    }

    fn row(state: CompState, job: Option<&str>, child: Option<&str>) -> Row {
        Row {
            step: "charge".into(),
            ord: 1,
            decl: None,
            state,
            job_id: job.map(Into::into),
            step_job_id: None,
            own_output: None,
            error: None,
            hold: None,
            child_state: child.map(Into::into),
            child_error: None,
        }
    }

    #[test]
    fn a_stopped_undo_is_redriven_followed_completed_or_handed_to_the_operator() {
        let failed = |child| decide_undo(&row(CompState::Failed, Some("j"), child), false, true);
        assert_eq!(failed(Some("FAILED")), Undo::Redrive);
        assert_eq!(failed(Some("QUEUED")), Undo::MarkRunning);
        assert_eq!(failed(Some("RUNNING")), Undo::MarkRunning);
        assert_eq!(decide_undo(&row(CompState::Unknown, Some("j"), Some("SUCCEEDED")), false, true), Undo::MarkSucceeded);
        assert!(matches!(failed(Some("CANCELLED")), Undo::Refuse("COMPENSATION_NOT_REDRIVABLE", _)));
        assert!(matches!(failed(None), Undo::Refuse("COMPENSATION_NOT_REDRIVABLE", _)));
        assert!(matches!(decide_undo(&row(CompState::Unknown, Some("j"), Some("FAILED")), true, true), Undo::Refuse("WIRE.EFFECT_UNKNOWN", _)));
        // No job yet: the row is dispatched again, never a second job for a step that has one.
        assert_eq!(decide_undo(&row(CompState::Failed, None, None), false, true), Undo::ReDispatch);
        assert!(matches!(decide_undo(&row(CompState::Failed, None, None), false, false), Undo::Refuse("COMPENSATION_NOT_REDRIVABLE", _)));
    }
}
