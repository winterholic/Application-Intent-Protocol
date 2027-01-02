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

    /// Evaluate UTC_TIMESTAMP in the next statement after obtaining the row
    /// lock, not at the start of a statement that might wait past expiry.
    async fn lock_attempt(&self, tx: &mut mysql_async::Transaction<'_>, handle: &str) -> Result<bool, StoreError> {
        // Follow file deletion's parent-before-cascade lock order.
        let file: Option<String> =
            tx.exec_first(format!("SELECT handle FROM {} WHERE handle = ? FOR UPDATE", self.files), (handle,)).await.map_err(storage)?;
        if file.is_none() {
            return Ok(false);
        }
        let scan: Option<String> =
            tx.exec_first(format!("SELECT handle FROM {} WHERE handle = ? FOR UPDATE", self.scans), (handle,)).await.map_err(storage)?;
        Ok(scan.is_some())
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
            let due: Vec<(String, i32, i64)> = tx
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
                let attempts = attempts.checked_add(1).filter(|number| *number > 0).ok_or(StoreError::Unavailable)? as u32;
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
                claimed.push(Claimed { handle, bytes, attempts, age_seconds: age });
            }
            tx.commit().await.map_err(storage)?;
            Ok(claimed)
        }))
    }

    fn finish<'a>(&'a self, handle: &'a Uuid, attempts: u32, accepted: bool, reason: &'a str) -> StoreFuture<'a, bool> {
        Box::pin(within(async move {
            let attempts = i32::try_from(attempts).ok().filter(|number| *number > 0).ok_or(StoreError::Unavailable)?;
            let mut conn = self.conn().await?;
            let mut tx = conn.start_transaction(read_committed()).await.map_err(storage)?;
            let handle = handle.to_string();
            if !self.lock_attempt(&mut tx, &handle).await? {
                tx.commit().await.map_err(storage)?;
                return Ok(false);
            }
            let state = if accepted { "ACCEPTED" } else { "REJECTED" };
            tx.exec_drop(
                format!(
                    "UPDATE {} SET state = ?, reason = ?, lease_until = NULL, scanned_at = UTC_TIMESTAMP(6) \
                     WHERE handle = ? AND state = 'PENDING' AND attempts = ? AND lease_until > UTC_TIMESTAMP(6)",
                    self.scans
                ),
                (state, reason, &handle, attempts),
            )
            .await
            .map_err(storage)?;
            let changed: Option<u64> = tx.query_first("SELECT ROW_COUNT()").await.map_err(storage)?;
            let done = changed == Some(1);
            if done && !accepted {
                // The bytes of a rejected file are not kept.
                tx.exec_drop(format!("UPDATE {} SET content = '' WHERE handle = ?", self.files), (&handle,)).await.map_err(storage)?;
            }
            tx.commit().await.map_err(storage)?;
            Ok(done)
        }))
    }

    fn defer<'a>(&'a self, handle: &'a Uuid, attempts: u32, retry_in: Duration) -> StoreFuture<'a, bool> {
        Box::pin(within(async move {
            let attempts = i32::try_from(attempts).ok().filter(|number| *number > 0).ok_or(StoreError::Unavailable)?;
            let mut conn = self.conn().await?;
            let mut tx = conn.start_transaction(read_committed()).await.map_err(storage)?;
            let handle = handle.to_string();
            if !self.lock_attempt(&mut tx, &handle).await? {
                tx.commit().await.map_err(storage)?;
                return Ok(false);
            }
            tx.exec_drop(
                format!(
                    "UPDATE {} SET lease_until = NULL, next_attempt_at = DATE_ADD(UTC_TIMESTAMP(6), INTERVAL ? SECOND) \
                     WHERE handle = ? AND state = 'PENDING' AND attempts = ? AND lease_until > UTC_TIMESTAMP(6)",
                    self.scans
                ),
                (retry_in.as_secs(), &handle, attempts),
            )
            .await
            .map_err(storage)?;
            let changed: Option<u64> = tx.query_first("SELECT ROW_COUNT()").await.map_err(storage)?;
            tx.commit().await.map_err(storage)?;
            Ok(changed == Some(1))
        }))
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::mysql_files::{MysqlFileStore as Files, file_scan_ddl, file_store_ddl};
    use aip_execution::files::Error as FileError;

    struct Cleanup {
        url: String,
        schema: String,
    }
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let (url, schema) = (self.url.clone(), self.schema.clone());
            let cleanup = std::thread::spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
                runtime.block_on(async move {
                    if let Ok(driver) = MysqlDriver::from_url(&url) {
                        if let Ok(mut conn) = driver.get_conn_with_timeout().await {
                            let _ = conn.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await;
                        }
                    }
                });
            });
            let _ = cleanup.join();
        }
    }

    #[tokio::test]
    #[ignore = "requires a disposable MySQL 8.4/MariaDB URL in AIP_TEST_MYSQL_URL"]
    async fn stale_or_expired_scan_attempts_cannot_settle_or_defer_mysql_files() {
        let url = std::env::var("AIP_TEST_MYSQL_URL").expect("set the run-owned MySQL URL");
        aip_test_support::validate_mysql_admin_url(&url).expect("explicit dedicated endpoint");
        let schema = format!("aip_scan_fence_{}", Uuid::new_v4().simple());
        let driver = MysqlDriver::from_url(&url).unwrap();
        let mut db = driver.get_conn_with_timeout().await.unwrap();
        db.query_drop(format!("CREATE DATABASE `{schema}`")).await.unwrap();
        let _cleanup = Cleanup { url: url.clone(), schema: schema.clone() };
        db.query_drop(file_store_ddl(&schema)).await.unwrap();
        db.query_drop(file_scan_ddl(&schema)).await.unwrap();
        let files = Files::new(&schema).unwrap().with_scans(true);
        let scan_driver = MysqlDriver::from_url(&url).unwrap();
        let a = MysqlFileScanStore::new(scan_driver.clone(), &schema).unwrap();
        let b = MysqlFileScanStore::new(scan_driver, &schema).unwrap();
        let lease = Duration::from_secs(120);
        let retry = Duration::from_secs(60);
        let file = files.put_scoped(&mut db, "owner", "uploads", "bad.txt", "text/plain", b"payload", None, "").await.unwrap().handle;
        assert_eq!(files.quarantine(&mut db, &file).await.unwrap(), "PENDING");
        let first = a.claim(1, lease).await.unwrap().pop().unwrap();
        assert_eq!((first.handle, first.attempts), (file, 1));
        assert!(b.claim(1, lease).await.unwrap().is_empty());
        db.exec_drop(
            format!("UPDATE `{schema}`.`aip_managed_file_scans` SET lease_until=DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE handle=?"),
            (file.to_string(),),
        )
        .await
        .unwrap();
        assert!(!a.finish(&file, first.attempts, true, "").await.unwrap());
        assert!(!a.defer(&file, first.attempts, retry).await.unwrap());
        let second = b.claim(1, lease).await.unwrap().pop().unwrap();
        assert_eq!((second.handle, second.attempts), (file, 2));
        assert!(!a.finish(&file, first.attempts, true, "").await.unwrap());
        assert!(!a.finish(&file, first.attempts, false, "infected").await.unwrap());
        assert!(!a.defer(&file, first.attempts, retry).await.unwrap());
        let row: (String, i32, bool, Vec<u8>) = db
            .exec_first(
                format!("SELECT q.state,q.attempts,q.lease_until>UTC_TIMESTAMP(6),f.content FROM `{schema}`.`aip_managed_file_scans` q JOIN `{schema}`.`aip_managed_files` f USING(handle) WHERE q.handle=?"),
                (file.to_string(),),
            )
            .await.unwrap().unwrap();
        assert_eq!(row, ("PENDING".into(), 2, true, b"payload".to_vec()));
        assert_eq!(files.get(&mut db, "owner", &file, None).await, Err(FileError::ScanPending));

        assert!(b.defer(&file, second.attempts, retry).await.unwrap());
        assert!(!b.finish(&file, second.attempts, true, "").await.unwrap());
        assert!(!b.defer(&file, second.attempts, retry).await.unwrap());
        assert!(a.claim(1, lease).await.unwrap().is_empty());
        db.exec_drop(
            format!("UPDATE `{schema}`.`aip_managed_file_scans` SET next_attempt_at=DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE handle=?"),
            (file.to_string(),),
        )
        .await
        .unwrap();
        let third = a.claim(1, lease).await.unwrap().pop().unwrap();
        assert_eq!(third.attempts, 3);
        assert!(!b.finish(&file, second.attempts, true, "").await.unwrap());
        assert!(a.finish(&file, third.attempts, false, "infected").await.unwrap());
        assert!(!a.finish(&file, third.attempts, true, "").await.unwrap());
        assert_eq!(files.get(&mut db, "owner", &file, None).await, Err(FileError::ScanRejected));
        assert!(files.get_any(&mut db, "owner", &file).await.unwrap().unwrap().bytes.is_empty());

        let clean = files.put_scoped(&mut db, "owner", "uploads", "clean.txt", "text/plain", b"clean", None, "").await.unwrap().handle;
        files.quarantine(&mut db, &clean).await.unwrap();
        let pending = a.claim(1, lease).await.unwrap().pop().unwrap();
        assert_eq!(pending.handle, clean);
        let mut hold = db.start_transaction(read_committed()).await.unwrap();
        hold.exec_drop(
            format!("UPDATE `{schema}`.`aip_managed_file_scans` SET lease_until=DATE_ADD(UTC_TIMESTAMP(6), INTERVAL 100000 MICROSECOND) WHERE handle=?"),
            (clean.to_string(),),
        )
        .await
        .unwrap();
        let settler = tokio::spawn({
            let a = a.clone();
            async move { a.finish(&clean, pending.attempts, true, "").await }
        });
        // The independent NOWAIT probe observes the file lock actually held
        // by the settler, while our scan-row lock prevents its verdict.
        let probe_driver = MysqlDriver::from_url(&url).unwrap();
        let mut probe = probe_driver.get_conn_with_timeout().await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let mut tx = probe.start_transaction(read_committed()).await.unwrap();
                let observed: Result<Option<String>, mysql_async::Error> = tx
                    .exec_first(
                        format!("SELECT handle FROM `{schema}`.`aip_managed_files` WHERE handle=? FOR UPDATE NOWAIT"),
                        (clean.to_string(),),
                    )
                    .await;
                tx.rollback().await.unwrap();
                match observed {
                    Err(mysql_async::Error::Server(error)) if matches!(error.code, 3572 | 1205) => break,
                    Ok(Some(_)) => tokio::time::sleep(Duration::from_millis(10)).await,
                    other => panic!("unexpected file lock probe: {other:?}"),
                }
            }
            loop {
                let expired: Option<bool> = hold
                    .exec_first(
                        format!("SELECT lease_until<=UTC_TIMESTAMP(6) FROM `{schema}`.`aip_managed_file_scans` WHERE handle=?"),
                        (clean.to_string(),),
                    )
                    .await
                    .unwrap();
                if expired == Some(true) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("observe actual lock contention and lease expiry");
        assert!(!settler.is_finished(), "the scan row remains locked");
        hold.commit().await.unwrap();
        assert!(!settler.await.unwrap().unwrap(), "the post-lock DB clock observes expiry");
        let current = b.claim(1, lease).await.unwrap().pop().unwrap();
        assert_eq!(current.attempts, 2);
        assert!(b.finish(&clean, current.attempts, true, "").await.unwrap());
        assert_eq!(files.get(&mut db, "owner", &clean, None).await.unwrap().unwrap().bytes, b"clean".to_vec());

        let removed = files.put_scoped(&mut db, "owner", "uploads", "removed.txt", "text/plain", b"removed", None, "").await.unwrap().handle;
        files.quarantine(&mut db, &removed).await.unwrap();
        let pending = a.claim(1, lease).await.unwrap().pop().unwrap();
        assert_eq!(pending.handle, removed);
        assert!(files.delete(&mut db, "owner", &removed).await.unwrap());
        assert!(!a.finish(&removed, pending.attempts, true, "").await.unwrap());
        assert!(!a.defer(&removed, pending.attempts, retry).await.unwrap());
        assert!(b.claim(1, lease).await.unwrap().is_empty());
        let orphan: Option<i64> = db
            .exec_first(format!("SELECT COUNT(*) FROM `{schema}`.`aip_managed_file_scans` WHERE handle=?"), (removed.to_string(),))
            .await.unwrap();
        assert_eq!(orphan, Some(0));
    }
}
