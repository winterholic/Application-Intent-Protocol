//! The journal of outbound streaming effects of synchronous `operation stream` calls.
//!
//! A durable job journals its provider calls in `aip_effects` (its run owns the key). A synchronous stream has no run, so its
//! outbound streams are journaled here, in the infrastructure schema: one row per `(owner, operation, endpoint, caller key)`.
//!
//! `PENDING` is written and committed *before* the provider is contacted, so a crash while the provider works leaves evidence.
//! The row ends in one of:
//!
//! - `SUCCEEDED`: the provider ended the response cleanly (or answered with a status); the frame and byte counts are recorded.
//! - `FAILED`: a certain not-sent outcome (the request never reached the provider). The same key may be used again.
//! - `UNKNOWN`: the response broke, was cancelled, or timed out after the request was sent. The provider may have acted.
//!
//! A key whose row is not `FAILED` is never sent again: replaying it would repeat a provider call (and its cost) that may already
//! have happened. The caller gets the state back instead. A row left `PENDING` by a crashed process reads as `UNKNOWN`.

use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio_postgres::Client;

pub fn ddl(infra: &str) -> String {
    format!(
        "CREATE SCHEMA IF NOT EXISTS {infra}; \
         CREATE TABLE IF NOT EXISTS {infra}.aip_stream_effects(effect_key text PRIMARY KEY, endpoint text NOT NULL, owner text NOT NULL, \
           request_digest text NOT NULL, state text NOT NULL CHECK(state IN ('PENDING','SUCCEEDED','FAILED','UNKNOWN')), \
           frames bigint NOT NULL DEFAULT 0, bytes bigint NOT NULL DEFAULT 0, code text, result jsonb, \
           started_at timestamptz NOT NULL DEFAULT clock_timestamp(), settled_at timestamptz)"
    )
}

pub fn install_sql(infra: &str) -> String {
    format!("BEGIN; SELECT pg_advisory_xact_lock(hashtext('{infra}.aip_stream_effects')); {}; COMMIT", ddl(infra))
}

/// The journal key: scoped to who calls, which operation and endpoint, and the caller's own stable key. The raw key is not stored.
pub fn effect_key(owner: &str, operation: &str, endpoint: &str, key: &str) -> String {
    let canonical = serde_json::to_vec(&("aip-stream-effect-v1", owner, operation, endpoint, key)).expect("strings serialize");
    Sha256::digest(canonical).iter().map(|byte| format!("{byte:02x}")).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Pending,
    Succeeded,
    Failed,
    Unknown,
}

impl State {
    fn parse(text: &str) -> Option<State> {
        Some(match text {
            "PENDING" => State::Pending,
            "SUCCEEDED" => State::Succeeded,
            "FAILED" => State::Failed,
            "UNKNOWN" => State::Unknown,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            State::Pending => "PENDING",
            State::Succeeded => "SUCCEEDED",
            State::Failed => "FAILED",
            State::Unknown => "UNKNOWN",
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Begin {
    /// The intent is committed; the provider may now be contacted.
    Started,
    /// The key was used before and must not be sent again. `Pending` is a crash (or a concurrent call) and is as uncertain as `Unknown`.
    Replay(State),
    /// The key was used for a different request.
    Mismatch,
}

#[derive(Debug)]
pub enum Error {
    InvalidSchema,
    Database,
}

/// How an outbound stream ended.
#[derive(Clone, Copy)]
pub struct Outcome<'a> {
    pub state: State,
    pub frames: u64,
    pub bytes: u64,
    pub code: Option<&'a str>,
    pub result: Option<&'a Value>,
}

pub struct Journal {
    table: String,
}

impl Journal {
    pub fn new(infra: &str) -> Result<Self, Error> {
        if infra.is_empty() || !infra.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_') {
            return Err(Error::InvalidSchema);
        }
        Ok(Self { table: format!("{infra}.aip_stream_effects") })
    }

    /// Commits the intent of one outbound stream. Run it in autocommit mode: the row must be durable before the provider is contacted.
    pub async fn begin(&self, db: &Client, key: &str, endpoint: &str, owner: &str, digest: &str) -> Result<Begin, Error> {
        let table = &self.table;
        let inserted = db
            .execute(
                &format!("INSERT INTO {table}(effect_key,endpoint,owner,request_digest,state) VALUES($1,$2,$3,$4,'PENDING') ON CONFLICT (effect_key) DO NOTHING"),
                &[&key, &endpoint, &owner, &digest],
            )
            .await
            .map_err(|_| Error::Database)?;
        if inserted == 1 {
            return Ok(Begin::Started);
        }
        // A certain not-sent outcome keeps its digest and may be repeated under the same key; the update claims it atomically.
        let reclaimed = db
            .execute(
                &format!("UPDATE {table} SET state='PENDING', code=NULL, result=NULL, started_at=clock_timestamp(), settled_at=NULL WHERE effect_key=$1 AND request_digest=$2 AND state='FAILED'"),
                &[&key, &digest],
            )
            .await
            .map_err(|_| Error::Database)?;
        if reclaimed == 1 {
            return Ok(Begin::Started);
        }
        let row = db
            .query_opt(&format!("SELECT request_digest,state FROM {table} WHERE effect_key=$1"), &[&key])
            .await
            .map_err(|_| Error::Database)?
            .ok_or(Error::Database)?;
        if row.get::<_, String>(0) != digest {
            return Ok(Begin::Mismatch);
        }
        Ok(Begin::Replay(State::parse(&row.get::<_, String>(1)).ok_or(Error::Database)?))
    }

    /// Records how the stream ended. Only a `PENDING` row is settled, so a settled outcome is never overwritten.
    pub async fn settle(&self, db: &Client, key: &str, outcome: &Outcome<'_>) -> Result<bool, Error> {
        let Outcome { state, frames, bytes, code, result } = *outcome;
        let table = &self.table;
        let (frames, bytes) = (i64::try_from(frames).unwrap_or(i64::MAX), i64::try_from(bytes).unwrap_or(i64::MAX));
        let changed = db
            .execute(
                &format!("UPDATE {table} SET state=$2, frames=$3, bytes=$4, code=$5, result=$6, settled_at=clock_timestamp() WHERE effect_key=$1 AND state='PENDING'"),
                &[&key, &state.label(), &frames, &bytes, &code, &result],
            )
            .await
            .map_err(|_| Error::Database)?;
        Ok(changed == 1)
    }
}
