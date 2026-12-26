//! MySQL 8.4 side of the managed-file quarantine (RT-05): the scan worker's claim, verdict and retry statements over
//! `aip_managed_file_scans`. Rows are claimed with `FOR UPDATE SKIP LOCKED` and a lease, so any number of server instances share
//! the work and a crashed instance's rows become due again when its lease ends.
use crate::mysql_driver::MysqlDriver;
use aip_execution::file_scan::{Claimed, ScanStore, StoreError, StoreFuture};
use mysql_async::TxOpts;
use mysql_async::prelude::Queryable;
use std::time::Duration;
use uuid::Uuid;

const BUDGET: Duration = Duration::from_secs(20);

#[derive(Clone)]
pub struct MysqlFileScanStore {
    driver: MysqlDriver,
    files: String,
    scans: String,
}

impl MysqlFileScanStore {
    pub fn new(driver: MysqlDriver, meta_schema: &str) -> Result<Self, &'static str> {
        let bytes = meta_schema.as_bytes();
        if bytes.len() > 63
            || !bytes.starts_with(b"aip_")
            || !bytes.get(4).is_some_and(u8::is_ascii_lowercase)
            || !bytes[5..].iter().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_')
        {
            return Err("invalid file scan schema");
        }
        Ok(Self {
            driver,
            files: format!("`{meta_schema}`.`aip_managed_files`"),
            scans: format!("`{meta_schema}`.`{}`", crate::mysql_files::SCAN_TABLE),
        })
    }

    /// Startup check: the quarantine table exists with the expected columns.
    pub async fn check_storage(&self) -> Result<(), &'static str> {
        let mut conn = self.driver.get_conn_with_timeout().await.map_err(|_| "file scan storage unavailable")?;
        let _: Vec<mysql_async::Row> = conn
            .query(format!("SELECT handle,state,reason,attempts,next_attempt_at,lease_until,created_at,scanned_at FROM {} WHERE 1=0", self.scans))
            .await
            .map_err(|_| "file scan table missing")?;
        Ok(())
    }

    async fn conn(&self) -> Result<mysql_async::Conn, StoreError> {
        let mut conn = self.driver.get_conn_with_timeout().await.map_err(|_| StoreError::Unavailable)?;
        conn.query_drop("SET SESSION time_zone='+00:00', SESSION innodb_lock_wait_timeout=5, SESSION max_execution_time=15000")
            .await
            .map_err(|_| StoreError::Unavailable)?;
        Ok(conn)
    }
}

fn read_committed() -> TxOpts {
    TxOpts::default().with_isolation_level(Some(mysql_async::IsolationLevel::ReadCommitted)).clone()
}

async fn within<T>(work: impl std::future::Future<Output = Result<T, StoreError>>) -> Result<T, StoreError> {
    tokio::time::timeout(BUDGET, work).await.map_err(|_| StoreError::Unavailable)?
}

fn storage<T>(_: T) -> StoreError {
    StoreError::Unavailable
}

impl ScanStore for MysqlFileScanStore {
    fn claim(&self, limit: usize, lease: Duration) -> StoreFuture<'_, Vec<Claimed>> {
        Box::pin(within(async move {
            let mut conn = self.conn().await?;
            let mut tx = conn.start_transaction(read_committed()).await.map_err(storage)?;
            // A scan row whose file was deleted is cascaded away by the foreign key, so nothing orphaned is left to clean up.
            let due: Vec<(String, u32, i64)> = tx
                .exec(
                    format!(
                        "SELECT handle, attempts, CAST(TIMESTAMPDIFF(SECOND, created_at, UTC_TIMESTAMP(6)) AS SIGNED) FROM {} \
                         WHERE state = 'PENDING' AND next_attempt_at <= UTC_TIMESTAMP(6) AND (lease_until IS NULL OR lease_until < UTC_TIMESTAMP(6)) \
                         ORDER BY next_attempt_at LIMIT {limit} FOR UPDATE SKIP LOCKED",
                        self.scans
                    ),
                    (),
                )
                .await
                .map_err(storage)?;
            let mut claimed = Vec::new();
            for (handle, attempts, age) in due {
                tx.exec_drop(
                    format!(
                        "UPDATE {} SET attempts = attempts + 1, lease_until = DATE_ADD(UTC_TIMESTAMP(6), INTERVAL ? SECOND) WHERE handle = ?",
                        self.scans
                    ),
                    (lease.as_secs(), &handle),
                )
                .await
                .map_err(storage)?;
                let bytes: Option<Vec<u8>> =
                    tx.exec_first(format!("SELECT content FROM {} WHERE handle = ?", self.files), (&handle,)).await.map_err(storage)?;
                let (Some(bytes), Ok(handle)) = (bytes, Uuid::parse_str(&handle)) else { continue };
                claimed.push(Claimed { handle, bytes, attempts: attempts + 1, age_seconds: age });
            }
            tx.commit().await.map_err(storage)?;
            Ok(claimed)
        }))
    }

    fn finish<'a>(&'a self, handle: &'a Uuid, accepted: bool, reason: &'a str) -> StoreFuture<'a, bool> {
        Box::pin(within(async move {
            let mut conn = self.conn().await?;
            let mut tx = conn.start_transaction(read_committed()).await.map_err(storage)?;
            let state = if accepted { "ACCEPTED" } else { "REJECTED" };
            tx.exec_drop(
                format!(
                    "UPDATE {} SET state = ?, reason = ?, lease_until = NULL, scanned_at = UTC_TIMESTAMP(6) WHERE handle = ? AND state = 'PENDING'",
                    self.scans
                ),
                (state, reason, handle.to_string()),
            )
            .await
            .map_err(storage)?;
            let changed: Option<u64> = tx.query_first("SELECT ROW_COUNT()").await.map_err(storage)?;
            let done = changed == Some(1);
            if done && !accepted {
                // The bytes of a rejected file are not kept.
                tx.exec_drop(format!("UPDATE {} SET content = '' WHERE handle = ?", self.files), (handle.to_string(),)).await.map_err(storage)?;
            }
            tx.commit().await.map_err(storage)?;
            Ok(done)
        }))
    }

    fn defer<'a>(&'a self, handle: &'a Uuid, retry_in: Duration) -> StoreFuture<'a, ()> {
        Box::pin(within(async move {
            let mut conn = self.conn().await?;
            conn.exec_drop(
                format!(
                    "UPDATE {} SET lease_until = NULL, next_attempt_at = DATE_ADD(UTC_TIMESTAMP(6), INTERVAL ? SECOND) WHERE handle = ? AND state = 'PENDING'",
                    self.scans
                ),
                (retry_in.as_secs(), handle.to_string()),
            )
            .await
            .map_err(storage)?;
            Ok(())
        }))
    }
}
