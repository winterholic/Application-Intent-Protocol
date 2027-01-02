//! Durable MySQL execution behind the same catalog fence and principal binding as synchronous requests.
use super::*;
use aip_migrate::mysql_backend::MysqlBackend;
use aip_migrate::mysql_driver::{CommitFailure, FencedMysqlTransaction, MysqlDeploymentFence, MysqlDriver, mysql_async};
use aip_migrate::mysql_jobs::MysqlJobStore;
use mysql_async::{Transaction, Value as SqlValue, prelude::Queryable};
use spike_v2_read::backend::{BackendFuture, RelationalBackend};
use spike_v2_read::plan::{Caller, Reject};
use spike_v6_transport::auth::DurablePrincipal;
use spike_v6_transport::relational_jobs::RelationalJobs;
use spike_v6_transport::server::ReadExtensions;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

mod workflows;

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy, Default)]
struct Messaging {
    enabled: bool,
    client_publish: bool,
    client_consume: bool,
}

pub(crate) struct MysqlJobs {
    driver: MysqlDriver,
    fence: MysqlDeploymentFence,
    schema: String,
    deployment: String,
    facts: Arc<Value>,
    wire: IdWire,
    backend: Arc<MysqlBackend>,
    workers: ReadExtensions,
    /// External HTTP integrations and outbound webhooks a job may call through `http.<name>`.
    broker: Option<Arc<aip_execution::integrations::Broker>>,
    /// Message queues are on, and whether clients may publish or consume through `/messages/*` themselves.
    messaging: Messaging,
    /// Clients may put files through `/files/put`; jobs may always put and get the buckets they declare.
    file_uploads: bool,
    file_policies: std::collections::HashMap<String, aip_execution::file_policy::FilePolicy>,
    /// Quarantine and asynchronous scanning of the listed buckets (RT-05).
    file_scan: Option<aip_execution::file_scan::Quarantine>,
    user_oauth: Option<Arc<aip_execution::user_oauth::UserOAuth>>,
    /// MongoDB and Redis capabilities a job may use through mongo.<collection> and redis "<key>"; writes are journaled per effect.
    mongo: Option<Arc<dyn spike_v4_worker::MongoCapability>>,
    redis: Option<Arc<dyn spike_v4_worker::RedisCapability>>,
    launch: spike_v4_worker::WorkerLaunchConfig,
    policies: std::collections::HashMap<String, spike_v6_transport::triggers::JobPolicy>,
    backoffs: std::collections::HashMap<String, aip_execution::job_backoff::BackoffPolicy>,
    triggers: Arc<spike_v6_transport::triggers::Triggers>,
    /// The pools this instance runs, one claim loop per queue it serves (JOB-12).
    pools: Vec<spike_v6_transport::job_pools::Pool>,
    /// SEC-02: the tenant model and the membership answer a trigger firing is bound to (both set together, or neither).
    tenancy: Option<Arc<spike_v6_transport::tenancy::TenancyRuntime>>,
    membership: Option<Arc<dyn spike_v6_transport::tenancy::Membership>>,
    /// ctx calls one job run may make, across its nested jobs.
    job_calls: usize,
    /// Jobs of one principal that may hold a result at once (`limits.jobs_retained`); expired tombstones do not count.
    jobs_retained: i64,
    /// The server's OTLP exporter, installed after the listener has started it. Absent means no spans, never a different outcome.
    otlp: std::sync::OnceLock<Arc<spike_v6_transport::otlp::OtlpExporter>>,
    /// Set by a graceful stop (FINAL-06): nothing new is claimed or fired, the runs already started finish.
    draining: std::sync::atomic::AtomicBool,
}

tokio::task_local! {
    /// Span id of the managed effect being dispatched, so the store or provider exchange inside it names it as parent.
    static EFFECT_SPAN: String;
}

/// What a server trigger adds to a job submission.
#[derive(Default)]
struct Trigger {
    /// The outbox row this job delivers; its dispatch receipt commits with the job.
    outbox_id: Option<(i64, i64)>,
    /// The claimed message this job delivers; its ack commits with the job.
    message: Option<aip_execution::messages::MessageLease>,
}

/// id, source, source id, recipient id, created-at text, created-at microseconds since the epoch.
type OutboxRow = (i64, String, Option<String>, Option<String>, String, i64);

const SCHEDULE_TICK: Duration = Duration::from_secs(5);
const OUTBOX_TICK: Duration = Duration::from_secs(1);
const MESSAGES_PER_TICK: usize = 50;
const MESSAGE_LEASE_MS: i64 = 30_000;
// Match the PostgreSQL durable worker's outage budget, inside the 30-second lease.
const HEARTBEAT_OUTAGE_TOLERANCE: Duration = Duration::from_secs(12);
const SETTLE_ATTEMPTS: usize = 3;
const SETTLE_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(20);
const SETTLE_COMMIT_ACK_TIMEOUT: Duration = Duration::from_secs(5);

// The exact row observed after the outcome UPDATE, while its lock is held.
// MySQL can retain an earlier error on cancellation, so do not invent a receipt.
type SettlementReceipt = (String, i64, i32, Option<String>, Option<String>, Option<String>, u8);

fn settlement_receipt_matches(expected: &SettlementReceipt, observed: &SettlementReceipt, lease: &aip_execution::Lease) -> bool {
    expected == observed
        && matches!(observed.0.as_str(), "SUCCEEDED" | "FAILED" | "CANCELLED" | "QUEUED")
        && observed.1 == lease.epoch
        && observed.2 == lease.attempt
        && observed.3.is_none()
        && observed.6 == 1
        // Equality alone is insufficient when the expected receipt was
        // decoded from the same malformed row before the commit attempt.
        && match observed.0.as_str() {
            "SUCCEEDED" => observed.5.is_none() && observed.4.as_deref().is_some_and(|output| serde_json::from_str::<Value>(output).is_ok()),
            "FAILED" | "QUEUED" => observed.4.is_none() && observed.5.as_deref().is_some_and(|code| !code.is_empty()),
            // Cancellation can preserve a prior retry error.
            "CANCELLED" => observed.4.is_none(),
            _ => false,
        }
}

// A later deployment/principal/lease rejection does not resolve an earlier
// possible COMMIT. Preserve uncertainty unless an exact receipt is observed.
fn settlement_failure_code(code: &'static str, possible_commit: bool) -> &'static str {
    if possible_commit { "WIRE.COMMIT_UNKNOWN" } else { code }
}

async fn bounded_heartbeat(deadline: tokio::time::Instant, beat: impl std::future::Future<Output = Result<()>>) -> Result<()> {
    tokio::time::timeout_at(deadline, beat).await.unwrap_or(Err("WIRE.DB_UNAVAILABLE"))
}

/// Record only structured server errors, never parse arbitrary Debug text to
/// decide whether a transaction can be retried.
fn db<T: std::fmt::Debug + 'static>(error: T) -> &'static str {
    let errno = (&error as &dyn std::any::Any).downcast_ref::<mysql_async::Error>().and_then(|error| match error {
        mysql_async::Error::Server(server) => Some(server.code),
        _ => None,
    });
    unavailable(errno)
}

tokio::task_local! {
    /// Candidate conflict from a statement in this request. It is eligible for
    /// retry only after the owned transaction has been explicitly rolled back.
    static LAST_ERRNO: std::cell::Cell<Option<u16>>;
    static ROLLBACK_CONFIRMED: std::cell::Cell<bool>;
}
const DEADLOCK_RETRIES: u32 = 5;
const ER_LOCK_DEADLOCK: u16 = 1213;
const ER_RECORD_CHANGED: u16 = 1020;

fn clear_retry_candidate() {
    let _ = LAST_ERRNO.try_with(|cell| cell.set(None));
    let _ = ROLLBACK_CONFIRMED.try_with(|cell| cell.set(false));
}

fn confirm_rollback() {
    let _ = ROLLBACK_CONFIRMED.try_with(|cell| cell.set(true));
}

fn unavailable(errno: Option<u16>) -> &'static str {
    let _ = ROLLBACK_CONFIRMED.try_with(|cell| cell.set(false));
    let _ = LAST_ERRNO.try_with(|cell| cell.set(errno));
    spike_v6_transport::log_line!("{}", json!({"event":"mysql_job_db_unavailable","errno":errno}));
    "WIRE.DB_UNAVAILABLE"
}

/// The durable adapters emit an exact, redacted errno string, not arbitrary
/// driver Debug output. No substring match may authorize a retry.
fn store_errno(reason: &str) -> Option<u16> {
    reason.strip_prefix("mysql errno ")?.parse().ok()
}

fn store_error(error: aip_execution::Error) -> &'static str {
    match error {
        aip_execution::Error::InvalidRun => "WIRE.BAD_VALUE",
        aip_execution::Error::IdempotencyConflict => "WIRE.IDEMPOTENCY_MISMATCH",
        aip_execution::Error::PayloadTooLarge => "WIRE.PAYLOAD_TOO_LARGE",
        aip_execution::Error::SnapshotConflict => unavailable(Some(ER_RECORD_CHANGED)),
        aip_execution::Error::DeadlockConflict => unavailable(Some(ER_LOCK_DEADLOCK)),
        aip_execution::Error::Database(reason) => unavailable(store_errno(&reason)),
        _ => unavailable(None),
    }
}

fn retryable_request(path: &str, code: &str, errno: Option<u16>, attempt: u32) -> bool {
    matches!(path, "/jobs/enqueue" | "/jobs/cancel" | "/messages/enqueue")
        && code == "WIRE.DB_UNAVAILABLE"
        && matches!(errno, Some(ER_LOCK_DEADLOCK | ER_RECORD_CHANGED))
        && attempt < DEADLOCK_RETRIES
}

async fn retry_request<F, Fut>(path: &str, mut request: F) -> Result<Value>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<Value>>,
{
    let mut attempt = 0u32;
    loop {
        let (outcome, errno) = ROLLBACK_CONFIRMED
            .scope(
                std::cell::Cell::new(false),
                LAST_ERRNO.scope(std::cell::Cell::new(None), async {
                    let outcome = request().await;
                    let errno = if ROLLBACK_CONFIRMED.with(std::cell::Cell::get) { LAST_ERRNO.with(std::cell::Cell::get) } else { None };
                    (outcome, errno)
                }),
            )
            .await;
        match outcome {
            Err(code) if retryable_request(path, code, errno, attempt) => {
                attempt += 1;
                let jitter = u64::from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos()) % 9);
                tokio::time::sleep(std::time::Duration::from_millis(5 * u64::from(attempt) + jitter)).await;
            }
            other => return other,
        }
    }
}
fn fence_error(error: aip_migrate::mysql_catalog::CatalogError) -> &'static str {
    if error.code == "MIGRATE.DRIFT_DETECTED" { "WIRE.DEPLOYMENT_CHANGED" } else { "WIRE.DB_UNAVAILABLE" }
}
fn owner(grant: &DurablePrincipal) -> String {
    // SEC-02: under an active tenant every durable object of the principal belongs to that tenant only.
    spike_v3_write::tenant_ctx::bind_owner(spike_v1_fixture::digest(&json!([grant.issuer, grant.subject, grant.actor_id, 0])))
}
fn file_error(error: aip_execution::files::Error) -> &'static str {
    use aip_execution::files::Error;
    match error {
        Error::FileConflict => "WIRE.IDEMPOTENCY_MISMATCH",
        Error::InvalidFile => "WIRE.BAD_VALUE",
        Error::ScanPending => "WIRE.FILE_SCAN_PENDING",
        Error::ScanRejected => "WIRE.FILE_REJECTED",
        _ => "WIRE.DB_UNAVAILABLE",
    }
}
/// The canonical base64 of a body that fits a request, or the error a client should see.
fn decode_base64(body: &Value) -> Result<Vec<u8>> {
    use base64::Engine as _;
    let engine = base64::engine::general_purpose::STANDARD;
    let bytes = engine.decode(text(body, "base64")?).map_err(|_| "WIRE.BAD_VALUE")?;
    if bytes.len() > spike_v6_transport::MAX_MANAGED_UPLOAD_BYTES || engine.encode(&bytes) != body["base64"] {
        return Err("WIRE.PAYLOAD_TOO_LARGE");
    }
    Ok(bytes)
}
fn message_error(error: aip_execution::messages::Error) -> &'static str {
    use aip_execution::messages::Error;
    match error {
        Error::IdempotencyConflict => "WIRE.IDEMPOTENCY_MISMATCH",
        Error::Database(reason) => unavailable(store_errno(&reason)),
        Error::SnapshotConflict => unavailable(Some(ER_RECORD_CHANGED)),
        Error::DeadlockConflict => unavailable(Some(ER_LOCK_DEADLOCK)),
        Error::PayloadTooLarge => "WIRE.PAYLOAD_TOO_LARGE",
        _ => "WIRE.BAD_VALUE",
    }
}
fn number(body: &Value, key: &str, default: i64, min: i64, max: i64) -> Result<i64> {
    body.get(key).map_or(Ok(default), |value| value.as_i64().filter(|n| (min..=max).contains(n)).ok_or("WIRE.BAD_VALUE"))
}
/// A body whose keys are exactly the required ones plus any of the optional ones.
fn shape(body: &Value, required: &[&str], optional: &[&str]) -> Result<()> {
    if !body.as_object().is_some_and(|object| {
        required.iter().all(|key| object.contains_key(*key))
            && object.keys().all(|key| required.contains(&key.as_str()) || optional.contains(&key.as_str()))
    }) {
        return Err("WIRE.BAD_REQUEST");
    }
    Ok(())
}
fn exact(body: &Value, fields: &[&str]) -> bool {
    body.as_object().is_some_and(|body| body.len() == fields.len() && fields.iter().all(|key| body.contains_key(*key)))
}
fn text<'a>(body: &'a Value, key: &str) -> Result<&'a str> {
    body[key].as_str().ok_or("WIRE.BAD_REQUEST")
}
fn valid_key(key: &str) -> bool {
    spike_v6_transport::relational_jobs::valid_key(key)
}

impl MysqlJobs {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        driver: MysqlDriver,
        fence: MysqlDeploymentFence,
        schema: String,
        deployment: String,
        facts: Arc<Value>,
        wire: IdWire,
        backend: Arc<MysqlBackend>,
        workers: ReadExtensions,
        broker: Option<Arc<aip_execution::integrations::Broker>>,
        infrastructure: &spike_v6_transport::infrastructure::Infrastructure,
    ) -> std::result::Result<Self, Value> {
        let workers = workers.validate_with_writes(&facts, wire).map_err(|_| error("JOB_CONFIG", "job worker 구현 파일을 확인해야 함"))?;
        // Storage-backed capabilities are opened only as their MySQL adapters are connected. Refuse the contract up front.
        // A Mongo or Redis grant is not checked here: like the grants of a read extension it fails per call with WIRE.NOT_EXPOSED while
        // workers.mongo or workers.redis is not configured, so one definition still serves a deployment without those stores.
        for (_, op) in facts["operations"].as_object().into_iter().flatten().filter(|(_, op)| op["kind"] == "job") {
            for (capability, _) in op["access"].as_object().into_iter().flatten() {
                if let Some(name) = capability.strip_prefix("http.") {
                    if !broker.as_ref().is_some_and(|broker| broker.contains(name)) {
                        return Err(error(
                            "JOB_CONFIG",
                            &format!("job이 선언한 HTTP 연동 `{name}`이 workers.integrations 또는 outbound_webhooks에 없음"),
                        ));
                    }
                } else if !["read.", "apply.", "create.", "jobs.", "events.", "messages.", "files.", "mongo.", "redis."]
                    .iter()
                    .any(|prefix| capability.starts_with(prefix))
                {
                    return Err(error("DB_ADAPTER_UNSUPPORTED", &format!("MySQL job capability 미지원: {capability}")));
                }
            }
        }
        // The server validated the plan before it started; an unusable plan here serves nothing instead of everything.
        let pools =
            spike_v6_transport::job_pools::plan(&facts, infrastructure.job_pools.as_ref(), infrastructure.resource_limits.jobs).unwrap_or_default();
        Ok(Self {
            driver,
            fence,
            schema,
            deployment,
            facts,
            wire,
            backend,
            workers,
            broker,
            messaging: Messaging {
                enabled: infrastructure.messaging,
                client_publish: infrastructure.client_publish,
                client_consume: infrastructure.client_consume,
            },
            file_uploads: false,
            file_policies: infrastructure.file_policies.clone(),
            file_scan: infrastructure.file_scan.clone(),
            user_oauth: infrastructure.user_oauth.clone(),
            mongo: infrastructure.mongo.clone(),
            redis: infrastructure.redis.clone(),
            launch: infrastructure.worker_launch.clone(),
            policies: infrastructure.job_policies.clone(),
            backoffs: infrastructure.job_backoffs.clone(),
            triggers: infrastructure.triggers.clone(),
            pools,
            tenancy: infrastructure.tenancy.clone(),
            membership: infrastructure.tenant_membership.clone(),
            job_calls: infrastructure.resource_limits.job_calls,
            jobs_retained: i64::try_from(infrastructure.resource_limits.jobs_retained).unwrap_or(i64::MAX),
            otlp: std::sync::OnceLock::new(),
            draining: std::sync::atomic::AtomicBool::new(false),
        })
    }

    pub(crate) async fn check_storage(&self) -> Result<()> {
        let mut conn = self.driver.get_conn_with_timeout().await.map_err(db)?;
        let engine: Option<String> = conn
            .exec_first("SELECT ENGINE FROM INFORMATION_SCHEMA.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME='aip_effects'", (&self.schema,))
            .await
            .map_err(db)?;
        let key: Option<Option<String>> = conn
            .exec_first(
                "SELECT GROUP_CONCAT(COLUMN_NAME ORDER BY SEQ_IN_INDEX SEPARATOR ',') FROM INFORMATION_SCHEMA.STATISTICS \
             WHERE TABLE_SCHEMA=? AND TABLE_NAME='aip_effects' AND INDEX_NAME='PRIMARY'",
                (&self.schema,),
            )
            .await
            .map_err(db)?;
        if engine.as_deref() != Some("InnoDB") || key.flatten().as_deref() != Some("run_id,effect_key") {
            return Err("WIRE.NOT_AVAILABLE");
        }
        let _: Vec<mysql_async::Row> = conn
            .query(format!("SELECT run_id,effect_key,request_digest,state,result FROM {} WHERE 1=0", self.table("aip_effects")))
            .await
            .map_err(db)?;
        if self.declares("events.") {
            for (table, columns) in [
                ("aip_event_streams", "owner,stream,head,retained_from"),
                ("aip_event_log", "owner,stream,cursor_value,idempotency_key,payload,created_at"),
                ("aip_event_keys", "owner,stream,idempotency_key,cursor_value,payload_digest"),
            ] {
                let engine: Option<String> = conn
                    .exec_first("SELECT ENGINE FROM INFORMATION_SCHEMA.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME=?", (&self.schema, table))
                    .await
                    .map_err(db)?;
                if engine.as_deref() != Some("InnoDB") {
                    return Err("WIRE.NOT_AVAILABLE");
                }
                let _: Vec<mysql_async::Row> =
                    conn.query(format!("SELECT {columns} FROM {} WHERE 1=0", self.table(table))).await.map_err(|_| "WIRE.NOT_AVAILABLE")?;
            }
        }
        if self.file_uploads || self.declares("files.") {
            let engine: Option<String> = conn
                .exec_first("SELECT ENGINE FROM INFORMATION_SCHEMA.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME='aip_managed_files'", (&self.schema,))
                .await
                .map_err(db)?;
            if engine.as_deref() != Some("InnoDB") {
                return Err("WIRE.NOT_AVAILABLE");
            }
            let _: Vec<mysql_async::Row> = conn
                .query(format!(
                    "SELECT handle,owner,bucket,name,object_key,media_type,content,expires_at,created_at FROM {} WHERE 1=0",
                    self.table("aip_managed_files")
                ))
                .await
                .map_err(|_| "WIRE.NOT_AVAILABLE")?;
        }
        if self.messaging.enabled || self.declares("messages.") {
            let engine: Option<String> = conn
                .exec_first("SELECT ENGINE FROM INFORMATION_SCHEMA.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME='aip_message_queue'", (&self.schema,))
                .await
                .map_err(db)?;
            if engine.as_deref() != Some("InnoDB") {
                return Err("WIRE.NOT_AVAILABLE");
            }
            let _: Vec<mysql_async::Row> = conn
                .query(format!(
                    "SELECT id,owner,queue,idempotency_key,payload,payload_digest,state,deliveries,max_deliveries,lease_epoch,lease_owner,lease_token,\
                     lease_until,available_at,expires_at,last_error,acknowledged_at,created_at FROM {} WHERE 1=0",
                    self.table("aip_message_queue")
                ))
                .await
                .map_err(|_| "WIRE.NOT_AVAILABLE")?;
        }
        Ok(())
    }

    /// True when a job of the contract declares a capability with this prefix, so its infrastructure must exist.
    fn declares(&self, prefix: &str) -> bool {
        spike_v1_fixture::jobs::job_holds_domain(&self.facts, prefix)
    }

    /// True when a job declares exactly this capability.
    fn exposes(&self, capability: &str) -> bool {
        spike_v1_fixture::jobs::job_holds(&self.facts, capability)
    }

    fn messages(&self) -> Result<aip_migrate::mysql_messages::MysqlMessageStore> {
        aip_migrate::mysql_messages::MysqlMessageStore::new(&self.schema).map_err(|_| "WIRE.DB_UNAVAILABLE")
    }

    /// Publishes inside the caller's fenced transaction. The per-owner quota is checked under a bucket lock so two publishers
    /// cannot both pass it; a replay of a key that already exists skips the quota, like on PostgreSQL.
    #[allow(clippy::too_many_arguments)]
    async fn publish_message(
        &self,
        tx: &mut Transaction<'static>,
        owner: &str,
        queue: &str,
        key: &str,
        payload: Value,
        delay_ms: i64,
        ttl_ms: i64,
        max_deliveries: i32,
    ) -> Result<Value> {
        let digest = spike_v1_fixture::digest(&json!(["aip-messages", self.schema, owner]));
        let bucket = u64::from_str_radix(&digest[..8], 16).map_err(db)? % 1000;
        let locked: Option<u64> =
            tx.exec_first(format!("SELECT bucket FROM {} WHERE bucket=? FOR UPDATE", self.table("aip_tx_locks")), (bucket,)).await.map_err(db)?;
        if locked.is_none() {
            return Err("WIRE.DB_UNAVAILABLE");
        }
        let usage: Option<(i64, i64, i64)> = tx
            .exec_first(
                format!(
                    "SELECT COUNT(*), CAST(COALESCE(SUM(LENGTH(CAST(payload AS CHAR))),0) AS SIGNED), \
                     CAST(COALESCE(MAX(CAST(queue AS BINARY)=CAST(? AS BINARY) AND CAST(idempotency_key AS BINARY)=CAST(? AS BINARY)),0) AS SIGNED) \
                     FROM {} WHERE CAST(owner AS BINARY)=CAST(? AS BINARY) AND expires_at>UTC_TIMESTAMP(6)",
                    self.table("aip_message_queue")
                ),
                (queue, key, owner),
            )
            .await
            .map_err(db)?;
        let (count, bytes, existing) = usage.ok_or("WIRE.DB_UNAVAILABLE")?;
        if existing == 0 && (count >= 1000 || bytes + payload.to_string().len() as i64 > 64 * 1024 * 1024) {
            return Err("WIRE.QUOTA_EXCEEDED");
        }
        let message = self
            .messages()?
            .enqueue(
                tx,
                aip_execution::messages::NewMessage {
                    owner: owner.into(),
                    queue: queue.into(),
                    key: key.into(),
                    payload,
                    max_deliveries,
                    ttl_ms,
                    delay_ms,
                },
            )
            .await
            .map_err(message_error)?;
        Ok(json!({"message":message}))
    }

    /// Lets clients put files through `/files/put`, like `workers.enable_file_uploads`.
    pub(crate) fn with_file_uploads(mut self, enabled: bool) -> Self {
        self.file_uploads = enabled;
        self
    }

    fn files(&self) -> Result<aip_migrate::mysql_files::MysqlFileStore> {
        Ok(aip_migrate::mysql_files::MysqlFileStore::new(&self.schema).map_err(|_| "WIRE.DB_UNAVAILABLE")?.with_scans(self.file_scan.is_some()))
    }

    /// Per-owner file quota under a bucket lock: 100 files and 10 MiB, expired files not counted, and a re-put of a name that
    /// already exists never counts as a new file.
    async fn file_budget(&self, tx: &mut Transaction<'static>, owner: &str, bucket: &str, name: &str, size: i64, object_key: &str) -> Result<()> {
        let digest = spike_v1_fixture::digest(&json!(["aip-files", self.schema, owner]));
        let slot = u64::from_str_radix(&digest[..8], 16).map_err(db)? % 1000;
        let locked: Option<u64> =
            tx.exec_first(format!("SELECT bucket FROM {} WHERE bucket=? FOR UPDATE", self.table("aip_tx_locks")), (slot,)).await.map_err(db)?;
        if locked.is_none() {
            return Err("WIRE.DB_UNAVAILABLE");
        }
        let files = self.files()?;
        files.expire_owner(tx, owner).await.map_err(file_error)?;
        let (count, bytes, existing) = files.usage(tx, owner, bucket, name, object_key).await.map_err(file_error)?;
        if !existing && (count >= 100 || bytes.saturating_add(size) > 10 * 1024 * 1024) {
            return Err("WIRE.QUOTA_EXCEEDED");
        }
        Ok(())
    }

    /// Stores the file of a put request for `owner`. A job's copy is scoped by its run and effect so a retry converges on it and
    /// expires a day after the run's deadline; a client's copy keeps its first deadline across identical re-puts.
    async fn put_file(
        &self,
        tx: &mut Transaction<'static>,
        owner: &str,
        bucket: &str,
        input: &Value,
        run: Option<&aip_execution::Lease>,
        key_scope: &str,
    ) -> Result<(aip_execution::files::ManagedFile, Option<&'static str>)> {
        let name = text(input, "name")?;
        let bytes = decode_base64(input)?;
        if let Some(policy) = self.file_policies.get(bucket) {
            policy.check(name, text(input, "mediaType")?, &bytes).map_err(|_| "WIRE.FILE_REJECTED")?;
        }
        let object_key = run.map(|run| spike_v1_fixture::digest(&json!([run.run_id.to_string(), key_scope]))).unwrap_or_default();
        self.file_budget(tx, owner, bucket, name, bytes.len() as i64, &object_key).await?;
        let expires = match run {
            Some(run) => {
                let deadline: Option<i64> = tx
                    .exec_first(
                        format!(
                            "SELECT CAST(TIMESTAMPDIFF(SECOND,'1970-01-01 00:00:00',run_deadline) AS SIGNED) FROM {} WHERE id=?",
                            self.table("aip_jobs")
                        ),
                        (run.run_id.to_string(),),
                    )
                    .await
                    .map_err(db)?;
                deadline.and_then(|value| value.checked_add(86_400)).ok_or("WIRE.DB_UNAVAILABLE")?
            }
            None => match self.files()?.expiry_of(tx, owner, bucket, name, &object_key).await.map_err(file_error)? {
                Some(expires) => expires,
                None => {
                    let now: Option<i64> =
                        tx.query_first("SELECT CAST(TIMESTAMPDIFF(SECOND,'1970-01-01 00:00:00',UTC_TIMESTAMP()) AS SIGNED)").await.map_err(db)?;
                    now.and_then(|value| value.checked_add(86_400)).ok_or("WIRE.DB_UNAVAILABLE")?
                }
            },
        };
        let files = self.files()?;
        let file =
            files.put_scoped(tx, owner, bucket, name, text(input, "mediaType")?, &bytes, Some(expires), &object_key).await.map_err(file_error)?;
        // In the same transaction as the bytes: a quarantined file never exists for a moment without its scan row.
        let scan = if self.file_scan.as_ref().is_some_and(|scan| scan.buckets.contains(bucket)) {
            Some(files.quarantine(tx, &file.handle).await.map_err(file_error)?)
        } else {
            None
        };
        Ok((file, scan))
    }

    fn events(&self) -> Result<aip_migrate::mysql_events::MysqlEventStore> {
        aip_migrate::mysql_events::MysqlEventStore::new(&self.schema).map_err(|_| "WIRE.DB_UNAVAILABLE")
    }

    fn store(&self) -> Result<MysqlJobStore> {
        MysqlJobStore::new(&self.schema).map_err(store_error)
    }
    fn table(&self, table: &str) -> String {
        format!("`{}`.`{table}`", self.schema)
    }
    fn contract(&self) -> String {
        spike_v5_sdk::contract_fingerprint_with_all_extensions(&self.facts, self.wire)
    }
    fn policy(&self, name: &str) -> spike_v6_transport::triggers::JobPolicy {
        self.policies.get(name).copied().unwrap_or_default()
    }

    fn backoff(&self, name: &str) -> aip_execution::job_backoff::BackoffPolicy {
        self.backoffs.get(name).copied().unwrap_or_default()
    }

    fn bundle(&self) -> Result<String> {
        let files = spike_v6_transport::relational_jobs::extension_file_digests(&self.workers.dir)?;
        let mut bundle=json!([
            "aip-mysql-managed-execution/2",
            format!("{:?}", self.workers.lang),
            spike_v4_worker::worker_abi_digest(),
            files,
            format!("{:?}", self.launch.isolation),
            self.launch.runtime_executable,
            self.launch.read_only_paths,
            self.launch.environment.iter().collect::<std::collections::BTreeMap<_, _>>(),
            self.launch.cgroup_root,
            self.launch.resource_limits.map(|limits| json!({"memoryBytes":limits.memory_bytes,"pidsMax":limits.pids_max,
                "cpuQuotaMicros":limits.cpu_quota_micros,"cpuPeriodMicros":limits.cpu_period_micros}))
        ]);
        // D8b is an explicit behavior change. The existing MySQL default bundle
        // bytes are preserved; only the opted provider retry contract adds a fence.
        if let Some(broker)=self.broker.as_ref().filter(|broker|broker.has_status_retries()) {
            bundle.as_array_mut().expect("bundle array").push(json!({"answeredStatusRetryBroker":broker.fingerprint()}));
        }
        Ok(spike_v1_fixture::digest(&bundle))
    }

    async fn begin(&self, grant: &DurablePrincipal) -> Result<FencedMysqlTransaction> {
        let mut fenced = self.driver.begin_fenced_write_transaction(&self.fence, true).await.map_err(fence_error)?;
        let tx = fenced.as_mut().map_err(db)?;
        tx.query_drop("SET SESSION time_zone = '+00:00', SESSION innodb_lock_wait_timeout = 2, SESSION max_execution_time = 5000")
            .await
            .map_err(db)?;
        self.check_grant(tx, grant).await?;
        Ok(fenced)
    }

    async fn check_grant(&self, tx: &mut Transaction<'static>, grant: &DurablePrincipal) -> Result<()> {
        let row: Option<(i64, i64, i64, String, String)> = tx
            .exec_first(
                format!(
                    "SELECT actor_id,enabled,min_iat,issuer,subject FROM {} WHERE issuer=? AND subject=? FOR SHARE",
                    self.table("aip_principals")
                ),
                (&grant.issuer, &grant.subject),
            )
            .await
            .map_err(db)?;
        if !row.is_some_and(|(actor, enabled, floor, issuer, subject)| {
            grant.matches_binding(actor, enabled == 1, floor) && grant.matches_identity(&issuer, &subject)
        }) {
            return Err("WIRE.UNAUTHENTICATED");
        }
        if self.facts["actorMode"] != "principal" {
            let actor = self.facts["actor"].as_str().ok_or("WIRE.BAD_CONFIGURATION")?;
            let view = self.table(&sqlgen::snake(actor));
            let sql = if spike_v2_read::id_wire::id_kind(&self.facts, actor) == "uuid" {
                format!("SELECT 1 FROM {view} a JOIN {} i ON i.resource_id=a.id WHERE i.id=? FOR SHARE", self.table("aip_actor_identities"))
            } else {
                format!("SELECT 1 FROM {view} WHERE id=? FOR SHARE")
            };
            let present: Option<i64> = tx.exec_first(sql, (grant.actor_id,)).await.map_err(db)?;
            if present.is_none() {
                return Err("WIRE.UNAUTHENTICATED");
            }
        }
        Ok(())
    }

    async fn authorize(&self, tx: &mut Transaction<'static>, operation: &str, input: &Value, actor: i64) -> Result<Caller> {
        let now: String =
            tx.query_first("SELECT DATE_FORMAT(UTC_TIMESTAMP(6),'%Y-%m-%dT%H:%i:%s.%fZ')").await.map_err(db)?.ok_or("WIRE.DB_UNAVAILABLE")?;
        let caller = Caller { actor_id: Some(actor), now };
        let plan = spike_v2_read::plan::plan_operation_authorization_in(sqlgen::Dialect::MySql, &self.facts, operation, input, &caller, self.wire)
            .map_err(|error| error.code)?;
        let params: Vec<SqlValue> = plan.params.into_iter().map(|value| value.map_or(SqlValue::NULL, Into::into)).collect();
        let allowed: Option<i64> = tx.exec_first(plan.sql, params).await.map_err(db)?;
        if allowed != Some(1) {
            return Err("WIRE.ACCESS_DENIED");
        }
        Ok(caller)
    }

    /// BIZ-03: the first failed `require ... else NAME` item of an operation as a tagged refusal, or `None` when it declares none or all hold.
    /// Evaluated once at admission and only after `allow` passed.
    async fn requirement_refusal(&self, tx: &mut Transaction<'static>, operation: &str, input: &Value, caller: &Caller) -> Result<Option<Reject>> {
        let Some(requirements) =
            spike_v2_read::plan::plan_operation_requirements_in(sqlgen::Dialect::MySql, &self.facts, operation, input, caller, self.wire)
                .map_err(|error| error.code)?
        else {
            return Ok(None);
        };
        let params: Vec<SqlValue> =
            requirements.plan.params.iter().map(|value| value.as_ref().map_or(SqlValue::NULL, |text| text.clone().into())).collect();
        let row = tx.exec_first::<mysql_async::Row, _, _>(requirements.plan.sql.clone(), params).await.map_err(db)?.ok_or("WIRE.DB_UNAVAILABLE")?;
        let flag = |i: usize| row.get_opt::<i64, _>(i).and_then(std::result::Result::ok).map(|value| value == 1);
        Ok(requirements.first_failed(flag).map(|error| spike_v3_write::refusal::declared(&self.facts, error)))
    }

    /// Top-level admission: a refusal keeps its appCode and text for the request handler (`rule_refusal::scoped`); the code alone travels
    /// as `&'static str`.
    async fn check_requirements(&self, tx: &mut Transaction<'static>, operation: &str, input: &Value, caller: &Caller) -> Result<()> {
        match self.requirement_refusal(tx, operation, input, caller).await? {
            Some(refusal) => Err(spike_v6_transport::rule_refusal::stash(refusal)),
            None => Ok(()),
        }
    }

    async fn commit(fenced: FencedMysqlTransaction) -> Result<()> {
        fenced.commit_classified(|| ()).await.map_err(|failure| match failure {
            CommitFailure::Unknown => "WIRE.COMMIT_UNKNOWN",
            _ => "WIRE.DB_UNAVAILABLE",
        })
    }

    // UTC_TIMESTAMP is fixed at statement start in MySQL. A locking query
    // can wait until after that timestamp is no longer an eligible lease.
    async fn check_live_lease_row(&self, tx: &mut Transaction<'static>, lease: &aip_execution::Lease) -> Result<()> {
        let row: Option<i64> = tx
            .exec_first(
                format!(
                    "SELECT 1 FROM {} WHERE id=? AND lease_epoch=? AND CAST(lease_owner AS BINARY)=CAST(? AS BINARY) AND CAST(owner AS BINARY)=CAST(? AS BINARY) AND state='RUNNING' \
             AND lease_until>UTC_TIMESTAMP(6) AND attempt_deadline>UTC_TIMESTAMP(6) AND run_deadline>UTC_TIMESTAMP(6) FOR UPDATE",
                    self.table("aip_jobs")
                ),
                (lease.run_id.to_string(), lease.epoch, &lease.worker, &lease.owner),
            )
            .await
            .map_err(db)?;
        if row.is_none() {
            return Err("WIRE.LEASE_LOST");
        }
        Ok(())
    }

    async fn locked_lease(&self, tx: &mut Transaction<'static>, lease: &aip_execution::Lease) -> Result<()> {
        self.check_live_lease_row(tx, lease).await?;
        if lease.deployment != self.deployment || lease.contract != self.contract() {
            return Err("WIRE.DEPLOYMENT_CHANGED");
        }
        if lease.implementation != self.bundle()? {
            return Err("WIRE.IMPLEMENTATION_CHANGED");
        }
        // The first SELECT owns the row now. Use a new statement clock
        // after the lock wait and implementation check, also on final commit.
        self.check_live_lease_row(tx, lease).await
    }

    async fn request(&self, path: &str, body: &Value, grant: &DurablePrincipal) -> Result<Value> {
        let mut fenced = match self.begin(grant).await {
            Ok(fenced) => fenced,
            Err(code) => {
                // The fence did not return an owned transaction to roll back.
                clear_retry_candidate();
                return Err(code);
            }
        };
        let response = match fenced.as_mut() {
            Ok(tx) => self.request_in(tx, path, body, grant).await,
            Err(error) => Err(db(error)),
        };
        Self::finish_request(fenced, response).await
    }

    async fn finish_request(fenced: FencedMysqlTransaction, response: Result<Value>) -> Result<Value> {
        match response {
            Ok(value) => {
                // Never let a statement error from before COMMIT authorize
                // replay after a commit failure, especially a lost reply.
                clear_retry_candidate();
                Self::commit(fenced).await?;
                Ok(value)
            }
            Err(code) => {
                // mysql_async can defer rollback on drop. Await explicit
                // rollback before the outer loop may acquire a new transaction.
                if fenced.rollback().await.is_ok() {
                    confirm_rollback();
                } else {
                    clear_retry_candidate();
                }
                Err(code)
            }
        }
    }

    async fn request_in(&self, tx: &mut Transaction<'static>, path: &str, body: &Value, grant: &DurablePrincipal) -> Result<Value> {
        let owner = owner(grant);
        let store = self.store()?;
        let response = match path {
            "/jobs/enqueue" => {
                if !exact(body, &["operation", "input", "key", "delayMs"]) {
                    return Err("WIRE.BAD_REQUEST");
                }
                let name = text(body, "operation")?;
                let key = text(body, "key")?;
                let delay = body["delayMs"].as_i64().ok_or("WIRE.BAD_REQUEST")?;
                let mut run = self.submit(tx, grant, name, &body["input"], key, delay, None).await?;
                // Replaying an enqueue must not return a terminal receipt
                // that contradicts the effect journal.
                if matches!(run.state.as_str(), "FAILED" | "CANCELLED" | "SUCCEEDED") && self.pending(tx, &run.id).await? {
                    spike_v6_transport::relational_jobs::project_unsettled_run(&mut run, false);
                }
                json!({"ok":true,"run":run})
            }
            "/jobs/status" | "/jobs/cancel" | "/jobs/result" => {
                if !exact(body, &["id"]) {
                    return Err("WIRE.BAD_REQUEST");
                }
                let id = text(body, "id")?;
                let mut run = if path == "/jobs/cancel" { store.cancel(tx, id, &owner).await } else { store.status(tx, id, &owner).await }
                    .map_err(store_error)?
                    .ok_or("WIRE.NOT_FOUND")?;
                if path == "/jobs/result" {
                    if run.state == "SUCCEEDED" && self.pending(tx, &run.id).await? {
                        return Err("WIRE.JOB_FAILED");
                    }
                    let result = store.result(tx, id, &owner).await.map_err(store_error)?.ok_or(match run.state.as_str() {
                        "SUCCEEDED" => "WIRE.RESULT_EXPIRED",
                        "FAILED" => "WIRE.JOB_FAILED",
                        _ => "WIRE.JOB_NOT_READY",
                    })?;
                    let stored: Option<(String, String, String)> = tx
                        .exec_first(
                            format!(
                                "SELECT CAST(input AS CHAR),contract_digest,deployment_digest FROM {} WHERE id=? AND CAST(owner AS BINARY)=CAST(? AS BINARY)",
                                self.table("aip_jobs")
                            ),
                            (&run.id, &owner),
                        )
                        .await
                        .map_err(db)?;
                    let (input, contract, deployment) = stored.ok_or("WIRE.NOT_FOUND")?;
                    if contract != self.contract() || deployment != self.deployment {
                        return Err("WIRE.DEPLOYMENT_CHANGED");
                    }
                    self.authorize(tx, &result.operation, &serde_json::from_str::<Value>(&input).map_err(db)?, grant.actor_id).await?;
                    result.wire_success()
                } else {
                    if matches!(run.state.as_str(), "FAILED" | "CANCELLED" | "SUCCEEDED") && self.pending(tx, &run.id).await? {
                        if path == "/jobs/cancel" && run.state == "CANCELLED" {
                            tx.exec_drop(
                                format!("UPDATE {} SET state='FAILED',error='WIRE.CANCELLATION_UNCONFIRMED' WHERE id=? AND CAST(owner AS BINARY)=CAST(? AS BINARY) AND state='CANCELLED'", self.table("aip_jobs")),
                                (&run.id, &owner),
                            ).await.map_err(db)?;
                            let changed: Option<u64> = tx.query_first("SELECT ROW_COUNT()").await.map_err(db)?;
                            if changed != Some(1) {
                                return Err("WIRE.DB_UNAVAILABLE");
                            }
                        }
                        spike_v6_transport::relational_jobs::project_unsettled_run(&mut run, path == "/jobs/cancel");
                    }
                    if path == "/jobs/cancel" && self.workflows_declared() {
                        // A cancelled workflow stops its children at the next look, not after the idle sleep.
                        self.workflow_store()?.wake(tx, &run.id).await.map_err(store_error)?;
                    }
                    run.output = None;
                    json!({"ok":true,"run":run})
                }
            }
            "/jobs/signal" => self.workflow_signal(tx, grant, body).await?,
            "/events/read" => {
                if !exact(body, &["stream", "after", "limit"]) {
                    return Err("WIRE.BAD_REQUEST");
                }
                let stream = text(body, "stream")?;
                // A stream is exposed to clients only through a job that declares `events.<stream>`.
                if !self.exposes(&format!("events.{stream}")) {
                    return Err("WIRE.NOT_EXPOSED");
                }
                let limit = body["limit"].as_i64().filter(|n| (1..=100).contains(n)).ok_or("WIRE.BAD_VALUE")?;
                let page = self.events()?.scan(tx, &owner, stream, text(body, "after")?, limit).await.map_err(|error| match error {
                    aip_execution::events::Error::CursorExpired => "WIRE.CURSOR_EXPIRED",
                    aip_execution::events::Error::InvalidEvent => "WIRE.BAD_VALUE",
                    _ => "WIRE.DB_UNAVAILABLE",
                })?;
                page.wire_success()
            }
            path if path.starts_with("/oauth/") => {
                spike_v6_transport::oauth_transport::handle(self.user_oauth.as_deref(), &owner, path, body).await?
            }
            "/events/head" => {
                if !exact(body, &["stream"]) {
                    return Err("WIRE.BAD_REQUEST");
                }
                let stream = text(body, "stream")?;
                if !self.exposes(&format!("events.{stream}")) {
                    return Err("WIRE.NOT_EXPOSED");
                }
                let head = self.events()?.head(tx, &owner, stream).await.map_err(|error| match error {
                    aip_execution::events::Error::InvalidEvent => "WIRE.BAD_VALUE",
                    _ => "WIRE.DB_UNAVAILABLE",
                })?;
                json!({"ok":true,"cursor":head})
            }
            "/files/put" => {
                if !self.file_uploads {
                    return Err("WIRE.NOT_EXPOSED");
                }
                if !exact(body, &["bucket", "name", "mediaType", "base64"]) {
                    return Err("WIRE.BAD_REQUEST");
                }
                let bucket = text(body, "bucket")?;
                if !self.exposes(&format!("files.{bucket}")) {
                    return Err("WIRE.NOT_EXPOSED");
                }
                let (file, scan) = self.put_file(tx, &owner, bucket, body, None, "").await?;
                json!({"ok":true,"file":file.wire_metadata(scan)})
            }
            "/files/get" | "/files/delete" => {
                use base64::Engine as _;
                if !exact(body, &["id"]) {
                    return Err("WIRE.BAD_REQUEST");
                }
                let id = text(body, "id")?.parse().map_err(|_| "WIRE.BAD_VALUE")?;
                let files = self.files()?;
                // An owner can delete a file that is still in quarantine or was rejected, but never read it.
                let file = if path == "/files/delete" { files.get_any(tx, &owner, &id).await } else { files.get(tx, &owner, &id, None).await }
                    .map_err(file_error)?
                    .ok_or("WIRE.NOT_FOUND")?;
                if !self.exposes(&format!("files.{}", file.bucket)) {
                    return Err("WIRE.NOT_EXPOSED");
                }
                if path == "/files/delete" {
                    files.delete(tx, &owner, &id).await.map_err(file_error)?;
                    json!({"ok":true,"deleted":true})
                } else {
                    json!({"ok":true,"file":file.wire_metadata(None),"base64":base64::engine::general_purpose::STANDARD.encode(&file.bytes)})
                }
            }
            path if path.starts_with("/messages/") => self.messages_request(tx, &owner, path, body).await?,
            _ => return Err("WIRE.NOT_FOUND"),
        };
        Ok(response)
    }

    /// The client side of the message queues. A queue is exposed only through a job that declares `messages.<queue>`, and
    /// publishing and consuming are separate switches that default to off.
    async fn messages_request(&self, tx: &mut Transaction<'static>, owner: &str, path: &str, body: &Value) -> Result<Value> {
        use aip_execution::messages::MessageLease;
        if !self.messaging.enabled {
            return Err("WIRE.NOT_EXPOSED");
        }
        match path {
            "/messages/enqueue" if !self.messaging.client_publish => return Err("WIRE.NOT_EXPOSED"),
            "/messages/claim" | "/messages/ack" | "/messages/nack" | "/messages/dead" | "/messages/redrive" if !self.messaging.client_consume => {
                return Err("WIRE.NOT_EXPOSED");
            }
            "/messages/enqueue" | "/messages/claim" | "/messages/ack" | "/messages/nack" | "/messages/dead" | "/messages/redrive" => {}
            _ => return Err("WIRE.NOT_FOUND"),
        }
        let queue = text(body, "queue")?;
        if !self.exposes(&format!("messages.{queue}")) {
            return Err("WIRE.NOT_EXPOSED");
        }
        let store = self.messages()?;
        let mut out = match path {
            "/messages/enqueue" => {
                shape(body, &["queue", "key", "payload"], &["delayMs", "ttlMs", "maxDeliveries"])?;
                self.publish_message(
                    tx,
                    owner,
                    queue,
                    text(body, "key")?,
                    body["payload"].clone(),
                    number(body, "delayMs", 0, 0, 86_400_000)?,
                    number(body, "ttlMs", 86_400_000, 1, 86_400_000)?,
                    number(body, "maxDeliveries", 3, 1, 100)? as i32,
                )
                .await?
            }
            "/messages/claim" => {
                shape(body, &["queue", "worker"], &["leaseMs"])?;
                json!({"lease":store.claim(tx, owner, queue, text(body, "worker")?, number(body, "leaseMs", 30_000, 100, 300_000)?).await.map_err(message_error)?})
            }
            "/messages/ack" | "/messages/nack" => {
                shape(body, &["queue", "lease"], if path.ends_with("nack") { &["error"] } else { &[] })?;
                let mut lease: MessageLease = serde_json::from_value(body["lease"].clone()).map_err(|_| "WIRE.BAD_REQUEST")?;
                lease.owner = owner.into();
                lease.queue = queue.into();
                if path.ends_with("/ack") {
                    json!({"acknowledged":store.ack(tx, &lease).await.map_err(message_error)?})
                } else {
                    let error = body.get("error").map_or(Ok("WIRE.CONSUMER_FAILED"), |value| value.as_str().ok_or("WIRE.BAD_REQUEST"))?;
                    json!({"released":store.nack(tx, &lease, error).await.map_err(message_error)?})
                }
            }
            "/messages/dead" => {
                shape(body, &["queue"], &["limit", "after"])?;
                let after = body.get("after").map(|value| value.as_str().ok_or("WIRE.BAD_REQUEST")).transpose()?;
                serde_json::to_value(
                    store.dead_letters_after(tx, owner, queue, after, number(body, "limit", 100, 1, 100)?).await.map_err(message_error)?,
                )
                .map_err(|_| "WIRE.INTERNAL")?
            }
            _ => {
                shape(body, &["queue", "id"], &["maxDeliveries"])?;
                json!({"redriven":store.redrive(tx, owner, queue, text(body, "id")?, number(body, "maxDeliveries", 3, 1, 100)? as i32).await.map_err(message_error)?})
            }
        };
        out["ok"] = json!(true);
        Ok(out)
    }

    /// Accepts one durable job inside the caller's fenced transaction. A user enqueue and a server trigger share every check
    /// that protects the business data; a trigger only skips the two that guard server-minted keys and verified inputs.
    #[allow(clippy::too_many_arguments)]
    async fn submit(
        &self,
        tx: &mut Transaction<'static>,
        grant: &DurablePrincipal,
        name: &str,
        input: &Value,
        key: &str,
        delay: i64,
        trigger: Option<&Trigger>,
    ) -> Result<aip_execution::Run> {
        spike_v4_worker::validate_job(&self.facts, name, input, self.wire).map_err(|error| error.code)?;
        if !valid_key(key) || !(0..=86_400_000).contains(&delay) {
            return Err("WIRE.BAD_VALUE");
        }
        if trigger.is_none() {
            // Trigger keys are minted by the server, and a trigger's operation trusts input the server verified (signed body,
            // configured schedule input, committed outbox row). A user who passes the operation's `allow` may do neither.
            if spike_v6_transport::triggers::RESERVED_KEY_PREFIXES.iter().any(|prefix| key.starts_with(prefix)) {
                return Err("WIRE.BAD_VALUE");
            }
            if self.triggers.targets_operation(name) {
                return Err("WIRE.ACCESS_DENIED");
            }
        }
        let caller = self.authorize(tx, name, input, grant.actor_id).await?;
        let owner = owner(grant);
        let digest = spike_v1_fixture::digest(&json!(["aip-jobs", self.schema, owner]));
        let bucket = u64::from_str_radix(&digest[..8], 16).map_err(db)? % 1000;
        let locked: Option<u64> =
            tx.exec_first(format!("SELECT bucket FROM {} WHERE bucket=? FOR UPDATE", self.table("aip_tx_locks")), (bucket,)).await.map_err(db)?;
        if locked.is_none() {
            return Err("WIRE.DB_UNAVAILABLE");
        }
        let contract = self.contract();
        // Use the same byte-exact key as the store's unique index. SQL
        // collation equality can otherwise treat a distinct key as a replay.
        let key_digest = aip_migrate::mysql_jobs::job_key_digest(&owner, name, &contract, &self.deployment, key);
        let replay: Option<i64> =
            tx.exec_first(format!("SELECT 1 FROM {} WHERE key_digest=?", self.table("aip_jobs")), (&key_digest,)).await.map_err(db)?;
        if replay.is_none() {
            // BIZ-03: declared requirements run after `allow` and only for a run that does not exist yet (a retry replays).
            self.check_requirements(tx, name, input, &caller).await?;
            let counts: Option<(i64, i64, i64, i64)> = tx
                .exec_first(
                    format!(
                        "SELECT COUNT(*),COALESCE(SUM(state IN ('QUEUED','RUNNING','CANCEL_REQUESTED')),0), \
                         COALESCE(SUM(state IN ('QUEUED','RUNNING','CANCEL_REQUESTED') OR result_expires_at>UTC_TIMESTAMP(6)),0), \
                         COALESCE(SUM(CASE WHEN state IN ('QUEUED','RUNNING','CANCEL_REQUESTED') OR result_expires_at>UTC_TIMESTAMP(6) \
                         THEN OCTET_LENGTH(CAST(input AS CHAR))+COALESCE(OCTET_LENGTH(CAST(output AS CHAR)),0) ELSE 0 END),0) FROM {} WHERE owner = ? AND CAST(owner AS BINARY)=CAST(? AS BINARY)",
                        self.table("aip_jobs")
                    ),
                    (&owner, &owner),
                )
                .await
                .map_err(db)?;
            let (total, active, held, bytes) = counts.ok_or("WIRE.DB_UNAVAILABLE")?;
            if active < 0 || held < active || total < held || bytes < 0 {
                return Err("WIRE.DB_UNAVAILABLE");
            }
            // Trigger traffic is unbounded over time. A retained-history cap would silently stop every trigger that shares the
            // service principal, while the active and payload bounds still limit its load. The row cap counts the jobs that still hold a
            // result: finished jobs whose result expired stay 30 days as tombstones that only remember idempotency keys.
            if (trigger.is_none() && held >= self.jobs_retained)
                || active >= 100
                || bytes.saturating_add(input.to_string().len() as i64) > 64 * 1024 * 1024
            {
                return Err("WIRE.QUOTA_EXCEEDED");
            }
        }
        let trace = aip_execution::trace_context::current().unwrap_or_else(aip_execution::trace_context::TraceContext::generate).job_value();
        if let Some(spec) = aip_execution::workflow::Spec::from_facts(&self.facts["operations"][name]) {
            // FLOW-02: compensation is PostgreSQL only until a live MySQL twin exists. Refuse rather than run a saga uncompensated.
            if spec.has_compensation() {
                return Err("WIRE.NOT_AVAILABLE");
            }
            // Defer only the first coordinator pass, never the children or expiry budget.
            aip_execution::durable_admission::validate_workflow_delay(delay, spec.expire_ms).map_err(store_error)?;
            return self
                .workflow_store()?
                .start(
                    tx,
                    aip_execution::NewRun {
                        owner,
                        actor: grant.actor_id,
                        grant: serde_json::to_value(grant).map_err(db)?,
                        operation: name.into(),
                        contract,
                        deployment: self.deployment.clone(),
                        implementation: aip_execution::workflow::IMPLEMENTATION.into(),
                        input: input.clone(),
                        key: key.into(),
                        timeout_ms: spec.expire_ms,
                        max_attempts: 1,
                        ttl_ms: 86_400_000,
                        delay_ms: delay,
                        trace_id: Some(trace),
                    },
                    &spec,
                )
                .await
                .map_err(store_error);
        }
        let run = self
            .store()?
            .enqueue_with_backoff(
                tx,
                aip_execution::NewRun {
                    owner,
                    actor: grant.actor_id,
                    grant: serde_json::to_value(grant).map_err(db)?,
                    operation: name.into(),
                    contract,
                    deployment: self.deployment.clone(),
                    implementation: self.bundle()?,
                    input: input.clone(),
                    key: key.into(),
                    timeout_ms: self.facts["operations"][name]["deadlineMs"].as_i64().ok_or("WIRE.BAD_CONFIGURATION")?,
                    max_attempts: self.policy(name).max_attempts,
                    ttl_ms: 86_400_000,
                    delay_ms: delay,
                    trace_id: Some(trace),
                },
                self.backoff(name),
            )
            .await
            .map_err(store_error)?;
        if let Some((outbox_id, created_us)) = trigger.and_then(|trigger| trigger.outbox_id) {
            // Match the exact scanned row; a reused id or wrong receipt must
            // not silently acknowledge this job. Keep the current schema.
            tx.exec_drop(
                format!(
                    "INSERT INTO {} (outbox_id, outbox_created_at, job_id) SELECT id, created_at, ? FROM {} WHERE id=? AND TIMESTAMPDIFF(MICROSECOND, '1970-01-01 00:00:00', created_at)=? \
                     ON DUPLICATE KEY UPDATE outbox_id=outbox_id",
                    self.table("aip_outbox_dispatch"),
                    self.table("aip_outbox")
                ),
                (&run.id, outbox_id, created_us),
            ).await.map_err(db)?;
            let receipt: Option<String> = tx
                .exec_first(
                    format!(
                        "SELECT job_id FROM {} WHERE outbox_id=? AND TIMESTAMPDIFF(MICROSECOND, '1970-01-01 00:00:00', outbox_created_at)=?",
                        self.table("aip_outbox_dispatch")
                    ),
                    (outbox_id, created_us),
                )
                .await
                .map_err(db)?;
            if receipt.as_deref() != Some(run.id.as_str()) {
                return Err("WIRE.IDEMPOTENCY_MISMATCH");
            }
        }
        if let Some(lease) = trigger.and_then(|trigger| trigger.message.as_ref()) {
            // A lost lease means another consumer owns the message now; roll back so only one of them acks it.
            if !self.messages()?.ack(tx, lease).await.map_err(message_error)? {
                return Err("WIRE.LEASE_LOST");
            }
        }
        Ok(run)
    }

    /// The service principal's grant as of now. A disabled or unbound principal accepts nothing.
    async fn service_grant(&self, principal: &spike_v6_transport::triggers::ServicePrincipal) -> Result<DurablePrincipal> {
        let mut conn = self.driver.get_conn_with_timeout().await.map_err(db)?;
        let row: Option<(i64, i64, i64, i64, String, String)> = conn
            .exec_first(
                format!(
                    "SELECT actor_id,enabled,min_iat,UNIX_TIMESTAMP(),issuer,subject FROM {} WHERE issuer=? AND subject=?",
                    self.table("aip_principals")
                ),
                (&principal.issuer, &principal.subject),
            )
            .await
            .map_err(db)?;
        let (actor_id, _, min_iat, issued_at, _, _) =
            row.filter(|row| row.1 == 1 && row.4 == principal.issuer && row.5 == principal.subject).ok_or("WIRE.PRINCIPAL_UNAVAILABLE")?;
        Ok(DurablePrincipal { issuer: principal.issuer.clone(), subject: principal.subject.clone(), actor_id, min_iat, issued_at })
    }

    /// SEC-02: runs one firing of a trigger inside the tenant it acts for (see `durable::in_trigger_tenant`, the PostgreSQL twin): the
    /// tenant is the trigger's configuration, the firing proceeds only while the bound service principal holds an active membership of
    /// it, checked now, and it runs in a request cell of its own, so every connection it takes carries the fence and everything it
    /// queues is owned by that tenant and actor. Without tenancy this is the identity; steps of one firing nest.
    async fn in_trigger_tenant<T>(
        &self,
        principal: &spike_v6_transport::triggers::ServicePrincipal,
        work: impl std::future::Future<Output = Result<T>>,
    ) -> Result<T> {
        use spike_v3_write::tenant_ctx::{TenantContext, current, run_in};
        let Some(tenancy) = self.tenancy.as_ref() else { return work.await };
        let tenant = spike_v6_transport::tenancy::trigger_tenant(Some(tenancy.model.root_kind()), principal.tenant.as_deref())
            .ok()
            .flatten()
            .ok_or("WIRE.TENANT_FORBIDDEN")?;
        if current().is_some_and(|context| context.tenant == tenant) {
            return work.await;
        }
        let grant = self.service_grant(principal).await?;
        let actor = match self.facts["actorMode"] == "principal"
            || spike_v2_read::id_wire::id_kind(&self.facts, self.facts["actor"].as_str().unwrap_or_default()) != "uuid"
        {
            true => grant.actor_id.to_string(),
            false => {
                let mut conn = self.driver.get_conn_with_timeout().await.map_err(db)?;
                let found: Option<String> = conn
                    .exec_first(format!("SELECT i.resource_id FROM {} i WHERE i.id=?", self.table("aip_actor_identities")), (grant.actor_id,))
                    .await
                    .map_err(db)?;
                found.ok_or("WIRE.PRINCIPAL_UNAVAILABLE")?
            }
        };
        let membership = self.membership.as_ref().ok_or("WIRE.TENANT_FORBIDDEN")?;
        match membership.is_member(&actor, &tenant, tokio::time::Instant::now() + std::time::Duration::from_secs(5)).await {
            Ok(true) => {}
            Ok(false) => return Err("WIRE.TENANT_FORBIDDEN"),
            Err(()) => return Err("WIRE.DB_UNAVAILABLE"),
        }
        // Boxed with its callers' bodies: the relay loops poll these, and a debug build would otherwise inflate their frames.
        Box::pin(run_in(Some(TenantContext { actor, tenant }), work)).await
    }

    /// The part of an outbox scan that keeps a tenant's handler to its own rows: a `notify` row is this handler's when the row that
    /// caused it is visible through the handler's fence. A row whose source is not a scoped resource stays visible to every handler.
    fn outbox_visibility(&self) -> String {
        let Some(tenancy) = self.tenancy.as_ref() else { return String::new() };
        let scoped: Vec<&String> =
            tenancy.model.scoped_resources().filter(|name| name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')).collect();
        let mut any: Vec<String> = scoped
            .iter()
            .map(|name| {
                format!(
                    "(o.source='{name}' AND EXISTS (SELECT 1 FROM {table} aip_t WHERE CAST(aip_t.id AS CHAR) COLLATE utf8mb4_bin = CAST(o.source_id AS CHAR) COLLATE utf8mb4_bin))",
                    table = self.table(&sqlgen::snake(name))
                )
            })
            .collect();
        let names: Vec<String> = scoped.iter().map(|name| format!("'{name}'")).collect();
        any.push(if names.is_empty() { "TRUE".to_owned() } else { format!("o.source NOT IN ({})", names.join(",")) });
        format!(" AND ({})", any.join(" OR "))
    }

    /// One trigger submission in its own fenced transaction. `begin` re-reads the principal under a shared lock, so a binding
    /// revoked after `service_grant` is still refused.
    async fn submit_trigger(
        &self,
        principal: &spike_v6_transport::triggers::ServicePrincipal,
        name: &str,
        input: &Value,
        key: &str,
        trigger: Trigger,
    ) -> Result<aip_execution::Run> {
        self.in_trigger_tenant(principal, Box::pin(self.submit_trigger_in_tenant(principal, name, input, key, trigger))).await
    }

    async fn submit_trigger_in_tenant(
        &self,
        principal: &spike_v6_transport::triggers::ServicePrincipal,
        name: &str,
        input: &Value,
        key: &str,
        trigger: Trigger,
    ) -> Result<aip_execution::Run> {
        let grant = self.service_grant(principal).await?;
        let mut fenced = self.begin(&grant).await?;
        let tx = fenced.as_mut().map_err(db)?;
        let run = self.submit(tx, &grant, name, input, key, 0, Some(&trigger)).await?;
        Self::commit(fenced).await?;
        Ok(run)
    }

    /// Turns ready messages of configured queues into jobs, at least once. The job key is the message id, so a message that is
    /// delivered again after a crash between acceptance and ack converges on the same job. Accepting the job and acking the
    /// message commit together; a refused acceptance nacks the message, which ends in the dead letters after its budget.
    async fn relay_messages(&self, worker: &str, start: usize) -> Result<()> {
        let mut first_error = None;
        for handler in spike_v6_transport::relational_jobs::sweep_order(&self.triggers.messages, start) {
            let route_result: Result<()> = self
                .in_trigger_tenant(
                    &handler.principal,
                    Box::pin(async {
                        let owner = match &handler.owner {
                            // Under tenancy an explicit scope is still the tenant's own: an unbound publisher's messages are not consumed here.
                            Some(owner) => spike_v3_write::tenant_ctx::bind_owner(owner.clone()),
                            None => match self.service_grant(&handler.principal).await {
                                Ok(grant) => owner(&grant),
                                Err(code) => {
                                    spike_v6_transport::log_line!("{}", json!({"event":"message_relay_failed","queue":handler.queue,"code":code}));
                                    return Err(code);
                                }
                            },
                        };
                        for _ in 0..MESSAGES_PER_TICK {
                            let lease = {
                                let mut conn = self.driver.get_conn_with_timeout().await.map_err(db)?;
                                self.messages()?
                                    .claim_autocommit(&mut conn, &owner, &handler.queue, worker, MESSAGE_LEASE_MS)
                                    .await
                                    .map_err(message_error)?
                            };
                            let Some(lease) = lease else { break };
                            let message = json!({"id":lease.id,"queue":lease.queue,"payload":lease.payload,"deliveries":lease.deliveries});
                            let key = spike_v6_transport::triggers::message_key(&lease.id);
                            let trigger = Trigger { outbox_id: None, message: Some(lease.clone()) };
                            if let Err(code) = self
                                .submit_trigger(&handler.principal, &handler.operation, &json!({"message":message.to_string()}), &key, trigger)
                                .await
                            {
                                // Older deliveries may have recorded a different delivery count.
                                // Recover only a verified matching message in a fenced transaction,
                                // not any job that happens to occupy the key.
                                if code == "WIRE.IDEMPOTENCY_MISMATCH"
                                    && self.recover_message_ack(&handler.principal, &handler.operation, &key, &lease).await?
                                {
                                    continue;
                                }
                                let mut conn = self.driver.get_conn_with_timeout().await.map_err(db)?;
                                spike_v6_transport::log_line!("{}", json!({"event":"message_dispatch_failed","queue":handler.queue,"code":code}));
                                let _ = self.messages()?.nack(&mut conn, &lease, code).await;
                                return Err(code);
                            }
                        }
                        Ok(())
                    }),
                )
                .await;
            if let Err(code) = route_result {
                spike_v6_transport::log_line!("{}", json!({"event":"message_route_failed","queue":handler.queue,"code":code}));
            }
            spike_v6_transport::relational_jobs::remember_route_failure(&mut first_error, route_result);
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Recover a legacy redelivery only if the accepted input identifies
    /// exactly this immutable message. ACK and authorization share a fence.
    async fn recover_message_ack(
        &self,
        principal: &spike_v6_transport::triggers::ServicePrincipal,
        operation: &str,
        key: &str,
        lease: &aip_execution::messages::MessageLease,
    ) -> Result<bool> {
        let grant = self.service_grant(principal).await?;
        let mut fenced = self.begin(&grant).await?;
        let tx = fenced.as_mut().map_err(db)?;
        let owner = owner(&grant);
        let contract = self.contract();
        let key_digest = aip_migrate::mysql_jobs::job_key_digest(&owner, operation, &contract, &self.deployment, key);
        let stored: Option<(String, String, String, String, String, String)> = tx
            .exec_first(
                format!("SELECT CAST(input AS CHAR),owner,operation,idempotency_key,contract_digest,deployment_digest FROM {} WHERE key_digest=? FOR UPDATE", self.table("aip_jobs")),
                (&key_digest,),
            )
            .await
            .map_err(db)?;
        let Some((input, stored_owner, stored_operation, stored_key, stored_contract, stored_deployment)) = stored else { return Ok(false) };
        if stored_owner != owner
            || stored_operation != operation
            || stored_key != key
            || stored_contract != contract
            || stored_deployment != self.deployment
        {
            return Err("WIRE.IDEMPOTENCY_MISMATCH");
        }
        let input: Value = serde_json::from_str(&input).map_err(db)?;
        if !spike_v6_transport::triggers::message_input_matches(&input, lease) {
            return Ok(false);
        }
        self.authorize(tx, operation, &input, grant.actor_id).await?;
        if !self.messages()?.ack(tx, lease).await.map_err(message_error)? {
            return Err("WIRE.LEASE_LOST");
        }
        Self::commit(fenced).await?;
        Ok(true)
    }

    /// Fires the latest due slot of each schedule once. Older missed slots are skipped by design (coalesced), and the per-slot
    /// job key makes concurrent instances and restarts converge on one run.
    async fn fire_schedules(&self, start: usize) -> Result<()> {
        let mut first_error = None;
        for schedule in spike_v6_transport::relational_jobs::sweep_order(&self.triggers.schedules, start) {
            for slot in schedule.due_slots() {
                let key = spike_v6_transport::triggers::schedule_key(&schedule.name, slot);
                if let Err(code) = self.submit_trigger(&schedule.principal, &schedule.operation, &schedule.input, &key, Trigger::default()).await {
                    spike_v6_transport::log_line!("{}", json!({"event":"schedule_submit_failed","schedule":schedule.name,"code":code}));
                    first_error.get_or_insert(code);
                    break;
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Turns committed `notify` rows of configured topics into jobs. Each topic is scanned separately so a handler that keeps
    /// failing cannot starve the others; each row becomes exactly one job through its key and one dispatch receipt.
    async fn relay_outbox(&self, start: usize) -> Result<()> {
        let mut first_error = None;
        for handler in spike_v6_transport::relational_jobs::sweep_order(&self.triggers.outbox, start) {
            let route_result: Result<()> = self.in_trigger_tenant(&handler.principal, Box::pin(async {
                let rows: Vec<OutboxRow> = {
                    let mut conn = self.driver.get_conn_with_timeout().await.map_err(db)?;
                    conn.query_drop("SET SESSION time_zone = '+00:00'").await.map_err(db)?;
                    conn.exec(
                        format!(
                            "SELECT o.id, o.source, o.source_id, o.recipient_id, DATE_FORMAT(o.created_at, '%Y-%m-%dT%H:%i:%s.%fZ'), \
                             CAST(TIMESTAMPDIFF(MICROSECOND, '1970-01-01 00:00:00', o.created_at) AS SIGNED) FROM {} o \
                             WHERE o.topic=? AND CAST(o.topic AS BINARY)=CAST(? AS BINARY) AND NOT EXISTS (SELECT 1 FROM {} d WHERE d.outbox_id=o.id AND d.outbox_created_at=o.created_at){} ORDER BY o.id LIMIT 50",
                            self.table("aip_outbox"),
                            self.table("aip_outbox_dispatch"),
                            self.outbox_visibility()
                        ),
                        (&handler.topic, &handler.topic),
                    )
                    .await
                    .map_err(db)?
                };
                for (id, source, source_id, recipient_id, created_at, created_us) in rows {
                    let event = json!({"id":id.to_string(),"topic":handler.topic,"source":source,"sourceId":source_id,
                        "recipientId":recipient_id,"createdAt":created_at});
                    let key = spike_v6_transport::triggers::outbox_key(id, created_us);
                    if let Err(code) = self
                        .submit_trigger(
                            &handler.principal,
                            &handler.operation,
                            &json!({"event":event.to_string()}),
                            &key,
                            Trigger { outbox_id: Some((id, created_us)), message: None },
                        )
                        .await
                    {
                        spike_v6_transport::log_line!("{}", json!({"event":"outbox_dispatch_failed","topic":handler.topic,"code":code}));
                        return Err(code);
                    }
                }
                Ok(())
            })).await;
            if let Err(code) = route_result {
                spike_v6_transport::log_line!("{}", json!({"event":"outbox_route_failed","topic":handler.topic,"code":code}));
                spike_v6_transport::relational_jobs::observe_outbox_route_failure(&handler.topic, code);
            }
            spike_v6_transport::relational_jobs::remember_route_failure(&mut first_error, route_result);
        }
        first_error.map_or(Ok(()), Err)
    }

    async fn pending(&self, tx: &mut Transaction<'static>, id: &str) -> Result<bool> {
        let pending: Option<i64> = tx
            .exec_first(
                format!(
                    "SELECT EXISTS(SELECT 1 FROM {} e JOIN {} j ON j.id=e.run_id WHERE e.run_id=? AND {})",
                    self.table("aip_effects"),
                    self.table("aip_jobs"),
                    spike_v6_transport::relational_jobs::MYSQL_UNSETTLED_EFFECT
                ),
                (id,),
            )
            .await
            .map_err(db)?;
        // Only a definite false EXISTS result permits terminal settlement.
        match pending {
            Some(0) => Ok(false),
            Some(1) => Ok(true),
            _ => Err("WIRE.DB_UNAVAILABLE"),
        }
    }

    // UNKNOWN still blocks success and confirmed cancellation. Only a retry decision
    // may proceed, and only when every unresolved row is a trusted repeatable native write.
    async fn pending_only_retryable_native(&self, tx: &mut Transaction<'static>, id: &str) -> Result<bool> {
        let rows: Vec<(String, Option<String>)> = tx
            .exec(
                format!(
                    "SELECT e.state,CAST(e.result AS CHAR) FROM {} e JOIN {} j ON j.id=e.run_id WHERE e.run_id=? AND {}",
                    self.table("aip_effects"),
                    self.table("aip_jobs"),
                    spike_v6_transport::relational_jobs::MYSQL_UNSETTLED_EFFECT
                ),
                (id,),
            )
            .await
            .map_err(db)?;
        Ok(!rows.is_empty()
            && rows.iter().all(|(state, result)| {
                let marker = result.as_deref().and_then(|value| serde_json::from_str::<Value>(value).ok());
                state == "UNKNOWN" && marker.is_some_and(|value| value == retryable_native_unknown())
            }))
    }
}

impl RelationalJobs for MysqlJobs {
    fn handle<'a>(&'a self, path: &'a str, body: &'a Value, grant: &'a DurablePrincipal) -> BackendFuture<'a, Value> {
        Box::pin(async move {
            // Only DB-local idempotent requests may replay a fully rolled
            // back statement conflict. Authorization and fencing rerun each time.
            let (outcome, refusal) = spike_v6_transport::rule_refusal::scoped(retry_request(path, || self.request(path, body, grant))).await;
            match outcome {
                Ok(value) => value,
                Err(spike_v6_transport::rule_refusal::CODE) if refusal.is_some() => spike_v6_transport::rule_refusal::failure(&refusal.unwrap()),
                Err(code) => json!({"ok":false,"code":code}),
            }
        })
    }
    fn install_otlp(&self, exporter: Arc<spike_v6_transport::otlp::OtlpExporter>) {
        let _ = self.otlp.set(exporter);
    }
    fn supervise(self: Arc<Self>) -> BackendFuture<'static, ()> {
        Box::pin(async move { self.run().await })
    }
    fn drains(&self) -> bool {
        true
    }
    fn begin_drain(&self) {
        self.draining.store(true, Ordering::SeqCst);
    }
    fn submit_service<'a>(
        &'a self,
        principal: &'a spike_v6_transport::triggers::ServicePrincipal,
        operation: &'a str,
        input: &'a Value,
        key: &'a str,
    ) -> BackendFuture<'a, Result<aip_execution::Run>> {
        Box::pin(self.submit_trigger(principal, operation, input, key, Trigger::default()))
    }
}

impl MysqlJobs {
    async fn admission(&self, lease: &aip_execution::Lease, grant: &DurablePrincipal) -> Result<(Caller, Option<String>, tokio::time::Instant)> {
        spike_v6_transport::relational_jobs::check_job_grant_identity(grant, lease.actor, &lease.owner)?;
        let mut fenced = self.begin(grant).await?;
        let tx = fenced.as_mut().map_err(db)?;
        self.locked_lease(tx, lease).await?;
        let caller = self.authorize(tx, &lease.operation, &lease.input, lease.actor).await?;
        let public_id = self.actor_public_id(tx, lease.actor).await?;
        self.locked_lease(tx, lease).await?;
        let sample = tokio::time::Instant::now();
        let remaining: i64 = tx
            .exec_first(
                format!(
                    "SELECT TIMESTAMPDIFF(MICROSECOND,UTC_TIMESTAMP(6),LEAST(attempt_deadline,run_deadline)) DIV 1000 FROM {} WHERE id=?",
                    self.table("aip_jobs")
                ),
                (lease.run_id.to_string(),),
            )
            .await
            .map_err(db)?
            .ok_or("WIRE.LEASE_LOST")?;
        let attempt_deadline = spike_v6_transport::relational_jobs::attempt_deadline_from_sample(sample, remaining)?;
        Self::commit(fenced).await?;
        Ok((caller, public_id, attempt_deadline))
    }

    /// The UUID the actor resource stores for the job owner's internal id (None when the actor is keyed by an integer or is the managed
    /// principal): private MongoDB documents belong to that UUID, as they do for a caller of a read or write extension.
    async fn actor_public_id(&self, tx: &mut Transaction<'static>, actor: i64) -> Result<Option<String>> {
        if self.facts["actorMode"] == "principal" {
            return Ok(None);
        }
        let name = self.facts["actor"].as_str().ok_or("WIRE.BAD_CONFIGURATION")?;
        if spike_v2_read::id_wire::id_kind(&self.facts, name) != "uuid" {
            return Ok(None);
        }
        let found: Option<String> =
            tx.exec_first(format!("SELECT i.resource_id FROM {} i WHERE i.id=?", self.table("aip_actor_identities")), (actor,)).await.map_err(db)?;
        Ok(Some(found.ok_or("WIRE.UNAUTHENTICATED")?))
    }

    async fn beat(&self, lease: &aip_execution::Lease, grant: &DurablePrincipal, admitted_public_id: Option<&str>) -> Result<()> {
        spike_v6_transport::relational_jobs::check_job_grant_identity(grant, lease.actor, &lease.owner)?;
        let mut fenced = self.begin(grant).await?;
        let tx = fenced.as_mut().map_err(db)?;
        self.locked_lease(tx, lease).await?;
        self.authorize(tx, &lease.operation, &lease.input, lease.actor).await?;
        if self.actor_public_id(tx, lease.actor).await?.as_deref() != admitted_public_id {
            return Err("WIRE.UNAUTHENTICATED");
        }
        if !self.store()?.heartbeat(tx, lease).await.map_err(store_error)? {
            return Err("WIRE.LEASE_LOST");
        }
        Self::commit(fenced).await
    }

    async fn execute(self: Arc<Self>, lease: aip_execution::Lease) {
        // SEC-02: a run queued under a tenant executes inside that tenant's fence (and finds its own owner string again).
        let owner = lease.owner.clone();
        spike_v3_write::tenant_ctx::run_as_owner(&owner, Box::pin(self.execute_in_tenant(lease))).await;
    }

    async fn execute_in_tenant(self: Arc<Self>, lease: aip_execution::Lease) {
        let started = std::time::Instant::now();
        let grant = serde_json::from_value::<DurablePrincipal>(lease.grant.clone());
        let mut after = None;
        let mut rejection: Option<aip_execution::Rejection> = None;
        let mut admitted_public_id = None;
        let result = async {
            let grant = grant.map_err(|_| "WIRE.UNAUTHENTICATED")?;
            // Admission has no running worker yet, so its database wait must
            // also be bounded rather than consuming a dispatcher slot indefinitely.
            let (caller, public_id, attempt_deadline) =
                tokio::time::timeout(HEARTBEAT_OUTAGE_TOLERANCE, self.admission(&lease, &grant)).await.unwrap_or(Err("WIRE.DB_UNAVAILABLE"))?;
            admitted_public_id = public_id.clone();
            if attempt_deadline <= tokio::time::Instant::now() {
                return Err("WIRE.DEADLINE_EXCEEDED");
            }
            let dir = self.workers.dir.to_str().ok_or("WIRE.BAD_CONFIGURATION")?;
            let mut worker =
                spike_v4_worker::Worker::try_start_configured(self.workers.lang, dir, self.launch.clone()).await.map_err(|_| "WIRE.WORKER_FAILED")?;
            let mut host = JobHost {
                runtime: self.clone(),
                lease: lease.clone(),
                grant: grant.clone(),
                public_id,
                prefix: String::new(),
                depth: 0,
                budget: Arc::new(AtomicUsize::new(0)),
                nested_authorizations: Vec::new(),
            provider_retry: None,
                capabilities: self.facts["operations"][&lease.operation]["access"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(_, granted)| **granted == true)
                    .map(|(key, _)| key.clone())
                    .collect(),
            };
            let result = {
                let future = spike_v6_transport::relational_jobs::within_attempt_deadline(attempt_deadline, async {
                    spike_v4_worker::invoke_job(&mut worker, &self.facts, &lease.operation, &lease.input, &caller, self.wire, &mut host)
                        .await
                        .map_err(|error| {
                            after = spike_v4_worker::retry_after_ms(&error);
                            rejection =
                                spike_v4_worker::job_rejection(&error).map(|(app_code, message)| aip_execution::Rejection { app_code, message });
                            error.code
                        })
                });
                tokio::pin!(future);
                let monitor = async {
                    let mut timer = tokio::time::interval(Duration::from_millis(250));
                    let mut last = tokio::time::Instant::now();
                    loop {
                        let deadline = last + HEARTBEAT_OUTAGE_TOLERANCE;
                        let beat = bounded_heartbeat(deadline, async {
                            timer.tick().await;
                            self.beat(&lease, &grant, admitted_public_id.as_deref()).await
                        })
                        .await;
                        match beat {
                            Ok(()) => last = tokio::time::Instant::now(),
                            Err("WIRE.DB_UNAVAILABLE") if last.elapsed() < HEARTBEAT_OUTAGE_TOLERANCE => {}
                            Err(code) => return Err::<Value, _>(code),
                        }
                    }
                };
                tokio::select! {
                    output=&mut future=>output,
                    output=monitor=>output,
                }
            };
            // Settlement must not claim a successful run or safe retry when
            // the worker exit (or configured cgroup cleanup) is unconfirmed.
            let stopped = worker.stop_checked().await.is_ok();
            spike_v6_transport::relational_jobs::stopped_worker_outcome(result, stopped)
        }
        .await;
        let code = result.as_ref().err().copied();
        let retry = code.is_some_and(|code| {
            matches!(code, "WIRE.DB_UNAVAILABLE" | "WIRE.WORKER_FAILED" | "WIRE.RETRY_LATER")
                || code == "WIRE.EXTENSION_ERROR" && self.policy(&lease.operation).retry_uncaught
        });
        // The attempt's own outcome, as the PostgreSQL path exports it: success, a retry (unset status) or a failure.
        let state = if code.is_none() {
            "SUCCEEDED"
        } else if retry {
            "RETRY"
        } else {
            "FAILED"
        };
        let settled = self.settle(&lease, result, retry, after, rejection.as_ref(), admitted_public_id.as_deref()).await;
        if let Err(code) = settled {
            spike_v6_transport::log_line!("{}", json!({"event":"mysql_job_outcome_rejected","id":lease.run_id.to_string(),"code":code}));
        }
        if let Some(exporter) = self.otlp.get() {
            // A settlement that could not be confirmed has no decided state; say so with its code rather than claiming the attempt's.
            let (state, code) = match settled {
                Ok(()) => (state, code),
                Err(rejected) => ("UNSETTLED", Some(rejected)),
            };
            let context = aip_execution::trace_context::current().unwrap_or_else(aip_execution::trace_context::TraceContext::generate);
            exporter.export_span(spike_v6_transport::job_spans::job_span_data(
                &context,
                &lease.operation,
                &lease.run_id.to_string(),
                lease.epoch,
                0,
                state,
                code,
                started,
            ));
        }
        spike_v6_transport::log_line!(
            "{}",
            json!({"event":"mysql_job_attempt_finished","id":lease.run_id.to_string(),"attempt":lease.attempt,
            "elapsedMs":started.elapsed().as_millis(),"code":code})
        );
    }

    async fn settle(
        &self,
        lease: &aip_execution::Lease,
        output: Result<Value>,
        retry: bool,
        after: Option<i64>,
        rejection: Option<&aip_execution::Rejection>,
        admitted_public_id: Option<&str>,
    ) -> Result<()> {
        use spike_v6_transport::relational_jobs::{MaintenanceBackend, SettlementEvent, observe_abandoned_settlement, observe_settlement};
        let backend = MaintenanceBackend::Mysql;
        let mut expected = None;
        let mut last = "WIRE.DB_UNAVAILABLE";
        for attempt in 0..SETTLE_ATTEMPTS {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(100 * 2u64.pow(attempt as u32 - 1))).await;
            }
            let mut attempted = None;
            let result = tokio::time::timeout(
                SETTLE_ATTEMPT_TIMEOUT,
                self.settle_attempt(lease, output.clone(), retry, after, rejection, admitted_public_id, expected.as_ref(), &mut attempted),
            )
            .await;
            let possible_new_commit = attempted.is_some();
            if let Some(receipt) = attempted {
                expected = Some(receipt);
            }
            match result {
                Ok(Ok(())) => {
                    observe_settlement(backend, SettlementEvent::Confirmed);
                    return Ok(());
                }
                Ok(Err("WIRE.COMMIT_UNKNOWN")) => {
                    observe_settlement(backend, SettlementEvent::AckUnknown);
                    last = "WIRE.COMMIT_UNKNOWN";
                }
                Ok(Err("WIRE.DB_UNAVAILABLE")) => {
                    observe_settlement(backend, SettlementEvent::PrecommitError);
                    last = "WIRE.DB_UNAVAILABLE";
                }
                Ok(Err(code)) => {
                    let event = if code == "WIRE.LEASE_LOST" { SettlementEvent::LeaseLost } else { SettlementEvent::PrecommitError };
                    if code == "WIRE.LEASE_LOST" {
                        use spike_v6_transport::job_pools::{LeaseEvent, declared_queues, observe_lease_event, queue_of};
                        observe_lease_event(backend, queue_of(&declared_queues(&self.facts), &lease.operation), LeaseEvent::Lost);
                    }
                    observe_settlement(backend, event);
                    observe_abandoned_settlement(backend, expected.is_some());
                    return Err(settlement_failure_code(code, expected.is_some()));
                }
                Err(_) => {
                    let event = if possible_new_commit { SettlementEvent::AckUnknown } else { SettlementEvent::PrecommitError };
                    observe_settlement(backend, event);
                    last = if expected.is_some() { "WIRE.COMMIT_UNKNOWN" } else { "WIRE.DB_UNAVAILABLE" };
                }
            }
        }
        observe_abandoned_settlement(backend, expected.is_some());
        Err(if expected.is_some() { "WIRE.COMMIT_UNKNOWN" } else { last })
    }

    async fn settlement_receipt(&self, tx: &mut Transaction<'static>, lease: &aip_execution::Lease) -> Result<Option<SettlementReceipt>> {
        tx.exec_first(
            format!(
                "SELECT state,lease_epoch,attempt,lease_owner,CAST(output AS CHAR),error,lease_until IS NULL FROM {} WHERE id=? AND CAST(owner AS BINARY)=CAST(? AS BINARY) FOR UPDATE",
                self.table("aip_jobs")
            ),
            (lease.run_id.to_string(), &lease.owner),
        )
        .await
        .map_err(db)
    }

    #[allow(clippy::too_many_arguments)]
    async fn settle_attempt(
        &self,
        lease: &aip_execution::Lease,
        mut output: Result<Value>,
        retry: bool,
        after: Option<i64>,
        rejection: Option<&aip_execution::Rejection>,
        admitted_public_id: Option<&str>,
        expected: Option<&SettlementReceipt>,
        attempted: &mut Option<SettlementReceipt>,
    ) -> Result<()> {
        // Recording a refusal or an observed process stop is allowed after revocation. No business capability runs here.
        let mut fenced = self.driver.begin_fenced_write_transaction(&self.fence, true).await.map_err(fence_error)?;
        let tx = fenced.as_mut().map_err(db)?;
        let state: Option<String> = tx
            .exec_first(
                format!("SELECT state FROM {} WHERE id=? AND lease_epoch=? AND CAST(lease_owner AS BINARY)=CAST(? AS BINARY) AND CAST(owner AS BINARY)=CAST(? AS BINARY) FOR UPDATE", self.table("aip_jobs")),
                (lease.run_id.to_string(), lease.epoch, &lease.worker, &lease.owner),
            )
            .await
            .map_err(db)?;
        if !matches!(state.as_deref(), Some("RUNNING" | "CANCEL_REQUESTED")) {
            let matched = match expected {
                Some(expected) => {
                    self.settlement_receipt(tx, lease).await?.is_some_and(|observed| settlement_receipt_matches(expected, &observed, lease))
                }
                None => false,
            };
            if matched {
                return Ok(());
            }
            return Err("WIRE.LEASE_LOST");
        }
        let pending = self.pending(tx, &lease.run_id.to_string()).await?;
        let store = self.store()?;
        let updated = if state.as_deref() == Some("CANCEL_REQUESTED") {
            if spike_v6_transport::relational_jobs::cancellation_can_be_confirmed(&output, pending) {
                store.acknowledge_cancel(tx, lease).await
            } else {
                store.reject_cancel(tx, lease, "WIRE.CANCELLATION_UNCONFIRMED").await
            }
        } else {
            // Reauthorize successful results AND proposed retries. A denial
            // cannot turn into RETRY because of the original worker error.
            let mut retry = retry && !matches!(output, Err("WIRE.COMMIT_UNKNOWN" | "WIRE.CANCELLATION_UNCONFIRMED"));
            if output.is_ok() || retry {
                let checked = async {
                    let grant = serde_json::from_value::<DurablePrincipal>(lease.grant.clone()).map_err(|_| "WIRE.UNAUTHENTICATED")?;
                    spike_v6_transport::relational_jobs::check_job_grant_identity(&grant, lease.actor, &lease.owner)?;
                    self.check_grant(tx, &grant).await?;
                    self.locked_lease(tx, lease).await?;
                    self.authorize(tx, &lease.operation, &lease.input, lease.actor).await?;
                    // An admission failure may not have obtained a public ID.
                    // Require the captured identity for successes and when present on failures.
                    if (output.is_ok() || admitted_public_id.is_some())
                        && self.actor_public_id(tx, lease.actor).await?.as_deref() != admitted_public_id
                    {
                        return Err("WIRE.UNAUTHENTICATED");
                    }
                    Ok::<(), &'static str>(())
                }
                .await;
                if let Err(code) = checked {
                    if matches!(code, "WIRE.DB_UNAVAILABLE" | "WIRE.LEASE_LOST") {
                        return Err(code);
                    }
                    retry = false;
                    output = Err(code);
                }
            }
            let retry_unresolved = pending && retry && output.is_err() && self.pending_only_retryable_native(tx, &lease.run_id.to_string()).await?;
            if pending && !retry_unresolved && !matches!(output, Err("WIRE.COMMIT_UNKNOWN")) {
                output = Err("WIRE.EFFECT_UNKNOWN");
            }
            match output {
                Ok(value) => store.finish_or_fail_oversized(tx, lease, value).await.map(|state| state.is_some()),
                Err(_) if retry_unresolved => {
                    store.retry_after_with_backoff(tx, lease, "WIRE.EFFECT_UNKNOWN", after, self.backoff(&lease.operation)).await
                }
                Err(code) if retry && !pending => store.retry_after_with_backoff(tx, lease, code, after, self.backoff(&lease.operation)).await,
                Err(code) => match rejection {
                    Some(reason) if code == "WIRE.EXTENSION_REJECTED" => store.fail_rejected(tx, lease, code, reason).await,
                    _ => store.fail(tx, lease, code).await,
                },
            }
        }
        .map_err(store_error)?;
        if !updated {
            return Err("WIRE.LEASE_LOST");
        }
        let receipt = self.settlement_receipt(tx, lease).await?.ok_or("WIRE.LEASE_LOST")?;
        if !settlement_receipt_matches(&receipt, &receipt, lease) {
            return Err("WIRE.LEASE_LOST");
        }
        *attempted = Some(receipt);
        // Only an acknowledged COMMIT or exact reconciliation can settle a run.
        match tokio::time::timeout(SETTLE_COMMIT_ACK_TIMEOUT, fenced.commit_classified(|| ())).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(CommitFailure::NotSent | CommitFailure::Rejected { .. })) => {
                // This attempt cannot have committed. Retain an older uncertain
                // receipt in the caller, but do not invent a new one.
                *attempted = None;
                Err("WIRE.DB_UNAVAILABLE")
            }
            Ok(Err(CommitFailure::Unknown)) | Err(_) => Err("WIRE.COMMIT_UNKNOWN"),
        }
    }

    async fn maintenance(&self, worker: &str) {
        use spike_v6_transport::relational_jobs::{MaintenanceBackend, MaintenanceLane, next_sweep_start, observed_maintenance};
        let messages = async {
            let mut cursor = 0;
            loop {
                let start = next_sweep_start(&mut cursor, self.triggers.messages.len());
                let result = if self.triggers.messages.is_empty() {
                    Ok(())
                } else {
                    observed_maintenance(MaintenanceBackend::Mysql, MaintenanceLane::Message, self.relay_messages(worker, start)).await
                };
                if let Err(code) = result {
                    spike_v6_transport::log_line!("{}", json!({"event":"message_relay_failed","code":code}));
                }
                tokio::time::sleep(OUTBOX_TICK).await;
            }
        };
        let outbox = async {
            let mut cursor = 0;
            loop {
                let start = next_sweep_start(&mut cursor, self.triggers.outbox.len());
                let result = if self.triggers.outbox.is_empty() {
                    Ok(())
                } else {
                    observed_maintenance(MaintenanceBackend::Mysql, MaintenanceLane::Outbox, self.relay_outbox(start)).await
                };
                if let Err(code) = result {
                    spike_v6_transport::log_line!("{}", json!({"event":"outbox_relay_failed","code":code}));
                }
                tokio::time::sleep(OUTBOX_TICK).await;
            }
        };
        let schedules = async {
            let mut cursor = 0;
            loop {
                let start = next_sweep_start(&mut cursor, self.triggers.schedules.len());
                if !self.triggers.schedules.is_empty()
                    && observed_maintenance(MaintenanceBackend::Mysql, MaintenanceLane::Schedule, async { self.fire_schedules(start).await })
                        .await
                        .is_err()
                {
                    spike_v6_transport::log_line!("{{\"event\":\"schedule_sweep_failed\"}}");
                }
                tokio::time::sleep(SCHEDULE_TICK).await;
            }
        };
        let cleanup = async {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                let sweep = observed_maintenance(MaintenanceBackend::Mysql, MaintenanceLane::Cleanup, async {
                    let mut conn = self.driver.get_conn_with_timeout().await.map_err(db)?;
                    self.store()?.expire_payloads(&mut conn).await.map_err(store_error)?;
                    if self.workflows_declared() {
                        self.workflow_store()?.expire_payloads(&mut conn).await.map_err(store_error)?;
                    }
                    if self.file_uploads || self.declares("files.") {
                        for _ in 0..10 {
                            if self.files()?.cleanup_expired(&mut conn, 1000).await.map_err(file_error)? < 1000 {
                                break;
                            }
                        }
                    }
                    if self.messaging.enabled {
                        for _ in 0..10 {
                            if self.messages()?.cleanup_expired(&mut conn, 1000).await.map_err(message_error)?.len() < 1000 {
                                break;
                            }
                        }
                    }
                    Ok(())
                })
                .await;
                if let Err(code) = sweep {
                    spike_v6_transport::log_line!("{}", json!({"event":"mysql_job_gc_failed","code":code}));
                }
            }
        };
        let workflows = async {
            loop {
                if self.workflows_declared()
                    && let Err(code) = observed_maintenance(MaintenanceBackend::Mysql, MaintenanceLane::Workflow, self.workflow_sweep()).await
                {
                    spike_v6_transport::log_line!("{}", json!({"event":"workflow_sweep_failed","code":code}));
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        };
        tokio::join!(messages, outbox, schedules, cleanup, workflows);
    }

    async fn run(self: Arc<Self>) {
        use spike_v6_transport::job_pools::{
            ClaimOutcome, LeaseEvent, Slot, declared_queues, observe_claim, observe_lease_event, queue_of, set_pool,
        };
        use spike_v6_transport::relational_jobs::{MaintenanceBackend, MaintenanceLane, observed_maintenance};
        let worker = format!(
            "mysql-jobs-{}-{}",
            std::process::id(),
            spike_v1_fixture::digest(&json!(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()))
        );
        let priorities = spike_v6_transport::relational_jobs::claim_priorities(&self.facts);
        let declared = declared_queues(&self.facts);
        let running: Vec<Arc<AtomicUsize>> = self.pools.iter().map(|_| Arc::default()).collect();
        let mut tasks = tokio::task::JoinSet::new();
        let mut maintenance_tasks = tokio::task::JoinSet::new();
        let (maintenance_runtime, maintenance_worker) = (self.clone(), worker.clone());
        maintenance_tasks.spawn(async move {
            maintenance_runtime.maintenance(&maintenance_worker).await;
        });
        let sampler = self.clone();
        maintenance_tasks.spawn(async move {
            sampler.sample_queue_depth().await;
        });
        loop {
            // FINAL-06: after the stop signal nothing new is claimed or fired; the runs already started finish, or the server aborts
            // this loop at the end of the grace period and their leases expire for a takeover.
            if self.draining.load(Ordering::SeqCst) {
                maintenance_tasks.abort_all();
                while tasks.join_next().await.is_some() {}
                return;
            }
            for (pool, running) in self.pools.iter().zip(&running) {
                while running.load(Ordering::SeqCst) < pool.cap && !self.draining.load(Ordering::SeqCst) {
                    let claim = observed_maintenance(MaintenanceBackend::Mysql, MaintenanceLane::Claim, async {
                        let mut conn = self.driver.get_conn_with_timeout().await.map_err(db)?;
                        self.store()?.claim_scoped(&mut conn, &worker, &priorities, &pool.scope).await.map_err(store_error)
                    })
                    .await;
                    match claim {
                        Ok(claimed) => {
                            let Some(lease) = claimed.lease else {
                                let outcome = if claimed.contended { ClaimOutcome::Contended } else { ClaimOutcome::Empty };
                                observe_claim(MaintenanceBackend::Mysql, &pool.name, outcome);
                                break;
                            };
                            observe_claim(MaintenanceBackend::Mysql, &pool.name, ClaimOutcome::Claimed);
                            if lease.reclaimed {
                                observe_lease_event(MaintenanceBackend::Mysql, queue_of(&declared, &lease.operation), LeaseEvent::Reclaimed);
                            }
                            let runtime = self.clone();
                            let slot = Slot::take(running);
                            tasks.spawn(async move {
                                let _slot = slot;
                                let context = lease
                                    .trace_id
                                    .as_ref()
                                    .map(|value| aip_execution::trace_context::TraceContext::from_job_value(value))
                                    .unwrap_or_else(aip_execution::trace_context::TraceContext::generate)
                                    // The run has its own active span: the enqueuing request is its parent, its effects are its children.
                                    .with_span_id(spike_v6_transport::otlp::random_span_id());
                                aip_execution::trace_context::scope(async move {
                                    aip_execution::trace_context::set(context);
                                    runtime.execute(lease).await;
                                })
                                .await;
                            });
                        }
                        Err(code) => {
                            observe_claim(MaintenanceBackend::Mysql, &pool.name, ClaimOutcome::Error);
                            spike_v6_transport::log_line!("{}", json!({"event":"mysql_job_claim_failed","code":code}));
                            break;
                        }
                    }
                }
                set_pool(MaintenanceBackend::Mysql, &pool.name, running.load(Ordering::SeqCst), pool.cap);
            }
            tokio::select! {
                _=tokio::time::sleep(Duration::from_millis(100))=>{},
                Some(result)=tasks.join_next(),if !tasks.is_empty()=>{if result.is_err(){spike_v6_transport::log_line!("{{\"event\":\"mysql_job_task_failed\"}}");}},
                _=maintenance_tasks.join_next()=> {
                    spike_v6_transport::log_line!("{{\"event\":\"mysql_job_maintenance_task_failed\"}}");
                    return;
                },
            }
        }
        // Both JoinSets abort owned tasks when the server drops this supervisor.
    }

    /// Per-queue depth gauges (JOB-12), sampled from the jobs table like the PostgreSQL supervisor does.
    async fn sample_queue_depth(&self) {
        use spike_v6_transport::job_pools::{Depth, DepthRow, observe_sample_error, record_depth};
        use spike_v6_transport::relational_jobs::MaintenanceBackend;
        loop {
            let table = self.table("aip_jobs");
            let sampled = tokio::time::timeout(Duration::from_secs(5), async {
                let mut conn = self.driver.get_conn_with_timeout().await.map_err(db)?;
                let due = "state = 'QUEUED' AND next_run_at <= UTC_TIMESTAMP(6) AND run_deadline > UTC_TIMESTAMP(6)";
                let rows: Vec<(String, i64, i64, i64, i64, i64)> = conn
                    .query(format!(
                        "SELECT operation, CAST(SUM({due}) AS SIGNED), CAST(SUM(state = 'QUEUED' AND next_run_at > UTC_TIMESTAMP(6)) AS SIGNED), \
                           CAST(SUM(state IN ('RUNNING','CANCEL_REQUESTED') AND lease_until > UTC_TIMESTAMP(6)) AS SIGNED), \
                           CAST(SUM(state = 'RUNNING' AND lease_until <= UTC_TIMESTAMP(6)) AS SIGNED), \
                           CAST(COALESCE(MAX(CASE WHEN {due} THEN TIMESTAMPDIFF(MICROSECOND, next_run_at, UTC_TIMESTAMP(6)) END), 0) AS SIGNED) \
                         FROM {table} WHERE state IN ('QUEUED','RUNNING','CANCEL_REQUESTED') GROUP BY operation"
                    ))
                    .await
                    .map_err(db)?;
                Ok::<_, &'static str>(rows)
            })
            .await;
            match sampled {
                Ok(Ok(rows)) => record_depth(
                    MaintenanceBackend::Mysql,
                    &self.facts,
                    rows.into_iter()
                        .map(|(operation, ready, delayed, running, expired, oldest)| DepthRow {
                            operation,
                            depth: Depth {
                                ready: ready.max(0) as u64,
                                delayed: delayed.max(0) as u64,
                                running: running.max(0) as u64,
                                expired: expired.max(0) as u64,
                                oldest_ready_seconds: oldest.max(0) as f64 / 1_000_000.0,
                            },
                        })
                        .collect(),
                ),
                _ => observe_sample_error(MaintenanceBackend::Mysql),
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
}

struct JobHost {
    runtime: Arc<MysqlJobs>,
    lease: aip_execution::Lease,
    grant: DurablePrincipal,
    /// The job owner's id as the actor resource stores it (a UUID), which owns the private MongoDB documents; None for an integer actor.
    public_id: Option<String>,
    prefix: String,
    depth: usize,
    budget: Arc<AtomicUsize>,
    capabilities: Vec<String>,
    nested_authorizations: Vec<(String, Value)>,
    /// Set only after the confirmed provider retry marker commit.
    provider_retry: Option<Option<i64>>,
}
impl spike_v4_worker::JobHost for JobHost {
    fn call<'a>(&'a mut self, op: &'a str, name: &'a str, input: &'a Value) -> BackendFuture<'a, std::result::Result<Value, Reject>> {
        Box::pin(async move {
            self.provider_retry = None;
            let (result, refusal) = spike_v6_transport::rule_refusal::scoped(async {
                match self.runtime.otlp.get().cloned() {
                    None => self.dispatch(op, name, input).await,
                    Some(exporter) => {
                        // Same shape as the PostgreSQL job path: every managed effect except a nested job step is a child span of the step.
                        let (started, span_id) = (std::time::Instant::now(), spike_v6_transport::otlp::random_span_id());
                        let result = EFFECT_SPAN.scope(span_id.clone(), self.dispatch(op, name, input)).await;
                        if op != "jobs" {
                            let context =
                                aip_execution::trace_context::current().unwrap_or_else(aip_execution::trace_context::TraceContext::generate);
                            let declared = spike_v6_transport::job_spans::declared_effect_name(&self.capabilities, op, name);
                            exporter.export_span(spike_v6_transport::job_spans::effect_span_data(
                                &context,
                                span_id,
                                &self.lease.run_id.to_string(),
                                op,
                                declared.as_deref(),
                                self.depth,
                                result.as_ref().err().copied(),
                                started,
                            ));
                        }
                        result
                    }
                }
            })
            .await;
            // BIZ-03: a declarative refusal of ctx.apply keeps its appCode and text for the worker.
            result.map_err(|code| {
                if code == "WIRE.RETRY_LATER" {
                    if let Some(hint)=self.provider_retry.take() {
                        return spike_v4_worker::provider_retry_reject(hint);
                    }
                }
                match refusal {
                    Some(declared) if code == spike_v6_transport::rule_refusal::CODE => declared,
                    _ => Reject { code, msg: "MySQL managed capability 거부".into() },
                }
            })
        })
    }
    fn job(&self) -> Value {
        json!({"id":self.lease.run_id.to_string(),"attempt":self.lease.attempt})
    }
    fn call_limit(&self) -> usize {
        self.runtime.job_calls
    }
}

fn decode_effect_receipt(state: &str, result: Option<&str>) -> Result<Value> {
    let result = result.map(serde_json::from_str).transpose().map_err(|_| "WIRE.EFFECT_UNKNOWN")?;
    spike_v6_transport::relational_jobs::checked_effect_receipt(state, result)
}

fn replay_error(code: &str) -> &'static str {
    spike_v6_transport::relational_jobs::data_error(code)
}

fn retryable_http_result(result: &Value, webhook: bool, query: bool) -> bool {
    spike_v6_transport::relational_jobs::retryable_http_journal_result(result, webhook, query)
}
fn retryable_native_unknown() -> Value {
    json!({"code":"WIRE.ADAPTER_UNAVAILABLE","retryableNativeUnknown":true})
}

// Only the explicitly recorded transport-recovery marker can reopen a
// native write. PENDING may be a crash or a known lost receipt whose
// terminal error was never persisted; an unmarked UNKNOWN is not permission.
fn native_uncertain_resendable(state: &str, result: Option<&str>, op: &str, input: &Value) -> bool {
    state == "UNKNOWN"
        && result.and_then(|raw| serde_json::from_str::<Value>(raw).ok()).is_some_and(|value| value == retryable_native_unknown())
        && spike_v4_worker::external_write_is_repeatable(op, input)
}

fn pure_nested_operation(operation: &Value) -> bool {
    spike_v6_transport::relational_jobs::pure_nested_operation(operation)
}

fn retryable_nested_result(operation: &Value, result: &Value) -> bool {
    spike_v6_transport::relational_jobs::retryable_nested_journal_result(operation, result)
}

fn nested_retry_marker(operation: &Value, code: &str, failed_before_invoke: bool, prior_uncertain: bool) -> Option<Value> {
    spike_v6_transport::relational_jobs::nested_retry_marker(operation, code, failed_before_invoke, prior_uncertain)
}

impl JobHost {
    // SQL execution can consume the remaining lease budget after admission. Check the
    // locked run again immediately before committing a result, journal or outbound intent.
    async fn commit_active(&self, mut fenced: FencedMysqlTransaction) -> Result<()> {
        self.runtime.locked_lease(fenced.as_mut().map_err(db)?, &self.lease).await?;
        MysqlJobs::commit(fenced).await
    }

    // A read-only callback or terminal replay creates no new business outcome.
    // A lost COMMIT acknowledgement is a database failure, not a new uncertain effect.
    async fn commit_active_read(&self, fenced: FencedMysqlTransaction) -> Result<()> {
        self.commit_active(fenced).await.map_err(|code| if code == "WIRE.COMMIT_UNKNOWN" { "WIRE.DB_UNAVAILABLE" } else { code })
    }

    async fn authorize_active(&self, tx: &mut Transaction<'static>) -> Result<Caller> {
        spike_v6_transport::relational_jobs::check_job_grant_identity(&self.grant, self.lease.actor, &self.lease.owner)?;
        let rt = &self.runtime;
        let mut caller = rt.authorize(tx, &self.lease.operation, &self.lease.input, self.lease.actor).await?;
        for (operation, input) in &self.nested_authorizations {
            caller = rt.authorize(tx, operation, input, self.lease.actor).await?;
        }
        // The host carries the public actor ID captured at admission. Check it
        // before any callback, including an outbound native write, and again
        // when an externally produced result is about to enter the journal.
        if rt.actor_public_id(tx, self.lease.actor).await? != self.public_id {
            return Err("WIRE.UNAUTHENTICATED");
        }
        Ok(caller)
    }

    async fn reauthorize_active(&self) -> Result<()> {
        let rt = &self.runtime;
        let mut fenced = rt.begin(&self.grant).await?;
        let tx = fenced.as_mut().map_err(db)?;
        rt.locked_lease(tx, &self.lease).await?;
        self.authorize_active(tx).await?;
        self.commit_active_read(fenced).await
    }

    /// The identity and exact Mongo and Redis grants the job declared; the capability checks them again on every call.
    fn external_principal(&self, caller: &Caller) -> Result<spike_v4_worker::CapabilityPrincipal> {
        let actor_uuid = spike_v4_worker::capability::resolve_actor_uuid(caller.actor_id, self.public_id.as_deref()).map_err(|error| error.code)?;
        Ok(spike_v4_worker::CapabilityPrincipal {
            actor_id: caller.actor_id,
            actor_uuid,
            grants: self.capabilities.iter().filter(|grant| grant.starts_with("mongo.") || grant.starts_with("redis.")).cloned().collect(),
        })
    }

    async fn external_call(
        &self,
        op: &str,
        name: &str,
        principal: &spike_v4_worker::CapabilityPrincipal,
        input: &Value,
        write: bool,
    ) -> Result<Value> {
        let rt = &self.runtime;
        let started = std::time::Instant::now();
        // The capability bounds every call with its configured timeout; the job's own deadline still ends the invocation.
        let result = match (op, write) {
            ("mongo", false) => rt.mongo.as_ref().ok_or("WIRE.NOT_EXPOSED")?.call(principal, name, input).await,
            ("redis", false) => rt.redis.as_ref().ok_or("WIRE.NOT_EXPOSED")?.call(principal, name, input).await,
            ("mongo", true) => rt.mongo.as_ref().ok_or("WIRE.NOT_EXPOSED")?.write(principal, name, input).await.map(|outcome| outcome.value),
            _ => rt.redis.as_ref().ok_or("WIRE.NOT_EXPOSED")?.write(principal, name, input).await.map(|outcome| outcome.value),
        };
        let result = result.map_err(|error| error.code);
        if let (Some(exporter), Ok(effect_span)) = (rt.otlp.get(), EFFECT_SPAN.try_with(Clone::clone)) {
            let context = aip_execution::trace_context::current().unwrap_or_else(aip_execution::trace_context::TraceContext::generate);
            let declared = spike_v6_transport::job_spans::declared_effect_name(&self.capabilities, op, name);
            exporter.export_span(spike_v6_transport::job_spans::store_span_data(
                &context,
                &effect_span,
                &self.lease.run_id.to_string(),
                op,
                declared.as_deref(),
                write,
                self.depth,
                result.as_ref().err().copied(),
                started,
            ));
        }
        result
    }

    async fn dispatch(&mut self, op: &str, name: &str, input: &Value) -> Result<Value> {
        if self.depth > 8 || self.budget.fetch_add(1, Ordering::Relaxed) >= self.runtime.job_calls {
            return Err("WIRE.COST_EXCEEDED");
        }
        if !spike_v4_worker::job_capability_granted(self.capabilities.iter().map(String::as_str), op, name) {
            return Err("WIRE.ACCESS_NOT_DECLARED");
        }
        let rt = &self.runtime;
        let mut fenced = rt.begin(&self.grant).await?;
        let tx = fenced.as_mut().map_err(db)?;
        rt.locked_lease(tx, &self.lease).await?;
        let caller = self.authorize_active(tx).await?;
        if matches!(op, "read" | "aggregate") {
            let request = if op == "aggregate" {
                if !input.is_object() {
                    return Err("WIRE.BAD_VALUE");
                }
                json!({"aggregate":name,"input":input})
            } else {
                if !spike_v2_read::backend::worker_read_request_matches(name, input) {
                    return Err("WIRE.BAD_VALUE");
                }
                input.clone()
            };
            let plan = spike_v2_read::plan::plan_read_in(sqlgen::Dialect::MySql, &rt.facts, &request, &caller, rt.wire).map_err(|e| e.code)?;
            self.commit_active_read(fenced).await?;
            let rows = tokio::time::timeout(Duration::from_millis(plan.deadline_ms), rt.backend.read(&plan, rt.wire))
                .await
                .map_err(|_| "WIRE.DEADLINE_EXCEEDED")?
                .map_err(|e| e.code)?;
            // The backend read ran outside the lease transaction. Recheck the
            // principal, deployment, implementation, lease and active policy chain
            // before releasing data; this is not a shared read snapshot.
            self.reauthorize_active().await?;
            return if op == "aggregate" {
                spike_v4_worker::aggregate_reply(rows).map_err(|error| error.code)
            } else {
                Ok(json!({"rows":spike_v2_read::id_wire::encode_rows(rows,&plan.output_type,rt.wire).map_err(|e|e.code)?}))
            };
        }
        if op == "files" && input["action"] == "get" {
            // A read has no effect journal: the bytes are checked against the owner, the bucket and the expiry on every call.
            use base64::Engine as _;
            let id = text(input, "id")?.parse().map_err(|_| "WIRE.BAD_VALUE")?;
            let file = rt.files()?.get(tx, &self.lease.owner, &id, Some(name)).await.map_err(file_error)?.ok_or("WIRE.NOT_FOUND")?;
            self.commit_active_read(fenced).await?;
            return Ok(json!({"file":file.wire_metadata(None),"base64":base64::engine::general_purpose::STANDARD.encode(&file.bytes)}));
        }
        let external = matches!(op, "redis" | "mongo");
        let external_write = external && spike_v4_worker::is_external_write(op, input);
        let external_read = external && !external_write && spike_v4_worker::is_external_read(op, name, input);
        if external && !external_read && !external_write {
            return Err("WIRE.BAD_VALUE");
        }
        if external_read {
            // A read has no effect journal: the capability checks the grant and its own namespace on every call.
            let principal = self.external_principal(&caller)?;
            self.commit_active_read(fenced).await?;
            let output = self.external_call(op, name, &principal, input, false).await?;
            self.reauthorize_active().await?;
            return Ok(output);
        }
        if external && input.get("compensate").is_some_and(|flag| flag != &Value::Bool(false)) {
            // A job has no saga: a retry converges on the journaled result, so there is nothing to undo.
            return Err("WIRE.BAD_VALUE");
        }
        let key = text(input, "key")?;
        if !valid_key(key) {
            return Err("WIRE.BAD_VALUE");
        }
        // Match the PostgreSQL HTTP envelope before binding an effect key.
        if op == "http" {
            let broker = rt.broker.as_ref().ok_or("WIRE.NOT_EXPOSED")?;
            let webhook = broker.is_webhook(name);
            let keys: &[&str] = if webhook { &["key", "input", "url"] } else { &["key", "input"] };
            if !exact(input, keys) || webhook && input["url"].as_str().is_none() {
                return Err("WIRE.BAD_VALUE");
            }
        }
        let path = format!("{}{op}.{name}:{}", self.prefix, spike_v1_fixture::digest(&json!(key)));
        let effect = spike_v1_fixture::digest(&json!(path));
        let digest = spike_v1_fixture::digest(&json!([op, name, input, self.lease.implementation]));
        let child = if op == "jobs" {
            let caps = spike_v6_transport::relational_jobs::nested_job_capabilities(&rt.facts, name, input, rt.wire, &self.capabilities, self.depth)?;
            let caller = rt.authorize(tx, name, &input["input"], self.lease.actor).await?;
            Some((caps, caller))
        } else {
            None
        };
        let webhook = op == "http" && rt.broker.as_ref().is_some_and(|broker| broker.is_webhook(name));
        let query = op == "http" && rt.broker.as_ref().is_some_and(|broker| broker.is_query(name));
        let mut prior_webhook_uncertain = false;
        let mut prior_external_uncertain = false;
        let mut prior_nested_uncertain = false;
        // Record the intent before reading it back. This transaction is SERIALIZABLE, so a read of a missing key first takes a
        // shared next-key lock on the gap, and two jobs doing so at once deadlock on their following INSERTs (MySQL kills one
        // and the job loses an attempt to WIRE.DB_UNAVAILABLE). Insert-first takes only insert-intention locks, which never
        // conflict with each other. Only a duplicate key (1062) is absorbed, and it means the row exists: it is then read as
        // before. Any other error fails the call, so this is not an ignored insert.
        let inserted = match tx
            .exec_drop(
                format!("INSERT INTO {}(run_id,effect_key,request_digest,state) VALUES(?,?,?,'PENDING')", rt.table("aip_effects")),
                (self.lease.run_id.to_string(), &effect, &digest),
            )
            .await
        {
            Ok(()) => {
                if tx.query_first::<i64, _>("SELECT ROW_COUNT()").await.map_err(db)? != Some(1) {
                    return Err("WIRE.EFFECT_UNKNOWN");
                }
                true
            }
            Err(mysql_async::Error::Server(error)) if error.code == 1062 => false,
            Err(error) => return Err(db(error)),
        };
        let prior: Option<(String, String, Option<String>)> = if inserted {
            None
        } else {
            tx.exec_first(
                format!("SELECT request_digest,state,CAST(result AS CHAR) FROM {} WHERE run_id=? AND effect_key=?", rt.table("aip_effects")),
                (self.lease.run_id.to_string(), &effect),
            )
            .await
            .map_err(db)?
        };
        if !inserted && prior.is_none() {
            return Err("WIRE.EFFECT_UNKNOWN");
        }
        if let (true, Some((_, caller))) = (inserted, child.as_ref()) {
            // BIZ-03: a child is admitted like a request of the parent's principal, so its declared requirements apply too. The refusal is
            // journaled like any other business failure, so a replay of this effect key returns the same refusal.
            if let Some(refused) = rt.requirement_refusal(tx, name, &input["input"], caller).await? {
                let receipt = match spike_v3_write::refusal::untag(&refused.msg) {
                    Some((app_code, message)) => json!({"code":refused.code,"appCode":app_code,"message":message}),
                    None => json!({"code":refused.code}),
                };
                tx.exec_drop(
                    format!("UPDATE {} SET state='FAILED',result=CAST(? AS JSON) WHERE run_id=? AND effect_key=? AND request_digest=? AND state='PENDING'", rt.table("aip_effects")),
                    (receipt.to_string(), self.lease.run_id.to_string(), &effect, &digest),
                )
                .await
                .map_err(db)?;
                if tx.query_first::<i64, _>("SELECT ROW_COUNT()").await.map_err(db)? != Some(1) {
                    return Err("WIRE.EFFECT_UNKNOWN");
                }
                self.commit_active(fenced).await?;
                let code = spike_v6_transport::rule_refusal::stash(refused);
                return Err(spike_v6_transport::relational_jobs::nested_error(code));
            }
        }
        if let Some((request, state, result)) = prior {
            if request != digest {
                return Err("WIRE.IDEMPOTENCY_MISMATCH");
            }
            if state == "SUCCEEDED" {
                let result = decode_effect_receipt(&state, result.as_deref())?;
                self.commit_active_read(fenced).await?;
                return Ok(result);
            }
            if !matches!(state.as_str(), "FAILED" | "PENDING" | "UNKNOWN") {
                return Err("WIRE.EFFECT_UNKNOWN");
            }
            if state == "FAILED" {
                let result = decode_effect_receipt(&state, result.as_deref())?;
                let retryable_http = op == "http" && (retryable_http_result(&result, webhook, query)
                    || rt.broker.as_ref().is_some_and(|broker| broker.permits_answered_retry_marker(name, &result)));
                let retryable_external = external && spike_v6_transport::relational_jobs::retryable_native_journal_result(&result);
                let retryable_nested = op == "jobs" && (retryable_nested_result(&rt.facts["operations"][name], &result)
                    || rt.broker.as_ref().is_some_and(|broker| broker.has_status_retries()) && spike_v6_transport::relational_jobs::retryable_provider_child_journal_result(&rt.facts["operations"][name], &result));
                if !retryable_http && !retryable_external && !retryable_nested {
                    let code = result["code"].as_str().ok_or("WIRE.EFFECT_UNKNOWN")?;
                    if let (true, Some(app_code), Some(message)) =
                        (code == spike_v6_transport::rule_refusal::CODE, result["appCode"].as_str(), result["message"].as_str())
                    {
                        // A replay of a journaled declared refusal answers with the same appCode and text.
                        let _ = spike_v6_transport::rule_refusal::stash(Reject {
                            code: spike_v6_transport::rule_refusal::CODE,
                            msg: spike_v3_write::refusal::tagged(app_code, message),
                        });
                    }
                    let code = if op == "jobs" { spike_v6_transport::relational_jobs::nested_error(code) } else { replay_error(code) };
                    self.commit_active_read(fenced).await?;
                    return Err(code);
                }
                // A safe retry reopens the same digest-bound row, not a new key.
                tx.exec_drop(
                    format!(
                        "UPDATE {} SET state='PENDING',result=NULL WHERE run_id=? AND effect_key=? AND request_digest=? AND state='FAILED'",
                        rt.table("aip_effects")
                    ),
                    (self.lease.run_id.to_string(), &effect, &digest),
                )
                .await
                .map_err(db)?;
                if tx.query_first::<i64, _>("SELECT ROW_COUNT()").await.map_err(db)? != Some(1) {
                    return Err("WIRE.EFFECT_UNKNOWN");
                }
            } else {
                // A nested job reruns its steps; a webhook dedupes and a query only reads.
                // Other uncertain writes cannot be repeated under this contract.
                let empty = match result.as_deref() {
                    None => spike_v6_transport::relational_jobs::empty_unresolved_receipt(&state, None),
                    Some(_) => false,
                };
                let resendable = empty && (op == "jobs" || webhook || query) || native_uncertain_resendable(&state, result.as_deref(), op, input);
                if !resendable {
                    return Err("WIRE.EFFECT_UNKNOWN");
                }
                prior_webhook_uncertain = webhook;
                prior_external_uncertain = external;
                prior_nested_uncertain = op == "jobs";
                if prior_external_uncertain {
                    // Consume the previous recovery permission before sending.
                    // A crash or hard receipt failure must not inherit it.
                    tx.exec_drop(
                        format!(
                            "UPDATE {} SET state='PENDING',result=NULL WHERE run_id=? AND effect_key=? AND request_digest=? AND state='UNKNOWN'",
                            rt.table("aip_effects")
                        ),
                        (self.lease.run_id.to_string(), &effect, &digest),
                    )
                    .await
                    .map_err(db)?;
                    if tx.query_first::<i64, _>("SELECT ROW_COUNT()").await.map_err(db)? != Some(1) {
                        return Err("WIRE.EFFECT_UNKNOWN");
                    }
                }
            }
        }
        if op == "apply" || op == "create" {
            let request = if op == "create" {
                spike_v4_worker::write::job_create_request(name, input).map_err(|e| e.code)?
            } else {
                spike_v4_worker::write::job_apply_request(name, input, rt.wire).map_err(|e| e.code)?
            };
            tx.query_drop("SAVEPOINT aip_job_effect").await.map_err(db)?;
            let output = aip_migrate::mysql_write::apply_job_effect_in(
                tx,
                &rt.facts,
                &request,
                &caller,
                rt.wire,
                &format!("{}:{}", self.lease.run_id, &effect[..32]),
            )
            .await;
            let (state, value) = match &output {
                Ok(value) => ("SUCCEEDED", value.clone()),
                Err(error) => {
                    if matches!(error.code, "WIRE.DB_UNAVAILABLE" | "WIRE.INTERNAL" | "WIRE.CONFLICT" | "WIRE.DEADLINE_EXCEEDED") {
                        return Err(error.code);
                    }
                    tx.query_drop("ROLLBACK TO SAVEPOINT aip_job_effect").await.map_err(db)?;
                    // BIZ-03: a declared refusal journals its appCode and text so that a retried attempt replays the same refusal.
                    match spike_v3_write::refusal::untag(&error.msg).filter(|_| error.code == spike_v6_transport::rule_refusal::CODE) {
                        Some((app_code, message)) => ("FAILED", json!({"code":error.code,"appCode":app_code,"message":message})),
                        None => ("FAILED", json!({"code":error.code})),
                    }
                }
            };
            tx.exec_drop(
                format!(
                    "UPDATE {} SET state=?,result=CAST(? AS JSON) WHERE run_id=? AND effect_key=? AND request_digest=? AND state='PENDING'",
                    rt.table("aip_effects")
                ),
                (state, value.to_string(), self.lease.run_id.to_string(), &effect, &digest),
            )
            .await
            .map_err(db)?;
            if tx.query_first::<i64, _>("SELECT ROW_COUNT()").await.map_err(db)? != Some(1) {
                return Err("WIRE.EFFECT_UNKNOWN");
            }
            self.commit_active(fenced).await?;
            return output.map_err(spike_v6_transport::rule_refusal::stash);
        }
        if op == "events" {
            // The event and its journal row commit together with the lease check, so a retry sees one cursor.
            let event_key = spike_v1_fixture::digest(&json!([self.lease.run_id.to_string(), self.prefix, key]));
            let cursor = rt.events()?.publish_in(tx, &self.lease.owner, name, &event_key, &input["payload"]).await.map_err(|error| match error {
                aip_execution::events::Error::IdempotencyConflict => "WIRE.IDEMPOTENCY_MISMATCH",
                aip_execution::events::Error::Database(_) => "WIRE.DB_UNAVAILABLE",
                _ => "WIRE.EVENT_INVALID",
            })?;
            let output = json!({"cursor":cursor});
            tx.exec_drop(
                format!(
                    "UPDATE {} SET state='SUCCEEDED',result=CAST(? AS JSON) WHERE run_id=? AND effect_key=? AND request_digest=? AND state='PENDING'",
                    rt.table("aip_effects")
                ),
                (output.to_string(), self.lease.run_id.to_string(), &effect, &digest),
            )
            .await
            .map_err(db)?;
            if tx.query_first::<i64, _>("SELECT ROW_COUNT()").await.map_err(db)? != Some(1) {
                return Err("WIRE.EFFECT_UNKNOWN");
            }
            self.commit_active(fenced).await?;
            return Ok(output);
        }
        if op == "files" {
            if input["action"] != "put" {
                return Err("WIRE.BAD_REQUEST");
            }
            // The bytes and the journal row commit together with the lease check, so a retry sees one file.
            let (file, scan) = rt.put_file(tx, &self.lease.owner, name, input, Some(&self.lease), &effect).await?;
            let output = file.wire_metadata(scan);
            tx.exec_drop(
                format!(
                    "UPDATE {} SET state='SUCCEEDED',result=CAST(? AS JSON) WHERE run_id=? AND effect_key=? AND request_digest=? AND state='PENDING'",
                    rt.table("aip_effects")
                ),
                (output.to_string(), self.lease.run_id.to_string(), &effect, &digest),
            )
            .await
            .map_err(db)?;
            if tx.query_first::<i64, _>("SELECT ROW_COUNT()").await.map_err(db)? != Some(1) {
                return Err("WIRE.EFFECT_UNKNOWN");
            }
            self.commit_active(fenced).await?;
            return Ok(output);
        }
        if op == "messages" {
            if !rt.messaging.enabled {
                return Err("WIRE.NOT_EXPOSED");
            }
            // The message and its journal row commit together with the lease check, so a retry sees one message.
            let message_key = spike_v1_fixture::digest(&json!([self.lease.run_id.to_string(), self.prefix, key]));
            let output = rt.publish_message(tx, &self.lease.owner, name, &message_key, input["payload"].clone(), 0, 86_400_000, 3).await?;
            tx.exec_drop(
                format!(
                    "UPDATE {} SET state='SUCCEEDED',result=CAST(? AS JSON) WHERE run_id=? AND effect_key=? AND request_digest=? AND state='PENDING'",
                    rt.table("aip_effects")
                ),
                (output.to_string(), self.lease.run_id.to_string(), &effect, &digest),
            )
            .await
            .map_err(db)?;
            if tx.query_first::<i64, _>("SELECT ROW_COUNT()").await.map_err(db)? != Some(1) {
                return Err("WIRE.EFFECT_UNKNOWN");
            }
            self.commit_active(fenced).await?;
            return Ok(output);
        }
        if external {
            let principal = self.external_principal(&caller)?;
            let mut command = input.clone();
            if let Some(object) = command.as_object_mut() {
                object.remove("key");
                object.remove("compensate");
            }
            // The intent commits before the write leaves, so a crash after sending leaves a PENDING row instead of a silent repeat.
            self.commit_active(fenced).await?;
            // Err(Some(code)) is a write the capability certainly refused; Err(None) may have happened.
            let response = match self.external_call(op, name, &principal, &command, true).await {
                Ok(value) => Ok(value),
                // Sending the same write again leaves the same data, so the extension may catch this and retry under the same key.
                Err("WIRE.ADAPTER_UNAVAILABLE") => Err(None),
                // A write may have succeeded before receipt encoding failed.
                // Leave its committed PENDING intent intact; do not mark a
                // definite refusal or advertise automatic recovery.
                Err("WIRE.COMMIT_UNKNOWN") => return Err("WIRE.COMMIT_UNKNOWN"),
                Err(code) if spike_v6_transport::relational_jobs::native_write_refused(code) => Err(Some(code)),
                Err(_) => return Err("WIRE.EFFECT_UNKNOWN"),
            };
            let mut fenced = rt.begin(&self.grant).await?;
            let tx = fenced.as_mut().map_err(db)?;
            rt.locked_lease(tx, &self.lease).await?;
            self.authorize_active(tx).await?;
            let table = rt.table("aip_effects");
            let run = self.lease.run_id.to_string();
            return match response {
                Ok(result) => {
                    tx.exec_drop(
                        format!("UPDATE {table} SET state='SUCCEEDED',result=CAST(? AS JSON) WHERE run_id=? AND effect_key=? AND request_digest=? AND state IN ('PENDING','UNKNOWN')"),
                        (result.to_string(), &run, &effect, &digest),
                    )
                    .await
                    .map_err(db)?;
                    if tx.query_first::<i64, _>("SELECT ROW_COUNT()").await.map_err(db)? != Some(1) {
                        return Err("WIRE.EFFECT_UNKNOWN");
                    }
                    self.commit_active(fenced).await?;
                    Ok(result)
                }
                Err(Some(_)) if prior_external_uncertain => {
                    // This attempt was certainly refused, but the earlier
                    // transport outcome is still unknown. Restore only its
                    // already-authorized convergence marker, not a FAILED receipt.
                    tx.exec_drop(
                        format!("UPDATE {table} SET state='UNKNOWN',result=CAST(? AS JSON) WHERE run_id=? AND effect_key=? AND request_digest=? AND state='PENDING'"),
                        (retryable_native_unknown().to_string(), &run, &effect, &digest),
                    )
                    .await
                    .map_err(db)?;
                    if tx.query_first::<i64, _>("SELECT ROW_COUNT()").await.map_err(db)? != Some(1) {
                        return Err("WIRE.EFFECT_UNKNOWN");
                    }
                    self.commit_active(fenced).await?;
                    Err("WIRE.EFFECT_UNKNOWN")
                }
                Err(Some(code)) => {
                    // A definite refusal may be retried, but never with a different request under this key.
                    tx.exec_drop(
                        format!("UPDATE {table} SET state='FAILED',result=CAST(? AS JSON) WHERE run_id=? AND effect_key=? AND request_digest=? AND state='PENDING'"),
                        (json!({"code":code,"retryableNative":true}).to_string(), &run, &effect, &digest),
                    )
                    .await
                    .map_err(db)?;
                    if tx.query_first::<i64, _>("SELECT ROW_COUNT()").await.map_err(db)? != Some(1) {
                        return Err("WIRE.EFFECT_UNKNOWN");
                    }
                    self.commit_active(fenced).await?;
                    Err(code)
                }
                Err(None) => {
                    // Keep uncertainty visible even when repeating the same command is permitted.
                    // The marker is host-generated; it authorizes scheduling a retry, not success.
                    let repeatable = spike_v4_worker::external_write_is_repeatable(op, &command);
                    let marker = repeatable.then(|| retryable_native_unknown().to_string());
                    tx.exec_drop(
                        format!("UPDATE {table} SET state='UNKNOWN',result=CAST(? AS JSON) WHERE run_id=? AND effect_key=? AND request_digest=? AND state IN ('PENDING','UNKNOWN')"),
                        (marker, &run, &effect, &digest),
                    )
                    .await
                    .map_err(db)?;
                    // An identical UNKNOWN update may legitimately affect zero rows.
                    // Verify the exact unresolved receipt instead of treating zero as success.
                    let exists: Option<u8> = tx
                        .exec_first(
                            format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE run_id=? AND effect_key=? AND request_digest=? AND state='UNKNOWN')"),
                            (&run, &effect, &digest),
                        )
                        .await
                        .map_err(db)?;
                    if exists != Some(1) {
                        return Err("WIRE.EFFECT_UNKNOWN");
                    }
                    self.commit_active(fenced).await?;
                    if repeatable { Err("WIRE.ADAPTER_UNAVAILABLE") } else { Err("WIRE.EFFECT_UNKNOWN") }
                }
            };
        }
        if op == "http" {
            let broker = rt.broker.clone().ok_or("WIRE.NOT_EXPOSED")?;
            let webhook = broker.is_webhook(name).then(|| text(input, "url")).transpose()?;
            // The intent commits before the call leaves, so a crash after sending leaves a PENDING row instead of a silent repeat.
            self.commit_active(fenced).await?;
            // Err(Some(code)) is a certain not-sent (or safely resendable) outcome; Err(None) is unknown.
            let provider_started = std::time::Instant::now();
            let mut answered_retry = None;
            let response: std::result::Result<Value, Option<&'static str>> = if let Some(url) = webhook {
                // Stable across attempts, so the subscriber's dedupe on webhook-id absorbs a resend.
                let id = format!("msg_{}", spike_v1_fixture::digest(&json!([self.lease.run_id.to_string(), effect])));
                spike_v6_transport::relational_jobs::webhook_effect_outcome(broker.deliver_webhook(name, url, &input["input"], &id).await, &id)
            } else {
                let key = spike_v6_transport::relational_jobs::job_http_provider_key(&self.lease.run_id.to_string(), &effect);
                let response=broker.call_as(name, &input["input"], Some(&key), Some(&self.lease.owner)).await;
                answered_retry=response.as_ref().ok().and_then(|response|broker.answered_status_retry(name,response));
                if answered_retry.is_some() { Err(Some("WIRE.RETRY_LATER")) }
                else { spike_v6_transport::relational_jobs::http_effect_outcome(response,query) }
            };
            if let (Some(exporter), Ok(effect_span)) = (rt.otlp.get(), EFFECT_SPAN.try_with(Clone::clone)) {
                // An unknown outcome is reported with the same code the effect span will carry.
                let failure = response.as_ref().err().map(|code| code.unwrap_or("WIRE.EFFECT_UNKNOWN"));
                let context = aip_execution::trace_context::current().unwrap_or_else(aip_execution::trace_context::TraceContext::generate);
                exporter.export_span(spike_v6_transport::job_spans::provider_span_data(
                    &context,
                    &effect_span,
                    &self.lease.run_id.to_string(),
                    name,
                    webhook.is_some(),
                    self.depth,
                    failure,
                    provider_started,
                ));
            }
            let mut fenced = rt.begin(&self.grant).await?;
            let tx = fenced.as_mut().map_err(db)?;
            rt.locked_lease(tx, &self.lease).await?;
            self.authorize_active(tx).await?;
            let table = rt.table("aip_effects");
            let run = self.lease.run_id.to_string();
            return match response {
                Ok(result) => {
                    tx.exec_drop(
                        format!("UPDATE {table} SET state='SUCCEEDED',result=CAST(? AS JSON) WHERE run_id=? AND effect_key=? AND request_digest=? AND state IN ('PENDING','UNKNOWN')"),
                        (result.to_string(), &run, &effect, &digest),
                    )
                    .await
                    .map_err(db)?;
                    if tx.query_first::<i64, _>("SELECT ROW_COUNT()").await.map_err(db)? != Some(1) {
                        return Err("WIRE.EFFECT_UNKNOWN");
                    }
                    self.commit_active(fenced).await?;
                    Ok(result)
                }
                Err(Some(_)) if prior_webhook_uncertain => Err("WIRE.EFFECT_UNKNOWN"),
                Err(Some(code)) => {
                    // Preserve the original request digest even when a repeat is safe.
                    // A later not-sent failure must not erase an earlier uncertain webhook.
                    let receipt=answered_retry.map_or_else(||json!({"code":code,"retryableHttp":true}),|retry|retry.marker());
                    tx.exec_drop(
                        format!("UPDATE {table} SET state='FAILED',result=CAST(? AS JSON) WHERE run_id=? AND effect_key=? AND request_digest=? AND state IN ('PENDING','UNKNOWN')"),
                        (receipt.to_string(), &run, &effect, &digest),
                    )
                    .await
                    .map_err(db)?;
                    if tx.query_first::<i64, _>("SELECT ROW_COUNT()").await.map_err(db)? != Some(1) {
                        return Err("WIRE.EFFECT_UNKNOWN");
                    }
                    self.commit_active(fenced).await?;
                    if let Some(retry)=answered_retry { self.provider_retry=Some(retry.after_ms()); }
                    Err(code)
                }
                Err(None) => {
                    tx.exec_drop(
                        format!("UPDATE {table} SET state='UNKNOWN' WHERE run_id=? AND effect_key=? AND request_digest=? AND state='PENDING'"),
                        (&run, &effect, &digest),
                    )
                    .await
                    .map_err(db)?;
                    if tx.query_first::<i64, _>("SELECT ROW_COUNT()").await.map_err(db)? != Some(1) {
                        return Err("WIRE.EFFECT_UNKNOWN");
                    }
                    self.commit_active(fenced).await?;
                    Err("WIRE.EFFECT_UNKNOWN")
                }
            };
        }
        if let Some((caps, caller)) = child {
            self.commit_active(fenced).await?;
            let worker = spike_v4_worker::Worker::try_start_configured(
                rt.workers.lang,
                rt.workers.dir.to_str().ok_or("WIRE.BAD_CONFIGURATION")?,
                rt.launch.clone(),
            )
            .await;
            let operation = &rt.facts["operations"][name];
            let failed_before_invoke = worker.is_err();
            let mut nested_authorizations = self.nested_authorizations.clone();
            nested_authorizations.push((name.to_owned(), input["input"].clone()));
            let mut child = JobHost {
                runtime: rt.clone(),
                lease: self.lease.clone(),
                grant: self.grant.clone(),
                public_id: self.public_id.clone(),
                prefix: format!("{path}/"),
                depth: self.depth + 1,
                budget: self.budget.clone(),
                capabilities: caps,
                nested_authorizations,
                provider_retry: None,
            };
            let output = match worker {
                Ok(mut worker) => {
                    let output = if operation["kind"] == "read" {
                        spike_v4_worker::invoke_operation(&mut worker, &rt.facts, name, &input["input"], &caller, rt.wire).await
                    } else {
                        spike_v4_worker::invoke_job(&mut worker, &rt.facts, name, &input["input"], &caller, rt.wire, &mut child).await
                    };
                    if worker.stop_checked().await.is_err() {
                        return Err(if matches!(&output, Err(error) if error.code == "WIRE.COMMIT_UNKNOWN") {
                            "WIRE.COMMIT_UNKNOWN"
                        } else {
                            "WIRE.EFFECT_UNKNOWN"
                        });
                    }
                    output
                }
                Err(_) if prior_nested_uncertain && !pure_nested_operation(operation) => return Err("WIRE.EFFECT_UNKNOWN"),
                Err(_) => Err(Reject { code: "WIRE.WORKER_FAILED", msg: "nested worker execution failed".into() }),
            };
            if let Some(code) = output
                .as_ref()
                .err()
                .and_then(|error| spike_v6_transport::relational_jobs::nested_recovery_error(operation, error.code, prior_nested_uncertain))
            {
                return Err(code);
            }
            let provider_retry=output.as_ref().err().and_then(spike_v4_worker::provider_retry_hint);
            if provider_retry.is_some() && prior_nested_uncertain { return Err("WIRE.EFFECT_UNKNOWN"); }
            let mut fenced = rt.begin(&self.grant).await?;
            let tx = fenced.as_mut().map_err(db)?;
            rt.locked_lease(tx, &self.lease).await?;
            child.authorize_active(tx).await?;
            let (state, value) = match &output {
                Ok(value) => ("SUCCEEDED", value.clone()),
                Err(error) => (
                    "FAILED",
                    if provider_retry.is_some() { json!({"code":"WIRE.RETRY_LATER","retryableProviderChild":true}) }
                    else { nested_retry_marker(operation, error.code, failed_before_invoke, prior_nested_uncertain).unwrap_or_else(|| json!({"code":error.code})) },
                ),
            };
            tx.exec_drop(
                format!(
                    "UPDATE {} SET state=?,result=CAST(? AS JSON) WHERE run_id=? AND effect_key=? AND request_digest=? AND state IN ('PENDING','UNKNOWN')",
                    rt.table("aip_effects")
                ),
                (state, value.to_string(), self.lease.run_id.to_string(), effect, &digest),
            )
            .await
            .map_err(db)?;
            if tx.query_first::<i64, _>("SELECT ROW_COUNT()").await.map_err(db)? != Some(1) {
                return Err("WIRE.EFFECT_UNKNOWN");
            }
            self.commit_active(fenced).await?;
            if let Some(hint)=provider_retry { self.provider_retry=Some(hint); return Err("WIRE.RETRY_LATER"); }
            return output.map_err(|error| spike_v6_transport::relational_jobs::nested_error(error.code));
        }
        Err("WIRE.ACCESS_NOT_DECLARED")
    }
}

#[cfg(test)]
mod tests {
    use spike_v3_write::tenant_ctx::{TenantContext, bind, run_as_owner, with_request_cell};

    #[tokio::test]
    async fn request_retry_requires_exact_conflict_route_and_bounded_attempts() {
        use super::*;
        use std::cell::Cell;
        for path in ["/jobs/enqueue", "/jobs/cancel", "/messages/enqueue"] {
            for errno in [ER_LOCK_DEADLOCK, ER_RECORD_CHANGED] {
                let attempts = Cell::new(0);
                let result = retry_request(path, || async {
                    attempts.set(attempts.get() + 1);
                    if attempts.get() == 1 {
                        let error = unavailable(Some(errno));
                        confirm_rollback();
                        return Err(error);
                    }
                    Ok(json!({"ok":true}))
                })
                .await;
                assert_eq!(result, Ok(json!({"ok":true})));
                assert_eq!(attempts.get(), 2);
            }
        }
        for (path, code, errno) in [
            ("/messages/claim", "WIRE.DB_UNAVAILABLE", Some(ER_LOCK_DEADLOCK)),
            ("/oauth/begin", "WIRE.DB_UNAVAILABLE", Some(ER_RECORD_CHANGED)),
            ("/jobs/signal", "WIRE.DB_UNAVAILABLE", Some(ER_RECORD_CHANGED)),
            ("/jobs/enqueue", "WIRE.COMMIT_UNKNOWN", Some(ER_LOCK_DEADLOCK)),
            ("/jobs/enqueue", "WIRE.DB_UNAVAILABLE", Some(1205)),
            ("/jobs/enqueue", "WIRE.DB_UNAVAILABLE", None),
            ("/jobs/enqueue", "WIRE.IDEMPOTENCY_MISMATCH", Some(ER_RECORD_CHANGED)),
        ] {
            let attempts = Cell::new(0);
            assert_eq!(
                retry_request(path, || async {
                    attempts.set(attempts.get() + 1);
                    unavailable(errno);
                    confirm_rollback();
                    Err(code)
                })
                .await,
                Err(code)
            );
            assert_eq!(attempts.get(), 1, "{path} {code} {errno:?}");
        }
        let attempts = Cell::new(0);
        assert_eq!(
            retry_request("/jobs/enqueue", || async {
                attempts.set(attempts.get() + 1);
                let code = unavailable(Some(ER_RECORD_CHANGED));
                confirm_rollback();
                Err(code)
            })
            .await,
            Err("WIRE.DB_UNAVAILABLE")
        );
        assert_eq!(attempts.get(), DEADLOCK_RETRIES + 1);
        let attempts = Cell::new(0);
        assert_eq!(
            retry_request("/jobs/enqueue", || async {
                attempts.set(attempts.get() + 1);
                Err(unavailable(Some(ER_RECORD_CHANGED)))
            })
            .await,
            Err("WIRE.DB_UNAVAILABLE")
        );
        assert_eq!(attempts.get(), 1, "a conflict without confirmed rollback cannot replay");
    }

    #[tokio::test]
    async fn request_retry_does_not_infer_errno_from_unstructured_error() {
        use super::*;
        LAST_ERRNO
            .scope(std::cell::Cell::new(None), async {
                assert_eq!(db("arbitrary diagnostic code: 1213"), "WIRE.DB_UNAVAILABLE");
                assert_eq!(LAST_ERRNO.with(std::cell::Cell::get), None);
                assert_eq!(store_error(aip_execution::Error::Database("mysql errno 1213 extra".into())), "WIRE.DB_UNAVAILABLE");
                assert_eq!(LAST_ERRNO.with(std::cell::Cell::get), None);
                assert_eq!(store_error(aip_execution::Error::SnapshotConflict), "WIRE.DB_UNAVAILABLE");
                assert_eq!(LAST_ERRNO.with(std::cell::Cell::get), Some(ER_RECORD_CHANGED));
                assert_eq!(message_error(aip_execution::messages::Error::Database("mysql errno 1213".into())), "WIRE.DB_UNAVAILABLE");
                assert_eq!(LAST_ERRNO.with(std::cell::Cell::get), Some(ER_LOCK_DEADLOCK));
                clear_retry_candidate();
                assert_eq!(LAST_ERRNO.with(std::cell::Cell::get), None);
            })
            .await;
    }

    /// SEC-02: a principal's durable objects belong to the tenant they were made under, and the background run of a queued job finds
    /// the very same owner string again (the lease check compares it with the stored grant's owner).
    #[tokio::test]
    async fn the_owner_of_a_principal_is_per_tenant_and_a_background_run_recovers_it() {
        let grant = DurablePrincipal { issuer: "https://issuer.test".into(), subject: "user-3".into(), actor_id: 3, issued_at: 1, min_iat: 0 };
        let plain = super::owner(&grant);
        let g = &grant;
        let under = |tenant: &'static str| async move {
            with_request_cell(async {
                assert!(bind(TenantContext { actor: "3".into(), tenant: tenant.into() }));
                super::owner(g)
            })
            .await
        };
        let (a, b) = (under("1").await, under("2").await);
        assert!(a != b && a != plain && b != plain, "{plain} {a} {b}");
        assert!(a.starts_with(&plain), "the tenant is a suffix of the principal's own owner: {a}");
        assert!(a.len() <= 255, "the owner column is VARCHAR(255)");
        run_as_owner(&a, async { assert_eq!(super::owner(&grant), a) }).await;
        run_as_owner(&plain, async { assert_eq!(super::owner(&grant), plain) }).await;
    }

    #[test]
    fn native_uncertain_replay_requires_the_exact_recovery_marker_and_repeatable_command() {
        let repeatable = json!({"command":"set_ex","value":"v","ttl_seconds":60});
        let marker = super::retryable_native_unknown().to_string();
        assert!(super::native_uncertain_resendable("UNKNOWN", Some(&marker), "redis", &repeatable));
        for (state, result) in [
            ("PENDING", None),
            ("PENDING", Some(marker.as_str())),
            ("UNKNOWN", None),
            ("UNKNOWN", Some("{}")),
            ("UNKNOWN", Some("{")),
            ("UNKNOWN", Some(r#"{"code":"WIRE.ADAPTER_UNAVAILABLE","retryableNativeUnknown":true,"extra":true}"#)),
        ] {
            assert!(!super::native_uncertain_resendable(state, result, "redis", &repeatable));
        }
        assert!(!super::native_uncertain_resendable("UNKNOWN", Some(&marker), "redis", &json!({"command":"incr_expire"})));
        assert!(!super::native_uncertain_resendable("UNKNOWN", Some(&marker), "mongo", &json!({"command":"delete_one","filter":{"video_id":"1"}})));
    }

    #[test]
    fn effect_receipt_decoding_preserves_json_null_but_rejects_corrupt_storage() {
        assert_eq!(super::decode_effect_receipt("SUCCEEDED", Some("null")), Ok(serde_json::Value::Null));
        for state in ["SUCCEEDED", "FAILED"] {
            assert_eq!(super::decode_effect_receipt(state, None), Err("WIRE.EFFECT_UNKNOWN"));
            assert_eq!(super::decode_effect_receipt(state, Some("{")), Err("WIRE.EFFECT_UNKNOWN"));
        }
        assert_eq!(super::decode_effect_receipt("FAILED", Some("{}")), Err("WIRE.EFFECT_UNKNOWN"));
        for code in ["WIRE.EFFECT_UNKNOWN", "WIRE.COMMIT_UNKNOWN", "WIRE.CANCELLATION_UNCONFIRMED"] {
            let receipt = serde_json::json!({"code":code}).to_string();
            assert_eq!(super::decode_effect_receipt("FAILED", Some(&receipt)), Err("WIRE.EFFECT_UNKNOWN"));
        }
        assert_eq!(
            super::decode_effect_receipt("FAILED", Some(r#"{"code":"WIRE.DELIVERY_FAILED","retryableHttp":true}"#)),
            Ok(serde_json::json!({"code":"WIRE.DELIVERY_FAILED","retryableHttp":true}))
        );
    }

    #[test]
    fn operator_settlement_receipts_are_what_the_runtime_replays_and_reopens() {
        use aip_execution::effect_settlement as settlement;
        // Applied: the journal row an operator writes decodes to exactly the receipt the broker would have returned.
        let applied = settlement::applied_receipt(200, serde_json::json!({"id":"ch_1"}));
        assert_eq!(super::decode_effect_receipt("SUCCEEDED", Some(&applied.to_string())), Ok(applied.clone()));
        assert_eq!(applied["retryAfterSeconds"], serde_json::Value::Null);
        // Not applied: the marker the runtime itself writes for a certain not-sent call, so the next redrive resends it.
        let reopened = settlement::not_applied_receipt();
        assert_eq!(super::decode_effect_receipt("FAILED", Some(&reopened.to_string())), Ok(reopened.clone()));
        assert!(super::retryable_http_result(&reopened, false, false));
    }

    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // Loopback-only, unencrypted test protocol. Frame complete MySQL packets rather
    // than guessing at TCP write boundaries. Arm once, after the fixture's setup.
    const DROP_COMMIT_ACK: usize = 1;
    const WITHHOLD_COMMIT: usize = 2;
    const STALL_COMMIT_ACK: usize = 3;

    struct MysqlCommitFault {
        address: std::net::SocketAddr,
        armed: Arc<AtomicUsize>,
        observed: tokio::sync::mpsc::UnboundedReceiver<usize>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for MysqlCommitFault {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn mysql_packet(reader: &mut (impl tokio::io::AsyncRead + Unpin)) -> std::io::Result<Vec<u8>> {
        let mut header = [0u8; 4];
        reader.read_exact(&mut header).await?;
        let len = usize::from(header[0]) | (usize::from(header[1]) << 8) | (usize::from(header[2]) << 16);
        let mut packet = vec![0u8; len + 4];
        packet[..4].copy_from_slice(&header);
        reader.read_exact(&mut packet[4..]).await?;
        Ok(packet)
    }

    async fn relay_mysql_commit_fault(
        client: tokio::net::TcpStream,
        upstream: &str,
        armed: Arc<AtomicUsize>,
        observed: tokio::sync::mpsc::UnboundedSender<usize>,
    ) -> std::io::Result<()> {
        let server = tokio::net::TcpStream::connect(upstream).await?;
        client.set_nodelay(true)?;
        server.set_nodelay(true)?;
        let (mut cr, mut cw) = client.into_split();
        let (mut sr, mut sw) = server.into_split();
        let awaiting_commit_ack = AtomicUsize::new(0);
        let front = async {
            loop {
                let packet = mysql_packet(&mut cr).await?;
                // COM_QUERY, sequence zero, exact COMMIT command (not a substring
                // in a SQL statement, prepared parameter, or authentication packet).
                if packet.get(3..5) == Some(&[0, 3]) && packet[5..].eq_ignore_ascii_case(b"COMMIT") {
                    match armed.swap(0, Ordering::SeqCst) {
                        WITHHOLD_COMMIT => {
                            let _ = observed.send(WITHHOLD_COMMIT);
                            return Ok(());
                        }
                        fault @ (DROP_COMMIT_ACK | STALL_COMMIT_ACK) => awaiting_commit_ack.store(fault, Ordering::SeqCst),
                        _ => {}
                    }
                }
                sw.write_all(&packet).await?;
            }
        };
        let back = async {
            loop {
                let packet = mysql_packet(&mut sr).await?;
                // A successful COM_QUERY COMMIT returns an OK packet, sequence 1.
                // Do not report an error packet as proof of a committed outcome.
                let fault = awaiting_commit_ack.swap(0, Ordering::SeqCst);
                if fault != 0 && packet.get(3..5) == Some(&[1, 0]) {
                    let _ = observed.send(fault);
                    if fault == STALL_COMMIT_ACK {
                        // Keep TCP open well beyond the caller's five-second ACK
                        // budget. No FIN/RST can rescue the timeout test.
                        tokio::time::sleep(Duration::from_secs(30)).await;
                    }
                    return Ok(());
                }
                cw.write_all(&packet).await?;
            }
        };
        tokio::select! {
            result = front => result,
            result = back => result,
        }
    }

    impl MysqlCommitFault {
        async fn start(upstream: String) -> Self {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let armed = Arc::new(AtomicUsize::new(0));
            let (sender, observed) = tokio::sync::mpsc::unbounded_channel();
            let state = armed.clone();
            let task = tokio::spawn(async move {
                let mut connections = tokio::task::JoinSet::new();
                loop {
                    tokio::select! {
                        accepted = listener.accept() => {
                            let Ok((client, _)) = accepted else { break };
                            let (upstream, state, sender) = (upstream.clone(), state.clone(), sender.clone());
                            connections.spawn(async move {
                                let _ = relay_mysql_commit_fault(client, &upstream, state, sender).await;
                            });
                        }
                        _ = connections.join_next(), if !connections.is_empty() => {}
                    }
                }
            });
            Self { address, armed, observed, task }
        }

        fn arm(&self, fault: usize) {
            assert_eq!(self.armed.swap(fault, Ordering::SeqCst), 0);
        }

        async fn confirm(&mut self, fault: usize) {
            assert_eq!(tokio::time::timeout(Duration::from_secs(5), self.observed.recv()).await.unwrap(), Some(fault));
        }
    }

    #[test]
    fn subsequent_rejection_does_not_resolve_an_uncertain_commit() {
        for code in ["WIRE.LEASE_LOST", "WIRE.DEPLOYMENT_CHANGED", "WIRE.UNAUTHENTICATED", "WIRE.DB_UNAVAILABLE"] {
            assert_eq!(settlement_failure_code(code, false), code);
            assert_eq!(settlement_failure_code(code, true), "WIRE.COMMIT_UNKNOWN");
        }
    }

    #[tokio::test]
    async fn stalled_heartbeat_cannot_outlive_the_outage_budget() {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(20);
        assert_eq!(bounded_heartbeat(deadline, std::future::pending()).await, Err("WIRE.DB_UNAVAILABLE"));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        assert_eq!(bounded_heartbeat(deadline, async { Ok(()) }).await, Ok(()));
        assert_eq!(bounded_heartbeat(deadline, async { Err("WIRE.LEASE_LOST") }).await, Err("WIRE.LEASE_LOST"));
    }

    #[test]
    fn nested_retry_markers_do_not_reopen_ambiguous_managed_failures() {
        let pure = json!({"kind":"read","effect":"none","access":{}});
        let managed = json!({"kind":"job","effect":"managed","access":{"read.Video":true}});
        let pure_marker = nested_retry_marker(&pure, "WIRE.WORKER_FAILED", false, true).unwrap();
        assert!(retryable_nested_result(&pure, &pure_marker));
        assert!(!retryable_nested_result(&managed, &pure_marker));
        let before_invoke = nested_retry_marker(&managed, "WIRE.WORKER_FAILED", true, false).unwrap();
        assert!(retryable_nested_result(&managed, &before_invoke));
        assert!(nested_retry_marker(&managed, "WIRE.WORKER_FAILED", true, true).is_none());
        assert!(nested_retry_marker(&managed, "WIRE.WORKER_FAILED", false, false).is_none());
        assert!(nested_retry_marker(&pure, "WIRE.COMMIT_UNKNOWN", false, false).is_none());
        assert!(!retryable_nested_result(&managed, &json!({"code":"WIRE.WORKER_FAILED"})));
    }

    const META: &str = "aip_t_job_http";
    const SOURCE: &str = "aip_t_job_http_src";
    const DEFINITION: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Video {
 fields { id: Id; owner: Member; views: Int(0..100) default database }
 rows read when true
 transition increment { from views < 100; allow owner = actor; to views = views + 1 }
 expose apply increment { target id; bulk maxRows 1; internal }
 transition revise { from true; allow owner = actor; patch views; expect views }
 expose apply revise { target id; bulk maxRows 1; internal }
 transition add { input { qty: Int(1..10) }; from views < 100; allow owner = actor; to views = views + input.qty }
 expose apply add { target id; bulk maxRows 1; internal }
 expose read { select id, views; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
}
operation job incrementJob {
 input { id: Video.Id }
 output { count: Int }
 allow actor != null
 access read.Video, Video.increment, Video.revise, Video.add, jobs.knownChild
 effect managed
 deadline 5s
 implementation "worker.jobView"
}
operation job knownChild {
 input { id: Video.Id }
 output { count: Int }
 allow actor != null
 effect managed
 deadline 5s
 implementation "worker.jobView"
}
"#;
    struct Dir(std::path::PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    struct Paused(Arc<MysqlJobs>);
    impl RelationalJobs for Paused {
        fn handle<'a>(&'a self, path: &'a str, body: &'a Value, grant: &'a DurablePrincipal) -> BackendFuture<'a, Value> {
            self.0.handle(path, body, grant)
        }
        fn supervise(self: Arc<Self>) -> BackendFuture<'static, ()> {
            Box::pin(std::future::pending())
        }
    }
    fn grant(actor: i64) -> DurablePrincipal {
        DurablePrincipal { issuer: "https://test.example".into(), subject: format!("user-{actor}"), actor_id: actor, issued_at: 1, min_iat: 0 }
    }
    struct Auth;
    impl spike_v6_transport::auth::Authenticator for Auth {
        fn verify_session<'a>(
            &'a self,
            token: &'a str,
        ) -> BackendFuture<'a, std::result::Result<spike_v6_transport::auth::Session, spike_v6_transport::auth::AuthError>> {
            Box::pin(async move {
                let actor = token.parse::<i64>().map_err(|_| spike_v6_transport::auth::AuthError::BadSignature)?;
                spike_v6_transport::auth::Session::new_durable(grant(actor), i64::MAX / 1000)
            })
        }
    }
    async fn post(address: SocketAddr, path: &str, contract: &str, actor: Option<i64>, body: Value) -> Value {
        let auth = actor.map(|actor| format!("authorization: Bearer {actor}\r\n")).unwrap_or_default();
        let body = body.to_string();
        let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
        socket
            .write_all(
                format!(
                    "POST {path} HTTP/1.1\r\nhost: localhost\r\n{auth}x-aip-contract: {contract}\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut output = String::new();
        tokio::time::timeout(Duration::from_secs(15), socket.read_to_string(&mut output)).await.unwrap().unwrap();
        serde_json::from_str(output.split_once("\r\n\r\n").unwrap().1).unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "requires a run-owned MySQL 8.4 fixture; direct HTTP persistence and callback journal, no worker subprocess"]
    async fn mysql_job_http_and_effect_journal_preserve_owner_lease_and_transaction_boundaries() {
        let url = std::env::var("AIP_TEST_MYSQL_URL").unwrap();
        aip_test_support::validate_mysql_admin_url(&url).unwrap();
        let admin = MysqlDriver::connect(&url).await.unwrap();
        let mut setup = admin.pool().get_conn().await.unwrap();
        for schema in [META, SOURCE] {
            setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
        }
        setup.query_drop(format!("CREATE DATABASE `{SOURCE}`")).await.unwrap();
        setup.query_drop(format!("CREATE TABLE `{SOURCE}`.member(id BIGINT PRIMARY KEY) ENGINE=InnoDB")).await.unwrap();
        setup.query_drop(format!("CREATE TABLE `{SOURCE}`.video(id BIGINT PRIMARY KEY,owner_id BIGINT NOT NULL,views BIGINT NOT NULL DEFAULT 0,FOREIGN KEY(owner_id) REFERENCES `{SOURCE}`.member(id)) ENGINE=InnoDB")).await.unwrap();
        setup.query_drop(format!("INSERT INTO `{SOURCE}`.member VALUES(1),(2)")).await.unwrap();
        setup.query_drop(format!("INSERT INTO `{SOURCE}`.video VALUES(10,1,0),(11,2,0)")).await.unwrap();
        let facts = spike_v1_fixture::load_str(DEFINITION, spike_v1_fixture::Form::A).unwrap().execution;
        sqlgen::try_set_schema(META).unwrap();
        let digest = spike_v1_fixture::digest(&facts);
        let fingerprint = admin.ensure_meta_schema_bootstrap(META, SOURCE, &digest).await.unwrap();
        setup.query_drop(format!("CREATE VIEW `{META}`.member AS SELECT * FROM `{SOURCE}`.member")).await.unwrap();
        setup.query_drop(format!("CREATE VIEW `{META}`.video AS SELECT * FROM `{SOURCE}`.video")).await.unwrap();
        setup.query_drop(format!("INSERT INTO `{META}`.aip_principals(issuer,subject,actor_id) VALUES('https://test.example','user-1',1),('https://test.example','user-2',2)")).await.unwrap();
        setup.query_drop("DROP USER IF EXISTS 'aip_t_jobs_rt'@'%'").await.unwrap();
        setup.query_drop("CREATE USER 'aip_t_jobs_rt'@'%' IDENTIFIED BY 'jobs_test_only'").await.unwrap();
        for schema in [SOURCE, META] {
            setup
                .query_drop(format!("GRANT SELECT,INSERT,UPDATE,DELETE,CREATE TEMPORARY TABLES ON `{schema}`.* TO 'aip_t_jobs_rt'@'%'"))
                .await
                .unwrap();
        }
        let endpoint = url.split_once('@').unwrap().1.split('/').next().unwrap();
        let mut commit_fault = MysqlCommitFault::start(endpoint.to_owned()).await;
        let driver =
            MysqlDriver::from_url_with_ca(&format!("mysql://aip_t_jobs_rt:jobs_test_only@{}/{SOURCE}?sslmode=disable", commit_fault.address), None)
                .unwrap();
        let fence = MysqlDeploymentFence::from_fingerprint(META, SOURCE, &digest, &fingerprint).unwrap();
        let backend = Arc::new(MysqlBackend::new(driver.clone(), fence.clone()));
        let dir = Dir(std::env::temp_dir().join(format!("aip-jobs-unit-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(dir.0.join("worker.py"), "async def jobView(input, ctx):\n return {'count': 1}\n").unwrap();
        let workers = ReadExtensions { lang: spike_v6_transport::server::WorkerLang::Python, dir: dir.0.clone() };
        let mut infra = spike_v6_transport::infrastructure::Infrastructure::default();
        let runtime = Arc::new(
            MysqlJobs::new(
                driver.clone(),
                fence,
                META.into(),
                digest,
                Arc::new(facts.clone()),
                IdWire::DecimalString,
                backend.clone(),
                workers,
                None,
                &infra,
            )
            .unwrap(),
        );
        runtime.check_storage().await.unwrap();
        // Pause only the dispatcher. All HTTP, catalog, principal, store and effect queries below are real MySQL.
        infra.relational_jobs = Some(Arc::new(Paused(runtime.clone())));
        let server = spike_v6_transport::server::listen_relational(
            facts,
            IdWire::DecimalString,
            "127.0.0.1:0".parse().unwrap(),
            backend,
            spike_v6_transport::server::ServerOptions::default(),
            infra,
            Some(Arc::new(Auth)),
        )
        .await
        .unwrap();
        let address = server.address;
        let contract = runtime.contract();
        let request = json!({"operation":"incrementJob","input":{"id":"10"},"key":"작업 1","delayMs":0});
        assert_eq!(post(address, "/jobs/enqueue", &contract, None, request.clone()).await["code"], "WIRE.UNAUTHENTICATED");
        assert_eq!(post(address, "/jobs/enqueue", &"0".repeat(64), Some(1), request.clone()).await["code"], "WIRE.CONTRACT_MISMATCH");
        let accepted = post(address, "/jobs/enqueue", &contract, Some(1), request.clone()).await;
        assert_eq!(accepted["ok"], true, "{accepted}");
        let id = accepted["run"]["id"].as_str().unwrap().to_owned();
        assert_eq!(post(address, "/jobs/enqueue", &contract, Some(1), request.clone()).await["run"]["id"], id);
        let mut conflict = request.clone();
        conflict["input"]["id"] = json!("11");
        assert_eq!(post(address, "/jobs/enqueue", &contract, Some(1), conflict).await["code"], "WIRE.IDEMPOTENCY_MISMATCH");
        for path in ["/jobs/status", "/jobs/result", "/jobs/cancel"] {
            assert_eq!(post(address, path, &contract, Some(2), json!({"id":id})).await["code"], "WIRE.NOT_FOUND");
        }
        assert_eq!(post(address, "/jobs/result", &contract, Some(1), json!({"id":id})).await["code"], "WIRE.JOB_NOT_READY");
        let store = runtime.store().unwrap();
        let mut conn = driver.pool().get_conn().await.unwrap();
        let lease = store.claim(&mut conn, "test-dispatcher").await.unwrap().unwrap();
        // A short attempt is capped at its own deadline on the very first
        // claim, so an otherwise valid heartbeat may affect zero rows.
        setup
            .exec_drop(
                format!("UPDATE `{META}`.aip_jobs SET lease_until=LEAST(run_deadline,attempt_deadline) WHERE id=?"),
                (lease.run_id.to_string(),),
            )
            .await
            .unwrap();
        // The operation's declared timeout is 5s, shorter than the 30s lease.
        // The timestamp must stay exactly the same across both heartbeats.
        let capped: String = setup
            .exec_first(format!("SELECT CAST(lease_until AS CHAR) FROM `{META}`.aip_jobs WHERE id=?"), (lease.run_id.to_string(),))
            .await
            .unwrap()
            .unwrap();
        assert!(store.heartbeat(&mut conn, &lease).await.unwrap());
        assert!(store.heartbeat(&mut conn, &lease).await.unwrap());
        let after: String = setup
            .exec_first(format!("SELECT CAST(lease_until AS CHAR) FROM `{META}`.aip_jobs WHERE id=?"), (lease.run_id.to_string(),))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(after, capped);
        let receipt: SettlementReceipt = ("SUCCEEDED".into(), lease.epoch, lease.attempt, None, Some("{}".into()), None, 1);
        assert!(settlement_receipt_matches(&receipt, &receipt, &lease));
        let mut uncleared = receipt.clone();
        uncleared.6 = 0;
        assert!(!settlement_receipt_matches(&receipt, &uncleared, &lease));
        assert!(!settlement_receipt_matches(&uncleared, &uncleared, &lease));
        for (state, output, error) in [
            ("SUCCEEDED", None, None),
            ("SUCCEEDED", Some("{"), None),
            ("SUCCEEDED", Some("null"), Some("WIRE.WORKER_FAILED")),
            ("FAILED", None, None),
            ("FAILED", Some("{}"), Some("WIRE.EFFECT_UNKNOWN")),
            ("QUEUED", None, Some("")),
            ("CANCELLED", Some("null"), None),
        ] {
            let malformed: SettlementReceipt =
                (state.into(), lease.epoch, lease.attempt, None, output.map(str::to_owned), error.map(str::to_owned), 1);
            assert!(!settlement_receipt_matches(&malformed, &malformed, &lease));
        }
        for (state, output, error) in [
            ("SUCCEEDED", Some("null"), None),
            ("FAILED", None, Some("WIRE.EFFECT_UNKNOWN")),
            ("QUEUED", None, Some("WIRE.RETRY_LATER")),
            ("CANCELLED", None, Some("WIRE.RETRY_LATER")),
        ] {
            let valid: SettlementReceipt = (state.into(), lease.epoch, lease.attempt, None, output.map(str::to_owned), error.map(str::to_owned), 1);
            assert!(settlement_receipt_matches(&valid, &valid, &lease));
        }
        let mut stale = lease.clone();
        stale.epoch -= 1;
        assert!(!store.heartbeat(&mut conn, &stale).await.unwrap());
        stale = lease.clone();
        stale.worker.push_str("-other");
        assert!(!store.heartbeat(&mut conn, &stale).await.unwrap());
        // Restore the ordinary heartbeat window before the remaining fixture.
        setup
            .exec_drop(
                format!(
                    "UPDATE `{META}`.aip_jobs SET lease_until=LEAST(run_deadline,attempt_deadline,UTC_TIMESTAMP(6)+INTERVAL 30 SECOND) WHERE id=?"
                ),
                (lease.run_id.to_string(),),
            )
            .await
            .unwrap();
        let mut host = JobHost {
            runtime: runtime.clone(),
            lease: lease.clone(),
            grant: grant(1),
            public_id: None,
            prefix: String::new(),
            depth: 0,
            budget: Arc::new(AtomicUsize::new(0)),
            nested_authorizations: Vec::new(),
            provider_retry: None,
            capabilities: vec![
                "apply.Video.increment".into(),
                "apply.Video.revise".into(),
                "apply.Video.add".into(),
                "read.Video".into(),
                "jobs.knownChild".into(),
            ],
        };
        // A lease is bound to the exact owner, worker and epoch, not just a run ID.
        // Each negative probe uses a fresh transaction and cannot change the stored run.
        for invalid in [
            aip_execution::Lease { owner: "wrong-owner".into(), ..lease.clone() },
            aip_execution::Lease { worker: "wrong-worker".into(), ..lease.clone() },
            aip_execution::Lease { epoch: lease.epoch + 1, ..lease.clone() },
        ] {
            let mut fenced = runtime.begin(&host.grant).await.unwrap();
            assert_eq!(runtime.locked_lease(fenced.as_mut().unwrap(), &invalid).await, Err("WIRE.LEASE_LOST"));
        }
        for column in ["lease_until", "attempt_deadline", "run_deadline"] {
            let mut fenced = runtime.begin(&host.grant).await.unwrap();
            let tx = fenced.as_mut().unwrap();
            runtime.locked_lease(tx, &lease).await.unwrap();
            tx.exec_drop(
                format!("UPDATE `{META}`.aip_jobs SET {column}=UTC_TIMESTAMP(6) - INTERVAL 1 SECOND WHERE id=?"),
                (lease.run_id.to_string(),),
            )
            .await
            .unwrap();
            assert_eq!(runtime.locked_lease(tx, &lease).await, Err("WIRE.LEASE_LOST"));
        }
        // A fresh statement must reject a lease that expired after the first
        // locking read; rollback the test deadline rather than changing the run.
        let mut fenced = runtime.begin(&host.grant).await.unwrap();
        let tx = fenced.as_mut().unwrap();
        tx.exec_drop(
            format!("UPDATE `{META}`.aip_jobs SET lease_until=UTC_TIMESTAMP(6) + INTERVAL 200000 MICROSECOND WHERE id=?"),
            (lease.run_id.to_string(),),
        )
        .await
        .unwrap();
        runtime.check_live_lease_row(tx, &lease).await.unwrap();
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_eq!(runtime.check_live_lease_row(tx, &lease).await, Err("WIRE.LEASE_LOST"));
        drop(fenced);

        // The final fence must reject a deadline crossed after admission and roll back
        // both the mutation and the in-transaction deadline change.
        let mut fenced = runtime.begin(&host.grant).await.unwrap();
        let tx = fenced.as_mut().unwrap();
        runtime.locked_lease(tx, &lease).await.unwrap();
        tx.query_drop(format!("UPDATE `{SOURCE}`.video SET views=99 WHERE id=10")).await.unwrap();
        tx.exec_drop(
            format!("UPDATE `{META}`.aip_jobs SET run_deadline=UTC_TIMESTAMP(6) - INTERVAL 1 SECOND WHERE id=?"),
            (lease.run_id.to_string(),),
        )
        .await
        .unwrap();
        assert_eq!(host.commit_active(fenced).await, Err("WIRE.LEASE_LOST"));
        let rolled_back: Option<i64> = setup.query_first(format!("SELECT views FROM `{SOURCE}`.video WHERE id=10")).await.unwrap();
        assert_eq!(rolled_back, Some(0));

        let effect = json!({"ids":["10"],"key":"increment"});
        // A mismatched cached actor identity must fail before the callback can
        // create either a business mutation or an effect-journal row.
        host.public_id = Some("00000000-0000-4000-8000-000000000001".to_owned());
        assert_eq!(host.dispatch("apply", "Video.increment", &effect).await, Err("WIRE.UNAUTHENTICATED"));
        assert_eq!(host.reauthorize_active().await, Err("WIRE.UNAUTHENTICATED"));
        host.public_id = None;
        let unchanged: Option<i64> = setup.query_first(format!("SELECT views FROM `{SOURCE}`.video WHERE id=10")).await.unwrap();
        assert_eq!(unchanged, Some(0));
        let journal_rows: Option<i64> =
            setup.exec_first(format!("SELECT COUNT(*) FROM `{META}`.aip_effects WHERE run_id=?"), (lease.run_id.to_string(),)).await.unwrap();
        assert_eq!(journal_rows, Some(0));

        // An invalid ancestor input must prevent an otherwise permitted leaf effect.
        host.nested_authorizations = vec![("incrementJob".into(), json!({})), ("incrementJob".into(), json!({"id":"10"}))];
        assert_eq!(host.dispatch("apply", "Video.increment", &effect).await.unwrap_err(), "WIRE.BAD_VALUE");
        let unchanged: Option<i64> = setup.query_first(format!("SELECT views FROM `{SOURCE}`.video WHERE id=10")).await.unwrap();
        assert_eq!(unchanged, Some(0));
        host.nested_authorizations[0].1 = json!({"id":"10"});
        let first = host.dispatch("apply", "Video.increment", &effect).await.unwrap();
        host.nested_authorizations.clear();
        assert_eq!(first["changed"], json!(["10"]));
        for request in [json!({"read":"Video","aggregate":"Video.total","input":{}}), json!({"read":"Video","report":"Video.report"})] {
            assert_eq!(host.dispatch("read", "Video", &request).await, Err("WIRE.BAD_VALUE"));
        }
        let read = host.dispatch("read", "Video", &json!({"read":"Video","select":["id","views"]})).await.unwrap();
        assert_eq!(read["rows"][0], json!({"id":"10","views":1}));
        assert_eq!(host.dispatch("apply", "Video.increment", &effect).await.unwrap(), first, "same attempt replays");
        assert_eq!(
            host.dispatch("apply", "Video.increment", &json!({"ids":["11"],"key":"increment"})).await.unwrap_err(),
            "WIRE.IDEMPOTENCY_MISMATCH"
        );
        assert_eq!(host.dispatch("apply", "Video.increment", &json!({"ids":["11"],"key":"denied"})).await.unwrap_err(), "WIRE.FORBIDDEN");
        assert!(store.retry(&mut conn, &lease, "WIRE.WORKER_FAILED").await.unwrap());
        setup.query_drop(format!("UPDATE `{META}`.aip_jobs SET next_run_at=UTC_TIMESTAMP(6)")).await.unwrap();
        let next = store.claim(&mut conn, "test-dispatcher-2").await.unwrap().unwrap();
        assert_eq!(next.epoch, lease.epoch + 1);
        assert_eq!(host.dispatch("apply", "Video.increment", &effect).await.unwrap_err(), "WIRE.LEASE_LOST");
        assert_eq!(runtime.settle(&lease, Ok(json!({"count":99})), false, None, None, None).await, Err("WIRE.LEASE_LOST"));
        assert_eq!(store.status(&mut conn, &id, &next.owner).await.unwrap().unwrap().state, "RUNNING");
        host.lease = next.clone();
        assert_eq!(host.dispatch("apply", "Video.increment", &effect).await.unwrap(), first, "a recovered attempt replays the committed effect");
        assert_eq!(
            host.dispatch("apply", "Video.increment", &json!({"ids":["11"],"key":"denied"})).await.unwrap_err(),
            "WIRE.FORBIDDEN",
            "business refusal is journaled"
        );
        // A replay is a read, even when its stored result is a failure. Losing the
        // read-only COMMIT acknowledgement must not invent an uncertain mutation.
        let denied_effect = json!({"ids":["11"],"key":"denied"});
        commit_fault.arm(DROP_COMMIT_ACK);
        assert_eq!(host.dispatch("apply", "Video.increment", &denied_effect).await, Err("WIRE.DB_UNAVAILABLE"));
        commit_fault.confirm(DROP_COMMIT_ACK).await;
        assert_eq!(host.dispatch("apply", "Video.increment", &denied_effect).await, Err("WIRE.FORBIDDEN"));

        // Seed known terminal child outcomes on this recovered lease. No worker
        // should be started for either replay or a conflicting request digest.
        for (key, stored, expected) in
            [("child-invalid", "WIRE.OUTPUT_INVALID", "WIRE.STEP_FAILED"), ("child-rejected", "WIRE.EXTENSION_REJECTED", "WIRE.EXTENSION_REJECTED")]
        {
            let input = json!({"input":{"id":"10"},"key":key});
            let path = format!("jobs.knownChild:{}", spike_v1_fixture::digest(&json!(key)));
            let effect_key = spike_v1_fixture::digest(&json!(path));
            let request_digest = spike_v1_fixture::digest(&json!(["jobs", "knownChild", input, next.implementation]));
            let result = json!({"code":stored}).to_string();
            setup
                .exec_drop(
                    format!("INSERT INTO `{META}`.aip_effects(run_id,effect_key,request_digest,state,result) VALUES(?,?,?,'FAILED',CAST(? AS JSON))"),
                    (next.run_id.to_string(), &effect_key, &request_digest, &result),
                )
                .await
                .unwrap();
            for _ in 0..2 {
                assert_eq!(host.dispatch("jobs", "knownChild", &input).await, Err(expected));
            }
            let changed_input = json!({"input":{"id":"11"},"key":key});
            assert_eq!(host.dispatch("jobs", "knownChild", &changed_input).await, Err("WIRE.IDEMPOTENCY_MISMATCH"));
            let journal: Option<(String, String)> = setup
                .exec_first(
                    format!("SELECT state,CAST(result AS CHAR) FROM `{META}`.aip_effects WHERE run_id=? AND effect_key=?"),
                    (next.run_id.to_string(), &effect_key),
                )
                .await
                .unwrap();
            let (state, result) = journal.unwrap();
            assert_eq!(state, "FAILED");
            assert_eq!(serde_json::from_str::<Value>(&result).unwrap(), json!({"code":stored}));
        }
        let changed: Option<i64> = setup.query_first(format!("SELECT views FROM `{SOURCE}`.video WHERE id=10")).await.unwrap();
        assert_eq!(changed, Some(1));
        let denied: Option<i64> = setup.query_first(format!("SELECT views FROM `{SOURCE}`.video WHERE id=11")).await.unwrap();
        assert_eq!(denied, Some(0));
        let patch = json!({"ids":["10"],"key":"patch","values":{"views":3},"expect":{"views":1}});
        let patched = host.dispatch("apply", "Video.revise", &patch).await.unwrap();
        assert_eq!(patched["changed"], json!(["10"]));
        assert_eq!(host.dispatch("apply", "Video.revise", &patch).await.unwrap(), patched);
        let mismatch = json!({"ids":["10"],"key":"patch","values":{"views":4},"expect":{"views":1}});
        assert_eq!(host.dispatch("apply", "Video.revise", &mismatch).await, Err("WIRE.IDEMPOTENCY_MISMATCH"));
        let stale = json!({"ids":["10"],"key":"stale-patch","values":{"views":4},"expect":{"views":1}});
        assert_eq!(host.dispatch("apply", "Video.revise", &stale).await, Err("WIRE.CONFLICT"));
        let denied = json!({"ids":["11"],"key":"denied-patch","values":{"views":4},"expect":{"views":0}});
        assert_eq!(host.dispatch("apply", "Video.revise", &denied).await, Err("WIRE.FORBIDDEN"));
        assert_eq!(host.dispatch("apply", "Video.revise", &denied).await, Err("WIRE.FORBIDDEN"));
        let extra = json!({"ids":["10"],"key":"undeclared-input","values":{"views":4},"expect":{"views":3},"input":{"qty":1}});
        assert_eq!(host.dispatch("apply", "Video.revise", &extra).await, Err("WIRE.UNKNOWN_KEY"));
        let add = json!({"ids":["10"],"key":"add-qty","input":{"qty":2}});
        let added = host.dispatch("apply", "Video.add", &add).await.unwrap();
        assert_eq!(added["changed"], json!(["10"]));
        assert_eq!(host.dispatch("apply", "Video.add", &add).await.unwrap(), added);
        let changed = json!({"ids":["10"],"key":"add-qty","input":{"qty":3}});
        assert_eq!(host.dispatch("apply", "Video.add", &changed).await, Err("WIRE.IDEMPOTENCY_MISMATCH"));
        let invalid = json!({"ids":["10"],"key":"add-invalid","input":{"qty":0}});
        assert_eq!(host.dispatch("apply", "Video.add", &invalid).await, Err("WIRE.BAD_VALUE"));
        assert_eq!(setup.query_first::<i64, _>(format!("SELECT views FROM `{SOURCE}`.video WHERE id=10")).await.unwrap(), Some(5));
        assert_eq!(setup.query_first::<i64, _>(format!("SELECT views FROM `{SOURCE}`.video WHERE id=11")).await.unwrap(), Some(0));
        let restore = json!({"ids":["10"],"key":"restore-patch","values":{"views":1},"expect":{"views":5}});
        assert_eq!(host.dispatch("apply", "Video.revise", &restore).await.unwrap()["changed"], json!(["10"]));
        let mut receipt = None;
        commit_fault.arm(DROP_COMMIT_ACK);
        assert_eq!(
            runtime.settle_attempt(&next, Ok(json!({"count":1})), false, None, None, None, None, &mut receipt).await,
            Err("WIRE.COMMIT_UNKNOWN")
        );
        commit_fault.confirm(DROP_COMMIT_ACK).await;
        let expected = receipt.unwrap();
        assert_eq!(expected.0, "SUCCEEDED");
        assert!(expected.3.is_none());
        // The real server acknowledged COMMIT, but the client never saw it.
        // Only the exact stored receipt for this attempt can be reconciled.
        runtime.settle_attempt(&next, Ok(json!({"count":99})), false, None, None, None, Some(&expected), &mut None).await.unwrap();
        let mut wrong = expected.clone();
        wrong.2 += 1;
        assert_eq!(
            runtime.settle_attempt(&next, Ok(json!({"count":99})), false, None, None, None, Some(&wrong), &mut None).await,
            Err("WIRE.LEASE_LOST")
        );
        let mut wrong = expected.clone();
        wrong.4 = Some(r#"{"count":99}"#.to_owned());
        assert_eq!(
            runtime.settle_attempt(&next, Ok(json!({"count":99})), false, None, None, None, Some(&wrong), &mut None).await,
            Err("WIRE.LEASE_LOST")
        );
        let status = post(address, "/jobs/status", &contract, Some(1), json!({"id":id})).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED");
        assert!(status["run"]["output"].is_null());
        assert_eq!(post(address, "/jobs/result", &contract, Some(1), json!({"id":id})).await["output"], json!({"count":1}));
        // In the opposite fault, the server never sees COMMIT. The production
        // settlement loop must retry the outcome on the same lease, not run the worker again.
        let mut withheld = request.clone();
        withheld["key"] = json!("withheld-settlement");
        let accepted = post(address, "/jobs/enqueue", &contract, Some(1), withheld).await;
        let withheld_id = accepted["run"]["id"].as_str().unwrap();
        let withheld_lease = store.claim(&mut conn, "test-dispatcher-withheld").await.unwrap().unwrap();
        assert_eq!(withheld_lease.run_id.to_string(), withheld_id);
        commit_fault.arm(WITHHOLD_COMMIT);
        runtime.settle(&withheld_lease, Ok(json!({"count":2})), false, None, None, None).await.unwrap();
        commit_fault.confirm(WITHHOLD_COMMIT).await;
        let withheld_status = store.status(&mut conn, withheld_id, &withheld_lease.owner).await.unwrap().unwrap();
        assert_eq!(withheld_status.state, "SUCCEEDED");
        assert_eq!(withheld_status.attempt, 1);
        assert_eq!(post(address, "/jobs/result", &contract, Some(1), json!({"id":withheld_id})).await["output"], json!({"count":2}));
        assert_eq!(setup.query_first::<i64, _>(format!("SELECT views FROM `{SOURCE}`.video WHERE id=10")).await.unwrap(), Some(1));

        // A live TCP connection that stops delivering the COMMIT reply must
        // exercise the timeout, not the immediate disconnected-socket path.
        let mut stalled = request.clone();
        stalled["key"] = json!("stalled-settlement");
        let accepted = post(address, "/jobs/enqueue", &contract, Some(1), stalled).await;
        let stalled_id = accepted["run"]["id"].as_str().unwrap();
        let stalled_lease = store.claim(&mut conn, "test-dispatcher-stalled").await.unwrap().unwrap();
        assert_eq!(stalled_lease.run_id.to_string(), stalled_id);
        commit_fault.arm(STALL_COMMIT_ACK);
        let started = std::time::Instant::now();
        tokio::time::timeout(Duration::from_secs(15), runtime.settle(&stalled_lease, Ok(json!({"count":3})), false, None, None, None))
            .await
            .unwrap()
            .unwrap();
        assert!(started.elapsed() >= SETTLE_COMMIT_ACK_TIMEOUT);
        commit_fault.confirm(STALL_COMMIT_ACK).await;
        let stalled_status = store.status(&mut conn, stalled_id, &stalled_lease.owner).await.unwrap().unwrap();
        assert_eq!(stalled_status.state, "SUCCEEDED");
        assert_eq!(stalled_status.attempt, 1);
        assert_eq!(post(address, "/jobs/result", &contract, Some(1), json!({"id":stalled_id})).await["output"], json!({"count":3}));

        // A cancellation acknowledgement can also be lost after COMMIT. The
        // cancelled receipt must retain the earlier retry error and attempt.
        let mut cancelled_request = request.clone();
        cancelled_request["key"] = json!("cancel-ack-loss");
        let accepted = post(address, "/jobs/enqueue", &contract, Some(1), cancelled_request).await;
        let cancelled_id = accepted["run"]["id"].as_str().unwrap();
        let before_retry = store.claim(&mut conn, "test-dispatcher-cancel-first").await.unwrap().unwrap();
        assert_eq!(before_retry.run_id.to_string(), cancelled_id);
        assert!(store.retry(&mut conn, &before_retry, "WIRE.RETRY_LATER").await.unwrap());
        setup.exec_drop(format!("UPDATE `{META}`.aip_jobs SET next_run_at=UTC_TIMESTAMP(6) WHERE id=?"), (cancelled_id,)).await.unwrap();
        let cancel_lease = store.claim(&mut conn, "test-dispatcher-cancel-second").await.unwrap().unwrap();
        assert_eq!(cancel_lease.run_id.to_string(), cancelled_id);
        assert_eq!(cancel_lease.attempt, 2);
        assert_eq!(store.cancel(&mut conn, cancelled_id, &cancel_lease.owner).await.unwrap().unwrap().state, "CANCEL_REQUESTED");
        commit_fault.arm(DROP_COMMIT_ACK);
        runtime.settle(&cancel_lease, Err("WIRE.WORKER_FAILED"), false, None, None, None).await.unwrap();
        commit_fault.confirm(DROP_COMMIT_ACK).await;
        let cancelled_status = store.status(&mut conn, cancelled_id, &cancel_lease.owner).await.unwrap().unwrap();
        assert_eq!(cancelled_status.state, "CANCELLED");
        assert_eq!(cancelled_status.attempt, 2);
        assert_eq!(cancelled_status.error.as_deref(), Some("WIRE.RETRY_LATER"));
        assert!(cancelled_status.output.is_none());

        // A worker that no longer represents the admitted actor cannot publish a success,
        // even if it made no callbacks after the identity changed.
        let mut identity_request = request.clone();
        identity_request["key"] = json!("identity-settlement");
        let accepted = post(address, "/jobs/enqueue", &contract, Some(1), identity_request).await;
        let identity_id = accepted["run"]["id"].as_str().unwrap();
        let identity_lease = store.claim(&mut conn, "test-dispatcher-identity").await.unwrap().unwrap();
        assert_eq!(identity_lease.run_id.to_string(), identity_id);
        let wrong_actor = Some("00000000-0000-4000-8000-000000000001");
        assert_eq!(runtime.beat(&identity_lease, &grant(1), wrong_actor).await, Err("WIRE.UNAUTHENTICATED"));
        runtime.settle(&identity_lease, Ok(json!({"count":4})), false, None, None, wrong_actor).await.unwrap();
        let identity_status = store.status(&mut conn, identity_id, &identity_lease.owner).await.unwrap().unwrap();
        assert_eq!(identity_status.state, "FAILED");
        assert_eq!(identity_status.error.as_deref(), Some("WIRE.UNAUTHENTICATED"));
        assert!(identity_status.output.is_none());

        // A retryable worker failure must not schedule a new attempt if the
        // admitted identity no longer matches.
        let mut retry_request = request.clone();
        retry_request["key"] = json!("identity-retry-settlement");
        let accepted = post(address, "/jobs/enqueue", &contract, Some(1), retry_request).await;
        let retry_id = accepted["run"]["id"].as_str().unwrap();
        let retry_lease = store.claim(&mut conn, "test-dispatcher-retry-identity").await.unwrap().unwrap();
        assert_eq!(retry_lease.run_id.to_string(), retry_id);
        runtime.settle(&retry_lease, Err("WIRE.WORKER_FAILED"), true, None, None, wrong_actor).await.unwrap();
        let retry_status = store.status(&mut conn, retry_id, &retry_lease.owner).await.unwrap().unwrap();
        assert_eq!(retry_status.state, "FAILED");
        assert_eq!(retry_status.error.as_deref(), Some("WIRE.UNAUTHENTICATED"));

        let mut stop_request = request.clone();
        stop_request["key"] = json!("unconfirmed-stop");
        let accepted = post(address, "/jobs/enqueue", &contract, Some(1), stop_request).await;
        let stop_id = accepted["run"]["id"].as_str().unwrap();
        let stop_lease = store.claim(&mut conn, "test-dispatcher-unconfirmed-stop").await.unwrap().unwrap();
        assert_eq!(stop_lease.run_id.to_string(), stop_id);
        assert_eq!(store.cancel(&mut conn, stop_id, &stop_lease.owner).await.unwrap().unwrap().state, "CANCEL_REQUESTED");
        runtime.settle(&stop_lease, Err("WIRE.CANCELLATION_UNCONFIRMED"), false, None, None, None).await.unwrap();
        let stopped = store.status(&mut conn, stop_id, &stop_lease.owner).await.unwrap().unwrap();
        assert_eq!(stopped.state, "FAILED");
        assert_eq!(stopped.error.as_deref(), Some("WIRE.CANCELLATION_UNCONFIRMED"));

        let mut uncertain = request.clone();
        uncertain["key"] = json!("uncertain-settlement");
        let accepted = post(address, "/jobs/enqueue", &contract, Some(1), uncertain.clone()).await;
        let uncertain_id = accepted["run"]["id"].as_str().unwrap();
        let uncertain_lease = store.claim(&mut conn, "test-dispatcher-3").await.unwrap().unwrap();
        assert_eq!(uncertain_lease.run_id.to_string(), uncertain_id);
        setup
            .query_drop(format!(
                "INSERT INTO `{META}`.aip_effects(run_id,effect_key,request_digest,state) VALUES('{uncertain_id}','{}','{}','PENDING')",
                "e".repeat(64),
                "d".repeat(64)
            ))
            .await
            .unwrap();
        runtime.settle(&uncertain_lease, Err("WIRE.COMMIT_UNKNOWN"), false, None, None, None).await.unwrap();
        let uncertain_status = store.status(&mut conn, uncertain_id, &uncertain_lease.owner).await.unwrap().unwrap();
        assert_eq!(uncertain_status.state, "FAILED");
        assert_eq!(uncertain_status.error.as_deref(), Some("WIRE.COMMIT_UNKNOWN"));
        assert_eq!(uncertain_status.attempt, 1);
        let replay = post(address, "/jobs/enqueue", &contract, Some(1), uncertain.clone()).await;
        assert_eq!(replay["run"]["error"], "WIRE.COMMIT_UNKNOWN", "{replay}");
        setup
            .query_drop(format!("UPDATE `{META}`.aip_jobs SET state='SUCCEEDED',error=NULL,output='{{\"private\":true}}' WHERE id='{uncertain_id}'"))
            .await
            .unwrap();
        let replay = post(address, "/jobs/enqueue", &contract, Some(1), uncertain).await;
        assert_eq!(replay["run"]["id"], uncertain_id, "{replay}");
        assert_eq!(replay["run"]["state"], "FAILED", "{replay}");
        assert_eq!(replay["run"]["error"], "WIRE.EFFECT_UNKNOWN");
        assert!(replay["run"]["output"].is_null());
        assert_eq!(post(address, "/jobs/result", &contract, Some(1), json!({"id":uncertain_id})).await["code"], "WIRE.JOB_FAILED");
        // A queued retry (including an operator redrive) can retain an
        // unresolved journal. Cancelling it is not a confirmed cancellation.
        let mut queued_uncertain = request.clone();
        queued_uncertain["key"] = json!("queued-uncertain-cancel");
        queued_uncertain["delayMs"] = json!(60000);
        let accepted = post(address, "/jobs/enqueue", &contract, Some(1), queued_uncertain).await;
        let queued_id = accepted["run"]["id"].as_str().unwrap();
        setup
            .query_drop(format!(
                "INSERT INTO `{META}`.aip_effects(run_id,effect_key,request_digest,state) VALUES('{queued_id}','{}','{}','UNKNOWN')",
                "b".repeat(64),
                "d".repeat(64)
            ))
            .await
            .unwrap();
        let cancelled = post(address, "/jobs/cancel", &contract, Some(1), json!({"id":queued_id})).await;
        assert_eq!(cancelled["run"]["state"], "FAILED", "{cancelled}");
        assert_eq!(cancelled["run"]["error"], "WIRE.CANCELLATION_UNCONFIRMED");
        let persisted = store.status(&mut conn, queued_id, &uncertain_lease.owner).await.unwrap().unwrap();
        assert_eq!(persisted.state, "FAILED");
        assert_eq!(persisted.error.as_deref(), Some("WIRE.CANCELLATION_UNCONFIRMED"));
        let mut delayed = request;
        delayed["key"] = json!("cancel");
        delayed["delayMs"] = json!(60000);
        let accepted = post(address, "/jobs/enqueue", &contract, Some(1), delayed).await;
        let cancelled = post(address, "/jobs/cancel", &contract, Some(1), json!({"id":accepted["run"]["id"]})).await;
        assert_eq!(cancelled["run"]["state"], "CANCELLED", "{cancelled}");
        setup.query_drop(format!("UPDATE `{META}`.aip_principals SET enabled=0 WHERE actor_id=1")).await.unwrap();
        assert_eq!(post(address, "/jobs/result", &contract, Some(1), json!({"id":id})).await["code"], "WIRE.UNAUTHENTICATED");
        setup.query_drop(format!("UPDATE `{META}`.aip_principals SET enabled=1 WHERE actor_id=1")).await.unwrap();
        setup.query_drop(format!("ALTER TABLE `{SOURCE}`.video ADD COLUMN drift_probe INT")).await.unwrap();
        assert_eq!(post(address, "/jobs/status", &contract, Some(1), json!({"id":id})).await["code"], "WIRE.DEPLOYMENT_CHANGED");
        setup.query_drop(format!("ALTER TABLE `{META}`.aip_effects DROP PRIMARY KEY")).await.unwrap();
        assert!(runtime.check_storage().await.is_err(), "an unkeyed effect journal cannot serve jobs");
        setup.query_drop(format!("DROP TABLE `{META}`.aip_effects")).await.unwrap();
        assert!(runtime.check_storage().await.is_err(), "an old deployment must provision its effect journal first");
        server.shutdown().await.unwrap();
        drop(conn);
        setup.query_drop("DROP USER 'aip_t_jobs_rt'@'%'").await.unwrap();
        for schema in [META, SOURCE] {
            setup.query_drop(format!("DROP DATABASE `{schema}`")).await.unwrap();
        }
    }

    const TRIGGER_META: &str = "aip_t_job_trig";
    const TRIGGER_SOURCE: &str = "aip_t_job_trig_src";
    const TRIGGER_DEFINITION: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Video {
 fields { id: Id; owner: Member; views: Int(0..100) default database }
 rows read when true
 transition increment { from views < 100; allow owner = actor; to views = views + 1; notify owner "video.viewed" }
 expose apply increment { target id; bulk maxRows 1 }
 expose read { select id, views; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
}
operation job incrementJob {
 input { id: Video.Id }
 output { count: Int }
 allow actor != null
 access read.Video, Video.increment
 effect managed
 deadline 5s
 implementation "worker.jobView"
}
operation job hook {
 input { body: Text(1..4096) }
 output { count: Int }
 allow actor != null
 access read.Video
 effect managed
 deadline 5s
 implementation "worker.jobView"
}
operation job tick {
 input { note: Text(1..10) }
 output { count: Int }
 allow actor != null
 access read.Video
 effect managed
 deadline 5s
 implementation "worker.jobView"
}
operation job onView {
 input { event: Text(1..4096) }
 output { count: Int }
 allow actor != null
 access read.Video
 effect managed
 deadline 5s
 implementation "worker.jobView"
}
"#;

    /// Delegates the trigger path as well, so the adapter is exercised through the same trait the transport calls.
    struct Delegating(Arc<MysqlJobs>);
    impl RelationalJobs for Delegating {
        fn handle<'a>(&'a self, path: &'a str, body: &'a Value, grant: &'a DurablePrincipal) -> BackendFuture<'a, Value> {
            self.0.handle(path, body, grant)
        }
        fn supervise(self: Arc<Self>) -> BackendFuture<'static, ()> {
            Box::pin(std::future::pending())
        }
        fn submit_service<'a>(
            &'a self,
            principal: &'a spike_v6_transport::triggers::ServicePrincipal,
            operation: &'a str,
            input: &'a Value,
            key: &'a str,
        ) -> BackendFuture<'a, Result<aip_execution::Run>> {
            self.0.submit_service(principal, operation, input, key)
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "requires a run-owned MySQL 8.4 fixture; trigger submission, schedule slots and outbox relay, no worker subprocess"]
    async fn mysql_triggers_run_as_the_service_principal_and_converge_on_server_minted_keys() {
        use spike_v6_transport::triggers::{OutboxHandler, Schedule, ServicePrincipal, Signature, Triggers, Webhook};
        let (meta, source) = (TRIGGER_META, TRIGGER_SOURCE);
        let url = std::env::var("AIP_TEST_MYSQL_URL").unwrap();
        aip_test_support::validate_mysql_admin_url(&url).unwrap();
        let admin = MysqlDriver::connect(&url).await.unwrap();
        let mut setup = admin.pool().get_conn().await.unwrap();
        for schema in [meta, source] {
            setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
        }
        setup.query_drop(format!("CREATE DATABASE `{source}`")).await.unwrap();
        setup.query_drop(format!("CREATE TABLE `{source}`.member(id BIGINT PRIMARY KEY) ENGINE=InnoDB")).await.unwrap();
        setup.query_drop(format!("CREATE TABLE `{source}`.video(id BIGINT PRIMARY KEY,owner_id BIGINT NOT NULL,views BIGINT NOT NULL DEFAULT 0,FOREIGN KEY(owner_id) REFERENCES `{source}`.member(id)) ENGINE=InnoDB")).await.unwrap();
        setup.query_drop(format!("INSERT INTO `{source}`.member VALUES(1),(2)")).await.unwrap();
        setup.query_drop(format!("INSERT INTO `{source}`.video VALUES(10,1,0),(11,2,0)")).await.unwrap();
        let facts = spike_v1_fixture::load_str(TRIGGER_DEFINITION, spike_v1_fixture::Form::A).unwrap().execution;
        sqlgen::try_set_schema(meta).unwrap();
        let digest = spike_v1_fixture::digest(&facts);
        let fingerprint = admin.ensure_meta_schema_bootstrap(meta, source, &digest).await.unwrap();
        setup.query_drop(format!("CREATE VIEW `{meta}`.member AS SELECT * FROM `{source}`.member")).await.unwrap();
        setup.query_drop(format!("CREATE VIEW `{meta}`.video AS SELECT * FROM `{source}`.video")).await.unwrap();
        setup
            .query_drop(format!("INSERT INTO `{meta}`.aip_principals(issuer,subject,actor_id) VALUES('https://test.example','user-1',1),('https://test.example','svc',2)"))
            .await
            .unwrap();
        setup.query_drop("DROP USER IF EXISTS 'aip_t_trig_rt'@'%'").await.unwrap();
        setup.query_drop("CREATE USER 'aip_t_trig_rt'@'%' IDENTIFIED BY 'trig_test_only'").await.unwrap();
        for schema in [source, meta] {
            setup
                .query_drop(format!("GRANT SELECT,INSERT,UPDATE,DELETE,CREATE TEMPORARY TABLES ON `{schema}`.* TO 'aip_t_trig_rt'@'%'"))
                .await
                .unwrap();
        }
        let endpoint = url.split_once('@').unwrap().1.split('/').next().unwrap();
        let driver = MysqlDriver::from_url(&format!("mysql://aip_t_trig_rt:trig_test_only@{endpoint}/{source}")).unwrap();
        let fence = MysqlDeploymentFence::from_fingerprint(meta, source, &digest, &fingerprint).unwrap();
        let backend = Arc::new(MysqlBackend::new(driver.clone(), fence.clone()));
        let dir = Dir(std::env::temp_dir().join(format!("aip-jobs-trigger-unit-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(dir.0.join("worker.py"), "async def jobView(input, ctx):\n return {'count': 1}\n").unwrap();
        let workers = ReadExtensions { lang: spike_v6_transport::server::WorkerLang::Python, dir: dir.0.clone() };
        let service = ServicePrincipal { issuer: "https://test.example".into(), subject: "svc".into(), tenant: None };
        let mut triggers = Triggers::default();
        triggers.schedules.push(Schedule {
            name: "tick".into(),
            operation: "tick".into(),
            cron: spike_v6_transport::schedule::Cron::parse("* * * * *", "UTC").unwrap(),
            input: json!({"note":"x"}),
            principal: service.clone(),
            misfire_grace: Duration::from_secs(60),
        });
        triggers.outbox.push(OutboxHandler { topic: "video.viewed".into(), operation: "onView".into(), principal: service.clone() });
        triggers.webhooks.push(Webhook {
            name: "hook".into(),
            path: "/hooks/hook".into(),
            operation: "hook".into(),
            principal: service.clone(),
            secret: b"test-webhook-secret-0123456789".to_vec(),
            previous_secrets: vec![],
            signature: Signature::HmacSha256 { header: "x-signature".into(), prefix: String::new(), base64: false },
            max_body_bytes: 4096,
        });
        triggers.validate(&facts, IdWire::DecimalString, &["/jobs"]).unwrap();
        let infra = spike_v6_transport::infrastructure::Infrastructure { triggers: Arc::new(triggers), ..Default::default() };
        let runtime = Arc::new(
            MysqlJobs::new(
                driver.clone(),
                fence,
                meta.into(),
                digest,
                Arc::new(facts.clone()),
                IdWire::DecimalString,
                backend.clone(),
                workers,
                None,
                &infra,
            )
            .unwrap(),
        );
        runtime.check_storage().await.unwrap();
        let jobs: Arc<dyn RelationalJobs> = Arc::new(Delegating(runtime.clone()));
        let scalar = |sql: String| {
            let driver = driver.clone();
            async move { driver.pool().get_conn().await.unwrap().query_first::<i64, _>(sql).await.unwrap().unwrap() }
        };
        let table = |name: &str| format!("`{meta}`.`{name}`");

        // A webhook delivery key accepts one job per delivery, as the configured service principal.
        let first = jobs.submit_service(&service, "hook", &json!({"body":"payload"}), "webhook:hook:d1").await.unwrap();
        assert_eq!(first.state, "QUEUED");
        let again = jobs.submit_service(&service, "hook", &json!({"body":"payload"}), "webhook:hook:d1").await.unwrap();
        assert_eq!(again.id, first.id, "a redelivery converges on one run");
        assert_eq!(
            jobs.submit_service(&service, "hook", &json!({"body":"other"}), "webhook:hook:d1").await.unwrap_err(),
            "WIRE.IDEMPOTENCY_MISMATCH"
        );
        assert!(
            jobs.submit_service(&service, "hook", &json!({"body":""}), "webhook:hook:d2").await.is_err(),
            "the operation's input contract still applies"
        );
        assert_eq!(scalar(format!("SELECT COUNT(*) FROM {} WHERE idempotency_key LIKE 'webhook:%'", table("aip_jobs"))).await, 1);

        // A user may neither claim a server-minted key nor enqueue an operation a trigger feeds with verified input.
        let user = grant(1);
        let enqueue = |operation: &str, key: &str, input: Value| {
            let body = json!({"operation":operation,"input":input,"key":key,"delayMs":0});
            let runtime = runtime.clone();
            let user = user.clone();
            async move { runtime.handle("/jobs/enqueue", &body, &user).await }
        };
        assert_eq!(enqueue("hook", "forged", json!({"body":"x"})).await["code"], "WIRE.ACCESS_DENIED");
        assert_eq!(enqueue("tick", "forged", json!({"note":"x"})).await["code"], "WIRE.ACCESS_DENIED");
        assert_eq!(enqueue("onView", "forged", json!({"event":"{}"})).await["code"], "WIRE.ACCESS_DENIED");
        assert_eq!(enqueue("incrementJob", "webhook:hook:d3", json!({"id":"10"})).await["code"], "WIRE.BAD_VALUE");
        assert_eq!(enqueue("incrementJob", "outbox:1:1", json!({"id":"10"})).await["code"], "WIRE.BAD_VALUE");
        assert_eq!(enqueue("incrementJob", "schedule:tick:1", json!({"id":"10"})).await["code"], "WIRE.BAD_VALUE");
        assert_eq!(enqueue("incrementJob", "ordinary", json!({"id":"10"})).await["ok"], true);

        // An unbound or disabled service principal accepts nothing, and takes effect without a restart.
        let stranger = ServicePrincipal { issuer: "https://test.example".into(), subject: "nobody".into(), tenant: None };
        assert_eq!(jobs.submit_service(&stranger, "hook", &json!({"body":"x"}), "webhook:hook:d4").await.unwrap_err(), "WIRE.PRINCIPAL_UNAVAILABLE");
        setup.query_drop(format!("UPDATE {} SET enabled=0 WHERE subject='svc'", table("aip_principals"))).await.unwrap();
        assert_eq!(jobs.submit_service(&service, "hook", &json!({"body":"x"}), "webhook:hook:d4").await.unwrap_err(), "WIRE.PRINCIPAL_UNAVAILABLE");
        // A failed schedule submission must reach the supervisor observation,
        // not count as a successfully completed sweep.
        assert_eq!(runtime.fire_schedules(0).await, Err("WIRE.PRINCIPAL_UNAVAILABLE"));
        assert_eq!(scalar(format!("SELECT COUNT(*) FROM {} WHERE idempotency_key LIKE 'schedule:%'", table("aip_jobs"))).await, 0);
        setup.query_drop(format!("UPDATE {} SET enabled=1 WHERE subject='svc'", table("aip_principals"))).await.unwrap();
        assert!(jobs.submit_service(&service, "hook", &json!({"body":"x"}), "webhook:hook:d4").await.is_ok());

        // One run per schedule slot, however often the slot is evaluated. Retry when a minute boundary falls inside the check.
        let schedule = &infra.triggers.schedules[0];
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let slot = schedule.due_slot();
                runtime.fire_schedules(0).await.unwrap();
                runtime.fire_schedules(0).await.unwrap();
                if let Some(slot) = slot.filter(|slot| Some(*slot) == schedule.due_slot()) {
                    let key = spike_v6_transport::triggers::schedule_key("tick", slot);
                    assert_eq!(scalar(format!("SELECT COUNT(*) FROM {} WHERE idempotency_key='{key}'", table("aip_jobs"))).await, 1);
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("schedule dedupe check did not converge");

        // Outbox rows become one job each and one receipt each, even with two relays racing. Other topics stay untouched.
        for topic in ["video.viewed", "video.viewed", "video.viewed", "other.topic"] {
            setup
                .query_drop(format!("INSERT INTO {}(topic,recipient_id,source,source_id) VALUES('{topic}','1','Video','10')", table("aip_outbox")))
                .await
                .unwrap();
        }
        let (a, b) = tokio::join!(runtime.relay_outbox(0), runtime.relay_outbox(0));
        a.unwrap();
        b.unwrap();
        assert_eq!(scalar(format!("SELECT COUNT(*) FROM {} WHERE idempotency_key LIKE 'outbox:%'", table("aip_jobs"))).await, 3);
        assert_eq!(scalar(format!("SELECT COUNT(*) FROM {}", table("aip_outbox_dispatch"))).await, 3);
        assert_eq!(
            scalar(format!(
                "SELECT COUNT(*) FROM {} d JOIN {} j ON j.id=d.job_id WHERE j.operation='onView' AND j.owner=(SELECT owner FROM {} WHERE operation='hook' LIMIT 1)",
                table("aip_outbox_dispatch"),
                table("aip_jobs"),
                table("aip_jobs")
            ))
            .await,
            3,
            "each receipt names the job it created, owned by the service principal"
        );
        runtime.relay_outbox(0).await.unwrap();
        assert_eq!(
            scalar(format!("SELECT COUNT(*) FROM {} WHERE idempotency_key LIKE 'outbox:%'", table("aip_jobs"))).await,
            3,
            "a relayed row is not relayed again"
        );
        let input: String = setup
            .query_first(format!("SELECT CAST(input AS CHAR) FROM {} WHERE operation='onView' LIMIT 1", table("aip_jobs")))
            .await
            .unwrap()
            .unwrap();
        let event: Value = serde_json::from_str(serde_json::from_str::<Value>(&input).unwrap()["event"].as_str().unwrap()).unwrap();
        assert_eq!(
            (event["topic"].as_str(), event["source"].as_str(), event["recipientId"].as_str()),
            (Some("video.viewed"), Some("Video"), Some("1"))
        );

        // A rejected row keeps its receipt out: nothing is marked dispatched without its job.
        setup.query_drop(format!("UPDATE {} SET enabled=0 WHERE subject='svc'", table("aip_principals"))).await.unwrap();
        setup
            .query_drop(format!("INSERT INTO {}(topic,recipient_id,source,source_id) VALUES('video.viewed','1','Video','11')", table("aip_outbox")))
            .await
            .unwrap();
        // A failed route must surface to the supervisor as well as retaining its row.
        assert_eq!(runtime.relay_outbox(0).await, Err("WIRE.PRINCIPAL_UNAVAILABLE"));
        assert_eq!(scalar(format!("SELECT COUNT(*) FROM {}", table("aip_outbox_dispatch"))).await, 3);
        assert_eq!(scalar(format!("SELECT COUNT(*) FROM {} WHERE idempotency_key LIKE 'outbox:%'", table("aip_jobs"))).await, 3);
        setup.query_drop(format!("UPDATE {} SET enabled=1 WHERE subject='svc'", table("aip_principals"))).await.unwrap();
        runtime.relay_outbox(0).await.unwrap();
        assert_eq!(
            scalar(format!("SELECT COUNT(*) FROM {}", table("aip_outbox_dispatch"))).await,
            4,
            "the row is delivered once the principal is back"
        );

        setup.query_drop("DROP USER 'aip_t_trig_rt'@'%'").await.unwrap();
        for schema in [meta, source] {
            setup.query_drop(format!("DROP DATABASE `{schema}`")).await.unwrap();
        }
    }

    const HTTP_META: &str = "aip_t_job_extcall";
    const HTTP_SOURCE: &str = "aip_t_job_extcall_src";
    const HTTP_DEFINITION: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Video {
 fields { id: Id; owner: Member; views: Int(0..100) default database }
 rows read when true
 transition increment { from views < 100; allow owner = actor; to views = views + 1 }
 expose apply increment { target id; bulk maxRows 1 }
 expose read { select id, views; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
}
operation job notifyJob {
 input { id: Video.Id }
 output { count: Int }
 allow actor != null
 access http.mail, http.dead, http.videos
 effect managed
 deadline 15s
 implementation "worker.jobView"
}
"#;

    /// A loopback HTTP peer that counts requests and either answers or hangs up after reading the request.
    async fn peer(
        answer: Arc<std::sync::atomic::AtomicBool>,
        requests: Arc<AtomicUsize>,
        arrived: Arc<tokio::sync::Notify>,
        resume: Arc<tokio::sync::Notify>,
    ) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { return };
                let (answer, requests) = (answer.clone(), requests.clone());
                let (arrived, resume) = (arrived.clone(), resume.clone());
                tokio::spawn(async move {
                    let mut received = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        let Ok(read) = socket.read(&mut chunk).await else { return };
                        if read == 0 {
                            return;
                        }
                        received.extend_from_slice(&chunk[..read]);
                        let text = String::from_utf8_lossy(&received).to_string();
                        if let Some((head, body)) = text.split_once("\r\n\r\n") {
                            let length = head
                                .lines()
                                .find_map(|line| {
                                    line.to_ascii_lowercase().strip_prefix("content-length:").map(|value| value.trim().parse::<usize>().unwrap_or(0))
                                })
                                .unwrap_or(0);
                            if body.len() >= length {
                                break;
                            }
                        }
                    }
                    requests.fetch_add(1, Ordering::SeqCst);
                    if String::from_utf8_lossy(&received).contains("pause-for-revocation") {
                        arrived.notify_one();
                        if tokio::time::timeout(Duration::from_secs(5), resume.notified()).await.is_err() {
                            return;
                        }
                    }
                    if answer.load(Ordering::SeqCst) {
                        let body = r#"{"queued":true}"#;
                        let _ = socket
                            .write_all(
                                format!(
                                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                                    body.len()
                                )
                                .as_bytes(),
                            )
                            .await;
                    }
                    // Without an answer the connection just closes: the request left, the outcome is unknown.
                });
            }
        });
        port
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "requires a run-owned MySQL 8.4 fixture; external HTTP effects through the job host, no worker subprocess"]
    async fn mysql_http_effects_are_journaled_and_an_unknown_outcome_is_never_repeated() {
        let (meta, source) = (HTTP_META, HTTP_SOURCE);
        let url = std::env::var("AIP_TEST_MYSQL_URL").unwrap();
        aip_test_support::validate_mysql_admin_url(&url).unwrap();
        let admin = MysqlDriver::connect(&url).await.unwrap();
        let mut setup = admin.pool().get_conn().await.unwrap();
        for schema in [meta, source] {
            setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
        }
        setup.query_drop(format!("CREATE DATABASE `{source}`")).await.unwrap();
        setup.query_drop(format!("CREATE TABLE `{source}`.member(id BIGINT PRIMARY KEY) ENGINE=InnoDB")).await.unwrap();
        setup.query_drop(format!("CREATE TABLE `{source}`.video(id BIGINT PRIMARY KEY,owner_id BIGINT NOT NULL,views BIGINT NOT NULL DEFAULT 0,FOREIGN KEY(owner_id) REFERENCES `{source}`.member(id)) ENGINE=InnoDB")).await.unwrap();
        setup.query_drop(format!("INSERT INTO `{source}`.member VALUES(1)")).await.unwrap();
        setup.query_drop(format!("INSERT INTO `{source}`.video VALUES(10,1,0)")).await.unwrap();
        let facts = spike_v1_fixture::load_str(HTTP_DEFINITION, spike_v1_fixture::Form::A).unwrap().execution;
        sqlgen::try_set_schema(meta).unwrap();
        let digest = spike_v1_fixture::digest(&facts);
        let fingerprint = admin.ensure_meta_schema_bootstrap(meta, source, &digest).await.unwrap();
        setup.query_drop(format!("CREATE VIEW `{meta}`.member AS SELECT * FROM `{source}`.member")).await.unwrap();
        setup.query_drop(format!("CREATE VIEW `{meta}`.video AS SELECT * FROM `{source}`.video")).await.unwrap();
        setup
            .query_drop(format!("INSERT INTO `{meta}`.aip_principals(issuer,subject,actor_id) VALUES('https://test.example','user-1',1)"))
            .await
            .unwrap();
        setup.query_drop("DROP USER IF EXISTS 'aip_t_ext_rt'@'%'").await.unwrap();
        setup.query_drop("CREATE USER 'aip_t_ext_rt'@'%' IDENTIFIED BY 'ext_test_only'").await.unwrap();
        for schema in [source, meta] {
            setup
                .query_drop(format!("GRANT SELECT,INSERT,UPDATE,DELETE,CREATE TEMPORARY TABLES ON `{schema}`.* TO 'aip_t_ext_rt'@'%'"))
                .await
                .unwrap();
        }
        let endpoint = url.split_once('@').unwrap().1.split('/').next().unwrap();
        let driver = MysqlDriver::from_url(&format!("mysql://aip_t_ext_rt:ext_test_only@{endpoint}/{source}")).unwrap();
        let fence = MysqlDeploymentFence::from_fingerprint(meta, source, &digest, &fingerprint).unwrap();
        let backend = Arc::new(MysqlBackend::new(driver.clone(), fence.clone()));
        let dir = Dir(std::env::temp_dir().join(format!("aip-jobs-extcall-unit-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(dir.0.join("worker.py"), "async def jobView(input, ctx):\n return {'count': 1}\n").unwrap();
        let workers = ReadExtensions { lang: spike_v6_transport::server::WorkerLang::Python, dir: dir.0.clone() };

        let (answer, requests) = (Arc::new(std::sync::atomic::AtomicBool::new(true)), Arc::new(AtomicUsize::new(0)));
        let arrived = Arc::new(tokio::sync::Notify::new());
        let resume = Arc::new(tokio::sync::Notify::new());
        let port = peer(answer.clone(), requests.clone(), arrived.clone(), resume.clone()).await;
        let integration = |name: &str, port: u16| {
            serde_json::from_value::<crate::IntegrationConfig>(json!({"name":name,"url":format!("http://127.0.0.1:{port}/send"),"method":"POST",
                "timeout_ms":5000,"max_request_bytes":1024,"max_response_bytes":1024,"allow_loopback":true}))
            .unwrap()
        };
        let videos: crate::IntegrationConfig = serde_json::from_value(json!({"name":"videos","url":format!("http://127.0.0.1:{port}/v3/videos"),
            "method":"GET","timeout_ms":2000,"max_request_bytes":1024,"max_response_bytes":1024,"allow_loopback":true,"query_params":["part"]}))
        .unwrap();
        let configs = [integration("mail", port), integration("dead", 1), videos];
        let broker = crate::build_broker_with_webhooks(&configs, &[], &[]).await.unwrap();
        let infra = spike_v6_transport::infrastructure::Infrastructure::default();
        // A declared integration that is not configured is refused before the server starts.
        assert!(
            MysqlJobs::new(
                driver.clone(),
                fence.clone(),
                meta.into(),
                digest.clone(),
                Arc::new(facts.clone()),
                IdWire::DecimalString,
                backend.clone(),
                workers.clone(),
                None,
                &infra
            )
            .is_err()
        );
        let runtime = Arc::new(
            MysqlJobs::new(
                driver.clone(),
                fence,
                meta.into(),
                digest,
                Arc::new(facts.clone()),
                IdWire::DecimalString,
                backend,
                workers,
                broker,
                &infra,
            )
            .unwrap(),
        );
        runtime.check_storage().await.unwrap();

        let accepted =
            runtime.handle("/jobs/enqueue", &json!({"operation":"notifyJob","input":{"id":"10"},"key":"mail job","delayMs":0}), &grant(1)).await;
        assert_eq!(accepted["ok"], true, "{accepted}");
        let store = runtime.store().unwrap();
        let mut conn = driver.pool().get_conn().await.unwrap();
        let lease = store.claim(&mut conn, "test-dispatcher").await.unwrap().unwrap();
        let mut host = JobHost {
            runtime: runtime.clone(),
            lease: lease.clone(),
            grant: grant(1),
            public_id: None,
            prefix: String::new(),
            depth: 0,
            budget: Arc::new(AtomicUsize::new(0)),
            nested_authorizations: Vec::new(),
            provider_retry: None,
            capabilities: vec!["http.mail".into(), "http.dead".into(), "http.videos".into()],
        };
        let effects = |state: &str| format!("SELECT COUNT(*) FROM `{meta}`.`aip_effects` WHERE state='{state}'");
        let count = |sql: String| {
            let driver = driver.clone();
            async move { driver.pool().get_conn().await.unwrap().query_first::<i64, _>(sql).await.unwrap().unwrap() }
        };

        // A valid grant for another actor must not authorize this claimed run,
        // even before the database authorization or provider dispatch.
        let wrong_actor = DurablePrincipal { actor_id: lease.actor + 1, ..host.grant.clone() };
        let wrong_owner = DurablePrincipal { subject: "different-subject".into(), ..host.grant.clone() };
        for wrong in [wrong_actor, wrong_owner] {
            assert_eq!(runtime.admission(&lease, &wrong).await.err(), Some("WIRE.UNAUTHENTICATED"));
            assert_eq!(runtime.beat(&lease, &wrong, None).await, Err("WIRE.UNAUTHENTICATED"));
        }
        assert_eq!(requests.load(Ordering::SeqCst), 0);

        // A completed call is journaled with its answer and replayed, never sent twice.
        let call = json!({"key":"welcome","input":{"to":"member@example.test"}});
        let first = host.dispatch("http", "mail", &call).await.unwrap();
        assert_eq!((first["status"].clone(), first["body"].clone()), (json!(200), json!({"queued":true})), "{first}");
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        assert_eq!(host.dispatch("http", "mail", &call).await.unwrap(), first, "the same effect replays its recorded answer");
        assert_eq!(requests.load(Ordering::SeqCst), 1, "a replay must not leave the process again");
        assert_eq!(
            host.dispatch("http", "mail", &json!({"key":"welcome","input":{"to":"someone-else@example.test"}})).await.unwrap_err(),
            "WIRE.IDEMPOTENCY_MISMATCH"
        );
        assert_eq!(count(effects("SUCCEEDED")).await, 1);

        // Declared capabilities only, and a key is required.
        assert_eq!(host.dispatch("http", "billing", &call).await.unwrap_err(), "WIRE.ACCESS_NOT_DECLARED");
        assert_eq!(host.dispatch("http", "mail", &json!({"input":{}})).await.unwrap_err(), "WIRE.BAD_REQUEST");
        let invalid = json!({"key":"envelope","input":{},"extra":true});
        assert_eq!(host.dispatch("http", "mail", &invalid).await.unwrap_err(), "WIRE.BAD_VALUE");
        assert_eq!(host.dispatch("http", "mail", &json!({"key":"envelope"})).await.unwrap_err(), "WIRE.BAD_VALUE");
        assert_eq!(count(effects("SUCCEEDED")).await, 1);
        assert_eq!(count(effects("PENDING")).await, 0, "invalid envelopes must not claim a key");
        assert_eq!(requests.load(Ordering::SeqCst), 1);

        // A known not-sent failure retains the digest and allows only an identical retry.
        assert_eq!(host.dispatch("http", "dead", &call).await.unwrap_err(), "WIRE.DELIVERY_FAILED");
        assert_eq!(
            count(format!("SELECT COUNT(*) FROM `{meta}`.`aip_effects` WHERE state='PENDING'")).await,
            0,
            "a certain not-sent leaves no unresolved intent"
        );
        assert_eq!(count(effects("FAILED")).await, 1);
        assert_eq!(
            host.dispatch("http", "dead", &json!({"key":"welcome","input":{"to":"changed@example.test"}})).await.unwrap_err(),
            "WIRE.IDEMPOTENCY_MISMATCH"
        );

        // The request left and the answer was lost: the outcome is unknown, recorded as such, and never sent a second time.
        answer.store(false, Ordering::SeqCst);
        let lost = json!({"key":"receipt","input":{"to":"member@example.test"}});
        assert_eq!(host.dispatch("http", "mail", &lost).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
        assert_eq!(requests.load(Ordering::SeqCst), 2);
        assert_eq!(count(effects("UNKNOWN")).await, 1);
        answer.store(true, Ordering::SeqCst);
        assert_eq!(host.dispatch("http", "mail", &lost).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN", "an unknown effect is never repeated");
        assert_eq!(requests.load(Ordering::SeqCst), 2, "the unknown effect must not be sent again");

        // A query endpoint only reads: a lost answer is retryable under the same digest.
        let before = requests.load(Ordering::SeqCst);
        answer.store(false, Ordering::SeqCst);
        let ask = json!({"key":"page-1","input":{"part":"snippet"}});
        assert_eq!(host.dispatch("http", "videos", &ask).await.unwrap_err(), "WIRE.DELIVERY_FAILED");
        assert_eq!(requests.load(Ordering::SeqCst), before + 1);
        assert_eq!(count(effects("UNKNOWN")).await, 1, "only the earlier mail call is unknown");
        answer.store(true, Ordering::SeqCst);
        assert_eq!(
            host.dispatch("http", "videos", &json!({"key":"page-1","input":{"part":"changed"}})).await.unwrap_err(),
            "WIRE.IDEMPOTENCY_MISMATCH"
        );
        let page = host.dispatch("http", "videos", &ask).await.unwrap();
        assert_eq!(page["status"], 200);
        assert_eq!(host.dispatch("http", "videos", &ask).await.unwrap(), page, "a finished query is replayed");
        assert_eq!(requests.load(Ordering::SeqCst), before + 2);
        // A contradictory receipt is not permission to repeat even a query.
        let page_path = format!("http.videos:{}", spike_v1_fixture::digest(&json!("page-1")));
        let page_effect = spike_v1_fixture::digest(&json!(page_path));
        for state in ["PENDING", "UNKNOWN"] {
            for malformed in ["null", "{}", r#"{"code":"WIRE.ADAPTER_UNAVAILABLE","retryableNativeUnknown":true}"#] {
                setup
                    .exec_drop(
                        format!("UPDATE `{meta}`.aip_effects SET state=?,result=CAST(? AS JSON) WHERE run_id=? AND effect_key=?"),
                        (state, malformed, lease.run_id.to_string(), &page_effect),
                    )
                    .await
                    .unwrap();
                assert_eq!(host.dispatch("http", "videos", &ask).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
                assert_eq!(requests.load(Ordering::SeqCst), before + 2);
            }
        }
        setup
            .exec_drop(
                format!("UPDATE `{meta}`.aip_effects SET state='SUCCEEDED',result=CAST(? AS JSON) WHERE run_id=? AND effect_key=?"),
                (page.to_string(), lease.run_id.to_string(), &page_effect),
            )
            .await
            .unwrap();
        assert_eq!(host.dispatch("http", "videos", &ask).await.unwrap(), page);
        assert_eq!(requests.load(Ordering::SeqCst), before + 2);
        assert_eq!(host.dispatch("http", "videos", &json!({"key":"page-2","input":{"regionCode":"KR"}})).await.unwrap_err(), "WIRE.BAD_VALUE");
        assert_eq!(requests.load(Ordering::SeqCst), before + 2, "a parameter the endpoint does not allow never leaves");

        // Revoke the durable principal after the external request arrives but before its response.
        // No sleeps: the peer holds its response until the committed revocation is visible.
        let paused = json!({"key":"revoked","input":{"to":"pause-for-revocation"}});
        let (response, ()) = tokio::join!(host.dispatch("http", "mail", &paused), async {
            tokio::time::timeout(Duration::from_secs(2), arrived.notified()).await.expect("HTTP request did not arrive");
            tokio::time::timeout(
                Duration::from_secs(2),
                setup.query_drop(format!("UPDATE `{meta}`.aip_principals SET enabled=0 WHERE issuer='https://test.example' AND subject='user-1'")),
            )
            .await
            .expect("external HTTP must not hold the principal row lock")
            .unwrap();
            resume.notify_one();
        });
        assert_eq!(response.unwrap_err(), "WIRE.UNAUTHENTICATED");
        assert_eq!(count(effects("PENDING")).await, 1, "a revoked caller cannot settle the external effect");
        assert_eq!(count(effects("SUCCEEDED")).await, 2);
        setup
            .query_drop(format!("UPDATE `{meta}`.aip_principals SET enabled=1 WHERE issuer='https://test.example' AND subject='user-1'"))
            .await
            .unwrap();
        assert_eq!(host.dispatch("http", "mail", &paused).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
        assert_eq!(requests.load(Ordering::SeqCst), before + 3, "the unresolved mutation must not be sent again");

        // Fault injection: a query left the process but its reply is lost after
        // the persisted identity was corrupted. A safe-failure receipt must
        // not overwrite a journal row that no longer identifies this request.
        answer.store(false, Ordering::SeqCst);
        let tampered = json!({"key":"query-digest","input":{"part":"pause-for-revocation"}});
        let path = format!("http.videos:{}", spike_v1_fixture::digest(&json!("query-digest")));
        let effect = spike_v1_fixture::digest(&json!(path));
        let wrong_digest = "0".repeat(64);
        let (response, ()) = tokio::join!(host.dispatch("http", "videos", &tampered), async {
            tokio::time::timeout(Duration::from_secs(2), arrived.notified()).await.expect("query did not arrive");
            setup
                .exec_drop(
                    format!("UPDATE `{meta}`.aip_effects SET request_digest=? WHERE run_id=? AND effect_key=?"),
                    (&wrong_digest, lease.run_id.to_string(), &effect),
                )
                .await
                .unwrap();
            resume.notify_one();
        });
        assert_eq!(response.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
        let receipt: Option<(String, String, Option<String>)> = setup
            .exec_first(
                format!("SELECT state,request_digest,CAST(result AS CHAR) FROM `{meta}`.aip_effects WHERE run_id=? AND effect_key=?"),
                (lease.run_id.to_string(), &effect),
            )
            .await
            .unwrap();
        assert_eq!(receipt, Some(("PENDING".into(), wrong_digest, None)));
        assert_eq!(host.dispatch("http", "videos", &tampered).await.unwrap_err(), "WIRE.IDEMPOTENCY_MISMATCH");
        assert_eq!(requests.load(Ordering::SeqCst), before + 4);
        answer.store(true, Ordering::SeqCst);

        // Exercise the same predicate used by settlement and retry decisions,
        // distinguishing SQL NULL, JSON null, malformed failures and expired rows.
        let receipt_query = format!(
            "SELECT {} FROM (SELECT ? AS state,CAST(? AS JSON) AS result) e CROSS JOIN (SELECT IF(?,UTC_TIMESTAMP(6)-INTERVAL 1 DAY,NULL) AS result_expires_at) j",
            spike_v6_transport::relational_jobs::MYSQL_UNSETTLED_EFFECT
        );
        for expired in [false, true] {
            let actual: Option<i64> = setup.exec_first(&receipt_query, (None::<&str>, Some("{}"), expired)).await.unwrap();
            assert_eq!(actual, Some(1));
        }
        for (state, result, expired, expected) in [
            ("PENDING", None, false, true),
            ("UNKNOWN", None, true, true),
            ("INVALID", Some("{}"), false, true),
            ("INVALID", None, true, true),
            ("succeeded", Some("{}"), false, true),
            ("FAILED ", Some(r#"{"code":"WIRE.BAD_VALUE"}"#), false, true),
            ("SUCCEEDED", None, false, true),
            ("SUCCEEDED", Some("null"), false, false),
            ("SUCCEEDED", Some("{}"), false, false),
            ("FAILED", None, false, true),
            ("FAILED", Some("{}"), false, true),
            ("FAILED", Some(r#"{"code":null}"#), false, true),
            ("FAILED", Some(r#"{"code":false}"#), false, true),
            ("FAILED", Some(r#"{"code":""}"#), false, true),
            ("FAILED", Some(r#"{"code":"WIRE.BAD_VALUE"}"#), false, false),
            ("FAILED", Some(r#"{"code":"WIRE.EFFECT_UNKNOWN"}"#), false, true),
            ("FAILED", Some(r#"{"code":"WIRE.COMMIT_UNKNOWN"}"#), false, true),
            ("FAILED", Some(r#"{"code":"WIRE.CANCELLATION_UNCONFIRMED"}"#), false, true),
            ("FAILED", Some(r#"{"code":"WIRE.EFFECT_UNKNOWN","retryableHttp":true}"#), false, true),
            ("FAILED", Some(r#"{"code":"wire.effect_unknown"}"#), false, false),
            ("FAILED", Some(r#"{"code":"WIRE.EFFECT_UNKNOWN"}"#), true, false),
            ("SUCCEEDED", None, true, false),
            ("FAILED", None, true, false),
        ] {
            let actual: Option<i64> = setup.exec_first(&receipt_query, (state, result, expired)).await.unwrap();
            assert_eq!(actual, Some(i64::from(expected)), "{state} {result:?} expired={expired}");
            if !expired {
                assert_eq!(expected, decode_effect_receipt(state, result).is_err());
            }
        }

        // Corrupt a previously acknowledged receipt in the disposable fixture.
        // A missing output or malformed failure cannot authorize another send.
        let welcome_path = format!("http.mail:{}", spike_v1_fixture::digest(&json!("welcome")));
        let welcome_effect = spike_v1_fixture::digest(&json!(welcome_path));
        setup
            .exec_drop(
                format!("UPDATE `{meta}`.aip_effects SET result=NULL WHERE run_id=? AND effect_key=?"),
                (lease.run_id.to_string(), &welcome_effect),
            )
            .await
            .unwrap();
        assert_eq!(host.dispatch("http", "mail", &call).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
        setup
            .exec_drop(
                format!("UPDATE `{meta}`.aip_effects SET state='FAILED',result=CAST(? AS JSON) WHERE run_id=? AND effect_key=?"),
                ("{}", lease.run_id.to_string(), &welcome_effect),
            )
            .await
            .unwrap();
        assert_eq!(host.dispatch("http", "mail", &call).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
        for code in ["WIRE.EFFECT_UNKNOWN", "WIRE.COMMIT_UNKNOWN", "WIRE.CANCELLATION_UNCONFIRMED"] {
            let receipt = json!({"code":code,"retryableHttp":true}).to_string();
            setup
                .exec_drop(
                    format!("UPDATE `{meta}`.aip_effects SET state='FAILED',result=CAST(? AS JSON) WHERE run_id=? AND effect_key=?"),
                    (&receipt, lease.run_id.to_string(), &welcome_effect),
                )
                .await
                .unwrap();
            assert_eq!(host.dispatch("http", "mail", &call).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
        }
        assert_eq!(requests.load(Ordering::SeqCst), before + 4, "corrupted receipts never authorize another provider call");

        // The lease is checked when the answer is recorded: a recovered attempt cannot be written by the old one.
        setup.query_drop(format!("UPDATE `{meta}`.aip_jobs SET lease_epoch = lease_epoch + 1")).await.unwrap();
        assert_eq!(host.dispatch("http", "mail", &json!({"key":"after","input":{}})).await.unwrap_err(), "WIRE.LEASE_LOST");
        assert_eq!(requests.load(Ordering::SeqCst), before + 4, "a lost lease is detected before anything is sent");

        drop(conn);
        setup.query_drop("DROP USER 'aip_t_ext_rt'@'%'").await.unwrap();
        for schema in [meta, source] {
            setup.query_drop(format!("DROP DATABASE `{schema}`")).await.unwrap();
        }
    }

    /// HTTP-11: an outbound rate limit on a MySQL job effect. The throttled call is never sent, is journaled as a certain
    /// refusal that the same key can repeat, and the limit is shared by a second instance (its own broker, driver and pool).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "requires a run-owned MySQL 8.4 fixture; external HTTP effects through the job host, no worker subprocess"]
    async fn mysql_throttled_http_effects_are_not_sent_and_stay_repeatable_across_two_instances() {
        let (meta, source) = ("aip_t_job_egress", "aip_t_job_egress_src");
        let url = std::env::var("AIP_TEST_MYSQL_URL").unwrap();
        aip_test_support::validate_mysql_admin_url(&url).unwrap();
        let admin = MysqlDriver::connect(&url).await.unwrap();
        let mut setup = admin.pool().get_conn().await.unwrap();
        for schema in [meta, source] {
            setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
        }
        setup.query_drop(format!("CREATE DATABASE `{source}`")).await.unwrap();
        setup.query_drop(format!("CREATE TABLE `{source}`.member(id BIGINT PRIMARY KEY) ENGINE=InnoDB")).await.unwrap();
        setup.query_drop(format!("CREATE TABLE `{source}`.video(id BIGINT PRIMARY KEY,owner_id BIGINT NOT NULL,views BIGINT NOT NULL DEFAULT 0,FOREIGN KEY(owner_id) REFERENCES `{source}`.member(id)) ENGINE=InnoDB")).await.unwrap();
        setup.query_drop(format!("INSERT INTO `{source}`.member VALUES(1)")).await.unwrap();
        setup.query_drop(format!("INSERT INTO `{source}`.video VALUES(10,1,0)")).await.unwrap();
        let facts = spike_v1_fixture::load_str(HTTP_DEFINITION, spike_v1_fixture::Form::A).unwrap().execution;
        sqlgen::try_set_schema(meta).unwrap();
        let digest = spike_v1_fixture::digest(&facts);
        let fingerprint = admin.ensure_meta_schema_bootstrap(meta, source, &digest).await.unwrap();
        setup.query_drop(format!("CREATE VIEW `{meta}`.member AS SELECT * FROM `{source}`.member")).await.unwrap();
        setup.query_drop(format!("CREATE VIEW `{meta}`.video AS SELECT * FROM `{source}`.video")).await.unwrap();
        setup
            .query_drop(format!("INSERT INTO `{meta}`.aip_principals(issuer,subject,actor_id) VALUES('https://test.example','user-1',1)"))
            .await
            .unwrap();
        setup.query_drop("DROP USER IF EXISTS 'aip_t_egress_rt'@'%'").await.unwrap();
        setup.query_drop("CREATE USER 'aip_t_egress_rt'@'%' IDENTIFIED BY 'egress_test_only'").await.unwrap();
        for schema in [source, meta] {
            setup
                .query_drop(format!("GRANT SELECT,INSERT,UPDATE,DELETE,CREATE TEMPORARY TABLES ON `{schema}`.* TO 'aip_t_egress_rt'@'%'"))
                .await
                .unwrap();
        }
        let endpoint = url.split_once('@').unwrap().1.split('/').next().unwrap();
        let driver_url = format!("mysql://aip_t_egress_rt:egress_test_only@{endpoint}/{source}");
        let dir = Dir(std::env::temp_dir().join(format!("aip-jobs-egress-unit-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(dir.0.join("worker.py"), "async def jobView(input, ctx):\n return {'count': 1}\n").unwrap();
        let workers = ReadExtensions { lang: spike_v6_transport::server::WorkerLang::Python, dir: dir.0.clone() };
        let (answer, requests) = (Arc::new(std::sync::atomic::AtomicBool::new(true)), Arc::new(AtomicUsize::new(0)));
        let port = peer(answer, requests.clone(), Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new())).await;
        let configs = [
            serde_json::from_value::<crate::IntegrationConfig>(json!({"name":"mail","url":format!("http://127.0.0.1:{port}/send"),"method":"POST",
                "timeout_ms":5000,"max_request_bytes":1024,"max_response_bytes":1024,"allow_loopback":true,
                "rate_limit":{"limit":2,"window_ms":60000}}))
            .unwrap(),
            serde_json::from_value::<crate::IntegrationConfig>(json!({"name":"dead","url":"http://127.0.0.1:1/send","method":"POST",
                "timeout_ms":5000,"max_request_bytes":1024,"max_response_bytes":1024,"allow_loopback":true}))
            .unwrap(),
            serde_json::from_value::<crate::IntegrationConfig>(json!({"name":"videos","url":format!("http://127.0.0.1:{port}/v3/videos"),
                "method":"GET","timeout_ms":2000,"max_request_bytes":1024,"max_response_bytes":1024,"allow_loopback":true,"query_params":["part"]}))
            .unwrap(),
        ];
        let infra = spike_v6_transport::infrastructure::Infrastructure::default();
        // Two instances: each has its own driver, connection pool, broker and limiter, and one shared database.
        let mut instances = Vec::new();
        for _ in 0..2 {
            let driver = MysqlDriver::from_url(&driver_url).unwrap();
            let fence = MysqlDeploymentFence::from_fingerprint(meta, source, &digest, &fingerprint).unwrap();
            let backend = Arc::new(MysqlBackend::new(driver.clone(), fence.clone()));
            let broker = crate::build_broker_with_webhooks(&configs, &[], &[]).await.unwrap();
            // No limiter yet: a declared limit that nothing can enforce refuses the call instead of sending unlimited.
            assert!(broker.as_ref().unwrap().has_egress_limits());
            crate::mysql_service::install_egress_limiter(broker.as_deref(), &driver, meta).await.unwrap();
            let runtime = Arc::new(
                MysqlJobs::new(
                    driver.clone(),
                    fence,
                    meta.into(),
                    digest.clone(),
                    Arc::new(facts.clone()),
                    IdWire::DecimalString,
                    backend,
                    workers.clone(),
                    broker,
                    &infra,
                )
                .unwrap(),
            );
            runtime.check_storage().await.unwrap();
            instances.push((driver, runtime));
        }
        let mut hosts = Vec::new();
        for (index, (driver, runtime)) in instances.iter().enumerate() {
            let accepted = runtime
                .handle(
                    "/jobs/enqueue",
                    &json!({"operation":"notifyJob","input":{"id":"10"},"key":format!("egress job {index}"),"delayMs":0}),
                    &grant(1),
                )
                .await;
            assert_eq!(accepted["ok"], true, "{accepted}");
            let mut conn = driver.pool().get_conn().await.unwrap();
            let lease = runtime.store().unwrap().claim(&mut conn, &format!("test-dispatcher-{index}")).await.unwrap().unwrap();
            hosts.push(JobHost {
                runtime: runtime.clone(),
                lease,
                grant: grant(1),
                public_id: None,
                prefix: String::new(),
                depth: 0,
                budget: Arc::new(AtomicUsize::new(0)),
                nested_authorizations: Vec::new(),
            provider_retry: None,
                capabilities: vec!["http.mail".into(), "http.dead".into(), "http.videos".into()],
            });
        }
        let count = |sql: String| {
            let driver = admin.clone();
            async move { driver.pool().get_conn().await.unwrap().query_first::<i64, _>(sql).await.unwrap().unwrap() }
        };
        let call = |key: &str| json!({"key":key,"input":{"to":"member@example.test"}});
        // The limit of two is shared: instance 0 sends one, instance 1 sends the second, then both are refused.
        assert_eq!(hosts[0].dispatch("http", "mail", &call("a")).await.unwrap()["status"], 200);
        assert_eq!(hosts[1].dispatch("http", "mail", &call("b")).await.unwrap()["status"], 200);
        assert_eq!(hosts[0].dispatch("http", "mail", &call("c")).await.unwrap_err(), "WIRE.INTEGRATION_RATE_LIMITED");
        assert_eq!(hosts[1].dispatch("http", "mail", &call("d")).await.unwrap_err(), "WIRE.INTEGRATION_RATE_LIMITED");
        assert_eq!(requests.load(Ordering::SeqCst), 2, "a throttled call never reaches the provider");
        let journal = |state: &'static str| format!("SELECT COUNT(*) FROM `{meta}`.`aip_effects` WHERE state='{state}'");
        assert_eq!(count(journal("SUCCEEDED")).await, 2);
        assert_eq!(count(journal("FAILED")).await, 2, "a certain refusal, not applied and not unknown");
        assert_eq!(count(journal("UNKNOWN")).await + count(journal("PENDING")).await, 0);
        assert_eq!(
            count(format!("SELECT COUNT(*) FROM `{meta}`.`aip_effects` WHERE state='FAILED' AND JSON_EXTRACT(result,'$.code')='WIRE.INTEGRATION_RATE_LIMITED' AND JSON_EXTRACT(result,'$.retryableHttp')=TRUE")).await,
            2
        );
        // Only an identical request may repeat a refused key; once the window has passed it is sent and settles.
        assert_eq!(
            hosts[0].dispatch("http", "mail", &json!({"key":"c","input":{"to":"changed@example.test"}})).await.unwrap_err(),
            "WIRE.IDEMPOTENCY_MISMATCH"
        );
        assert_eq!(requests.load(Ordering::SeqCst), 2);
        setup.query_drop(format!("UPDATE `{meta}`.aip_egress_limits SET reset_at=DATE_SUB(UTC_TIMESTAMP(6),INTERVAL 1 SECOND)")).await.unwrap();
        assert_eq!(hosts[0].dispatch("http", "mail", &call("c")).await.unwrap()["status"], 200);
        assert_eq!(requests.load(Ordering::SeqCst), 3);
        assert_eq!(count(journal("SUCCEEDED")).await, 3);
        // An endpoint without a declared limit is untouched by the limiter.
        assert_eq!(hosts[1].dispatch("http", "dead", &call("e")).await.unwrap_err(), "WIRE.DELIVERY_FAILED");
        // Counters that cannot be read fail closed: nothing is sent and the key stays repeatable.
        setup.query_drop(format!("RENAME TABLE `{meta}`.aip_egress_limits TO `{meta}`.aip_egress_limits_away")).await.unwrap();
        assert_eq!(hosts[0].dispatch("http", "mail", &call("f")).await.unwrap_err(), "WIRE.INTEGRATION_LIMIT_UNAVAILABLE");
        assert_eq!(requests.load(Ordering::SeqCst), 3);
        setup.query_drop(format!("RENAME TABLE `{meta}`.aip_egress_limits_away TO `{meta}`.aip_egress_limits")).await.unwrap();
        assert_eq!(hosts[0].dispatch("http", "mail", &call("f")).await.unwrap()["status"], 200);
        assert_eq!(requests.load(Ordering::SeqCst), 4);

        setup.query_drop("DROP USER 'aip_t_egress_rt'@'%'").await.unwrap();
        for schema in [meta, source] {
            setup.query_drop(format!("DROP DATABASE `{schema}`")).await.unwrap();
        }
    }

    const STORE_META: &str = "aip_t_job_store";
    const STORE_SOURCE: &str = "aip_t_job_store_src";
    const STORE_DEFINITION: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Video {
 fields { id: Id; owner: Member; views: Int(0..100) default database }
 rows read when true
 expose read { select id, views; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
}
operation job cacheJob {
 input { id: Video.Id }
 output { count: Int }
 allow actor != null
 access redis "ext:cache:*", mongo.docs
 effect managed
 deadline 5s
 implementation "worker.jobView"
}
"#;

    /// A Redis and Mongo capability that records what reached it and can be told to be unreachable.
    #[derive(Default)]
    struct FakeStore {
        reads: std::sync::Mutex<Vec<(String, Value)>>,
        writes: std::sync::Mutex<Vec<(String, Value)>>,
        down: std::sync::atomic::AtomicBool,
        refuse: std::sync::atomic::AtomicBool,
    }
    impl FakeStore {
        fn write(&self, resource: &str, input: &Value) -> std::result::Result<spike_v4_worker::EffectOutcome, Reject> {
            if input["value"] == "refuse" || self.refuse.load(Ordering::SeqCst) {
                return Err(Reject { code: "WIRE.BAD_VALUE", msg: "refused".into() });
            }
            self.writes.lock().unwrap().push((resource.to_string(), input.clone()));
            if input["filter"]["_id"] == "receipt-failure" || input["filter"]["_id"] == "retry-receipt-failure" && !self.down.load(Ordering::SeqCst) {
                return Err(Reject { code: "WIRE.EFFECT_UNKNOWN", msg: "write acknowledged, receipt unavailable".into() });
            }
            if self.down.load(Ordering::SeqCst) {
                return Err(Reject { code: "WIRE.ADAPTER_UNAVAILABLE", msg: "down".into() });
            }
            Ok(spike_v4_worker::EffectOutcome { value: json!({"ok":true,"resource":resource}), compensation: None })
        }
    }
    impl spike_v4_worker::RedisCapability for FakeStore {
        fn call<'a>(
            &'a self,
            _: &'a spike_v4_worker::CapabilityPrincipal,
            key: &'a str,
            input: &'a Value,
        ) -> spike_v4_worker::capability::CapabilityFuture<'a, std::result::Result<Value, Reject>> {
            self.reads.lock().unwrap().push((key.to_string(), input.clone()));
            Box::pin(async { Ok(json!({"value":"cached"})) })
        }
        fn write<'a>(
            &'a self,
            _: &'a spike_v4_worker::CapabilityPrincipal,
            key: &'a str,
            input: &'a Value,
        ) -> spike_v4_worker::capability::CapabilityFuture<'a, std::result::Result<spike_v4_worker::EffectOutcome, Reject>> {
            let result = self.write(key, input);
            Box::pin(async { result })
        }
    }
    impl spike_v4_worker::MongoCapability for FakeStore {
        fn call<'a>(
            &'a self,
            _: &'a spike_v4_worker::CapabilityPrincipal,
            collection: &'a str,
            input: &'a Value,
        ) -> spike_v4_worker::capability::CapabilityFuture<'a, std::result::Result<Value, Reject>> {
            self.reads.lock().unwrap().push((collection.to_string(), input.clone()));
            Box::pin(async { Ok(json!({"docs":[]})) })
        }
        fn write<'a>(
            &'a self,
            _: &'a spike_v4_worker::CapabilityPrincipal,
            collection: &'a str,
            input: &'a Value,
        ) -> spike_v4_worker::capability::CapabilityFuture<'a, std::result::Result<spike_v4_worker::EffectOutcome, Reject>> {
            let result = self.write(collection, input);
            Box::pin(async { result })
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "requires a run-owned MySQL 8.4 fixture; Redis and Mongo writes through the job host with recording stand-ins, no worker subprocess"]
    async fn mysql_external_writes_are_journaled_and_only_repeatable_unknowns_are_sent_again() {
        let (meta, source) = (STORE_META, STORE_SOURCE);
        let url = std::env::var("AIP_TEST_MYSQL_URL").unwrap();
        aip_test_support::validate_mysql_admin_url(&url).unwrap();
        let admin = MysqlDriver::connect(&url).await.unwrap();
        let mut setup = admin.pool().get_conn().await.unwrap();
        for schema in [meta, source] {
            setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
        }
        setup.query_drop(format!("CREATE DATABASE `{source}`")).await.unwrap();
        setup.query_drop(format!("CREATE TABLE `{source}`.member(id BIGINT PRIMARY KEY) ENGINE=InnoDB")).await.unwrap();
        setup.query_drop(format!("CREATE TABLE `{source}`.video(id BIGINT PRIMARY KEY,owner_id BIGINT NOT NULL,views BIGINT NOT NULL DEFAULT 0,FOREIGN KEY(owner_id) REFERENCES `{source}`.member(id)) ENGINE=InnoDB")).await.unwrap();
        setup.query_drop(format!("INSERT INTO `{source}`.member VALUES(1)")).await.unwrap();
        let facts = spike_v1_fixture::load_str(STORE_DEFINITION, spike_v1_fixture::Form::A).unwrap().execution;
        sqlgen::try_set_schema(meta).unwrap();
        let digest = spike_v1_fixture::digest(&facts);
        let fingerprint = admin.ensure_meta_schema_bootstrap(meta, source, &digest).await.unwrap();
        setup.query_drop(format!("CREATE VIEW `{meta}`.member AS SELECT * FROM `{source}`.member")).await.unwrap();
        setup.query_drop(format!("CREATE VIEW `{meta}`.video AS SELECT * FROM `{source}`.video")).await.unwrap();
        setup
            .query_drop(format!("INSERT INTO `{meta}`.aip_principals(issuer,subject,actor_id) VALUES('https://test.example','user-1',1)"))
            .await
            .unwrap();
        setup.query_drop("DROP USER IF EXISTS 'aip_t_sto_rt'@'%'").await.unwrap();
        setup.query_drop("CREATE USER 'aip_t_sto_rt'@'%' IDENTIFIED BY 'sto_test_only'").await.unwrap();
        for schema in [source, meta] {
            setup
                .query_drop(format!("GRANT SELECT,INSERT,UPDATE,DELETE,CREATE TEMPORARY TABLES ON `{schema}`.* TO 'aip_t_sto_rt'@'%'"))
                .await
                .unwrap();
        }
        let endpoint = url.split_once('@').unwrap().1.split('/').next().unwrap();
        let driver = MysqlDriver::from_url(&format!("mysql://aip_t_sto_rt:sto_test_only@{endpoint}/{source}")).unwrap();
        let fence = MysqlDeploymentFence::from_fingerprint(meta, source, &digest, &fingerprint).unwrap();
        let backend = Arc::new(MysqlBackend::new(driver.clone(), fence.clone()));
        let dir = Dir(std::env::temp_dir().join(format!("aip-jobs-store-unit-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(dir.0.join("worker.py"), "async def jobView(input, ctx):\n return {'count': 1}\n").unwrap();
        let workers = ReadExtensions { lang: spike_v6_transport::server::WorkerLang::Python, dir: dir.0.clone() };

        let store = Arc::new(FakeStore::default());
        let mut infra = spike_v6_transport::infrastructure::Infrastructure::default();
        // Without a configured store the grants still load; a call is refused as not exposed.
        let bare = Arc::new(
            MysqlJobs::new(
                driver.clone(),
                fence.clone(),
                meta.into(),
                digest.clone(),
                Arc::new(facts.clone()),
                IdWire::DecimalString,
                backend.clone(),
                workers.clone(),
                None,
                &infra,
            )
            .unwrap(),
        );
        infra.redis = Some(store.clone());
        infra.mongo = Some(store.clone());
        let runtime = Arc::new(
            MysqlJobs::new(
                driver.clone(),
                fence,
                meta.into(),
                digest,
                Arc::new(facts.clone()),
                IdWire::DecimalString,
                backend,
                workers,
                None,
                &infra,
            )
            .unwrap(),
        );
        runtime.check_storage().await.unwrap();

        let accepted =
            runtime.handle("/jobs/enqueue", &json!({"operation":"cacheJob","input":{"id":"10"},"key":"store job","delayMs":0}), &grant(1)).await;
        assert_eq!(accepted["ok"], true, "{accepted}");
        let jobs = runtime.store().unwrap();
        let mut conn = driver.pool().get_conn().await.unwrap();
        let lease = jobs.claim(&mut conn, "test-dispatcher").await.unwrap().unwrap();
        let mut host = JobHost {
            runtime: runtime.clone(),
            lease: lease.clone(),
            grant: grant(1),
            public_id: None,
            prefix: String::new(),
            depth: 0,
            budget: Arc::new(AtomicUsize::new(0)),
            nested_authorizations: Vec::new(),
            provider_retry: None,
            capabilities: vec!["redis.ext:cache:*".into(), "mongo.docs".into()],
        };
        let mut bare_host = JobHost {
            runtime: bare,
            lease: lease.clone(),
            grant: grant(1),
            public_id: None,
            prefix: String::new(),
            depth: 0,
            budget: Arc::new(AtomicUsize::new(0)),
            nested_authorizations: Vec::new(),
            provider_retry: None,
            capabilities: vec!["redis.ext:cache:*".into(), "mongo.docs".into()],
        };
        assert_eq!(bare_host.dispatch("redis", "ext:cache:pool", &json!({"command":"get"})).await.unwrap_err(), "WIRE.NOT_EXPOSED");
        assert_eq!(
            bare_host.dispatch("mongo", "docs", &json!({"key":"k","command":"delete_one","filter":{}})).await.unwrap_err(),
            "WIRE.NOT_EXPOSED"
        );
        let count = |state: &'static str| {
            let driver = driver.clone();
            async move {
                driver
                    .pool()
                    .get_conn()
                    .await
                    .unwrap()
                    .query_first::<i64, _>(format!("SELECT COUNT(*) FROM `{meta}`.`aip_effects` WHERE state='{state}'"))
                    .await
                    .unwrap()
                    .unwrap()
            }
        };
        let written = || store.writes.lock().unwrap().len();

        // A write is journaled with its answer and replayed, never sent twice. The journal key is not part of the command.
        let set = json!({"key":"pool","command":"set_ex","value":"[1]","ttl_seconds":60});
        let first = host.dispatch("redis", "ext:cache:pool", &set).await.unwrap();
        assert_eq!(first["ok"], true, "{first}");
        assert_eq!(store.writes.lock().unwrap()[0].1, json!({"command":"set_ex","value":"[1]","ttl_seconds":60}));
        assert_eq!(host.dispatch("redis", "ext:cache:pool", &set).await.unwrap(), first, "the same effect replays its recorded answer");
        assert_eq!(written(), 1, "a replay must not reach the store again");
        assert_eq!(
            host.dispatch("redis", "ext:cache:pool", &json!({"key":"pool","command":"set_ex","value":"[2]","ttl_seconds":60})).await.unwrap_err(),
            "WIRE.IDEMPOTENCY_MISMATCH"
        );
        assert_eq!(count("SUCCEEDED").await, 1);

        // Declared grants only, a stable key for every write, and no saga in a job.
        assert_eq!(host.dispatch("redis", "other:pool", &set).await.unwrap_err(), "WIRE.ACCESS_NOT_DECLARED");
        assert_eq!(host.dispatch("mongo", "videos", &json!({"command":"find_one"})).await.unwrap_err(), "WIRE.ACCESS_NOT_DECLARED");
        assert_eq!(
            host.dispatch("redis", "ext:cache:pool", &json!({"command":"set_ex","value":"x","ttl_seconds":60})).await.unwrap_err(),
            "WIRE.BAD_REQUEST"
        );
        let saga = json!({"key":"saga","command":"set_ex","value":"x","ttl_seconds":60,"compensate":true});
        assert_eq!(host.dispatch("redis", "ext:cache:pool", &saga).await.unwrap_err(), "WIRE.BAD_VALUE");
        assert_eq!(written(), 1, "a refused call never reaches the store");

        // Unknown commands on ordinary stores must not enter the unjournaled read path.
        for (op, name) in [("redis", "ext:cache:pool"), ("mongo", "docs")] {
            assert_eq!(host.dispatch(op, name, &json!({"command":"future_mutation"})).await.unwrap_err(), "WIRE.BAD_VALUE");
        }
        assert_eq!(written(), 1);
        assert_eq!(count("SUCCEEDED").await, 1);
        assert_eq!(count("PENDING").await, 0);

        // A read needs no key and leaves no journal row.
        let read = host.dispatch("redis", "ext:cache:pool", &json!({"command":"get"})).await.unwrap();
        assert_eq!(read["value"], "cached");
        assert_eq!(host.dispatch("mongo", "docs", &json!({"command":"find","filter":{}})).await.unwrap(), json!({"docs":[]}));
        assert_eq!(count("SUCCEEDED").await, 1);

        // A definite refusal leaves a digest-bound failure rather than freeing the key for another request.
        let refused = json!({"key":"refused","command":"set_ex","value":"refuse","ttl_seconds":60});
        assert_eq!(host.dispatch("redis", "ext:cache:pool", &refused).await.unwrap_err(), "WIRE.BAD_VALUE");
        assert_eq!(count("PENDING").await, 0, "a certain refusal leaves no unresolved intent");
        assert_eq!(count("FAILED").await, 2, "the absent adapter and the refused command both retain their digest");
        let before = written();
        assert_eq!(
            host.dispatch("redis", "ext:cache:pool", &json!({"key":"refused","command":"set_ex","value":"changed","ttl_seconds":60}))
                .await
                .unwrap_err(),
            "WIRE.IDEMPOTENCY_MISMATCH"
        );
        assert_eq!(host.dispatch("redis", "ext:cache:pool", &refused).await.unwrap_err(), "WIRE.BAD_VALUE");
        assert_eq!(written(), before);

        // Unreachable: a write whose repeat leaves the same data fails retryably and may be sent again under the same key.
        store.down.store(true, Ordering::SeqCst);
        let repeatable = json!({"key":"again","command":"set_ex","value":"[3]","ttl_seconds":60});
        assert_eq!(host.dispatch("redis", "ext:cache:pool", &repeatable).await.unwrap_err(), "WIRE.ADAPTER_UNAVAILABLE");
        assert_eq!(count("PENDING").await, 0);
        let exact_update = json!({"key":"doc","command":"update_one","filter":{"_id":"1"},"update":{"$set":{"video_id":"1"}},"upsert":false});
        assert_eq!(host.dispatch("mongo", "docs", &exact_update).await.unwrap_err(), "WIRE.ADAPTER_UNAVAILABLE");
        assert_eq!(count("UNKNOWN").await, 2, "repeatable unavailable writes retain unresolved outcomes");
        // Exercise the actual run-level retry decision, not just dispatch twice under one lease.
        runtime.settle(&lease, Err("WIRE.RETRY_LATER"), true, None, None, None).await.unwrap();
        let status = jobs.status(&mut conn, &lease.run_id.to_string(), &lease.owner).await.unwrap().unwrap();
        assert_eq!(status.state, "QUEUED", "repeatable unresolved writes must not prevent retry");
        setup.query_drop(format!("UPDATE `{meta}`.aip_jobs SET next_run_at=UTC_TIMESTAMP(6)")).await.unwrap();
        let next = jobs.claim(&mut conn, "test-retry-dispatcher").await.unwrap().unwrap();
        assert_eq!(next.epoch, lease.epoch + 1);
        host.lease = next.clone();
        let before = written();
        assert_eq!(
            host.dispatch("redis", "ext:cache:pool", &json!({"key":"again","command":"set_ex","value":"changed","ttl_seconds":60}))
                .await
                .unwrap_err(),
            "WIRE.IDEMPOTENCY_MISMATCH"
        );
        assert_eq!(
            host.dispatch(
                "mongo",
                "docs",
                &json!({"key":"doc","command":"update_one","filter":{"_id":"2"},"update":{"$set":{"video_id":"2"}},"upsert":false})
            )
            .await
            .unwrap_err(),
            "WIRE.IDEMPOTENCY_MISMATCH"
        );
        store.down.store(false, Ordering::SeqCst);
        store.refuse.store(true, Ordering::SeqCst);
        assert_eq!(host.dispatch("redis", "ext:cache:pool", &repeatable).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
        assert_eq!(count("UNKNOWN").await, 2, "a later refusal cannot erase an earlier uncertain write");
        store.refuse.store(false, Ordering::SeqCst);
        assert_eq!(host.dispatch("redis", "ext:cache:pool", &repeatable).await.unwrap()["ok"], true);
        assert_eq!(host.dispatch("mongo", "docs", &exact_update).await.unwrap()["ok"], true);
        assert_eq!(written(), before + 2);

        // Unreachable: a counter or an insert may or may not have happened. That is recorded and never sent a second time.
        store.down.store(true, Ordering::SeqCst);
        let counter = json!({"key":"hits","command":"incr_expire","ttl_seconds":60});
        assert_eq!(host.dispatch("redis", "ext:cache:hits", &counter).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
        let increment = json!({"key":"inc","command":"update_one","filter":{"video_id":"1"},"update":{"$inc":{"n":1}},"upsert":false});
        assert_eq!(host.dispatch("mongo", "docs", &increment).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
        let broad_delete = json!({"key":"broad-delete","command":"delete_one","filter":{"video_id":{"$in":["1","2"]}}});
        assert_eq!(host.dispatch("mongo", "docs", &broad_delete).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
        assert_eq!(count("UNKNOWN").await, 3);
        // A retryable row must not make other, non-repeatable unknown effects safe to retry.
        let mixed = json!({"key":"mixed","command":"set_ex","value":"[4]","ttl_seconds":60});
        assert_eq!(host.dispatch("redis", "ext:cache:pool", &mixed).await.unwrap_err(), "WIRE.ADAPTER_UNAVAILABLE");
        assert_eq!(count("UNKNOWN").await, 4);
        let before = written();
        store.down.store(false, Ordering::SeqCst);
        assert_eq!(
            host.dispatch("redis", "ext:cache:hits", &counter).await.unwrap_err(),
            "WIRE.EFFECT_UNKNOWN",
            "an unknown write is never repeated"
        );
        assert_eq!(host.dispatch("mongo", "docs", &increment).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
        assert_eq!(host.dispatch("mongo", "docs", &broad_delete).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
        assert_eq!(written(), before, "the unknown writes must not be sent again");
        let mut fenced = runtime.begin(&grant(1)).await.unwrap();
        let tx = fenced.as_mut().unwrap();
        assert!(runtime.pending(tx, &next.run_id.to_string()).await.unwrap());
        assert!(!runtime.pending_only_retryable_native(tx, &next.run_id.to_string()).await.unwrap());
        MysqlJobs::commit(fenced).await.unwrap();

        // A post-mutation receipt failure is not a definite refusal and cannot reopen the key.
        // Even an otherwise convergent command must not reopen an
        // unmarked PENDING row left by a known receipt failure.
        let lost_receipt = json!({"key":"lost-receipt","command":"update_one","filter":{"_id":"receipt-failure"},"update":{"$set":{"video_id":"1"}}});
        let before = written();
        let failed_before = count("FAILED").await;
        assert_eq!(host.dispatch("mongo", "docs", &lost_receipt).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
        assert_eq!(count("FAILED").await, failed_before);
        assert_eq!(count("PENDING").await, 1);
        assert_eq!(host.dispatch("mongo", "docs", &lost_receipt).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
        assert_eq!(written(), before + 1);

        // A permitted retry must consume its old marker before the new
        // request. A hard receipt failure on that request must not reopen it.
        let lost_retry =
            json!({"key":"lost-retry","command":"update_one","filter":{"_id":"retry-receipt-failure"},"update":{"$set":{"video_id":"1"}}});
        store.down.store(true, Ordering::SeqCst);
        assert_eq!(host.dispatch("mongo", "docs", &lost_retry).await.unwrap_err(), "WIRE.ADAPTER_UNAVAILABLE");
        store.down.store(false, Ordering::SeqCst);
        assert_eq!(host.dispatch("mongo", "docs", &lost_retry).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
        assert_eq!(count("PENDING").await, 2);
        let before = written();
        assert_eq!(host.dispatch("mongo", "docs", &lost_retry).await.unwrap_err(), "WIRE.EFFECT_UNKNOWN");
        assert_eq!(written(), before, "a lost retry receipt cannot inherit the earlier transport marker");

        // One run makes at most the operator's number of ctx calls (64 unless limits.job_calls raises it).
        let get = json!({"command":"get"});
        host.budget.store(63, Ordering::SeqCst);
        assert!(host.dispatch("redis", "ext:cache:pool", &get).await.is_ok());
        assert_eq!(host.dispatch("redis", "ext:cache:pool", &get).await.unwrap_err(), "WIRE.COST_EXCEEDED");
        host.budget.store(0, Ordering::SeqCst);

        // The lease is checked when the answer is recorded: a recovered attempt cannot be written by the old one.
        setup.query_drop(format!("UPDATE `{meta}`.aip_jobs SET lease_epoch = lease_epoch + 1")).await.unwrap();
        assert_eq!(
            host.dispatch("redis", "ext:cache:pool", &json!({"key":"late","command":"set_ex","value":"x","ttl_seconds":60})).await.unwrap_err(),
            "WIRE.LEASE_LOST"
        );
        assert_eq!(written(), before, "a lost lease is detected before anything is sent");

        drop(conn);
        setup.query_drop("DROP USER 'aip_t_sto_rt'@'%'").await.unwrap();
        for schema in [meta, source] {
            setup.query_drop(format!("DROP DATABASE `{schema}`")).await.unwrap();
        }
    }
}

#[cfg(test)]
mod mysql_job_stores_tests;
#[cfg(test)]
mod schedule_catchup_tests;
