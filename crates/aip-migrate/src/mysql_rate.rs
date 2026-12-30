//! MySQL 8.4 counters for the inbound request limits (SEC-12): the same sliding window as the PostgreSQL `aip_rate_limits`, over
//! one InnoDB table, so a limit holds across every server instance that shares the database.
//!
//! The arithmetic is `aip_execution::rate_limit::SlidingWindow`, the very code the PostgreSQL store runs; this module only
//! supplies the transaction: scopes locked in sorted key order (`SELECT ... FOR UPDATE`), the database clock read after the lock is
//! held, every scope admitted or none (a refused call rolls the whole transaction back, so it spends nothing).
use crate::mysql_driver::MysqlDriver;
use aip_execution::rate_limit::{Decision, RateStore, SlidingWindow, Spend, Verdict, keyed_scopes};
use mysql_async::TxOpts;
use mysql_async::prelude::Queryable;
use std::{future::Future, pin::Pin, time::Duration};

/// Scopes kept; beyond it the ones that expire soonest are evicted (a soft bound: concurrent first hits may overshoot it by their
/// number, where PostgreSQL serializes them with an advisory lock).
const MAX_SCOPES: i64 = 100_000;
/// Rows whose state has aged out carry nothing; reclaim a bounded batch on every check.
const RECLAIM_BATCH: u32 = 128;
/// The whole decision must fit in this; a slower database is treated as unavailable (fail closed).
const DECISION_BUDGET: Duration = Duration::from_secs(6);

/// AIP-owned additive infrastructure shared by bootstrap and adoption.
pub fn rate_limit_ddl(meta_schema: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS `{meta_schema}`.`aip_rate_limits` (\
           scope CHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL PRIMARY KEY, used BIGINT NOT NULL, reset_at DATETIME(6) NOT NULL, \
           head BIGINT NULL, bucket_ms BIGINT NULL, counts VARCHAR(255) CHARACTER SET ascii COLLATE ascii_bin NULL, \
           KEY aip_rate_limits_expiry (reset_at), CONSTRAINT aip_rate_limits_used CHECK (used >= 0)) ENGINE=InnoDB"
    )
}

/// `(head, bucket_ms, counts, used)` as stored; the first three are NULL on a row written before the sliding window.
type StoredRow = (Option<i64>, Option<i64>, Option<String>, i64);

#[derive(Clone)]
pub struct MysqlRateStore {
    driver: MysqlDriver,
    table: String,
}

impl MysqlRateStore {
    pub fn new(driver: MysqlDriver, meta_schema: &str) -> Result<Self, &'static str> {
        let bytes = meta_schema.as_bytes();
        if bytes.len() > 63
            || !bytes.starts_with(b"aip_")
            || !bytes.get(4).is_some_and(u8::is_ascii_lowercase)
            || !bytes[5..].iter().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_')
        {
            return Err("invalid rate limiter schema");
        }
        Ok(Self { driver, table: format!("`{meta_schema}`.`aip_rate_limits`") })
    }

    /// Startup check: the table exists with the sliding-window columns. A deployment adopted by an earlier release gains it by
    /// running `adopt-external --apply` again with the migration account.
    pub async fn check_storage(&self) -> Result<(), &'static str> {
        let mut conn = self.driver.get_conn_with_timeout().await.map_err(|_| "rate limiter storage unavailable")?;
        let _: Vec<mysql_async::Row> = conn
            .query(format!("SELECT scope,used,reset_at,head,bucket_ms,counts FROM {} WHERE 1=0", self.table))
            .await
            .map_err(|_| "rate limiter table missing")?;
        Ok(())
    }

    async fn decide(&self, scopes: &[Spend<'_>]) -> Result<Decision, String> {
        let keyed = keyed_scopes(scopes)?;
        let unavailable = |_| "rate storage unavailable".to_owned();
        let mut conn = self.driver.get_conn_with_timeout().await.map_err(|_| "rate storage unavailable".to_owned())?;
        conn.query_drop("SET SESSION time_zone='+00:00', SESSION innodb_lock_wait_timeout=2, SESSION max_execution_time=5000")
            .await
            .map_err(unavailable)?;
        // Aged-out rows go in their own statement, outside the counting transaction, so a reclaim never holds a count's lock.
        conn.query_drop(format!("DELETE FROM {} WHERE reset_at<UTC_TIMESTAMP(6) ORDER BY reset_at LIMIT {RECLAIM_BATCH}", self.table))
            .await
            .map_err(unavailable)?;
        // READ COMMITTED: counting needs the row lock of the scope, not the gap locks of REPEATABLE READ.
        let mut tx = conn
            .start_transaction(TxOpts::default().with_isolation_level(Some(mysql_async::IsolationLevel::ReadCommitted)).clone())
            .await
            .map_err(unavailable)?;
        let mut limited: Option<u64> = None;
        for (scope, policy, weight) in &keyed {
            if *weight > policy.limit {
                let window = policy.window.as_millis() as u64;
                limited = Some(limited.map_or(window, |current| current.max(window)));
                continue;
            }
            // Create the row if it is new (an already-expired placeholder), then lock it. The placeholder rolls back with a refusal.
            let exists: Option<i64> =
                tx.exec_first(format!("SELECT 1 FROM {} WHERE scope=? FOR UPDATE", self.table), (scope,)).await.map_err(unavailable)?;
            if exists.is_none() {
                let count: Option<i64> = tx.query_first(format!("SELECT COUNT(*) FROM {}", self.table)).await.map_err(unavailable)?;
                if count.unwrap_or(0) >= MAX_SCOPES {
                    tx.query_drop(format!("DELETE FROM {} ORDER BY reset_at LIMIT {RECLAIM_BATCH}", self.table)).await.map_err(unavailable)?;
                }
                // ON DUPLICATE KEY UPDATE takes the row's exclusive lock at once. INSERT IGNORE would take a shared lock first, and
                // racing first hits would then deadlock upgrading it.
                tx.exec_drop(
                    format!("INSERT INTO {t}(scope,used,reset_at) VALUES(?,0,UTC_TIMESTAMP(6)) ON DUPLICATE KEY UPDATE scope=scope", t = self.table),
                    (scope,),
                )
                .await
                .map_err(unavailable)?;
            }
            // The row is locked, so the clock read here is not older than what any earlier holder of the lock wrote.
            let now_ms: i64 = tx
                .query_first("SELECT CAST(ROUND(UNIX_TIMESTAMP(NOW(6))*1000) AS SIGNED)")
                .await
                .map_err(unavailable)?
                .ok_or("rate storage unavailable")?;
            let row: Option<StoredRow> = tx
                .exec_first(
                    format!("SELECT head,bucket_ms,counts,CAST(ROUND(UNIX_TIMESTAMP(reset_at)*1000) AS SIGNED) FROM {} WHERE scope=?", self.table),
                    (scope,),
                )
                .await
                .map_err(unavailable)?;
            let stored = row.and_then(|(head, bucket_ms, counts, expires)| {
                if expires <= now_ms {
                    return None;
                }
                SlidingWindow::parse(bucket_ms?, head?, &counts?)
            });
            match SlidingWindow::admit(stored, now_ms, *policy, *weight) {
                Verdict::Allowed(state) => {
                    // DATE_ADD from the epoch keeps the value independent of the session zone and exact to the microsecond.
                    tx.exec_drop(
                        format!(
                            "UPDATE {} SET used=?, reset_at=DATE_ADD('1970-01-01 00:00:00.000000', INTERVAL ? MICROSECOND), head=?, bucket_ms=?, counts=? WHERE scope=?",
                            self.table
                        ),
                        (state.total() as i64, state.expires_at_ms() * 1000, state.head, state.bucket_ms, state.encode(), scope),
                    )
                    .await
                    .map_err(unavailable)?;
                }
                Verdict::Limited { retry_after_ms } => limited = Some(limited.map_or(retry_after_ms, |current| current.max(retry_after_ms))),
            }
        }
        match limited {
            Some(retry_after_ms) => {
                // Nothing may stay counted for a refused call.
                tx.rollback().await.map_err(unavailable)?;
                Ok(Decision::Limited { retry_after_ms })
            }
            None => {
                tx.commit().await.map_err(unavailable)?;
                Ok(Decision::Allowed)
            }
        }
    }
}

impl RateStore for MysqlRateStore {
    fn check_weighted<'a>(
        &'a self,
        scopes: &'a [Spend<'a>],
        deadline: tokio::time::Instant,
    ) -> Pin<Box<dyn Future<Output = Result<Decision, String>> + Send + 'a>> {
        Box::pin(async move {
            let budget = DECISION_BUDGET.min(deadline.saturating_duration_since(tokio::time::Instant::now()));
            tokio::time::timeout(budget, self.decide(scopes)).await.map_err(|_| "rate storage unavailable".to_owned())?
        })
    }
}
