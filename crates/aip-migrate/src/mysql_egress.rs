//! MySQL 8.4 counters for the outbound rate limits of named HTTP integrations (HTTP-11): the PostgreSQL
//! `aip_rate_limits` contract (fixed windows on the database clock, every scope of a call admitted together or not at all)
//! over one InnoDB table, `aip_egress_limits`, so a limit holds across every server instance that shares the database.
//!
//! Every window is counted by one `INSERT ... ON DUPLICATE KEY UPDATE`, whose row lock serializes the instances. Scopes are
//! locked in sorted order, and a refused call rolls the whole transaction back, so a call that is not sent spends no quota.
use crate::mysql_driver::MysqlDriver;
use aip_execution::egress::{EgressDecision, EgressFuture, EgressLimiter, EgressScope, EgressUnavailable};
use mysql_async::TxOpts;
use mysql_async::prelude::Queryable;
use std::time::Duration;

/// The whole decision must fit in this; a slower database is treated as unavailable (fail closed).
const DECISION_BUDGET: Duration = Duration::from_secs(6);
/// Rows whose window has ended carry no state; reclaim a bounded batch on every check.
const RECLAIM_BATCH: u32 = 128;

/// AIP-owned additive infrastructure shared by bootstrap and adoption.
pub fn egress_limit_ddl(meta_schema: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS `{meta_schema}`.`aip_egress_limits` (\
           scope CHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL PRIMARY KEY, used BIGINT NOT NULL, reset_at DATETIME(6) NOT NULL, \
           KEY aip_egress_limits_expiry (reset_at), CONSTRAINT aip_egress_limits_used CHECK (used >= 0)) ENGINE=InnoDB"
    )
}

#[derive(Clone)]
pub struct MysqlEgressLimiter {
    driver: MysqlDriver,
    table: String,
}

impl MysqlEgressLimiter {
    pub fn new(driver: MysqlDriver, meta_schema: &str) -> Result<Self, &'static str> {
        let bytes = meta_schema.as_bytes();
        if bytes.len() > 63
            || !bytes.starts_with(b"aip_")
            || !bytes.get(4).is_some_and(u8::is_ascii_lowercase)
            || !bytes[5..].iter().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_')
        {
            return Err("invalid egress limiter schema");
        }
        Ok(Self { driver, table: format!("`{meta_schema}`.`aip_egress_limits`") })
    }

    /// Startup check for a service that declares outbound limits: the table exists, is InnoDB and has the expected columns.
    pub async fn check_storage(&self) -> Result<(), &'static str> {
        let mut conn = self.driver.get_conn_with_timeout().await.map_err(|_| "egress limiter storage unavailable")?;
        let _: Vec<mysql_async::Row> =
            conn.query(format!("SELECT scope,used,reset_at FROM {} WHERE 1=0", self.table)).await.map_err(|_| "egress limiter table missing")?;
        Ok(())
    }

    async fn decide(&self, scopes: &[EgressScope]) -> Result<EgressDecision, EgressUnavailable> {
        let mut ordered: Vec<&EgressScope> = scopes.iter().collect();
        ordered.sort_by(|left, right| left.key.cmp(&right.key));
        if ordered.is_empty() || ordered.len() > 8 || ordered.windows(2).any(|pair| pair[0].key == pair[1].key) {
            return Err(EgressUnavailable);
        }
        if ordered.iter().any(|scope| !scope.window.is_valid() || scope.key.len() != 64 || !scope.key.bytes().all(|byte| byte.is_ascii_hexdigit())) {
            return Err(EgressUnavailable);
        }
        let mut conn = self.driver.get_conn_with_timeout().await.map_err(|_| EgressUnavailable)?;
        // Ended windows go in their own statement, outside the counting transaction, so a reclaim never holds a count's lock.
        conn.query_drop("SET SESSION time_zone='+00:00', SESSION innodb_lock_wait_timeout=2, SESSION max_execution_time=5000")
            .await
            .map_err(|_| EgressUnavailable)?;
        conn.query_drop(format!("DELETE FROM {} WHERE reset_at<UTC_TIMESTAMP(6) ORDER BY reset_at LIMIT {RECLAIM_BATCH}", self.table))
            .await
            .map_err(|_| EgressUnavailable)?;
        // READ COMMITTED: counting needs the row lock of the scope, not the gap locks of REPEATABLE READ.
        let mut tx = conn
            .start_transaction(TxOpts::default().with_isolation_level(Some(mysql_async::IsolationLevel::ReadCommitted)).clone())
            .await
            .map_err(|_| EgressUnavailable)?;
        let mut limited: Option<u64> = None;
        for scope in ordered {
            let window_us = i64::try_from(scope.window.window.as_micros()).map_err(|_| EgressUnavailable)?;
            // `used` is assigned before `reset_at`, so both read the previous reset_at: a window that ended starts again at 1.
            tx.exec_drop(
                format!(
                    "INSERT INTO {t}(scope,used,reset_at) VALUES(?,1,DATE_ADD(UTC_TIMESTAMP(6),INTERVAL ? MICROSECOND)) \
                     ON DUPLICATE KEY UPDATE used=IF(reset_at<=UTC_TIMESTAMP(6),1,used+1), \
                     reset_at=IF(reset_at<=UTC_TIMESTAMP(6),DATE_ADD(UTC_TIMESTAMP(6),INTERVAL ? MICROSECOND),reset_at)",
                    t = self.table
                ),
                (&scope.key, window_us, window_us),
            )
            .await
            .map_err(|_| EgressUnavailable)?;
            let row: Option<(i64, i64)> = tx
                .exec_first(
                    format!(
                        "SELECT CAST(used AS SIGNED), CAST(GREATEST(1,CEIL(TIMESTAMPDIFF(MICROSECOND,UTC_TIMESTAMP(6),reset_at)/1000)) AS SIGNED) \
                         FROM {} WHERE scope=?",
                        self.table
                    ),
                    (&scope.key,),
                )
                .await
                .map_err(|_| EgressUnavailable)?;
            let (used, retry_ms) = row.ok_or(EgressUnavailable)?;
            if used > i64::from(scope.window.limit) {
                let retry = retry_ms.max(1) as u64;
                limited = Some(limited.map_or(retry, |current| current.max(retry)));
            }
        }
        match limited {
            Some(retry_after_ms) => {
                // The refused call is not sent, so nothing it counted may stay counted.
                tx.rollback().await.map_err(|_| EgressUnavailable)?;
                Ok(EgressDecision::Limited { retry_after_ms })
            }
            None => {
                tx.commit().await.map_err(|_| EgressUnavailable)?;
                Ok(EgressDecision::Allowed)
            }
        }
    }
}

impl EgressLimiter for MysqlEgressLimiter {
    fn admit<'a>(&'a self, scopes: &'a [EgressScope]) -> EgressFuture<'a> {
        Box::pin(async move { tokio::time::timeout(DECISION_BUDGET, self.decide(scopes)).await.map_err(|_| EgressUnavailable)? })
    }
}
