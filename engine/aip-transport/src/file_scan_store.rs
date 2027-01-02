//! PostgreSQL side of the managed-file quarantine (RT-05): the scan worker's claim, verdict and retry statements over
//! `<schema>.aip_file_scans`. Rows are claimed with `FOR UPDATE SKIP LOCKED` and a lease, so every server instance shares the
//! work, and a crashed instance's rows become due again when its lease ends.
use crate::pool::ConnectionPool;
use aip_execution::file_scan::{Claimed, ScanStore, StoreError, StoreFuture};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;
use uuid::Uuid;

const BUDGET: Duration = Duration::from_secs(20);

pub struct PgFileScanStore {
    pool: Arc<ConnectionPool>,
    files: String,
    scans: String,
}

impl PgFileScanStore {
    pub fn new(pool: Arc<ConnectionPool>, schema: &str) -> Result<Self, &'static str> {
        if !schema.starts_with("aip_") || !schema.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_') {
            return Err("invalid file scan schema");
        }
        Ok(Self { pool, files: format!("{schema}.aip_files"), scans: format!("{schema}.{}", aip_execution::file_scan::TABLE) })
    }

    async fn with_connection<T, F, Fut>(&self, work: F) -> Result<T, StoreError>
    where
        F: FnOnce(crate::pool::PooledConnection) -> Fut,
        Fut: std::future::Future<Output = Result<T, StoreError>>,
    {
        let deadline = Instant::now() + BUDGET;
        tokio::time::timeout_at(deadline, async {
            let db = self.pool.acquire_until(deadline).await.map_err(|_| StoreError::Unavailable)?;
            work(db).await
        })
        .await
        .map_err(|_| StoreError::Unavailable)?
    }

    /// Acquire the row lock before evaluating the DB clock in the settlement
    /// statement. A lock wait must not let a pre-wait timestamp admit an
    /// already-expired lease.
    async fn lock_attempt(&self, tx: &tokio_postgres::Transaction<'_>, handle: &Uuid) -> Result<bool, StoreError> {
        // Lock the file first, as deletion/cascade does in the relational
        // adapter. An already-deleted file cannot acquire a scan outcome.
        if tx.query_opt(&format!("SELECT handle FROM {} WHERE handle = $1 FOR UPDATE", self.files), &[handle]).await.map_err(storage)?.is_none() {
            return Ok(false);
        }
        Ok(tx.query_opt(&format!("SELECT handle FROM {} WHERE handle = $1 FOR UPDATE", self.scans), &[handle]).await.map_err(storage)?.is_some())
    }
}

fn storage<T>(_: T) -> StoreError {
    StoreError::Unavailable
}

impl ScanStore for PgFileScanStore {
    fn claim(&self, limit: usize, lease: Duration) -> StoreFuture<'_, Vec<Claimed>> {
        Box::pin(self.with_connection(move |mut db| async move {
            let tx = db.transaction().await.map_err(storage)?;
            // A deleted file leaves its scan row behind (no foreign key, the quarantine table is additive); it is never claimed
            // because the claim joins the file, and this pass removes it.
            tx.execute(
                &format!("DELETE FROM {scans} q WHERE NOT EXISTS (SELECT 1 FROM {files} f WHERE f.handle = q.handle)", scans = self.scans, files = self.files),
                &[],
            )
            .await
            .map_err(storage)?;
            let rows = tx
                .query(
                    &format!(
                        "WITH due AS (SELECT q.handle FROM {scans} q WHERE q.state = 'PENDING' AND q.next_attempt_at <= clock_timestamp() \
                           AND (q.lease_until IS NULL OR q.lease_until < clock_timestamp()) ORDER BY q.next_attempt_at LIMIT $1 FOR UPDATE SKIP LOCKED) \
                         UPDATE {scans} q SET attempts = q.attempts + 1, lease_until = clock_timestamp() + ($2::bigint * interval '1 second') \
                         FROM due WHERE q.handle = due.handle \
                         RETURNING q.handle, q.attempts, floor(extract(epoch FROM clock_timestamp() - q.created_at))::bigint",
                        scans = self.scans
                    ),
                    &[&(limit as i64), &(lease.as_secs() as i64)],
                )
                .await
                .map_err(storage)?;
            let mut claimed = Vec::new();
            for row in rows {
                let handle: Uuid = row.try_get(0).map_err(storage)?;
                let attempts: i32 = row.try_get(1).map_err(storage)?;
                let age: i64 = row.try_get(2).map_err(storage)?;
                let bytes: Option<Vec<u8>> = tx
                    .query_opt(&format!("SELECT content FROM {} WHERE handle = $1", self.files), &[&handle])
                    .await
                    .map_err(storage)?
                    .map(|row| row.get(0));
                if let Some(bytes) = bytes {
                    let attempts = u32::try_from(attempts).ok().filter(|number| *number > 0).ok_or(StoreError::Unavailable)?;
                    claimed.push(Claimed { handle, bytes, attempts, age_seconds: age });
                }
            }
            tx.commit().await.map_err(storage)?;
            db.release().await.map_err(storage)?;
            Ok(claimed)
        }))
    }

    fn finish<'a>(&'a self, handle: &'a Uuid, attempts: u32, accepted: bool, reason: &'a str) -> StoreFuture<'a, bool> {
        Box::pin(self.with_connection(move |mut db| async move {
            let attempts = i32::try_from(attempts).ok().filter(|number| *number > 0).ok_or(StoreError::Unavailable)?;
            let tx = db.transaction().await.map_err(storage)?;
            if !self.lock_attempt(&tx, handle).await? {
                tx.commit().await.map_err(storage)?;
                db.release().await.map_err(storage)?;
                return Ok(false);
            }
            let state = if accepted { "ACCEPTED" } else { "REJECTED" };
            let changed = tx
                .execute(
                    &format!(
                        "UPDATE {} SET state = $2, reason = $3, lease_until = NULL, scanned_at = clock_timestamp() \
                         WHERE handle = $1 AND state = 'PENDING' AND attempts = $4 AND lease_until > clock_timestamp()",
                        self.scans
                    ),
                    &[handle, &state, &reason, &attempts],
                )
                .await
                .map_err(storage)?;
            if changed == 1 && !accepted {
                // The bytes of a rejected file are not kept.
                tx.execute(&format!("UPDATE {} SET content = ''::bytea WHERE handle = $1", self.files), &[handle]).await.map_err(storage)?;
            }
            tx.commit().await.map_err(storage)?;
            db.release().await.map_err(storage)?;
            Ok(changed == 1)
        }))
    }

    fn defer<'a>(&'a self, handle: &'a Uuid, attempts: u32, retry_in: Duration) -> StoreFuture<'a, bool> {
        Box::pin(self.with_connection(move |mut db| async move {
            let attempts = i32::try_from(attempts).ok().filter(|number| *number > 0).ok_or(StoreError::Unavailable)?;
            let tx = db.transaction().await.map_err(storage)?;
            if !self.lock_attempt(&tx, handle).await? {
                tx.commit().await.map_err(storage)?;
                db.release().await.map_err(storage)?;
                return Ok(false);
            }
            let changed = tx
                .execute(
                    &format!(
                        "UPDATE {} SET lease_until = NULL, next_attempt_at = clock_timestamp() + ($2::bigint * interval '1 second') \
                         WHERE handle = $1 AND state = 'PENDING' AND attempts = $3 AND lease_until > clock_timestamp()",
                        self.scans
                    ),
                    &[handle, &(retry_in.as_secs() as i64), &attempts],
                )
                .await
                .map_err(storage)?;
            tx.commit().await.map_err(storage)?;
            db.release().await.map_err(storage)?;
            Ok(changed == 1)
        }))
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::pool::PoolOptions;
    use aip_execution::files::{Error as FileError, Store as Files};

    struct Cleanup(String);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let schema = self.0.clone();
            let cleanup = std::thread::spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
                runtime.block_on(async move {
                    if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                        let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                    }
                });
            });
            let _ = cleanup.join();
        }
    }

    #[tokio::test]
    async fn stale_or_expired_scan_attempts_cannot_settle_or_defer_postgres_files() {
        let url = aip_test_support::test_database_url!();
        let schema = format!("aip_scan_fence_{}", Uuid::new_v4().simple());
        let mut db = spike_v2_read::connect_owned_with_url(url).await.unwrap();
        let files = Files::new(&schema).unwrap().with_scans(true);
        db.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        let _cleanup = Cleanup(schema.clone());
        db.batch_execute(&format!("{}; {}", files.ddl(), files.scan_ddl())).await.unwrap();
        let pool = Arc::new(ConnectionPool::new(url, PoolOptions::default()).unwrap());
        let a = Arc::new(PgFileScanStore::new(pool.clone(), &schema).unwrap());
        let b = PgFileScanStore::new(pool, &schema).unwrap();
        let lease = Duration::from_secs(120);
        let retry = Duration::from_secs(60);
        let file = files.put(&*db, "owner", "uploads", "bad.txt", "text/plain", b"payload", None).await.unwrap().handle;
        assert_eq!(files.quarantine(&*db, &file).await.unwrap(), "PENDING");
        let first = a.claim(1, lease).await.unwrap().pop().unwrap();
        assert_eq!((first.handle, first.attempts), (file, 1));
        assert!(b.claim(1, lease).await.unwrap().is_empty());
        db.execute(
            &format!("UPDATE {schema}.aip_file_scans SET lease_until=clock_timestamp()-interval '1 second' WHERE handle=$1"),
            &[&file],
        )
        .await
        .unwrap();
        assert!(!a.finish(&file, first.attempts, true, "").await.unwrap(), "expiry alone invalidates the attempt");
        assert!(!a.defer(&file, first.attempts, retry).await.unwrap());
        let second = b.claim(1, lease).await.unwrap().pop().unwrap();
        assert_eq!((second.handle, second.attempts), (file, 2));
        assert!(!a.finish(&file, first.attempts, true, "").await.unwrap());
        assert!(!a.finish(&file, first.attempts, false, "infected").await.unwrap());
        assert!(!a.defer(&file, first.attempts, retry).await.unwrap());
        let row = db
            .query_one(
                &format!("SELECT q.state,q.attempts,q.lease_until>clock_timestamp(),f.content FROM {schema}.aip_file_scans q JOIN {schema}.aip_files f USING(handle) WHERE q.handle=$1"),
                &[&file],
            )
            .await
            .unwrap();
        assert_eq!((row.get::<_, String>(0).as_str(), row.get::<_, i32>(1), row.get::<_, bool>(2), row.get::<_, Vec<u8>>(3)), ("PENDING", 2, true, b"payload".to_vec()));
        assert_eq!(files.get(&*db, "owner", &file).await, Err(FileError::ScanPending));

        assert!(b.defer(&file, second.attempts, retry).await.unwrap());
        assert!(!b.finish(&file, second.attempts, true, "").await.unwrap(), "same attempt without a live lease is stale");
        assert!(!b.defer(&file, second.attempts, retry).await.unwrap());
        assert!(a.claim(1, lease).await.unwrap().is_empty(), "the defer is respected");
        db.execute(
            &format!("UPDATE {schema}.aip_file_scans SET next_attempt_at=clock_timestamp()-interval '1 second' WHERE handle=$1"),
            &[&file],
        )
        .await
        .unwrap();
        let third = a.claim(1, lease).await.unwrap().pop().unwrap();
        assert_eq!(third.attempts, 3);
        assert!(!b.finish(&file, second.attempts, true, "").await.unwrap());
        assert!(a.finish(&file, third.attempts, false, "infected").await.unwrap());
        assert!(!a.finish(&file, third.attempts, true, "").await.unwrap());
        assert_eq!(files.get(&*db, "owner", &file).await, Err(FileError::ScanRejected));
        assert!(files.get_any(&*db, "owner", &file).await.unwrap().unwrap().bytes.is_empty());

        // A lock wait must not use a pre-wait clock when the worker settles.
        let clean = files.put(&*db, "owner", "uploads", "clean.txt", "text/plain", b"clean", None).await.unwrap().handle;
        files.quarantine(&*db, &clean).await.unwrap();
        let pending = a.claim(1, lease).await.unwrap().pop().unwrap();
        assert_eq!(pending.handle, clean);
        let hold = db.transaction().await.unwrap();
        hold.execute(
            &format!("UPDATE {schema}.aip_file_scans SET lease_until=clock_timestamp()+interval '100 milliseconds' WHERE handle=$1"),
            &[&clean],
        )
        .await
        .unwrap();
        let settler = tokio::spawn({
            let a = a.clone();
            async move { a.finish(&clean, pending.attempts, true, "").await }
        });
        // Observe the settler's actual file-row lock while this transaction
        // still holds the scan row. NOWAIT makes this a causal barrier, not
        // an assumption based on a task not having completed after a sleep.
        let mut probe = spike_v2_read::connect_owned_with_url(url).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let tx = probe.transaction().await.unwrap();
                let observed = tx
                    .query_one(&format!("SELECT handle FROM {schema}.aip_files WHERE handle=$1 FOR UPDATE NOWAIT"), &[&clean])
                    .await;
                tx.rollback().await.unwrap();
                match observed {
                    Err(error) if error.code() == Some(&tokio_postgres::error::SqlState::LOCK_NOT_AVAILABLE) => break,
                    Ok(_) => tokio::time::sleep(Duration::from_millis(10)).await,
                    Err(error) => panic!("unexpected file lock probe: {error:?}"),
                }
            }
            loop {
                let expired: bool = hold
                    .query_one(&format!("SELECT lease_until<=clock_timestamp() FROM {schema}.aip_file_scans WHERE handle=$1"), &[&clean])
                    .await
                    .unwrap()
                    .get(0);
                if expired {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("observe actual lock contention and lease expiry");
        assert!(!settler.is_finished(), "the scan row remains locked");
        hold.commit().await.unwrap();
        assert!(!settler.await.unwrap().unwrap(), "the acquired lease is now expired");
        let current = b.claim(1, lease).await.unwrap().pop().unwrap();
        assert_eq!(current.attempts, 2);
        assert!(b.finish(&clean, current.attempts, true, "").await.unwrap());
        assert_eq!(files.get(&*db, "owner", &clean).await.unwrap().unwrap().bytes, b"clean".to_vec());

        let removed = files.put(&*db, "owner", "uploads", "removed.txt", "text/plain", b"removed", None).await.unwrap().handle;
        files.quarantine(&*db, &removed).await.unwrap();
        let pending = a.claim(1, lease).await.unwrap().pop().unwrap();
        assert_eq!(pending.handle, removed);
        assert!(files.delete(&*db, "owner", &removed).await.unwrap());
        assert!(!a.finish(&removed, pending.attempts, true, "").await.unwrap());
        assert!(!a.defer(&removed, pending.attempts, retry).await.unwrap());
        assert!(b.claim(1, lease).await.unwrap().is_empty());
        let orphan: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.aip_file_scans WHERE handle=$1"), &[&removed]).await.unwrap().get(0);
        assert_eq!(orphan, 0);
    }
}
