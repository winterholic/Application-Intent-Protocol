//! Outbox relay over MySQL (WBS 7.2.1.3): outbox rows written by `/apply` become durable jobs, once.
//!
//! The outbox row, the job and the relay's receipt live in the same database. This batch helper uses one transaction to
//! claim the pending rows with `FOR UPDATE SKIP LOCKED`, enqueue each job under a key derived
//! from the row, write the receipt, commit. A crash anywhere leaves either all of it or none of it, concurrent relays never take the
//! same row, and the receipt's primary key refuses a second dispatch of a row even if a relay is misconfigured.
use crate::mysql_durable_codec::text;
use crate::mysql_jobs::MysqlJobStore;
use aip_execution::{Error, NewRun};
use mysql_async::prelude::Queryable;
use mysql_async::{Conn, IsolationLevel, Row, TxOpts};

/// One outbox row as the relay sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxEvent {
    pub id: i64,
    pub topic: String,
    pub source: String,
    pub source_id: Option<String>,
    pub recipient_id: Option<String>,
    /// `YYYY-MM-DDTHH:MM:SS.ffffffZ`
    pub created_at: String,
    /// Microseconds since the Unix epoch, for deterministic job keys.
    pub created_us: i64,
}

impl OutboxEvent {
    /// The idempotency key of the job this row becomes. Row id and creation time together: an id reused after a restore of the table
    /// would still not collide with an earlier dispatch.
    pub fn job_key(&self) -> String {
        format!("outbox:{}:{}", self.id, self.created_us)
    }
}

fn db(error: mysql_async::Error) -> Error {
    Error::Database(match &error {
        mysql_async::Error::Server(server) => format!("mysql errno {}", server.code),
        _ => "mysql connection error".to_string(),
    })
}

#[derive(Clone, Debug)]
pub struct MysqlOutboxRelay {
    schema: String,
    jobs: MysqlJobStore,
}

impl MysqlOutboxRelay {
    pub fn new(schema: impl Into<String>) -> Result<Self, Error> {
        let schema = schema.into();
        let jobs = MysqlJobStore::new(schema.clone())?;
        Ok(Self { schema, jobs })
    }

    /// Relay on MariaDB 11.4 (see [`MysqlJobStore::for_mariadb`]).
    #[must_use]
    pub fn for_mariadb(mut self) -> Self {
        self.jobs = self.jobs.for_mariadb();
        self
    }

    /// Remove one bounded batch of age-expired rows of explicitly unhandled
    /// topics, inside the caller's deployment-fenced transaction. The
    /// configured handler set is a deployment-wide policy (same as PG).
    /// Never touch a row whose id has any dispatch receipt: MySQL's receipt
    /// identity has a unique id, unlike the PG composite key, and its
    /// dispatched-retention policy is intentionally not changed here.
    /// Returns only the acknowledged DML row count; caller owns COMMIT.
    pub async fn prune_unhandled(
        &self,
        tx: &mut mysql_async::Transaction<'_>,
        handled_topics: &[String],
        days: u32,
        limit: u32,
    ) -> Result<u64, Error> {
        use mysql_async::{Params, Value};
        if !(1..=3650).contains(&days) || !(1..=1000).contains(&limit) {
            return Err(Error::InvalidRun);
        }
        // Every topic configured for *any* tenant is protected. Bound the
        // number of SQL parameters and fail closed on an excessive policy.
        let topics: std::collections::BTreeSet<&str> = handled_topics.iter().map(String::as_str).collect();
        if topics.len() > 1024 || topics.iter().any(|topic| topic.is_empty() || topic.len() > 200 || topic.chars().any(char::is_control)) {
            return Err(Error::InvalidRun);
        }
        let topic_predicate = if topics.is_empty() {
            String::new()
        } else {
            format!(" AND CAST(o.topic AS BINARY) NOT IN ({})", vec!["CAST(? AS BINARY)"; topics.len()].join(","))
        };
        let topic_params: Vec<Value> = topics.iter().map(|topic| Value::Bytes(topic.as_bytes().to_vec())).collect();
        let (outbox, dispatch) = (format!("`{}`.`aip_outbox`", self.schema), format!("`{}`.`aip_outbox_dispatch`", self.schema));
        let locking = if self.jobs.is_mariadb() { "FOR UPDATE SKIP LOCKED" } else { "FOR UPDATE OF o SKIP LOCKED" };
        // Like PG, examine the first bounded unhandled rows in id order:
        // age is an additional predicate, not a license to remove handled
        // pending work. UTC session time is established by the fenced host.
        let mut select_params = vec![Value::Int(-i64::from(days))];
        select_params.extend(topic_params.iter().cloned());
        let head: Vec<(i64, i64, String, i64)> = tx
            .exec(
                format!(
                    "SELECT o.id,CAST(TIMESTAMPDIFF(MICROSECOND,'1970-01-01 00:00:00',o.created_at) AS SIGNED),o.topic, \
                     CAST(o.created_at<TIMESTAMPADD(DAY,?,UTC_TIMESTAMP(6)) AS SIGNED) FROM {outbox} o \
                     WHERE NOT EXISTS (SELECT 1 FROM {dispatch} d WHERE d.outbox_id=o.id){topic_predicate} \
                     ORDER BY o.id LIMIT {limit} {locking}"
                ),
                Params::Positional(select_params),
            )
            .await
            .map_err(db)?;
        let mut old = Vec::new();
        for (id, created_us, topic, expired) in head {
            if id <= 0 || topics.contains(topic.as_str()) || !matches!(expired, 0 | 1) {
                return Err(Error::InvalidRun);
            }
            if expired == 1 {
                old.push((id, created_us));
            }
        }
        if old.is_empty() {
            return Ok(0);
        }
        // The selected rows remain locked. Recheck exact id+creation time,
        // binary topic, UTC age and absence of any receipt in the DELETE;
        // an unexpected count makes the surrounding transaction fail closed.
        let pairs = vec!["(?,?)"; old.len()].join(",");
        let ids = vec!["?"; old.len()].join(",");
        let mut params = Vec::with_capacity(old.len() * 3 + 1 + topics.len());
        params.extend(old.iter().map(|(id, _)| Value::Int(*id)));
        for (id, created_us) in &old {
            params.push(Value::Int(*id));
            params.push(Value::Int(*created_us));
        }
        params.push(Value::Int(-i64::from(days)));
        params.extend(topic_params);
        tx.exec_drop(
            format!(
                "DELETE o FROM {outbox} o WHERE o.id IN ({ids}) AND (o.id,CAST(TIMESTAMPDIFF(MICROSECOND,'1970-01-01 00:00:00',o.created_at) AS SIGNED)) IN ({pairs}) \
                 AND o.created_at<TIMESTAMPADD(DAY,?,UTC_TIMESTAMP(6)) \
                 AND NOT EXISTS (SELECT 1 FROM {dispatch} d WHERE d.outbox_id=o.id){topic_predicate}"
            ),
            Params::Positional(params),
        )
        .await
        .map_err(db)?;
        let removed: Option<i64> = tx.query_first("SELECT ROW_COUNT()").await.map_err(db)?;
        if removed != Some(old.len() as i64) {
            return Err(Error::Database("outbox retention lost locked candidate".into()));
        }
        Ok(old.len() as u64)
    }

    /// Dispatch up to `limit` pending rows of `topic`. `make_run` builds the job for a row; if it fails for any row the whole batch
    /// is rolled back (nothing dispatched, every row stays pending) and its error is returned. Returns the number dispatched.
    pub async fn relay_once<F, E>(&self, conn: &mut Conn, topic: &str, limit: u32, make_run: F) -> Result<usize, RelayError<E>>
    where
        F: Fn(&OutboxEvent) -> Result<NewRun, E>,
    {
        let (outbox, dispatch) = (format!("`{}`.`aip_outbox`", self.schema), format!("`{}`.`aip_outbox_dispatch`", self.schema));
        // MariaDB has no `OF <table>`: there the lock covers the one table the statement reads rows from for update.
        let locking = if self.jobs.is_mariadb() { "FOR UPDATE SKIP LOCKED" } else { "FOR UPDATE OF o SKIP LOCKED" };
        conn.query_drop("SET SESSION time_zone = '+00:00'").await.map_err(|e| RelayError::Store(db(e)))?;
        let mut options = TxOpts::default();
        options.with_isolation_level(IsolationLevel::ReadCommitted);
        let mut tx = conn.start_transaction(options).await.map_err(|e| RelayError::Store(db(e)))?;
        let rows: Vec<Row> = tx
            .exec(
                format!(
                    "SELECT o.id, o.source, o.source_id, o.recipient_id, DATE_FORMAT(o.created_at, '%Y-%m-%dT%H:%i:%s.%fZ'), \
                       CAST(TIMESTAMPDIFF(MICROSECOND, '1970-01-01 00:00:00', o.created_at) AS SIGNED) \
                     FROM {outbox} o WHERE o.topic = ? AND CAST(o.topic AS BINARY)=CAST(? AS BINARY) AND NOT EXISTS (SELECT 1 FROM {dispatch} d WHERE d.outbox_id = o.id AND d.outbox_created_at = o.created_at) \
                     ORDER BY o.id LIMIT {limit} {locking}"
                ),
                (topic, topic),
            )
            .await
            .map_err(|e| RelayError::Store(db(e)))?;
        let mut dispatched = 0;
        for row in &rows {
            let event = OutboxEvent {
                id: text(row.as_ref(0)).and_then(|id| id.parse().ok()).ok_or_else(|| RelayError::Store(Error::Database("outbox id".into())))?,
                topic: topic.to_string(),
                source: text(row.as_ref(1)).ok_or_else(|| RelayError::Store(Error::Database("outbox source".into())))?,
                source_id: text(row.as_ref(2)),
                recipient_id: text(row.as_ref(3)),
                created_at: text(row.as_ref(4)).ok_or_else(|| RelayError::Store(Error::Database("outbox timestamp".into())))?,
                created_us: text(row.as_ref(5))
                    .and_then(|us| us.parse().ok())
                    .ok_or_else(|| RelayError::Store(Error::Database("outbox epoch".into())))?,
            };
            let new = make_run(&event).map_err(RelayError::Rejected)?;
            let run = self.jobs.enqueue(&mut tx, new).await.map_err(RelayError::Store)?;
            // Another relay can commit a row's receipt after this statement's snapshot and before its lock, so the row comes back
            // here although it was dispatched. The deterministic job key already converged on that relay's run, so the receipt
            // is a no-op and the row does not count as dispatched by this batch.
            let inserted = match tx
                .exec_drop(
                    format!("INSERT INTO {dispatch} (outbox_id, outbox_created_at, job_id) VALUES (?, ?, ?)"),
                    (event.id, event.created_at.replace('T', " ").trim_end_matches('Z'), run.id.as_str()),
                )
                .await
            {
                Ok(()) => 1,
                Err(mysql_async::Error::Server(error)) if error.code == 1062 => 0,
                Err(error) => return Err(RelayError::Store(db(error))),
            };
            // Existing schemas have a unique outbox_id, not a composite primary key.
            // A reused id with another creation time (or a conflicting job receipt) must
            // fail closed, never silently acknowledge a new row or leave an orphan job.
            let receipt: Option<String> = tx
                .exec_first(
                    format!(
                        "SELECT job_id FROM {dispatch} WHERE outbox_id=? AND TIMESTAMPDIFF(MICROSECOND, '1970-01-01 00:00:00', outbox_created_at)=?"
                    ),
                    (event.id, event.created_us),
                )
                .await
                .map_err(|e| RelayError::Store(db(e)))?;
            if receipt.as_deref() != Some(run.id.as_str()) {
                return Err(RelayError::Store(Error::IdempotencyConflict));
            }
            dispatched += inserted;
        }
        tx.commit().await.map_err(|e| RelayError::Store(db(e)))?;
        Ok(dispatched)
    }
}

/// Why a relay batch did not complete. Either way the batch left nothing behind.
#[derive(Debug, PartialEq)]
pub enum RelayError<E> {
    /// The caller's `make_run` refused a row.
    Rejected(E),
    /// The database failed.
    Store(Error),
}
