//! MySQL 8.4 durable job store (WBS 7.2.1.3): the PostgreSQL `aip_execution::jobs::Store` state machine over InnoDB.
//!
//! Same contract, same types: idempotent enqueue (a repeated key converges on one run and a different request under the key is a
//! conflict), claim with a lease and a fencing epoch, heartbeat, finish, bounded retry with backoff, cancel, payload expiry,
//! operator list and redrive. What changes is how InnoDB gets there:
//!
//! * `FOR UPDATE SKIP LOCKED` picks the candidate, then the same transaction updates and re-reads it (`RETURNING` does not exist).
//! * Every deadline is computed from the database clock (`UTC_TIMESTAMP(6)`), never the caller's, like `clock_timestamp()`.
//! * The unique key `(owner, operation, contract, deployment, idempotency key)` is too wide for an InnoDB index, so a SHA-256 of
//!   the tuple is stored and unique instead; a duplicate insert (error 1062) means "this key already has a run".
//! * A lease epoch only grows. A worker whose lease expired and was taken over finds its epoch stale and every later
//!   heartbeat, finish, retry or fail of its attempt matches no row.
use aip_execution::{Claimed, Error, JobResult, Lease, NewRun, QueueScope, Redrive, Rejection, Run, RunSummary};
use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Row, TxOpts, Value as MyValue};
use serde_json::Value;
use sha2::{Digest, Sha256};

const LEASE_MS: i64 = 30_000;
const MAX_PAYLOAD_BYTES: usize = 1 << 20;
const MAX_TIMEOUT_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_ATTEMPTS: i32 = 10;
const STATES: [&str; 6] = ["QUEUED", "RUNNING", "CANCEL_REQUESTED", "SUCCEEDED", "FAILED", "CANCELLED"];
const ISO: &str = "'%Y-%m-%dT%H:%i:%s.%fZ'";

fn db(error: mysql_async::Error) -> Error {
    Error::Database(match &error {
        mysql_async::Error::Server(server) => format!("mysql errno {}", server.code),
        _ => "mysql connection error".to_string(),
    })
}

fn text(value: Option<&MyValue>) -> Option<String> {
    match value? {
        MyValue::Bytes(bytes) => String::from_utf8(bytes.clone()).ok(),
        MyValue::Int(n) => Some(n.to_string()),
        MyValue::UInt(n) => Some(n.to_string()),
        _ => None,
    }
}

// Unlike nullable SQL text, an unreadable or missing column is not absence.
fn optional_text(value: Option<&MyValue>, field: &str) -> Result<Option<String>, Error> {
    match value {
        Some(MyValue::NULL) => Ok(None),
        Some(MyValue::Bytes(bytes)) => String::from_utf8(bytes.clone()).map(Some).map_err(|_| Error::Database(format!("job row: invalid {field}"))),
        _ => Err(Error::Database(format!("job row: invalid {field}"))),
    }
}

fn int(value: Option<&MyValue>) -> Option<i64> {
    match value? {
        MyValue::Int(n) => Some(*n),
        MyValue::UInt(n) => i64::try_from(*n).ok(),
        MyValue::Bytes(bytes) => std::str::from_utf8(bytes).ok()?.parse().ok(),
        _ => None,
    }
}

fn json(value: Option<&MyValue>, field: &str) -> Result<Value, Error> {
    let bad = || Error::Database(format!("job row: invalid {field}"));
    match value {
        Some(MyValue::Bytes(bytes)) => serde_json::from_slice(bytes).map_err(|_| bad()),
        _ => Err(bad()),
    }
}

fn optional_json(value: Option<&MyValue>, field: &str) -> Result<Option<Value>, Error> {
    match value {
        Some(MyValue::NULL) => Ok(None),
        _ => json(value, field).map(Some),
    }
}

fn attempt(value: Option<&MyValue>) -> Result<i32, Error> {
    int(value).and_then(|n| i32::try_from(n).ok()).filter(|n| *n >= 0).ok_or_else(|| Error::Database("job row: invalid attempt".into()))
}

fn hex_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The existing persisted key identity, also used by service quota and recovery lookups.
/// Do not change this encoding without migrating stored keys.
pub fn job_key_digest(owner: &str, operation: &str, contract: &str, deployment: &str, key: &str) -> String {
    hex_digest(format!("{owner}\n{operation}\n{contract}\n{deployment}\n{key}").as_bytes())
}

fn run_budget_ms(timeout_ms: i64, max_attempts: i32, initial_delay_ms: i64) -> i64 {
    let retry_budget = (1..max_attempts).map(|attempt| (1000_i64.saturating_mul(1_i64 << (attempt - 1).min(15))).min(30_000)).sum::<i64>();
    initial_delay_ms.saturating_add(timeout_ms.saturating_mul(i64::from(max_attempts))).saturating_add(retry_budget)
}

fn parse_id(id: &str) -> Result<String, Error> {
    uuid::Uuid::parse_str(id).map(|id| id.to_string()).map_err(|_| Error::InvalidRun)
}

/// `now + n milliseconds` on the database clock.
fn after(ms: &str) -> String {
    format!("DATE_ADD(UTC_TIMESTAMP(6), INTERVAL ({ms}) * 1000 MICROSECOND)")
}

#[derive(Clone, Debug)]
pub struct MysqlJobStore {
    schema: String,
    mariadb: bool,
}

impl MysqlJobStore {
    pub fn new(schema: impl Into<String>) -> Result<Self, Error> {
        let schema = schema.into();
        let bytes = schema.as_bytes();
        if bytes.len() > 63
            || !bytes.starts_with(b"aip_")
            || !bytes.get(4).is_some_and(u8::is_ascii_lowercase)
            || !bytes[5..].iter().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_')
        {
            return Err(Error::InvalidSchema);
        }
        Ok(Self { schema, mariadb: false })
    }

    /// The same store on MariaDB 11.4: no `CAST(.. AS JSON)` (its JSON is `LONGTEXT` with a validity check, so the text is bound
    /// as it is) and no `FOR UPDATE OF <table>`. Everything else the store relies on (`SKIP LOCKED`, `JSON_LENGTH`, microsecond
    /// `UTC_TIMESTAMP`) exists there, which the live tests show.
    #[must_use]
    pub fn for_mariadb(mut self) -> Self {
        self.mariadb = true;
        self
    }

    pub(crate) fn is_mariadb(&self) -> bool {
        self.mariadb
    }

    /// A bound JSON document.
    fn json_param(&self) -> &'static str {
        if self.mariadb { "?" } else { "CAST(? AS JSON)" }
    }

    fn table(&self) -> String {
        format!("`{}`.`aip_jobs`", self.schema)
    }

    pub async fn enqueue<Q: Queryable>(&self, conn: &mut Q, new: NewRun) -> Result<Run, Error> {
        if new.owner.is_empty()
            || new.actor <= 0
            || new.operation.is_empty()
            || new.contract.is_empty()
            || new.deployment.is_empty()
            || new.implementation.is_empty()
            || new.key.is_empty()
            || new.key.len() > 256
            || new.timeout_ms <= 0
            || new.timeout_ms > MAX_TIMEOUT_MS
            || new.max_attempts <= 0
            || new.max_attempts > MAX_ATTEMPTS
            || new.ttl_ms <= 0
            || new.delay_ms < 0
            || new.delay_ms > MAX_TIMEOUT_MS
        {
            return Err(Error::InvalidRun);
        }
        let input_text = serde_json::to_string(&new.input).map_err(|error| Error::Database(error.to_string()))?;
        if input_text.len() > MAX_PAYLOAD_BYTES {
            return Err(Error::PayloadTooLarge);
        }
        let input_digest = hex_digest(input_text.as_bytes());
        let total_ms = run_budget_ms(new.timeout_ms, new.max_attempts, new.delay_ms);
        let key_digest = job_key_digest(&new.owner, &new.operation, &new.contract, &new.deployment, &new.key);
        let table = self.table();
        let id = uuid::Uuid::new_v4().to_string();
        let insert = format!(
            "INSERT INTO {table} (id, owner, actor_id, grant_data, operation, contract_digest, deployment_digest, implementation_digest, input, input_digest, \
               idempotency_key, key_digest, state, timeout_ms, max_attempts, result_ttl_ms, initial_delay_ms, run_deadline, next_run_at, created_at, trace_id) \
             VALUES (?, ?, ?, {json}, ?, ?, ?, ?, {json}, ?, ?, ?, 'QUEUED', ?, ?, ?, ?, {}, {}, UTC_TIMESTAMP(6), ?)",
            after("?"),
            after("?"),
            json = self.json_param()
        );
        let params: Vec<MyValue> = vec![
            id.clone().into(),
            new.owner.clone().into(),
            new.actor.into(),
            new.grant.to_string().into(),
            new.operation.clone().into(),
            new.contract.clone().into(),
            new.deployment.clone().into(),
            new.implementation.clone().into(),
            input_text.into(),
            input_digest.clone().into(),
            new.key.clone().into(),
            key_digest.clone().into(),
            new.timeout_ms.into(),
            new.max_attempts.into(),
            new.ttl_ms.into(),
            new.delay_ms.into(),
            total_ms.into(),
            new.delay_ms.into(),
            new.trace_id.clone().map_or(MyValue::NULL, Into::into),
        ];
        let mut replayed = false;
        let run_id = match conn.exec_drop(insert, params).await {
            Ok(()) => id,
            // The key already has a run: converge on it if the request is the same one.
            Err(mysql_async::Error::Server(server)) if server.code == 1062 => {
                replayed = true;
                let row: Option<Row> = conn
                    .exec_first(
                        format!("SELECT id, input_digest, implementation_digest, actor_id, timeout_ms, max_attempts, result_ttl_ms, initial_delay_ms, owner, operation, contract_digest, deployment_digest, idempotency_key FROM {table} WHERE key_digest = ?"),
                        (key_digest,),
                    )
                    .await
                    .map_err(db)?;
                let row = row.ok_or_else(|| Error::Database("duplicate job key without a run".into()))?;
                // max_attempts is server retry policy, not part of the request: an operator changing it must not turn a provider's
                // redelivery into a conflict, so the stored run keeps its own.
                let same = text(row.as_ref(1)).as_deref() == Some(input_digest.as_str())
                    && text(row.as_ref(2)).as_deref() == Some(new.implementation.as_str())
                    && int(row.as_ref(3)) == Some(new.actor)
                    && int(row.as_ref(4)) == Some(new.timeout_ms)
                    && int(row.as_ref(6)) == Some(new.ttl_ms)
                    && int(row.as_ref(7)) == Some(new.delay_ms)
                    && text(row.as_ref(8)).as_deref() == Some(new.owner.as_str())
                    && text(row.as_ref(9)).as_deref() == Some(new.operation.as_str())
                    && text(row.as_ref(10)).as_deref() == Some(new.contract.as_str())
                    && text(row.as_ref(11)).as_deref() == Some(new.deployment.as_str())
                    && text(row.as_ref(12)).as_deref() == Some(new.key.as_str());
                if !same {
                    return Err(Error::IdempotencyConflict);
                }
                text(row.as_ref(0)).ok_or_else(|| Error::Database("job id missing".into()))?
            }
            Err(error) => return Err(db(error)),
        };
        let mut run = self.status(conn, &run_id, &new.owner).await?.ok_or_else(|| Error::Database("inserted job disappeared".into()))?;
        run.replayed = replayed;
        Ok(run)
    }

    /// Take the next runnable job under a lease, or `None`. Runs in its own READ COMMITTED transaction: the candidate is picked
    /// with `FOR UPDATE SKIP LOCKED`, so concurrent workers never pick the same run, and the update and the re-read commit together.
    pub async fn claim(&self, conn: &mut Conn, worker: &str) -> Result<Option<Lease>, Error> {
        self.claim_with_priorities(conn, worker, &[]).await
    }

    /// Same order as the PostgreSQL store: declared priority (0 low, 1 normal, 2 high; unlisted operations are normal), then the
    /// owner with the fewest currently leased jobs, then oldest first. See `aip_execution::Store::claim_with_priorities`.
    pub async fn claim_with_priorities(&self, conn: &mut Conn, worker: &str, priorities: &[(String, i32)]) -> Result<Option<Lease>, Error> {
        Ok(self.claim_scoped(conn, worker, priorities, &QueueScope::All).await?.lease)
    }

    /// `claim_with_priorities` restricted to one queue (JOB-12); see `aip_execution::Store::claim_scoped`.
    pub async fn claim_scoped(&self, conn: &mut Conn, worker: &str, priorities: &[(String, i32)], scope: &QueueScope) -> Result<Claimed, Error> {
        let (scoped, _) = scope.parts();
        if scoped.len() > 1024 || scoped.iter().any(|o| o.is_empty() || o.contains('\0')) {
            return Err(Error::InvalidRun);
        }
        if worker.is_empty() || worker.len() > 256 || priorities.len() > 1024 || priorities.iter().any(|(_, level)| !(0..=2).contains(level)) {
            return Err(Error::InvalidRun);
        }
        // InnoDB explicitly rolls back the entire victim transaction on 1213.
        // Retry only that acknowledged abort, never a connection error or an
        // unknown COMMIT outcome. Each attempt takes a fresh transaction.
        for attempt in 0..5 {
            match self.claim_once(conn, worker, priorities, scope).await {
                Err(Error::Database(reason)) if reason == "mysql errno 1213" && attempt < 4 => {
                    tokio::time::sleep(std::time::Duration::from_millis(5 * (1 << attempt))).await;
                }
                result => return result,
            }
        }
        unreachable!("bounded claim loop returns on its last attempt")
    }

    async fn claim_once(&self, conn: &mut Conn, worker: &str, priorities: &[(String, i32)], scope: &QueueScope) -> Result<Claimed, Error> {
        let table = self.table();
        let mut options = TxOpts::default();
        options.with_isolation_level(mysql_async::IsolationLevel::ReadCommitted);
        let mut tx = conn.start_transaction(options).await.map_err(db)?;
        // Select only expired rows and skip rows another worker already locked.
        // A bulk UPDATE scan can lock runnable jobs while another claim is
        // changing their index entries, even when no job is due for expiry.
        let expired: Vec<String> = tx
            .query(format!(
                "SELECT id FROM {table} WHERE (state IN ('QUEUED', 'RUNNING') AND CAST(state AS BINARY) IN ('QUEUED', 'RUNNING') AND run_deadline <= UTC_TIMESTAMP(6)) \
                    OR (state = 'RUNNING' AND CAST(state AS BINARY) = 'RUNNING' AND (lease_until <= UTC_TIMESTAMP(6) OR attempt_deadline <= UTC_TIMESTAMP(6)) AND attempt >= max_attempts) \
                    OR (state = 'CANCEL_REQUESTED' AND CAST(state AS BINARY) = 'CANCEL_REQUESTED' AND (lease_until <= UTC_TIMESTAMP(6) OR attempt_deadline <= UTC_TIMESTAMP(6) OR run_deadline <= UTC_TIMESTAMP(6))) \
                 ORDER BY run_deadline,id LIMIT 128 FOR UPDATE SKIP LOCKED"
            ))
            .await
            .map_err(db)?;
        for id in expired {
            tx.exec_drop(
                format!(
                    "UPDATE {table} SET error = CASE WHEN state = 'CANCEL_REQUESTED' THEN 'WIRE.CANCELLATION_UNCONFIRMED' \
                       WHEN run_deadline <= UTC_TIMESTAMP(6) THEN 'deadline_exceeded' ELSE 'attempts_exhausted' END, \
                       lease_owner = NULL, lease_until = NULL, result_expires_at = {}, state = 'FAILED' WHERE id = ?",
                    after("result_ttl_ms")
                ),
                (id,),
            )
            .await
            .map_err(db)?;
        }
        // Order candidates without locking, then lock the first one nobody else holds. Selecting with `FOR UPDATE` over the
        // ordered join would be one statement, but the two-step form also runs on MariaDB (no `FOR UPDATE OF`) and keeps the
        // lock scope to the one row that is claimed. Eight tries cover the instances that race for the same head.
        // With no declared priority the level is constant, and a bare integer in ORDER BY would be a column position.
        let level = if priorities.is_empty() {
            String::new()
        } else {
            let arms = priorities.iter().map(|_| "WHEN CAST(? AS BINARY) THEN ?").collect::<Vec<_>>().join(" ");
            format!("CASE CAST(j.operation AS BINARY) {arms} ELSE 1 END DESC, ")
        };
        // The scope's placeholders come first in the statement text (the fairness subquery, then the candidate filter), the
        // priority arms last, and the parameters follow the same order.
        let (leased_scope, leased_scope_params) = scope_sql("", scope);
        let (candidate_scope, candidate_scope_params) = scope_sql("j.", scope);
        let params: Vec<MyValue> = leased_scope_params
            .into_iter()
            .chain(candidate_scope_params)
            .chain(priorities.iter().flat_map(|(operation, level)| [MyValue::from(operation.as_str()), MyValue::from(*level)]))
            .collect();
        let ordered: Vec<String> = tx
            .exec(
                format!(
                    "SELECT j.id FROM {table} j LEFT JOIN ( \
                       SELECT owner, COUNT(*) AS n FROM {table} \
                       WHERE state IN ('RUNNING', 'CANCEL_REQUESTED') AND lease_until > UTC_TIMESTAMP(6) AND attempt_deadline > UTC_TIMESTAMP(6) \
                         AND (lease_owner IS NULL OR CAST(lease_owner AS BINARY) <> CAST('{marker}' AS BINARY)) AND {leased_scope} GROUP BY owner \
                     ) l ON l.owner = j.owner \
                     WHERE j.run_deadline > UTC_TIMESTAMP(6) AND j.attempt < j.max_attempts AND {candidate_scope} \
                       AND ((j.state = 'QUEUED' AND CAST(j.state AS BINARY) = 'QUEUED' AND j.next_run_at <= UTC_TIMESTAMP(6)) OR (j.state = 'RUNNING' AND CAST(j.state AS BINARY) = 'RUNNING' AND (j.lease_until <= UTC_TIMESTAMP(6) OR j.attempt_deadline <= UTC_TIMESTAMP(6)))) \
                     ORDER BY {level}COALESCE(l.n, 0), j.next_run_at, j.created_at, j.id LIMIT 8",
                    marker = aip_execution::workflow::LEASE_OWNER
                ),
                params,
            )
            .await
            .map_err(db)?;
        let mut candidate: Option<(String, bool)> = None;
        let runnable_seen = !ordered.is_empty();
        for id in ordered {
            let locked: Option<(String, bool)> = tx
                .exec_first(
                    format!(
                        "SELECT id, state = 'RUNNING' AND CAST(state AS BINARY) = 'RUNNING' FROM {table} WHERE id = ? AND run_deadline > UTC_TIMESTAMP(6) AND attempt < max_attempts \
                           AND ((state = 'QUEUED' AND CAST(state AS BINARY) = 'QUEUED' AND next_run_at <= UTC_TIMESTAMP(6)) OR (state = 'RUNNING' AND CAST(state AS BINARY) = 'RUNNING' AND (lease_until <= UTC_TIMESTAMP(6) OR attempt_deadline <= UTC_TIMESTAMP(6)))) \
                         FOR UPDATE SKIP LOCKED"
                    ),
                    (id.as_str(),),
                )
                .await
                .map_err(db)?;
            if locked.is_some() {
                candidate = locked;
                break;
            }
        }
        let Some((id, reclaimed)) = candidate else {
            tx.commit().await.map_err(db)?;
            // Candidates were visible but each was locked by another claimant: contention, not an empty queue.
            return Ok(Claimed { lease: None, contended: runnable_seen });
        };
        tx.exec_drop(
            format!(
                "UPDATE {table} SET state = 'RUNNING', attempt = attempt + 1, lease_epoch = lease_epoch + 1, lease_owner = ?, \
                   attempt_deadline = LEAST(run_deadline, {timeout}), \
                   lease_until = LEAST(run_deadline, {lease}, {timeout}) \
                 WHERE id = ? AND run_deadline > UTC_TIMESTAMP(6) AND attempt < max_attempts \
                   AND ((state = 'QUEUED' AND CAST(state AS BINARY) = 'QUEUED' AND next_run_at <= UTC_TIMESTAMP(6)) OR (state = 'RUNNING' AND CAST(state AS BINARY) = 'RUNNING' AND (lease_until <= UTC_TIMESTAMP(6) OR attempt_deadline <= UTC_TIMESTAMP(6))))",
                timeout = after("timeout_ms"),
                lease = after(&LEASE_MS.to_string())
            ),
            (worker, id.as_str()),
        )
        .await
        .map_err(db)?;
        // The database clock can cross the run deadline between SELECT
        // and UPDATE even while the candidate row remains locked.
        let changed: Option<u64> = tx.query_first("SELECT ROW_COUNT()").await.map_err(db)?;
        match changed {
            Some(1) => {}
            Some(0) => {
                tx.commit().await.map_err(db)?;
                return Ok(Claimed { lease: None, contended: false });
            }
            _ => return Err(Error::Database("unexpected claim row count".into())),
        }
        let row: Option<Row> = tx
            .exec_first(
                format!(
                    "SELECT id, lease_epoch, lease_owner, owner, actor_id, CAST(grant_data AS CHAR), operation, contract_digest, deployment_digest, \
                       implementation_digest, CAST(input AS CHAR), attempt, DATE_FORMAT(run_deadline, {ISO}), trace_id FROM {table} WHERE id = ?"
                ),
                (id.as_str(),),
            )
            .await
            .map_err(db)?;
        // Decode before committing the claim: an invalid persisted lease must not
        // consume an attempt or leave a worker holding an unusable grant.
        let mut lease = lease_from(&row.ok_or_else(|| Error::Database("claimed job row missing".into()))?)?;
        lease.reclaimed = reclaimed;
        tx.commit().await.map_err(db)?;
        Ok(Claimed { lease: Some(lease), contended: false })
    }

    /// Rows that still belong to this lease: same epoch and worker, `RUNNING`, and no deadline has passed.
    fn live(&self) -> &'static str {
        "id = ? AND lease_epoch = ? AND CAST(lease_owner AS BINARY) = CAST(? AS BINARY) AND CAST(owner AS BINARY) = CAST(? AS BINARY) AND state = 'RUNNING' AND CAST(state AS BINARY) = 'RUNNING' AND lease_until > UTC_TIMESTAMP(6) \
         AND attempt_deadline > UTC_TIMESTAMP(6) AND run_deadline > UTC_TIMESTAMP(6)"
    }

    fn live_params(lease: &Lease) -> Vec<MyValue> {
        vec![lease.run_id.to_string().into(), lease.epoch.into(), lease.worker.clone().into(), lease.owner.clone().into()]
    }

    async fn changed<Q: Queryable>(&self, conn: &mut Q, sql: String, params: Vec<MyValue>) -> Result<bool, Error> {
        conn.exec_drop(sql, params).await.map_err(db)?;
        let changed: Option<u64> = conn.query_first("SELECT ROW_COUNT()").await.map_err(db)?;
        match changed {
            Some(0) => Ok(false),
            Some(1) => Ok(true),
            _ => Err(Error::Database("unexpected job update row count".into())),
        }
    }

    pub async fn heartbeat<Q: Queryable>(&self, conn: &mut Q, lease: &Lease) -> Result<bool, Error> {
        let sql = format!(
            "UPDATE {} SET lease_until = LEAST(run_deadline, attempt_deadline, {}) WHERE {}",
            self.table(),
            after(&LEASE_MS.to_string()),
            self.live()
        );
        if self.changed(conn, sql, Self::live_params(lease)).await? {
            return Ok(true);
        }
        // MySQL reports changed rows, not matched rows. A heartbeat capped
        // at the existing attempt/run deadline is a legitimate no-op. Check
        // the complete live fence again rather than falsely losing the lease.
        self.check_lease(conn, lease).await
    }

    pub async fn finish<Q: Queryable>(&self, conn: &mut Q, lease: &Lease, output: Value) -> Result<bool, Error> {
        let output = serde_json::to_string(&output).map_err(|error| Error::Database(error.to_string()))?;
        if output.len() > MAX_PAYLOAD_BYTES {
            return Err(Error::PayloadTooLarge);
        }
        let sql = format!(
            "UPDATE {} SET state = 'SUCCEEDED', output = {}, error = NULL, lease_owner = NULL, lease_until = NULL, result_expires_at = {} WHERE {}",
            self.table(),
            self.json_param(),
            after("result_ttl_ms"),
            self.live()
        );
        let mut params = vec![output.into()];
        params.extend(Self::live_params(lease));
        self.changed(conn, sql, params).await
    }

    /// Keep deterministic output-limit rejection terminal, like the PostgreSQL job store.
    pub async fn finish_or_fail_oversized<Q: Queryable>(&self, conn: &mut Q, lease: &Lease, output: Value) -> Result<Option<&'static str>, Error> {
        match self.finish(conn, lease, output).await {
            Ok(changed) => Ok(changed.then_some("SUCCEEDED")),
            Err(Error::PayloadTooLarge) => self.fail(conn, lease, "WIRE.OUTPUT_TOO_LARGE").await.map(|changed| changed.then_some("FAILED")),
            Err(error) => Err(error),
        }
    }

    pub async fn retry<Q: Queryable>(&self, conn: &mut Q, lease: &Lease, error: &str) -> Result<bool, Error> {
        self.retry_after(conn, lease, error, None).await
    }

    /// Like `retry`, with the wait before the next attempt chosen by the extension: replaces the default exponential backoff, is
    /// raised to one second and cut to one hour, and extends the run's deadline by what it adds over the default. The attempt limit
    /// still ends the run.
    pub async fn retry_after<Q: Queryable>(&self, conn: &mut Q, lease: &Lease, error: &str, after_ms: Option<i64>) -> Result<bool, Error> {
        let default_wait = "LEAST(30000, 1000 * POW(2, LEAST(attempt - 1, 15)))";
        let wait = format!("(CASE WHEN ? IS NULL THEN {default_wait} ELSE LEAST(3600000, GREATEST(1000, ?)) END)");
        let exhausted = "(attempt >= max_attempts OR run_deadline <= UTC_TIMESTAMP(6))";
        // The assignments read the row as it was: MySQL evaluates SET left to right and a later expression sees an earlier
        // assignment, so `state` is assigned last and everything else is decided from `exhausted` computed up front.
        let sql = format!(
            "UPDATE {} SET \
               next_run_at = CASE WHEN {exhausted} THEN next_run_at ELSE {} END, \
               run_deadline = CASE WHEN {exhausted} OR ? IS NULL THEN run_deadline \
                 ELSE DATE_ADD(run_deadline, INTERVAL GREATEST(0, {wait} - {default_wait}) * 1000 MICROSECOND) END, \
               error = ?, lease_owner = NULL, lease_until = NULL, \
               result_expires_at = CASE WHEN {exhausted} THEN {} ELSE NULL END, \
               state = CASE WHEN {exhausted} THEN 'FAILED' ELSE 'QUEUED' END \
             WHERE {}",
            self.table(),
            after(&wait),
            after("result_ttl_ms"),
            self.live()
        );
        let wait_param = || after_ms.map_or(MyValue::NULL, Into::into);
        // Parameter order follows the placeholders above: next_run_at's wait (2), run_deadline's IS NULL (1), its wait (2), error, live.
        let mut params: Vec<MyValue> = vec![wait_param(), wait_param(), wait_param(), wait_param(), wait_param(), error.into()];
        params.extend(Self::live_params(lease));
        self.changed(conn, sql, params).await
    }

    pub async fn fail<Q: Queryable>(&self, conn: &mut Q, lease: &Lease, code: &str) -> Result<bool, Error> {
        let sql = format!(
            "UPDATE {} SET state = 'FAILED', error = ?, lease_owner = NULL, lease_until = NULL, result_expires_at = {} WHERE {}",
            self.table(),
            after("result_ttl_ms"),
            self.live()
        );
        let mut params = vec![code.into()];
        params.extend(Self::live_params(lease));
        self.changed(conn, sql, params).await
    }

    /// `fail` for a run whose extension ended with `ctx.reject`: the same state change plus the business reason the caller may read.
    pub async fn fail_rejected<Q: Queryable>(&self, conn: &mut Q, lease: &Lease, code: &str, rejection: &Rejection) -> Result<bool, Error> {
        let sql = format!(
            "UPDATE {} SET state = 'FAILED', error = ?, reject_code = ?, reject_message = ?, lease_owner = NULL, lease_until = NULL, result_expires_at = {} WHERE {}",
            self.table(),
            after("result_ttl_ms"),
            self.live()
        );
        let mut params = vec![code.into(), rejection.app_code.as_str().into(), rejection.message.as_str().into()];
        params.extend(Self::live_params(lease));
        self.changed(conn, sql, params).await
    }

    pub async fn check_lease<Q: Queryable>(&self, conn: &mut Q, lease: &Lease) -> Result<bool, Error> {
        let sql = format!("SELECT COUNT(*) FROM {} WHERE {}", self.table(), self.live());
        let count: Option<i64> = conn.exec_first(sql, Self::live_params(lease)).await.map_err(db)?;
        match count {
            Some(0) => Ok(false),
            Some(1) => Ok(true),
            _ => Err(Error::Database("unexpected job lease count".into())),
        }
    }

    const CANCEL_LIVE: &'static str = "id = ? AND lease_epoch = ? AND CAST(lease_owner AS BINARY) = CAST(? AS BINARY) AND CAST(owner AS BINARY) = CAST(? AS BINARY) AND state = 'CANCEL_REQUESTED' AND CAST(state AS BINARY) = 'CANCEL_REQUESTED' \
         AND lease_until > UTC_TIMESTAMP(6) AND attempt_deadline > UTC_TIMESTAMP(6) AND run_deadline > UTC_TIMESTAMP(6)";

    pub async fn acknowledge_cancel<Q: Queryable>(&self, conn: &mut Q, lease: &Lease) -> Result<bool, Error> {
        let sql = format!(
            "UPDATE {} SET state = 'CANCELLED', lease_owner = NULL, lease_until = NULL, result_expires_at = {} WHERE {}",
            self.table(),
            after("result_ttl_ms"),
            Self::CANCEL_LIVE
        );
        self.changed(conn, sql, Self::live_params(lease)).await
    }

    pub async fn reject_cancel<Q: Queryable>(&self, conn: &mut Q, lease: &Lease, error: &str) -> Result<bool, Error> {
        let sql = format!(
            "UPDATE {} SET state = 'FAILED', error = ?, lease_owner = NULL, lease_until = NULL, result_expires_at = {} WHERE {}",
            self.table(),
            after("result_ttl_ms"),
            Self::CANCEL_LIVE
        );
        let mut params = vec![error.into()];
        params.extend(Self::live_params(lease));
        self.changed(conn, sql, params).await
    }

    pub async fn cancel<Q: Queryable>(&self, conn: &mut Q, id: &str, owner: &str) -> Result<Option<Run>, Error> {
        let id = parse_id(id)?;
        // Assignments run left to right and see earlier ones, so the columns that read `state` come before `state` itself.
        let sql = format!(
            "UPDATE {} SET cancel_requested_at = CASE WHEN CAST(state AS BINARY) IN ('QUEUED', 'RUNNING') THEN UTC_TIMESTAMP(6) ELSE cancel_requested_at END, \
               result_expires_at = CASE WHEN CAST(state AS BINARY) = 'QUEUED' THEN {} ELSE result_expires_at END, \
               state = CASE WHEN CAST(state AS BINARY) = 'QUEUED' THEN 'CANCELLED' WHEN CAST(state AS BINARY) = 'RUNNING' THEN 'CANCEL_REQUESTED' ELSE state END \
             WHERE id = ? AND CAST(owner AS BINARY) = CAST(? AS BINARY)",
            self.table(),
            after("result_ttl_ms")
        );
        conn.exec_drop(sql, (id.as_str(), owner)).await.map_err(db)?;
        self.status(conn, &id, owner).await
    }

    pub async fn status<Q: Queryable>(&self, conn: &mut Q, id: &str, owner: &str) -> Result<Option<Run>, Error> {
        let id = parse_id(id)?;
        let row: Option<Row> = conn
            .exec_first(
                format!(
                    "SELECT id, operation, state, attempt, CASE WHEN result_expires_at > UTC_TIMESTAMP(6) THEN CAST(output AS CHAR) ELSE NULL END, error, \
                     CASE WHEN result_expires_at > UTC_TIMESTAMP(6) THEN reject_code ELSE NULL END, \
                     CASE WHEN result_expires_at > UTC_TIMESTAMP(6) THEN reject_message ELSE NULL END \
                     FROM {} WHERE id = ? AND CAST(owner AS BINARY) = CAST(? AS BINARY)",
                    self.table()
                ),
                (id.as_str(), owner),
            )
            .await
            .map_err(db)?;
        row.map(|row| {
            let bad = |field: &str| Error::Database(format!("job row: invalid {field}"));
            let state = text(row.as_ref(2)).filter(|state| STATES.contains(&state.as_str())).ok_or_else(|| bad("state"))?;
            Ok(Run {
                id: text(row.as_ref(0)).filter(|id| !id.is_empty()).ok_or_else(|| bad("id"))?,
                operation: text(row.as_ref(1)).filter(|op| !op.is_empty()).ok_or_else(|| bad("operation"))?,
                state,
                attempt: attempt(row.as_ref(3))?,
                output: optional_json(row.as_ref(4), "output")?,
                error: optional_text(row.as_ref(5), "error")?,
                rejection: match optional_text(row.as_ref(5), "error")?.as_deref() {
                    Some("WIRE.EXTENSION_REJECTED") => {
                        Rejection::checked(optional_text(row.as_ref(6), "reject_code")?, optional_text(row.as_ref(7), "reject_message")?)
                    }
                    _ => None,
                },
                replayed: false,
            })
        })
        .transpose()
    }

    pub async fn result<Q: Queryable>(&self, conn: &mut Q, id: &str, owner: &str) -> Result<Option<JobResult>, Error> {
        let id = parse_id(id)?;
        let row: Option<Row> = conn
            .exec_first(
                format!(
                    "SELECT id, operation, CAST(output AS CHAR) FROM {} WHERE id = ? AND CAST(owner AS BINARY) = CAST(? AS BINARY) AND state = 'SUCCEEDED' AND CAST(state AS BINARY) = 'SUCCEEDED' AND output IS NOT NULL AND result_expires_at > UTC_TIMESTAMP(6)",
                    self.table()
                ),
                (id.as_str(), owner),
            )
            .await
            .map_err(db)?;
        row.map(|row| {
            let bad = |field: &str| Error::Database(format!("job row: invalid {field}"));
            Ok(JobResult {
                id: text(row.as_ref(0)).filter(|id| !id.is_empty()).ok_or_else(|| bad("id"))?,
                operation: text(row.as_ref(1)).filter(|op| !op.is_empty()).ok_or_else(|| bad("operation"))?,
                output: json(row.as_ref(2), "output")?,
            })
        })
        .transpose()
    }

    /// Drop the payloads of finished runs whose result window ended; the row (and its key) stays so a late redelivery still converges.
    pub async fn expire_payloads(&self, conn: &mut Conn) -> Result<Vec<String>, Error> {
        let table = self.table();
        let mut tx = conn.start_transaction(TxOpts::default()).await.map_err(db)?;
        let ids: Vec<String> = tx
            .query(format!(
                "SELECT j.id FROM {table} j WHERE CAST(j.state AS BINARY) IN ('SUCCEEDED', 'FAILED', 'CANCELLED') AND j.result_expires_at <= UTC_TIMESTAMP(6) \
                   AND (NOT (JSON_TYPE(j.input) = 'OBJECT' AND JSON_LENGTH(j.input) = 0) \
                     OR NOT (JSON_TYPE(j.grant_data) = 'OBJECT' AND JSON_LENGTH(j.grant_data) = 0) OR j.output IS NOT NULL OR j.reject_message IS NOT NULL \
                     OR EXISTS (SELECT 1 FROM `{}`.`aip_effects` e WHERE e.run_id=j.id AND (CAST(e.state AS BINARY) IN ('SUCCEEDED','FAILED') OR e.result IS NOT NULL))) \
                 ORDER BY j.result_expires_at, j.id LIMIT 1000 FOR UPDATE SKIP LOCKED",
                self.schema
            ))
            .await
            .map_err(db)?;
        for id in &ids {
            // Retire the receipts, not the fact that an external effect may
            // have happened. Like PostgreSQL, retain unresolved state after
            // payload expiry; the expired run is no longer eligible for redrive.
            tx.exec_drop(
                format!("DELETE FROM `{}`.`aip_effects` WHERE run_id = ? AND CAST(state AS BINARY) IN ('SUCCEEDED','FAILED')", self.schema),
                (id.as_str(),),
            )
            .await
            .map_err(db)?;
            tx.exec_drop(format!("UPDATE `{}`.`aip_effects` SET result=NULL WHERE run_id = ?", self.schema), (id.as_str(),)).await.map_err(db)?;
            tx.exec_drop(format!("UPDATE {table} SET input = JSON_OBJECT(), grant_data = JSON_OBJECT(), output = NULL, reject_code = NULL, reject_message = NULL WHERE id = ?"), (id.as_str(),))
                .await
                .map_err(db)?;
        }
        tx.commit().await.map_err(db)?;
        Ok(ids)
    }

    /// Operator view across every owner, newest first. It never returns input, output or grant payloads.
    pub async fn list(&self, conn: &mut Conn, state: Option<&str>, operation: Option<&str>, limit: i64) -> Result<Vec<RunSummary>, Error> {
        if !(1..=500).contains(&limit) || state.is_some_and(|state| !STATES.contains(&state)) {
            return Err(Error::InvalidRun);
        }
        let rows: Vec<Row> = conn
            .exec(
                format!(
                    "SELECT id, owner, operation, idempotency_key, state, attempt, max_attempts, error, DATE_FORMAT(created_at, {ISO}), \
                       DATE_FORMAT(result_expires_at, {ISO}), COALESCE((state = 'FAILED' AND CAST(implementation_digest AS BINARY) <> CAST(? AS BINARY) AND result_expires_at > UTC_TIMESTAMP(6) AND JSON_TYPE(grant_data) = 'OBJECT' AND JSON_LENGTH(grant_data) > 0 \
                         AND timeout_ms BETWEEN 1 AND {MAX_TIMEOUT_MS} AND max_attempts BETWEEN 1 AND {MAX_ATTEMPTS}),false) \
                     FROM {} WHERE (? IS NULL OR state = ?) AND (? IS NULL OR operation = ?) ORDER BY created_at DESC, id LIMIT {limit}",
                    self.table()
                ),
                (aip_execution::workflow::IMPLEMENTATION, state, state, operation, operation),
            )
            .await
            .map_err(db)?;
        rows.iter()
            .map(|row| {
                let bad = |field: &str| Error::Database(format!("job summary: invalid {field}"));
                let required = |index, field| text(row.as_ref(index)).filter(|value| !value.is_empty()).ok_or_else(|| bad(field));
                let state = required(4, "state")?;
                if !STATES.contains(&state.as_str()) {
                    return Err(bad("state"));
                }
                let redrivable = match int(row.as_ref(10)) {
                    Some(0) => false,
                    Some(1) => true,
                    _ => return Err(bad("redrivable")),
                };
                Ok(RunSummary {
                    id: required(0, "id")?,
                    owner: required(1, "owner")?,
                    operation: required(2, "operation")?,
                    key: required(3, "key")?,
                    state,
                    attempt: attempt(row.as_ref(5))?,
                    max_attempts: attempt(row.as_ref(6))?,
                    error: optional_text(row.as_ref(7), "error")?,
                    created_at: required(8, "created_at")?,
                    result_expires_at: optional_text(row.as_ref(9), "result_expires_at")?,
                    redrivable,
                })
            })
            .collect()
    }

    /// Put a FAILED run back in the queue as the same run: its id, key, owner and effect journal stay, so recorded effects replay,
    /// and `lease_epoch` keeps growing so a stale worker of an earlier attempt stays fenced.
    pub async fn redrive(&self, conn: &mut Conn, id: &str, deployment: &str) -> Result<Redrive, Error> {
        let id = parse_id(id)?;
        let table = self.table();
        let mut tx = conn.start_transaction(TxOpts::default()).await.map_err(db)?;
        // The connection is caller-owned. Dropping a mysql_async transaction can
        // defer its rollback until the connection's next operation, retaining
        // the row lock while other connections wait. End every outcome here.
        let result = async {
            let row: Option<Row> = tx
                .exec_first(
                    format!(
                        "SELECT state, deployment_digest, COALESCE((result_expires_at > UTC_TIMESTAMP(6) AND JSON_TYPE(grant_data) = 'OBJECT' AND JSON_LENGTH(grant_data) > 0),false), timeout_ms, max_attempts, implementation_digest \
                         FROM {table} WHERE id = ? FOR UPDATE"
                    ),
                    (id.as_str(),),
                )
                .await
                .map_err(db)?;
            let Some(row) = row else { return Ok(Redrive::NotFound) };
            let state =
                text(row.as_ref(0)).filter(|state| STATES.contains(&state.as_str())).ok_or_else(|| Error::Database("invalid redrive state".into()))?;
            // A workflow has no worker attempt to repeat; its steps are separate jobs. Start a new run instead.
            if state != "FAILED" || text(row.as_ref(5)).as_deref() == Some(aip_execution::workflow::IMPLEMENTATION) {
                return Ok(Redrive::NotFailed);
            }
            match int(row.as_ref(2)) {
                Some(0) => return Ok(Redrive::Expired),
                Some(1) => {}
                _ => return Err(Error::Database("invalid redrive eligibility".into())),
            }
            let stored_deployment =
                text(row.as_ref(1)).filter(|value| !value.is_empty()).ok_or_else(|| Error::Database("invalid redrive deployment".into()))?;
            if stored_deployment != deployment {
                return Ok(Redrive::DeploymentChanged);
            }
            let invalid = || Error::Database("invalid persisted job retry policy".into());
            let timeout = int(row.as_ref(3)).filter(|n| (1..=MAX_TIMEOUT_MS).contains(n)).ok_or_else(invalid)?;
            let attempts = attempt(row.as_ref(4))?;
            if !(1..=MAX_ATTEMPTS).contains(&attempts) {
                return Err(invalid());
            }
            let budget = run_budget_ms(timeout, attempts, 0);
            tx.exec_drop(
                format!(
                    "UPDATE {table} SET state = 'QUEUED', attempt = 0, error = NULL, reject_code = NULL, reject_message = NULL, output = NULL, lease_owner = NULL, lease_until = NULL, \
                       attempt_deadline = NULL, cancel_requested_at = NULL, result_expires_at = NULL, next_run_at = UTC_TIMESTAMP(6), run_deadline = {} \
                     WHERE id = ? AND state = 'FAILED' AND CAST(state AS BINARY) = 'FAILED' AND result_expires_at > UTC_TIMESTAMP(6) AND JSON_TYPE(grant_data) = 'OBJECT' AND JSON_LENGTH(grant_data) > 0",
                    after("?")
                ),
                (budget, id.as_str()),
            )
            .await
            .map_err(db)?;
            let changed: Option<u64> = tx.query_first("SELECT ROW_COUNT()").await.map_err(db)?;
            match changed {
                Some(1) => {}
                Some(0) => return Ok(Redrive::Expired),
                _ => return Err(Error::Database("unexpected redrive row count".into())),
            }
            Ok(Redrive::Queued)
        }
        .await;
        if matches!(&result, Ok(Redrive::Queued)) {
            tx.commit().await.map_err(db)?;
        } else {
            tx.rollback().await.map_err(db)?;
        }
        result
    }
}

/// The SQL condition and positional parameters that restrict a claim to `scope`. The operation column is compared as bytes like
/// every other identifier comparison in this store.
fn scope_sql(alias: &str, scope: &QueueScope) -> (String, Vec<MyValue>) {
    let (operations, mode) = scope.parts();
    match mode {
        0 => ("1 = 1".into(), Vec::new()),
        1 if operations.is_empty() => ("1 = 0".into(), Vec::new()),
        _ => {
            let marks = operations.iter().map(|_| "CAST(? AS BINARY)").collect::<Vec<_>>().join(", ");
            let keyword = if mode == 1 { "IN" } else { "NOT IN" };
            (format!("CAST({alias}operation AS BINARY) {keyword} ({marks})"), operations.iter().map(|o| MyValue::from(*o)).collect())
        }
    }
}

fn lease_from(row: &Row) -> Result<Lease, Error> {
    let bad = |what: &str| Error::Database(format!("job lease row: {what}"));
    let lease = Lease {
        run_id: uuid::Uuid::parse_str(&text(row.as_ref(0)).ok_or_else(|| bad("id"))?).map_err(|_| bad("id"))?,
        epoch: int(row.as_ref(1)).ok_or_else(|| bad("epoch"))?,
        worker: text(row.as_ref(2)).ok_or_else(|| bad("worker"))?,
        owner: text(row.as_ref(3)).ok_or_else(|| bad("owner"))?,
        actor: int(row.as_ref(4)).ok_or_else(|| bad("actor"))?,
        grant: json(row.as_ref(5), "grant")?,
        operation: text(row.as_ref(6)).ok_or_else(|| bad("operation"))?,
        contract: text(row.as_ref(7)).ok_or_else(|| bad("contract"))?,
        deployment: text(row.as_ref(8)).ok_or_else(|| bad("deployment"))?,
        implementation: text(row.as_ref(9)).ok_or_else(|| bad("implementation"))?,
        input: json(row.as_ref(10), "input")?,
        attempt: attempt(row.as_ref(11))?,
        run_deadline: text(row.as_ref(12)).ok_or_else(|| bad("deadline"))?,
        trace_id: optional_text(row.as_ref(13), "trace_id")?,
        reclaimed: false,
    };
    if lease.epoch <= 0
        || lease.actor <= 0
        || !(1..=MAX_ATTEMPTS).contains(&lease.attempt)
        || lease.worker.is_empty()
        || lease.owner.is_empty()
        || lease.operation.is_empty()
        || lease.contract.is_empty()
        || lease.deployment.is_empty()
        || lease.implementation.is_empty()
        || lease.run_deadline.is_empty()
    {
        return Err(bad("invalid persisted lifecycle"));
    }
    Ok(lease)
}

#[cfg(test)]
mod state_tests {
    use super::{Error, MyValue, STATES, Value, attempt, hex_digest, job_key_digest, json, optional_json, optional_text};

    #[test]
    fn optional_text_distinguishes_missing_and_invalid_from_sql_null() {
        assert_eq!(optional_text(Some(&MyValue::NULL), "error"), Ok(None));
        assert_eq!(optional_text(Some(&MyValue::Bytes(b"WIRE.EFFECT_UNKNOWN".to_vec())), "error"), Ok(Some("WIRE.EFFECT_UNKNOWN".into())));
        for value in [None, Some(&MyValue::Int(0)), Some(&MyValue::Bytes(vec![255]))] {
            assert!(optional_text(value, "error").is_err());
        }
    }

    #[test]
    fn job_key_digest_preserves_existing_bytes_and_distinguishes_trailing_spaces() {
        let key = job_key_digest("owner", "operation", "contract", "deployment", "key");
        assert_eq!(key, hex_digest(b"owner\noperation\ncontract\ndeployment\nkey"));
        assert_ne!(key, job_key_digest("owner", "operation", "contract", "deployment", "key "));
        assert_ne!(key, job_key_digest("owner", "operation", "contract", "deployment", "Key"));
    }

    #[test]
    fn job_json_decoding_distinguishes_null_absence_and_invalid_storage() {
        let null = MyValue::Bytes(b"null".to_vec());
        assert_eq!(json(Some(&null), "output"), Ok(Value::Null));
        assert_eq!(optional_json(Some(&null), "output"), Ok(Some(Value::Null)));
        assert_eq!(optional_json(Some(&MyValue::NULL), "output"), Ok(None));
        for invalid in [MyValue::NULL, MyValue::Bytes(b"private malformed json".to_vec()), MyValue::Bytes(vec![255]), MyValue::Int(0)] {
            assert_eq!(json(Some(&invalid), "grant"), Err(Error::Database("job row: invalid grant".into())));
        }
        assert!(optional_json(None, "output").is_err());
        assert!(optional_json(Some(&MyValue::Bytes(b"{".to_vec())), "output").is_err());
    }

    #[test]
    fn job_attempt_decoding_rejects_missing_negative_and_overflowing_values() {
        assert_eq!(attempt(Some(&MyValue::Int(0))), Ok(0));
        assert_eq!(attempt(Some(&MyValue::UInt(3))), Ok(3));
        assert!(attempt(None).is_err());
        assert!(attempt(Some(&MyValue::Int(-1))).is_err());
        assert!(attempt(Some(&MyValue::UInt(i32::MAX as u64 + 1))).is_err());
    }

    /// Same wire contract as `aip-execution`'s PostgreSQL store; `spikes/spike-v5-sdk/tests/operations.rs` pins the generated clients to it.
    #[test]
    fn stored_job_states_are_the_fixed_wire_values() {
        assert_eq!(STATES, ["QUEUED", "RUNNING", "CANCEL_REQUESTED", "SUCCEEDED", "FAILED", "CANCELLED"]);
    }
}
