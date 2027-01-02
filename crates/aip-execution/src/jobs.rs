use crate::durable_admission::{
    JOB_MAX_ATTEMPTS as MAX_ATTEMPTS, JOB_MAX_TIMEOUT_MS as MAX_TIMEOUT_MS, prepare_job, prepare_job_output, validate_claim,
};
use crate::durable_lifecycle::{JOB_STATES as STATES, RunReplay, redrive_budget, redrive_refusal, validate_job_lease, validate_job_status};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_postgres::GenericClient;
use uuid::Uuid;

pub(crate) const TABLE: &str = "aip_jobs";
const LEASE_MS: i64 = 30_000;

#[derive(Debug, PartialEq)]
pub enum Error {
    InvalidSchema,
    InvalidRun,
    PayloadTooLarge,
    IdempotencyConflict,
    /// The transaction's snapshot cannot support this operation. Roll back the
    /// whole caller-owned transaction before any retry; not a committed outcome.
    SnapshotConflict,
    /// The server chose this transaction as a deadlock victim. Roll back before retry.
    DeadlockConflict,
    Database(String),
}

impl Error {
    /// Terminal output refusals from the job store's finish operation.
    /// Database and lease failures must not be converted into a worker outcome.
    pub fn output_failure_code(&self) -> Option<&'static str> {
        match self {
            Self::PayloadTooLarge => Some("WIRE.OUTPUT_TOO_LARGE"),
            Self::InvalidRun => Some("WIRE.OUTPUT_INVALID"),
            _ => None,
        }
    }
}

impl From<tokio_postgres::Error> for Error {
    fn from(error: tokio_postgres::Error) -> Self {
        if error.code() == Some(&tokio_postgres::error::SqlState::T_R_SERIALIZATION_FAILURE) {
            return Self::SnapshotConflict;
        }
        if error.code() == Some(&tokio_postgres::error::SqlState::T_R_DEADLOCK_DETECTED) {
            return Self::DeadlockConflict;
        }
        Self::Database(format!("{error:?}"))
    }
}

#[derive(Clone, Debug)]
pub struct Store {
    schema: String,
}

impl Store {
    pub fn new(schema: impl Into<String>) -> Result<Self, Error> {
        let schema = schema.into();
        validate_schema(&schema)?;
        Ok(Self { schema })
    }

    fn table(&self) -> String {
        format!("{}.{}", self.schema, TABLE)
    }

    pub async fn enqueue(&self, client: &impl GenericClient, new: NewRun) -> Result<Run, Error> {
        self.enqueue_with_backoff(client, new, Default::default()).await
    }

    pub async fn enqueue_with_backoff(
        &self,
        client: &impl GenericClient,
        new: NewRun,
        policy: crate::job_backoff::BackoffPolicy,
    ) -> Result<Run, Error> {
        let input_digest = prepare_job(&new)?.digest;
        let total_ms = crate::durable_admission::run_budget_ms_with_backoff(new.timeout_ms, new.max_attempts, new.delay_ms, policy);
        let table = self.table();
        let id = Uuid::new_v4();
        let inserted = client
            .query_opt(
                &format!(
                    "INSERT INTO {table} (id,owner,actor_id,grant_data,operation,contract_digest,deployment_digest,implementation_digest,input,input_digest,idempotency_key,state,timeout_ms,max_attempts,result_ttl_ms,initial_delay_ms,next_run_at,run_deadline,trace_id) \
                     VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,'QUEUED',$12,$13,$14,$15,clock_timestamp()+($15::bigint*interval '1 millisecond'),clock_timestamp()+($16::bigint*interval '1 millisecond'),$17) \
                     ON CONFLICT (owner,operation,contract_digest,deployment_digest,idempotency_key) DO NOTHING RETURNING id"
                ),
                &[&id, &new.owner, &new.actor, &new.grant, &new.operation, &new.contract, &new.deployment, &new.implementation, &new.input, &input_digest, &new.key, &new.timeout_ms, &new.max_attempts, &new.ttl_ms, &new.delay_ms, &total_ms, &new.trace_id],
            )
            .await?;
        let replayed = inserted.is_none();
        let run_id = if let Some(row) = inserted {
            row.try_get::<_, Uuid>(0)?
        } else {
            let row = client
                .query_one(
                    &format!(
                        "SELECT id,input_digest,implementation_digest,actor_id,timeout_ms,max_attempts,result_ttl_ms,initial_delay_ms \
                         FROM {table} WHERE owner=$1 AND operation=$2 AND contract_digest=$3 AND deployment_digest=$4 AND idempotency_key=$5"
                    ),
                    &[&new.owner, &new.operation, &new.contract, &new.deployment, &new.key],
                )
                .await?;
            // max_attempts is server retry policy, not part of the request. An operator changing it must
            // not turn a provider's webhook redelivery into a conflict; the stored run keeps its own.
            let replay = RunReplay {
                input_digest: Some(row.try_get(1)?),
                implementation: Some(row.try_get(2)?),
                actor: Some(row.try_get(3)?),
                timeout_ms: Some(row.try_get(4)?),
                ttl_ms: Some(row.try_get(6)?),
                delay_ms: Some(row.try_get(7)?),
            };
            let same = replay.matches_job(&new, &input_digest);
            if !same {
                return Err(Error::IdempotencyConflict);
            }
            row.try_get(0)?
        };
        let mut run =
            self.status(client, &run_id.to_string(), &new.owner).await?.ok_or_else(|| Error::Database("inserted job disappeared".into()))?;
        run.replayed = replayed;
        Ok(run)
    }

    pub async fn claim(&self, client: &impl GenericClient, worker: &str) -> Result<Option<Lease>, Error> {
        self.claim_with_priorities(client, worker, &[]).await
    }

    /// Claims the next runnable job in a fixed, documented order.
    ///
    /// 1. Declared priority, highest first (`priorities` maps an operation to 0 low, 1 normal, 2 high; an operation that is
    ///    not listed is normal). Priority is strict between levels.
    /// 2. Within a level, fair share between owners: the owner with the fewest currently leased jobs goes first, so one
    ///    principal's backlog cannot hold every worker slot while another principal waits.
    /// 3. Within an owner, oldest first (`next_run_at, created_at, id`).
    ///
    /// The counts are read in the same statement, not locked. Two instances that claim at the same instant may both pick
    /// the same owner; fairness is a scheduling preference, never a correctness fence (the row lock and lease epoch are).
    pub async fn claim_with_priorities(
        &self,
        client: &impl GenericClient,
        worker: &str,
        priorities: &[(String, i32)],
    ) -> Result<Option<Lease>, Error> {
        Ok(self.claim_scoped(client, worker, priorities, &QueueScope::All).await?.lease)
    }

    /// `claim_with_priorities` restricted to one queue (JOB-12): the candidate, and the per-owner leased counts that order it, only
    /// see operations inside `scope`.
    pub async fn claim_scoped(
        &self,
        client: &impl GenericClient,
        worker: &str,
        priorities: &[(String, i32)],
        scope: &QueueScope,
    ) -> Result<Claimed, Error> {
        validate_claim(worker, priorities, scope)?;
        let operations: Vec<&str> = priorities.iter().map(|(operation, _)| operation.as_str()).collect();
        let levels: Vec<i32> = priorities.iter().map(|(_, level)| *level).collect();
        let (scope_operations, scope_mode) = scope.parts();
        let table = self.table();
        client
            .execute(
                &format!(
                    "WITH expired AS (SELECT id FROM {table} \
                       WHERE (state IN ('QUEUED','RUNNING') AND run_deadline<=clock_timestamp()) \
                          OR (state='RUNNING' AND (lease_until<=clock_timestamp() OR attempt_deadline<=clock_timestamp()) AND attempt>=max_attempts) \
                          OR (state='CANCEL_REQUESTED' AND (lease_until<=clock_timestamp() OR attempt_deadline<=clock_timestamp() OR run_deadline<=clock_timestamp())) \
                       ORDER BY run_deadline,id LIMIT 128 FOR UPDATE SKIP LOCKED) \
                     UPDATE {table} j SET state='FAILED',error=CASE WHEN j.state='CANCEL_REQUESTED' THEN 'WIRE.CANCELLATION_UNCONFIRMED' WHEN j.run_deadline<=clock_timestamp() THEN 'deadline_exceeded' ELSE 'attempts_exhausted' END,lease_owner=NULL,lease_until=NULL,result_expires_at=clock_timestamp()+(j.result_ttl_ms::text||' milliseconds')::interval \
                     FROM expired e WHERE j.id=e.id"
                ),
                &[],
            )
            .await?;
        let row = client
            .query_opt(
                &format!(
                    "WITH leased AS ( \
                       SELECT owner,count(*)::bigint AS n FROM {table} \
                       WHERE state IN ('RUNNING','CANCEL_REQUESTED') AND lease_until>clock_timestamp() AND attempt_deadline>clock_timestamp() \
                         AND lease_owner IS DISTINCT FROM '{}' AND {SCOPE} GROUP BY owner \
                     ), candidate AS ( \
                       SELECT j.id,(j.state='RUNNING') AS reclaimed FROM {table} j LEFT JOIN leased l ON l.owner=j.owner \
                       WHERE j.run_deadline>clock_timestamp() AND j.attempt<j.max_attempts AND {SCOPE_J} \
                         AND ((j.state='QUEUED' AND j.next_run_at<=clock_timestamp()) OR (j.state='RUNNING' AND (j.lease_until<=clock_timestamp() OR j.attempt_deadline<=clock_timestamp()))) \
                       ORDER BY COALESCE((SELECT p.level FROM unnest($3::text[],$4::int[]) AS p(operation,level) WHERE p.operation=j.operation LIMIT 1),1) DESC, \
                         COALESCE(l.n,0),j.next_run_at,j.created_at,j.id \
                       FOR UPDATE OF j SKIP LOCKED LIMIT 1 \
                     ) \
                     UPDATE {table} j SET state='RUNNING',attempt=j.attempt+1,lease_epoch=j.lease_epoch+1,lease_owner=$1, \
                       attempt_deadline=LEAST(j.run_deadline,clock_timestamp()+(j.timeout_ms*interval '1 millisecond')), \
                       lease_until=LEAST(j.run_deadline,clock_timestamp()+($2::bigint*interval '1 millisecond'),clock_timestamp()+(j.timeout_ms*interval '1 millisecond')) \
                     FROM candidate c WHERE j.id=c.id AND j.run_deadline>clock_timestamp() AND j.attempt<j.max_attempts \
                       AND ((j.state='QUEUED' AND j.next_run_at<=clock_timestamp()) OR (j.state='RUNNING' AND (j.lease_until<=clock_timestamp() OR j.attempt_deadline<=clock_timestamp()))) \
                     RETURNING j.id,j.lease_epoch,j.lease_owner,j.owner,j.actor_id,j.grant_data,j.operation,j.contract_digest,j.deployment_digest,j.implementation_digest,j.input,j.attempt,j.run_deadline::text,j.trace_id,c.reclaimed",
                    crate::workflow::LEASE_OWNER,
                    SCOPE = "($5::int=0 OR ($5::int=1 AND operation=ANY($6::text[])) OR ($5::int=2 AND operation<>ALL($6::text[])))",
                    SCOPE_J = "($5::int=0 OR ($5::int=1 AND j.operation=ANY($6::text[])) OR ($5::int=2 AND j.operation<>ALL($6::text[])))"
                ),
                &[&worker, &LEASE_MS, &operations, &levels, &scope_mode, &scope_operations],
            )
            .await?;
        if let Some(row) = row {
            return Ok(Claimed { lease: Some(Lease::from_row(row)?), contended: false });
        }
        // Nothing was claimed. Runnable work that is still visible means concurrent claimants hold it: contention, not an empty queue.
        let contended: bool = client
            .query_one(
                &format!(
                    "SELECT EXISTS (SELECT 1 FROM {table} j WHERE j.run_deadline>clock_timestamp() AND j.attempt<j.max_attempts \
                       AND ((j.state='QUEUED' AND j.next_run_at<=clock_timestamp()) OR (j.state='RUNNING' AND (j.lease_until<=clock_timestamp() OR j.attempt_deadline<=clock_timestamp()))) \
                       AND ($1::int=0 OR ($1::int=1 AND j.operation=ANY($2::text[])) OR ($1::int=2 AND j.operation<>ALL($2::text[]))))"
                ),
                &[&scope_mode, &scope_operations],
            )
            .await?
            .try_get(0)?;
        Ok(Claimed { lease: None, contended })
    }

    pub async fn heartbeat(&self, client: &impl GenericClient, lease: &Lease) -> Result<bool, Error> {
        let table = self.table();
        let changed = client
            .execute(
                &format!(
                    "UPDATE {table} SET lease_until=LEAST(run_deadline,attempt_deadline,clock_timestamp()+($5::bigint*interval '1 millisecond')) \
                     WHERE id=$1 AND lease_epoch=$2 AND lease_owner=$3 AND owner=$4 AND state='RUNNING' AND lease_until>clock_timestamp() AND attempt_deadline>clock_timestamp() AND run_deadline>clock_timestamp()"
                ),
                &[&lease.run_id, &lease.epoch, &lease.worker, &lease.owner, &LEASE_MS],
            )
            .await?;
        Ok(changed == 1)
    }

    pub async fn finish(&self, client: &impl GenericClient, lease: &Lease, output: Value) -> Result<bool, Error> {
        prepare_job_output(&output)?;
        let table = self.table();
        let changed = client
            .execute(
                &format!(
                    "UPDATE {table} SET state='SUCCEEDED',output=$5,error=NULL,lease_owner=NULL,lease_until=NULL, \
                     result_expires_at=clock_timestamp()+(result_ttl_ms::text||' milliseconds')::interval \
                     WHERE id=$1 AND lease_epoch=$2 AND lease_owner=$3 AND owner=$4 AND state='RUNNING' AND lease_until>clock_timestamp() AND attempt_deadline>clock_timestamp() AND run_deadline>clock_timestamp()"
                ),
                &[&lease.run_id, &lease.epoch, &lease.worker, &lease.owner, &output],
            )
            .await?;
        Ok(changed == 1)
    }

    /// Settle a completed invocation. A deterministic output refusal is
    /// terminal, not a database outage that should consume another attempt.
    pub async fn finish_or_fail_oversized(&self, client: &impl GenericClient, lease: &Lease, output: Value) -> Result<Option<&'static str>, Error> {
        match self.finish(client, lease, output).await {
            Ok(changed) => Ok(changed.then_some("SUCCEEDED")),
            Err(error) => match error.output_failure_code() {
                Some(code) => self.fail(client, lease, code).await.map(|changed| changed.then_some("FAILED")),
                None => Err(error),
            },
        }
    }

    pub async fn retry(&self, client: &impl GenericClient, lease: &Lease, error: &str) -> Result<bool, Error> {
        self.retry_after(client, lease, error, None).await
    }

    /// Like `retry`, with the wait before the next attempt chosen by the extension (`ctx.retryLater(reason, {afterMs})`).
    /// A requested wait replaces the default exponential backoff, is raised to one second and cut to one hour, and
    /// extends the run's deadline by what it adds over the default so that the retry is not born expired. The attempt
    /// limit still ends the run.
    pub async fn retry_after(&self, client: &impl GenericClient, lease: &Lease, error: &str, after_ms: Option<i64>) -> Result<bool, Error> {
        Ok(self.retry_after_state(client, lease, error, after_ms).await?.is_some())
    }

    /// The actual persisted state of an accepted retry decision, or None for a stale lease.
    /// A retry request on the last attempt is a terminal failure, not a queued retry.
    pub async fn retry_after_state(
        &self,
        client: &impl GenericClient,
        lease: &Lease,
        error: &str,
        after_ms: Option<i64>,
    ) -> Result<Option<&'static str>, Error> {
        let table = self.table();
        let default_wait = "LEAST(30000,1000*power(2,LEAST(attempt-1,15)))::bigint";
        let wait = format!("(CASE WHEN $6::bigint IS NULL THEN {default_wait} ELSE LEAST(3600000,GREATEST(1000,$6::bigint)) END)");
        let exhausted = "attempt>=max_attempts OR run_deadline<=clock_timestamp()";
        let row = client
            .query_opt(
                &format!(
                    "UPDATE {table} SET \
                       state=CASE WHEN {exhausted} THEN 'FAILED' ELSE 'QUEUED' END, \
                       next_run_at=CASE WHEN {exhausted} THEN next_run_at ELSE clock_timestamp()+({wait}*interval '1 millisecond') END, \
                       run_deadline=CASE WHEN {exhausted} OR $6::bigint IS NULL THEN run_deadline ELSE run_deadline+(GREATEST(0,{wait}-{default_wait})*interval '1 millisecond') END, \
                       error=$5,lease_owner=NULL,lease_until=NULL, \
                       result_expires_at=CASE WHEN {exhausted} THEN clock_timestamp()+(result_ttl_ms::text||' milliseconds')::interval ELSE NULL END \
                     WHERE id=$1 AND lease_epoch=$2 AND lease_owner=$3 AND owner=$4 AND state='RUNNING' AND lease_until>clock_timestamp() AND attempt_deadline>clock_timestamp() AND run_deadline>clock_timestamp() RETURNING state"
                ),
                &[&lease.run_id, &lease.epoch, &lease.worker, &lease.owner, &error, &after_ms],
            )
            .await?;
        match row {
            None => Ok(None),
            Some(row) => match row.try_get::<_, String>(0)?.as_str() {
                JOB_STATE_QUEUED => Ok(Some(JOB_STATE_QUEUED)),
                "FAILED" => Ok(Some("FAILED")),
                _ => Err(Error::Database("unexpected retry state".into())),
            },
        }
    }

    /// Opt-in configured retry timing. An admitted run's absolute deadline
    /// stays unchanged unless the existing explicit retryLater extension
    /// requests more than its configured non-jittered wait. If the current
    /// ordinary wait cannot fit, fail rather than queue a born-expired attempt.
    pub async fn retry_after_state_with_backoff(
        &self,
        client: &impl GenericClient,
        lease: &Lease,
        error: &str,
        after_ms: Option<i64>,
        policy: crate::job_backoff::BackoffPolicy,
    ) -> Result<Option<&'static str>, Error> {
        self.retry_after_state_with_hint(client, lease, error, after_ms, None, policy).await
    }

    /// `retry_after_state_with_backoff` with a provider's `Retry-After` (D-8b) as a floor: the wait is
    /// `GREATEST(hint, the policy's own wait)`, where the policy's own wait is the worst-case backoff or, with full jitter, the one
    /// draw taken in the same statement. An explicit `after_ms` (`retryLater`) wins and the hint is ignored.
    pub async fn retry_after_state_with_hint(
        &self,
        client: &impl GenericClient,
        lease: &Lease,
        error: &str,
        after_ms: Option<i64>,
        hint_ms: Option<i64>,
        policy: crate::job_backoff::BackoffPolicy,
    ) -> Result<Option<&'static str>, Error> {
        // Preserve the legacy default path when the provider has no positive wait
        // preference, or an explicit worker retryLater takes precedence. A
        // positive provider hint must use the same locked deadline-fit check
        // as a configured policy, even when it does not raise the ordinary wait.
        if policy == crate::job_backoff::BackoffPolicy::default() && (after_ms.is_some() || !hint_ms.is_some_and(|hint| hint > 0)) {
            return self.retry_after_state(client, lease, error, after_ms).await;
        }
        let timing = policy.retry_timing_with_hint(lease.attempt, after_ms, hint_ms)?;
        let table = self.table();
        // Lock the existing live attempt before taking the single clock/jitter
        // sample, so a blocked settlement cannot consume the chosen wait.
        // The update repeats the existing live fence before persisting.
        let exhausted = "(attempt>=max_attempts OR run_deadline<=choice.now_at OR choice.now_at+(choice.wait_ms*interval '1 millisecond')>=run_deadline+($9::bigint*interval '1 millisecond'))";
        let row = client.query_opt(
            &format!(
                "WITH locked AS MATERIALIZED (SELECT id AS locked_id FROM {table} WHERE id=$1 AND lease_epoch=$2 AND lease_owner=$3 AND owner=$4 AND attempt=$10 AND state='RUNNING' AND lease_until>clock_timestamp() AND attempt_deadline>clock_timestamp() AND run_deadline>clock_timestamp() FOR UPDATE), \
                 choice AS MATERIALIZED (SELECT locked_id, clock_timestamp() AS now_at, CASE WHEN $6::bigint IS NOT NULL THEN $6::bigint ELSE GREATEST(COALESCE($11::bigint,0), CASE WHEN $8::boolean THEN floor(random()*($7::bigint+1))::bigint ELSE $7::bigint END) END AS wait_ms FROM locked) \
                 UPDATE {table} SET state=CASE WHEN {exhausted} THEN 'FAILED' ELSE 'QUEUED' END, \
                   next_run_at=CASE WHEN {exhausted} THEN next_run_at ELSE choice.now_at+(choice.wait_ms*interval '1 millisecond') END, \
                   run_deadline=CASE WHEN {exhausted} THEN run_deadline ELSE run_deadline+($9::bigint*interval '1 millisecond') END, \
                   error=$5,lease_owner=NULL,lease_until=NULL, \
                   result_expires_at=CASE WHEN {exhausted} THEN clock_timestamp()+(result_ttl_ms::text||' milliseconds')::interval ELSE NULL END \
                 FROM choice WHERE id=choice.locked_id AND id=$1 AND lease_epoch=$2 AND lease_owner=$3 AND owner=$4 AND attempt=$10 AND state='RUNNING' AND lease_until>clock_timestamp() AND attempt_deadline>clock_timestamp() AND run_deadline>clock_timestamp() RETURNING state"
            ),
            &[&lease.run_id, &lease.epoch, &lease.worker, &lease.owner, &error, &timing.explicit_ms, &timing.cap_ms, &timing.full_jitter, &timing.explicit_extension_ms, &lease.attempt, &timing.hint_ms],
        ).await?;
        match row {
            None => Ok(None),
            Some(row) => match row.try_get::<_, String>(0)?.as_str() {
                JOB_STATE_QUEUED => Ok(Some(JOB_STATE_QUEUED)),
                "FAILED" => Ok(Some("FAILED")),
                _ => Err(Error::Database("unexpected retry state".into())),
            },
        }
    }

    pub async fn fail(&self, client: &impl GenericClient, lease: &Lease, code: &str) -> Result<bool, Error> {
        let table = self.table();
        let changed = client
            .execute(
                &format!(
                    "UPDATE {table} SET state='FAILED',error=$5,lease_owner=NULL,lease_until=NULL, \
                     result_expires_at=clock_timestamp()+(result_ttl_ms::text||' milliseconds')::interval \
                     WHERE id=$1 AND lease_epoch=$2 AND lease_owner=$3 AND owner=$4 AND state='RUNNING' AND lease_until>clock_timestamp() AND attempt_deadline>clock_timestamp() AND run_deadline>clock_timestamp()"
                ),
                &[&lease.run_id, &lease.epoch, &lease.worker, &lease.owner, &code],
            )
            .await?;
        Ok(changed == 1)
    }

    /// `fail` for a run whose extension ended with `ctx.reject`: the same state change, plus the business reason the caller may read.
    pub async fn fail_rejected(&self, client: &impl GenericClient, lease: &Lease, code: &str, rejection: &Rejection) -> Result<bool, Error> {
        let table = self.table();
        let changed = client
            .execute(
                &format!(
                    "UPDATE {table} SET state='FAILED',error=$5,reject_code=$6,reject_message=$7,lease_owner=NULL,lease_until=NULL, \
                     result_expires_at=clock_timestamp()+(result_ttl_ms::text||' milliseconds')::interval \
                     WHERE id=$1 AND lease_epoch=$2 AND lease_owner=$3 AND owner=$4 AND state='RUNNING' AND lease_until>clock_timestamp() AND attempt_deadline>clock_timestamp() AND run_deadline>clock_timestamp()"
                ),
                &[&lease.run_id, &lease.epoch, &lease.worker, &lease.owner, &code, &rejection.app_code, &rejection.message],
            )
            .await?;
        Ok(changed == 1)
    }

    pub async fn check_lease(&self, client: &impl GenericClient, lease: &Lease) -> Result<bool, Error> {
        let table = self.table();
        let row = client
            .query_one(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM {table} WHERE id=$1 AND lease_epoch=$2 AND lease_owner=$3 AND owner=$4 \
                     AND state='RUNNING' AND lease_until>clock_timestamp() AND run_deadline>clock_timestamp() \
                     AND attempt_deadline>clock_timestamp())"
                ),
                &[&lease.run_id, &lease.epoch, &lease.worker, &lease.owner],
            )
            .await?;
        Ok(row.try_get(0)?)
    }

    pub async fn acknowledge_cancel(&self, client: &impl GenericClient, lease: &Lease) -> Result<bool, Error> {
        let table = self.table();
        let changed = client
            .execute(
                &format!(
                    "UPDATE {table} SET state='CANCELLED',lease_owner=NULL,lease_until=NULL, \
                     result_expires_at=clock_timestamp()+(result_ttl_ms::text||' milliseconds')::interval \
                     WHERE id=$1 AND lease_epoch=$2 AND lease_owner=$3 AND owner=$4 AND state='CANCEL_REQUESTED' AND lease_until>clock_timestamp() AND attempt_deadline>clock_timestamp() AND run_deadline>clock_timestamp()"
                ),
                &[&lease.run_id, &lease.epoch, &lease.worker, &lease.owner],
            )
            .await?;
        Ok(changed == 1)
    }

    pub async fn reject_cancel(&self, client: &impl GenericClient, lease: &Lease, error: &str) -> Result<bool, Error> {
        let table = self.table();
        let changed = client
            .execute(
                &format!(
                    "UPDATE {table} SET state='FAILED',error=$5,lease_owner=NULL,lease_until=NULL, \
                     result_expires_at=clock_timestamp()+(result_ttl_ms::text||' milliseconds')::interval \
                     WHERE id=$1 AND lease_epoch=$2 AND lease_owner=$3 AND owner=$4 AND state='CANCEL_REQUESTED' \
                       AND lease_until>clock_timestamp() AND attempt_deadline>clock_timestamp() AND run_deadline>clock_timestamp()"
                ),
                &[&lease.run_id, &lease.epoch, &lease.worker, &lease.owner, &error],
            )
            .await?;
        Ok(changed == 1)
    }

    pub async fn cancel(&self, client: &impl GenericClient, id: &str, owner: &str) -> Result<Option<Run>, Error> {
        let id = parse_id(id)?;
        let table = self.table();
        let _row = client
            .query_opt(
                &format!(
                    "UPDATE {table} SET state=CASE WHEN state='QUEUED' THEN 'CANCELLED' WHEN state='RUNNING' THEN 'CANCEL_REQUESTED' ELSE state END, \
                       cancel_requested_at=CASE WHEN state IN ('QUEUED','RUNNING') THEN clock_timestamp() ELSE cancel_requested_at END, \
                       result_expires_at=CASE WHEN state='QUEUED' THEN clock_timestamp()+(result_ttl_ms::text||' milliseconds')::interval ELSE result_expires_at END \
                     WHERE id=$1 AND owner=$2"
                ),
                &[&id, &owner],
            )
            .await?;
        self.status(client, &id.to_string(), owner).await
    }

    pub async fn status(&self, client: &impl GenericClient, id: &str, owner: &str) -> Result<Option<Run>, Error> {
        let id = parse_id(id)?;
        let table = self.table();
        let row = client
            .query_opt(
                &format!(
                    "SELECT id,operation,state,attempt,CASE WHEN result_expires_at>clock_timestamp() THEN output ELSE NULL END,error,result_expires_at, \
                     CASE WHEN result_expires_at>clock_timestamp() THEN reject_code ELSE NULL END, \
                     CASE WHEN result_expires_at>clock_timestamp() THEN reject_message ELSE NULL END \
                     FROM {table} WHERE id=$1 AND owner=$2"
                ),
                &[&id, &owner],
            )
            .await?;
        row.map(Run::from_row).transpose()
    }

    pub async fn result(&self, client: &impl GenericClient, id: &str, owner: &str) -> Result<Option<JobResult>, Error> {
        let id = parse_id(id)?;
        let table = self.table();
        let row = client
            .query_opt(
                &format!(
                    "SELECT id,operation,output FROM {table} WHERE id=$1 AND owner=$2 AND state='SUCCEEDED' AND output IS NOT NULL AND result_expires_at>clock_timestamp()"
                ),
                &[&id, &owner],
            )
            .await?;
        row.map(JobResult::from_row).transpose()
    }

    pub async fn expire_payloads(&self, client: &impl GenericClient) -> Result<Vec<Uuid>, Error> {
        let table = self.table();
        let rows = client
            .query(
                &format!(
                    "WITH expired AS ( \
                       SELECT id FROM {table} \
                       WHERE state IN ('SUCCEEDED','FAILED','CANCELLED') AND result_expires_at<=clock_timestamp() \
                         AND (input<>'{{}}'::jsonb OR grant_data<>'{{}}'::jsonb OR output IS NOT NULL OR reject_message IS NOT NULL) \
                       ORDER BY result_expires_at,id LIMIT 1000 FOR UPDATE SKIP LOCKED \
                     ) \
                     UPDATE {table} j SET input='{{}}'::jsonb,grant_data='{{}}'::jsonb,output=NULL,reject_code=NULL,reject_message=NULL \
                     FROM expired e WHERE j.id=e.id RETURNING j.id"
                ),
                &[],
            )
            .await?;
        Ok(rows.into_iter().map(|row| row.try_get(0)).collect::<Result<Vec<_>, _>>()?)
    }

    /// Operator view across every owner, newest first. It never returns input, output or grant
    /// payloads, so listing jobs does not expose business data to whoever runs the CLI.
    pub async fn list(
        &self,
        client: &impl GenericClient,
        state: Option<&str>,
        operation: Option<&str>,
        limit: i64,
    ) -> Result<Vec<RunSummary>, Error> {
        if !(1..=500).contains(&limit) || state.is_some_and(|state| !STATES.contains(&state)) {
            return Err(Error::InvalidRun);
        }
        let table = self.table();
        let rows = client
            .query(
                &format!(
                    "SELECT id,owner,operation,idempotency_key,state,attempt,max_attempts,error,created_at::text,result_expires_at::text, \
                       state='FAILED' AND implementation_digest<>$4 AND COALESCE(result_expires_at>clock_timestamp(),false) AND jsonb_typeof(grant_data)='object' AND grant_data<>'{{}}'::jsonb \
                       AND timeout_ms BETWEEN 1 AND {MAX_TIMEOUT_MS} AND max_attempts BETWEEN 1 AND {MAX_ATTEMPTS} \
                     FROM {table} WHERE ($1::text IS NULL OR state=$1) AND ($2::text IS NULL OR operation=$2) \
                     ORDER BY created_at DESC,id LIMIT $3"
                ),
                &[&state, &operation, &limit, &crate::workflow::IMPLEMENTATION],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                let summary = RunSummary {
                    id: row.try_get::<_, Uuid>(0)?.to_string(),
                    owner: row.try_get(1)?,
                    operation: row.try_get(2)?,
                    key: row.try_get(3)?,
                    state: row.try_get(4)?,
                    attempt: row.try_get(5)?,
                    max_attempts: row.try_get(6)?,
                    error: row.try_get(7)?,
                    created_at: row.try_get(8)?,
                    result_expires_at: row.try_get(9)?,
                    redrivable: row.try_get(10)?,
                };
                // Keep invalid retry policy visible to operators, with redrivable=false.
                if !STATES.contains(&summary.state.as_str()) || summary.attempt < 0 {
                    return Err(Error::Database("invalid persisted job summary".into()));
                }
                Ok(summary)
            })
            .collect()
    }

    /// Whether the run's effect journal holds an unresolved outcome (`PENDING`, `UNKNOWN`, or a terminal row without a usable
    /// receipt). A schema without the journal table has none.
    async fn has_unresolved_effect(&self, client: &impl GenericClient, id: &Uuid) -> Result<bool, Error> {
        let effects = format!("{}.aip_effects", self.schema);
        if client.query_one("SELECT to_regclass($1) IS NOT NULL", &[&effects]).await?.try_get::<_, bool>(0)? {
            let pending: i64 = client
                .query_one(
                    &format!(
                        "SELECT count(*) FROM {effects} e JOIN {} j ON j.id=e.run_id WHERE e.run_id=$1 AND {}",
                        self.table(),
                        crate::durable_lifecycle::PG_UNSETTLED_EFFECT
                    ),
                    &[id],
                )
                .await?
                .try_get(0)?;
            return Ok(pending > 0);
        }
        Ok(false)
    }

    /// Puts a FAILED run back in the queue as the same run, the way an operator redrives a dead
    /// letter. The run keeps its id, key, owner and effect journal, so recorded effects replay instead
    /// of repeating; `lease_epoch` keeps growing so a stale worker of an earlier attempt stays fenced.
    /// Only runs whose payload is still retained and that belong to the given deployment qualify,
    /// because a run accepted under another deployment would only fail `WIRE.IMPLEMENTATION_CHANGED`.
    pub async fn redrive(&self, client: &impl GenericClient, id: &str, deployment: &str) -> Result<Redrive, Error> {
        self.redrive_with_backoff(client, id, deployment, Default::default()).await
    }

    pub async fn redrive_with_backoff(
        &self,
        client: &impl GenericClient,
        id: &str,
        deployment: &str,
        policy: crate::job_backoff::BackoffPolicy,
    ) -> Result<Redrive, Error> {
        let id = parse_id(id)?;
        let table = self.table();
        let Some(row) = client
            .query_opt(
                &format!(
                    "SELECT state,deployment_digest,COALESCE(result_expires_at>clock_timestamp(),false) AND jsonb_typeof(grant_data)='object' AND grant_data<>'{{}}'::jsonb, \
                       timeout_ms,max_attempts,lease_epoch,result_expires_at::text,implementation_digest \
                     FROM {table} WHERE id=$1 FOR UPDATE"
                ),
                &[&id],
            )
            .await?
        else {
            return Ok(Redrive::NotFound);
        };
        let state: String = row.try_get(0)?;
        let stored_deployment: String = row.try_get(1)?;
        let implementation: String = row.try_get(7)?;
        if let Some(refusal) = redrive_refusal(&state, &implementation, row.try_get(2)?, &stored_deployment, deployment)? {
            return Ok(refusal);
        }
        // Defence in depth: the operator command checks the journal first, but any other caller of this store must not redrive a run
        // whose provider outcome is unknown. The run row is locked above, so no worker can add an uncertain effect in between.
        if self.has_unresolved_effect(client, &id).await? {
            return Ok(Redrive::UnresolvedEffect);
        }
        let timeout = row.try_get(3)?;
        let attempts = row.try_get(4)?;
        redrive_budget(timeout, attempts)?; // existing persisted-policy validation
        let budget = crate::durable_admission::run_budget_ms_with_backoff(timeout, attempts, 0, policy);
        let epoch: i64 = row.try_get(5)?;
        let expiry: String = row.try_get(6)?;
        // A GenericClient may be a plain Client, so the SELECT lock alone
        // does not protect the next statement. Fence the observed failure.
        let changed = client
            .execute(
                &format!(
                    "UPDATE {table} SET state='QUEUED',attempt=0,error=NULL,reject_code=NULL,reject_message=NULL,output=NULL,lease_owner=NULL,lease_until=NULL,attempt_deadline=NULL, \
                       cancel_requested_at=NULL,result_expires_at=NULL,next_run_at=clock_timestamp(), \
                       run_deadline=clock_timestamp()+($2::bigint*interval '1 millisecond') \
                     WHERE id=$1 AND state='FAILED' AND implementation_digest<>'workflow' AND deployment_digest=$3 AND lease_epoch=$4 \
                       AND result_expires_at=$5::text::timestamptz AND result_expires_at>clock_timestamp() AND jsonb_typeof(grant_data)='object' AND grant_data<>'{{}}'::jsonb"
                ),
                &[&id, &budget, &deployment, &epoch, &expiry],
            )
            .await?;
        if changed == 1 {
            return Ok(Redrive::Queued);
        }
        // Report the latest rejection without claiming a successful update.
        let current = client
            .query_opt(
                &format!(
                    "SELECT state,deployment_digest,COALESCE(result_expires_at>clock_timestamp(),false) AND jsonb_typeof(grant_data)='object' AND grant_data<>'{{}}'::jsonb, implementation_digest \
                     FROM {table} WHERE id=$1"
                ),
                &[&id],
            )
            .await?;
        let Some(row) = current else { return Ok(Redrive::NotFound) };
        let state: String = row.try_get(0)?;
        let stored_deployment: String = row.try_get(1)?;
        let implementation: String = row.try_get(3)?;
        if let Some(refusal) = redrive_refusal(&state, &implementation, row.try_get(2)?, &stored_deployment, deployment)? {
            return Ok(refusal);
        }
        Err(Error::Database("job failure changed during redrive".into()))
    }
}

/// Stored state for a newly queued durable job.
pub const JOB_STATE_QUEUED: &str = "QUEUED";

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct RunSummary {
    pub id: String,
    pub owner: String,
    pub operation: String,
    pub key: String,
    pub state: String,
    pub attempt: i32,
    pub max_attempts: i32,
    pub error: Option<String>,
    pub created_at: String,
    pub result_expires_at: Option<String>,
    /// FAILED worker run still holding its input and grant, eligible for `redrive` on the same deployment.
    pub redrivable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Redrive {
    Queued,
    NotFound,
    NotFailed,
    Expired,
    DeploymentChanged,
    /// The run's effect journal has an outcome nobody knows; redriving would hit the same provider call again.
    UnresolvedEffect,
}

#[derive(Clone, Debug)]
pub struct NewRun {
    pub owner: String,
    pub actor: i64,
    pub grant: Value,
    pub operation: String,
    pub contract: String,
    pub deployment: String,
    pub implementation: String,
    pub input: Value,
    pub key: String,
    pub timeout_ms: i64,
    pub max_attempts: i32,
    pub ttl_ms: i64,
    pub delay_ms: i64,
    pub trace_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Run {
    pub id: String,
    pub operation: String,
    pub state: String,
    pub attempt: i32,
    pub output: Option<Value>,
    pub error: Option<String>,
    /// The business reason an extension gave with `ctx.reject(code, message)`: present only on a run that failed with
    /// `WIRE.EXTENSION_REJECTED`, and only while the result window is open. Never a stack, a path or worker text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection: Option<Rejection>,
    /// True only on the value an `enqueue` returns when its idempotency key already had a run (a redelivery or retry), false on the
    /// call that created it. Never stored and never on the wire; it lets a trigger tell a first delivery from a repeat in its counters.
    #[serde(skip)]
    pub replayed: bool,
}

/// The caller-visible half of a business rejection of a job. Both parts passed the worker layer's limits before they were stored
/// (`valid_app_code`: at most 48 bytes of `[A-Z][A-Z0-9_]*`; `valid_reject_message`: 1 to 200 characters, no control characters).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Rejection {
    #[serde(rename = "appCode")]
    pub app_code: String,
    pub message: String,
}

/// Stored columns are bounded again so that a damaged or hand-edited row cannot put an unbounded text in a status response.
pub const MAX_REJECT_CODE_BYTES: usize = 48;
pub const MAX_REJECT_MESSAGE_CHARS: usize = 200;

impl Rejection {
    /// `None` for anything outside the contract: the run then reports its platform code only.
    pub fn checked(app_code: Option<String>, message: Option<String>) -> Option<Self> {
        let (code, message) = (app_code?, message?);
        let mut chars = code.chars();
        let code_ok = code.len() <= MAX_REJECT_CODE_BYTES
            && chars.next().is_some_and(|first| first.is_ascii_uppercase())
            && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        let message_ok = !message.trim().is_empty() && message.chars().count() <= MAX_REJECT_MESSAGE_CHARS && !message.chars().any(char::is_control);
        (code_ok && message_ok).then_some(Self { app_code: code, message })
    }
}

impl Run {
    fn from_row(row: tokio_postgres::Row) -> Result<Self, Error> {
        let id: Uuid = row.try_get(0)?;
        let output: Option<Value> = row.try_get(4)?;
        let error: Option<String> = row.try_get(5)?;
        let rejection = if error.as_deref() == Some("WIRE.EXTENSION_REJECTED") {
            Rejection::checked(row.try_get::<_, Option<String>>(7)?, row.try_get::<_, Option<String>>(8)?)
        } else {
            None
        };
        let state: String = row.try_get(2)?;
        let attempt: i32 = row.try_get(3)?;
        validate_job_status(&state, attempt)?;
        Ok(Self { id: id.to_string(), operation: row.try_get(1)?, state, attempt, output, error, rejection, replayed: false })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct JobResult {
    pub id: String,
    pub operation: String,
    pub output: Value,
}

impl JobResult {
    /// The common successful result response, after the adapter has obtained a valid result.
    #[doc(hidden)]
    pub fn wire_success(&self) -> Value {
        serde_json::json!({"ok":true,"id":self.id,"operation":self.operation,"output":self.output})
    }

    fn from_row(row: tokio_postgres::Row) -> Result<Self, Error> {
        let id: Uuid = row.try_get(0)?;
        Ok(Self { id: id.to_string(), operation: row.try_get(1)?, output: row.try_get(2)? })
    }
}

/// Which operations a claim may take (JOB-12). A named queue is the set of job operations that declare it; the default queue is
/// every other operation. The scope is applied to the candidate and to the fairness counts alike, so priority and owner fairness
/// hold inside one queue instead of across all of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum QueueScope {
    /// Every operation: a worker that is not restricted to queues.
    #[default]
    All,
    /// Exactly these operations (a named queue).
    Only(Vec<String>),
    /// All but these operations (the default queue: everything that declares no queue).
    Except(Vec<String>),
}

impl QueueScope {
    /// The operation list and mode (0 all, 1 only, 2 except) a claim statement binds.
    pub fn parts(&self) -> (Vec<&str>, i32) {
        match self {
            Self::All => (Vec::new(), 0),
            Self::Only(operations) => (operations.iter().map(String::as_str).collect(), 1),
            Self::Except(operations) if operations.is_empty() => (Vec::new(), 0),
            Self::Except(operations) => (operations.iter().map(String::as_str).collect(), 2),
        }
    }

    pub fn contains(&self, operation: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(operations) => operations.iter().any(|o| o == operation),
            Self::Except(operations) => !operations.iter().any(|o| o == operation),
        }
    }
}

/// The outcome of one claim round. `contended` is true when runnable work existed but every candidate was taken by a concurrent
/// claimant before this round could lock it: the signal that instances compete for the same queue head.
#[derive(Clone, Debug, PartialEq)]
pub struct Claimed {
    pub lease: Option<Lease>,
    pub contended: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lease {
    pub run_id: Uuid,
    pub epoch: i64,
    pub worker: String,
    pub owner: String,
    pub actor: i64,
    pub grant: Value,
    pub operation: String,
    pub contract: String,
    pub deployment: String,
    pub implementation: String,
    pub input: Value,
    pub attempt: i32,
    pub run_deadline: String,
    pub trace_id: Option<String>,
    /// The claim took over a run whose earlier lease had expired (a worker or instance that stopped heartbeating), as opposed to a
    /// queued run. A retry after a reported failure is queued again and is not a reclaim.
    pub reclaimed: bool,
}

impl Lease {
    fn from_row(row: tokio_postgres::Row) -> Result<Self, Error> {
        let lease = Self {
            run_id: row.try_get(0)?,
            epoch: row.try_get(1)?,
            worker: row.try_get(2)?,
            owner: row.try_get(3)?,
            actor: row.try_get(4)?,
            grant: row.try_get(5)?,
            operation: row.try_get(6)?,
            contract: row.try_get(7)?,
            deployment: row.try_get(8)?,
            implementation: row.try_get(9)?,
            input: row.try_get(10)?,
            attempt: row.try_get(11)?,
            run_deadline: row.try_get(12)?,
            trace_id: row.try_get(13)?,
            reclaimed: row.try_get(14)?,
        };
        validate_job_lease(&lease)?;
        Ok(lease)
    }
}

pub fn ddl(schema: &str) -> Result<String, Error> {
    validate_schema(schema)?;
    Ok(format!(
        "CREATE TABLE {schema}.{TABLE} (\
           id uuid PRIMARY KEY, owner text NOT NULL, actor_id bigint NOT NULL CHECK(actor_id>0), grant_data jsonb NOT NULL, \
           operation text NOT NULL, contract_digest text NOT NULL, deployment_digest text NOT NULL, implementation_digest text NOT NULL, \
           input jsonb NOT NULL, input_digest text NOT NULL, idempotency_key text NOT NULL, \
           state text NOT NULL CHECK(state IN ('QUEUED','RUNNING','CANCEL_REQUESTED','SUCCEEDED','FAILED','CANCELLED')), \
           attempt integer NOT NULL DEFAULT 0 CHECK(attempt>=0), max_attempts integer NOT NULL CHECK(max_attempts>0), \
           lease_epoch bigint NOT NULL DEFAULT 0 CHECK(lease_epoch>=0), lease_owner text, lease_until timestamptz, attempt_deadline timestamptz, \
           timeout_ms bigint NOT NULL CHECK(timeout_ms>0), run_deadline timestamptz NOT NULL, next_run_at timestamptz NOT NULL DEFAULT clock_timestamp(), \
           cancel_requested_at timestamptz, output jsonb, error text, result_ttl_ms bigint NOT NULL CHECK(result_ttl_ms>0), \
           initial_delay_ms bigint NOT NULL CHECK(initial_delay_ms>=0), created_at timestamptz NOT NULL DEFAULT clock_timestamp(), result_expires_at timestamptz, \
           trace_id text, reject_code text, reject_message text, \
           UNIQUE(owner,operation,contract_digest,deployment_digest,idempotency_key))"
    ))
}

fn validate_schema(schema: &str) -> Result<(), Error> {
    if !crate::storage_identity::valid_managed_schema(schema) {
        return Err(Error::InvalidSchema);
    }
    Ok(())
}

fn parse_id(id: &str) -> Result<Uuid, Error> {
    Uuid::parse_str(id).map_err(|_| Error::InvalidRun)
}

#[cfg(test)]
mod state_tests {
    use super::{Error, JOB_STATE_QUEUED, STATES};

    #[test]
    fn deterministic_output_failures_do_not_classify_database_errors_as_terminal() {
        assert_eq!(Error::InvalidRun.output_failure_code(), Some("WIRE.OUTPUT_INVALID"));
        assert_eq!(Error::PayloadTooLarge.output_failure_code(), Some("WIRE.OUTPUT_TOO_LARGE"));
        assert_eq!(Error::Database("unavailable".into()).output_failure_code(), None);
        assert_eq!(Error::InvalidSchema.output_failure_code(), None);
        assert_eq!(Error::IdempotencyConflict.output_failure_code(), None);
    }

    /// The compiled state values are the public wire contract of `JobRun.state`; the generated Python and TypeScript types
    /// (`spikes/spike-v5-sdk/tests/operations.rs`) are checked against this same list.
    #[test]
    fn stored_job_states_are_the_fixed_wire_values() {
        assert_eq!(STATES, ["QUEUED", "RUNNING", "CANCEL_REQUESTED", "SUCCEEDED", "FAILED", "CANCELLED"]);
        assert_eq!(JOB_STATE_QUEUED, "QUEUED");
    }
}

#[cfg(test)]
mod wire_projection_tests {
    use super::JobResult;
    use serde_json::{Value, json};

    fn previous_projection(result: &JobResult) -> Value {
        json!({"ok":true,"id":result.id,"operation":result.operation,"output":result.output})
    }

    #[test]
    fn successful_job_result_preserves_previous_adapter_wire_bytes() {
        for output in [json!(null), json!({}), json!({"label":"café","values":[1,null,{"n":"2.50"}]})] {
            let result = JobResult { id: "12345678-9abc-def0-1234-56789abcdef0".into(), operation: "measure".into(), output };
            let actual = result.wire_success();
            assert_eq!(serde_json::to_vec(&actual).unwrap(), serde_json::to_vec(&previous_projection(&result)).unwrap());
            assert_eq!(actual["output"], result.output);
            assert_eq!(actual["id"], result.id);
            assert_eq!(actual["operation"], result.operation);
        }
    }
}
