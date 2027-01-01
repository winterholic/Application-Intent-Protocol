//! MySQL 8.4 / MariaDB 11.4 storage of managed workflows (JOB-02/03/04): the PostgreSQL `aip_execution::workflow::Store` over InnoDB.
//!
//! The decisions (`aip_execution::workflow::plan`) are shared; this file only moves rows. Same contract: the parent is an
//! `aip_jobs` row that no worker can claim (running under the marker lease owner, every deadline at the workflow's expiry),
//! one row per static step, deterministic child keys, an instance lock that other service instances skip, and a signal that
//! settles the wait in the same transaction that records it. Differences InnoDB needs: lock reads instead of `RETURNING`,
//! `ROW_COUNT()` after updates, a SHA-256 key digest for the unique job key, and all instants from `UTC_TIMESTAMP(6)`.
use crate::mysql_durable_codec::{after, int, text};
use aip_execution::durable_admission::{prepare_workflow, validate_workflow_delay};
use aip_execution::durable_lifecycle::{RunReplay, matches_run_scope, signal_not_accepted, signal_replay};
use aip_execution::workflow::{self as wf, Due, Finish, SignalOutcome, SnapshotRow, Spec, State, Target};
use aip_execution::{Error, NewRun, Run};
use mysql_async::prelude::Queryable;
use mysql_async::{Row, Value as MyValue};
use serde_json::Value;
/// Far future for `LEAST`: DATETIME(6) cannot hold infinity.
const NEVER: &str = "'9999-12-31 23:59:59.999999'";

fn db(error: mysql_async::Error) -> Error {
    if crate::mysql_durable_codec::snapshot_conflict(&error) {
        return Error::SnapshotConflict;
    }
    Error::Database(match &error {
        mysql_async::Error::Server(server) => format!("mysql errno {}", server.code),
        _ => "mysql connection error".to_string(),
    })
}

fn bad(field: &str) -> Error {
    Error::Database(format!("workflow row: invalid {field}"))
}

fn optional_text(value: Option<&MyValue>, field: &str) -> Result<Option<String>, Error> {
    crate::mysql_durable_codec::optional_text(value).map_err(|_| bad(field))
}

fn optional_int(value: Option<&MyValue>, field: &str) -> Result<Option<i64>, Error> {
    match value {
        Some(MyValue::NULL) => Ok(None),
        other => int(other).map(Some).ok_or_else(|| bad(field)),
    }
}

fn json(value: Option<&MyValue>, field: &str) -> Result<Value, Error> {
    crate::mysql_durable_codec::json_bytes(value).map_err(|_| bad(field))
}

fn optional_json(value: Option<&MyValue>, field: &str) -> Result<Option<Value>, Error> {
    crate::mysql_durable_codec::optional_json_bytes(value).map_err(|_| bad(field))
}

fn parse_id(id: &str) -> Result<String, Error> {
    uuid::Uuid::parse_str(id).map(|id| id.to_string()).map_err(|_| Error::InvalidRun)
}

/// The workflow tables of a deployment. They live next to `aip_jobs`; the parent row's id is the key. Job rows are never deleted,
/// so no foreign key ties the two (an older deployment adopting these tables stays additive).
pub(crate) fn workflow_store_ddl(meta_schema: &str) -> Vec<String> {
    vec![
        format!(
            "CREATE TABLE IF NOT EXISTS `{meta_schema}`.`aip_workflows` (\
               run_id CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NOT NULL PRIMARY KEY, \
               operation VARCHAR(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL, \
               contract_digest VARCHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, deployment_digest VARCHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, \
               state VARCHAR(16) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, next_check_at DATETIME(6) NOT NULL, created_at DATETIME(6) NOT NULL, \
               KEY aip_workflows_due (state, next_check_at), \
               CONSTRAINT aip_workflows_state CHECK (state IN ('ACTIVE','SUCCEEDED','FAILED','CANCELLED'))) ENGINE=InnoDB"
        ),
        format!(
            "CREATE TABLE IF NOT EXISTS `{meta_schema}`.`aip_workflow_steps` (\
               run_id CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, step VARCHAR(128) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, \
               idx INT NOT NULL, fan_n INT NULL, state VARCHAR(16) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, \
               job_id CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NULL, output JSON NULL, error VARCHAR(512) NULL, wait_until DATETIME(6) NULL, \
               updated_at DATETIME(6) NOT NULL, PRIMARY KEY (run_id, step, idx), KEY aip_workflow_steps_job (job_id), \
               CONSTRAINT aip_workflow_steps_state CHECK (state IN ('PENDING','DISPATCHED','WAITING','SUCCEEDED','FAILED','CANCELLED','SKIPPED','UNKNOWN')), \
               CONSTRAINT aip_workflow_steps_idx CHECK (idx >= 0), \
               CONSTRAINT aip_workflow_steps_run FOREIGN KEY (run_id) REFERENCES `{meta_schema}`.`aip_workflows` (run_id) ON DELETE CASCADE) ENGINE=InnoDB"
        ),
        format!(
            "CREATE TABLE IF NOT EXISTS `{meta_schema}`.`aip_workflow_signals` (\
               run_id CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, step VARCHAR(128) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, \
               signal_key VARCHAR(256) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL, payload_digest CHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, \
               payload JSON NOT NULL, signer_actor BIGINT NOT NULL, created_at DATETIME(6) NOT NULL, PRIMARY KEY (run_id, step), \
               CONSTRAINT aip_workflow_signals_run FOREIGN KEY (run_id) REFERENCES `{meta_schema}`.`aip_workflows` (run_id) ON DELETE CASCADE) ENGINE=InnoDB"
        ),
    ]
}

#[derive(Clone, Debug)]
pub struct MysqlWorkflowStore {
    schema: String,
    mariadb: bool,
}

impl MysqlWorkflowStore {
    pub fn new(schema: impl Into<String>) -> Result<Self, Error> {
        let schema = schema.into();
        crate::mysql_jobs::MysqlJobStore::new(schema.clone())?;
        Ok(Self { schema, mariadb: false })
    }

    #[must_use]
    pub fn for_mariadb(mut self) -> Self {
        self.mariadb = true;
        self
    }

    fn json_param(&self) -> &'static str {
        if self.mariadb { "?" } else { "CAST(? AS JSON)" }
    }

    fn jobs(&self) -> String {
        format!("`{}`.`aip_jobs`", self.schema)
    }
    fn flows(&self) -> String {
        format!("`{}`.`aip_workflows`", self.schema)
    }
    fn step_table(&self) -> String {
        format!("`{}`.`aip_workflow_steps`", self.schema)
    }
    fn signals(&self) -> String {
        format!("`{}`.`aip_workflow_signals`", self.schema)
    }
    fn job_store(&self) -> Result<crate::mysql_jobs::MysqlJobStore, Error> {
        let store = crate::mysql_jobs::MysqlJobStore::new(self.schema.clone())?;
        Ok(if self.mariadb { store.for_mariadb() } else { store })
    }

    /// Accepts a workflow: the parent job row plus one row per static step. A repeated key converges on the same run when the
    /// request is the same one and conflicts otherwise.
    pub async fn start<Q: Queryable>(&self, conn: &mut Q, new: NewRun, spec: &Spec) -> Result<Run, Error> {
        let prepared = prepare_workflow(&new)?;
        validate_workflow_delay(new.delay_ms, spec.expire_ms)?;
        let input_text = prepared.text;
        let input_digest = prepared.digest;
        let key_digest = crate::mysql_jobs::job_key_digest(&new.owner, &new.operation, &new.contract, &new.deployment, &new.key);
        let jobs = self.jobs();
        let id = uuid::Uuid::new_v4().to_string();
        let insert = format!(
            "INSERT INTO {jobs} (id, owner, actor_id, grant_data, operation, contract_digest, deployment_digest, implementation_digest, input, input_digest, \
               idempotency_key, key_digest, state, attempt, max_attempts, lease_epoch, lease_owner, lease_until, attempt_deadline, timeout_ms, result_ttl_ms, \
               initial_delay_ms, next_run_at, run_deadline, created_at, trace_id) \
             VALUES (?, ?, ?, {json}, ?, ?, ?, '{implementation}', {json}, ?, ?, ?, 'RUNNING', 1, 1, 1, '{marker}', {due}, {due}, ?, ?, ?, {start}, {due}, UTC_TIMESTAMP(6), ?)",
            json = self.json_param(),
            implementation = wf::IMPLEMENTATION,
            marker = wf::LEASE_OWNER,
            due = after("?"),
            start = after("?"),
        );
        // Placeholder order of the statement: identity and request columns, then lease_until, attempt_deadline, timeout_ms,
        // result_ttl_ms, initial_delay_ms, next_run_at, run_deadline and trace_id. The parent's lease, attempt and run deadlines are all the workflow's expiry.
        let params: Vec<MyValue> = vec![
            id.clone().into(),
            new.owner.clone().into(),
            new.actor.into(),
            new.grant.to_string().into(),
            new.operation.clone().into(),
            new.contract.clone().into(),
            new.deployment.clone().into(),
            input_text.into(),
            input_digest.clone().into(),
            new.key.clone().into(),
            key_digest.clone().into(),
            spec.expire_ms.into(),
            spec.expire_ms.into(),
            spec.expire_ms.into(),
            new.ttl_ms.into(),
            new.delay_ms.into(),
            new.delay_ms.into(),
            spec.expire_ms.into(),
            new.trace_id.clone().map_or(MyValue::NULL, Into::into),
        ];
        let mut replayed = false;
        let run_id = match conn.exec_drop(insert, params).await {
            Ok(()) => {
                conn.exec_drop(
                    format!(
                        "INSERT INTO {} (run_id, operation, contract_digest, deployment_digest, state, next_check_at, created_at) \
                         SELECT ?, ?, ?, ?, 'ACTIVE', next_run_at, UTC_TIMESTAMP(6) FROM {jobs} WHERE id = ?",
                        self.flows()
                    ),
                    (id.as_str(), &new.operation, &new.contract, &new.deployment, id.as_str()),
                )
                .await
                .map_err(db)?;
                for step in &spec.steps {
                    conn.exec_drop(
                        format!(
                            "INSERT INTO {} (run_id, step, idx, state, updated_at) VALUES (?, ?, 0, 'PENDING', UTC_TIMESTAMP(6))",
                            self.step_table()
                        ),
                        (id.as_str(), &step.name),
                    )
                    .await
                    .map_err(db)?;
                }
                id
            }
            Err(mysql_async::Error::Server(server)) if server.code == 1062 => {
                replayed = true;
                let row: Option<Row> = conn
                    .exec_first(
                        format!(
                            "SELECT id, input_digest, actor_id, timeout_ms, result_ttl_ms, implementation_digest, owner, operation, contract_digest, deployment_digest, idempotency_key, initial_delay_ms \
                             FROM {jobs} WHERE key_digest = ? FOR UPDATE"
                        ),
                        (key_digest,),
                    )
                    .await
                    .map_err(db)?;
                let row = row.ok_or_else(|| Error::Database("duplicate workflow key without a run".into()))?;
                let replay = RunReplay {
                    input_digest: text(row.as_ref(1)),
                    implementation: text(row.as_ref(5)),
                    actor: int(row.as_ref(2)),
                    timeout_ms: int(row.as_ref(3)),
                    ttl_ms: int(row.as_ref(4)),
                    delay_ms: int(row.as_ref(11)),
                };
                let scope = [text(row.as_ref(6)), text(row.as_ref(7)), text(row.as_ref(8)), text(row.as_ref(9)), text(row.as_ref(10))];
                let same = replay.matches_workflow(&new, &input_digest, spec.expire_ms)
                    && matches_run_scope(&new, scope.each_ref().map(|field| field.as_deref()));
                if !same {
                    return Err(Error::IdempotencyConflict);
                }
                text(row.as_ref(0)).ok_or_else(|| Error::Database("workflow id missing".into()))?
            }
            Err(error) => return Err(db(error)),
        };
        let mut run = self
            .job_store()?
            .status_current(conn, &run_id, &new.owner)
            .await?
            .ok_or_else(|| Error::Database("inserted workflow disappeared".into()))?;
        run.replayed = replayed;
        Ok(run)
    }

    /// Whether any instance is due. A plain read on an autocommit connection, so an idle sweep never opens a fenced transaction.
    pub async fn any_due<Q: Queryable>(&self, conn: &mut Q) -> Result<bool, Error> {
        let row: Option<i64> = conn
            .query_first(format!("SELECT 1 FROM {} w JOIN {} j ON j.id=w.run_id WHERE w.state='ACTIVE' AND w.next_check_at<=UTC_TIMESTAMP(6) AND (CAST(j.state AS BINARY)<>'RUNNING' OR j.next_run_at<=UTC_TIMESTAMP(6) OR j.run_deadline<=UTC_TIMESTAMP(6)) LIMIT 1", self.flows(), self.jobs()))
            .await
            .map_err(db)?;
        Ok(row.is_some())
    }

    /// The next instance that is due, locked for this transaction. Other instances skip it. The candidates are ordered without a
    /// lock and then locked one by one, the form that also runs on MariaDB.
    pub async fn lock_due<Q: Queryable>(&self, conn: &mut Q) -> Result<Option<Due>, Error> {
        let flows = self.flows();
        let candidates: Vec<String> = conn
            .query(format!(
                "SELECT w.run_id FROM {flows} w JOIN {} j ON j.id=w.run_id WHERE w.state='ACTIVE' AND w.next_check_at<=UTC_TIMESTAMP(6) AND (CAST(j.state AS BINARY)<>'RUNNING' OR j.next_run_at<=UTC_TIMESTAMP(6) OR j.run_deadline<=UTC_TIMESTAMP(6)) ORDER BY w.next_check_at,w.run_id LIMIT 8", self.jobs()
            ))
            .await
            .map_err(db)?;
        for id in candidates {
            let locked: Option<String> = conn
                .exec_first(
                    format!("SELECT run_id FROM {flows} WHERE run_id = ? AND state = 'ACTIVE' AND next_check_at <= UTC_TIMESTAMP(6) FOR UPDATE SKIP LOCKED"),
                    (id.as_str(),),
                )
                .await
                .map_err(db)?;
            if locked.is_none() {
                continue;
            }
            let row: Option<Row> = conn
                .exec_first(
                    format!(
                        "SELECT w.run_id, w.operation, w.contract_digest, w.deployment_digest, j.owner, j.actor_id, CAST(j.grant_data AS CHAR), CAST(j.input AS CHAR), \
                           j.trace_id, j.state, j.run_deadline <= UTC_TIMESTAMP(6), j.result_ttl_ms \
                         FROM {flows} w JOIN {} j ON j.id = w.run_id WHERE w.run_id = ? AND (CAST(j.state AS BINARY)<>'RUNNING' OR j.next_run_at<=UTC_TIMESTAMP(6) OR j.run_deadline<=UTC_TIMESTAMP(6))",
                        self.jobs()
                    ),
                    (id.as_str(),),
                )
                .await
                .map_err(db)?;
            let Some(row) = row else { continue };
            return Ok(Some(Due {
                run_id: text(row.as_ref(0)).ok_or_else(|| bad("run_id"))?,
                operation: text(row.as_ref(1)).ok_or_else(|| bad("operation"))?,
                contract: text(row.as_ref(2)).ok_or_else(|| bad("contract"))?,
                deployment: text(row.as_ref(3)).ok_or_else(|| bad("deployment"))?,
                owner: text(row.as_ref(4)).ok_or_else(|| bad("owner"))?,
                actor: int(row.as_ref(5)).ok_or_else(|| bad("actor"))?,
                grant: json(row.as_ref(6), "grant")?,
                input: json(row.as_ref(7), "input")?,
                trace_id: optional_text(row.as_ref(8), "trace")?,
                parent_state: text(row.as_ref(9)).ok_or_else(|| bad("state"))?,
                parent_expired: int(row.as_ref(10)) == Some(1),
                ttl_ms: int(row.as_ref(11)).ok_or_else(|| bad("ttl"))?,
            }));
        }
        Ok(None)
    }

    pub async fn snapshot<Q: Queryable>(&self, conn: &mut Q, run_id: &str) -> Result<Vec<SnapshotRow>, Error> {
        let id = parse_id(run_id)?;
        let rows: Vec<Row> = conn
            .exec(
                format!(
                    "SELECT s.step, s.idx, s.fan_n, s.state, s.job_id, CAST(s.output AS CHAR), s.error, COALESCE(s.wait_until <= UTC_TIMESTAMP(6), 0), \
                       j.state, CAST(j.output AS CHAR), j.error, COALESCE(j.result_expires_at IS NOT NULL AND j.result_expires_at <= UTC_TIMESTAMP(6), 0) \
                     FROM {} s LEFT JOIN {} j ON j.id = s.job_id WHERE s.run_id = ? ORDER BY s.step, s.idx",
                    self.step_table(),
                    self.jobs()
                ),
                (id.as_str(),),
            )
            .await
            .map_err(db)?;
        rows.into_iter()
            .map(|row| {
                Ok(SnapshotRow {
                    step: text(row.as_ref(0)).ok_or_else(|| bad("step"))?,
                    idx: i32::try_from(int(row.as_ref(1)).ok_or_else(|| bad("idx"))?).map_err(|_| bad("idx"))?,
                    fan_n: optional_int(row.as_ref(2), "fan_n")?.map(|n| i32::try_from(n).map_err(|_| bad("fan_n"))).transpose()?,
                    state: text(row.as_ref(3)).ok_or_else(|| bad("state"))?,
                    job_id: optional_text(row.as_ref(4), "job_id")?,
                    output: optional_json(row.as_ref(5), "output")?,
                    error: optional_text(row.as_ref(6), "error")?,
                    wait_expired: int(row.as_ref(7)) == Some(1),
                    child_state: optional_text(row.as_ref(8), "child state")?,
                    child_output: optional_json(row.as_ref(9), "child output")?,
                    child_error: optional_text(row.as_ref(10), "child error")?,
                    child_output_expired: int(row.as_ref(11)) == Some(1),
                })
            })
            .collect()
    }

    pub async fn expand<Q: Queryable>(&self, conn: &mut Q, run_id: &str, step: &str, n: usize) -> Result<(), Error> {
        let id = parse_id(run_id)?;
        let count = i32::try_from(n).map_err(|_| Error::InvalidRun)?;
        let table = self.step_table();
        if n == 0 {
            conn.exec_drop(
                format!(
                    "UPDATE {table} SET fan_n = 0, state = 'SUCCEEDED', updated_at = UTC_TIMESTAMP(6) \
                     WHERE run_id = ? AND step = ? AND idx = 0 AND fan_n IS NULL AND state = 'PENDING'"
                ),
                (id.as_str(), step),
            )
            .await
            .map_err(db)?;
            return Ok(());
        }
        conn.exec_drop(
            format!("UPDATE {table} SET fan_n = ?, updated_at = UTC_TIMESTAMP(6) WHERE run_id = ? AND step = ? AND idx = 0 AND fan_n IS NULL"),
            (count, id.as_str(), step),
        )
        .await
        .map_err(db)?;
        if count > 1 {
            let values = (1..count).map(|_| "(?, ?, ?, 'PENDING', UTC_TIMESTAMP(6))").collect::<Vec<_>>().join(", ");
            let mut params: Vec<MyValue> = Vec::new();
            for idx in 1..count {
                params.extend([MyValue::from(id.as_str()), MyValue::from(step), MyValue::from(idx)]);
            }
            conn.exec_drop(format!("INSERT IGNORE INTO {table} (run_id, step, idx, state, updated_at) VALUES {values}"), params).await.map_err(db)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn set_state<Q: Queryable>(
        &self,
        conn: &mut Q,
        run_id: &str,
        step: &str,
        idx: i32,
        state: State,
        job_id: Option<&str>,
        output: Option<&Value>,
        error: Option<&str>,
    ) -> Result<(), Error> {
        let id = parse_id(run_id)?;
        let job = job_id.map(parse_id).transpose()?;
        conn.exec_drop(
            format!(
                "UPDATE {} SET state = ?, job_id = COALESCE(?, job_id), output = COALESCE({}, output), error = COALESCE(?, error), updated_at = UTC_TIMESTAMP(6) \
                 WHERE run_id = ? AND step = ? AND idx = ? AND state IN ('PENDING','DISPATCHED','WAITING')",
                self.step_table(),
                self.json_param()
            ),
            (
                state.name(),
                job,
                output.map(Value::to_string),
                error,
                id.as_str(),
                step,
                idx,
            ),
        )
        .await
        .map_err(db)?;
        Ok(())
    }

    pub async fn open_wait<Q: Queryable>(&self, conn: &mut Q, run_id: &str, step: &str, timeout_ms: i64) -> Result<(), Error> {
        let id = parse_id(run_id)?;
        conn.exec_drop(
            format!(
                "UPDATE {} SET state = 'WAITING', wait_until = {}, updated_at = UTC_TIMESTAMP(6) WHERE run_id = ? AND step = ? AND idx = 0 AND state = 'PENDING'",
                self.step_table(),
                after("?")
            ),
            (timeout_ms, id.as_str(), step),
        )
        .await
        .map_err(db)?;
        Ok(())
    }

    pub async fn schedule_next<Q: Queryable>(&self, conn: &mut Q, run_id: &str, soon_ms: Option<i64>) -> Result<(), Error> {
        let id = parse_id(run_id)?;
        let soon = soon_ms.map_or(MyValue::NULL, MyValue::from);
        conn.exec_drop(
            format!(
                "UPDATE {flows} w SET next_check_at = LEAST( \
                   COALESCE(DATE_ADD(UTC_TIMESTAMP(6), INTERVAL (? * 1000) MICROSECOND), {NEVER}), \
                   COALESCE((SELECT MIN(s.wait_until) FROM {steps} s WHERE s.run_id = w.run_id AND s.state = 'WAITING'), {NEVER}), \
                   (SELECT j.run_deadline FROM {jobs} j WHERE j.id = w.run_id)) \
                 WHERE w.run_id = ?",
                flows = self.flows(),
                steps = self.step_table(),
                jobs = self.jobs()
            ),
            (soon, id.as_str()),
        )
        .await
        .map_err(db)?;
        Ok(())
    }

    pub async fn defer_failed_pass<Q: Queryable>(&self, conn: &mut Q, run_id: &str) -> Result<(), Error> {
        let id = parse_id(run_id)?;
        conn.exec_drop(
            format!("UPDATE {} w JOIN {} j ON j.id=w.run_id SET w.next_check_at=CASE WHEN j.run_deadline>UTC_TIMESTAMP(6) THEN LEAST(DATE_ADD(UTC_TIMESTAMP(6),INTERVAL ? MICROSECOND),j.run_deadline) ELSE DATE_ADD(UTC_TIMESTAMP(6),INTERVAL ? MICROSECOND) END WHERE w.run_id=? AND w.state='ACTIVE'", self.flows(), self.jobs()),
            (wf::WORKFLOW_PASS_BACKOFF_MS * 1000, wf::WORKFLOW_PASS_BACKOFF_MS * 1000, id),
        ).await.map_err(db)?;
        let changed: Option<u64> = conn.query_first("SELECT ROW_COUNT()").await.map_err(db)?;
        if changed != Some(1) {
            return Err(Error::Database("active workflow disappeared during failed pass".into()));
        }
        Ok(())
    }

    pub async fn wake<Q: Queryable>(&self, conn: &mut Q, run_id: &str) -> Result<(), Error> {
        let id = parse_id(run_id)?;
        conn.exec_drop(format!("UPDATE {} SET next_check_at = UTC_TIMESTAMP(6) WHERE run_id = ? AND state = 'ACTIVE'", self.flows()), (id.as_str(),))
            .await
            .map_err(db)?;
        Ok(())
    }

    /// Settles the parent job row and the workflow row together. A parent that already went terminal is left as it is.
    pub async fn finish<Q: Queryable>(&self, conn: &mut Q, run_id: &str, finish: &Finish) -> Result<(), Error> {
        let id = parse_id(run_id)?;
        let (state, output, error): (&str, Option<String>, Option<&str>) = match finish {
            Finish::Succeeded(output) => ("SUCCEEDED", Some(output.to_string()), None),
            Finish::Failed(code) => ("FAILED", None, Some(code.as_str())),
            Finish::Cancelled => ("CANCELLED", None, None),
        };
        conn.exec_drop(
            format!(
                "UPDATE {jobs} SET output = {json}, error = ?, lease_owner = NULL, lease_until = NULL, result_expires_at = {ttl}, state = ? \
                 WHERE id = ? AND CAST(lease_owner AS BINARY) = CAST('{marker}' AS BINARY) AND CAST(state AS BINARY) IN ('RUNNING', 'CANCEL_REQUESTED')",
                jobs = self.jobs(),
                json = self.json_param(),
                ttl = after("result_ttl_ms"),
                marker = wf::LEASE_OWNER
            ),
            (output, error, state, id.as_str()),
        )
        .await
        .map_err(db)?;
        conn.exec_drop(format!("UPDATE {} SET state = ? WHERE run_id = ? AND state = 'ACTIVE'", self.flows()), (state, id.as_str()))
            .await
            .map_err(db)?;
        Ok(())
    }

    /// The instance a signal addresses, regardless of owner, with its row locked for this transaction.
    pub async fn signal_target<Q: Queryable>(&self, conn: &mut Q, run_id: &str) -> Result<Option<Target>, Error> {
        let Ok(id) = parse_id(run_id) else { return Ok(None) };
        let row: Option<Row> = conn
            .exec_first(
                format!(
                    "SELECT w.operation, w.contract_digest, w.deployment_digest, CAST(j.input AS CHAR), j.state FROM {} w JOIN {} j ON j.id = w.run_id \
                     WHERE w.run_id = ? AND w.state = 'ACTIVE' FOR UPDATE",
                    self.flows(),
                    self.jobs()
                ),
                (id.as_str(),),
            )
            .await
            .map_err(db)?;
        row.map(|row| {
            Ok(Target {
                run_id: id.clone(),
                operation: text(row.as_ref(0)).ok_or_else(|| bad("operation"))?,
                contract: text(row.as_ref(1)).ok_or_else(|| bad("contract"))?,
                deployment: text(row.as_ref(2)).ok_or_else(|| bad("deployment"))?,
                input: json(row.as_ref(3), "input")?,
                state: text(row.as_ref(4)).ok_or_else(|| bad("state"))?,
            })
        })
        .transpose()
    }

    /// Satisfies an open wait. Call with the instance locked (`signal_target`) so the sweep and the signal serialize.
    pub async fn record_signal<Q: Queryable>(
        &self,
        conn: &mut Q,
        run_id: &str,
        step: &str,
        key: &str,
        payload: &Value,
        signer_actor: i64,
    ) -> Result<SignalOutcome, Error> {
        let id = parse_id(run_id)?;
        let digest = wf::payload_digest(payload);
        let existing: Option<Row> = conn
            .exec_first(
                format!("SELECT signal_key, payload_digest FROM {} WHERE run_id = ? AND step = ? FOR UPDATE", self.signals()),
                (id.as_str(), step),
            )
            .await
            .map_err(db)?;
        if let Some(row) = existing {
            let stored_key = text(row.as_ref(0)).ok_or_else(|| bad("signal key"))?;
            let stored_digest = text(row.as_ref(1)).ok_or_else(|| bad("signal digest"))?;
            return Ok(signal_replay(&stored_key, &stored_digest, key, &digest));
        }
        let payload_text = payload.to_string();
        // The bound is checked under the row lock, in the database clock: a signal at or after the bound loses to expiry.
        conn.exec_drop(
            format!(
                "UPDATE {} SET state = 'SUCCEEDED', output = {}, updated_at = UTC_TIMESTAMP(6) \
                 WHERE run_id = ? AND step = ? AND idx = 0 AND state = 'WAITING' AND wait_until > UTC_TIMESTAMP(6)",
                self.step_table(),
                self.json_param()
            ),
            (payload_text.as_str(), id.as_str(), step),
        )
        .await
        .map_err(db)?;
        let changed: Option<u64> = conn.query_first("SELECT ROW_COUNT()").await.map_err(db)?;
        if changed != Some(1) {
            let state: Option<String> = conn
                .exec_first(format!("SELECT state FROM {} WHERE run_id = ? AND step = ? AND idx = 0", self.step_table()), (id.as_str(), step))
                .await
                .map_err(db)?;
            return Ok(signal_not_accepted(state.as_deref()));
        }
        conn.exec_drop(
            format!(
                "INSERT INTO {} (run_id, step, signal_key, payload_digest, payload, signer_actor, created_at) VALUES (?, ?, ?, ?, {}, ?, UTC_TIMESTAMP(6))",
                self.signals(),
                self.json_param()
            ),
            (id.as_str(), step, key, digest.as_str(), payload_text.as_str(), signer_actor),
        )
        .await
        .map_err(db)?;
        self.wake(conn, run_id).await?;
        Ok(SignalOutcome::Accepted)
    }

    /// Clears step outputs and signal payloads of workflows whose result window ended.
    pub async fn expire_payloads<Q: Queryable>(&self, conn: &mut Q) -> Result<(), Error> {
        let expired = format!(
            "SELECT run_id FROM (SELECT w.run_id FROM {} w JOIN {} j ON j.id = w.run_id WHERE w.state <> 'ACTIVE' AND j.result_expires_at <= UTC_TIMESTAMP(6) LIMIT 200) due",
            self.flows(),
            self.jobs()
        );
        conn.query_drop(format!("UPDATE {} SET output = NULL WHERE output IS NOT NULL AND run_id IN ({expired})", self.step_table()))
            .await
            .map_err(db)?;
        conn.query_drop(format!(
            "UPDATE {} SET payload = {} WHERE run_id IN ({expired})",
            self.signals(),
            if self.mariadb { "'{}'" } else { "CAST('{}' AS JSON)" }
        ))
        .await
        .map_err(db)?;
        Ok(())
    }

    pub async fn is_workflow<Q: Queryable>(&self, conn: &mut Q, run_id: &str) -> Result<bool, Error> {
        let id = parse_id(run_id)?;
        let row: Option<i64> = conn.exec_first(format!("SELECT 1 FROM {} WHERE run_id = ?", self.flows()), (id.as_str(),)).await.map_err(db)?;
        Ok(row.is_some())
    }

    /// Operator and test view of the instances of one workflow, for its owner only.
    pub async fn steps<Q: Queryable>(&self, conn: &mut Q, run_id: &str, owner: &str) -> Result<Option<Vec<wf::StepRow>>, Error> {
        let id = parse_id(run_id)?;
        let allowed: Option<i64> = conn
            .exec_first(
                format!(
                    "SELECT 1 FROM {} w JOIN {} j ON j.id = w.run_id WHERE w.run_id = ? AND CAST(j.owner AS BINARY) = CAST(? AS BINARY)",
                    self.flows(),
                    self.jobs()
                ),
                (id.as_str(), owner),
            )
            .await
            .map_err(db)?;
        if allowed.is_none() {
            return Ok(None);
        }
        let rows: Vec<Row> = conn
            .exec(format!("SELECT step, idx, state, job_id, error FROM {} WHERE run_id = ? ORDER BY step, idx", self.step_table()), (id.as_str(),))
            .await
            .map_err(db)?;
        rows.into_iter()
            .map(|row| {
                Ok(wf::StepRow {
                    step: text(row.as_ref(0)).ok_or_else(|| bad("step"))?,
                    idx: i32::try_from(int(row.as_ref(1)).ok_or_else(|| bad("idx"))?).map_err(|_| bad("idx"))?,
                    state: text(row.as_ref(2)).ok_or_else(|| bad("state"))?,
                    job_id: optional_text(row.as_ref(3), "job_id")?,
                    error: optional_text(row.as_ref(4), "error")?,
                })
            })
            .collect::<Result<Vec<_>, Error>>()
            .map(Some)
    }
}
