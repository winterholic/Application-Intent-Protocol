//! MySQL 8.4 / MariaDB 11.4 managed file bytes (WBS 7.2.1.3): the PostgreSQL `aip_execution::files::Store` contract over InnoDB.
//!
//! Same contract, same types: bounded file bytes in the database under `(owner, bucket, name, object key)`, opaque UUID handles
//! (callers never see a path or a URL), a re-put of identical bytes converges on the same handle while different bytes under the
//! same name are a conflict, and every read re-checks the owner and the expiry on the database clock. What changes is how InnoDB
//! gets there: a strict insert followed, only on duplicate key, by a locking read of the exact stored identity.
use aip_execution::files::{Error, MAX_FILE_BYTES, ManagedFile, valid_media_type};
use mysql_async::Value as MyValue;
use mysql_async::prelude::Queryable;
use uuid::Uuid;

fn db(error: mysql_async::Error) -> Error {
    Error::Database(match &error {
        mysql_async::Error::Server(server) => format!("mysql errno {}", server.code),
        _ => "mysql connection error".to_string(),
    })
}

/// A Unix-seconds instant as a UTC `DATETIME(6)`, independent of the session time zone.
const FROM_UNIX: &str = "DATE_ADD('1970-01-01 00:00:00', INTERVAL ? SECOND)";
const TO_UNIX: &str = "CAST(TIMESTAMPDIFF(SECOND, '1970-01-01 00:00:00', expires_at) AS SIGNED)";

/// handle, bucket, name, media type, bytes, expiry as Unix seconds.
type FileRow = (String, String, String, String, Option<Vec<u8>>, Option<i64>);
/// Duplicate-key replay additionally verifies the owner and object key byte-for-byte.
type ReplayFileRow = (String, String, String, String, String, String, Option<Vec<u8>>, Option<i64>);

#[derive(Clone, Debug)]
pub struct MysqlFileStore {
    schema: String,
    /// Reads consult `aip_managed_file_scans` (RT-05). Off by default.
    scans: bool,
}

/// handle, owner, name, media type, bytes, size, scan state.
type ScannedFileRow = (String, String, String, String, Option<Vec<u8>>, Option<i64>, Option<String>);

impl MysqlFileStore {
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
        Ok(Self { schema, scans: false })
    }

    /// Makes reads honor quarantine: a file whose scan row is not `ACCEPTED` is not returned.
    pub fn with_scans(mut self, enabled: bool) -> Self {
        self.scans = enabled;
        self
    }

    fn table(&self) -> String {
        format!("`{}`.`aip_managed_files`", self.schema)
    }

    fn scan_table(&self) -> String {
        format!("`{}`.`{}`", self.schema, SCAN_TABLE)
    }

    /// Puts a freshly stored file in quarantine, or reports the state it already has (an idempotent re-put keeps its state).
    pub async fn quarantine<Q: Queryable>(&self, conn: &mut Q, handle: &Uuid) -> Result<&'static str, Error> {
        conn.exec_drop(
            format!(
                "INSERT IGNORE INTO {} (handle, state, created_at, next_attempt_at) VALUES (?, 'PENDING', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6))",
                self.scan_table()
            ),
            (handle.to_string(),),
        )
        .await
        .map_err(db)?;
        let state: Option<String> =
            conn.exec_first(format!("SELECT state FROM {} WHERE handle = ?", self.scan_table()), (handle.to_string(),)).await.map_err(db)?;
        let state = state.ok_or_else(|| Error::Database("missing scan row".into()))?;
        Ok(aip_execution::file_scan::ScanState::parse(&state).ok_or_else(|| Error::Database("invalid scan state".into()))?.as_str())
    }

    /// Stores a file under a caller-owned bucket and name. The owner comes from the trusted server identity, never from an
    /// extension request. `object_key` scopes a job's own copy of a name so a retry converges on it.
    #[allow(clippy::too_many_arguments)]
    pub async fn put_scoped<Q: Queryable>(
        &self,
        conn: &mut Q,
        owner: &str,
        bucket: &str,
        name: &str,
        media_type: &str,
        bytes: &[u8],
        expires_at: Option<i64>,
        object_key: &str,
    ) -> Result<ManagedFile, Error> {
        if object_key.len() > 100
            || !object_key.is_ascii()
            || object_key.chars().any(char::is_control)
            || expires_at.is_some_and(|at| !(-30_610_224_000..=253_402_300_799).contains(&at))
        {
            return Err(Error::InvalidFile);
        }
        if !valid_owner(owner) || !valid_component(bucket) || !valid_component(name) || !valid_media_type(media_type) || bytes.len() > MAX_FILE_BYTES
        {
            return Err(Error::InvalidFile);
        }
        let table = self.table();
        let handle = Uuid::new_v4().to_string();
        let expiry = if expires_at.is_some() { FROM_UNIX } else { "NULL" };
        let mut params: Vec<MyValue> =
            vec![handle.clone().into(), owner.into(), bucket.into(), name.into(), media_type.into(), bytes.to_vec().into(), object_key.into()];
        if let Some(at) = expires_at {
            params.push(at.into());
        }
        let inserted = conn
            .exec_drop(
                format!(
                    "INSERT INTO {table} (handle, owner, bucket, name, media_type, content, object_key, expires_at, created_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, {expiry}, UTC_TIMESTAMP(6))"
                ),
                params,
            )
            .await;
        let handle = match inserted {
            Ok(()) => handle,
            Err(mysql_async::Error::Server(server)) if server.code == 1062 => {
                // Use the unique index to find even a collation alias, then
                // compare every stored identity byte before accepting a replay.
                let row: Option<ReplayFileRow> = conn
                    .exec_first(
                        format!("SELECT handle, owner, bucket, name, object_key, media_type, CASE WHEN OCTET_LENGTH(content)<={MAX_FILE_BYTES} THEN content ELSE NULL END, {TO_UNIX} FROM {table} WHERE owner=? AND bucket=? AND name=? AND object_key=? FOR UPDATE"),
                        (owner, bucket, name, object_key),
                    )
                    .await.map_err(db)?;
                let (existing, old_owner, old_bucket, old_name, old_key, old_type, old_bytes, old_expiry) = row.ok_or(Error::FileConflict)?;
                if old_owner != owner
                    || old_bucket != bucket
                    || old_name != name
                    || old_key != object_key
                    || old_type != media_type
                    || old_bytes.as_deref() != Some(bytes)
                    || old_expiry != expires_at
                {
                    return Err(Error::FileConflict);
                }
                existing
            }
            Err(error) => return Err(db(error)),
        };
        Ok(ManagedFile {
            handle: Uuid::parse_str(&handle).map_err(|_| Error::InvalidFile)?,
            bucket: bucket.to_owned(),
            name: name.to_owned(),
            media_type: media_type.to_owned(),
            bytes: bytes.to_vec(),
            expires_at,
        })
    }

    /// Fetches bytes only after checking the current owner and expiry in the database on every call. A bucket narrows the
    /// match when the caller expects one.
    pub async fn get<Q: Queryable>(&self, conn: &mut Q, owner: &str, handle: &Uuid, bucket: Option<&str>) -> Result<Option<ManagedFile>, Error> {
        self.fetch(conn, owner, handle, bucket, true).await
    }

    /// Like [`get`](Self::get) but also for a file that is still in quarantine or was rejected, so an owner can delete it.
    /// Callers must not return its bytes.
    pub async fn get_any<Q: Queryable>(&self, conn: &mut Q, owner: &str, handle: &Uuid) -> Result<Option<ManagedFile>, Error> {
        self.fetch(conn, owner, handle, None, false).await
    }

    async fn fetch<Q: Queryable>(
        &self,
        conn: &mut Q,
        owner: &str,
        handle: &Uuid,
        bucket: Option<&str>,
        readable_only: bool,
    ) -> Result<Option<ManagedFile>, Error> {
        if !valid_owner(owner) || bucket.is_some_and(|bucket| !valid_component(bucket)) {
            return Ok(None);
        }
        let state =
            if self.scans { format!(", (SELECT q.state FROM {} q WHERE q.handle = f.handle)", self.scan_table()) } else { ", NULL".to_owned() };
        let row: Option<ScannedFileRow> = conn
            .exec_first(
                format!(
                    "SELECT f.handle, f.bucket, f.name, f.media_type, CASE WHEN OCTET_LENGTH(f.content)<={MAX_FILE_BYTES} THEN f.content ELSE NULL END, \
                     CAST(TIMESTAMPDIFF(SECOND, '1970-01-01 00:00:00', f.expires_at) AS SIGNED){state} FROM {} f WHERE f.handle = ? AND CAST(f.owner AS BINARY) = CAST(? AS BINARY) \
                     AND (? IS NULL OR CAST(f.bucket AS BINARY) = CAST(? AS BINARY)) AND (f.expires_at IS NULL OR f.expires_at > UTC_TIMESTAMP(6))",
                    self.table()
                ),
                (handle.to_string(), owner, bucket, bucket),
            )
            .await
            .map_err(db)?;
        let Some(row) = row else { return Ok(None) };
        if readable_only {
            match row.6.as_deref() {
                None | Some("ACCEPTED") => {}
                Some("PENDING") => return Err(Error::ScanPending),
                Some(_) => return Err(Error::ScanRejected),
            }
        }
        let row: FileRow = (row.0, row.1, row.2, row.3, row.4, row.5);
        let bytes = row.4.ok_or(Error::InvalidFile)?;
        if !valid_component(&row.1)
            || !valid_component(&row.2)
            || !valid_media_type(&row.3)
            || bytes.len() > MAX_FILE_BYTES
            || bucket.is_some_and(|expected| expected != row.1)
        {
            return Err(Error::InvalidFile);
        }
        Ok(Some(ManagedFile {
            handle: Uuid::parse_str(&row.0).ok().filter(|id| id == handle && id.to_string() == row.0).ok_or(Error::InvalidFile)?,
            bucket: row.1,
            name: row.2,
            media_type: row.3,
            bytes,
            expires_at: row.5,
        }))
    }

    /// Removes only a file owned by the current principal.
    pub async fn delete<Q: Queryable>(&self, conn: &mut Q, owner: &str, handle: &Uuid) -> Result<bool, Error> {
        if !valid_owner(owner) {
            return Ok(false);
        }
        conn.exec_drop(
            format!("DELETE FROM {} WHERE handle = ? AND CAST(owner AS BINARY) = CAST(? AS BINARY)", self.table()),
            (handle.to_string(), owner),
        )
        .await
        .map_err(db)?;
        let deleted: Option<u64> = conn.query_first("SELECT ROW_COUNT()").await.map_err(db)?;
        match deleted {
            Some(0) => Ok(false),
            Some(1) => Ok(true),
            _ => Err(Error::Database("unexpected file delete count".into())),
        }
    }

    /// Drops an owner's expired files, so they stop counting against the quota.
    pub async fn expire_owner<Q: Queryable>(&self, conn: &mut Q, owner: &str) -> Result<(), Error> {
        conn.exec_drop(
            format!("DELETE FROM {} WHERE CAST(owner AS BINARY) = CAST(? AS BINARY) AND expires_at <= UTC_TIMESTAMP(6)", self.table()),
            (owner,),
        )
        .await
        .map_err(db)
    }

    /// Deletes expired files of every owner in one bounded batch; repeated calls drain a large backlog. Returns how many went.
    pub async fn cleanup_expired<Q: Queryable>(&self, conn: &mut Q, limit: u32) -> Result<u64, Error> {
        conn.exec_drop(format!("DELETE FROM {} WHERE expires_at IS NOT NULL AND expires_at <= UTC_TIMESTAMP(6) LIMIT {limit}", self.table()), ())
            .await
            .map_err(db)?;
        let deleted: Option<u64> = conn.query_first("SELECT ROW_COUNT()").await.map_err(db)?;
        match deleted {
            Some(count) if count <= u64::from(limit) => Ok(count),
            _ => Err(Error::Database("unexpected file cleanup count".into())),
        }
    }

    /// The owner's live files: how many, how many bytes, and whether this exact name already exists (a re-put is never a new file).
    pub async fn usage<Q: Queryable>(
        &self,
        conn: &mut Q,
        owner: &str,
        bucket: &str,
        name: &str,
        object_key: &str,
    ) -> Result<(i64, i64, bool), Error> {
        let row: Option<(i64, i64, i64)> = conn
            .exec_first(
                format!(
                    "SELECT COUNT(*), CAST(COALESCE(SUM(LENGTH(content)), 0) AS SIGNED), \
                       CAST(COALESCE(MAX(CAST(bucket AS BINARY) = CAST(? AS BINARY) AND CAST(name AS BINARY) = CAST(? AS BINARY) AND CAST(object_key AS BINARY) = CAST(? AS BINARY)), 0) AS SIGNED) FROM {} WHERE CAST(owner AS BINARY) = CAST(? AS BINARY) AND (expires_at IS NULL OR expires_at > UTC_TIMESTAMP(6))",
                    self.table()
                ),
                (bucket, name, object_key, owner),
            )
            .await
            .map_err(db)?;
        let (count, bytes, existing) = row.ok_or_else(|| Error::Database("usage".into()))?;
        checked_usage(count, bytes, existing)
    }

    /// When the named file expires, so a re-put keeps its original deadline instead of extending it.
    pub async fn expiry_of<Q: Queryable>(&self, conn: &mut Q, owner: &str, bucket: &str, name: &str, object_key: &str) -> Result<Option<i64>, Error> {
        let row: Option<Option<i64>> = conn
            .exec_first(
                format!("SELECT {TO_UNIX} FROM {} WHERE CAST(owner AS BINARY) = CAST(? AS BINARY) AND CAST(bucket AS BINARY) = CAST(? AS BINARY) AND CAST(name AS BINARY) = CAST(? AS BINARY) AND CAST(object_key AS BINARY) = CAST(? AS BINARY) AND (expires_at IS NULL OR expires_at > UTC_TIMESTAMP(6))", self.table()),
                (owner, bucket, name, object_key),
            )
            .await
            .map_err(db)?;
        Ok(row.flatten())
    }
}

/// AIP-owned additive infrastructure shared by bootstrap and adoption. Named `aip_managed_files` so it cannot be mistaken for the
/// PostgreSQL `aip_files`.
pub(crate) fn file_store_ddl(meta_schema: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS `{meta_schema}`.`aip_managed_files` (\
           handle CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NOT NULL PRIMARY KEY, \
           owner VARCHAR(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL, bucket VARCHAR(128) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, \
           name VARCHAR(128) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, object_key VARCHAR(100) CHARACTER SET ascii COLLATE ascii_bin NOT NULL DEFAULT '', \
           media_type VARCHAR(127) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, content LONGBLOB NOT NULL, expires_at DATETIME(6) NULL, \
           created_at DATETIME(6) NOT NULL, UNIQUE KEY aip_managed_files_name (owner, bucket, name, object_key), \
           KEY aip_managed_files_expiry (expires_at), CONSTRAINT aip_managed_files_size CHECK (LENGTH(content) <= {MAX_FILE_BYTES})) ENGINE=InnoDB"
    )
}

pub(crate) const SCAN_TABLE: &str = "aip_managed_file_scans";

/// The quarantine table of RT-05: additive, created with the file table by bootstrap and adoption. A file without a row is readable.
pub(crate) fn file_scan_ddl(meta_schema: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS `{meta_schema}`.`{SCAN_TABLE}` (\
           handle CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NOT NULL PRIMARY KEY, state VARCHAR(10) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, \
           reason VARCHAR(32) CHARACTER SET ascii COLLATE ascii_bin NOT NULL DEFAULT '', attempts INT NOT NULL DEFAULT 0, \
           next_attempt_at DATETIME(6) NOT NULL, lease_until DATETIME(6) NULL, created_at DATETIME(6) NOT NULL, scanned_at DATETIME(6) NULL, \
           KEY aip_file_scans_due (state, next_attempt_at), \
           CONSTRAINT aip_file_scans_state CHECK (state IN ('PENDING','ACCEPTED','REJECTED')), \
           CONSTRAINT aip_file_scans_file FOREIGN KEY (handle) REFERENCES `{meta_schema}`.`aip_managed_files` (handle) ON DELETE CASCADE) ENGINE=InnoDB"
    )
}

fn checked_usage(count: i64, bytes: i64, existing: i64) -> Result<(i64, i64, bool), Error> {
    if count < 0 || bytes < 0 || !matches!(existing, 0 | 1) || (count == 0 && (bytes != 0 || existing != 0)) {
        return Err(Error::Database("invalid persisted file usage".into()));
    }
    Ok((count, bytes, existing == 1))
}

fn valid_owner(value: &str) -> bool {
    !value.is_empty() && value.len() <= 255 && !value.chars().any(char::is_control)
}

fn valid_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value != "."
        && value != ".."
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

#[cfg(test)]
mod usage_tests {
    use super::*;

    #[test]
    fn usage_requires_consistent_counts_and_exact_replay_flag() {
        assert_eq!(checked_usage(0, 0, 0), Ok((0, 0, false)));
        assert_eq!(checked_usage(1, 0, 1), Ok((1, 0, true)));
        for (count, bytes, existing) in [(-1, 0, 0), (0, 1, 0), (0, 0, 1), (1, -1, 0), (1, 0, -1), (1, 0, 2)] {
            assert!(checked_usage(count, bytes, existing).is_err());
        }
    }
}
