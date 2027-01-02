use crate::job_spans::{effect_span_data, job_span_data, provider_span_data};
use crate::{auth::DurablePrincipal, server::Runtime};
use aip_execution::{Lease, NewRun, Store};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use spike_v2_read::{
    id_wire::IdWire,
    plan::{Caller, Reject},
};
use std::{sync::Arc, time::Duration};
use tokio_postgres::{types::ToSql, Client, GenericClient};

mod workflows;

type Result<T> = std::result::Result<T, &'static str>;
/// Schedules are evaluated at least this often; replays of an already enqueued slot are cheap.
const SCHEDULE_TICK: Duration = Duration::from_secs(5);
const OUTBOX_TICK: Duration = Duration::from_secs(1);
const MESSAGES_PER_TICK: usize = 50;
const MESSAGE_LEASE_MS: i64 = 30_000;
/// How long consecutive heartbeats may fail before a running job is stopped. Well inside the 30s lease.
const HEARTBEAT_OUTAGE_TOLERANCE: Duration = Duration::from_secs(12);

async fn bounded_heartbeat(deadline: tokio::time::Instant, beat: impl std::future::Future<Output = Result<()>>) -> Result<()> {
    tokio::time::timeout_at(deadline, beat).await.unwrap_or(Err("WIRE.DB_UNAVAILABLE"))
}

tokio::task_local! {
    static REQUEST_CONFLICT: std::cell::Cell<bool>;
    static REQUEST_ROLLED_BACK: std::cell::Cell<bool>;
}

/// Record a typed pre-commit transaction conflict without changing the wire
/// error contract for callers that do not own the transaction.
pub(crate) fn request_conflict() -> &'static str {
    let _ = REQUEST_CONFLICT.try_with(|cell| cell.set(true));
    "WIRE.DB_UNAVAILABLE"
}

pub(crate) fn db_error<T: 'static>(error: T) -> &'static str {
    let conflict = (&error as &dyn std::any::Any).downcast_ref::<tokio_postgres::Error>().and_then(tokio_postgres::Error::code).is_some_and(|code| {
        matches!(*code, tokio_postgres::error::SqlState::T_R_SERIALIZATION_FAILURE | tokio_postgres::error::SqlState::T_R_DEADLOCK_DETECTED)
    });
    if conflict {
        return request_conflict();
    }
    let _ = REQUEST_CONFLICT.try_with(|cell| cell.set(false));
    "WIRE.DB_UNAVAILABLE"
}

fn retryable_request(path: &str, code: &str, confirmed: bool, attempt: u32) -> bool {
    matches!(path, "/jobs/enqueue" | "/jobs/cancel" | "/messages/enqueue") && code == "WIRE.DB_UNAVAILABLE" && confirmed && attempt < 5
}

async fn retry_request<C: Sync>(
    db: &mut Client,
    path: &str,
    context: &C,
    mut request: impl for<'a> FnMut(&'a mut Client, &'a C) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value>> + Send + 'a>>,
) -> Result<Value> {
    let mut attempt = 0u32;
    loop {
        let (outcome, confirmed) = REQUEST_CONFLICT
            .scope(
                std::cell::Cell::new(false),
                REQUEST_ROLLED_BACK.scope(std::cell::Cell::new(false), async {
                    let outcome = request(db, context).await;
                    let confirmed = REQUEST_CONFLICT.with(std::cell::Cell::get) && REQUEST_ROLLED_BACK.with(std::cell::Cell::get);
                    (outcome, confirmed)
                }),
            )
            .await;
        match outcome {
            Err(code) if retryable_request(path, code, confirmed, attempt) => {
                attempt += 1;
                let jitter = u64::from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos()) % 9);
                tokio::time::sleep(Duration::from_millis(5 * u64::from(attempt) + jitter)).await;
            }
            other => return other,
        }
    }
}

/// The managed admission quotas count current rows under their per-owner
/// advisory lock. Explicitly begin READ COMMITTED before principal/policy
/// queries, so a DSN's REPEATABLE READ default cannot retain an older
/// snapshot across that lock wait. Worker data effects select their own
/// isolation separately; do not apply this to ordinary read snapshots.
async fn begin_managed_admission(db: &mut Client) -> Result<tokio_postgres::Transaction<'_>> {
    db.build_transaction().isolation_level(tokio_postgres::IsolationLevel::ReadCommitted).start().await.map_err(db_error)
}

async fn finish_request(tx: tokio_postgres::Transaction<'_>, response: Result<Value>) -> Result<Value> {
    match response {
        Ok(value) => {
            // A failed or unknown COMMIT can never authorize another attempt.
            let _ = REQUEST_CONFLICT.try_with(|cell| cell.set(false));
            commit_request(tx).await?;
            Ok(value)
        }
        Err(code) => {
            let confirmed = tx.rollback().await.is_ok();
            let _ = REQUEST_ROLLED_BACK.try_with(|cell| cell.set(confirmed));
            Err(code)
        }
    }
}
/// 쓰기 요청(job 접수·파일·메시지)의 COMMIT 한 번. 이 요청의 결과는 호출자에게 그대로 간다.
/// COMMIT이 나가지 못했으면 커밋된 것이 없어 DB_UNAVAILABLE이다. 보낸 뒤의 연결 끊김·해석 불가 응답은 COMMIT_UNKNOWN이다.
/// 서버가 SQLSTATE와 함께 거절한 COMMIT도 기존대로 COMMIT_UNKNOWN으로 낸다(보수적. 넓히지도 좁히지도 않았다).
async fn commit_request(tx: tokio_postgres::Transaction<'_>) -> Result<()> {
    use spike_v3_write::CommitFailure;
    match spike_v3_write::send_commit(tx, || ()).await {
        Ok(()) => Ok(()),
        Err(CommitFailure::NotSent) => Err("WIRE.DB_UNAVAILABLE"),
        Err(CommitFailure::Unknown | CommitFailure::Rejected(_)) => Err("WIRE.COMMIT_UNKNOWN"),
    }
}
/// managed effect(데이터 apply·파일·이벤트·메시지)가 journal과 함께 커밋하는 COMMIT 한 번.
/// COMMIT을 보낸 뒤 연결이 끊기거나 응답을 해석할 수 없으면 쓰기가 커밋됐을 수 있다. 확장 오류로 뭉개지 않고 COMMIT_UNKNOWN으로 낸다.
/// COMMIT이 나가지 못했거나 서버가 거절한 경우는 기존대로 DB_UNAVAILABLE이다.
async fn commit_effect(tx: tokio_postgres::Transaction<'_>) -> Result<()> {
    use spike_v3_write::CommitFailure;
    match spike_v3_write::send_commit(tx, || ()).await {
        Ok(()) => Ok(()),
        Err(CommitFailure::Unknown) => Err("WIRE.COMMIT_UNKNOWN"),
        Err(CommitFailure::NotSent | CommitFailure::Rejected(_)) => Err("WIRE.DB_UNAVAILABLE"),
    }
}
fn step_error(code: &str) -> &'static str {
    match code {
        "WIRE.ACCESS_NOT_DECLARED" => "WIRE.ACCESS_NOT_DECLARED",
        "WIRE.COST_EXCEEDED" => "WIRE.COST_EXCEEDED",
        "WIRE.LEASE_LOST" => "WIRE.LEASE_LOST",
        // These trusted-host lifecycle failures must survive nested job replay.
        "WIRE.UNAUTHENTICATED" => "WIRE.UNAUTHENTICATED",
        "WIRE.DEPLOYMENT_CHANGED" => "WIRE.DEPLOYMENT_CHANGED",
        "WIRE.IMPLEMENTATION_CHANGED" => "WIRE.IMPLEMENTATION_CHANGED",
        "WIRE.WORKER_FAILED" => "WIRE.WORKER_FAILED",
        "WIRE.EFFECT_UNKNOWN" => "WIRE.EFFECT_UNKNOWN",
        "WIRE.COMMIT_UNKNOWN" => "WIRE.COMMIT_UNKNOWN",
        "WIRE.DB_UNAVAILABLE" => "WIRE.DB_UNAVAILABLE",
        "WIRE.IDEMPOTENCY_MISMATCH" => "WIRE.IDEMPOTENCY_MISMATCH",
        "WIRE.BAD_VALUE" => "WIRE.BAD_VALUE",
        _ => "WIRE.STEP_FAILED",
    }
}
/// Business outcomes of data capabilities stay distinguishable so an extension can branch or compensate.
pub(crate) fn data_error(code: &str) -> &'static str {
    match code {
        "WIRE.ACCESS_DENIED" => "WIRE.ACCESS_DENIED",
        "WIRE.EXTENSION_REJECTED" => "WIRE.EXTENSION_REJECTED",
        "WIRE.RULE_REFUSED" => "WIRE.RULE_REFUSED",
        "WIRE.NOT_FOUND" => "WIRE.NOT_FOUND",
        "WIRE.INVALID_STATE" => "WIRE.INVALID_STATE",
        "WIRE.CHECK_FAILED" => "WIRE.CHECK_FAILED",
        "WIRE.DUPLICATE_TARGET" => "WIRE.DUPLICATE_TARGET",
        "WIRE.CONFLICT" => "WIRE.CONFLICT",
        "WIRE.ALREADY_EXISTS" => "WIRE.ALREADY_EXISTS",
        "WIRE.INVARIANT_VIOLATED" => "WIRE.INVARIANT_VIOLATED",
        "WIRE.DEADLINE_EXCEEDED" => "WIRE.DEADLINE_EXCEEDED",
        "WIRE.NOT_EXPOSED" => "WIRE.NOT_EXPOSED",
        "WIRE.OUTPUT_TOO_LARGE" => "WIRE.OUTPUT_TOO_LARGE",
        "WIRE.OUTPUT_INVALID" => "WIRE.OUTPUT_INVALID",
        "WIRE.FORBIDDEN" => "WIRE.FORBIDDEN",
        "WIRE.CONSENT_REQUIRED" => "WIRE.CONSENT_REQUIRED",
        "WIRE.MISSING_TARGET" => "WIRE.MISSING_TARGET",
        "WIRE.TARGET_NOT_ALLOWED" => "WIRE.TARGET_NOT_ALLOWED",
        "WIRE.EFFECT_TARGET_MISSING" => "WIRE.EFFECT_TARGET_MISSING",
        "WIRE.NOT_SAME_SCOPE" => "WIRE.NOT_SAME_SCOPE",
        "WIRE.BULK_LIMIT" => "WIRE.BULK_LIMIT",
        "WIRE.ROWS_EXCEEDED" => "WIRE.ROWS_EXCEEDED",
        "WIRE.DUPLICATE" => "WIRE.DUPLICATE",
        "WIRE.BAD_REQUEST" => "WIRE.BAD_REQUEST",
        "WIRE.UNKNOWN_KEY" => "WIRE.UNKNOWN_KEY",
        "WIRE.FIELD_NOT_EXPOSED" => "WIRE.FIELD_NOT_EXPOSED",
        "WIRE.UNSUPPORTED" => "WIRE.UNSUPPORTED",
        "WIRE.ADAPTER_UNSUPPORTED" => "WIRE.ADAPTER_UNSUPPORTED",
        "WIRE.ENCRYPTION_UNAVAILABLE" => "WIRE.ENCRYPTION_UNAVAILABLE",
        "WIRE.ENCRYPTION_CORRUPTED" => "WIRE.ENCRYPTION_CORRUPTED",
        "WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE" => "WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE",
        code => step_error(code),
    }
}
/// A known malformed child output is a failed step, not an aggregate/host invariant.
pub(crate) fn nested_error(code: &str) -> &'static str {
    match code {
        "WIRE.OUTPUT_INVALID" => "WIRE.STEP_FAILED",
        code => data_error(code),
    }
}
fn store_error(e: aip_execution::Error) -> &'static str {
    match e {
        aip_execution::Error::IdempotencyConflict => "WIRE.IDEMPOTENCY_MISMATCH",
        aip_execution::Error::InvalidRun => "WIRE.BAD_VALUE",
        // The input is too large once serialised; no retry will change that, so it must not look like a database outage.
        aip_execution::Error::PayloadTooLarge => "WIRE.PAYLOAD_TOO_LARGE",
        aip_execution::Error::SnapshotConflict | aip_execution::Error::DeadlockConflict => request_conflict(),
        _ => db_error(()),
    }
}
pub(crate) fn enabled(facts: &Value) -> bool {
    spike_v1_fixture::jobs::declares_jobs(facts)
}
fn declares_message_access(facts: &Value) -> bool {
    spike_v1_fixture::jobs::job_holds_domain(facts, "messages.")
}
fn should_cleanup_messages(messaging_enabled: bool, facts: &Value) -> bool {
    messaging_enabled && declares_message_access(facts)
}
fn policy(rt: &Runtime, operation: &str) -> crate::triggers::JobPolicy {
    rt.infrastructure.job_policies.get(operation).copied().unwrap_or_default()
}

fn backoff(rt: &Runtime, operation: &str) -> aip_execution::job_backoff::BackoffPolicy {
    rt.infrastructure.job_backoffs.get(operation).copied().unwrap_or_default()
}

/// Infrastructure failures always retry. Extension failures retry only when the extension asked for it
/// (`WIRE.RETRY_LATER`), the provider answered with a status the integration declared retryable
/// (`WIRE.INTEGRATION_RETRY_STATUS`, D-8b, produced only for an integration that opted in) or the operator opted the job into retrying uncaught errors. Contract, permission,
/// cost and uncertain-effect errors never retry because another attempt would not change them.
fn retryable(rt: &Runtime, operation: &str, code: &str) -> bool {
    matches!(code, "WIRE.WORKER_FAILED" | "WIRE.DB_UNAVAILABLE" | "WIRE.RETRY_LATER" | "WIRE.INTEGRATION_RETRY_STATUS")
        || (code == "WIRE.EXTENSION_ERROR" && policy(rt, operation).retry_uncaught)
}

async fn run_has_unsettled_effect(db: &impl GenericClient, s: &str, id: &str, owner: &str) -> Result<bool> {
    let row = db.query_one(
        &format!("SELECT EXISTS(SELECT 1 FROM {s}.aip_effects e JOIN {s}.aip_jobs j ON j.id=e.run_id WHERE e.run_id=$1::text::uuid AND j.owner=$2 AND {})", crate::relational_jobs::PG_UNSETTLED_EFFECT),
        &[&id, &owner],
    ).await.map_err(db_error)?;
    // An unreadable predicate must never be interpreted as no pending effect.
    row.try_get(0).map_err(db_error)
}

async fn persist_unconfirmed_cancel(db: &impl GenericClient, s: &str, id: &str, owner: &str) -> Result<()> {
    let changed = db.execute(
        &format!("UPDATE {s}.aip_jobs SET state='FAILED',error='WIRE.CANCELLATION_UNCONFIRMED' WHERE id=$1::text::uuid AND owner=$2 AND state='CANCELLED'"),
        &[&id, &owner],
    ).await.map_err(db_error)?;
    if changed != 1 {
        return Err("WIRE.DB_UNAVAILABLE");
    }
    Ok(())
}

fn schema(rt: &Runtime) -> Result<&str> {
    rt.deployment.as_ref().map(|f| f.schema.as_str()).ok_or("WIRE.NOT_AVAILABLE")
}
pub(crate) fn owner(g: &DurablePrincipal) -> String {
    // The revocation floor is deliberately left out: after revoke and re-bind the same person owns the same files and jobs.
    // The fixed 0 keeps the digest of a never-revoked principal, which is what existing stored data used.
    // SEC-02: under an active tenant every durable object of the principal belongs to that tenant only.
    spike_v3_write::tenant_ctx::bind_owner(spike_v1_fixture::digest(&json!([g.issuer, g.subject, g.actor_id, 0])))
}
async fn connect(rt: &Runtime) -> Result<crate::pool::PooledConnection> {
    rt.db_pool.as_ref().ok_or("WIRE.DB_UNAVAILABLE")?.acquire().await.map_err(db_error)
}

pub(crate) fn bundle(rt: &Runtime) -> Result<String> {
    let config = rt.extensions.as_ref().ok_or("WIRE.NOT_AVAILABLE")?;
    let files = crate::relational_jobs::extension_file_digests(&config.dir)?;
    Ok(spike_v1_fixture::digest(&json!([
        crate::relational_jobs::MANAGED_EXECUTION_SALT,
        format!("{:?}", config.lang),
        spike_v4_worker::worker_abi_digest(),
        files,
        rt.broker.as_ref().map(|b| b.fingerprint()),
        format!("{:?}", rt.infrastructure.worker_launch.isolation),
        rt.infrastructure.worker_launch.runtime_executable,
        rt.infrastructure.worker_launch.read_only_paths,
        rt.infrastructure.worker_launch.environment.iter().collect::<std::collections::BTreeMap<_, _>>(),
        rt.infrastructure.worker_launch.cgroup_root,
        rt.infrastructure.worker_launch.resource_limits.map(|limits| json!({
            "memoryBytes": limits.memory_bytes,
            "pidsMax": limits.pids_max,
            "cpuQuotaMicros": limits.cpu_quota_micros,
            "cpuPeriodMicros": limits.cpu_period_micros
        }))
    ])))
}

async fn guard(db: &tokio_postgres::Transaction<'_>, rt: &Runtime, grant: &DurablePrincipal) -> Result<()> {
    let fence = rt.deployment.as_ref().ok_or("WIRE.NOT_AVAILABLE")?;
    match tokio::time::timeout(
        crate::server::DB_PREFLIGHT_TIMEOUT,
        rt.authenticator.as_ref().ok_or("WIRE.UNAUTHENTICATED")?.verify_durable_in(grant, db),
    )
    .await
    {
        Ok(Ok(())) => {}
        Ok(Err(crate::auth::AuthError::Unavailable)) | Err(_) => return Err("WIRE.DB_UNAVAILABLE"),
        _ => return Err("WIRE.UNAUTHENTICATED"),
    }
    db.batch_execute("SET LOCAL lock_timeout='2s'; SET LOCAL statement_timeout='5s'").await.map_err(db_error)?;
    db.query_one("SELECT pg_advisory_xact_lock_shared(1095323725,hashtext($1))", &[&fence.schema]).await.map_err(db_error)?;
    let marker = db
        .query_opt(&format!("SELECT facts_digest,facts FROM {}.aip_migrate_meta WHERE singleton=true FOR SHARE", fence.schema), &[])
        .await
        .map_err(db_error)?;
    let marker = marker.ok_or("WIRE.DEPLOYMENT_CHANGED")?;
    if marker.try_get::<_, String>(0).map_err(db_error)? != fence.expected_digest {
        return Err("WIRE.DEPLOYMENT_CHANGED");
    }
    let facts: Value = marker.try_get(1).map_err(db_error)?;
    if !spike_v2_read::external::matches(db, &facts).await.map_err(db_error)? {
        return Err("WIRE.DEPLOYMENT_CHANGED");
    }
    let row = db
        .query_opt(
            &format!("SELECT actor_id,enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 FOR SHARE", fence.schema),
            &[&grant.issuer, &grant.subject],
        )
        .await
        .map_err(db_error)?;
    let row = row.ok_or("WIRE.UNAUTHENTICATED")?;
    let actor: i64 = row.try_get(0).map_err(db_error)?;
    let enabled: bool = row.try_get(1).map_err(db_error)?;
    let min_iat: i64 = row.try_get(2).map_err(db_error)?;
    if !grant.matches_binding(actor, enabled, min_iat) {
        return Err("WIRE.UNAUTHENTICATED");
    }
    Ok(())
}
async fn authorize(db: &impl GenericClient, facts: &Value, name: &str, input: &Value, actor: i64, wire: IdWire) -> Result<Caller> {
    let now = db.query_one("SELECT clock_timestamp()::text", &[]).await.map_err(db_error)?.try_get(0).map_err(db_error)?;
    let caller = Caller { actor_id: Some(actor), now };
    let plan = spike_v2_read::plan::plan_operation_authorization(facts, name, input, &caller, wire).map_err(|e| e.code)?;
    let params: Vec<&(dyn ToSql + Sync)> = plan.params.iter().map(|p| p as _).collect();
    if !db.query_one(&plan.sql, &params).await.map_err(db_error)?.try_get::<_, bool>(0).map_err(db_error)? {
        return Err("WIRE.ACCESS_DENIED");
    }
    Ok(caller)
}
async fn authorize_chain(
    db: &impl GenericClient,
    facts: &Value,
    root: &str,
    root_input: &Value,
    nested: &[(String, Value)],
    actor: i64,
    wire: IdWire,
) -> Result<Caller> {
    let mut caller = authorize(db, facts, root, root_input, actor, wire).await?;
    for (operation, input) in nested {
        caller = authorize(db, facts, operation, input, actor, wire).await?;
    }
    Ok(caller)
}

async fn locked_lease(db: &impl GenericClient, rt: &Runtime, lease: &Lease) -> Result<()> {
    lock_running_lease(db, schema(rt)?, lease).await
}

async fn lock_running_lease(db: &impl GenericClient, s: &str, lease: &Lease) -> Result<()> {
    // The effect fence must bind the same owner as heartbeat and settlement.
    db.query_opt(&format!("SELECT id FROM {s}.aip_jobs WHERE id=$1 AND lease_epoch=$2 AND lease_owner=$3 AND owner=$4 AND state='RUNNING' AND lease_until>clock_timestamp() AND attempt_deadline>clock_timestamp() AND run_deadline>clock_timestamp() FOR UPDATE"),&[&lease.run_id,&lease.epoch,&lease.worker,&lease.owner]).await.map_err(db_error)?.ok_or("WIRE.LEASE_LOST")?;
    refresh_lease_budget_in_schema(db, s, lease).await
}

// Read the DB clock after acquiring the row lock. A timestamp evaluated before
// lock acquisition could otherwise grant the time spent waiting for the lock.
fn lease_statement_limits(remaining_ms: i64) -> Result<(i64, i64)> {
    if remaining_ms <= 0 {
        return Err("WIRE.LEASE_LOST");
    }
    Ok((remaining_ms.min(5000), remaining_ms.min(2000)))
}

// Every managed effect commit must still belong to a live attempt after its final SQL statement.
async fn commit_active_effect(tx: tokio_postgres::Transaction<'_>, s: &str, lease: &Lease) -> Result<()> {
    refresh_lease_budget_in_schema(&tx, s, lease).await?;
    commit_effect(tx).await
}

// A read or journal replay has no new business effect to classify as
// COMMIT_UNKNOWN. It still must not return data from an expired attempt.
async fn commit_active_read(tx: tokio_postgres::Transaction<'_>, s: &str, lease: &Lease) -> Result<()> {
    refresh_lease_budget_in_schema(&tx, s, lease).await?;
    tx.commit().await.map_err(db_error)
}

async fn refresh_lease_budget_in_schema(db: &impl GenericClient, s: &str, lease: &Lease) -> Result<()> {
    let remaining: i64 = db.query_opt(
        &format!("SELECT floor(extract(epoch FROM (LEAST(lease_until,attempt_deadline,run_deadline)-clock_timestamp()))*1000)::bigint FROM {s}.aip_jobs WHERE id=$1 AND lease_epoch=$2 AND lease_owner=$3 AND owner=$4 AND state='RUNNING'"),
        &[&lease.run_id, &lease.epoch, &lease.worker, &lease.owner],
    ).await.map_err(db_error)?.ok_or("WIRE.LEASE_LOST")?.try_get(0).map_err(db_error)?;
    let (statement, lock) = lease_statement_limits(remaining)?;
    db.batch_execute(&format!("SET LOCAL statement_timeout='{statement}ms'; SET LOCAL lock_timeout='{lock}ms'")).await.map_err(db_error)?;
    Ok(())
}

#[cfg(test)]
mod lease_budget_tests {
    use super::{lease_statement_limits, lock_running_lease, refresh_lease_budget_in_schema, Lease};

    #[tokio::test]
    async fn effect_lease_fence_checks_owner_epoch_and_all_deadlines() {
        let mut db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        let tx = db.transaction().await.unwrap();
        // Temporary table: no global schema changes and no interaction with live job runners.
        tx.batch_execute(
            "CREATE TEMP TABLE aip_jobs(id uuid PRIMARY KEY, lease_epoch bigint, lease_owner text, owner text, state text, \
             lease_until timestamptz, attempt_deadline timestamptz, run_deadline timestamptz)",
        )
        .await
        .unwrap();
        let mut lease = Lease {
            run_id: uuid::Uuid::new_v4(),
            epoch: 7,
            worker: "worker".into(),
            owner: "owner".into(),
            actor: 1,
            grant: serde_json::json!({}),
            operation: "job".into(),
            contract: String::new(),
            deployment: String::new(),
            implementation: String::new(),
            input: serde_json::json!({}),
            attempt: 1,
            run_deadline: String::new(),
            trace_id: None,
            reclaimed: false,
        };
        tx.execute(
            "INSERT INTO pg_temp.aip_jobs VALUES ($1,$2,$3,$4,'RUNNING',clock_timestamp()+interval '60 seconds', \
             clock_timestamp()+interval '60 seconds',clock_timestamp()+interval '60 seconds')",
            &[&lease.run_id, &lease.epoch, &lease.worker, &lease.owner],
        )
        .await
        .unwrap();
        assert_eq!(lock_running_lease(&tx, "pg_temp", &lease).await, Ok(()));
        lease.owner = "other".into();
        assert_eq!(lock_running_lease(&tx, "pg_temp", &lease).await, Err("WIRE.LEASE_LOST"));
        assert_eq!(refresh_lease_budget_in_schema(&tx, "pg_temp", &lease).await, Err("WIRE.LEASE_LOST"));
        lease.owner = "owner".into();
        lease.epoch += 1;
        assert_eq!(lock_running_lease(&tx, "pg_temp", &lease).await, Err("WIRE.LEASE_LOST"));
        lease.epoch -= 1;
        for column in ["lease_until", "attempt_deadline", "run_deadline"] {
            tx.batch_execute(&format!("UPDATE pg_temp.aip_jobs SET {column}=clock_timestamp()-interval '1 second'")).await.unwrap();
            assert_eq!(lock_running_lease(&tx, "pg_temp", &lease).await, Err("WIRE.LEASE_LOST"));
            assert_eq!(refresh_lease_budget_in_schema(&tx, "pg_temp", &lease).await, Err("WIRE.LEASE_LOST"));
            tx.batch_execute(&format!("UPDATE pg_temp.aip_jobs SET {column}=clock_timestamp()+interval '60 seconds'")).await.unwrap();
        }
        tx.rollback().await.unwrap();
    }

    #[test]
    fn lease_budget_never_extends_the_guard_limits_or_disables_timeout() {
        assert_eq!(lease_statement_limits(6000), Ok((5000, 2000)));
        assert_eq!(lease_statement_limits(3200), Ok((3200, 2000)));
        assert_eq!(lease_statement_limits(1), Ok((1, 1)));
        assert_eq!(lease_statement_limits(0), Err("WIRE.LEASE_LOST"));
        assert_eq!(lease_statement_limits(-1), Err("WIRE.LEASE_LOST"));
    }
}

fn allowed(facts: &Value, domain: &str, name: &str) -> bool {
    spike_v1_fixture::jobs::job_holds(facts, &format!("{domain}.{name}"))
}
pub(crate) fn bucket_declared(facts: &Value, bucket: &str) -> bool {
    allowed(facts, "files", bucket)
}
/// A file read refused by quarantine says so; anything else is a database failure.
fn file_read_error(error: aip_execution::files::Error) -> &'static str {
    match error {
        aip_execution::files::Error::ScanPending => "WIRE.FILE_SCAN_PENDING",
        aip_execution::files::Error::ScanRejected => "WIRE.FILE_REJECTED",
        _ => "WIRE.DB_UNAVAILABLE",
    }
}
fn quarantined(rt: &Runtime, bucket: &str) -> bool {
    rt.infrastructure.file_scan.as_ref().is_some_and(|scan| scan.buckets.contains(bucket))
}
fn file_store(rt: &Runtime, s: &str) -> Result<aip_execution::files::Store> {
    Ok(aip_execution::files::Store::new(s).map_err(db_error)?.with_scans(rt.infrastructure.file_scan.is_some()))
}
fn exact(body: &Value, keys: &[&str]) -> bool {
    body.as_object().is_some_and(|o| o.len() == keys.len() && keys.iter().all(|k| o.contains_key(*k)))
}
fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str().ok_or("WIRE.BAD_REQUEST")
}
fn decode(body: &Value) -> Result<Vec<u8>> {
    let b = B64.decode(text(body, "base64")?).map_err(|_| "WIRE.BAD_VALUE")?;
    if b.len() > crate::MAX_MANAGED_UPLOAD_BYTES || B64.encode(&b) != body["base64"] {
        return Err("WIRE.PAYLOAD_TOO_LARGE");
    }
    Ok(b)
}
async fn file_budget(db: &impl GenericClient, s: &str, owner: &str, bucket: &str, name: &str, size: i64, object_key: &str) -> Result<()> {
    db.query_one("SELECT pg_advisory_xact_lock(hashtext($1))", &[&format!("aip-files:{s}:{owner}")]).await.map_err(db_error)?;
    db.execute(&format!("DELETE FROM {s}.aip_files WHERE owner=$1 AND expires_at<=clock_timestamp()"), &[&owner]).await.map_err(db_error)?;
    let row=db.query_one(&format!("SELECT count(*)::bigint,COALESCE(sum(octet_length(content)),0)::bigint,bool_or(bucket=$2 AND name=$3 AND object_key=$4) FROM {s}.aip_files WHERE owner=$1"),&[&owner,&bucket,&name,&object_key]).await.map_err(db_error)?;
    check_file_quota(row.try_get(0).map_err(db_error)?, row.try_get(1).map_err(db_error)?, row.try_get(2).map_err(db_error)?, size)
}
fn check_file_quota(count: i64, bytes: i64, replay: Option<bool>, size: i64) -> Result<()> {
    if count < 0 || bytes < 0 || size < 0 || (count == 0) != replay.is_none() || (count == 0 && bytes != 0) {
        return Err("WIRE.DB_UNAVAILABLE");
    }
    if replay != Some(true) && (count >= 100 || bytes.saturating_add(size) > 10 * 1024 * 1024) {
        return Err("WIRE.QUOTA_EXCEEDED");
    }
    Ok(())
}
#[allow(clippy::too_many_arguments)]
async fn put_file(
    db: &impl GenericClient,
    s: &str,
    owner: &str,
    bucket: &str,
    input: &Value,
    run: Option<&Lease>,
    key_scope: &str,
    policy: Option<&aip_execution::file_policy::FilePolicy>,
    quarantine: bool,
) -> Result<(aip_execution::files::ManagedFile, Option<&'static str>)> {
    let name = text(input, "name")?;
    let bytes = decode(input)?;
    if let Some(policy) = policy {
        policy.check(name, text(input, "mediaType")?, &bytes).map_err(|_| "WIRE.FILE_REJECTED")?;
    }
    let object_key = run.map(|r| spike_v1_fixture::digest(&json!([r.run_id.to_string(), key_scope]))).unwrap_or_default();
    file_budget(db, s, owner, bucket, name, bytes.len() as i64, &object_key).await?;
    let expires: i64 = if let Some(lease) = run {
        db.query_one(&format!("SELECT floor(extract(epoch FROM run_deadline))::bigint+86400 FROM {s}.aip_jobs WHERE id=$1"), &[&lease.run_id])
            .await
            .map_err(db_error)?
            .try_get(0)
            .map_err(db_error)?
    } else {
        db.query_one(&format!("SELECT COALESCE((SELECT floor(extract(epoch FROM expires_at))::bigint FROM {s}.aip_files WHERE owner=$1 AND bucket=$2 AND name=$3 AND object_key=$4),floor(extract(epoch FROM clock_timestamp()))::bigint+86400)"),&[&owner,&bucket,&name,&object_key]).await.map_err(db_error)?.try_get(0).map_err(db_error)?
    };
    let files = aip_execution::files::Store::new(s).map_err(db_error)?;
    let file =
        files.put_scoped(db, owner, bucket, name, text(input, "mediaType")?, &bytes, Some(expires), &object_key).await.map_err(|e| match e {
            aip_execution::files::Error::FileConflict => "WIRE.IDEMPOTENCY_MISMATCH",
            aip_execution::files::Error::InvalidFile => "WIRE.BAD_VALUE",
            _ => "WIRE.DB_UNAVAILABLE",
        })?;
    // In the same transaction as the bytes: a quarantined file never exists for a moment without its scan row.
    let scan = if quarantine { Some(files.quarantine(db, &file.handle).await.map_err(db_error)?) } else { None };
    Ok((file, scan))
}
#[allow(clippy::too_many_arguments)]
async fn submit(
    db: &impl GenericClient,
    rt: &Runtime,
    facts: &Value,
    wire: IdWire,
    grant: &DurablePrincipal,
    name: &str,
    input: &Value,
    key: &str,
    delay: i64,
    service: bool,
) -> Result<aip_execution::Run> {
    spike_v4_worker::validate_job(facts, name, input, wire).map_err(|e| e.code)?;
    if !crate::valid_key(key) || !(0..=86_400_000).contains(&delay) {
        return Err("WIRE.BAD_VALUE");
    }
    // Trigger keys are minted by the server. A caller who is also the configured service subject must not be able to claim a
    // schedule slot, webhook delivery or outbox row in advance and turn the real trigger into an IDEMPOTENCY_MISMATCH.
    if !service && crate::triggers::RESERVED_KEY_PREFIXES.iter().any(|prefix| key.starts_with(prefix)) {
        return Err("WIRE.BAD_VALUE");
    }
    // O-19: a trigger's operation trusts its input because the server verified its source (HMAC body, schedule input, committed
    // outbox row). A user who passes the operation's `allow` could otherwise enqueue a forged body and skip that verification.
    if !service && rt.infrastructure.triggers.targets_operation(name) {
        return Err("WIRE.ACCESS_DENIED");
    }
    let caller = authorize(db, facts, name, input, grant.actor_id, wire).await?;
    let s = schema(rt)?;
    // Admission is bounded per principal, independently of HTTP and worker slots.
    let owner = owner(grant);
    db.query_one("SELECT pg_advisory_xact_lock(hashtext($1))", &[&format!("aip-jobs:{s}:{owner}")]).await.map_err(db_error)?;
    // One pass over the principal's rows (the statements run under the per-principal lock, so their cost bounds enqueue throughput):
    // active jobs, jobs that still hold a result, retained payload bytes and every row including the idempotency tombstones.
    let counts = db
        .query_one(
            &format!(
                "SELECT count(*) FILTER (WHERE state IN ('QUEUED','RUNNING','CANCEL_REQUESTED')), \
                        count(*) FILTER (WHERE state IN ('QUEUED','RUNNING','CANCEL_REQUESTED') OR result_expires_at>clock_timestamp()), \
                        coalesce(sum(octet_length(input::text)+coalesce(octet_length(output::text),0)) \
                                 FILTER (WHERE state IN ('QUEUED','RUNNING','CANCEL_REQUESTED') OR result_expires_at>clock_timestamp()),0)::bigint, \
                        count(*) \
                 FROM {s}.aip_jobs WHERE owner=$1"
            ),
            &[&owner],
        )
        .await
        .map_err(db_error)?;
    let (active, held, retained, total): (i64, i64, i64, i64) = (
        counts.try_get(0).map_err(db_error)?,
        counts.try_get(1).map_err(db_error)?,
        counts.try_get(2).map_err(db_error)?,
        counts.try_get(3).map_err(db_error)?,
    );
    let contract = spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire);
    let deployment = &rt.deployment.as_ref().unwrap().expected_digest;
    let replay:bool=db.query_one(&format!("SELECT EXISTS(SELECT 1 FROM {s}.aip_jobs WHERE owner=$1 AND operation=$2 AND idempotency_key=$3 AND contract_digest=$4 AND deployment_digest=$5)"),&[&owner,&name,&key,&contract,&deployment]).await.map_err(db_error)?.try_get(0).map_err(db_error)?;
    if active < 0 || held < active || total < held || retained < 0 || (replay && total == 0) {
        return Err("WIRE.DB_UNAVAILABLE");
    }
    // BIZ-03: declared requirements run after `allow`, and only for a run that does not exist yet: a retry of an admitted request
    // replays it whatever the business state is now. The refusal's appCode and msg are shaped in `handle`.
    if !replay {
        crate::rule_refusal::check(db, facts, name, input, &caller, wire).await.map_err(crate::rule_refusal::stash)?;
    }
    // Trigger traffic is unbounded over time; a retained-history cap would silently stop every trigger
    // sharing the service principal. The active bound still limits concurrent load.
    // The row cap counts the jobs that still hold a result. Finished jobs whose result expired stay for 30 days as tombstones that
    // only remember idempotency keys; counting them would cap a principal at cap/31 jobs a day in steady state.
    let jobs_retained = i64::try_from(rt.infrastructure.resource_limits.jobs_retained).unwrap_or(i64::MAX);
    if (active >= 100 || (!service && held >= jobs_retained)) && !replay {
        return Err("WIRE.QUOTA_EXCEEDED");
    }
    // Retained payload bytes (queued and unexpired inputs and outputs) are bounded like managed files and messages. Unlike the
    // row cap this applies to trigger principals too: payloads are cleared when a result expires, so the bound does not stall
    // triggers for long, and it stops one principal from filling the database with 1 MiB inputs.
    if !replay {
        let incoming = serde_json::to_vec(input).map_or(i64::MAX, |bytes| bytes.len() as i64);
        if retained.saturating_add(incoming) > MAX_RETAINED_JOB_BYTES {
            return Err("WIRE.QUOTA_EXCEEDED");
        }
    }
    // The trace of the request that enqueues, and that request's span, so the run's span can be its child.
    let trace_id = aip_execution::trace_context::current().unwrap_or_else(aip_execution::trace_context::TraceContext::generate).job_value();
    if let Some(spec) = workflows::spec_of(facts, name) {
        // A workflow is never a worker attempt. Its existing delayMs defers
        // the coordinator's first eligible pass within the compiled expiry.
        aip_execution::durable_admission::validate_workflow_delay(delay, spec.expire_ms).map_err(store_error)?;
        return aip_execution::workflow::Store::new(s)
            .map_err(store_error)?
            .start(
                db,
                NewRun {
                    owner,
                    actor: grant.actor_id,
                    grant: serde_json::to_value(grant).map_err(db_error)?,
                    operation: name.into(),
                    contract,
                    deployment: deployment.clone(),
                    implementation: aip_execution::workflow::IMPLEMENTATION.into(),
                    input: input.clone(),
                    key: key.into(),
                    timeout_ms: spec.expire_ms,
                    max_attempts: 1,
                    ttl_ms: 86_400_000,
                    delay_ms: delay,
                    trace_id: Some(trace_id),
                },
                &spec,
            )
            .await
            .map_err(store_error);
    }
    Store::new(s)
        .map_err(store_error)?
        .enqueue_with_backoff(
            db,
            NewRun {
                owner,
                actor: grant.actor_id,
                grant: {
                    let mut stored = serde_json::to_value(grant).map_err(db_error)?;
                    if let Some(binding) = spike_v3_write::delegation::job_binding_json() {
                        stored["delegation"] = binding;
                    }
                    stored
                },
                operation: name.into(),
                contract: spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire),
                deployment: rt.deployment.as_ref().unwrap().expected_digest.clone(),
                implementation: bundle(rt)?,
                input: input.clone(),
                key: key.into(),
                timeout_ms: facts["operations"][name]["deadlineMs"].as_i64().ok_or("WIRE.BAD_CONFIGURATION")?,
                max_attempts: policy(rt, name).max_attempts,
                ttl_ms: 86_400_000,
                delay_ms: delay,
                trace_id: Some(trace_id),
            },
            backoff(rt, name),
        )
        .await
        .map_err(store_error)
}

/// SEC-02: runs one firing of a trigger inside the tenant it acts for. The tenant is the trigger's configuration (it has no request
/// header); the firing proceeds only while the bound service principal holds an active membership of it, checked now, and then runs in a
/// request cell of its own: the fence applies to every connection it takes, and the owner of everything it queues carries the tenant
/// and the principal's actor (`tenant_ctx::bind_owner`), exactly as if that member had made the request. Without tenancy this is the
/// identity. Steps of one firing nest: a step that already runs in this tenant does not ask again.
pub(crate) async fn in_trigger_tenant<T, F>(rt: &Runtime, principal: &crate::triggers::ServicePrincipal, work: F) -> Result<T>
where
    F: std::future::Future<Output = Result<T>>,
{
    let Some(tenancy) = rt.infrastructure.tenancy.as_ref() else { return work.await };
    let tenant =
        crate::tenancy::trigger_tenant(Some(tenancy.model.root_kind()), principal.tenant.as_deref()).ok().flatten().ok_or("WIRE.TENANT_FORBIDDEN")?;
    if crate::tenancy::current().is_some_and(|context| context.tenant == tenant) {
        return work.await;
    }
    let s = schema(rt)?.to_string();
    let deadline = tokio::time::Instant::now() + crate::server::DB_PREFLIGHT_TIMEOUT;
    let db = connect(rt).await?;
    let grant = service_grant(&*db, &s, principal).await;
    db.release().await.map_err(db_error)?;
    let grant = grant?;
    let provider = rt.authenticator.as_ref().ok_or("WIRE.UNAUTHENTICATED")?;
    let resource = tokio::time::timeout_at(deadline, provider.actor_resource(&grant))
        .await
        .map_err(|_| "WIRE.DB_UNAVAILABLE")?
        .map_err(|_| "WIRE.PRINCIPAL_UNAVAILABLE")?;
    let actor = resource.unwrap_or_else(|| grant.actor_id.to_string());
    if !crate::tenant_is_member(rt, &actor, &tenant, deadline).await? {
        return Err("WIRE.TENANT_FORBIDDEN");
    }
    // Boxed with its callers' bodies: these are polled by the relay loops, whose futures a debug build would otherwise inflate.
    Box::pin(spike_v3_write::tenant_ctx::run_in(Some(crate::tenancy::TenantContext { actor, tenant }), work)).await
}

/// The part of an outbox scan that keeps a tenant's handler to its own rows. A `notify` row names the row that caused it (`source`,
/// `source_id`); under tenancy a row is this handler's when that source row is visible through the handler's fence (its tenant, its
/// member), and a row whose source is not a scoped resource is nobody's tenant data and stays visible to every handler.
fn outbox_visibility(rt: &Runtime) -> String {
    let Some(tenancy) = rt.infrastructure.tenancy.as_ref() else { return String::new() };
    let scoped: Vec<&String> = tenancy.model.scoped_resources().filter(|name| name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')).collect();
    let mut any: Vec<String> = scoped
        .iter()
        .map(|name| {
            format!(
                "(o.source='{name}' AND EXISTS (SELECT 1 FROM {table} aip_t WHERE aip_t.id::text=o.source_id::text))",
                table = spike_v2_read::sqlgen::table(name)
            )
        })
        .collect();
    let names: Vec<String> = scoped.iter().map(|name| format!("'{name}'")).collect();
    any.push(if names.is_empty() { "true".to_owned() } else { format!("o.source NOT IN ({})", names.join(",")) });
    format!(" AND ({})", any.join(" OR "))
}

/// Enqueues a job for a server trigger as an operator-bound principal. The principal row is read at
/// submission time, so revoking or disabling it stops future triggers without a restart.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn submit_as_service(
    rt: &Runtime,
    facts: &Value,
    wire: IdWire,
    principal: &crate::triggers::ServicePrincipal,
    name: &str,
    input: &Value,
    key: &str,
    outbox_marker: Option<(&str, i64, i64)>,
) -> Result<aip_execution::Run> {
    let marker = match outbox_marker {
        Some((infra, id, created_us)) => Marker::Outbox(infra, id, created_us),
        None => Marker::None,
    };
    submit_as_service_marked(rt, facts, wire, principal, name, input, key, marker).await
}

/// What else commits together with a trigger's job acceptance.
enum Marker<'a> {
    None,
    /// The outbox row is marked dispatched.
    Outbox(&'a str, i64, i64),
    /// The consumed message is acked.
    Message(&'a aip_execution::messages::MessageLease),
}

/// The service principal's grant as of now. A disabled or unbound principal accepts nothing.
async fn service_grant(db: &impl GenericClient, s: &str, principal: &crate::triggers::ServicePrincipal) -> Result<DurablePrincipal> {
    let row = db
        .query_opt(
            &format!(
                "SELECT actor_id,enabled,min_iat,floor(extract(epoch FROM clock_timestamp()))::bigint FROM {s}.aip_principals WHERE issuer=$1 AND subject=$2"
            ),
            &[&principal.issuer, &principal.subject],
        )
        .await
        .map_err(db_error)?
        .ok_or("WIRE.PRINCIPAL_UNAVAILABLE")?;
    if !row.try_get::<_, bool>(1).map_err(db_error)? {
        return Err("WIRE.PRINCIPAL_UNAVAILABLE");
    }
    Ok(DurablePrincipal {
        issuer: principal.issuer.clone(),
        subject: principal.subject.clone(),
        actor_id: row.try_get(0).map_err(db_error)?,
        min_iat: row.try_get(2).map_err(db_error)?,
        issued_at: row.try_get(3).map_err(db_error)?,
    })
}

#[allow(clippy::too_many_arguments)]
async fn submit_as_service_marked(
    rt: &Runtime,
    facts: &Value,
    wire: IdWire,
    principal: &crate::triggers::ServicePrincipal,
    name: &str,
    input: &Value,
    key: &str,
    marker: Marker<'_>,
) -> Result<aip_execution::Run> {
    in_trigger_tenant(rt, principal, Box::pin(submit_as_service_in_tenant(rt, facts, wire, principal, name, input, key, marker))).await
}

#[allow(clippy::too_many_arguments)]
async fn submit_as_service_in_tenant(
    rt: &Runtime,
    facts: &Value,
    wire: IdWire,
    principal: &crate::triggers::ServicePrincipal,
    name: &str,
    input: &Value,
    key: &str,
    marker: Marker<'_>,
) -> Result<aip_execution::Run> {
    if !enabled(facts) || rt.extensions.is_none() {
        return Err("WIRE.NOT_AVAILABLE");
    }
    let s = schema(rt)?.to_string();
    let mut db = connect(rt).await?;
    let tx = begin_managed_admission(&mut db).await?;
    let grant = service_grant(&tx, &s, principal).await?;
    guard(&tx, rt, &grant).await?;
    let run = submit(&tx, rt, facts, wire, &grant, name, input, key, 0, true).await?;
    if let Marker::Message(lease) = marker {
        // A lost lease means another consumer owns the message now; roll back so only one acks it.
        let store = aip_execution::messages::MessageStore::new(&s).map_err(db_error)?;
        if !store.ack(&tx, lease).await.map_err(db_error)? {
            return Err("WIRE.LEASE_LOST");
        }
    }
    if let Marker::Outbox(infra, outbox_id, created_us) = marker {
        // Bind the scanned row's full identity, not a potentially reused id.
        // A missing row or conflicting receipt rolls back job acceptance.
        tx.execute(
            &format!(
                "INSERT INTO {infra}.aip_outbox_dispatch(outbox_id,outbox_created_at,run_id) SELECT id,created_at,$2::text::uuid FROM {s}.aip_outbox WHERE id=$1 AND (extract(epoch FROM created_at)*1000000)::bigint=$3 ON CONFLICT DO NOTHING"
            ),
            &[&outbox_id, &run.id, &created_us],
        ).await.map_err(db_error)?;
        let receipt = tx.query_opt(
            &format!("SELECT run_id::text FROM {infra}.aip_outbox_dispatch WHERE outbox_id=$1 AND (extract(epoch FROM outbox_created_at)*1000000)::bigint=$2"),
            &[&outbox_id, &created_us],
        ).await.map_err(db_error)?;
        let receipt = receipt.as_ref().map(|row| row.try_get::<_, String>(0)).transpose().map_err(db_error)?;
        if receipt.as_deref() != Some(run.id.as_str()) {
            return Err("WIRE.IDEMPOTENCY_MISMATCH");
        }
    }
    commit_request(tx).await?;
    // A failed reset discards the connection; it cannot undo an acknowledged commit.
    let _ = db.release().await;
    Ok(run)
}

/// Fires the latest due slot of each schedule once. Older missed slots are skipped by design (coalesced),
/// and the per-slot job key makes concurrent instances and restarts converge on one run.
async fn fire_schedules(rt: &Runtime, facts: &Value, wire: IdWire, start: usize) -> Result<()> {
    let mut first_error = None;
    for schedule in crate::relational_jobs::sweep_order(&rt.infrastructure.triggers.schedules, start) {
        for slot in schedule.due_slots() {
            let key = crate::triggers::schedule_key(&schedule.name, slot);
            if let Err(code) = submit_as_service(rt, facts, wire, &schedule.principal, &schedule.operation, &schedule.input, &key, None).await {
                crate::log_line!("{}", json!({"event":"schedule_submit_failed","schedule":schedule.name,"code":code}));
                first_error.get_or_insert(code);
                break;
            }
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Table recording which committed outbox rows already became jobs. It lives in the infrastructure
/// schema so the application schema keeps its migration fingerprint. The creation time is part of the
/// identity so a recreated application schema whose sequence restarts is not mistaken for old rows.
pub(crate) fn outbox_dispatch_ddl(infra: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {infra}.aip_outbox_dispatch(outbox_id bigint NOT NULL, outbox_created_at timestamptz NOT NULL, run_id uuid NOT NULL, dispatched_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(outbox_id,outbox_created_at))"
    )
}

/// Turns committed `notify` rows of configured topics into jobs. Each topic is scanned separately so a
/// handler that keeps failing cannot starve other topics. Delivery order across rows is not guaranteed;
/// each row becomes exactly one job via its key.
async fn relay_outbox(rt: &Runtime, facts: &Value, wire: IdWire, start: usize) -> Result<()> {
    let s = schema(rt)?.to_string();
    let infra = aip_execution::infrastructure_schema(&s).map_err(|_| "WIRE.BAD_CONFIGURATION")?;
    let mut first_error = None;
    for handler in crate::relational_jobs::sweep_order(&rt.infrastructure.triggers.outbox, start) {
        let route_result: Result<()> = in_trigger_tenant(rt, &handler.principal, Box::pin(async {
            let db = connect(rt).await?;
            let rows = db
                .query(
                    &format!(
                        "SELECT o.id,o.source,o.source_id::text,o.recipient_id::text,o.created_at::text,(extract(epoch FROM o.created_at)*1000000)::bigint FROM {s}.aip_outbox o \
                         WHERE o.topic=$1 AND NOT EXISTS (SELECT 1 FROM {infra}.aip_outbox_dispatch d WHERE d.outbox_id=o.id AND d.outbox_created_at=o.created_at){visible} \
                         ORDER BY o.id LIMIT 50",
                        visible = outbox_visibility(rt)
                    ),
                    &[&handler.topic],
                )
                .await
                .map_err(db_error)?;
            db.release().await.map_err(db_error)?;
            for row in rows {
                let id: i64 = row.try_get(0).map_err(db_error)?;
                let event = json!({
                    "id": id.to_string(),
                    "topic": handler.topic,
                    "source": row.try_get::<_, String>(1).map_err(db_error)?,
                    "sourceId": row.try_get::<_, Option<String>>(2).map_err(db_error)?,
                    "recipientId": row.try_get::<_, Option<String>>(3).map_err(db_error)?,
                    "createdAt": row.try_get::<_, String>(4).map_err(db_error)?,
                });
                let input = json!({"event": event.to_string()});
                let created_us: i64 = row.try_get(5).map_err(db_error)?;
                let key = crate::triggers::outbox_key(id, created_us);
                if let Err(code) =
                    submit_as_service(rt, facts, wire, &handler.principal, &handler.operation, &input, &key, Some((&infra, id, created_us))).await
                {
                    crate::log_line!("{}", json!({"event":"outbox_dispatch_failed","topic":handler.topic,"code":code}));
                    return Err(code);
                }
            }
            Ok(())
        })).await;
        if let Err(code) = route_result {
            crate::log_line!("{}", json!({"event":"outbox_route_failed","topic":handler.topic,"code":code}));
            crate::relational_jobs::observe_outbox_route_failure(&handler.topic, code);
        }
        crate::relational_jobs::remember_route_failure(&mut first_error, route_result);
    }
    first_error.map_or(Ok(()), Err)
}

/// Turns ready messages of configured queues into jobs, at least once. The job key is the message id,
/// so a message redelivered after a crash between acceptance and ack converges on the same job.
/// A failed acceptance nacks with backoff; after `max_deliveries` the message moves to the DLQ.
async fn relay_messages(rt: &Runtime, facts: &Value, wire: IdWire, worker: &str, start: usize) -> Result<()> {
    let s = schema(rt)?.to_string();
    let store = aip_execution::messages::MessageStore::new(&s).map_err(db_error)?;
    let mut first_error = None;
    for handler in crate::relational_jobs::sweep_order(&rt.infrastructure.triggers.messages, start) {
        let route_result: Result<()> = in_trigger_tenant(
            rt,
            &handler.principal,
            Box::pin(async {
                let owner = match &handler.owner {
                    // Under tenancy an explicit scope is still the tenant's own: an unbound publisher's messages are not consumed here.
                    Some(owner) => spike_v3_write::tenant_ctx::bind_owner(owner.clone()),
                    None => {
                        let db = connect(rt).await?;
                        let grant = service_grant(&*db, &s, &handler.principal).await;
                        db.release().await.map_err(db_error)?;
                        match grant {
                            Ok(grant) => self::owner(&grant),
                            Err(code) => {
                                crate::log_line!("{}", json!({"event":"message_relay_failed","queue":handler.queue,"code":code}));
                                return Err(code);
                            }
                        }
                    }
                };
                for _ in 0..MESSAGES_PER_TICK {
                    let db = connect(rt).await?;
                    let lease = store.claim(&*db, &owner, &handler.queue, worker, MESSAGE_LEASE_MS).await.map_err(db_error)?;
                    db.release().await.map_err(db_error)?;
                    let Some(lease) = lease else { break };
                    let message = json!({"id":lease.id,"queue":lease.queue,"payload":lease.payload,"deliveries":lease.deliveries});
                    let input = json!({"message": message.to_string()});
                    let key = crate::triggers::message_key(&lease.id);
                    let accepted =
                        submit_as_service_marked(rt, facts, wire, &handler.principal, &handler.operation, &input, &key, Marker::Message(&lease))
                            .await;
                    if let Err(code) = accepted {
                        // Legacy acceptance may predate the atomic enqueue/ACK path.
                        // A new delivery count changes the input digest, not the message.
                        if code == "WIRE.IDEMPOTENCY_MISMATCH"
                            && recover_message_ack(rt, facts, wire, &handler.principal, &handler.operation, &key, &lease).await?
                        {
                            continue;
                        }
                        crate::log_line!("{}", json!({"event":"message_dispatch_failed","queue":handler.queue,"code":code}));
                        let db = connect(rt).await?;
                        let _ = store.nack(&*db, &lease, code).await;
                        db.release().await.map_err(db_error)?;
                        return Err(code);
                    }
                }
                Ok(())
            }),
        )
        .await;
        if let Err(code) = route_result {
            crate::log_line!("{}", json!({"event":"message_route_failed","queue":handler.queue,"code":code}));
        }
        crate::relational_jobs::remember_route_failure(&mut first_error, route_result);
    }
    first_error.map_or(Ok(()), Err)
}

/// Legacy redelivery recovery mirrors MySQL: only a receipt for the exact
/// immutable message under the current principal and contract can justify ACK.
#[allow(clippy::too_many_arguments)]
async fn recover_message_ack(
    rt: &Runtime,
    facts: &Value,
    wire: IdWire,
    principal: &crate::triggers::ServicePrincipal,
    operation: &str,
    key: &str,
    lease: &aip_execution::messages::MessageLease,
) -> Result<bool> {
    let s = schema(rt)?;
    let mut db = connect(rt).await?;
    let tx = db.transaction().await.map_err(db_error)?;
    let grant = service_grant(&tx, s, principal).await?;
    guard(&tx, rt, &grant).await?;
    let contract = spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire);
    let deployment = &rt.deployment.as_ref().ok_or("WIRE.NOT_AVAILABLE")?.expected_digest;
    let stored = tx
        .query_opt(
            &format!("SELECT input FROM {s}.aip_jobs WHERE owner=$1 AND operation=$2 AND idempotency_key=$3 AND contract_digest=$4 AND deployment_digest=$5 FOR UPDATE"),
            &[&owner(&grant), &operation, &key, &contract, &deployment],
        )
        .await
        .map_err(db_error)?;
    let Some(row) = stored else { return Ok(false) };
    let input: Value = row.try_get(0).map_err(db_error)?;
    if !crate::triggers::message_input_matches(&input, lease) {
        return Ok(false);
    }
    authorize(&tx, facts, operation, &input, grant.actor_id, wire).await?;
    let store = aip_execution::messages::MessageStore::new(s).map_err(db_error)?;
    if !store.ack(&tx, lease).await.map_err(db_error)? {
        return Err("WIRE.LEASE_LOST");
    }
    commit_request(tx).await?;
    let _ = db.release().await;
    Ok(true)
}

pub(crate) async fn validate_principal(rt: &Runtime, _facts: &Value, _wire: IdWire, session: &crate::auth::Session) -> Result<String> {
    if session.remaining_ms() == 0 {
        return Err("WIRE.TOKEN_EXPIRED");
    }
    let grant = session.durable.as_ref().ok_or("WIRE.UNAUTHENTICATED")?;
    let mut db = connect(rt).await?;
    let tx = db.transaction().await.map_err(db_error)?;
    guard(&tx, rt, grant).await?;
    tx.commit().await.map_err(db_error)?;
    db.release().await.map_err(db_error)?;
    // Pool cleanup and the durable guard can take time. A successful
    // observation must not authorize a caller whose token has since expired.
    if session.remaining_ms() == 0 {
        return Err("WIRE.TOKEN_EXPIRED");
    }
    // SEC-02: the owner carries the active tenant, so every check of the owner (before, during and after an object transfer, a RAG
    // call or a privacy step) also asks whether the tenant still has this member. A membership revoked meanwhile ends the work with
    // `WIRE.TENANT_FORBIDDEN` and no result is delivered to a member who just left.
    crate::recheck_tenant(rt, tokio::time::Instant::now() + crate::server::DB_PREFLIGHT_TIMEOUT).await?;
    Ok(owner(grant))
}

/// Root resource used by the existing SEC-07 read admission. Keep the same
/// precedence as direct /read; this does not introduce delegation for reports,
/// windows, or subscriptions.
pub(crate) fn read_delegation_resource(query: &Value) -> Option<&str> {
    query["read"].as_str().or_else(|| query["aggregate"].as_str().and_then(|name| name.split_once('.').map(|pair| pair.0)))
}

async fn guard_subscription_read(tx: &tokio_postgres::Transaction<'_>, query: &Value, grant: &DurablePrincipal) -> Result<()> {
    if let Some(resource) = read_delegation_resource(query) {
        use spike_v3_write::delegation;
        // A subscription cannot carry a delegation subject (SEC-07).
        // Match direct read's defensive no-subject admission, rather than
        // treating the alternate transport as a way around an operator gate.
        delegation::admission(tx, Some(grant.actor_id), None, "read", resource, delegation::READ_OPERATION).await.map_err(|error| error.code)?;
    }
    Ok(())
}

/// One run of a data subscription: the read of `query` as the subscriber, with every check a read has. The principal and
/// the deployment are verified first, so a subscriber who was revoked, or a deployment that changed, ends the
/// subscription instead of leaving it on a stale view. The result is the rows of the read in the wire's encoding.
pub(crate) async fn read_as_subscriber(
    rt: &Runtime,
    facts: &Value,
    wire: IdWire,
    session: &crate::auth::Session,
    query: &Value,
) -> std::result::Result<Value, &'static str> {
    if session.remaining_ms() == 0 {
        return Err("WIRE.TOKEN_EXPIRED");
    }
    let grant = session.durable.as_ref().ok_or("WIRE.UNAUTHENTICATED")?;
    let mut db = connect(rt).await?;
    let now: String = {
        let tx = db.transaction().await.map_err(db_error)?;
        guard(&tx, rt, grant).await?;
        guard_subscription_read(&tx, query, grant).await?;
        let now = tx.query_one("SELECT clock_timestamp()::text", &[]).await.map_err(db_error)?.try_get(0).map_err(db_error)?;
        tx.commit().await.map_err(db_error)?;
        now
    };
    if session.remaining_ms() == 0 {
        return Err("WIRE.TOKEN_EXPIRED");
    }
    let caller = Caller { actor_id: Some(grant.actor_id), now };
    let crypto = crate::encryption::ReadCrypto::new(facts).map_err(|e| e.code)?;
    let s = schema(rt)?;
    let mut request = query.clone();
    crypto.prepare(facts, &mut request, s);
    let plan = spike_v2_read::plan::plan_read_with_wire(facts, &request, &caller, wire).map_err(|e| e.code)?;
    let rows = tokio::time::timeout(Duration::from_millis(plan.deadline_ms), spike_v2_read::execute(&mut db, &plan))
        .await
        .map_err(|_| "WIRE.DEADLINE_EXCEEDED")?
        .map_err(|e| e.code)?;
    let rows = crypto.finish_opened(&db, facts, rows, &plan, wire, s).await.map_err(|e| e.code)?;
    // Do not send a subscription result after the token or durable grant was
    // revoked during a long read. This is a delivery fence, not a shared snapshot.
    if session.remaining_ms() == 0 {
        return Err("WIRE.TOKEN_EXPIRED");
    }
    let tx = db.transaction().await.map_err(db_error)?;
    guard(&tx, rt, grant).await?;
    guard_subscription_read(&tx, query, grant).await?;
    tx.commit().await.map_err(db_error)?;
    let _ = db.release().await;
    if session.remaining_ms() == 0 {
        return Err("WIRE.TOKEN_EXPIRED");
    }
    Ok(Value::Array(rows))
}

pub(crate) async fn read_events(
    rt: &Runtime,
    facts: &Value,
    wire: IdWire,
    session: &crate::auth::Session,
    stream: &str,
    after: &str,
    limit: i64,
) -> Value {
    if session.remaining_ms() == 0 {
        return json!({"ok":false,"code":"WIRE.TOKEN_EXPIRED"});
    }
    let Some(grant) = session.durable.as_ref() else {
        return json!({"ok":false,"code":"WIRE.UNAUTHENTICATED"});
    };
    let mut db = match connect(rt).await {
        Ok(db) => db,
        Err(code) => return json!({"ok":false,"code":code}),
    };
    let mut response = handle(&mut db, rt, facts, wire, "/events/read", &json!({"stream":stream,"after":after,"limit":limit}), grant).await;
    let _ = db.release().await;
    if session.remaining_ms() == 0 {
        return json!({"ok":false,"code":"WIRE.TOKEN_EXPIRED"});
    }
    response["contractFingerprint"] = json!(spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire));
    response
}

pub(crate) async fn handle(db: &mut Client, rt: &Runtime, facts: &Value, wire: IdWire, path: &str, body: &Value, grant: &DurablePrincipal) -> Value {
    let operation = async {
        // PostgreSQL OAuth links only need the configured provider/store and the
        // same durable principal/deployment guard below, not a declared job or worker.
        // Leave every other managed route on its existing admission boundary.
        let configured_oauth =
            matches!(path, "/oauth/begin" | "/oauth/complete" | "/oauth/status" | "/oauth/unlink") && rt.infrastructure.user_oauth.is_some();
        if !configured_oauth && (!enabled(facts) || rt.extensions.is_none()) {
            return Err("WIRE.NOT_AVAILABLE");
        }
        retry_request(db, path, &(rt, facts, wire, path, body, grant), |db, context| {
            Box::pin(async move {
                let (rt, facts, wire, path, body, grant) = *context;
                let tx = if matches!(path, "/jobs/enqueue" | "/files/put" | "/messages/enqueue") {
                    begin_managed_admission(db).await?
                } else {
                    db.transaction().await.map_err(db_error)?
                };
                let response = request_in(&tx, rt, facts, wire, path, body, grant).await;
                finish_request(tx, response).await
            })
        })
        .await
    };
    let (outcome, refusal) = crate::rule_refusal::scoped(tokio::time::timeout(Duration::from_secs(5), operation)).await;
    match outcome {
        Ok(Ok(response)) => response,
        Ok(Err(crate::rule_refusal::CODE)) if refusal.is_some() => crate::rule_refusal::failure(&refusal.unwrap()),
        Ok(Err(code)) => json!({"ok":false,"code":code}),
        Err(_) => json!({"ok":false,"code":"WIRE.COMMIT_UNKNOWN"}),
    }
}

async fn request_in(
    tx: &tokio_postgres::Transaction<'_>,
    rt: &Runtime,
    facts: &Value,
    wire: IdWire,
    path: &str,
    body: &Value,
    grant: &DurablePrincipal,
) -> Result<Value> {
    guard(tx, rt, grant).await?;
    let s = schema(rt)?;
    let owner = owner(grant);
    let store = Store::new(s).map_err(store_error)?;
    let response = match path {
        "/jobs/enqueue" => {
            if !exact(body, &["operation", "input", "key", "delayMs"]) {
                return Err("WIRE.BAD_REQUEST");
            }
            // SEC-07: a delegated enqueue needs an active `job` grant; the lease then carries it and every effect re-resolves it.
            let subject = spike_v3_write::delegation::current_subject();
            let admitted = spike_v3_write::delegation::admission(
                tx,
                Some(grant.actor_id),
                subject.as_deref(),
                "job",
                spike_v3_write::delegation::JOB_RESOURCE,
                text(body, "operation")?,
            )
            .await
            .map_err(|e| e.code)?;
            let binding = subject.zip(admitted);
            let mut run = spike_v3_write::delegation::job_scope(
                binding,
                submit(
                    tx,
                    rt,
                    facts,
                    wire,
                    grant,
                    text(body, "operation")?,
                    &body["input"],
                    text(body, "key")?,
                    body["delayMs"].as_i64().ok_or("WIRE.BAD_REQUEST")?,
                    false,
                ),
            )
            .await?;
            // An idempotent enqueue may return an existing terminal run.
            // Use the same conservative projection as status; an enqueue
            // replay is not independent proof of a successful effect.
            if matches!(run.state.as_str(), "FAILED" | "CANCELLED" | "SUCCEEDED") && run_has_unsettled_effect(tx, s, &run.id, &owner).await? {
                crate::relational_jobs::project_unsettled_run(&mut run, false);
            }
            json!({"ok":true,"run":run})
        }
        "/jobs/status" | "/jobs/cancel" | "/jobs/result" => {
            if !exact(body, &["id"]) {
                return Err("WIRE.BAD_REQUEST");
            }
            let id = text(body, "id")?;
            if path == "/jobs/result" {
                let run = store.status(tx, id, &owner).await.map_err(store_error)?.ok_or("WIRE.NOT_FOUND")?;
                if run.state == "SUCCEEDED" && run_has_unsettled_effect(tx, s, &run.id, &owner).await? {
                    return Err("WIRE.JOB_FAILED");
                }
                let result = store.result(tx, id, &owner).await.map_err(store_error)?.ok_or(if run.state == "SUCCEEDED" {
                    "WIRE.RESULT_EXPIRED"
                } else if run.state == "FAILED" {
                    "WIRE.JOB_FAILED"
                } else {
                    "WIRE.JOB_NOT_READY"
                })?;
                let row = tx
                    .query_one(
                        &format!("SELECT input,deployment_digest,contract_digest FROM {s}.aip_jobs WHERE id=$1::text::uuid AND owner=$2"),
                        &[&run.id, &owner],
                    )
                    .await
                    .map_err(db_error)?;
                if row.try_get::<_, String>(1).map_err(db_error)? != rt.deployment.as_ref().ok_or("WIRE.NOT_AVAILABLE")?.expected_digest
                    || row.try_get::<_, String>(2).map_err(db_error)? != spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire)
                {
                    return Err("WIRE.DEPLOYMENT_CHANGED");
                }
                authorize(tx, facts, &result.operation, &row.try_get::<_, Value>(0).map_err(db_error)?, grant.actor_id, wire).await?;
                result.wire_success()
            } else {
                // FLOW-02: the undo of a workflow is the server's safety net, not the owner's job. Cancelling a compensating child would halt
                // the walk and leave only an operator waive, so the wire answers as it does for a job the caller cannot see.
                if path == "/jobs/cancel" && workflows::declared(facts) && workflows::is_compensation_child(tx, s, id, &owner).await? {
                    return Err("WIRE.NOT_FOUND");
                }
                let mut run = if path == "/jobs/cancel" { store.cancel(tx, id, &owner).await } else { store.status(tx, id, &owner).await }
                    .map_err(store_error)?
                    .ok_or("WIRE.NOT_FOUND")?;
                if matches!(run.state.as_str(), "FAILED" | "CANCELLED" | "SUCCEEDED") && run_has_unsettled_effect(tx, s, &run.id, &owner).await? {
                    // cancel() holds the row lock through this transaction.
                    // A queued retry may have retained an unresolved effect.
                    if path == "/jobs/cancel" && run.state == "CANCELLED" {
                        persist_unconfirmed_cancel(tx, s, &run.id, &owner).await?;
                    }
                    crate::relational_jobs::project_unsettled_run(&mut run, path == "/jobs/cancel");
                }
                if path == "/jobs/cancel" && workflows::declared(facts) {
                    // A cancelled workflow stops its children at the next look, not after the idle sleep.
                    aip_execution::workflow::Store::new(s).map_err(store_error)?.wake(tx, &run.id).await.map_err(store_error)?;
                }
                run.output = None;
                let mut reply = json!({"ok":true,"run":run});
                if workflows::declared(facts) {
                    workflows::attach_compensation(tx, s, &owner, &mut reply["run"]).await?;
                }
                reply
            }
        }
        "/jobs/signal" => workflows::signal(tx, rt, facts, wire, s, grant, body).await?,
        "/files/put" => {
            if !rt.enable_file_uploads {
                return Err("WIRE.NOT_EXPOSED");
            }
            if !exact(body, &["bucket", "name", "mediaType", "base64"]) {
                return Err("WIRE.BAD_REQUEST");
            }
            let bucket = text(body, "bucket")?;
            if !allowed(facts, "files", bucket) {
                return Err("WIRE.NOT_EXPOSED");
            }
            let (file, scan) =
                put_file(tx, s, &owner, bucket, body, None, "", rt.infrastructure.file_policies.get(bucket), quarantined(rt, bucket)).await?;
            json!({"ok":true,"file":file.wire_metadata(scan)})
        }
        "/files/get" | "/files/delete" => {
            if !exact(body, &["id"]) {
                return Err("WIRE.BAD_REQUEST");
            }
            let id = text(body, "id")?.parse().map_err(|_| "WIRE.BAD_VALUE")?;
            let files = file_store(rt, s)?;
            // An owner can delete a file that is still in quarantine or was rejected, but never read it.
            let file = if path == "/files/delete" { files.get_any(tx, &owner, &id).await } else { files.get(tx, &owner, &id).await }
                .map_err(file_read_error)?
                .ok_or("WIRE.NOT_FOUND")?;
            if !allowed(facts, "files", &file.bucket) {
                return Err("WIRE.NOT_EXPOSED");
            }
            if path == "/files/delete" {
                files.delete(tx, &owner, &id).await.map_err(db_error)?;
                json!({"ok":true,"deleted":true})
            } else {
                json!({"ok":true,"file":file.wire_metadata(None),"base64":B64.encode(&file.bytes)})
            }
        }
        "/files/mount-get" => {
            if !exact(body, &["id", "bucket"]) {
                return Err("WIRE.BAD_REQUEST");
            }
            let bucket = text(body, "bucket")?;
            if !allowed(facts, "files", bucket) {
                return Err("WIRE.NOT_EXPOSED");
            }
            let id = text(body, "id")?.parse().map_err(|_| "WIRE.BAD_VALUE")?;
            let file = file_store(rt, s)?.get_in_bucket(tx, &owner, &id, bucket).await.map_err(file_read_error)?.ok_or("WIRE.NOT_FOUND")?;
            json!({"ok":true,"file":file.wire_metadata(None),"base64":B64.encode(&file.bytes)})
        }
        "/events/read" => {
            if !exact(body, &["stream", "after", "limit"]) {
                return Err("WIRE.BAD_REQUEST");
            }
            let stream = text(body, "stream")?;
            if !allowed(facts, "events", stream) {
                return Err("WIRE.NOT_EXPOSED");
            }
            let limit = body["limit"].as_i64().filter(|n| (1..=100).contains(n)).ok_or("WIRE.BAD_VALUE")?;
            let page =
                aip_execution::events::Store::new(s).map_err(db_error)?.scan(tx, &owner, stream, text(body, "after")?, limit).await.map_err(|e| {
                    match e {
                        aip_execution::events::Error::CursorExpired => "WIRE.CURSOR_EXPIRED",
                        aip_execution::events::Error::InvalidEvent => "WIRE.BAD_VALUE",
                        _ => "WIRE.DB_UNAVAILABLE",
                    }
                })?;
            page.wire_success()
        }
        "/events/head" => {
            if !exact(body, &["stream"]) {
                return Err("WIRE.BAD_REQUEST");
            }
            let stream = text(body, "stream")?;
            if !allowed(facts, "events", stream) {
                return Err("WIRE.NOT_EXPOSED");
            }
            let head = aip_execution::events::Store::new(s).map_err(db_error)?.head(tx, &owner, stream).await.map_err(|e| match e {
                aip_execution::events::Error::InvalidEvent => "WIRE.BAD_VALUE",
                _ => "WIRE.DB_UNAVAILABLE",
            })?;
            json!({"ok":true,"cursor":head})
        }
        path if path.starts_with("/messages/") => crate::messaging_transport::handle(tx, rt, facts, s, &owner, path, body).await?,
        path if path.starts_with("/oauth/") => crate::oauth_transport::handle(rt.infrastructure.user_oauth.as_deref(), &owner, path, body).await?,
        _ => return Err("WIRE.NOT_FOUND"),
    };
    Ok(response)
}

/// Per principal, matching the 64 MiB message quota. Counted at submission, so outputs written afterwards by jobs that are
/// already running can overshoot by at most the 100 active jobs' 1 MiB result limit.
const MAX_RETAINED_JOB_BYTES: i64 = 64 * 1024 * 1024;
const GC_BATCH: i64 = 1000;
const GC_BATCHES_PER_SWEEP: usize = 10;
const EVENTS_SWEEP_INTERVAL: Duration = Duration::from_secs(600);

/// What one collector sweep is asked to clean beyond jobs, files and effects.
struct Sweep<'a> {
    messages: bool,
    retention: crate::infrastructure::Retention,
    /// Topics with a configured handler. Their rows belong to the relay until dispatched.
    handled_topics: &'a [String],
    /// Event expiry reads the whole events table, so it runs on a slower cadence than the rest of the sweep.
    events: bool,
    /// The definition declares workflows, so their tables exist.
    workflows: bool,
}

async fn collect_expired(db: &mut Client, s: &str, sweep: &Sweep<'_>) -> Result<()> {
    let tx = db.transaction().await.map_err(db_error)?;
    tx.batch_execute("SET LOCAL lock_timeout='2s'; SET LOCAL statement_timeout='5s'").await.map_err(db_error)?;
    tx.query_one("SELECT pg_advisory_xact_lock_shared(1095323725,hashtext($1))", &[&s]).await.map_err(db_error)?;
    if !tx
        .query_one("SELECT pg_try_advisory_xact_lock(1095323726,hashtext($1))", &[&s])
        .await
        .map_err(db_error)?
        .try_get::<_, bool>(0)
        .map_err(db_error)?
    {
        return Ok(());
    }
    Store::new(s).map_err(store_error)?.expire_payloads(&tx).await.map_err(store_error)?;
    if sweep.workflows {
        aip_execution::workflow::Store::new(s).map_err(store_error)?.expire_payloads(&tx).await.map_err(store_error)?;
    }
    // A concurrent redrive may hold the job row while the collector still
    // sees its previously committed, expired result window. Do not redact
    // effect receipts without owning the same job fence as redrive/dispatch.
    // Skip a locked job rather than blocking unrelated cleanup.
    tx.execute(
        &format!(
            "UPDATE {s}.aip_effects SET result=NULL WHERE ctid IN (SELECT e.ctid FROM {s}.aip_effects e \
             JOIN {s}.aip_jobs j ON e.run_id=j.id WHERE j.state IN ('SUCCEEDED','FAILED','CANCELLED') \
             AND j.result_expires_at<=clock_timestamp() AND e.result IS NOT NULL LIMIT 1000 FOR UPDATE OF j SKIP LOCKED)"
        ),
        &[],
    )
    .await
    .map_err(db_error)?;
    tx.execute(
        &format!("DELETE FROM {s}.aip_files WHERE handle IN (SELECT handle FROM {s}.aip_files WHERE expires_at<=clock_timestamp() LIMIT 1000)"),
        &[],
    )
    .await
    .map_err(db_error)?;
    if sweep.messages {
        aip_execution::messages::MessageStore::new(s)
            .map_err(|_| "WIRE.DB_UNAVAILABLE")?
            .cleanup_expired(&tx, 1000)
            .await
            .map_err(|_| "WIRE.DB_UNAVAILABLE")?;
    }
    // Trigger principals have no retained-history cap, so tombstones must be removed at least as fast as triggers create them.
    // A sweep runs every minute; several batches per sweep keep up with far more than the former 100 jobs per minute.
    for _ in 0..GC_BATCHES_PER_SWEEP {
        let old: Vec<String> = tx
            .query(
                &format!("SELECT id::text FROM {s}.aip_jobs WHERE state IN ('SUCCEEDED','FAILED','CANCELLED') AND result_expires_at<clock_timestamp()-interval '30 days' LIMIT {GC_BATCH} FOR UPDATE SKIP LOCKED"),
                &[],
            )
            .await
            .map_err(db_error)?
            .iter()
            .map(|row| row.try_get(0))
            .collect::<std::result::Result<_, _>>().map_err(db_error)?;
        if old.is_empty() {
            break;
        }
        tx.execute(&format!("DELETE FROM {s}.aip_effects WHERE run_id=ANY($1::text[]::uuid[])"), &[&old]).await.map_err(db_error)?;
        tx.execute(&format!("DELETE FROM {s}.aip_jobs WHERE id=ANY($1::text[]::uuid[])"), &[&old]).await.map_err(db_error)?;
        if (old.len() as i64) < GC_BATCH {
            break;
        }
    }
    if !sweep.handled_topics.is_empty() {
        // A dispatch row means the relay already turned the outbox row into a job; both are history once the job record is gone.
        let infra = aip_execution::infrastructure_schema(s).map_err(|_| "WIRE.BAD_CONFIGURATION")?;
        let days = i32::try_from(sweep.retention.outbox_dispatched_days).map_err(|_| "WIRE.BAD_CONFIGURATION")?;
        for _ in 0..GC_BATCHES_PER_SWEEP {
            let removed = tx
                .execute(
                    &format!(
                        "WITH old AS (SELECT outbox_id,outbox_created_at FROM {infra}.aip_outbox_dispatch WHERE dispatched_at<clock_timestamp()-make_interval(days=>$1) ORDER BY dispatched_at LIMIT {GC_BATCH} FOR UPDATE SKIP LOCKED), \
                         gone AS (DELETE FROM {s}.aip_outbox o USING old WHERE o.id=old.outbox_id AND o.created_at=old.outbox_created_at) \
                         DELETE FROM {infra}.aip_outbox_dispatch d USING old WHERE d.outbox_id=old.outbox_id AND d.outbox_created_at=old.outbox_created_at"
                    ),
                    &[&days],
                )
                .await
                .map_err(db_error)?;
            if (removed as i64) < GC_BATCH {
                break;
            }
        }
    }
    if let Some(days) = sweep.retention.outbox_unhandled_days {
        // Rows of a topic nothing consumes. They are written in id order, so the oldest unhandled rows come first and the
        // walk stops at the first one that is still young; a sweep never reads past the head of the table.
        let days = i32::try_from(days).map_err(|_| "WIRE.BAD_CONFIGURATION")?;
        for _ in 0..GC_BATCHES_PER_SWEEP {
            let removed = tx
                .execute(
                    &format!(
                        "WITH head AS (SELECT id,created_at FROM {s}.aip_outbox WHERE NOT (topic = ANY($1::text[])) ORDER BY id LIMIT {GC_BATCH}) \
                         DELETE FROM {s}.aip_outbox o USING head WHERE o.id=head.id AND o.created_at=head.created_at \
                         AND NOT (o.topic = ANY($1::text[])) AND o.created_at<clock_timestamp()-make_interval(days=>$2)"
                    ),
                    &[&sweep.handled_topics, &days],
                )
                .await
                .map_err(db_error)?;
            if (removed as i64) < GC_BATCH {
                break;
            }
        }
    }
    if sweep.events {
        if let Some(days) = sweep.retention.events_days {
            aip_execution::events::Store::new(s)
                .map_err(|_| "WIRE.BAD_CONFIGURATION")?
                .expire_older_than(&tx, i64::from(days), 1000)
                .await
                .map_err(|_| "WIRE.DB_UNAVAILABLE")?;
        }
    }
    tx.commit().await.map_err(db_error)
}

// Maintenance lanes have their own owned task set. A stalled trigger or GC
// cannot hold the dispatcher loop, and no sweep overlaps its own next tick.
async fn maintenance(rt: Arc<Runtime>, facts: Arc<Value>, wire: IdWire, worker: String) {
    use crate::relational_jobs::{next_sweep_start, observed_maintenance, MaintenanceBackend, MaintenanceLane};
    let schedules = async {
        let mut cursor = 0;
        loop {
            let start = next_sweep_start(&mut cursor, rt.infrastructure.triggers.schedules.len());
            if !rt.infrastructure.triggers.schedules.is_empty()
                && observed_maintenance(MaintenanceBackend::Postgres, MaintenanceLane::Schedule, async {
                    fire_schedules(&rt, &facts, wire, start).await
                })
                .await
                .is_err()
            {
                crate::log_line!("{{\"event\":\"schedule_sweep_failed\"}}");
            }
            tokio::time::sleep(SCHEDULE_TICK).await;
        }
    };
    let outbox = async {
        let mut cursor = 0;
        loop {
            let start = next_sweep_start(&mut cursor, rt.infrastructure.triggers.outbox.len());
            if !rt.infrastructure.triggers.outbox.is_empty() {
                if let Err(code) =
                    observed_maintenance(MaintenanceBackend::Postgres, MaintenanceLane::Outbox, relay_outbox(&rt, &facts, wire, start)).await
                {
                    crate::log_line!("{}", json!({"event":"outbox_relay_failed","code":code}));
                }
            }
            tokio::time::sleep(OUTBOX_TICK).await;
        }
    };
    let messages = async {
        let mut cursor = 0;
        loop {
            let start = next_sweep_start(&mut cursor, rt.infrastructure.triggers.messages.len());
            if !rt.infrastructure.triggers.messages.is_empty() {
                if let Err(code) =
                    observed_maintenance(MaintenanceBackend::Postgres, MaintenanceLane::Message, relay_messages(&rt, &facts, wire, &worker, start))
                        .await
                {
                    crate::log_line!("{}", json!({"event":"message_relay_failed","code":code}));
                }
            }
            tokio::time::sleep(OUTBOX_TICK).await;
        }
    };
    let cleanup = async {
        let cleanup_messages = should_cleanup_messages(rt.infrastructure.messaging, &facts);
        let handled_topics: Vec<String> = rt.infrastructure.triggers.outbox.iter().map(|handler| handler.topic.clone()).collect();
        let mut events_swept: Option<tokio::time::Instant> = None;
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let events = events_swept.is_none_or(|at| at.elapsed() >= EVENTS_SWEEP_INTERVAL);
            let result = observed_maintenance(MaintenanceBackend::Postgres, MaintenanceLane::Cleanup, async {
                let mut db = connect(&rt).await?;
                let s = schema(&rt)?;
                let sweep = Sweep {
                    messages: cleanup_messages,
                    retention: rt.infrastructure.retention,
                    handled_topics: &handled_topics,
                    events,
                    workflows: workflows::declared(&facts),
                };
                collect_expired(&mut db, s, &sweep).await?;
                let _ = db.release().await;
                Ok(())
            })
            .await;
            if result.is_ok() {
                if events {
                    events_swept = Some(tokio::time::Instant::now());
                }
            } else {
                crate::log_line!("{{\"event\":\"job_gc_failed\"}}");
            }
        }
    };
    let workflow = async {
        loop {
            if workflows::declared(&facts) {
                if let Err(code) =
                    observed_maintenance(MaintenanceBackend::Postgres, MaintenanceLane::Workflow, workflows::sweep(&rt, &facts, wire)).await
                {
                    crate::log_line!("{}", json!({"event":"workflow_sweep_failed","code":code}));
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    };
    tokio::join!(schedules, outbox, messages, cleanup, workflow);
}

pub(crate) async fn supervisor(rt: Arc<Runtime>, facts: Arc<Value>, wire: IdWire) {
    use crate::job_pools::{observe_claim, observe_lease_event, set_pool, ClaimOutcome, LeaseEvent, Slot};
    use crate::relational_jobs::{observed_maintenance, MaintenanceBackend, MaintenanceLane};
    let mut tasks = tokio::task::JoinSet::new();
    let worker =
        format!("{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    let mut maintenance_tasks = tokio::task::JoinSet::new();
    maintenance_tasks.spawn(maintenance(rt.clone(), facts.clone(), wire, worker.clone()));
    maintenance_tasks.spawn(sample_queue_depth(rt.clone(), facts.clone()));
    let priorities = crate::relational_jobs::claim_priorities(&facts);
    // The server validated the plan before it started; an unusable plan here serves nothing instead of everything.
    let pools = crate::job_pools::plan(&facts, rt.infrastructure.job_pools.as_ref(), rt.infrastructure.resource_limits.jobs).unwrap_or_default();
    let running: Vec<Arc<std::sync::atomic::AtomicUsize>> = pools.iter().map(|_| Arc::default()).collect();
    let declared = Arc::new(crate::job_pools::declared_queues(&facts));
    let drain = rt.infrastructure.drain.clone();
    loop {
        // FINAL-06: once the server drains, nothing new is claimed or fired; the runs already started finish (or the server aborts
        // this loop at the end of the grace period and their leases expire for a takeover).
        if drain.is_draining() {
            maintenance_tasks.abort_all();
            while tasks.join_next().await.is_some() {}
            return;
        }
        for (pool, running) in pools.iter().zip(&running) {
            while running.load(std::sync::atomic::Ordering::SeqCst) < pool.cap && !drain.is_draining() {
                let claim = observed_maintenance(MaintenanceBackend::Postgres, MaintenanceLane::Claim, async {
                    let mut db = connect(&rt).await?;
                    let tx = db.transaction().await.map_err(db_error)?;
                    let s = schema(&rt)?;
                    let store = Store::new(s).map_err(store_error)?;
                    tx.batch_execute("SET LOCAL lock_timeout='2s'; SET LOCAL statement_timeout='5s'").await.map_err(db_error)?;
                    tx.query_one("SELECT pg_advisory_xact_lock_shared(1095323725,hashtext($1))", &[&s]).await.map_err(db_error)?;
                    let claimed = store.claim_scoped(&tx, &worker, &priorities, &pool.scope).await.map_err(store_error)?;
                    // An unacknowledged claim may be committed, but must not launch
                    // a worker. The durable lease recovers it instead.
                    tx.commit().await.map_err(db_error)?;
                    Ok((claimed, db))
                })
                .await;
                let Ok((claimed, db)) = claim else {
                    observe_claim(MaintenanceBackend::Postgres, &pool.name, ClaimOutcome::Error);
                    break;
                };
                if let Some(lease) = claimed.lease {
                    observe_claim(MaintenanceBackend::Postgres, &pool.name, ClaimOutcome::Claimed);
                    if lease.reclaimed {
                        observe_lease_event(
                            MaintenanceBackend::Postgres,
                            crate::job_pools::queue_of(&declared, &lease.operation),
                            LeaseEvent::Reclaimed,
                        );
                    }
                    let (rt, facts) = (rt.clone(), facts.clone());
                    let slot = Slot::take(running);
                    tasks.spawn(async move {
                        let _slot = slot;
                        execute(rt, facts, wire, lease).await;
                    });
                } else {
                    let outcome = if claimed.contended { ClaimOutcome::Contended } else { ClaimOutcome::Empty };
                    observe_claim(MaintenanceBackend::Postgres, &pool.name, outcome);
                    let _ = db.release().await;
                    break;
                }
                // An acknowledged claim must not be discarded just because the
                // separately bounded pool reset is slow or fails.
                let _ = db.release().await;
            }
            set_pool(MaintenanceBackend::Postgres, &pool.name, running.load(std::sync::atomic::Ordering::SeqCst), pool.cap);
        }
        tokio::select! {
            _=tokio::time::sleep(Duration::from_millis(100))=>{},
            _=drain.begun()=>{},
            Some(result)=tasks.join_next(),if !tasks.is_empty()=> {if result.is_err(){crate::log_line!("{{\"event\":\"job_task_failed\"}}");}},
            _=maintenance_tasks.join_next()=> {
                crate::log_line!("{{\"event\":\"job_maintenance_task_failed\"}}");
                return;
            },
        }
    }
}

/// Samples the jobs table every few seconds for the per-queue depth gauges. A failed or slow sample keeps the previous values and
/// counts an error; it never blocks claiming.
async fn sample_queue_depth(rt: Arc<Runtime>, facts: Arc<Value>) {
    use crate::job_pools::{observe_sample_error, record_depth, Depth, DepthRow};
    use crate::relational_jobs::MaintenanceBackend;
    const INTERVAL: Duration = Duration::from_secs(2);
    loop {
        let sampled = tokio::time::timeout(Duration::from_secs(5), async {
            let db = connect(&rt).await?;
            let table = format!("{}.aip_jobs", schema(&rt)?);
            let rows = db
                .query(
                    &format!(
                        "SELECT operation, \
                           count(*) FILTER (WHERE state='QUEUED' AND next_run_at<=clock_timestamp() AND run_deadline>clock_timestamp())::bigint, \
                           count(*) FILTER (WHERE state='QUEUED' AND next_run_at>clock_timestamp())::bigint, \
                           count(*) FILTER (WHERE state IN ('RUNNING','CANCEL_REQUESTED') AND lease_until>clock_timestamp())::bigint, \
                           count(*) FILTER (WHERE state='RUNNING' AND lease_until<=clock_timestamp())::bigint, \
                           COALESCE(extract(epoch FROM clock_timestamp()-min(next_run_at) FILTER (WHERE state='QUEUED' AND next_run_at<=clock_timestamp() AND run_deadline>clock_timestamp())),0)::float8 \
                         FROM {table} WHERE state IN ('QUEUED','RUNNING','CANCEL_REQUESTED') GROUP BY operation"
                    ),
                    &[],
                )
                .await
                .map_err(db_error)?;
            let _ = db.release().await;
            let mut out = Vec::with_capacity(rows.len());
            for row in rows {
                let count = |i: usize| row.try_get::<_, i64>(i).map(|n| n.max(0) as u64).map_err(db_error);
                out.push(DepthRow {
                    operation: row.try_get(0).map_err(db_error)?,
                    depth: Depth {
                        ready: count(1)?,
                        delayed: count(2)?,
                        running: count(3)?,
                        expired: count(4)?,
                        oldest_ready_seconds: row.try_get::<_, f64>(5).map_err(db_error)?.max(0.0),
                    },
                });
            }
            Ok::<_, &'static str>(out)
        })
        .await;
        match sampled {
            Ok(Ok(rows)) => record_depth(MaintenanceBackend::Postgres, &facts, rows),
            _ => observe_sample_error(MaintenanceBackend::Postgres),
        }
        tokio::time::sleep(INTERVAL).await;
    }
}
async fn execute(rt: Arc<Runtime>, facts: Arc<Value>, wire: IdWire, lease: Lease) {
    // SEC-02: a run queued under a tenant executes inside that tenant's fence (and finds its own owner string again).
    let owner = lease.owner.clone();
    spike_v3_write::tenant_ctx::run_as_owner(&owner, Box::pin(execute_in_tenant(rt, facts, wire, lease))).await;
}

async fn execute_in_tenant(rt: Arc<Runtime>, facts: Arc<Value>, wire: IdWire, lease: Lease) {
    // The run has its own active span. Nested ctx.jobs.run steps use it as their parent and keep the same durable lease.
    let trace_ctx = match &lease.trace_id {
        Some(stored) => aip_execution::trace_context::TraceContext::from_job_value(stored),
        None => aip_execution::trace_context::TraceContext::generate(),
    }
    .with_span_id(crate::otlp::random_span_id());
    aip_execution::trace_context::scope(async move {
        aip_execution::trace_context::set(trace_ctx);
        execute_inner(rt, facts, wire, lease).await;
    })
    .await;
}

fn export_job_span(rt: &Runtime, lease: &Lease, state: &str, code: Option<&str>, started: std::time::Instant) {
    export_job_execution_span(rt, lease, &lease.operation, 0, state, code, started);
}

fn export_job_execution_span(
    rt: &Runtime,
    lease: &Lease,
    operation: &str,
    depth: usize,
    state: &str,
    code: Option<&str>,
    started: std::time::Instant,
) {
    if let Some(otlp) = &rt.infrastructure.otlp_exporter {
        // The active execution scope holds this span and its actual parent: an HTTP request or a containing job step.
        let context = aip_execution::trace_context::current().unwrap_or_else(aip_execution::trace_context::TraceContext::generate);
        otlp.export_span(job_span_data(&context, operation, &lease.run_id.to_string(), lease.epoch, depth, state, code, started));
    }
}

/// The trace id an operator finds in the collector for this run, from the stored value (`<trace>` or `<trace>-<span>`). A missing or
/// malformed value logs all zeros, which is never a valid id, so a corrupt row cannot put free text or a made-up trace in a log line.
fn lease_trace_id(lease: &Lease) -> String {
    let stored = lease.trace_id.as_deref().unwrap_or_default();
    let trace = stored.split_once('-').map_or(stored, |(trace, _)| trace);
    let valid = trace.len() == 32 && trace.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) && trace.bytes().any(|b| b != b'0');
    if valid {
        trace.to_owned()
    } else {
        "0".repeat(32)
    }
}

#[allow(clippy::too_many_arguments)]
fn export_effect_span(
    rt: &Runtime,
    lease: &Lease,
    span_id: String,
    op: &str,
    declared_name: Option<&str>,
    depth: usize,
    failure: Option<&str>,
    started: std::time::Instant,
) {
    if let Some(otlp) = &rt.infrastructure.otlp_exporter {
        let context = aip_execution::trace_context::current().unwrap_or_else(aip_execution::trace_context::TraceContext::generate);
        otlp.export_span(effect_span_data(&context, span_id, &lease.run_id.to_string(), op, declared_name, depth, failure, started));
    }
}

async fn execute_inner(rt: Arc<Runtime>, facts: Arc<Value>, wire: IdWire, lease: Lease) {
    let started = std::time::Instant::now();
    let Ok(store) = schema(&rt).and_then(|s| Store::new(s).map_err(store_error)) else { return };
    let grant: DurablePrincipal = match serde_json::from_value(lease.grant.clone()) {
        Ok(g) => g,
        Err(_) => {
            settle_stopped_run(&rt, &facts, wire, &store, &lease, None, &Err("WIRE.UNAUTHENTICATED"), None, None, None, started).await;
            return;
        }
    };
    let admitted = tokio::time::timeout(HEARTBEAT_OUTAGE_TOLERANCE, async {
        crate::relational_jobs::check_job_grant_identity(&grant, lease.actor, &lease.owner)?;
        let mut db = connect(&rt).await?;
        let tx = db.transaction().await.map_err(db_error)?;
        guard(&tx, &rt, &grant).await?;
        // SEC-07: a delegated job runs only while its grant is valid (checked FOR SHARE, so a revocation waits for this transaction).
        if let Some(d) = spike_v3_write::delegation::from_job_grant(&lease.grant, lease.actor) {
            let id = d.grant_id.unwrap_or(0);
            if !spike_v3_write::delegation::grant_still_active(&tx, id, d.grantee, &d.subject).await.map_err(|e| e.code)? {
                return Err("WIRE.FORBIDDEN");
            }
        }
        locked_lease(&tx, &rt, &lease).await?;
        if lease.deployment != rt.deployment.as_ref().unwrap().expected_digest
            || lease.contract != spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire)
        {
            return Err("WIRE.DEPLOYMENT_CHANGED");
        }
        if lease.implementation != bundle(&rt)? {
            return Err("WIRE.IMPLEMENTATION_CHANGED");
        }
        let caller = authorize(&tx, &facts, &lease.operation, &lease.input, lease.actor, wire).await?;
        locked_lease(&tx, &rt, &lease).await?;
        let sample = tokio::time::Instant::now();
        let remaining: i64 = tx
            .query_one(
                &format!("SELECT floor(extract(epoch FROM (LEAST(attempt_deadline,run_deadline)-clock_timestamp()))*1000)::bigint FROM {}.aip_jobs WHERE id=$1", schema(&rt)?),
                &[&lease.run_id],
            )
            .await
            .map_err(db_error)?
            .try_get(0).map_err(db_error)?;
        let attempt_deadline = crate::relational_jobs::attempt_deadline_from_sample(sample, remaining)?;
        tx.commit().await.map_err(db_error)?;
        // Admission already completed; a failed pool reset discards the connection
        // but must not consume another business attempt.
        let _ = db.release().await;
        Ok((caller, attempt_deadline))
    })
    .await
    .unwrap_or(Err("WIRE.DB_UNAVAILABLE"));
    let (caller, attempt_deadline) = match admitted {
        Ok(c) => c,
        Err(code) => {
            settle_stopped_run(&rt, &facts, wire, &store, &lease, Some(&grant), &Err(code), None, None, None, started).await;
            return;
        }
    };
    if attempt_deadline <= tokio::time::Instant::now() {
        settle_stopped_run(&rt, &facts, wire, &store, &lease, Some(&grant), &Err("WIRE.DEADLINE_EXCEEDED"), None, None, None, started).await;
        return;
    }
    let config = rt.extensions.as_ref().unwrap();
    let mut worker =
        match spike_v4_worker::Worker::try_start_configured(config.lang, config.dir.to_str().unwrap(), rt.infrastructure.worker_launch.clone()).await
        {
            Ok(w) => w,
            Err(_) => {
                settle_stopped_run(&rt, &facts, wire, &store, &lease, Some(&grant), &Err("WIRE.WORKER_FAILED"), None, None, None, started).await;
                return;
            }
        };
    let mut host = Host {
        rt: rt.clone(),
        facts: facts.clone(),
        wire,
        lease: lease.clone(),
        grant: grant.clone(),
        prefix: String::new(),
        depth: 0,
        budget: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        capabilities: facts["operations"][&lease.operation]["access"]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(_, grant)| **grant == true)
            .map(|(name, _)| name.clone())
            .collect(),
        nested_authorizations: Vec::new(),
        effect_span_id: String::new(),
        refusal: Default::default(),
        retry_wait_ms: Default::default(),
    };
    // The wait `ctx.retryLater(reason, {afterMs})` asked for; the store bounds it.
    let mut retry_after_ms: Option<i64> = None;
    // The provider's `Retry-After` of a retryable provider status, when the integration honours it.
    let mut retry_hint_ms: Option<i64> = None;
    // What `ctx.reject(code, message)` said, kept for the run's status. Everything else about the failure stays a platform code.
    let mut rejection: Option<aip_execution::Rejection> = None;
    let result = {
        let future = crate::relational_jobs::within_attempt_deadline(attempt_deadline, async {
            spike_v4_worker::invoke_job(&mut worker, &facts, &lease.operation, &lease.input, &caller, wire, &mut host).await.map_err(|e| {
                retry_after_ms = spike_v4_worker::retry_after_ms(&e);
                // A provider's Retry-After is a floor under the backoff, not a replacement for it (D-8b).
                retry_hint_ms = spike_v4_worker::retry_status_wait_ms(&e);
                rejection = spike_v4_worker::job_rejection(&e).map(|(app_code, message)| aip_execution::Rejection { app_code, message });
                e.code
            })
        });
        tokio::pin!(future);
        let monitor = async {
            let mut timer = tokio::time::interval(Duration::from_millis(250));
            let mut last_beat = tokio::time::Instant::now();
            loop {
                let deadline = last_beat + HEARTBEAT_OUTAGE_TOLERANCE;
                let beat = bounded_heartbeat(deadline, async {
                    timer.tick().await;
                    let mut db = connect(&rt).await?;
                    let tx = db.transaction().await.map_err(db_error)?;
                    guard(&tx, &rt, &grant).await?;
                    locked_lease(&tx, &rt, &lease).await?;
                    if bundle(&rt)? != lease.implementation {
                        return Err("WIRE.IMPLEMENTATION_CHANGED");
                    }
                    authorize(&tx, &facts, &lease.operation, &lease.input, lease.actor, wire).await?;
                    if !store.heartbeat(&tx, &lease).await.map_err(store_error)? {
                        return Err::<(), _>("WIRE.LEASE_LOST");
                    }
                    tx.commit().await.map_err(db_error)?;
                    let _ = db.release().await;
                    Ok(())
                })
                .await;
                match beat {
                    Ok(()) => last_beat = tokio::time::Instant::now(),
                    // A migration holding the deployment lock, a saturated pool or a restarting database fails single
                    // heartbeats. The lease lasts 30s, so keep the worker alive and try again until the last good beat
                    // is old enough that the lease could be at risk; only then is the job given back for a retry.
                    Err("WIRE.DB_UNAVAILABLE") if last_beat.elapsed() < HEARTBEAT_OUTAGE_TOLERANCE => {}
                    Err(code) => return Err::<(), &'static str>(code),
                }
            }
        };
        tokio::pin!(monitor);
        // Poll both futures while heartbeat waits for a capability transaction's row lock.
        tokio::select! {
            result=&mut future=>result,
            result=&mut monitor=>result.and(Err("WIRE.LEASE_LOST")),
        }
    };
    let result = stopped_worker_outcome(result, worker.stop_checked().await.is_ok());
    settle_stopped_run(&rt, &facts, wire, &store, &lease, Some(&grant), &result, retry_after_ms, retry_hint_ms, rejection.as_ref(), started).await;
}

// Admission and spawn failures have no running worker, but a recovered run
// can already have a journal or a concurrent cancellation. Use the same
// outcome-only retry and reconciliation path as an observed worker stop.
#[allow(clippy::too_many_arguments)]
async fn settle_stopped_run(
    rt: &Arc<Runtime>,
    facts: &Arc<Value>,
    wire: IdWire,
    store: &Store,
    lease: &Lease,
    grant: Option<&DurablePrincipal>,
    result: &Result<Value>,
    retry_after_ms: Option<i64>,
    retry_hint_ms: Option<i64>,
    rejection: Option<&aip_execution::Rejection>,
    started: std::time::Instant,
) {
    // The worker is gone; what is left is recording how the run ended. A step that fails before the decision changed nothing, so it is
    // tried again a few times: giving up silently would leave a cancelled run in CANCEL_REQUESTED until its lease expires, and it would
    // then fail as CANCELLATION_UNCONFIRMED although the stop was observed.
    use crate::relational_jobs::{observe_abandoned_settlement, observe_settlement, MaintenanceBackend, SettlementEvent};
    let backend = MaintenanceBackend::Postgres;
    let mut outcome_unknown = None;
    let mut last_failure = "";
    let mut decided = None;
    for attempt in 0..SETTLE_ATTEMPTS {
        if attempt > 0 {
            tokio::time::sleep(SETTLE_BACKOFF * 2u32.pow(attempt as u32 - 1)).await;
        }
        let mut attempted_outcome = None;
        let settlement = tokio::time::timeout(
            SETTLE_ATTEMPT_TIMEOUT,
            settle_attempt(
                rt,
                facts,
                wire,
                store,
                lease,
                grant,
                result,
                retry_after_ms,
                retry_hint_ms,
                rejection,
                outcome_unknown.as_ref(),
                &mut attempted_outcome,
            ),
        )
        .await;
        match settlement_after_deadline(settlement.ok(), attempted_outcome) {
            Settlement::Decided { state, code } => {
                observe_settlement(backend, SettlementEvent::Confirmed);
                decided = Some((state, code));
                break;
            }
            Settlement::OwnershipLost => {
                observe_settlement(backend, SettlementEvent::LeaseLost);
                crate::job_pools::observe_lease_event(
                    backend,
                    crate::job_pools::queue_of(&crate::job_pools::declared_queues(facts), &lease.operation),
                    crate::job_pools::LeaseEvent::Lost,
                );
                last_failure = "lease ownership lost";
                break;
            }
            Settlement::Transient(step) => {
                observe_settlement(backend, SettlementEvent::PrecommitError);
                last_failure = step;
            }
            Settlement::AckUnknown(expected) => {
                observe_settlement(backend, SettlementEvent::AckUnknown);
                outcome_unknown = Some(expected);
                last_failure = "outcome commit";
            }
        }
    }
    match decided {
        Some((state, code)) => {
            crate::metrics::observe_job(&lease.operation, state, code, started.elapsed());
            export_job_span(rt, lease, state, code, started);
            // One line per decided attempt: the run id a caller already holds, the attempt's state and platform code. Never input, output,
            // worker text or a business message, so an operator can correlate a failed run without the log becoming a data store.
            crate::log_line!(
                "{}",
                json!({"event":"job_attempt_finished","id":lease.run_id.to_string(),"attempt":lease.attempt,"state":state,"code":code,
                "elapsedMs":started.elapsed().as_millis(),"traceId":lease_trace_id(lease)})
            );
        }
        // The lease still guards the run: it expires and the run is claimed again or failed by the usual recovery.
        None => {
            observe_abandoned_settlement(backend, outcome_unknown.is_some());
            crate::log_line!(
                "{{\"event\":\"job_settlement_abandoned\",\"id\":\"{}\",\"epoch\":{},\"traceId\":\"{}\",\"step\":\"{last_failure}\"}}",
                lease.run_id,
                lease.epoch,
                lease_trace_id(lease)
            )
        }
    }
}

/// Settlement of one run after its worker stopped. Each attempt opens its own transaction.
const SETTLE_ATTEMPTS: usize = 3;
const SETTLE_BACKOFF: Duration = Duration::from_millis(100);
// Bound the whole DB attempt, including stalled BEGIN, queries and session reset.
const SETTLE_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(20);
// The existing settlement SQL timeout does not bound a lost network response.
const SETTLE_COMMIT_ACK_TIMEOUT: Duration = Duration::from_secs(5);

async fn settlement_acknowledged<E>(commit: impl std::future::Future<Output = std::result::Result<(), E>>, timeout: Duration) -> bool {
    matches!(tokio::time::timeout(timeout, commit).await, Ok(Ok(())))
}

enum Settlement {
    /// The run's end was decided and recorded (or there was nothing left to record). `state` and `code` are what metrics and spans report.
    Decided { state: &'static str, code: Option<&'static str> },
    /// The lease no longer owns this run; another settlement attempt cannot change that.
    OwnershipLost,
    /// A step before the decision failed. Nothing was changed, so another attempt may succeed.
    Transient(&'static str),
    /// The outcome COMMIT did not answer: the next bounded attempt checks the exact current attempt before it reports a result.
    AckUnknown(OutcomeExpectation),
}

// Dropping a timed-out transaction before COMMIT cannot record an outcome.
// Once COMMIT may have been sent, however, only exact reconciliation may decide it.
fn settlement_after_deadline(settlement: Option<Settlement>, attempted_outcome: Option<OutcomeExpectation>) -> Settlement {
    match (settlement, attempted_outcome) {
        (Some(settlement), _) => settlement,
        (None, Some(expected)) => Settlement::AckUnknown(expected),
        (None, None) => Settlement::Transient("settlement deadline"),
    }
}

#[derive(Clone)]
struct OutcomeExpectation {
    /// The state reported in metrics and spans; `RETRY` is persisted as `QUEUED`.
    state: &'static str,
    code: Option<&'static str>,
    output: Option<Value>,
    // Acknowledged cancellation preserves the preceding attempt's error in
    // storage, but metrics still report CANCELLED without a new error code.
    stored_error: Option<String>,
}

impl OutcomeExpectation {
    fn cancelled(prior_error: Option<String>) -> Self {
        Self { state: "CANCELLED", code: None, output: None, stored_error: prior_error }
    }

    fn new(state: &'static str, code: Option<&'static str>, output: Option<Value>) -> Self {
        Self { state, code, output, stored_error: code.map(str::to_owned) }
    }

    fn matches(&self, row: &tokio_postgres::Row, lease: &Lease) -> std::result::Result<bool, tokio_postgres::Error> {
        let stored_state: String = row.try_get(0)?;
        let state_matches = match self.state {
            "RETRY" => stored_state == aip_execution::JOB_STATE_QUEUED,
            expected => stored_state == expected,
        };
        let epoch: i64 = row.try_get(1)?;
        let attempt: i32 = row.try_get(2)?;
        let lease_owner: Option<String> = row.try_get(3)?;
        let output: Option<Value> = row.try_get(4)?;
        let error: Option<String> = row.try_get(5)?;
        let lease_cleared: bool = row.try_get(6)?;
        Ok(state_matches
            && epoch == lease.epoch
            && attempt == lease.attempt
            && lease_owner.is_none()
            && lease_cleared
            && output == self.output
            && error == self.stored_error)
    }
}

/// A worker that has not been observed exiting must not publish a success
/// or trigger another attempt. Retain any more specific COMMIT uncertainty.
pub(crate) fn stopped_worker_outcome(result: Result<Value>, stopped: bool) -> Result<Value> {
    if stopped || matches!(result, Err("WIRE.COMMIT_UNKNOWN")) {
        result
    } else {
        Err("WIRE.CANCELLATION_UNCONFIRMED")
    }
}

pub(crate) fn cancellation_can_be_confirmed(result: &Result<Value>, pending: bool) -> bool {
    !pending && !matches!(result, Err("WIRE.CANCELLATION_UNCONFIRMED" | "WIRE.COMMIT_UNKNOWN" | "WIRE.EFFECT_UNKNOWN"))
}

// An unresolved journal prevents reporting success or retrying blindly. Preserve
// an explicitly observed lost COMMIT acknowledgement rather than hiding it behind
// a less specific effect error.
fn settlement_result(result: &Result<Value>, pending: bool) -> Result<Value> {
    if pending && !matches!(result, Err("WIRE.COMMIT_UNKNOWN")) {
        return Err("WIRE.EFFECT_UNKNOWN");
    }
    result.clone()
}

fn settlement_result_after_guard(result: &Result<Value>, checked: Result<()>, pending: bool) -> Result<Value> {
    if matches!(result, Err("WIRE.COMMIT_UNKNOWN")) {
        return Err("WIRE.COMMIT_UNKNOWN");
    }
    if matches!(result, Err("WIRE.CANCELLATION_UNCONFIRMED")) {
        return settlement_result(result, pending);
    }
    settlement_result(&checked.and_then(|()| result.clone()), pending)
}

#[allow(clippy::too_many_arguments)]
async fn settle_attempt(
    rt: &Arc<Runtime>,
    facts: &Arc<Value>,
    wire: IdWire,
    store: &Store,
    lease: &Lease,
    grant: Option<&DurablePrincipal>,
    result: &Result<Value>,
    retry_after_ms: Option<i64>,
    retry_hint_ms: Option<i64>,
    rejection: Option<&aip_execution::Rejection>,
    outcome_unknown: Option<&OutcomeExpectation>,
    attempted_outcome: &mut Option<OutcomeExpectation>,
) -> Settlement {
    let Ok(mut db) = connect(rt).await else { return Settlement::Transient("connect") };
    let Ok(tx) = db.transaction().await else { return Settlement::Transient("begin") };
    if tx.batch_execute("SET LOCAL lock_timeout='2s'; SET LOCAL statement_timeout='5s'").await.is_err() {
        return Settlement::Transient("session");
    }
    if tx.query_one("SELECT pg_advisory_xact_lock_shared(1095323725,hashtext($1))", &[&schema(rt).unwrap()]).await.is_err() {
        return Settlement::Transient("deployment lock");
    }
    let s = schema(rt).unwrap();
    // Only an observed process stop can acknowledge running cancellation. A lookup that failed says nothing about the request,
    // so it is not treated as "no cancellation requested".
    let observed = match tx
        .query_opt(
            &format!("SELECT state,error FROM {s}.aip_jobs WHERE id=$1 AND lease_epoch=$2 AND lease_owner=$3 AND owner=$4 FOR UPDATE"),
            &[&lease.run_id, &lease.epoch, &lease.worker, &lease.owner],
        )
        .await
    {
        Ok(Some(row)) => match (row.try_get::<_, String>(0), row.try_get::<_, Option<String>>(1)) {
            (Ok(state), Ok(error)) => Some((state, error)),
            _ => return Settlement::Transient("cancel lookup decode"),
        },
        Ok(None) => None,
        Err(_) => return Settlement::Transient("cancel lookup"),
    };
    if observed.is_none() {
        // The lease no longer names this run. After an unanswered COMMIT that is how an acknowledgement that did go through looks.
        if let Some(expected) = outcome_unknown {
            let stored = tx
                .query_opt(
                    &format!("SELECT state,lease_epoch,attempt,lease_owner,output,error,lease_until IS NULL FROM {s}.aip_jobs WHERE id=$1 AND owner=$2 FOR UPDATE"),
                    &[&lease.run_id, &lease.owner],
                )
                .await;
            match stored {
                Ok(Some(row)) => match expected.matches(&row, lease) {
                    Ok(true) => return Settlement::Decided { state: expected.state, code: expected.code },
                    Ok(false) => {}
                    Err(_) => return Settlement::Transient("outcome verification decode"),
                },
                Ok(None) => {}
                Err(_) => return Settlement::Transient("outcome verification"),
            }
        }
        return Settlement::OwnershipLost;
    }
    if let Some((_, prior_error)) = observed.filter(|(state, _)| state == "CANCEL_REQUESTED") {
        let pending = tx
            .query_one(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM {s}.aip_effects e JOIN {s}.aip_jobs j ON j.id=e.run_id WHERE e.run_id=$1 AND {})",
                    crate::relational_jobs::PG_UNSETTLED_EFFECT
                ),
                &[&lease.run_id],
            )
            .await;
        let pending = match pending {
            Ok(row) => match row.try_get::<_, bool>(0) {
                Ok(pending) => pending,
                Err(_) => return Settlement::Transient("cancel effects decode"),
            },
            Err(_) => return Settlement::Transient("cancel effects"),
        };
        let (state, code, updated) = if cancellation_can_be_confirmed(result, pending) {
            ("CANCELLED", None, store.acknowledge_cancel(&tx, lease).await)
        } else {
            ("FAILED", Some("WIRE.CANCELLATION_UNCONFIRMED"), store.reject_cancel(&tx, lease, "WIRE.CANCELLATION_UNCONFIRMED").await)
        };
        match updated {
            Ok(true) => {}
            Ok(false) => {
                crate::log_line!(
                    "{{\"event\":\"job_cancel_update_rejected\",\"id\":\"{}\",\"epoch\":{},\"traceId\":\"{}\"}}",
                    lease.run_id,
                    lease.epoch,
                    lease_trace_id(lease)
                );
                return Settlement::Transient("cancel update rejected");
            }
            Err(_) => return Settlement::Transient("cancel update"),
        }
        let expected = if state == "CANCELLED" { OutcomeExpectation::cancelled(prior_error) } else { OutcomeExpectation::new(state, code, None) };
        *attempted_outcome = Some(expected.clone());
        if settlement_acknowledged(tx.commit(), SETTLE_COMMIT_ACK_TIMEOUT).await {
            let _ = db.release().await;
            return Settlement::Decided { state, code };
        }
        // A timed-out COMMIT may already have succeeded. The next attempt
        // checks the exact owner, epoch, attempt and stored outcome.
        return Settlement::AckUnknown(expected);
    }
    let checked = async {
        locked_lease(&tx, rt, lease).await?;
        let grant = grant.ok_or("WIRE.UNAUTHENTICATED")?;
        crate::relational_jobs::check_job_grant_identity(grant, lease.actor, &lease.owner)?;
        guard(&tx, rt, grant).await?;
        if lease.deployment != rt.deployment.as_ref().ok_or("WIRE.NOT_AVAILABLE")?.expected_digest
            || lease.contract != spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire)
        {
            return Err("WIRE.DEPLOYMENT_CHANGED");
        }
        if bundle(rt)? != lease.implementation {
            return Err("WIRE.IMPLEMENTATION_CHANGED");
        }
        authorize(&tx, facts, &lease.operation, &lease.input, lease.actor, wire).await?;
        Ok(())
    }
    .await;
    // A transient failure of settlement itself is not the worker's outcome.
    // In particular it must not replace a known COMMIT_UNKNOWN with DB_UNAVAILABLE
    // and schedule the business operation again.
    match checked {
        Err("WIRE.DB_UNAVAILABLE") => return Settlement::Transient("settlement guard"),
        Err("WIRE.LEASE_LOST") => return Settlement::OwnershipLost,
        _ => {}
    }
    // Authorization refusal must not erase the evidence of a previously sent
    // effect. This also covers recovered attempts refused before worker spawn.
    let pending = match tx
        .query_one(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM {s}.aip_effects e JOIN {s}.aip_jobs j ON j.id=e.run_id WHERE e.run_id=$1 AND {})",
                crate::relational_jobs::PG_UNSETTLED_EFFECT
            ),
            &[&lease.run_id],
        )
        .await
    {
        Ok(row) => match row.try_get::<_, bool>(0) {
            Ok(pending) => pending,
            Err(_) => return Settlement::Transient("settlement effects decode"),
        },
        Err(_) => return Settlement::Transient("settlement effects lookup"),
    };
    let settled = settlement_result_after_guard(result, checked, pending);
    let (mut job_state, mut job_code) = match &settled {
        Ok(_) => ("SUCCEEDED", None),
        Err(code) if retryable(rt, &lease.operation, code) => ("RETRY", Some(*code)),
        Err(code) => ("FAILED", Some(*code)),
    };
    let mut expected_output = settled.as_ref().ok().cloned();
    let updated = match settled {
        Ok(out) => match store.finish(&tx, lease, out).await {
            Err(error) => match error.output_failure_code() {
                Some(code) => {
                    job_state = "FAILED";
                    job_code = Some(code);
                    expected_output = None;
                    store.fail(&tx, lease, code).await
                }
                None => Err(error),
            },
            outcome => outcome,
        },
        Err(code) if retryable(rt, &lease.operation, code) => {
            store.retry_after_state_with_hint(&tx, lease, code, retry_after_ms, retry_hint_ms, backoff(rt, &lease.operation)).await.map(|state| {
                if state == Some("FAILED") {
                    job_state = "FAILED";
                }
                state.is_some()
            })
        }
        // The reason is stored only for the code it belongs to: a pending effect, a lost authorization or a changed deployment replaced the
        // outcome the extension reported, and then its text no longer describes why the run failed.
        Err(code) => match rejection {
            Some(reason) if code == "WIRE.EXTENSION_REJECTED" => store.fail_rejected(&tx, lease, code, reason).await,
            _ => store.fail(&tx, lease, code).await,
        },
    };
    match updated {
        Ok(true) => {}
        Ok(false) => {
            // Observe only lifecycle metadata, not job inputs or outputs. Distinguish
            // lease expiry from an epoch/owner mismatch before changing retry policy.
            let eligibility = tx
                .query_opt(
                    &format!("SELECT state,lease_epoch=$2,COALESCE(lease_owner=$3,false),owner=$4,COALESCE(lease_until>clock_timestamp(),false),COALESCE(attempt_deadline>clock_timestamp(),false),run_deadline>clock_timestamp() FROM {s}.aip_jobs WHERE id=$1"),
                    &[&lease.run_id, &lease.epoch, &lease.worker, &lease.owner],
                )
                .await;
            let lifecycle = match eligibility {
                Ok(Some(row)) => {
                    let decode = || -> std::result::Result<Value, tokio_postgres::Error> {
                        Ok(json!({
                            "state":row.try_get::<_, String>(0)?,
                            "epochMatches":row.try_get::<_, bool>(1)?,
                            "workerMatches":row.try_get::<_, bool>(2)?,
                            "ownerMatches":row.try_get::<_, bool>(3)?,
                            "leaseLive":row.try_get::<_, bool>(4)?,
                            "attemptLive":row.try_get::<_, bool>(5)?,
                            "runLive":row.try_get::<_, bool>(6)?
                        }))
                    };
                    decode().unwrap_or_else(|_| json!({"unavailable":true}))
                }
                Ok(None) => json!({"missing":true}),
                Err(_) => json!({"unavailable":true}),
            };
            crate::log_line!(
                "{}",
                json!({"event":"job_outcome_update_rejected","id":lease.run_id.to_string(),"epoch":lease.epoch,"desiredState":job_state,"code":job_code,"lifecycle":lifecycle})
            );
            return Settlement::Transient("outcome update rejected");
        }
        // A failed statement aborted the transaction: committing it would record nothing.
        Err(_) => return Settlement::Transient("outcome update"),
    }
    *attempted_outcome = Some(OutcomeExpectation::new(job_state, job_code, expected_output.clone()));
    if !settlement_acknowledged(tx.commit(), SETTLE_COMMIT_ACK_TIMEOUT).await {
        crate::log_line!(
            "{{\"event\":\"job_outcome_commit_unknown\",\"id\":\"{}\",\"epoch\":{},\"traceId\":\"{}\"}}",
            lease.run_id,
            lease.epoch,
            lease_trace_id(lease)
        );
        return Settlement::AckUnknown(OutcomeExpectation::new(job_state, job_code, expected_output));
    }
    let _ = db.release().await;
    Settlement::Decided { state: job_state, code: job_code }
}

struct Host {
    rt: Arc<Runtime>,
    facts: Arc<Value>,
    wire: IdWire,
    lease: Lease,
    grant: DurablePrincipal,
    prefix: String,
    depth: usize,
    budget: Arc<std::sync::atomic::AtomicUsize>,
    capabilities: Vec<String>,
    // The lease belongs to the root, not the current nested invocation. Keep the
    // actual child inputs so every subsequent effect rechecks all active policies.
    nested_authorizations: Vec<(String, Value)>,
    /// Span id of the managed effect being dispatched, so the provider request inside it can name it as parent.
    effect_span_id: String,
    /// BIZ-03: the declared `appCode` and text of the last `WIRE.RULE_REFUSED` of a `ctx.apply`. Codes are `&'static str`, so the
    /// text waits here until `call` builds the `Reject` the worker reads.
    refusal: std::sync::Mutex<Option<(String, String)>>,
    /// D-8b: the provider `Retry-After` (milliseconds, already cut to the integration's ceiling) of the last declared-status answer,
    /// until `call` puts it into the `Reject` the worker reads.
    retry_wait_ms: std::sync::Mutex<Option<u64>>,
}
impl spike_v4_worker::JobHost for Host {
    fn call<'a>(
        &'a mut self,
        op: &'a str,
        name: &'a str,
        input: &'a Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = std::result::Result<Value, Reject>> + Send + 'a>> {
        Box::pin(async move {
            let started = std::time::Instant::now();
            self.effect_span_id = crate::otlp::random_span_id();
            // A wait kept by an earlier call must never reach this one's `Reject`.
            if let Ok(mut slot) = self.retry_wait_ms.lock() {
                *slot = None;
            }
            let result = self.dispatch(op, name, input).await;
            // A nested job step is exported as its own job span; every other managed effect becomes a child span of the active step.
            if op != "jobs" {
                let declared = self.capabilities.contains(&spike_v4_worker::job_capability(op, name));
                let span_id = std::mem::take(&mut self.effect_span_id);
                export_effect_span(&self.rt, &self.lease, span_id, op, declared.then_some(name), self.depth, result.as_ref().err().copied(), started);
            }
            result.map_err(|code| {
                let declared = (code == crate::rule_refusal::CODE).then(|| self.refusal.lock().ok().and_then(|mut slot| slot.take())).flatten();
                match declared {
                    Some((app_code, message)) => Reject { code, msg: spike_v3_write::refusal::tagged(&app_code, &message) },
                    None if code == crate::relational_jobs::RETRY_STATUS_CODE => {
                        let wait = self.retry_wait_ms.lock().ok().and_then(|mut slot| slot.take());
                        Reject { code, msg: spike_v4_worker::retry_status_message(wait) }
                    }
                    None => Reject { code, msg: "managed capability 호출 거부".into() },
                }
            })
        })
    }
    fn job(&self) -> Value {
        json!({"id": self.lease.run_id.to_string(), "attempt": self.lease.attempt})
    }
}
// An uncertain child outcome is not a terminal business rejection. Keep its
// digest-bound intent unresolved even when the final authorization/DB check
// would fail, so the parent cannot report success or confirmed cancellation.
pub(crate) fn nested_unresolved_code(code: &str) -> Option<&'static str> {
    match code {
        "WIRE.COMMIT_UNKNOWN" => Some("WIRE.COMMIT_UNKNOWN"),
        "WIRE.EFFECT_UNKNOWN" | "WIRE.CANCELLATION_UNCONFIRMED" => Some("WIRE.EFFECT_UNKNOWN"),
        _ => None,
    }
}

pub(crate) fn pure_nested_operation(operation: &Value) -> bool {
    operation["effect"] == "none" && operation["access"].as_object().is_some_and(|access| access.is_empty())
}

#[cfg(test)]
fn nested_worker_failure_is_retryable(operation: &Value, result: &std::result::Result<Value, Reject>) -> bool {
    pure_nested_operation(operation) && result.as_ref().is_err_and(|error| error.code == "WIRE.WORKER_FAILED")
}

// Only our explicit, safe-to-retry marker may reopen a failed effect. Ordinary
// FAILED results (including historical worker errors) remain terminal.
pub(crate) fn retryable_nested_journal_result(operation: &Value, result: &Value) -> bool {
    (pure_nested_operation(operation) && *result == json!({"code":"WIRE.WORKER_FAILED","retryablePure":true}))
        || (operation["kind"] == "job" && *result == json!({"code":"WIRE.WORKER_FAILED","retryableBeforeInvoke":true}))
        // D-8b: a child whose own `ctx.http.call` was answered with a declared retryable status. The child's effects keep their own
        // journal rows (the http row reopens, the settled ones replay), so running the child again under the parent's retry is safe.
        || (operation["kind"] == "job" && *result == json!({"code":"WIRE.INTEGRATION_RETRY_STATUS","retryableChild":true}))
}

pub(crate) fn nested_retry_marker(operation: &Value, code: &str, failed_before_invoke: bool, prior_uncertain: bool) -> Option<Value> {
    if code == "WIRE.INTEGRATION_RETRY_STATUS" {
        return (operation["kind"] == "job" && !prior_uncertain).then(|| json!({"code":code,"retryableChild":true}));
    }
    if code != "WIRE.WORKER_FAILED" {
        return None;
    }
    if pure_nested_operation(operation) {
        Some(json!({"code":"WIRE.WORKER_FAILED","retryablePure":true}))
    } else if operation["kind"] == "job" && failed_before_invoke && !prior_uncertain {
        Some(json!({"code":"WIRE.WORKER_FAILED","retryableBeforeInvoke":true}))
    } else {
        None
    }
}

// An acknowledged not-sent HTTP attempt (or a webhook with stable receiver
// deduplication) may be reopened, but the original digest must remain bound.
pub(crate) fn retryable_http_journal_result(result: &Value, webhook: bool, query: bool) -> bool {
    let Some(code) = result["code"].as_str() else { return false };
    let allowed = matches!(
        code,
        "WIRE.CIRCUIT_OPEN"
            | "WIRE.DELIVERY_FAILED"
            | "WIRE.INTEGRATION_AUTH_FAILED"
            | "WIRE.USER_AUTHORIZATION_REQUIRED"
            | "WIRE.INTEGRATION_RATE_LIMITED"
            | "WIRE.INTEGRATION_LIMIT_UNAVAILABLE"
            | "WIRE.INTEGRATION_RETRY_STATUS"
    ) || webhook && matches!(code, "WIRE.DESTINATION_REJECTED" | "WIRE.BAD_VALUE")
        || query && code == "WIRE.BAD_VALUE";
    allowed && *result == json!({"code":code,"retryableHttp":true})
}

fn validate_http_effect_input(input: &Value, webhook: bool) -> Result<()> {
    let keys: &[&str] = if webhook { &["key", "input", "url"] } else { &["key", "input"] };
    if !exact(input, keys) || !crate::valid_key(text(input, "key")?) || webhook && input["url"].as_str().is_none() {
        return Err("WIRE.BAD_VALUE");
    }
    Ok(())
}

pub(crate) fn nested_job_capabilities(
    facts: &Value,
    name: &str,
    input: &Value,
    wire: IdWire,
    parent_caps: &[String],
    depth: usize,
) -> Result<Vec<String>> {
    if depth >= 8 {
        return Err("WIRE.COST_EXCEEDED");
    }
    if !exact(input, &["key", "input"]) || !crate::valid_key(text(input, "key")?) {
        return Err("WIRE.BAD_VALUE");
    }
    let operation = &facts["operations"][name];
    match operation["kind"].as_str() {
        Some("read") => spike_v4_worker::validate_operation(facts, name, &input["input"], wire),
        Some("job") => spike_v4_worker::validate_job(facts, name, &input["input"], wire),
        _ => return Err("WIRE.NOT_EXPOSED"),
    }
    .map_err(|error| error.code)?;
    let access = operation["access"].as_object().ok_or("WIRE.NOT_EXPOSED")?;
    if access.values().any(|grant| *grant != Value::Bool(true)) || (operation["effect"] == "none" && !access.is_empty()) {
        return Err("WIRE.ACCESS_NOT_DECLARED");
    }
    let child_caps: Vec<String> = access.keys().cloned().collect();
    if child_caps.iter().any(|cap| !parent_caps.contains(cap)) {
        return Err("WIRE.ACCESS_NOT_DECLARED");
    }
    Ok(child_caps)
}

fn unsupported_encrypted_job_write(facts: &Value, op: &str, name: &str, input: &Value) -> bool {
    if !matches!(op, "apply" | "create") || !crate::encryption::needs_crypto(facts) {
        return false;
    }
    if op == "create" || ["values", "expect", "input"].iter().any(|key| input.get(*key).is_some()) {
        return true;
    }
    let Some((resource, transition)) = name.split_once('.') else { return false };
    let encrypted = |resource: &str| {
        facts["resources"][resource]["fields"].as_object().is_some_and(|fields| fields.values().any(|field| field.get("encrypted").is_some()))
    };
    encrypted(resource)
        || facts["resources"][resource]["transitions"][transition]["effects"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|effect| ["create", "update", "delete"].iter().filter_map(|kind| effect[*kind].as_str()).any(encrypted))
}

impl Host {
    async fn authorize_active(&self, tx: &tokio_postgres::Transaction<'_>) -> Result<Caller> {
        crate::relational_jobs::check_job_grant_identity(&self.grant, self.lease.actor, &self.lease.owner)?;
        authorize_chain(tx, &self.facts, &self.lease.operation, &self.lease.input, &self.nested_authorizations, self.lease.actor, self.wire).await
    }

    async fn dispatch(&mut self, op: &str, name: &str, input: &Value) -> Result<Value> {
        if self.depth > 8 || self.budget.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 64 {
            return Err("WIRE.COST_EXCEEDED");
        }
        if !self.capabilities.contains(&spike_v4_worker::job_capability(op, name)) {
            return Err("WIRE.ACCESS_NOT_DECLARED");
        }
        if op == "http" {
            let broker = self.rt.broker.as_ref().ok_or("WIRE.NOT_EXPOSED")?;
            validate_http_effect_input(input, broker.is_webhook(name))?;
        }
        let read_only = op == "read" || op == "aggregate" || op == "files" && input["action"] == "get";
        // The job host lacks the product cell sealer. Keep the existing
        // new-write restriction and close the legacy apply/effect bypass.
        // Never let a declared transition write plaintext or audit encrypted
        // resources through the unsealed prototype path.
        if unsupported_encrypted_job_write(&self.facts, op, name, input) {
            return Err("WIRE.UNSUPPORTED");
        }
        let write_request = match op {
            "apply" => Some(spike_v4_worker::write::job_apply_request(name, input, self.wire).map_err(|e| e.code)?),
            "create" => Some(spike_v4_worker::write::job_create_request(name, input).map_err(|e| e.code)?),
            _ => None,
        };
        let serializable = write_request.as_ref().is_some_and(|request| spike_v3_write::write_needs_serializable(&self.facts, request));
        let suffix = if read_only {
            String::new()
        } else {
            let key = text(input, "key")?;
            if !crate::valid_key(key) {
                return Err("WIRE.BAD_VALUE");
            }
            spike_v1_fixture::digest(&json!(key))
        };
        let effect_key = format!("{}{op}.{name}:{suffix}", self.prefix);
        let s = schema(&self.rt)?.to_string();
        let journal = crate::encryption::EffectJournal::new(&self.facts).map_err(|e| e.code)?;
        let effect = aip_execution::encrypted_journal::Effect { kind: op, name, input, implementation: &self.lease.implementation };
        let journal_key = format!("{}:{effect_key}", self.lease.run_id);
        let journal_context = aip_execution::encrypted_journal::Context { schema: &s, principal: &self.lease.owner, request_key: &journal_key };
        let mut digest = journal.marker(&effect, &journal_context).map_err(|e| e.code)?;
        let mut db = connect(&self.rt).await?;
        let tx = db.transaction().await.map_err(db_error)?;
        tx.batch_execute(&format!("{}; SET LOCAL TimeZone='UTC'", spike_v3_write::isolation_sql(serializable))).await.map_err(db_error)?;
        guard(&tx, &self.rt, &self.grant).await?;
        locked_lease(&tx, &self.rt, &self.lease).await?;
        let caller = self.authorize_active(&tx).await?;
        if bundle(&self.rt)? != self.lease.implementation {
            return Err("WIRE.IMPLEMENTATION_CHANGED");
        }
        if op == "read" || op == "aggregate" {
            // Reads have no effect journal. They run as the job principal with the same planner and budgets as /read.
            commit_active_read(tx, &s, &self.lease).await?;
            let output = data_read(&mut db, &self.facts, op, name, input, &caller, self.wire, &s).await?;
            // The read runs outside the lease-row transaction so long reads do not block heartbeats.
            // Recheck the deployment, lease and complete nested authorization chain before returning
            // data to the worker. This does not make policy evaluation and the read one snapshot.
            let tx = db.transaction().await.map_err(db_error)?;
            guard(&tx, &self.rt, &self.grant).await?;
            locked_lease(&tx, &self.rt, &self.lease).await?;
            self.authorize_active(&tx).await?;
            if bundle(&self.rt)? != self.lease.implementation {
                return Err("WIRE.IMPLEMENTATION_CHANGED");
            }
            commit_active_read(tx, &s, &self.lease).await?;
            let _ = db.release().await;
            return Ok(output);
        }
        // Validate the actual nested worker contract before claiming an effect key, including
        // on replay. The authorization planner alone does not enforce the worker's scalar domain.
        let child = if op == "jobs" {
            let child_caps = nested_job_capabilities(&self.facts, name, input, self.wire, &self.capabilities, self.depth)?;
            let caller = authorize(&tx, &self.facts, name, &input["input"], self.lease.actor, self.wire).await?;
            Some((child_caps, caller))
        } else {
            None
        };
        if op == "files" && text(input, "action")? == "get" {
            let id = text(input, "id")?.parse().map_err(|_| "WIRE.BAD_VALUE")?;
            let f =
                file_store(&self.rt, &s)?.get_in_bucket(&tx, &self.lease.owner, &id, name).await.map_err(file_read_error)?.ok_or("WIRE.NOT_FOUND")?;
            let output = json!({"file":f.wire_metadata(None),"base64":B64.encode(&f.bytes)});
            commit_active_read(tx, &s, &self.lease).await?;
            // A completed read must not become a failure due to pool maintenance.
            let _ = db.release().await;
            return Ok(output);
        }
        let webhook = op == "http" && self.rt.broker.as_ref().is_some_and(|broker| broker.is_webhook(name));
        let query = op == "http" && self.rt.broker.as_ref().is_some_and(|broker| broker.is_query(name));
        let mut prior_webhook_uncertain = false;
        let mut prior_nested_uncertain = false;
        let prior = tx
            .query_opt(
                &format!("SELECT request_digest,state,result FROM {s}.aip_effects WHERE run_id=$1 AND effect_key=$2"),
                &[&self.lease.run_id, &effect_key],
            )
            .await
            .map_err(db_error)?;
        let has_prior = prior.is_some();
        if let Some(row) = prior {
            let stored_digest: String = row.try_get(0).map_err(|_| "WIRE.EFFECT_UNKNOWN")?;
            if !journal.matches(&effect, &journal_context, &stored_digest).map_err(|e| e.code)? {
                return Err("WIRE.IDEMPOTENCY_MISMATCH");
            }
            // Keep the exact verified marker across key rotation and retries.
            digest = stored_digest;
            let state: String = row.try_get(1).map_err(|_| "WIRE.EFFECT_UNKNOWN")?;
            if state == "SUCCEEDED" {
                let output = crate::relational_jobs::checked_effect_receipt(&state, row.try_get(2).map_err(|_| "WIRE.EFFECT_UNKNOWN")?)?;
                commit_active_read(tx, &s, &self.lease).await?;
                let _ = db.release().await;
                return Ok(output);
            }
            if !matches!(state.as_str(), "FAILED" | "PENDING" | "UNKNOWN") {
                return Err("WIRE.EFFECT_UNKNOWN");
            }
            if state != "FAILED" {
                let result: Option<Value> = row.try_get(2).map_err(|_| "WIRE.EFFECT_UNKNOWN")?;
                if !crate::relational_jobs::empty_unresolved_receipt(&state, result.as_ref()) {
                    return Err("WIRE.EFFECT_UNKNOWN");
                }
            }
            let mut reopened_safe_failure = false;
            if state == "FAILED" {
                let result = crate::relational_jobs::checked_effect_receipt(&state, row.try_get(2).map_err(|_| "WIRE.EFFECT_UNKNOWN")?)?;
                if (op == "jobs" && retryable_nested_journal_result(&self.facts["operations"][name], &result))
                    || (op == "http" && retryable_http_journal_result(&result, webhook, query))
                {
                    // The request digest was verified above. Reopen the same journal
                    // entry instead of deleting it and permitting a different input.
                    let reopened = tx
                        .execute(
                            &format!("UPDATE {s}.aip_effects SET state='PENDING',result=NULL WHERE run_id=$1 AND effect_key=$2 AND request_digest=$3 AND state='FAILED'"),
                            &[&self.lease.run_id, &effect_key, &digest],
                        )
                        .await
                        .map_err(db_error)?;
                    if reopened != 1 {
                        return Err("WIRE.EFFECT_UNKNOWN");
                    }
                    reopened_safe_failure = true;
                } else {
                    let code = result["code"].as_str().ok_or("WIRE.EFFECT_UNKNOWN")?;
                    if let (true, Some(app_code), Some(message)) =
                        (code == crate::rule_refusal::CODE, result["appCode"].as_str(), result["message"].as_str())
                    {
                        self.keep_refusal(app_code, message);
                    }
                    let code = match op {
                        "jobs" => nested_error(code),
                        "apply" | "create" => data_error(code),
                        _ => step_error(code),
                    };
                    commit_active_read(tx, &s, &self.lease).await?;
                    let _ = db.release().await;
                    return Err(code);
                }
            }
            // A webhook subscriber deduplicates and query endpoints only read.
            // A failed webhook resend cannot prove the first send failed.
            if op == "http" && !reopened_safe_failure {
                if !webhook && !query {
                    return Err("WIRE.EFFECT_UNKNOWN");
                }
                prior_webhook_uncertain = webhook;
            }
            if op == "jobs" && !reopened_safe_failure {
                prior_nested_uncertain = true;
            }
            if !reopened_safe_failure && !matches!(op, "http" | "jobs") {
                // Atomic relational effects cannot have a legitimate committed
                // PENDING intent. Do not execute a mutation against one.
                return Err("WIRE.EFFECT_UNKNOWN");
            }
        }
        if !has_prior {
            if let Some((_, caller)) = child.as_ref() {
                // BIZ-03: a child is admitted like a request of the parent's principal, so its declared requirements apply too. The
                // refusal is journaled like any other business failure, so a replay of this effect key returns the same refusal.
                if let Err(refused) = crate::rule_refusal::check(&tx, &self.facts, name, &input["input"], caller, self.wire).await {
                    let outcome = self.refuse_child(tx, &effect_key, &digest, refused).await;
                    let _ = db.release().await;
                    return outcome;
                }
            }
            let inserted = tx
                .execute(
                    &format!("INSERT INTO {s}.aip_effects(run_id,effect_key,request_digest,state) VALUES($1,$2,$3,'PENDING') ON CONFLICT DO NOTHING"),
                    &[&self.lease.run_id, &effect_key, &digest],
                )
                .await
                .map_err(db_error)?;
            if inserted != 1 {
                return Err("WIRE.EFFECT_UNKNOWN");
            }
        }
        let output = match op {
            "apply" => {
                let request = write_request.as_ref().ok_or("WIRE.INTERNAL")?;
                let knobs = spike_v3_write::Knobs {
                    audit_via: Some("job"),
                    audit_key: Some(format!("{}:{effect_key}", self.lease.run_id)),
                    fresh_now_after_lock: true,
                    internal: true,
                    delegation: spike_v3_write::delegation::from_job_grant(&self.lease.grant, self.lease.actor),
                    ..spike_v3_write::Knobs::default()
                };
                // The transition, deferred checks and the effect journal commit in one transaction.
                let applied = match spike_v3_write::apply_in_with_wire(&tx, &self.facts, request, &caller, &knobs, self.wire).await {
                    Ok(applied) => spike_v3_write::checks_in(&tx, &self.facts, &caller, &knobs).await.map(|_| applied),
                    Err(e) => Err(e),
                };
                let applied = match applied {
                    Ok(applied) => applied,
                    Err(e) => {
                        drop(tx);
                        return self.reject_data_effect(db, &effect_key, &digest, e).await;
                    }
                };
                let encode = |ids: Vec<spike_v2_read::id_wire::EntityId>| {
                    ids.into_iter().map(|id| spike_v2_read::id_wire::emit_entity_id(id, self.wire)).collect::<std::result::Result<Vec<_>, _>>()
                };
                json!({
                    "changed": encode(applied.changed).map_err(|e| e.code)?,
                    "unchanged": encode(applied.unchanged).map_err(|e| e.code)?
                })
            }
            "create" => {
                let request = write_request.as_ref().ok_or("WIRE.INTERNAL")?;
                let knobs = spike_v3_write::Knobs {
                    audit_via: Some("job"),
                    audit_key: Some(format!("{}:{effect_key}", self.lease.run_id)),
                    fresh_now_after_lock: true,
                    delegation: spike_v3_write::delegation::from_job_grant(&self.lease.grant, self.lease.actor),
                    ..spike_v3_write::Knobs::default()
                };
                let created = match spike_v3_write::bundle_in(&tx, &self.facts, request, &caller, &knobs, self.wire).await {
                    Ok(created) => spike_v3_write::checks_in(&tx, &self.facts, &caller, &knobs).await.map(|_| created),
                    Err(e) => Err(e),
                };
                let created = match created {
                    Ok(created) => created,
                    Err(e) => {
                        drop(tx);
                        return self.reject_data_effect(db, &effect_key, &digest, e).await;
                    }
                };
                let rows = created
                    .created_rows
                    .into_iter()
                    .map(|(resource, id)| {
                        let id = match id {
                            Some(id) => spike_v2_read::id_wire::emit_entity_id(id, self.wire).map_err(|e| e.code)?,
                            None => Value::Null,
                        };
                        Ok(json!({"resource":resource,"id":id}))
                    })
                    .collect::<Result<Vec<_>>>()?;
                json!({"created":rows})
            }
            "messages" => {
                if !self.rt.infrastructure.messaging {
                    return Err("WIRE.NOT_EXPOSED");
                }
                let key = spike_v1_fixture::digest(&json!([self.lease.run_id.to_string(), self.prefix, text(input, "key")?]));
                crate::messaging_transport::publish(&tx, &s, &self.lease.owner, name, &key, input["payload"].clone(), 0, 86_400_000, 3).await?
            }
            "files" => {
                let files = file_store(&self.rt, &s)?;
                match text(input, "action")? {
                    "put" => {
                        let (file, scan) = put_file(
                            &tx,
                            &s,
                            &self.lease.owner,
                            name,
                            input,
                            Some(&self.lease),
                            &effect_key,
                            self.rt.infrastructure.file_policies.get(name),
                            quarantined(&self.rt, name),
                        )
                        .await?;
                        file.wire_metadata(scan)
                    }
                    "get" => {
                        let id = text(input, "id")?.parse().map_err(|_| "WIRE.BAD_VALUE")?;
                        let f = files.get_in_bucket(&tx, &self.lease.owner, &id, name).await.map_err(file_read_error)?.ok_or("WIRE.NOT_FOUND")?;
                        json!({"file":f.wire_metadata(None),"base64":B64.encode(&f.bytes)})
                    }
                    _ => return Err("WIRE.BAD_REQUEST"),
                }
            }
            "events" => {
                let key = text(input, "key")?;
                if !crate::valid_key(key) {
                    return Err("WIRE.BAD_VALUE");
                }
                let key = spike_v1_fixture::digest(&json!([self.lease.run_id.to_string(), self.prefix, key]));
                let cursor = aip_execution::events::Store::new(&s)
                    .map_err(db_error)?
                    .publish_in(&tx, &self.lease.owner, name, &key, input["payload"].clone())
                    .await
                    .map_err(|e| match e {
                        aip_execution::events::Error::IdempotencyConflict => "WIRE.IDEMPOTENCY_MISMATCH",
                        aip_execution::events::Error::Database(_) => "WIRE.DB_UNAVAILABLE",
                        _ => "WIRE.EVENT_INVALID",
                    })?;
                json!({"cursor":cursor})
            }
            "http" => {
                let broker = self.rt.broker.as_ref().ok_or("WIRE.NOT_EXPOSED")?;
                let webhook = broker.is_webhook(name).then(|| text(input, "url")).transpose()?;
                // Do not start the external request until the intent is durably acknowledged.
                commit_active_effect(tx, &s, &self.lease).await?;
                let _ = db.release().await;
                // Err(Some(code)) is a certain not-sent (or safely resendable) outcome; Err(None) is unknown.
                let provider_started = std::time::Instant::now();
                let response: std::result::Result<Value, Option<&'static str>> = if let Some(url) = webhook {
                    // Stable across attempts, so the subscriber's dedupe on webhook-id absorbs a resend.
                    let id = format!("msg_{}", spike_v1_fixture::digest(&json!([self.lease.run_id.to_string(), effect_key])));
                    crate::relational_jobs::webhook_effect_outcome(broker.deliver_webhook(name, url, &input["input"], &id).await, &id)
                } else {
                    let key = crate::relational_jobs::job_http_provider_key(&self.lease.run_id.to_string(), &effect_key);
                    let sent = broker.call_durable(name, &input["input"], Some(&key), Some(&self.lease.owner)).await;
                    if let Err(aip_execution::integrations::Error::RetryStatus { retry_after_ms: Some(wait), .. }) = &sent {
                        // Reaches the job's retry timing through `Host::call`; the journal keeps only the marker.
                        self.keep_retry_wait(*wait);
                    }
                    crate::relational_jobs::http_effect_outcome(sent, query)
                };
                if let Some(otlp) = &self.rt.infrastructure.otlp_exporter {
                    // An unknown outcome is reported with the same code the effect span will carry.
                    let failure = response.as_ref().err().map(|code| code.unwrap_or("WIRE.EFFECT_UNKNOWN"));
                    let context = aip_execution::trace_context::current().unwrap_or_else(aip_execution::trace_context::TraceContext::generate);
                    otlp.export_span(provider_span_data(
                        &context,
                        &self.effect_span_id,
                        &self.lease.run_id.to_string(),
                        name,
                        webhook.is_some(),
                        self.depth,
                        failure,
                        provider_started,
                    ));
                }
                let mut db = connect(&self.rt).await?;
                let tx = db.transaction().await.map_err(db_error)?;
                guard(&tx, &self.rt, &self.grant).await?;
                locked_lease(&tx, &self.rt, &self.lease).await?;
                self.authorize_active(&tx).await?;
                if bundle(&self.rt)? != self.lease.implementation {
                    return Err("WIRE.IMPLEMENTATION_CHANGED");
                }
                let result = match response {
                    Ok(result) => result,
                    Err(Some(_)) if prior_webhook_uncertain => {
                        // A later not-sent/delivery error cannot settle an earlier uncertain send.
                        // Retain the unresolved intent, so parent settlement cannot claim success.
                        return Err("WIRE.EFFECT_UNKNOWN");
                    }
                    Err(Some(code)) => {
                        // Keep the digest while allowing a known-safe repeat under the same key.
                        let marked = tx.execute(
                            &format!("UPDATE {s}.aip_effects SET state='FAILED',result=$3 WHERE run_id=$1 AND effect_key=$2 AND request_digest=$4 AND state IN ('PENDING','UNKNOWN')"),
                            &[&self.lease.run_id, &effect_key, &json!({"code":code,"retryableHttp":true}), &digest],
                        )
                        .await
                        .map_err(db_error)?;
                        if marked != 1 {
                            return Err("WIRE.EFFECT_UNKNOWN");
                        }
                        commit_active_effect(tx, &s, &self.lease).await?;
                        let _ = db.release().await;
                        return Err(code);
                    }
                    Err(None) => {
                        let marked = tx
                            .execute(
                                &format!("UPDATE {s}.aip_effects SET state='UNKNOWN' WHERE run_id=$1 AND effect_key=$2 AND request_digest=$3 AND state='PENDING'"),
                                &[&self.lease.run_id, &effect_key, &digest],
                            )
                            .await
                            .map_err(db_error)?;
                        if marked != 1 {
                            return Err("WIRE.EFFECT_UNKNOWN");
                        }
                        // A lost acknowledgement of this journal update is itself commit uncertainty.
                        commit_active_effect(tx, &s, &self.lease).await?;
                        let _ = db.release().await;
                        return Err("WIRE.EFFECT_UNKNOWN");
                    }
                };
                let marked = tx.execute(
                    &format!("UPDATE {s}.aip_effects SET state='SUCCEEDED',result=$3 WHERE run_id=$1 AND effect_key=$2 AND request_digest=$4 AND state IN ('PENDING','UNKNOWN')"),
                    &[&self.lease.run_id, &effect_key, &result, &digest],
                )
                .await
                .map_err(db_error)?;
                if marked != 1 {
                    return Err("WIRE.EFFECT_UNKNOWN");
                }
                commit_active_effect(tx, &s, &self.lease).await?;
                let _ = db.release().await;
                return Ok(result);
            }
            "jobs" => {
                let (child_caps, caller) = child.ok_or("WIRE.INTERNAL")?;
                commit_active_effect(tx, &s, &self.lease).await?;
                let _ = db.release().await;
                let config = self.rt.extensions.as_ref().unwrap();
                let worker = spike_v4_worker::Worker::try_start_configured(
                    config.lang,
                    config.dir.to_str().unwrap(),
                    self.rt.infrastructure.worker_launch.clone(),
                )
                .await;
                let mut nested_authorizations = self.nested_authorizations.clone();
                nested_authorizations.push((name.to_owned(), input["input"].clone()));
                let mut child = Host {
                    rt: self.rt.clone(),
                    facts: self.facts.clone(),
                    wire: self.wire,
                    lease: self.lease.clone(),
                    grant: self.grant.clone(),
                    prefix: format!("{effect_key}/"),
                    depth: self.depth + 1,
                    budget: self.budget.clone(),
                    capabilities: child_caps,
                    nested_authorizations,
                    effect_span_id: String::new(),
                    refusal: Default::default(),
                    retry_wait_ms: Default::default(),
                };
                let parent = aip_execution::trace_context::current().unwrap_or_else(aip_execution::trace_context::TraceContext::generate);
                let child_trace = parent.child(crate::otlp::random_span_id());
                let started = std::time::Instant::now();
                let failed_before_invoke = worker.is_err();
                let out = match worker {
                    Ok(mut worker) => {
                        let out = aip_execution::trace_context::scope(async {
                            aip_execution::trace_context::set(child_trace);
                            let out = if self.facts["operations"][name]["kind"] == "read" {
                                spike_v4_worker::invoke_operation(&mut worker, &self.facts, name, &input["input"], &caller, self.wire).await
                            } else {
                                spike_v4_worker::invoke_job(&mut worker, &self.facts, name, &input["input"], &caller, self.wire, &mut child).await
                            };
                            let (state, code) = match &out {
                                Ok(_) => ("SUCCEEDED", None),
                                Err(error) => ("FAILED", Some(error.code)),
                            };
                            // Nested steps share the durable lease/id but have their own span and active parent context.
                            export_job_execution_span(&self.rt, &self.lease, name, self.depth + 1, state, code, started);
                            out
                        })
                        .await;
                        if worker.stop_checked().await.is_err() {
                            // Leave the nested intent unresolved: the caller
                            // cannot settle a child whose cleanup was not observed.
                            return Err(if matches!(&out, Err(error) if error.code == "WIRE.COMMIT_UNKNOWN") {
                                "WIRE.COMMIT_UNKNOWN"
                            } else {
                                "WIRE.EFFECT_UNKNOWN"
                            });
                        }
                        out
                    }
                    // An earlier managed invocation may already have performed effects.
                    // A later spawn failure does not resolve that uncertainty.
                    Err(_) if prior_nested_uncertain && !pure_nested_operation(&self.facts["operations"][name]) => return Err("WIRE.EFFECT_UNKNOWN"),
                    Err(_) => Err(Reject { code: "WIRE.WORKER_FAILED", msg: "nested worker 실행 실패".into() }),
                };
                if let Err(error) = &out {
                    if let Some(code) =
                        crate::relational_jobs::nested_recovery_error(&self.facts["operations"][name], error.code, prior_nested_uncertain)
                    {
                        return Err(code);
                    }
                }
                let mut db = connect(&self.rt).await?;
                let tx = db.transaction().await.map_err(db_error)?;
                guard(&tx, &self.rt, &self.grant).await?;
                locked_lease(&tx, &self.rt, &self.lease).await?;
                child.authorize_active(&tx).await?;
                if bundle(&self.rt)? != self.lease.implementation {
                    return Err("WIRE.IMPLEMENTATION_CHANGED");
                }
                // A pure child cannot perform managed effects. A fresh managed
                // intent whose worker never started is also safe to retry.
                let retry_marker = out
                    .as_ref()
                    .err()
                    .and_then(|error| nested_retry_marker(&self.facts["operations"][name], error.code, failed_before_invoke, prior_nested_uncertain));
                if let Some(marker) = retry_marker {
                    let marked = tx
                        .execute(
                            &format!("UPDATE {s}.aip_effects SET state='FAILED',result=$3 WHERE run_id=$1 AND effect_key=$2 AND request_digest=$4 AND state IN ('PENDING','UNKNOWN')"),
                            &[&self.lease.run_id, &effect_key, &marker, &digest],
                        )
                        .await
                        .map_err(db_error)?;
                    if marked != 1 {
                        return Err("WIRE.EFFECT_UNKNOWN");
                    }
                    commit_active_effect(tx, &s, &self.lease).await?;
                    let _ = db.release().await;
                    // D-8b: the child's provider answer reaches the parent like a direct `ctx.http.call` refusal, with the provider's wait.
                    if let Some(error) = out.as_ref().err().filter(|error| error.code == crate::relational_jobs::RETRY_STATUS_CODE) {
                        if let Some(wait) = spike_v4_worker::retry_status_wait_ms(error).and_then(|wait| u64::try_from(wait).ok()) {
                            self.keep_retry_wait(wait);
                        }
                        return Err(crate::relational_jobs::RETRY_STATUS_CODE);
                    }
                    return Err("WIRE.WORKER_FAILED");
                }
                let (state, value) = match &out {
                    Ok(value) => ("SUCCEEDED", value.clone()),
                    Err(e) => ("FAILED", json!({"code":e.code})),
                };
                let updated = tx
                    .execute(
                        &format!("UPDATE {s}.aip_effects SET state=$3,result=$4 WHERE run_id=$1 AND effect_key=$2 AND request_digest=$5 AND state IN ('PENDING','UNKNOWN')"),
                        &[&self.lease.run_id, &effect_key, &state, &value, &digest],
                    )
                    .await
                    .map_err(db_error)?;
                if updated != 1 {
                    return Err("WIRE.EFFECT_UNKNOWN");
                }
                commit_active_effect(tx, &s, &self.lease).await?;
                let _ = db.release().await;
                return out.map_err(|e| nested_error(e.code));
            }
            _ => return Err("WIRE.ACCESS_NOT_DECLARED"),
        };
        let updated = tx
            .execute(
                &format!("UPDATE {s}.aip_effects SET state='SUCCEEDED',result=$3 WHERE run_id=$1 AND effect_key=$2 AND request_digest=$4 AND state='PENDING'"),
                &[&self.lease.run_id, &effect_key, &output, &digest],
            )
            .await
            .map_err(db_error)?;
        if updated != 1 {
            return Err("WIRE.EFFECT_UNKNOWN");
        }
        // For relational effects the mutation and journal are still in this
        // transaction. Refuse an expired attempt before sending COMMIT.
        commit_active_effect(tx, &s, &self.lease).await?;
        // The effect and its journal are already committed. Pool maintenance
        // must not change the business result or suppress cache invalidation.
        let _ = db.release().await;
        if matches!(op, "apply" | "create") {
            self.rt.infrastructure.data_changes.notify();
        }
        Ok(output)
    }
}

impl Host {
    fn keep_retry_wait(&self, wait_ms: u64) {
        if let Ok(mut slot) = self.retry_wait_ms.lock() {
            *slot = Some(wait_ms);
        }
    }

    fn keep_refusal(&self, app_code: &str, message: &str) {
        if let Ok(mut slot) = self.refusal.lock() {
            *slot = Some((app_code.to_owned(), message.to_owned()));
        }
    }
    /// Records a deterministic business rejection so a retried attempt replays it instead of re-running the transition.
    /// Transient failures leave no journal row because the rolled-back transaction changed nothing.
    /// Journals a declared refusal of a child operation and returns it to the parent's `ctx.jobs` as a typed error.
    async fn refuse_child(&self, tx: tokio_postgres::Transaction<'_>, effect_key: &str, digest: &str, refused: Reject) -> Result<Value> {
        let code = refused.code;
        let mut receipt = json!({"code":code});
        if code == crate::rule_refusal::CODE {
            if let Some((app_code, message)) = spike_v3_write::refusal::untag(&refused.msg) {
                receipt = json!({"code":code,"appCode":app_code,"message":message});
                self.keep_refusal(app_code, message);
            }
        }
        if code != crate::rule_refusal::CODE {
            return Err(data_error(code));
        }
        let s = schema(&self.rt)?.to_string();
        let inserted = tx
            .execute(
                &format!(
                    "INSERT INTO {s}.aip_effects(run_id,effect_key,request_digest,state,result) VALUES($1,$2,$3,'FAILED',$4) ON CONFLICT DO NOTHING"
                ),
                &[&self.lease.run_id, &effect_key, &digest, &receipt],
            )
            .await
            .map_err(db_error)?;
        if inserted != 1 {
            return Err("WIRE.EFFECT_UNKNOWN");
        }
        commit_active_effect(tx, &s, &self.lease).await?;
        Err(nested_error(code))
    }

    async fn reject_data_effect(&self, db: crate::pool::PooledConnection, effect_key: &str, digest: &str, error: Reject) -> Result<Value> {
        drop(db);
        let code = error.code;
        // BIZ-03: a declared refusal journals its own appCode and text so that a retried attempt replays the same refusal.
        let mut receipt = json!({"code":code});
        if code == crate::rule_refusal::CODE {
            if let Some((app_code, message)) = spike_v3_write::refusal::untag(&error.msg) {
                receipt = json!({"code":code,"appCode":app_code,"message":message});
                self.keep_refusal(app_code, message);
            }
        }
        if matches!(code, "WIRE.CONFLICT" | "WIRE.DEADLINE_EXCEEDED" | "WIRE.INTERNAL" | "WIRE.DB_UNAVAILABLE") {
            return Err(if code == "WIRE.CONFLICT" { "WIRE.CONFLICT" } else { "WIRE.DB_UNAVAILABLE" });
        }
        let s = schema(&self.rt)?.to_string();
        let mut db = connect(&self.rt).await?;
        let tx = db.transaction().await.map_err(db_error)?;
        guard(&tx, &self.rt, &self.grant).await?;
        locked_lease(&tx, &self.rt, &self.lease).await?;
        self.authorize_active(&tx).await?;
        if bundle(&self.rt)? != self.lease.implementation {
            return Err("WIRE.IMPLEMENTATION_CHANGED");
        }
        let inserted = tx
            .execute(
                &format!(
                    "INSERT INTO {s}.aip_effects(run_id,effect_key,request_digest,state,result) VALUES($1,$2,$3,'FAILED',$4) ON CONFLICT DO NOTHING"
                ),
                &[&self.lease.run_id, &effect_key, &digest, &receipt],
            )
            .await
            .map_err(db_error)?;
        // The original relational transaction rolled back. An unexpected
        // existing journal entry is not evidence that this failure was recorded.
        if inserted != 1 {
            return Err("WIRE.EFFECT_UNKNOWN");
        }
        commit_active_effect(tx, &s, &self.lease).await?;
        let _ = db.release().await;
        Err(data_error(code))
    }
}

#[allow(clippy::too_many_arguments)] // Explicit authorization and execution context; do not reconstruct it at the callee.
async fn data_read(
    db: &mut Client,
    facts: &Value,
    op: &str,
    name: &str,
    input: &Value,
    caller: &Caller,
    wire: IdWire,
    schema: &str,
) -> Result<Value> {
    let mut request = if op == "aggregate" {
        if !input.is_object() {
            return Err("WIRE.BAD_VALUE");
        }
        json!({"aggregate": name, "input": input})
    } else {
        if !spike_v2_read::backend::worker_read_request_matches(name, input) {
            return Err("WIRE.BAD_VALUE");
        }
        input.clone()
    };
    let crypto = crate::encryption::ReadCrypto::new(facts).map_err(|e| data_error(e.code))?;
    crypto.prepare(facts, &mut request, schema);
    let plan = spike_v2_read::plan::plan_read_with_wire(facts, &request, caller, wire).map_err(|e| data_error(e.code))?;
    if op == "aggregate" && crate::encryption::declares_encrypted_projection(&plan.output_type) {
        return Err("WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE");
    }
    let rows = match tokio::time::timeout(Duration::from_millis(plan.deadline_ms), spike_v2_read::execute(db, &plan)).await {
        Ok(rows) => rows.map_err(|e| data_error(e.code))?,
        Err(_) => return Err("WIRE.DEADLINE_EXCEEDED"),
    };
    if op == "aggregate" {
        return spike_v4_worker::aggregate_reply(rows).map_err(|error| error.code);
    }
    let rows = crypto.finish_opened(db, facts, rows, &plan, wire, schema).await.map_err(|e| data_error(e.code))?;
    Ok(json!({"rows": rows}))
}

#[cfg(test)]
mod safety_tests {
    use super::*;

    #[test]
    fn job_log_lines_carry_only_a_well_formed_stored_trace_id() {
        let lease = |trace: Option<&str>| Lease {
            run_id: uuid::Uuid::nil(),
            epoch: 1,
            worker: "w".into(),
            owner: "o".into(),
            actor: 1,
            grant: json!({}),
            operation: "op".into(),
            contract: "c".into(),
            deployment: "d".into(),
            implementation: "i".into(),
            input: json!({}),
            attempt: 1,
            run_deadline: "x".into(),
            trace_id: trace.map(str::to_owned),
            reclaimed: false,
        };
        let trace = "4bf92f3577b34da6a3ce929d0e0e4738";
        assert_eq!(lease_trace_id(&lease(Some(trace))), trace);
        assert_eq!(lease_trace_id(&lease(Some(&format!("{trace}-00f067aa0ba902b7")))), trace);
        for bad in [None, Some(""), Some("not a trace\n{\"event\":\"forged\"}"), Some("4BF92F3577B34DA6A3CE929D0E0E4738"), Some(&"0".repeat(32)[..])]
        {
            assert_eq!(lease_trace_id(&lease(bad)), "0".repeat(32), "{bad:?}");
        }
    }

    #[test]
    fn effect_spans_are_children_of_the_active_step_and_carry_only_bounded_labels() {
        let step = aip_execution::trace_context::TraceContext::from_trace_id("4bf92f3577b34da6a3ce929d0e0e4738").with_span_id("00f067aa0ba902b7");
        let started = std::time::Instant::now();
        let ok = effect_span_data(&step, "e0e0e0e0e0e0e0e0".into(), "run-1", "files", Some("reports"), 0, None, started);
        assert_eq!((ok.name.as_str(), ok.trace_id.as_str()), ("EFFECT files", "4bf92f3577b34da6a3ce929d0e0e4738"));
        assert_eq!(ok.parent_span_id.as_deref(), Some("00f067aa0ba902b7"));
        assert_eq!(ok.span_id, "e0e0e0e0e0e0e0e0", "the caller chooses the id, so a child can name it as parent");
        assert_ne!(Some(ok.span_id.as_str()), step.span_id());
        assert_eq!(ok.status_code, crate::otlp::SpanStatusCode::Ok);
        assert!(ok.attributes.iter().any(|(k, v)| k == "aip.effect.name" && v == "reports"));
        // A worker-chosen kind or an undeclared name never becomes a span name or label.
        let rogue = effect_span_data(
            &step,
            "e1e1e1e1e1e1e1e1".into(),
            "run-1",
            "pii-9f3a@example.test",
            Some("pii-9f3a@example.test"),
            1,
            Some("WIRE.ACCESS_NOT_DECLARED"),
            started,
        );
        assert_eq!(rogue.name, "EFFECT other");
        assert_eq!(rogue.status_code, crate::otlp::SpanStatusCode::Error);
        assert_eq!(rogue.status_message.as_deref(), Some("WIRE.ACCESS_NOT_DECLARED"));
        assert!(!serde_json::to_string(&rogue.attributes).unwrap().contains("pii-9f3a"), "{:?}", rogue.attributes);
        let undeclared = effect_span_data(&step, "e2e2e2e2e2e2e2e2".into(), "run-1", "http", None, 0, Some("WIRE.ACCESS_NOT_DECLARED"), started);
        assert!(undeclared.attributes.iter().all(|(k, _)| k != "aip.effect.name"));
    }

    #[test]
    fn provider_spans_are_client_children_of_the_effect_and_carry_only_the_declared_name_and_a_code() {
        let step = aip_execution::trace_context::TraceContext::from_trace_id("4bf92f3577b34da6a3ce929d0e0e4738").with_span_id("00f067aa0ba902b7");
        let started = std::time::Instant::now();
        let ok = provider_span_data(&step, "e0e0e0e0e0e0e0e0", "run-1", "crm", false, 0, None, started);
        assert_eq!((ok.name.as_str(), ok.kind, ok.parent_span_id.as_deref()), ("HTTP provider", 3, Some("e0e0e0e0e0e0e0e0")));
        assert_eq!(ok.status_code, crate::otlp::SpanStatusCode::Ok);
        assert!(ok.attributes.iter().any(|(k, v)| k == "aip.provider.mode" && v == "call"));
        let failed = provider_span_data(&step, "e0e0e0e0e0e0e0e0", "run-1", "crm", true, 2, Some("WIRE.EFFECT_UNKNOWN"), started);
        assert!(failed.attributes.iter().any(|(k, v)| k == "aip.provider.mode" && v == "webhook"));
        assert_eq!((failed.status_code, failed.status_message.as_deref()), (crate::otlp::SpanStatusCode::Error, Some("WIRE.EFFECT_UNKNOWN")));
        let keys: Vec<&str> = failed.attributes.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["job.id", "job.depth", "aip.effect.kind", "aip.effect.name", "aip.provider.mode", "aip.code"]);
    }

    #[test]
    fn unsealed_job_writes_cannot_reach_encrypted_resource_or_effect_target() {
        let facts = json!({"resources":{
            "Secret":{"fields":{"value":{"encrypted":{"scope":{"kind":"service"}}}}},
            "Public":{"fields":{"value":{"ty":"Int"}},"transitions":{
                "touch":{},
                "copy":{"effects":[{"create":"Secret","values":{}}]},
                "update":{"effects":[{"update":"Secret","values":{}}]},
                "delete":{"effects":[{"delete":"Secret","match":{}}]}
            }}
        }});
        for name in ["Secret.touch", "Public.copy", "Public.update", "Public.delete"] {
            assert!(unsupported_encrypted_job_write(&facts, "apply", name, &json!({})));
        }
        assert!(!unsupported_encrypted_job_write(&facts, "apply", "Public.touch", &json!({})));
        assert!(unsupported_encrypted_job_write(&facts, "apply", "Public.touch", &json!({"input":{}})));
        assert!(unsupported_encrypted_job_write(&facts, "create", "Public", &json!({})));
        assert!(!unsupported_encrypted_job_write(&facts, "read", "Secret", &json!({})));
        for code in ["WIRE.ENCRYPTION_UNAVAILABLE", "WIRE.ENCRYPTION_CORRUPTED", "WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE"] {
            assert_eq!(data_error(code), code);
        }
    }

    #[test]
    fn file_quota_preserves_replays_and_rejects_inconsistent_receipts() {
        let cap = 10 * 1024 * 1024;
        assert_eq!(check_file_quota(0, 0, None, 1), Ok(()));
        assert_eq!(check_file_quota(99, cap - 1, Some(false), 1), Ok(()));
        assert_eq!(check_file_quota(99, cap, Some(false), 1), Err("WIRE.QUOTA_EXCEEDED"));
        assert_eq!(check_file_quota(100, cap, Some(true), 1), Ok(()));
        assert_eq!(check_file_quota(100, cap, Some(false), 0), Err("WIRE.QUOTA_EXCEEDED"));
        assert_eq!(check_file_quota(1, i64::MAX, Some(false), 1), Err("WIRE.QUOTA_EXCEEDED"));
        for (count, bytes, replay, size) in
            [(-1, 0, None, 1), (0, -1, None, 1), (0, 1, None, 1), (1, 0, None, 1), (0, 0, Some(true), 1), (0, 0, None, -1)]
        {
            assert_eq!(check_file_quota(count, bytes, replay, size), Err("WIRE.DB_UNAVAILABLE"));
        }
    }

    #[test]
    fn owned_request_retry_is_bounded_and_requires_rollback_proof() {
        for path in ["/jobs/enqueue", "/jobs/cancel", "/messages/enqueue"] {
            assert!(retryable_request(path, "WIRE.DB_UNAVAILABLE", true, 0));
            assert!(retryable_request(path, "WIRE.DB_UNAVAILABLE", true, 4));
            assert!(!retryable_request(path, "WIRE.DB_UNAVAILABLE", true, 5));
            assert!(!retryable_request(path, "WIRE.DB_UNAVAILABLE", false, 0));
            assert!(!retryable_request(path, "WIRE.COMMIT_UNKNOWN", true, 0));
        }
        for path in ["/jobs/signal", "/messages/claim", "/oauth/complete", "/files/put"] {
            assert!(!retryable_request(path, "WIRE.DB_UNAVAILABLE", true, 0));
        }
    }

    #[tokio::test]
    async fn postgres_owned_request_retry_requires_typed_conflict_and_rollback() {
        let mut db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        let attempts = std::sync::atomic::AtomicUsize::new(0);
        let outcome = retry_request(&mut db, "/jobs/enqueue", &attempts, |_, attempts| {
            Box::pin(async move {
                attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Err(request_conflict())
            })
        })
        .await;
        assert_eq!(outcome, Err("WIRE.DB_UNAVAILABLE"));
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 1, "no confirmed rollback, no retry");
        let attempts = std::sync::atomic::AtomicUsize::new(0);
        let outcome = retry_request(&mut db, "/jobs/enqueue", &attempts, |db, attempts| {
            Box::pin(async move {
                let tx = db.transaction().await.map_err(db_error)?;
                attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let error = db_error("diagnostic SQLSTATE 40001");
                finish_request(tx, Err(error)).await
            })
        })
        .await;
        assert_eq!(outcome, Err("WIRE.DB_UNAVAILABLE"));
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 1, "untyped diagnostic, no retry");
        let attempts = std::sync::atomic::AtomicUsize::new(0);
        let outcome = retry_request(&mut db, "/jobs/enqueue", &attempts, |db, attempts| {
            Box::pin(async move {
                let tx = db.transaction().await.map_err(db_error)?;
                attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let response = Err(request_conflict());
                finish_request(tx, response).await
            })
        })
        .await;
        assert_eq!(outcome, Err("WIRE.DB_UNAVAILABLE"));
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 6);
    }

    #[tokio::test]
    async fn postgres_owned_request_retry_recovers_actual_serialization_conflict() {
        let url = aip_test_support::test_database_url!();
        let mut db = spike_v2_read::connect_owned_with_url(url).await.unwrap();
        let control = spike_v2_read::connect_owned_with_url(url).await.unwrap();
        let table = format!("aip_retry_{}", uuid::Uuid::new_v4().simple());
        control
            .batch_execute(&format!("CREATE TABLE {table}(id int PRIMARY KEY, n int NOT NULL); INSERT INTO {table} VALUES(1,0),(2,0)"))
            .await
            .unwrap();
        let attempts = std::sync::atomic::AtomicUsize::new(0);
        let outcome = retry_request(&mut db, "/jobs/enqueue", &(&attempts, &control, &table), |db, context| {
            Box::pin(async move {
                let (attempts, control, table) = *context;
                let tx = db.build_transaction().isolation_level(tokio_postgres::IsolationLevel::RepeatableRead).start().await.map_err(db_error)?;
                attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let response = async {
                    tx.execute(&format!("UPDATE {table} SET n=n+1 WHERE id=2"), &[]).await.map_err(db_error)?;
                    if attempts.load(std::sync::atomic::Ordering::SeqCst) == 1 {
                        control.execute(&format!("UPDATE {table} SET n=n+1 WHERE id=1"), &[]).await.map_err(db_error)?;
                    }
                    tx.execute(&format!("UPDATE {table} SET n=n+1 WHERE id=1"), &[]).await.map_err(db_error)?;
                    Ok(json!({"ok":true}))
                }
                .await;
                finish_request(tx, response).await
            })
        })
        .await;
        let rows = control.query(&format!("SELECT n FROM {table} ORDER BY id"), &[]).await.unwrap();
        control.batch_execute(&format!("DROP TABLE {table}")).await.unwrap();
        assert_eq!(outcome, Ok(json!({"ok":true})));
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(rows.iter().map(|row| row.get::<_, i32>(0)).collect::<Vec<_>>(), vec![2, 1]);
    }

    #[tokio::test]
    async fn postgres_owned_request_retry_recovers_actual_deadlock() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let url = aip_test_support::test_database_url!();
        let control = spike_v2_read::connect_owned_with_url(url).await.unwrap();
        let mut one = spike_v2_read::connect_owned_with_url(url).await.unwrap();
        let mut two = spike_v2_read::connect_owned_with_url(url).await.unwrap();
        let table = format!("aip_retry_{}", uuid::Uuid::new_v4().simple());
        control
            .batch_execute(&format!("CREATE TABLE {table}(id int PRIMARY KEY, n int NOT NULL); INSERT INTO {table} VALUES(1,0),(2,0)"))
            .await
            .unwrap();
        let barrier = tokio::sync::Barrier::new(2);
        let a = AtomicUsize::new(0);
        let b = AtomicUsize::new(0);
        type Context<'a> = (&'a AtomicUsize, &'a tokio::sync::Barrier, &'a str, i32, i32);
        fn attempt<'a>(
            db: &'a mut Client,
            context: &'a Context<'_>,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value>> + Send + 'a>> {
            Box::pin(async move {
                let (attempts, barrier, table, first, second) = *context;
                let tx = db.transaction().await.map_err(db_error)?;
                let first_attempt = attempts.fetch_add(1, Ordering::SeqCst) == 0;
                let response = async {
                    tx.batch_execute("SET LOCAL deadlock_timeout='100ms'").await.map_err(db_error)?;
                    tx.execute(&format!("UPDATE {table} SET n=n+1 WHERE id=$1"), &[&first]).await.map_err(db_error)?;
                    if first_attempt {
                        barrier.wait().await;
                    }
                    tx.execute(&format!("UPDATE {table} SET n=n+1 WHERE id=$1"), &[&second]).await.map_err(db_error)?;
                    Ok(json!({"ok":true}))
                }
                .await;
                finish_request(tx, response).await
            })
        }
        let left = (&a, &barrier, table.as_str(), 1, 2);
        let right = (&b, &barrier, table.as_str(), 2, 1);
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(retry_request(&mut one, "/jobs/enqueue", &left, attempt), retry_request(&mut two, "/jobs/enqueue", &right, attempt))
        })
        .await;
        let rows = control.query(&format!("SELECT n FROM {table} ORDER BY id"), &[]).await.unwrap();
        control.batch_execute(&format!("DROP TABLE {table}")).await.unwrap();
        let (one, two) = result.unwrap();
        assert_eq!(one, Ok(json!({"ok":true})));
        assert_eq!(two, Ok(json!({"ok":true})));
        assert_eq!(a.load(Ordering::SeqCst) + b.load(Ordering::SeqCst), 3);
        assert_eq!(rows.iter().map(|row| row.get::<_, i32>(0)).collect::<Vec<_>>(), vec![2, 2]);
    }

    /// 서버가 끝낸 backend의 연결로 열린 트랜잭션을 돌려준다. 클라이언트가 닫힘을 알아챈 뒤에만 돌려주므로 COMMIT은 나갈 수 없다.
    async fn transaction_on_a_terminated_backend(victim: &mut tokio_postgres::Client) -> tokio_postgres::Transaction<'_> {
        let control = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        let tx = victim.transaction().await.unwrap();
        let pid: i32 = tx.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
        control.execute("SELECT pg_terminate_backend($1)", &[&pid]).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !tx.client().is_closed() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("client must notice that its backend was terminated");
        tx
    }

    /// 이미 닫힌 연결에는 COMMIT이 나가지 못한다. 서버는 끊긴 연결의 열린 트랜잭션을 rollback하므로 결과가 불확실하지 않다.
    #[tokio::test]
    async fn commit_request_on_an_already_closed_connection_is_db_unavailable() {
        let mut victim = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        let tx = transaction_on_a_terminated_backend(&mut victim).await;
        assert_eq!(commit_request(tx).await, Err("WIRE.DB_UNAVAILABLE"), "COMMIT never left the client, so the outcome is known");
    }

    #[tokio::test]
    async fn commit_effect_on_an_already_closed_connection_is_db_unavailable() {
        let mut victim = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        let tx = transaction_on_a_terminated_backend(&mut victim).await;
        assert_eq!(commit_effect(tx).await, Err("WIRE.DB_UNAVAILABLE"), "COMMIT never left the client, so a job retry is safe");
    }

    #[tokio::test]
    async fn commit_request_that_succeeds_is_ok() {
        let mut db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        let tx = db.transaction().await.unwrap();
        tx.batch_execute("SELECT 1").await.unwrap();
        assert_eq!(commit_request(tx).await, Ok(()));
    }

    #[tokio::test]
    async fn nested_authorization_rechecks_each_policy_and_actual_input() {
        let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        // The planner needs only these normalized authorization facts for constant and input checks.
        let mut facts = json!({"resources":{},"operations":{
            "root":{"input":[],"allow":{"lit":true}},
            "child":{"input":[["n","Int",[1,9]]],"allow":{"lit":true}},
            "leaf":{"input":[],"allow":{"lit":true}}
        }});
        let nested = vec![("child".to_owned(), json!({"n":1})), ("leaf".to_owned(), json!({}))];
        assert!(authorize_chain(&*db, &facts, "root", &json!({}), &nested, 1, IdWire::SafeNumber).await.is_ok());
        for name in ["root", "child", "leaf"] {
            facts["operations"][name]["allow"] = json!({"lit":false});
            assert!(matches!(authorize_chain(&*db, &facts, "root", &json!({}), &nested, 1, IdWire::SafeNumber).await, Err("WIRE.ACCESS_DENIED")));
            facts["operations"][name]["allow"] = json!({"lit":true});
        }
        let wrong_input = vec![("child".to_owned(), json!({"n":10}))];
        assert!(matches!(authorize_chain(&*db, &facts, "root", &json!({}), &wrong_input, 1, IdWire::SafeNumber).await, Err("WIRE.BAD_VALUE")));
    }

    #[tokio::test]
    async fn heartbeat_budget_bounds_a_stalled_database_round_trip() {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(20);
        assert_eq!(bounded_heartbeat(deadline, std::future::pending()).await, Err("WIRE.DB_UNAVAILABLE"));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        assert_eq!(bounded_heartbeat(deadline, async { Ok(()) }).await, Ok(()));
        assert_eq!(bounded_heartbeat(deadline, async { Err("WIRE.LEASE_LOST") }).await, Err("WIRE.LEASE_LOST"));
    }

    #[tokio::test]
    async fn settlement_commit_ack_wait_is_bounded_without_claiming_failure() {
        let short = Duration::from_millis(20);
        assert!(!settlement_acknowledged(std::future::pending::<std::result::Result<(), ()>>(), short).await);
        assert!(!settlement_acknowledged(async { Err(()) }, short).await);
        assert!(settlement_acknowledged(async { Ok::<(), ()>(()) }, short).await);
    }

    #[test]
    fn settlement_attempt_deadline_preserves_commit_uncertainty() {
        assert!(matches!(settlement_after_deadline(None, None), Settlement::Transient("settlement deadline")));
        let expected = OutcomeExpectation::new("SUCCEEDED", None, Some(json!({"done":true})));
        match settlement_after_deadline(None, Some(expected.clone())) {
            Settlement::AckUnknown(actual) => {
                assert_eq!(actual.state, expected.state);
                assert_eq!(actual.code, expected.code);
                assert_eq!(actual.output, expected.output);
            }
            _ => panic!("a lost acknowledgement cannot become a pre-commit failure"),
        }
        assert!(matches!(
            settlement_after_deadline(Some(Settlement::Decided { state: "SUCCEEDED", code: None }), Some(expected)),
            Settlement::Decided { state: "SUCCEEDED", code: None }
        ));
        let cancel = OutcomeExpectation::cancelled(Some("WIRE.RETRY_LATER".to_owned()));
        assert!(matches!(settlement_after_deadline(None, Some(cancel)), Settlement::AckUnknown(_)));
    }

    #[tokio::test]
    async fn cancelled_retry_receipt_preserves_stored_error_without_reporting_a_new_failure() {
        let s = format!("aip_job_cancel_receipt_{}", std::process::id());
        let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        db.batch_execute(&format!("CREATE SCHEMA {s}; {}", aip_execution::ddl(&s).unwrap())).await.unwrap();
        let store = Store::new(&s).unwrap();
        store
            .enqueue(
                &*db,
                NewRun {
                    owner: "owner".into(),
                    actor: 1,
                    grant: json!({}),
                    operation: "probe".into(),
                    contract: "c".into(),
                    deployment: "d".into(),
                    implementation: "i".into(),
                    input: json!({}),
                    key: "probe".into(),
                    timeout_ms: 10000,
                    max_attempts: 2,
                    ttl_ms: 10000,
                    delay_ms: 0,
                    trace_id: None,
                },
            )
            .await
            .unwrap();
        let first = store.claim(&*db, "worker").await.unwrap().unwrap();
        assert!(store.retry(&*db, &first, "WIRE.RETRY_LATER").await.unwrap());
        db.batch_execute(&format!("UPDATE {s}.aip_jobs SET next_run_at=clock_timestamp()")).await.unwrap();
        let next = store.claim(&*db, "worker").await.unwrap().unwrap();
        assert_eq!(next.attempt, 2);
        store.cancel(&*db, &next.run_id.to_string(), &next.owner).await.unwrap();
        assert!(store.acknowledge_cancel(&*db, &next).await.unwrap());
        let row = db
            .query_one(
                &format!("SELECT state,lease_epoch,attempt,lease_owner,output,error,lease_until IS NULL FROM {s}.aip_jobs WHERE id=$1 AND owner=$2"),
                &[&next.run_id, &next.owner],
            )
            .await
            .unwrap();
        let expected = OutcomeExpectation::cancelled(Some("WIRE.RETRY_LATER".to_owned()));
        assert!(expected.matches(&row, &next).unwrap());
        assert_eq!(expected.code, None);
        assert!(!expected.matches(&row, &first).unwrap());
        assert!(!OutcomeExpectation::cancelled(None).matches(&row, &next).unwrap());
        // A terminal-looking row that still has a lease deadline is not an
        // exact receipt of the settlement UPDATE.
        db.execute(&format!("UPDATE {s}.aip_jobs SET lease_until=clock_timestamp() WHERE id=$1"), &[&next.run_id]).await.unwrap();
        let row = db
            .query_one(
                &format!("SELECT state,lease_epoch,attempt,lease_owner,output,error,lease_until IS NULL FROM {s}.aip_jobs WHERE id=$1 AND owner=$2"),
                &[&next.run_id, &next.owner],
            )
            .await
            .unwrap();
        assert!(!expected.matches(&row, &next).unwrap());
        db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
    }

    #[tokio::test]
    async fn queued_cancellation_with_unsettled_effect_is_persisted_as_failure() {
        let s = format!("aip_job_queued_cancel_{}", std::process::id());
        let mut db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        db.batch_execute(&format!(
            "CREATE SCHEMA {s}; {}; CREATE TABLE {s}.aip_effects (run_id uuid NOT NULL,state text NOT NULL,result jsonb)",
            aip_execution::ddl(&s).unwrap()
        ))
        .await
        .unwrap();
        let store = Store::new(&s).unwrap();
        let run = store
            .enqueue(
                &*db,
                NewRun {
                    owner: "owner".into(),
                    actor: 1,
                    grant: json!({"scope":"test"}),
                    operation: "probe".into(),
                    contract: "c".into(),
                    deployment: "d".into(),
                    implementation: "i".into(),
                    input: json!({}),
                    key: "cancel".into(),
                    timeout_ms: 10000,
                    max_attempts: 2,
                    ttl_ms: 10000,
                    delay_ms: 60000,
                    trace_id: None,
                },
            )
            .await
            .unwrap();
        db.execute(&format!("INSERT INTO {s}.aip_effects(run_id,state) VALUES($1::text::uuid,'UNKNOWN')"), &[&run.id]).await.unwrap();
        let tx = db.transaction().await.unwrap();
        assert_eq!(store.cancel(&tx, &run.id, "owner").await.unwrap().unwrap().state, "CANCELLED");
        assert!(!run_has_unsettled_effect(&tx, &s, &run.id, "other").await.unwrap());
        assert!(run_has_unsettled_effect(&tx, &s, &run.id, "owner").await.unwrap());
        assert!(persist_unconfirmed_cancel(&tx, &s, &run.id, "other").await.is_err());
        persist_unconfirmed_cancel(&tx, &s, &run.id, "owner").await.unwrap();
        tx.commit().await.unwrap();
        let stored = store.status(&*db, &run.id, "owner").await.unwrap().unwrap();
        assert_eq!(stored.state, "FAILED");
        assert_eq!(stored.error.as_deref(), Some("WIRE.CANCELLATION_UNCONFIRMED"));
        db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
    }

    // Both transport failures look like a missing acknowledgement to the
    // worker. Only the database row distinguishes a committed outcome from a
    // rolled-back settlement. Exercise the real PostgreSQL protocol, not a mock.
    #[tokio::test]
    async fn terminal_settlement_reconciles_real_commit_ack_loss() {
        use aip_test_fault_proxy::{start, Fault};

        let s = format!("aip_job_ack_loss_{}", std::process::id());
        let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        db.batch_execute(&format!("CREATE SCHEMA {s}; {}", aip_execution::ddl(&s).unwrap())).await.unwrap();
        let store = Store::new(&s).unwrap();
        for (key, fault, committed) in [("ack-drop", Fault::AckDropFin, true), ("commit-cut", Fault::CutOnCommitSent, false)] {
            store
                .enqueue(
                    &*db,
                    NewRun {
                        owner: "owner".into(),
                        actor: 1,
                        grant: json!({}),
                        operation: "probe".into(),
                        contract: "c".into(),
                        deployment: "d".into(),
                        implementation: "i".into(),
                        input: json!({}),
                        key: key.into(),
                        timeout_ms: 30000,
                        max_attempts: 1,
                        ttl_ms: 30000,
                        delay_ms: 0,
                        trace_id: None,
                    },
                )
                .await
                .unwrap();
            let lease = store.claim(&*db, "worker").await.unwrap().unwrap();
            let (proxy, fired) = start(fault).await;
            let url = aip_test_support::database_url_via_proxy(proxy.port());
            let mut victim = spike_v2_read::connect_owned_with_url(&url).await.unwrap();
            let tx = victim.transaction().await.unwrap();
            let output = json!({"done":true});
            assert!(store.finish(&tx, &lease, output.clone()).await.unwrap());
            let expected = OutcomeExpectation::new("SUCCEEDED", None, Some(output.clone()));
            assert!(!settlement_acknowledged(tx.commit(), SETTLE_COMMIT_ACK_TIMEOUT).await);
            tokio::time::timeout(Duration::from_secs(5), fired).await.unwrap().unwrap();
            drop(victim);
            let row = db
                .query_one(
                    &format!(
                        "SELECT state,lease_epoch,attempt,lease_owner,output,error,lease_until IS NULL FROM {s}.aip_jobs WHERE id=$1 AND owner=$2"
                    ),
                    &[&lease.run_id, &lease.owner],
                )
                .await
                .unwrap();
            assert_eq!(expected.matches(&row, &lease).unwrap(), committed);
            if !committed {
                assert_eq!(row.get::<_, String>(0), "RUNNING");
                // Repeating only the outcome write is safe; the worker is not
                // invoked again and the original lease still fences settlement.
                assert!(tokio::time::timeout(Duration::from_secs(5), store.finish(&*db, &lease, output)).await.unwrap().unwrap());
            }
            let row = db
                .query_one(
                    &format!(
                        "SELECT state,lease_epoch,attempt,lease_owner,output,error,lease_until IS NULL FROM {s}.aip_jobs WHERE id=$1 AND owner=$2"
                    ),
                    &[&lease.run_id, &lease.owner],
                )
                .await
                .unwrap();
            assert!(expected.matches(&row, &lease).unwrap());
        }
        db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
    }

    #[test]
    fn unobserved_worker_stop_cannot_publish_success_retry_or_confirm_cancel() {
        for result in [Ok(json!({"done":true})), Err("WIRE.WORKER_FAILED"), Err("WIRE.RETRY_LATER")] {
            assert_eq!(stopped_worker_outcome(result.clone(), true), result);
            let outcome = stopped_worker_outcome(result, false);
            assert_eq!(outcome, Err("WIRE.CANCELLATION_UNCONFIRMED"));
            assert!(!cancellation_can_be_confirmed(&outcome, false));
            assert_eq!(settlement_result_after_guard(&outcome, Err("WIRE.UNAUTHENTICATED"), false), outcome);
            assert_eq!(settlement_result_after_guard(&outcome, Ok(()), true), Err("WIRE.EFFECT_UNKNOWN"));
        }
        let uncertain = stopped_worker_outcome(Err("WIRE.COMMIT_UNKNOWN"), false);
        assert_eq!(uncertain, Err("WIRE.COMMIT_UNKNOWN"));
        assert!(!cancellation_can_be_confirmed(&uncertain, false));
        assert!(!cancellation_can_be_confirmed(&Err("WIRE.EFFECT_UNKNOWN"), false));
        assert!(!cancellation_can_be_confirmed(&Ok(json!({})), true));
        assert!(cancellation_can_be_confirmed(&Err("WIRE.WORKER_FAILED"), false));
    }

    #[test]
    fn pending_effect_prevents_success_and_retry_without_hiding_commit_uncertainty() {
        assert_eq!(settlement_result(&Ok(json!({"done":true})), false), Ok(json!({"done":true})));
        assert_eq!(settlement_result(&Ok(json!({"done":true})), true), Err("WIRE.EFFECT_UNKNOWN"));
        assert_eq!(settlement_result(&Err("WIRE.DB_UNAVAILABLE"), true), Err("WIRE.EFFECT_UNKNOWN"));
        assert_eq!(settlement_result(&Err("WIRE.DB_UNAVAILABLE"), false), Err("WIRE.DB_UNAVAILABLE"));
        assert_eq!(settlement_result(&Err("WIRE.COMMIT_UNKNOWN"), true), Err("WIRE.COMMIT_UNKNOWN"));
    }

    #[test]
    fn admission_refusal_cannot_erase_prior_effect_or_commit_uncertainty() {
        for code in ["WIRE.UNAUTHENTICATED", "WIRE.ACCESS_DENIED", "WIRE.IMPLEMENTATION_CHANGED", "WIRE.DEPLOYMENT_CHANGED"] {
            assert_eq!(settlement_result_after_guard(&Ok(json!({})), Err(code), false), Err(code));
            assert_eq!(settlement_result_after_guard(&Err("WIRE.WORKER_FAILED"), Err(code), true), Err("WIRE.EFFECT_UNKNOWN"));
            assert_eq!(settlement_result_after_guard(&Err("WIRE.COMMIT_UNKNOWN"), Err(code), false), Err("WIRE.COMMIT_UNKNOWN"));
        }
    }

    #[test]
    fn http_effect_input_is_validated_before_claiming_the_key() {
        assert!(validate_http_effect_input(&json!({"key":"k","input":null}), false).is_ok());
        assert!(validate_http_effect_input(&json!({"key":"k","input":{},"url":"https://example.test"}), true).is_ok());
        for invalid in [json!({"key":"k"}), json!({"key":"k","input":{},"url":"https://example.test"}), json!({"key":"k","input":{},"extra":1})] {
            assert_eq!(validate_http_effect_input(&invalid, false), Err("WIRE.BAD_VALUE"));
        }
        for invalid in
            [json!({"key":"k","input":{}}), json!({"key":"k","input":{},"url":null}), json!({"key":"","input":{},"url":"https://example.test"})]
        {
            assert_eq!(validate_http_effect_input(&invalid, true), Err("WIRE.BAD_VALUE"));
        }
    }

    #[test]
    fn http_retry_marker_only_allows_acknowledged_safe_failures() {
        for code in [
            "WIRE.CIRCUIT_OPEN",
            "WIRE.DELIVERY_FAILED",
            "WIRE.INTEGRATION_AUTH_FAILED",
            "WIRE.INTEGRATION_RATE_LIMITED",
            "WIRE.INTEGRATION_LIMIT_UNAVAILABLE",
            "WIRE.INTEGRATION_RETRY_STATUS",
        ] {
            assert!(retryable_http_journal_result(&json!({"code":code,"retryableHttp":true}), false, false));
        }
        for code in ["WIRE.BAD_VALUE", "WIRE.DESTINATION_REJECTED"] {
            let marker = json!({"code":code,"retryableHttp":true});
            assert!(retryable_http_journal_result(&marker, true, false));
            assert!(!retryable_http_journal_result(&marker, false, false));
        }
        for code in ["WIRE.EFFECT_UNKNOWN", "WIRE.COMMIT_UNKNOWN", "WIRE.WORKER_FAILED"] {
            assert!(!retryable_http_journal_result(&json!({"code":code,"retryableHttp":true}), true, false));
        }
        assert!(!retryable_http_journal_result(&json!({"code":"WIRE.DELIVERY_FAILED"}), true, false));
        assert!(retryable_http_journal_result(&json!({"code":"WIRE.BAD_VALUE","retryableHttp":true}), false, true));
        assert!(!retryable_http_journal_result(&json!({"code":"WIRE.DESTINATION_REJECTED","retryableHttp":true}), false, true));
    }

    #[test]
    fn only_effect_none_nested_worker_failures_can_reopen_pending_intent() {
        let pure = json!({"effect":"none","access":{}});
        let managed = json!({"effect":"managed","access":{"read.Item":true}});
        let fail = |code| Err(Reject { code, msg: String::new() });
        assert!(nested_worker_failure_is_retryable(&pure, &fail("WIRE.WORKER_FAILED")));
        assert!(!nested_worker_failure_is_retryable(&managed, &fail("WIRE.WORKER_FAILED")));
        assert!(!nested_worker_failure_is_retryable(&pure, &fail("WIRE.COMMIT_UNKNOWN")));
        assert!(!nested_worker_failure_is_retryable(&pure, &Ok(json!({}))));
        let marker = json!({"code":"WIRE.WORKER_FAILED","retryablePure":true});
        assert!(retryable_nested_journal_result(&pure, &marker));
        assert!(!retryable_nested_journal_result(&managed, &marker));
        assert!(!retryable_nested_journal_result(&pure, &json!({"code":"WIRE.WORKER_FAILED"})));
        assert!(!retryable_nested_journal_result(&pure, &json!({"code":"WIRE.COMMIT_UNKNOWN","retryablePure":true})));
        let managed_job = json!({"kind":"job","effect":"managed","access":{"read.Item":true}});
        assert!(retryable_nested_journal_result(&managed_job, &json!({"code":"WIRE.WORKER_FAILED","retryableBeforeInvoke":true})));
        assert!(!retryable_nested_journal_result(&managed_job, &json!({"code":"WIRE.WORKER_FAILED"})));
        assert!(!retryable_nested_journal_result(&managed_job, &json!({"code":"WIRE.COMMIT_UNKNOWN","retryableBeforeInvoke":true})));
        // D-8b: a child's declared provider status reopens a managed child job, and nothing else does.
        let child = json!({"code":"WIRE.INTEGRATION_RETRY_STATUS","retryableChild":true});
        assert!(retryable_nested_journal_result(&managed_job, &child));
        assert!(!retryable_nested_journal_result(&managed, &child));
        assert!(!retryable_nested_journal_result(&managed_job, &json!({"code":"WIRE.INTEGRATION_RETRY_STATUS"})));
        assert!(!retryable_nested_journal_result(&managed_job, &json!({"code":"WIRE.COMMIT_UNKNOWN","retryableChild":true})));
        assert_eq!(nested_retry_marker(&managed_job, "WIRE.INTEGRATION_RETRY_STATUS", false, false), Some(child));
        assert_eq!(nested_retry_marker(&managed_job, "WIRE.INTEGRATION_RETRY_STATUS", false, true), None);
        assert_eq!(nested_retry_marker(&managed, "WIRE.INTEGRATION_RETRY_STATUS", false, false), None);
        assert!(nested_retry_marker(&managed_job, "WIRE.WORKER_FAILED", true, false).is_some());
        assert!(nested_retry_marker(&managed_job, "WIRE.WORKER_FAILED", true, true).is_none());
        assert!(nested_retry_marker(&managed_job, "WIRE.WORKER_FAILED", false, false).is_none());
        assert!(nested_retry_marker(&managed_job, "WIRE.COMMIT_UNKNOWN", true, false).is_none());
    }

    #[test]
    fn nested_contract_is_checked_before_an_effect_key_is_claimed() {
        let facts = json!({"operations":{
            "lookup":{"kind":"read","effect":"none","access":{},"input":[["count","Int"]]},
            "child":{"kind":"job","effect":"managed","access":{"read.Item":true},"input":[]}
        }});
        let parent = vec!["read.Item".to_owned()];
        assert!(nested_job_capabilities(&facts, "lookup", &json!({"key":"k","input":{"count":1}}), IdWire::SafeNumber, &parent, 0).is_ok());
        assert_eq!(
            nested_job_capabilities(&facts, "lookup", &json!({"key":"k","input":{"count":9007199254740992_i64}}), IdWire::SafeNumber, &parent, 0),
            Err("WIRE.BAD_VALUE")
        );
        assert_eq!(
            nested_job_capabilities(&facts, "child", &json!({"key":"k","input":{}}), IdWire::SafeNumber, &[], 0),
            Err("WIRE.ACCESS_NOT_DECLARED")
        );
        assert_eq!(
            nested_job_capabilities(&facts, "child", &json!({"key":"k","input":{}}), IdWire::SafeNumber, &parent, 8),
            Err("WIRE.COST_EXCEEDED")
        );
        assert_eq!(
            nested_job_capabilities(&facts, "child", &json!({"key":"k","input":{},"extra":true}), IdWire::SafeNumber, &parent, 0),
            Err("WIRE.BAD_VALUE")
        );
    }

    #[test]
    fn nested_effect_errors_preserve_uncertainty_and_infrastructure_codes() {
        for code in [
            "WIRE.COMMIT_UNKNOWN",
            "WIRE.EFFECT_UNKNOWN",
            "WIRE.DB_UNAVAILABLE",
            "WIRE.IDEMPOTENCY_MISMATCH",
            "WIRE.UNAUTHENTICATED",
            "WIRE.DEPLOYMENT_CHANGED",
            "WIRE.IMPLEMENTATION_CHANGED",
            "WIRE.WORKER_FAILED",
        ] {
            assert_eq!(step_error(code), code);
            assert_eq!(data_error(code), code);
        }
        assert_eq!(data_error("WIRE.ACCESS_DENIED"), "WIRE.ACCESS_DENIED");
        assert_eq!(data_error("WIRE.MISSING_TARGET"), "WIRE.MISSING_TARGET");
        assert_eq!(data_error("untrusted"), "WIRE.STEP_FAILED");
    }

    #[test]
    fn nested_uncertainty_is_not_a_terminal_failure_receipt() {
        assert_eq!(nested_unresolved_code("WIRE.COMMIT_UNKNOWN"), Some("WIRE.COMMIT_UNKNOWN"));
        assert_eq!(nested_unresolved_code("WIRE.EFFECT_UNKNOWN"), Some("WIRE.EFFECT_UNKNOWN"));
        assert_eq!(nested_unresolved_code("WIRE.CANCELLATION_UNCONFIRMED"), Some("WIRE.EFFECT_UNKNOWN"));
        for code in ["WIRE.WORKER_FAILED", "WIRE.DB_UNAVAILABLE", "WIRE.BAD_VALUE", "WIRE.CHECK_FAILED", "WIRE.EXTENSION_REJECTED"] {
            assert_eq!(nested_unresolved_code(code), None);
        }
        for code in ["WIRE.COMMIT_UNKNOWN", "WIRE.EFFECT_UNKNOWN"] {
            let outcome = Err(nested_unresolved_code(code).unwrap());
            assert!(!cancellation_can_be_confirmed(&outcome, true));
            assert_eq!(settlement_result_after_guard(&outcome, Ok(()), true), Err(code));
        }
    }

    #[test]
    fn nested_failure_projection_preserves_business_and_lifecycle_codes() {
        assert_eq!(nested_error("WIRE.OUTPUT_INVALID"), "WIRE.STEP_FAILED");
        assert_eq!(data_error("WIRE.OUTPUT_INVALID"), "WIRE.OUTPUT_INVALID");
        assert_eq!(nested_error("WIRE.EXTENSION_ERROR"), "WIRE.STEP_FAILED");
        assert_eq!(nested_error("WIRE.EXTENSION_REJECTED"), "WIRE.EXTENSION_REJECTED");
        for code in [
            "WIRE.ACCESS_DENIED",
            "WIRE.COST_EXCEEDED",
            "WIRE.LEASE_LOST",
            "WIRE.DEADLINE_EXCEEDED",
            "WIRE.UNAUTHENTICATED",
            "WIRE.DEPLOYMENT_CHANGED",
            "WIRE.IMPLEMENTATION_CHANGED",
            "WIRE.WORKER_FAILED",
            "WIRE.EFFECT_UNKNOWN",
            "WIRE.COMMIT_UNKNOWN",
            "WIRE.DB_UNAVAILABLE",
            "WIRE.IDEMPOTENCY_MISMATCH",
        ] {
            assert_eq!(nested_error(code), code);
        }
    }

    #[test]
    fn message_gc_requires_enabled_infrastructure_and_declared_access() {
        let active = json!({"operations":{"dispatch":{"kind":"job","access":{"messages.notifications":true}}}});
        let inactive = json!({"operations":{"read":{"kind":"query","access":{"messages.notifications":true}}}});
        assert!(should_cleanup_messages(true, &active));
        assert!(!should_cleanup_messages(false, &active));
        assert!(!should_cleanup_messages(true, &inactive));
        assert!(!should_cleanup_messages(true, &json!({"operations":{}})));
    }

    #[tokio::test]
    async fn effect_commit_rechecks_lease_after_final_statement() {
        let s = format!("aip_job_commit_fence_{}", std::process::id());
        let mut db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        db.batch_execute(&format!("CREATE SCHEMA {s}; {}; CREATE TABLE {s}.probe(value integer)", aip_execution::ddl(&s).unwrap())).await.unwrap();
        let store = Store::new(&s).unwrap();
        store
            .enqueue(
                &*db,
                NewRun {
                    owner: "owner".into(),
                    actor: 1,
                    grant: json!({}),
                    operation: "probe".into(),
                    contract: "c".into(),
                    deployment: "d".into(),
                    implementation: "i".into(),
                    input: json!({}),
                    key: "probe".into(),
                    timeout_ms: 10000,
                    max_attempts: 1,
                    ttl_ms: 10000,
                    delay_ms: 0,
                    trace_id: None,
                },
            )
            .await
            .unwrap();
        let lease = store.claim(&*db, "worker").await.unwrap().unwrap();
        let tx = db.transaction().await.unwrap();
        lock_running_lease(&tx, &s, &lease).await.unwrap();
        tx.batch_execute(&format!("INSERT INTO {s}.probe VALUES(1)")).await.unwrap();
        commit_active_effect(tx, &s, &lease).await.unwrap();

        // A deterministic DB-clock expiry models exhaustion during the last journal statement.
        let tx = db.transaction().await.unwrap();
        lock_running_lease(&tx, &s, &lease).await.unwrap();
        tx.batch_execute(&format!("INSERT INTO {s}.probe VALUES(2); UPDATE {s}.aip_jobs SET attempt_deadline=clock_timestamp()-interval '1 second'"))
            .await
            .unwrap();
        assert_eq!(commit_active_effect(tx, &s, &lease).await, Err("WIRE.LEASE_LOST"));
        let count: i64 = db.query_one(&format!("SELECT count(*) FROM {s}.probe"), &[]).await.unwrap().get(0);
        assert_eq!(count, 1, "expired effect must roll back the entire transaction");

        // Read admission, final reauthorization, file reads and successful
        // journal replays share the same final fence, without effect COMMIT semantics.
        let tx = db.transaction().await.unwrap();
        lock_running_lease(&tx, &s, &lease).await.unwrap();
        commit_active_read(tx, &s, &lease).await.unwrap();
        let tx = db.transaction().await.unwrap();
        lock_running_lease(&tx, &s, &lease).await.unwrap();
        tx.batch_execute(&format!("UPDATE {s}.aip_jobs SET attempt_deadline=clock_timestamp()-interval '1 second'")).await.unwrap();
        assert_eq!(commit_active_read(tx, &s, &lease).await, Err("WIRE.LEASE_LOST"));
        db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
    }

    #[tokio::test]
    async fn collector_removes_payloads_files_and_old_tombstones() {
        let s = format!("aip_job_gc_{}", std::process::id());
        let mut db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        db.batch_execute(&format!(
            "CREATE SCHEMA {s}; {}; {}; {}; CREATE TABLE {s}.aip_effects(run_id uuid REFERENCES {s}.aip_jobs(id),result jsonb)",
            aip_execution::ddl(&s).unwrap(),
            aip_execution::files::Store::new(&s).unwrap().ddl(),
            aip_execution::messages::ddl(&s).unwrap()
        ))
        .await
        .unwrap();
        let store = Store::new(&s).unwrap();
        let mut ids = vec![];
        for key in ["expired", "old", "active"] {
            let run = store
                .enqueue(
                    &*db,
                    NewRun {
                        owner: "owner".into(),
                        actor: 1,
                        grant: json!({"subject":"private"}),
                        operation: "count".into(),
                        contract: "c".into(),
                        deployment: "d".into(),
                        implementation: "i".into(),
                        input: json!({"text":"private"}),
                        key: key.into(),
                        timeout_ms: 1000,
                        max_attempts: 1,
                        ttl_ms: 1000,
                        delay_ms: 0,
                        trace_id: None,
                    },
                )
                .await
                .unwrap();
            ids.push(run.id);
        }
        db.batch_execute(&format!("UPDATE {s}.aip_jobs SET state='SUCCEEDED',output='{{\"secret\":true}}',result_expires_at=clock_timestamp()-interval '1 second' WHERE idempotency_key='expired'; UPDATE {s}.aip_jobs SET state='FAILED',result_expires_at=clock_timestamp()-interval '31 days' WHERE idempotency_key='old'; INSERT INTO {s}.aip_effects SELECT id,'{{\"secret\":true}}' FROM {s}.aip_jobs; INSERT INTO {s}.aip_files(handle,owner,bucket,name,media_type,content,expires_at) VALUES(md5('file')::uuid,'owner','reports','old','text/plain','private',clock_timestamp()-interval '1 second')")).await.unwrap();
        let message_store = aip_execution::messages::MessageStore::new(&s).unwrap();
        message_store
            .enqueue(
                &*db,
                aip_execution::messages::NewMessage {
                    owner: "owner".into(),
                    queue: "notifications".into(),
                    key: "expired-message".into(),
                    payload: json!({"private":true}),
                    max_deliveries: 3,
                    ttl_ms: 60_000,
                    delay_ms: 0,
                },
            )
            .await
            .unwrap();
        db.execute(&format!("UPDATE {s}.aip_messages SET expires_at=clock_timestamp()-interval '1 second'"), &[]).await.unwrap();
        // An expired snapshot is not permission to erase receipts belonging
        // to a job whose transition is locked by another transaction.
        let mut competing = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        let locked = competing.transaction().await.unwrap();
        locked.query_one(&format!("SELECT id FROM {s}.aip_jobs WHERE idempotency_key='expired' FOR UPDATE"), &[]).await.unwrap();
        collect_expired(&mut db, &s, &Sweep { messages: false, retention: Default::default(), handled_topics: &[], events: false, workflows: false })
            .await
            .unwrap();
        let retained: Option<Value> = db
            .query_one(&format!("SELECT e.result FROM {s}.aip_effects e JOIN {s}.aip_jobs j ON e.run_id=j.id WHERE j.idempotency_key='expired'"), &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(retained, Some(json!({"secret":true})), "locked job receipts must survive concurrent cleanup");
        assert_eq!(db.query_one(&format!("SELECT count(*) FROM {s}.aip_messages"), &[]).await.unwrap().get::<_, i64>(0), 1);
        locked.commit().await.unwrap();
        collect_expired(&mut db, &s, &Sweep { messages: true, retention: Default::default(), handled_topics: &[], events: false, workflows: false })
            .await
            .unwrap();
        assert_eq!(db.query_one(&format!("SELECT count(*) FROM {s}.aip_messages"), &[]).await.unwrap().get::<_, i64>(0), 0);
        let rows =
            db.query(&format!("SELECT idempotency_key,input,grant_data,output FROM {s}.aip_jobs ORDER BY idempotency_key"), &[]).await.unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].get::<_, String>(0), "active");
        assert_eq!(rows[0].get::<_, Value>(1), json!({"text":"private"}));
        assert_eq!(rows[1].get::<_, Value>(1), json!({}));
        assert_eq!(rows[1].get::<_, Value>(2), json!({}));
        assert!(rows[1].get::<_, Option<Value>>(3).is_none());
        assert_eq!(db.query_one(&format!("SELECT count(*) FROM {s}.aip_effects WHERE result IS NOT NULL"), &[]).await.unwrap().get::<_, i64>(0), 1);
        assert_eq!(db.query_one(&format!("SELECT count(*) FROM {s}.aip_files"), &[]).await.unwrap().get::<_, i64>(0), 0);
        assert!(store.status(&*db, &ids[1], "owner").await.unwrap().is_none());
        db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
    }

    #[tokio::test]
    async fn managed_files_enforce_total_quota_and_reclaim_expired_content() {
        let s = format!("aip_file_quota_{}", std::process::id());
        let mut db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        db.batch_execute(&format!("CREATE SCHEMA {s}; {}", aip_execution::files::Store::new(&s).unwrap().ddl())).await.unwrap();
        db.batch_execute(&format!("INSERT INTO {s}.aip_files(handle,owner,bucket,name,media_type,content) SELECT md5(i::text)::uuid,'owner','reports',i::text,'text/plain',''::bytea FROM generate_series(1,100) i")).await.unwrap();
        let tx = db.transaction().await.unwrap();
        assert_eq!(file_budget(&tx, &s, "owner", "reports", "new", 1, "").await, Err("WIRE.QUOTA_EXCEEDED"));
        assert!(file_budget(&tx, &s, "owner", "reports", "1", 1, "").await.is_ok(), "a replay doesn't consume additional capacity");
        tx.commit().await.unwrap();
        db.batch_execute(&format!("UPDATE {s}.aip_files SET expires_at=clock_timestamp()-interval '1 second'")).await.unwrap();
        let tx = db.transaction().await.unwrap();
        assert!(file_budget(&tx, &s, "owner", "reports", "new", 1, "").await.is_ok());
        tx.commit().await.unwrap();
        db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
    }

    /// O-20: expired history of busy (service) principals piled up faster than the old 100-per-minute sweep removed it,
    /// and the dispatch ledger plus the outbox rows it covers were never removed at all.
    #[tokio::test]
    async fn collector_keeps_up_with_bulk_history_and_trims_the_outbox_ledger() {
        let s = format!("aip_job_gc_bulk_{}", std::process::id());
        let infra = aip_execution::infrastructure_schema(&s).unwrap();
        let mut db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        db.batch_execute(&format!(
            "DROP SCHEMA IF EXISTS {infra} CASCADE; CREATE SCHEMA {s}; CREATE SCHEMA {infra}; {}; {}; CREATE TABLE {s}.aip_effects(run_id uuid REFERENCES {s}.aip_jobs(id),result jsonb); \
             CREATE TABLE {s}.aip_outbox (id bigserial PRIMARY KEY, topic text NOT NULL, recipient_id bigint, source text NOT NULL, source_id bigint, created_at timestamptz NOT NULL DEFAULT now()); {}",
            aip_execution::ddl(&s).unwrap(),
            aip_execution::files::Store::new(&s).unwrap().ddl(),
            outbox_dispatch_ddl(&infra)
        ))
        .await
        .unwrap();
        let store = Store::new(&s).unwrap();
        for index in 0..250 {
            store
                .enqueue(
                    &*db,
                    NewRun {
                        owner: "service".into(),
                        actor: 1,
                        grant: json!({}),
                        operation: "count".into(),
                        contract: "c".into(),
                        deployment: "d".into(),
                        implementation: "i".into(),
                        input: json!({}),
                        key: format!("old-{index}"),
                        timeout_ms: 1000,
                        max_attempts: 1,
                        ttl_ms: 1000,
                        delay_ms: 0,
                        trace_id: None,
                    },
                )
                .await
                .unwrap();
        }
        // 250 outbox rows: 200 dispatched long ago, 20 dispatched recently, 30 still pending.
        db.batch_execute(&format!(
            "UPDATE {s}.aip_jobs SET state='SUCCEEDED',result_expires_at=clock_timestamp()-interval '31 days'; \
             INSERT INTO {s}.aip_effects SELECT id,NULL FROM {s}.aip_jobs; \
             INSERT INTO {s}.aip_outbox(topic,source,source_id,created_at) SELECT 't','x',i,clock_timestamp()-interval '40 days' FROM generate_series(1,250) i; \
             INSERT INTO {infra}.aip_outbox_dispatch(outbox_id,outbox_created_at,run_id,dispatched_at) \
               SELECT id,created_at,(SELECT id FROM {s}.aip_jobs LIMIT 1),CASE WHEN id<=200 THEN clock_timestamp()-interval '31 days' ELSE clock_timestamp()-interval '1 day' END FROM {s}.aip_outbox WHERE id<=220"
        ))
        .await
        .unwrap();
        collect_expired(
            &mut db,
            &s,
            &Sweep { messages: false, retention: Default::default(), handled_topics: &["t".to_owned()], events: false, workflows: false },
        )
        .await
        .unwrap();
        let count = |table: String| {
            let db = &db;
            async move { db.query_one(&format!("SELECT count(*) FROM {table}"), &[]).await.unwrap().get::<_, i64>(0) }
        };
        assert_eq!(count(format!("{s}.aip_jobs")).await, 0, "one sweep must clear more than 100 expired jobs");
        assert_eq!(count(format!("{s}.aip_effects")).await, 0);
        assert_eq!(count(format!("{infra}.aip_outbox_dispatch")).await, 20, "recent dispatch rows stay for replay protection");
        assert_eq!(count(format!("{s}.aip_outbox")).await, 50, "undelivered and recently delivered rows stay");
        db.batch_execute(&format!("DROP SCHEMA {s} CASCADE; DROP SCHEMA {infra} CASCADE")).await.unwrap();
    }
}

#[cfg(test)]
mod owner_identity_tests {
    use super::owner;
    use crate::auth::DurablePrincipal;

    fn grant(min_iat: i64) -> DurablePrincipal {
        DurablePrincipal { issuer: "https://issuer.example".into(), subject: "user-1".into(), actor_id: 42, issued_at: min_iat + 10, min_iat }
    }

    /// Revoking a principal raises `min_iat`; binding the same subject to the same actor again must give the person back
    /// their own files, jobs and events, so the owner cannot depend on the revocation floor.
    #[test]
    fn owner_survives_revoke_and_rebind() {
        assert_eq!(owner(&grant(0)), owner(&grant(1_790_000_000)));
    }

    #[test]
    fn owner_still_separates_subjects_actors_and_issuers() {
        let base = grant(0);
        for other in [
            DurablePrincipal { subject: "user-2".into(), ..grant(0) },
            DurablePrincipal { actor_id: 43, ..grant(0) },
            DurablePrincipal { issuer: "https://other.example".into(), ..grant(0) },
        ] {
            assert_ne!(owner(&base), owner(&other));
        }
    }

    /// Data written before this change was stored under the digest of a principal that had never been revoked.
    #[test]
    fn owner_of_a_never_revoked_principal_is_unchanged() {
        let legacy = spike_v1_fixture::digest(&serde_json::json!(["https://issuer.example", "user-1", 42, 0]));
        assert_eq!(owner(&grant(0)), legacy);
    }
}

#[cfg(test)]
mod retention_tests {
    use super::*;

    const TABLES: &str = "CREATE TABLE {s}.aip_effects(run_id uuid REFERENCES {s}.aip_jobs(id),result jsonb); \
        CREATE TABLE {s}.aip_outbox (id bigserial PRIMARY KEY, topic text NOT NULL, recipient_id bigint, source text NOT NULL, source_id bigint, created_at timestamptz NOT NULL DEFAULT now())";

    struct Fixture {
        db: spike_v2_read::OwnedConnection,
        s: String,
        infra: String,
    }

    impl Fixture {
        async fn new(name: &str) -> Self {
            let s = format!("aip_retention_{name}_{}", std::process::id());
            let infra = aip_execution::infrastructure_schema(&s).unwrap();
            let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
            db.batch_execute(&format!(
                "DROP SCHEMA IF EXISTS {s} CASCADE; DROP SCHEMA IF EXISTS {infra} CASCADE; CREATE SCHEMA {s}; CREATE SCHEMA {infra}; {}; {}; {}; {}; {}",
                aip_execution::ddl(&s).unwrap(),
                aip_execution::files::Store::new(&s).unwrap().ddl(),
                aip_execution::events::Store::new(&s).unwrap().ddl(),
                TABLES.replace("{s}", &s),
                outbox_dispatch_ddl(&infra)
            ))
            .await
            .unwrap();
            Self { db, s, infra }
        }

        async fn count(&self, table: &str) -> i64 {
            self.db
                .query_one(&format!("SELECT count(*) FROM {}", table.replace("{s}", &self.s).replace("{infra}", &self.infra)), &[])
                .await
                .unwrap()
                .get(0)
        }

        async fn sweep(&mut self, retention: crate::infrastructure::Retention, handled: &[&str], events: bool) {
            let handled: Vec<String> = handled.iter().map(|topic| (*topic).to_owned()).collect();
            let sweep = Sweep { messages: false, retention, handled_topics: &handled, events, workflows: false };
            collect_expired(&mut self.db, &self.s, &sweep).await.unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let (s, infra) = (self.s.clone(), self.infra.clone());
            let _ = std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
                runtime.block_on(async move {
                    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
                    let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {s} CASCADE; DROP SCHEMA IF EXISTS {infra} CASCADE")).await;
                });
            })
            .join();
        }
    }

    fn retention(dispatched: u32, unhandled: Option<u32>, events: Option<u32>) -> crate::infrastructure::Retention {
        crate::infrastructure::Retention { outbox_dispatched_days: dispatched, outbox_unhandled_days: unhandled, events_days: events }
    }

    /// Four kinds of outbox rows, each aged 10 days: dispatched and unhandled and young ones differ only in what the sweep may do.
    async fn seed_outbox(fixture: &Fixture) {
        fixture
            .db
            .batch_execute(&format!(
                "INSERT INTO {s}.aip_outbox(topic,source,source_id,created_at) VALUES \
                   ('handled','x',1,clock_timestamp()-interval '10 days'), \
                   ('handled','x',2,clock_timestamp()-interval '10 days'), \
                   ('orphan','x',3,clock_timestamp()-interval '10 days'), \
                   ('orphan','x',4,clock_timestamp()-interval '1 day')",
                s = fixture.s
            ))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn unhandled_outbox_rows_are_kept_by_default_and_removed_by_age_when_configured() {
        let mut fixture = Fixture::new("unhandled").await;
        seed_outbox(&fixture).await;
        fixture.sweep(retention(30, None, None), &["handled"], false).await;
        assert_eq!(fixture.count("{s}.aip_outbox").await, 4, "without outbox_unhandled_days nothing is removed");

        fixture.sweep(retention(30, Some(5), None), &["handled"], false).await;
        assert_eq!(fixture.count("{s}.aip_outbox WHERE topic='orphan'").await, 1, "the 10-day-old orphan row goes, the 1-day-old one stays");
        assert_eq!(fixture.count("{s}.aip_outbox WHERE topic='handled'").await, 2, "undispatched rows of a handled topic are still owed to a job");

        fixture.sweep(retention(30, Some(1), None), &[], false).await;
        assert_eq!(fixture.count("{s}.aip_outbox").await, 0, "with no handlers every topic is unhandled; handled rows older than a day go too");
    }

    #[tokio::test]
    async fn unhandled_sweep_walks_in_id_order_and_stops_at_the_first_young_row() {
        let mut fixture = Fixture::new("walk").await;
        fixture
            .db
            .batch_execute(&format!(
                "INSERT INTO {s}.aip_outbox(topic,source,source_id,created_at) SELECT 'orphan','x',i,clock_timestamp()-interval '10 days' FROM generate_series(1,2500) i; \
                 INSERT INTO {s}.aip_outbox(topic,source,source_id,created_at) SELECT 'orphan','x',i,clock_timestamp() FROM generate_series(1,40) i",
                s = fixture.s
            ))
            .await
            .unwrap();
        fixture.sweep(retention(30, Some(5), None), &[], false).await;
        assert_eq!(fixture.count("{s}.aip_outbox").await, 40, "all 2,500 old rows go in one sweep (3 batches), the 40 young rows stay");
    }

    #[tokio::test]
    async fn dispatched_outbox_retention_is_configurable_and_never_touches_pending_rows() {
        let mut fixture = Fixture::new("dispatched").await;
        seed_outbox(&fixture).await;
        // Row 1 was dispatched 10 days ago; row 2 is still pending.
        let run = Store::new(&fixture.s)
            .unwrap()
            .enqueue(
                &*fixture.db,
                NewRun {
                    owner: "service".into(),
                    actor: 1,
                    grant: json!({}),
                    operation: "count".into(),
                    contract: "c".into(),
                    deployment: "d".into(),
                    implementation: "i".into(),
                    input: json!({}),
                    key: "dispatched".into(),
                    timeout_ms: 1000,
                    max_attempts: 1,
                    ttl_ms: 86_400_000,
                    delay_ms: 0,
                    trace_id: None,
                },
            )
            .await
            .unwrap();
        fixture
            .db
            .execute(
                &format!(
                    "INSERT INTO {}.aip_outbox_dispatch(outbox_id,outbox_created_at,run_id,dispatched_at) \
                     SELECT id,created_at,$1::text::uuid,clock_timestamp()-interval '10 days' FROM {}.aip_outbox WHERE topic='handled' AND source_id=1",
                    fixture.infra, fixture.s
                ),
                &[&run.id],
            )
            .await
            .unwrap();
        fixture.sweep(retention(30, None, None), &["handled"], false).await;
        assert_eq!(fixture.count("{infra}.aip_outbox_dispatch").await, 1, "dispatched 10 days ago is inside the default 30");
        fixture.sweep(retention(7, None, None), &["handled"], false).await;
        assert_eq!(fixture.count("{infra}.aip_outbox_dispatch").await, 0, "past a 7-day setting the dispatch record goes");
        assert_eq!(fixture.count("{s}.aip_outbox WHERE topic='handled'").await, 1, "its outbox row goes with it; the pending row stays");
    }

    #[tokio::test]
    async fn events_are_expired_by_age_only_when_configured_and_only_on_the_slow_cadence() {
        let mut fixture = Fixture::new("events").await;
        let store = aip_execution::events::Store::new(&fixture.s).unwrap();
        for n in 1..=3 {
            store.publish(&mut fixture.db, "owner", "orders", &format!("k{n}"), json!({"n":n})).await.unwrap();
        }
        fixture
            .db
            .batch_execute(&format!("UPDATE {}.aip_events SET created_at=clock_timestamp()-interval '40 days' WHERE cursor<=2", fixture.s))
            .await
            .unwrap();

        fixture.sweep(retention(30, None, None), &[], true).await;
        assert_eq!(fixture.count("{s}.aip_events").await, 3, "events_days unset keeps everything");
        fixture.sweep(retention(30, None, Some(30)), &[], false).await;
        assert_eq!(fixture.count("{s}.aip_events").await, 3, "the events sweep only runs when this pass is its turn");
        fixture.sweep(retention(30, None, Some(30)), &[], true).await;
        assert_eq!(fixture.count("{s}.aip_events").await, 1);
        let expired = store.scan(&*fixture.db, "owner", "orders", "1", 10).await;
        assert!(matches!(expired, Err(aip_execution::events::Error::CursorExpired)), "an older cursor reads as expired, not as a gap: {expired:?}");
        assert_eq!(store.scan(&*fixture.db, "owner", "orders", "2", 10).await.unwrap().events.len(), 1);
    }
}

#[cfg(test)]
#[path = "durable/schedule_catchup_tests.rs"]
mod schedule_catchup_tests;
