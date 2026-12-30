//! Managed, bounded file bytes stored in PostgreSQL. Handles are opaque UUIDs;
//! callers never receive a filesystem path or an object-store URL.

use std::fmt;
use tokio_postgres::GenericClient;
use uuid::Uuid;

pub const MAX_FILE_BYTES: usize = 1024 * 1024;
pub(crate) const TABLE: &str = "aip_files";

#[derive(Debug, PartialEq)]
pub enum Error {
    InvalidSchema,
    InvalidFile,
    FileConflict,
    /// The bucket is quarantined and the scanner has not decided yet (RT-05).
    ScanPending,
    /// The scanner rejected the file (RT-05).
    ScanRejected,
    Database(String),
}

impl From<tokio_postgres::Error> for Error {
    fn from(error: tokio_postgres::Error) -> Self {
        Self::Database(format!("{error:?}"))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedFile {
    pub handle: Uuid,
    pub bucket: String,
    pub name: String,
    pub media_type: String,
    pub bytes: Vec<u8>,
    pub expires_at: Option<i64>,
}

impl ManagedFile {
    /// Common internal wire metadata for relational adapter and managed-operation responses.
    /// The caller already selected the optional label; this projection makes no scan decision.
    #[doc(hidden)]
    pub fn wire_metadata(&self, scan: Option<&'static str>) -> serde_json::Value {
        let mut out = serde_json::json!({"id":self.handle.to_string(),"bucket":self.bucket,"name":self.name,"mediaType":self.media_type,"size":self.bytes.len()});
        if let Some(state) = scan {
            out["scan"] = state.into();
        }
        out
    }
}

#[derive(Clone, Debug)]
pub struct Store {
    schema: String,
    /// Reads consult `aip_file_scans` (RT-05). Off by default so a deployment that never quarantines needs no scan table.
    scans: bool,
}

impl Store {
    pub fn new(schema: impl Into<String>) -> Result<Self, Error> {
        let schema = schema.into();
        if !valid_schema(&schema) {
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
        format!("{}.{}", self.schema, TABLE)
    }

    pub fn ddl(&self) -> String {
        format!(
            "CREATE TABLE IF NOT EXISTS {} (\
             handle uuid PRIMARY KEY, owner text NOT NULL, bucket text NOT NULL, name text NOT NULL, object_key text NOT NULL DEFAULT '', \
             media_type text NOT NULL, content bytea NOT NULL CHECK (octet_length(content) <= {MAX_FILE_BYTES}), \
             expires_at timestamptz, created_at timestamptz NOT NULL DEFAULT clock_timestamp(), \
             UNIQUE (owner,bucket,name,object_key))",
            self.table()
        )
    }

    /// The quarantine table (RT-05). A file without a row here is readable; a row not `ACCEPTED` makes the file unreadable.
    pub fn scan_ddl(&self) -> String {
        format!(
            "CREATE TABLE IF NOT EXISTS {schema}.{scans} (\
             handle uuid PRIMARY KEY, state text NOT NULL CHECK (state IN ('PENDING','ACCEPTED','REJECTED')), \
             reason text NOT NULL DEFAULT '', attempts integer NOT NULL DEFAULT 0, \
             next_attempt_at timestamptz NOT NULL DEFAULT clock_timestamp(), lease_until timestamptz, \
             created_at timestamptz NOT NULL DEFAULT clock_timestamp(), scanned_at timestamptz); \
             CREATE INDEX IF NOT EXISTS aip_file_scans_due ON {schema}.{scans} (next_attempt_at) WHERE state = 'PENDING'",
            schema = self.schema,
            scans = crate::file_scan::TABLE
        )
    }

    /// Puts a freshly stored file in quarantine, or reports the state it already has (an idempotent re-put keeps its state).
    pub async fn quarantine<C: GenericClient>(&self, client: &C, handle: &Uuid) -> Result<&'static str, Error> {
        let row = client
            .query_one(
                &format!(
                    "INSERT INTO {schema}.{scans} (handle, state) VALUES ($1, 'PENDING') \
                     ON CONFLICT (handle) DO UPDATE SET handle = EXCLUDED.handle RETURNING state",
                    schema = self.schema,
                    scans = crate::file_scan::TABLE
                ),
                &[handle],
            )
            .await?;
        let state: String = row.try_get(0)?;
        Ok(crate::file_scan::ScanState::parse(&state).ok_or_else(|| Error::Database("invalid scan state".into()))?.as_str())
    }

    /// Stores a file under a caller-owned bucket and name. The owner comes from
    /// the trusted server identity, never from an extension request.
    #[allow(clippy::too_many_arguments)]
    pub async fn put<C: GenericClient>(
        &self,
        client: &C,
        owner: &str,
        bucket: &str,
        name: &str,
        media_type: &str,
        bytes: &[u8],
        expires_at: Option<i64>,
    ) -> Result<ManagedFile, Error> {
        self.put_scoped(client, owner, bucket, name, media_type, bytes, expires_at, "").await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn put_scoped<C: GenericClient>(
        &self,
        client: &C,
        owner: &str,
        bucket: &str,
        name: &str,
        media_type: &str,
        bytes: &[u8],
        expires_at: Option<i64>,
        object_key: &str,
    ) -> Result<ManagedFile, Error> {
        if object_key.len() > 100 || object_key.chars().any(char::is_control) {
            return Err(Error::InvalidFile);
        }
        if !valid_owner(owner) || !valid_component(bucket) || !valid_component(name) || !valid_media_type(media_type) || bytes.len() > MAX_FILE_BYTES
        {
            return Err(Error::InvalidFile);
        }
        let handle = Uuid::new_v4();
        let table = self.table();
        let inserted = client
            .query_opt(
                &format!(
                    "INSERT INTO {table} (handle,owner,bucket,name,media_type,content,expires_at,object_key) \
                     VALUES ($1,$2,$3,$4,$5,$6,CASE WHEN $7::bigint IS NULL THEN NULL ELSE to_timestamp($7::double precision) END,$8) \
                     ON CONFLICT (owner,bucket,name,object_key) DO UPDATE SET handle={table}.handle \
                     WHERE {table}.media_type=EXCLUDED.media_type AND {table}.content=EXCLUDED.content \
                       AND {table}.expires_at IS NOT DISTINCT FROM EXCLUDED.expires_at RETURNING handle"
                ),
                &[&handle, &owner, &bucket, &name, &media_type, &bytes, &expires_at, &object_key],
            )
            .await?;
        let Some(inserted) = inserted else {
            return Err(Error::FileConflict);
        };
        let handle: Uuid = inserted.try_get(0)?;
        Ok(ManagedFile {
            handle,
            bucket: bucket.to_owned(),
            name: name.to_owned(),
            media_type: media_type.to_owned(),
            bytes: bytes.to_vec(),
            expires_at,
        })
    }

    /// Fetches bytes only after checking the current owner and expiry in the
    /// database on every call.
    pub async fn get<C: GenericClient>(&self, client: &C, owner: &str, handle: &Uuid) -> Result<Option<ManagedFile>, Error> {
        self.fetch(client, owner, handle, None, true).await
    }

    /// Fetches a live file only when it belongs to the expected bucket.
    pub async fn get_in_bucket<C: GenericClient>(&self, client: &C, owner: &str, handle: &Uuid, bucket: &str) -> Result<Option<ManagedFile>, Error> {
        if !valid_component(bucket) {
            return Ok(None);
        }
        self.fetch(client, owner, handle, Some(bucket), true).await
    }

    /// Like [`get`](Self::get) but also for a file that is still in quarantine or was rejected, so an owner can delete it. Callers
    /// must not return its bytes.
    pub async fn get_any<C: GenericClient>(&self, client: &C, owner: &str, handle: &Uuid) -> Result<Option<ManagedFile>, Error> {
        self.fetch(client, owner, handle, None, false).await
    }

    async fn fetch<C: GenericClient>(
        &self,
        client: &C,
        owner: &str,
        handle: &Uuid,
        bucket: Option<&str>,
        readable_only: bool,
    ) -> Result<Option<ManagedFile>, Error> {
        if !valid_owner(owner) {
            return Ok(None);
        }
        let state = if self.scans {
            format!(", (SELECT q.state FROM {}.{} q WHERE q.handle = f.handle)", self.schema, crate::file_scan::TABLE)
        } else {
            ", NULL::text".to_owned()
        };
        let filter = if bucket.is_some() { " AND f.bucket=$3" } else { "" };
        let sql = format!(
            "SELECT f.handle,f.bucket,f.name,f.media_type,CASE WHEN octet_length(f.content)<={MAX_FILE_BYTES} THEN f.content ELSE NULL END,extract(epoch from f.expires_at)::bigint{state} \
             FROM {} f WHERE f.handle=$1 AND f.owner=$2{filter} AND (f.expires_at IS NULL OR f.expires_at > clock_timestamp())",
            self.table()
        );
        let row = match bucket {
            Some(bucket) => client.query_opt(&sql, &[handle, &owner, &bucket]).await?,
            None => client.query_opt(&sql, &[handle, &owner]).await?,
        };
        let Some(row) = row else { return Ok(None) };
        if readable_only {
            match row.try_get::<_, Option<String>>(6)?.as_deref() {
                None | Some("ACCEPTED") => {}
                Some("PENDING") => return Err(Error::ScanPending),
                Some(_) => return Err(Error::ScanRejected),
            }
        }
        decode_file(row).map(Some)
    }

    /// Removes only a file owned by the current principal.
    pub async fn delete<C: GenericClient>(&self, client: &C, owner: &str, handle: &Uuid) -> Result<bool, Error> {
        if !valid_owner(owner) {
            return Ok(false);
        }
        let n = client.execute(&format!("DELETE FROM {} WHERE handle=$1 AND owner=$2", self.table()), &[handle, &owner]).await?;
        Ok(n == 1)
    }
}

fn decode_file(row: tokio_postgres::Row) -> Result<ManagedFile, Error> {
    let file = ManagedFile {
        handle: row.try_get(0)?,
        bucket: row.try_get(1)?,
        name: row.try_get(2)?,
        media_type: row.try_get(3)?,
        bytes: row.try_get(4)?,
        expires_at: row.try_get(5)?,
    };
    if !valid_component(&file.bucket) || !valid_component(&file.name) || !valid_media_type(&file.media_type) || file.bytes.len() > MAX_FILE_BYTES {
        return Err(Error::Database("invalid persisted file metadata".into()));
    }
    Ok(file)
}

fn valid_schema(value: &str) -> bool {
    value.len() <= 63
        && value.starts_with("aip_")
        && value.as_bytes().get(4).is_some_and(u8::is_ascii_lowercase)
        && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn valid_owner(value: &str) -> bool {
    !value.is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
}

fn valid_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value != "."
        && value != ".."
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// The existing bare type/subtype contract, shared by file and object storage
/// and response writers. This validates metadata, not the actual file bytes.
pub fn valid_media_type(value: &str) -> bool {
    let Some((kind, subtype)) = value.split_once('/') else { return false };
    let valid_part = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-'));
    value.len() <= 127 && valid_part(kind) && valid_part(subtype)
}

#[cfg(test)]
mod tests {
    use super::{ManagedFile, valid_media_type};
    use serde_json::{Value, json};
    use uuid::Uuid;

    // These are the former two independent adapter response projections.
    fn previous_mysql_file_json(file: &ManagedFile) -> Value {
        json!({"id":file.handle.to_string(),"bucket":file.bucket,"name":file.name,"mediaType":file.media_type,"size":file.bytes.len()})
    }
    fn previous_mysql_stored_json(file: &ManagedFile, scan: Option<&'static str>) -> Value {
        let mut out = previous_mysql_file_json(file);
        if let Some(state) = scan {
            out["scan"] = state.into();
        }
        out
    }
    fn previous_pg_file_json(f: &ManagedFile) -> Value {
        json!({"id":f.handle.to_string(),"bucket":f.bucket,"name":f.name,"mediaType":f.media_type,"size":f.bytes.len()})
    }
    fn previous_pg_stored_json(f: &ManagedFile, scan: Option<&'static str>) -> Value {
        let mut out = previous_pg_file_json(f);
        if let Some(state) = scan {
            out["scan"] = state.into();
        }
        out
    }

    #[test]
    fn shared_wire_metadata_matches_both_previous_adapter_projections() {
        for (id, bucket, name, media_type) in [
            ("00000000-0000-0000-0000-000000000001", "notes", "draft.txt", "text/plain"),
            ("12345678-9abc-def0-1234-56789abcdef0", "reports", "summary-2.pdf", "application/pdf"),
        ] {
            for len in [0, 1, 17, 4096, 1024 * 1024] {
                for expires_at in [None, Some(1_800_000_000)] {
                    let file = ManagedFile {
                        handle: Uuid::parse_str(id).unwrap(),
                        bucket: bucket.into(),
                        name: name.into(),
                        media_type: media_type.into(),
                        bytes: vec![42; len],
                        expires_at,
                    };
                    for scan in [None, Some("PENDING"), Some("ACCEPTED"), Some("REJECTED")] {
                        let current = file.wire_metadata(scan);
                        let wire = serde_json::to_vec(&current).unwrap();
                        assert_eq!(wire, serde_json::to_vec(&previous_mysql_stored_json(&file, scan)).unwrap());
                        assert_eq!(wire, serde_json::to_vec(&previous_pg_stored_json(&file, scan)).unwrap());
                        assert_eq!(current["size"], len);
                        assert_eq!(current["id"], id);
                        assert_eq!(current.as_object().unwrap().len(), if scan.is_some() { 6 } else { 5 });
                        assert_eq!(current.get("scan").and_then(Value::as_str), scan);
                        assert!(current.get("bytes").is_none());
                        assert!(current.get("expiresAt").is_none());
                    }
                    assert_eq!(file.wire_metadata(None), previous_mysql_file_json(&file));
                    assert_eq!(file.wire_metadata(None), previous_pg_file_json(&file));
                }
            }
        }
    }

    #[test]
    fn media_type_requires_exactly_two_nonempty_tokens() {
        for valid in ["text/plain", "application/vnd.example+json", "image/svg+xml", "APPLICATION/PDF"] {
            assert!(valid_media_type(valid), "{valid}");
        }
        for invalid in ["", "/", "text/", "/plain", "text/plain/extra", "text//plain", "text/plain; charset=utf-8", "text/plain\r\nX: y"] {
            assert!(!valid_media_type(invalid), "{invalid}");
        }
        assert!(!valid_media_type(&format!("text/{}", "x".repeat(123))));
    }
}
