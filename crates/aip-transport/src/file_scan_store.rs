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
                    claimed.push(Claimed { handle, bytes, attempts: attempts.max(1) as u32, age_seconds: age });
                }
            }
            tx.commit().await.map_err(storage)?;
            db.release().await.map_err(storage)?;
            Ok(claimed)
        }))
    }

    fn finish<'a>(&'a self, handle: &'a Uuid, accepted: bool, reason: &'a str) -> StoreFuture<'a, bool> {
        Box::pin(self.with_connection(move |mut db| async move {
            let tx = db.transaction().await.map_err(storage)?;
            let state = if accepted { "ACCEPTED" } else { "REJECTED" };
            let changed = tx
                .execute(
                    &format!(
                        "UPDATE {} SET state = $2, reason = $3, lease_until = NULL, scanned_at = clock_timestamp() WHERE handle = $1 AND state = 'PENDING'",
                        self.scans
                    ),
                    &[handle, &state, &reason],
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

    fn defer<'a>(&'a self, handle: &'a Uuid, retry_in: Duration) -> StoreFuture<'a, ()> {
        Box::pin(self.with_connection(move |db| async move {
            db.execute(
                &format!(
                    "UPDATE {} SET lease_until = NULL, next_attempt_at = clock_timestamp() + ($2::bigint * interval '1 second') WHERE handle = $1 AND state = 'PENDING'",
                    self.scans
                ),
                &[handle, &(retry_in.as_secs() as i64)],
            )
            .await
            .map_err(storage)?;
            db.release().await.map_err(storage)
        }))
    }
}
