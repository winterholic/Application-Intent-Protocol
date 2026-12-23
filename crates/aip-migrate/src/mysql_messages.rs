//! MySQL 8.4 / MariaDB 11.4 durable message queues (WBS 7.2.1.3): the PostgreSQL `aip_execution::messages::MessageStore` contract
//! over InnoDB.
//!
//! Same contract, same types: an idempotent enqueue scoped to `(owner, queue)` where a replay must carry the same payload, a claim
//! with a lease token and a fencing epoch, ack and nack that only the live lease can commit, a bounded retry budget that ends in
//! a dead-letter set, operator redrive and expiry cleanup. What changes is how InnoDB gets there:
//!
//! * `RETURNING` does not exist, so a claim discovers a candidate, takes it with a primary-key conditional update
//!   and reads the lease back by its token. Explicit transactions use indexed locking reads; autocommit discovery does not lock
//!   secondary indexes in a separate statement.
//! * Every deadline comes from the database clock (`UTC_TIMESTAMP(6)`).
//! * A duplicate insert under the idempotency key is read back with a locking read, because a plain read in a repeatable-read
//!   transaction would not see the row another transaction just committed.
use aip_execution::messages::{DeadLetter, DeadLetterPage, Error, Message, MessageLease, NewMessage};
use mysql_async::Value as MyValue;
use mysql_async::prelude::Queryable;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const MAX_PAYLOAD_BYTES: usize = 512 << 10;
const MAX_TTL_MS: i64 = 365 * 24 * 60 * 60 * 1000;
const MAX_DELAY_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_LEASE_MS: i64 = 24 * 60 * 60 * 1000;
const MIN_LEASE_MS: i64 = 100;
const MAX_DELIVERIES: i32 = 100;
const MAX_PAGE_SIZE: i64 = 1_000;
const MAX_DLQ_PAGE_BYTES: usize = 1 << 20;
/// A claim that loses its candidate to another claimer looks again this many times before it reports an empty queue.
const CLAIM_ATTEMPTS: usize = 8;
/// id, owner, queue, payload, deliveries, max deliveries, epoch, token, worker, lease deadline.
type LeaseRow = (String, String, String, String, i32, i32, i64, String, String, String);
/// id, owner, queue, payload, deliveries, max deliveries, last error, created at, more, ordinal.
type DeadRow = (String, String, String, Option<String>, i32, i32, Option<String>, String, u8, u64);
const ISO: &str = "'%Y-%m-%dT%H:%i:%s.%fZ'";

fn db(error: mysql_async::Error) -> Error {
    Error::Database(match &error {
        mysql_async::Error::Server(server) => format!("mysql errno {}", server.code),
        _ => "mysql connection error".to_string(),
    })
}

fn text(value: Option<&MyValue>) -> Option<String> {
    match value? {
        MyValue::Bytes(bytes) => String::from_utf8(bytes.clone()).ok(),
        MyValue::Int(n) => Some(n.to_string()),
        MyValue::UInt(n) => Some(n.to_string()),
        _ => None,
    }
}

fn int(value: Option<&MyValue>) -> Option<i64> {
    match value? {
        MyValue::Int(n) => Some(*n),
        MyValue::UInt(n) => i64::try_from(*n).ok(),
        MyValue::Bytes(bytes) => std::str::from_utf8(bytes).ok()?.parse().ok(),
        _ => None,
    }
}

fn json(value: Option<&MyValue>) -> Result<Value, Error> {
    text(value).and_then(|text| serde_json::from_str(&text).ok()).ok_or_else(|| Error::Database("message row: invalid payload".into()))
}

/// `now + n milliseconds` on the database clock.
fn after(ms: &str) -> String {
    format!("DATE_ADD(UTC_TIMESTAMP(6), INTERVAL ({ms}) * 1000 MICROSECOND)")
}

#[derive(Clone, Debug)]
pub struct MysqlMessageStore {
    schema: String,
    mariadb: bool,
}

impl MysqlMessageStore {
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
        Ok(Self { schema, mariadb: false })
    }

    /// MariaDB stores JSON as a checked `LONGTEXT`, so the text is bound as it is instead of `CAST(? AS JSON)`.
    #[must_use]
    pub fn for_mariadb(mut self) -> Self {
        self.mariadb = true;
        self
    }

    fn table(&self) -> String {
        format!("`{}`.`aip_message_queue`", self.schema)
    }

    fn json_param(&self) -> &'static str {
        if self.mariadb { "?" } else { "CAST(? AS JSON)" }
    }

    async fn changed<Q: Queryable>(&self, conn: &mut Q, sql: String, params: Vec<MyValue>) -> Result<bool, Error> {
        conn.exec_drop(sql, params).await.map_err(db)?;
        let changed: Option<u64> = conn.query_first("SELECT ROW_COUNT()").await.map_err(db)?;
        match changed {
            Some(0) => Ok(false),
            Some(1) => Ok(true),
            _ => Err(Error::Database("unexpected message mutation row count".into())),
        }
    }

    /// Inserts a message. The idempotency key is scoped to `(owner, queue)` and a replay must carry the same JSON payload.
    pub async fn enqueue<Q: Queryable>(&self, conn: &mut Q, new: NewMessage) -> Result<Message, Error> {
        validate_message(&new)?;
        let payload = serde_json::to_string(&new.payload).map_err(|error| Error::Database(error.to_string()))?;
        if payload.len() > MAX_PAYLOAD_BYTES {
            return Err(Error::PayloadTooLarge);
        }
        let digest: String = Sha256::digest(payload.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
        let table = self.table();
        let id = uuid::Uuid::new_v4().to_string();
        // Only a duplicate-key error is eligible for replay. INSERT IGNORE
        // also suppresses conversion and constraint errors.
        let inserted = match conn
            .exec_drop(
                format!(
                    "INSERT INTO {table} (id, owner, queue, idempotency_key, payload, payload_digest, state, max_deliveries, available_at, expires_at, created_at) \
                     VALUES (?, ?, ?, ?, {}, ?, 'READY', ?, {}, {}, UTC_TIMESTAMP(6))",
                    self.json_param(),
                    after("?"),
                    after("?")
                ),
                mysql_async::Params::Positional(vec![
                    id.clone().into(),
                    new.owner.clone().into(),
                    new.queue.clone().into(),
                    new.key.clone().into(),
                    payload.into(),
                    digest.clone().into(),
                    new.max_deliveries.into(),
                    new.delay_ms.into(),
                    new.ttl_ms.into(),
                ]),
            )
            .await
        {
            Ok(()) => true,
            Err(mysql_async::Error::Server(error)) if error.code == 1062 => false,
            Err(error) => return Err(db(error)),
        };
        let message_id = if inserted {
            id
        } else {
            let row: Option<(String, String, String, String, String)> = conn
                .exec_first(
                    format!("SELECT id, payload_digest, owner, queue, idempotency_key FROM {table} WHERE owner=? AND queue=? AND idempotency_key=? FOR UPDATE"),
                    (&new.owner, &new.queue, &new.key),
                )
                .await
                .map_err(db)?;
            let (existing, old_digest, owner, queue, key) = row.ok_or_else(|| Error::Database("conflicting message disappeared".into()))?;
            if owner != new.owner || queue != new.queue || key != new.key || old_digest != digest {
                return Err(Error::IdempotencyConflict);
            }
            existing
        };
        self.get(conn, &new.owner, &new.queue, &message_id).await?.ok_or_else(|| Error::Database("inserted message disappeared".into()))
    }

    /// Claims one ready message. Delivery is at least once: consumers must make side effects idempotent.
    pub async fn claim<Q: Queryable>(
        &self,
        conn: &mut Q,
        owner: &str,
        queue: &str,
        worker: &str,
        lease_ms: i64,
    ) -> Result<Option<MessageLease>, Error> {
        self.claim_inner(conn, owner, queue, worker, lease_ms, true).await
    }

    /// Claim from a pooled connection outside a transaction. Discovery is an ordinary read;
    /// the primary-key CAS is the authority. A deadlock victim is safe to retry only here.
    pub async fn claim_autocommit(
        &self,
        conn: &mut mysql_async::Conn,
        owner: &str,
        queue: &str,
        worker: &str,
        lease_ms: i64,
    ) -> Result<Option<MessageLease>, Error> {
        self.claim_inner(conn, owner, queue, worker, lease_ms, false).await
    }

    async fn claim_inner<Q: Queryable>(
        &self,
        conn: &mut Q,
        owner: &str,
        queue: &str,
        worker: &str,
        lease_ms: i64,
        transactional: bool,
    ) -> Result<Option<MessageLease>, Error> {
        validate_scope(owner, queue)?;
        if !valid_worker(worker) || !(MIN_LEASE_MS..=MAX_LEASE_MS).contains(&lease_ms) {
            return Err(Error::InvalidLease);
        }
        let table = self.table();
        // The indexed equality narrows the scan; binary equality preserves the exact scope
        // even with PAD SPACE collations. In autocommit, SELECT locks would be released before CAS.
        let lock = if transactional { " FOR UPDATE SKIP LOCKED" } else { "" };
        // Expired leases go back to READY, or to DEAD when the delivery budget is spent.
        let expired: Vec<String> = conn
            .exec(
                format!(
                    "SELECT id FROM {table} FORCE INDEX (aip_message_queue_lease) WHERE owner = ? AND queue = ? \
                     AND CAST(owner AS BINARY) = CAST(? AS BINARY) AND CAST(queue AS BINARY) = CAST(? AS BINARY) \
                     AND state = 'CLAIMED' AND CAST(state AS BINARY) = 'CLAIMED' AND lease_until <= UTC_TIMESTAMP(6) ORDER BY lease_until, id LIMIT 1000{lock}"
                ),
                (owner, queue, owner, queue),
            )
            .await
            .map_err(db)?;
        for id in expired {
            conn.exec_drop(
                format!(
                    "UPDATE {table} SET state = CASE WHEN deliveries >= max_deliveries THEN 'DEAD' ELSE 'READY' END, \
                       last_error = CASE WHEN deliveries >= max_deliveries THEN 'LEASE_EXPIRED' ELSE last_error END, \
                       available_at = CASE WHEN deliveries >= max_deliveries THEN available_at ELSE UTC_TIMESTAMP(6) END, \
                       lease_owner = NULL, lease_token = NULL, lease_until = NULL \
                     WHERE id = ? AND CAST(owner AS BINARY) = CAST(? AS BINARY) AND CAST(queue AS BINARY) = CAST(? AS BINARY) \
                       AND state = 'CLAIMED' AND CAST(state AS BINARY) = 'CLAIMED' AND lease_until <= UTC_TIMESTAMP(6)"
                ),
                (id, owner, queue),
            )
            .await
            .map_err(db)?;
        }
        for attempt in 0..CLAIM_ATTEMPTS {
            let candidate: Option<String> = conn
                .exec_first(
                    format!(
                        "SELECT id FROM {table} FORCE INDEX (aip_message_queue_claim) WHERE owner = ? AND queue = ? \
                         AND CAST(owner AS BINARY) = CAST(? AS BINARY) AND CAST(queue AS BINARY) = CAST(? AS BINARY) \
                         AND state = 'READY' AND CAST(state AS BINARY) = 'READY' AND available_at <= UTC_TIMESTAMP(6) AND expires_at > UTC_TIMESTAMP(6) \
                         AND deliveries < max_deliveries ORDER BY available_at, created_at, id LIMIT 1{lock}"
                    ),
                    (owner, queue, owner, queue),
                )
                .await
                .map_err(db)?;
            let Some(id) = candidate else { return Ok(None) };
            let token = uuid::Uuid::new_v4().to_string();
            // A candidate can be changed, delayed, expired or reclaimed between discovery and
            // mutation. Recheck all eligibility under the primary-key UPDATE, not the earlier snapshot.
            let updated = conn
                .exec_drop(
                    format!(
                        "UPDATE {table} SET state = 'CLAIMED', deliveries = deliveries + 1, lease_epoch = lease_epoch + 1, lease_owner = ?, \
                           lease_token = ?, lease_until = LEAST(expires_at, {}) WHERE id = ? \
                           AND CAST(owner AS BINARY) = CAST(? AS BINARY) AND CAST(queue AS BINARY) = CAST(? AS BINARY) \
                           AND state = 'READY' AND CAST(state AS BINARY) = 'READY' AND available_at <= UTC_TIMESTAMP(6) AND expires_at > UTC_TIMESTAMP(6) \
                           AND deliveries < max_deliveries",
                        after("?")
                    ),
                    (worker, &token, lease_ms, &id, owner, queue),
                )
                .await;
            match updated {
                Ok(()) => {}
                // The server explicitly rolled back this autocommit statement. Never retry an
                // ambiguous connection failure or a caller-owned transaction (which may be aborted).
                Err(mysql_async::Error::Server(error)) if !transactional && error.code == 1213 => {
                    if attempt + 1 == CLAIM_ATTEMPTS {
                        return Err(db(mysql_async::Error::Server(error)));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
                    continue;
                }
                Err(error) => return Err(db(error)),
            }
            let changed: Option<u64> = conn.query_first("SELECT ROW_COUNT()").await.map_err(db)?;
            if !matches!(changed, Some(0 | 1)) {
                return Err(Error::Database("unexpected message claim row count".into()));
            }
            if changed == Some(1) {
                let row: Option<LeaseRow> = conn
                    .exec_first(
                        format!(
                            "SELECT id, owner, queue, CAST(payload AS CHAR), deliveries, max_deliveries, lease_epoch, lease_token, lease_owner, \
                               DATE_FORMAT(lease_until, {ISO}) FROM {table} WHERE id=? AND lease_token=? AND state='CLAIMED' AND CAST(state AS BINARY) = 'CLAIMED' \
                               AND CAST(owner AS BINARY)=CAST(? AS BINARY) AND CAST(queue AS BINARY)=CAST(? AS BINARY) \
                               AND CAST(lease_owner AS BINARY)=CAST(? AS BINARY) AND lease_until>UTC_TIMESTAMP(6) AND expires_at>UTC_TIMESTAMP(6) FOR UPDATE"
                        ),
                        (&id, &token, owner, queue, worker),
                    )
                    .await
                    .map_err(db)?;
                // In autocommit the lease may expire or be reclaimed between
                // the CAS and readback. Never hand a stale lease to the caller.
                let Some(row) = row else { return Ok(None) };
                if row.0 != id
                    || row.1 != owner
                    || row.2 != queue
                    || row.7 != token
                    || row.8 != worker
                    || row.4 < 1
                    || row.4 > row.5
                    || !(1..=MAX_DELIVERIES).contains(&row.5)
                    || row.6 < 1
                {
                    return Err(Error::Database("claimed message identity or counters invalid".into()));
                }
                return Ok(Some(MessageLease {
                    id: row.0,
                    owner: row.1,
                    queue: row.2,
                    payload: serde_json::from_str(&row.3).map_err(|error| Error::Database(error.to_string()))?,
                    deliveries: row.4,
                    max_deliveries: row.5,
                    epoch: row.6,
                    token: row.7,
                    worker: row.8,
                    lease_until: row.9,
                }));
            }
        }
        Ok(None)
    }

    /// Rows that still belong to this lease: same epoch, token and worker, `CLAIMED`, and the lease has not expired.
    fn live() -> &'static str {
        "id = ? AND CAST(owner AS BINARY) = CAST(? AS BINARY) AND CAST(queue AS BINARY) = CAST(? AS BINARY) AND state = 'CLAIMED' AND CAST(state AS BINARY) = 'CLAIMED' AND lease_epoch = ? AND lease_token = ? AND CAST(lease_owner AS BINARY) = CAST(? AS BINARY) \
         AND lease_until > UTC_TIMESTAMP(6) AND expires_at > UTC_TIMESTAMP(6)"
    }

    fn live_params(lease: &MessageLease) -> Result<Vec<MyValue>, Error> {
        let id = parse_lease_id(&lease.id)?;
        let token = parse_lease_id(&lease.token)?;
        Ok(vec![id.into(), lease.owner.clone().into(), lease.queue.clone().into(), lease.epoch.into(), token.into(), lease.worker.clone().into()])
    }

    /// Acknowledges only the active lease; stale epochs and tokens cannot commit.
    pub async fn ack<Q: Queryable>(&self, conn: &mut Q, lease: &MessageLease) -> Result<bool, Error> {
        let sql = format!(
            "UPDATE {} SET state = 'ACKED', lease_owner = NULL, lease_token = NULL, lease_until = NULL, acknowledged_at = UTC_TIMESTAMP(6) WHERE {}",
            self.table(),
            Self::live()
        );
        self.changed(conn, sql, Self::live_params(lease)?).await
    }

    /// Nacks with capped exponential backoff. The final delivery moves to the dead-letter set.
    pub async fn nack<Q: Queryable>(&self, conn: &mut Q, lease: &MessageLease, error: &str) -> Result<bool, Error> {
        self.nack_with_delay(conn, lease, error, None).await
    }

    /// Lets the caller's retry policy choose a bounded retry delay explicitly.
    pub async fn nack_after<Q: Queryable>(&self, conn: &mut Q, lease: &MessageLease, error: &str, delay_ms: i64) -> Result<bool, Error> {
        self.nack_with_delay(conn, lease, error, Some(delay_ms)).await
    }

    async fn nack_with_delay<Q: Queryable>(&self, conn: &mut Q, lease: &MessageLease, error: &str, delay_ms: Option<i64>) -> Result<bool, Error> {
        if error.is_empty()
            || error.len() > 512
            || error.chars().any(char::is_control)
            || delay_ms.is_some_and(|ms| !(0..=MAX_DELAY_MS).contains(&ms))
        {
            return Err(Error::InvalidMessage);
        }
        let sql = format!(
            "UPDATE {} SET state = CASE WHEN deliveries >= max_deliveries THEN 'DEAD' ELSE 'READY' END, \
               available_at = CASE WHEN deliveries >= max_deliveries THEN available_at ELSE {} END, \
               last_error = ?, lease_owner = NULL, lease_token = NULL, lease_until = NULL WHERE {}",
            self.table(),
            after("COALESCE(?, LEAST(30000, 1000 << LEAST(GREATEST(deliveries-1,0),5)))"),
            Self::live()
        );
        let mut params: Vec<MyValue> = vec![delay_ms.map_or(MyValue::NULL, MyValue::Int), error.into()];
        params.extend(Self::live_params(lease)?);
        self.changed(conn, sql, params).await
    }

    /// A keyset page of the queue's dead-letter set whose aggregate payload stays within one MiB. `next_cursor` is the last
    /// returned id and continues the listing.
    pub async fn dead_letters_after<Q: Queryable>(
        &self,
        conn: &mut Q,
        owner: &str,
        queue: &str,
        after_id: Option<&str>,
        limit: i64,
    ) -> Result<DeadLetterPage, Error> {
        validate_scope(owner, queue)?;
        if !(1..=MAX_PAGE_SIZE).contains(&limit) {
            return Err(Error::InvalidMessage);
        }
        let after_id = after_id.map(parse_id).transpose()?.unwrap_or_default();
        let table = self.table();
        // Sort only candidate IDs, then materialize the bounded ID/size
        // projection (LIMIT prevents derived-table merge) before window sorting.
        // Never sort a projection that reads full payloads. An oversized first row is an explicit
        // error, not a misleading empty page or an unbounded transfer.
        let mut rows: Vec<DeadRow> = conn
            .exec(
                format!(
                    "WITH candidate_ids AS ( \
                       SELECT id FROM {table} WHERE owner=? AND queue=? AND CAST(owner AS BINARY)=CAST(? AS BINARY) AND CAST(queue AS BINARY)=CAST(? AS BINARY) \
                         AND state='DEAD' AND CAST(state AS BINARY) = 'DEAD' AND expires_at>UTC_TIMESTAMP(6) AND id>? ORDER BY id LIMIT {lookahead} \
                     ), candidates AS ( \
                       SELECT m.id, OCTET_LENGTH(CAST(m.payload AS CHAR))+OCTET_LENGTH(m.owner)+OCTET_LENGTH(m.queue)+COALESCE(OCTET_LENGTH(m.last_error),0)+256 AS row_bytes \
                       FROM candidate_ids c JOIN {table} m ON m.id=c.id LIMIT {lookahead} \
                     ), sized AS ( \
                       SELECT id, SUM(row_bytes) OVER(ORDER BY id) AS page_bytes, ROW_NUMBER() OVER(ORDER BY id) AS row_num, COUNT(*) OVER() AS total_rows \
                       FROM candidates \
                     ) SELECT m.id,m.owner,m.queue,CASE WHEN s.page_bytes<={MAX_DLQ_PAGE_BYTES} THEN CAST(m.payload AS CHAR) ELSE NULL END, \
                       m.deliveries,m.max_deliveries,m.last_error,DATE_FORMAT(m.created_at,{ISO}),s.row_num<s.total_rows,s.row_num \
                     FROM sized s JOIN {table} m ON m.id=s.id \
                     WHERE s.row_num<={limit} AND (s.page_bytes<={MAX_DLQ_PAGE_BYTES} OR s.row_num=1)",
                    lookahead = limit + 1
                ),
                (owner, queue, owner, queue, after_id),
            )
            .await
            .map_err(db)?;
        // The window sorts only metadata. An outer ORDER BY can force MySQL
        // to filesort full JSON payloads and exhaust sort_buffer_size. Sort the
        // already byte-bounded result by its database-assigned ordinal instead.
        rows.sort_unstable_by_key(|row| row.9);
        let mut items = Vec::with_capacity(rows.len());
        let mut more = false;
        for row in rows {
            let payload = row.3.ok_or(Error::PayloadTooLarge)?;
            more = row.8 != 0;
            items.push(DeadLetter {
                id: row.0,
                owner: row.1,
                queue: row.2,
                payload: serde_json::from_str(&payload).map_err(|error| Error::Database(error.to_string()))?,
                deliveries: row.4,
                max_deliveries: row.5,
                last_error: row.6,
                created_at: row.7,
            });
        }
        let next_cursor = if more { items.last().map(|item| item.id.clone()) } else { None };
        Ok(DeadLetterPage { items, next_cursor })
    }

    /// Reopens one dead-letter entry after operator repair, with a fresh delivery budget. The payload stays the original body.
    pub async fn redrive<Q: Queryable>(&self, conn: &mut Q, owner: &str, queue: &str, id: &str, max_deliveries: i32) -> Result<bool, Error> {
        validate_scope(owner, queue)?;
        let id = parse_id(id)?;
        if !(1..=MAX_DELIVERIES).contains(&max_deliveries) {
            return Err(Error::InvalidMessage);
        }
        let sql = format!(
            "UPDATE {} SET state = 'READY', deliveries = 0, max_deliveries = ?, last_error = NULL, available_at = UTC_TIMESTAMP(6) \
             WHERE id = ? AND CAST(owner AS BINARY) = CAST(? AS BINARY) AND CAST(queue AS BINARY) = CAST(? AS BINARY) AND state = 'DEAD' AND CAST(state AS BINARY) = 'DEAD' AND expires_at > UTC_TIMESTAMP(6)",
            self.table()
        );
        self.changed(conn, sql, vec![max_deliveries.into(), id.into(), owner.into(), queue.into()]).await
    }

    /// Deletes expired rows in small batches; repeated calls drain large queues.
    pub async fn cleanup_expired<Q: Queryable>(&self, conn: &mut Q, limit: i64) -> Result<Vec<String>, Error> {
        if !(1..=MAX_PAGE_SIZE).contains(&limit) {
            return Err(Error::InvalidMessage);
        }
        let table = self.table();
        let ids: Vec<String> = conn
            .exec(
                format!("SELECT id FROM {table} WHERE expires_at <= UTC_TIMESTAMP(6) ORDER BY expires_at, id LIMIT {limit} FOR UPDATE SKIP LOCKED"),
                (),
            )
            .await
            .map_err(db)?;
        for id in &ids {
            conn.exec_drop(format!("DELETE FROM {table} WHERE id = ?"), (id,)).await.map_err(db)?;
        }
        Ok(ids)
    }

    async fn get<Q: Queryable>(&self, conn: &mut Q, owner: &str, queue: &str, id: &str) -> Result<Option<Message>, Error> {
        let row: Option<mysql_async::Row> = conn
            .exec_first(
                format!(
                    "SELECT id, owner, queue, CAST(payload AS CHAR), state, deliveries, max_deliveries, last_error FROM {} \
                     WHERE id = ? AND CAST(owner AS BINARY) = CAST(? AS BINARY) AND CAST(queue AS BINARY) = CAST(? AS BINARY) FOR UPDATE",
                    self.table()
                ),
                (id, owner, queue),
            )
            .await
            .map_err(db)?;
        row.map(|row| {
            let invalid = |field: &str| Error::Database(format!("message row: invalid {field}"));
            let state = text(row.as_ref(4))
                .filter(|state| matches!(state.as_str(), "READY" | "CLAIMED" | "ACKED" | "DEAD"))
                .ok_or_else(|| invalid("state"))?;
            let deliveries = int(row.as_ref(5)).and_then(|n| i32::try_from(n).ok()).filter(|n| *n >= 0).ok_or_else(|| invalid("deliveries"))?;
            let max_deliveries = int(row.as_ref(6))
                .and_then(|n| i32::try_from(n).ok())
                .filter(|n| (1..=MAX_DELIVERIES).contains(n))
                .ok_or_else(|| invalid("max_deliveries"))?;
            Ok(Message {
                id: text(row.as_ref(0)).filter(|value| value == id).ok_or_else(|| invalid("id"))?,
                owner: text(row.as_ref(1)).filter(|value| value == owner).ok_or_else(|| invalid("owner"))?,
                queue: text(row.as_ref(2)).filter(|value| value == queue).ok_or_else(|| invalid("queue"))?,
                payload: json(row.as_ref(3))?,
                state,
                deliveries,
                max_deliveries,
                last_error: text(row.as_ref(7)),
            })
        })
        .transpose()
    }
}

/// AIP-owned additive infrastructure shared by bootstrap and adoption. Named `aip_message_queue` so it cannot be mistaken for
/// the PostgreSQL `aip_messages`.
pub(crate) fn message_store_ddl(meta_schema: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS `{meta_schema}`.`aip_message_queue` (\
           id CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NOT NULL PRIMARY KEY, \
           owner VARCHAR(255) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL, queue VARCHAR(128) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, \
           idempotency_key VARCHAR(256) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL, payload JSON NOT NULL, \
           payload_digest CHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, state VARCHAR(8) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, \
           deliveries INT NOT NULL DEFAULT 0, max_deliveries INT NOT NULL, lease_epoch BIGINT NOT NULL DEFAULT 0, \
           lease_owner VARCHAR(256) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NULL, lease_token CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NULL, \
           lease_until DATETIME(6) NULL, available_at DATETIME(6) NOT NULL, expires_at DATETIME(6) NOT NULL, last_error VARCHAR(512) NULL, \
           acknowledged_at DATETIME(6) NULL, created_at DATETIME(6) NOT NULL, \
           UNIQUE KEY aip_message_queue_key (owner, queue, idempotency_key), \
           KEY aip_message_queue_claim (owner, queue, state, available_at, created_at, id), \
           KEY aip_message_queue_lease (owner, queue, state, lease_until, id), \
           KEY aip_message_queue_expiry (expires_at, id), UNIQUE KEY aip_message_queue_token (lease_token), \
           CONSTRAINT aip_message_queue_state CHECK (state IN ('READY','CLAIMED','ACKED','DEAD')), \
           CONSTRAINT aip_message_queue_deliveries CHECK (deliveries >= 0 AND max_deliveries BETWEEN 1 AND {MAX_DELIVERIES}), \
           CONSTRAINT aip_message_queue_lease CHECK ((state = 'CLAIMED' AND lease_owner IS NOT NULL AND lease_token IS NOT NULL AND lease_until IS NOT NULL) \
             OR (state <> 'CLAIMED' AND lease_owner IS NULL AND lease_token IS NULL AND lease_until IS NULL))) ENGINE=InnoDB"
    )
}

fn validate_message(message: &NewMessage) -> Result<(), Error> {
    validate_scope(&message.owner, &message.queue)?;
    if !valid_key(&message.key)
        || !(1..=MAX_DELIVERIES).contains(&message.max_deliveries)
        || !(1..=MAX_TTL_MS).contains(&message.ttl_ms)
        || !(0..=MAX_DELAY_MS).contains(&message.delay_ms)
    {
        return Err(Error::InvalidMessage);
    }
    Ok(())
}

fn validate_scope(owner: &str, queue: &str) -> Result<(), Error> {
    if !valid_owner(owner) || !valid_queue(queue) { Err(Error::InvalidMessage) } else { Ok(()) }
}

fn valid_owner(value: &str) -> bool {
    !value.is_empty() && value.len() <= 255 && !value.chars().any(char::is_control)
}

fn valid_queue(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn valid_key(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

fn valid_worker(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

fn parse_id(value: &str) -> Result<String, Error> {
    uuid::Uuid::parse_str(value).map(|id| id.to_string()).map_err(|_| Error::InvalidMessage)
}

fn parse_lease_id(value: &str) -> Result<String, Error> {
    uuid::Uuid::parse_str(value).map(|id| id.to_string()).map_err(|_| Error::InvalidLease)
}
