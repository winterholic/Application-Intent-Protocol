//! OPS-11 rollout gates: operator-controlled, versioned, restrict-only feature switches.
//!
//! A gate names one operation or extension and one flag. The flag decides, per caller, whether the target may be *started*.
//! A gate can only take a capability away: it is evaluated after authentication and before execution, and every ordinary
//! check (token, principal, policy, fence, schema, contract fingerprint) still runs after it. There is no flag value that
//! admits a request those checks would refuse, and no wire route that writes a flag.
//!
//! State is an append-only table of generations written by the migration role (`aip service rollout`). A generation carries
//! the whole document and its digest. A server polls the newest generation, applies it atomically, never moves back to a
//! lower one, and refuses gated targets (fail closed) when it cannot read the table for `max_staleness`, or when the newest
//! row fails validation or its digest.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

pub const DOCUMENT_VERSION: &str = "aip-rollout/1";
const MAX_DOCUMENT_BYTES: usize = 64 * 1024;
const MAX_FLAGS: usize = 128;
const MAX_GATES: usize = 256;
const MAX_SUBJECTS: usize = 256;
const MAX_NOTE: usize = 512;
const MAX_ACTOR: usize = 128;
const DB_TIMEOUT: Duration = Duration::from_secs(5);

/// A flag. `enabled: false` is the kill switch: it wins over `allow`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Flag {
    pub enabled: bool,
    /// Share of callers (0..=100) that get the target, chosen by a stable hash of the flag name and the actor id.
    #[serde(default = "full")]
    pub percent: u8,
    /// Actor ids that get the target regardless of `percent` (never regardless of `enabled` or `deny`).
    #[serde(default)]
    pub allow: BTreeSet<i64>,
    /// Actor ids that never get the target. Wins over `allow` and `percent`.
    #[serde(default)]
    pub deny: BTreeSet<i64>,
}

fn full() -> u8 {
    100
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub version: String,
    #[serde(default)]
    pub flags: BTreeMap<String, Flag>,
    /// `operation:<name>` or `extension:<Resource.name>` to a flag name.
    #[serde(default)]
    pub gates: BTreeMap<String, String>,
}

impl Document {
    pub fn empty() -> Self {
        Self { version: DOCUMENT_VERSION.into(), flags: BTreeMap::new(), gates: BTreeMap::new() }
    }

    /// Parses and validates operator input. Unknown keys, out-of-range values and dangling flag references are refused.
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > MAX_DOCUMENT_BYTES {
            return Err("rollout document is larger than 64 KiB".into());
        }
        let document: Self = serde_json::from_str(text).map_err(|e| format!("rollout document is not valid: {}", e.classify_name()))?;
        document.validate()?;
        Ok(document)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version != DOCUMENT_VERSION {
            return Err(format!("version must be {DOCUMENT_VERSION}"));
        }
        if self.flags.len() > MAX_FLAGS || self.gates.len() > MAX_GATES {
            return Err("too many flags or gates".into());
        }
        for (name, flag) in &self.flags {
            if !valid_flag_name(name) {
                return Err("flag names are 1-64 characters of a-z, 0-9, `_`, `.`, `-`, starting with a letter".into());
            }
            if flag.percent > 100 {
                return Err("percent must be 0..=100".into());
            }
            if flag.allow.len() > MAX_SUBJECTS || flag.deny.len() > MAX_SUBJECTS {
                return Err("allow and deny lists hold at most 256 actors".into());
            }
            if flag.allow.iter().chain(&flag.deny).any(|id| *id <= 0) {
                return Err("actor ids are positive integers".into());
            }
        }
        for (target, flag) in &self.gates {
            if !valid_target(target) {
                return Err("a gate target is `operation:<name>` or `extension:<Resource.name>`".into());
            }
            if !self.flags.contains_key(flag) {
                return Err("a gate names a flag that is not defined".into());
            }
        }
        Ok(())
    }

    /// Operator-side check against the deployed definition: a gate on a name the definition does not declare is a typo, not a no-op.
    pub fn check_targets(&self, facts: &serde_json::Value) -> Result<(), String> {
        for target in self.gates.keys() {
            let known = match target.split_once(':') {
                Some(("operation", name)) => facts["operations"].get(name).is_some(),
                Some(("extension", name)) => {
                    name.split_once('.').is_some_and(|(resource, ext)| facts["resources"][resource]["extensions"].get(ext).is_some())
                }
                _ => false,
            };
            if !known {
                return Err("a gate names an operation or extension the deployed definition does not declare".into());
            }
        }
        Ok(())
    }

    /// SHA-256 of the canonical serialization (sorted maps and sets, fixed field order).
    pub fn digest(&self) -> String {
        let canonical = serde_json::to_vec(self).expect("a document always serializes");
        hex(&Sha256::digest(canonical))
    }

    /// Whether `actor` gets the capability behind `flag`. Missing flag or unknown caller is off.
    pub fn enabled(&self, flag: &str, actor: Option<i64>) -> bool {
        let (Some(flag_value), Some(actor)) = (self.flags.get(flag), actor) else { return false };
        if !flag_value.enabled || flag_value.deny.contains(&actor) {
            return false;
        }
        flag_value.allow.contains(&actor) || bucket(flag, actor) < u64::from(flag_value.percent)
    }
}

trait ClassifyName {
    fn classify_name(&self) -> &'static str;
}
impl ClassifyName for serde_json::Error {
    fn classify_name(&self) -> &'static str {
        match self.classify() {
            serde_json::error::Category::Data => "unknown or mistyped member",
            serde_json::error::Category::Syntax | serde_json::error::Category::Eof => "syntax",
            serde_json::error::Category::Io => "io",
        }
    }
}

fn valid_flag_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && name.len() <= 64
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '-'))
}

fn valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && name.len() <= 64 && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn valid_target(target: &str) -> bool {
    match target.split_once(':') {
        Some(("operation", name)) => valid_identifier(name),
        Some(("extension", name)) => name.split_once('.').is_some_and(|(resource, ext)| valid_identifier(resource) && valid_identifier(ext)),
        _ => false,
    }
}

fn bucket(flag: &str, actor: i64) -> u64 {
    let digest = Sha256::digest(format!("{flag}\0{actor}"));
    u64::from_be_bytes(digest[..8].try_into().expect("8 bytes")) % 100
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Why a gated target was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denial {
    /// The flag is off for this caller.
    Disabled,
    /// This instance cannot prove it has a current, valid generation.
    Unavailable,
}

impl Denial {
    pub fn code(self) -> &'static str {
        match self {
            Denial::Disabled => "WIRE.FEATURE_DISABLED",
            Denial::Unavailable => "WIRE.ROLLOUT_UNAVAILABLE",
        }
    }
    pub fn message(self) -> &'static str {
        match self {
            Denial::Disabled => "이 기능은 현재 사용할 수 없음",
            Denial::Unavailable => "배포 단계 설정을 확인할 수 없음",
        }
    }
}

/// Boxed future of a store call; the store is an object so that PostgreSQL and MySQL share one refresh and decision path.
pub type StoreFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// The newest stored generation as it is on disk, before validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredGeneration {
    pub generation: i64,
    pub doc: String,
    pub digest: String,
}

/// Read side of the generation table for one database adapter. A failure carries no detail: the caller only needs to know that the
/// state could not be read, and a detail would be a way to leak infrastructure to a request.
pub trait RolloutStore: Send + Sync {
    /// Whether both rollout tables exist.
    fn tables_present(&self) -> StoreFuture<'_, Result<bool, ()>>;
    /// The row with the highest generation, if any.
    fn newest(&self) -> StoreFuture<'_, Result<Option<StoredGeneration>, ()>>;
    /// Best-effort visibility for `rollout status`; never affects serving.
    fn heartbeat<'a>(&'a self, instance: &'a str, generation: i64) -> StoreFuture<'a, ()>;
}

struct PgStore<'a> {
    db: &'a tokio_postgres::Client,
    infra: &'a str,
}

impl RolloutStore for PgStore<'_> {
    fn tables_present(&self) -> StoreFuture<'_, Result<bool, ()>> {
        Box::pin(async move {
            let row = self
                .db
                .query_one(
                    "SELECT to_regclass($1) IS NOT NULL AND to_regclass($2) IS NOT NULL",
                    &[&format!("{}.aip_rollout_generation", self.infra), &format!("{}.aip_rollout_instances", self.infra)],
                )
                .await
                .map_err(|_| ())?;
            Ok(row.get(0))
        })
    }

    fn newest(&self) -> StoreFuture<'_, Result<Option<StoredGeneration>, ()>> {
        Box::pin(async move {
            let row = self
                .db
                .query_opt(
                    &format!("SELECT generation, doc::text, digest FROM {}.aip_rollout_generation ORDER BY generation DESC LIMIT 1", self.infra),
                    &[],
                )
                .await
                .map_err(|_| ())?;
            Ok(row.map(|row| StoredGeneration { generation: row.get(0), doc: row.get(1), digest: row.get(2) }))
        })
    }

    fn heartbeat<'a>(&'a self, instance: &'a str, generation: i64) -> StoreFuture<'a, ()> {
        Box::pin(async move {
            let _ = self
                .db
                .execute(
                    &format!(
                        "INSERT INTO {}.aip_rollout_instances(instance, generation, seen_at) VALUES ($1, $2, clock_timestamp()) \
                         ON CONFLICT (instance) DO UPDATE SET generation = EXCLUDED.generation, seen_at = EXCLUDED.seen_at",
                        self.infra
                    ),
                    &[&instance, &generation],
                )
                .await;
        })
    }
}

struct State {
    generation: i64,
    /// Digest of the applied document. A newest row with the same generation and another digest is a forked history, not a refresh.
    digest: String,
    document: Arc<Document>,
    /// Last time the table was read successfully and the newest generation was at least `generation`.
    confirmed: Instant,
    /// The newest generation failed validation or its digest: refuse gated targets until a valid one arrives.
    broken: Option<i64>,
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub refresh: Duration,
    pub max_staleness: Duration,
}

pub struct Rollout {
    infra: String,
    instance: String,
    options: Options,
    /// Set for an adapter other than PostgreSQL; PostgreSQL reads through the server's pool.
    store: Option<Arc<dyn RolloutStore>>,
    state: RwLock<State>,
}

static GENERATION: AtomicI64 = AtomicI64::new(-1);
static BROKEN: AtomicI64 = AtomicI64::new(0);
static REFRESH_FAILURES: AtomicU64 = AtomicU64::new(0);
static DENIED: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Prometheus text for `/metrics`. Empty when no rollout is configured in this process.
pub(crate) fn render_metrics(out: &mut String) {
    let generation = GENERATION.load(Ordering::Relaxed);
    if generation < 0 {
        return;
    }
    out.push_str("# HELP aip_rollout_generation Rollout generation this process applies.\n# TYPE aip_rollout_generation gauge\n");
    out.push_str(&format!("aip_rollout_generation {generation}\n"));
    out.push_str("# HELP aip_rollout_broken 1 while the newest generation is refused (invalid document or digest mismatch).\n# TYPE aip_rollout_broken gauge\n");
    out.push_str(&format!("aip_rollout_broken {}\n", BROKEN.load(Ordering::Relaxed)));
    out.push_str(
        "# HELP aip_rollout_refresh_failures_total Failed attempts to read the rollout table.\n# TYPE aip_rollout_refresh_failures_total counter\n",
    );
    out.push_str(&format!("aip_rollout_refresh_failures_total {}\n", REFRESH_FAILURES.load(Ordering::Relaxed)));
    out.push_str("# HELP aip_rollout_denied_total Requests refused by a rollout gate.\n# TYPE aip_rollout_denied_total counter\n");
    for (i, reason) in ["disabled", "unavailable"].into_iter().enumerate() {
        out.push_str(&format!("aip_rollout_denied_total{{reason=\"{reason}\"}} {}\n", DENIED[i].load(Ordering::Relaxed)));
    }
}

/// The table could not be read, or what it holds is older than what this process applied.
#[derive(Debug)]
pub struct Unread;

/// What the newest row holds, after validation.
enum Newest {
    Empty,
    Valid(i64, Document),
    Broken(i64),
}

impl Rollout {
    pub fn new(schema: &str, options: Options) -> Result<Self, String> {
        Self::build(schema, options, None)
    }

    /// A rollout read through an adapter store (MySQL). The decision, refresh and fail-closed rules are the same code as PostgreSQL's.
    pub fn with_store(schema: &str, options: Options, store: Arc<dyn RolloutStore>) -> Result<Self, String> {
        Self::build(schema, options, Some(store))
    }

    pub fn store_handle(&self) -> Option<Arc<dyn RolloutStore>> {
        self.store.clone()
    }

    fn build(schema: &str, options: Options, store: Option<Arc<dyn RolloutStore>>) -> Result<Self, String> {
        let infra = aip_execution::infrastructure_schema(schema).map_err(|_| "invalid deployment schema".to_string())?;
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let instance = hex(&Sha256::digest(format!("{}:{nanos}:{schema}", std::process::id())))[..16].to_owned();
        Ok(Self {
            infra,
            instance,
            options,
            store,
            state: RwLock::new(State {
                generation: 0,
                digest: Document::empty().digest(),
                document: Arc::new(Document::empty()),
                confirmed: Instant::now(),
                broken: None,
            }),
        })
    }

    pub fn generation(&self) -> i64 {
        self.state.read().unwrap_or_else(std::sync::PoisonError::into_inner).generation
    }

    /// Decides whether `target` (`operation:<name>`) may start for `actor`. An ungated target is never affected, so an
    /// instance that lost the table keeps serving everything the operator did not gate.
    pub fn admit(&self, target: &str, actor: Option<i64>) -> Result<(), Denial> {
        let state = self.state.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(flag) = state.document.gates.get(target) else {
            // The newest generation may add a gate this instance cannot read; only a broken newest row withdraws ungated targets from the
            // guarantee, and it is reported in metrics, not by refusing the whole service.
            return Ok(());
        };
        let denial = if state.broken.is_some() || state.confirmed.elapsed() > self.options.max_staleness {
            Some(Denial::Unavailable)
        } else if state.document.enabled(flag, actor) {
            None
        } else {
            Some(Denial::Disabled)
        };
        match denial {
            None => Ok(()),
            Some(denial) => {
                DENIED[usize::from(denial == Denial::Unavailable)].fetch_add(1, Ordering::Relaxed);
                Err(denial)
            }
        }
    }

    async fn read_newest(store: &dyn RolloutStore) -> Result<Newest, ()> {
        let Some(row) = store.newest().await? else { return Ok(Newest::Empty) };
        Ok(match Document::parse(&row.doc) {
            Ok(document) if document.digest() == row.digest => Newest::Valid(row.generation, document),
            _ => Newest::Broken(row.generation),
        })
    }

    /// Reads the table once through the server's PostgreSQL connection and applies the result.
    pub async fn refresh(&self, db: &tokio_postgres::Client) -> Result<(), Unread> {
        self.refresh_store(&PgStore { db, infra: &self.infra }).await
    }

    /// Reads the table once and applies the result. `Err` means the table could not be read; the previous state is kept and ages.
    pub async fn refresh_store(&self, store: &dyn RolloutStore) -> Result<(), Unread> {
        let newest = match tokio::time::timeout(DB_TIMEOUT, Self::read_newest(store)).await {
            Ok(Ok(newest)) => newest,
            _ => {
                REFRESH_FAILURES.fetch_add(1, Ordering::Relaxed);
                return Err(Unread);
            }
        };
        let (generation, healthy) = {
            let mut state = self.state.write().unwrap_or_else(std::sync::PoisonError::into_inner);
            match newest {
                Newest::Valid(generation, document)
                    if generation == state.generation && state.generation > 0 && document.digest() != state.digest =>
                {
                    // Same number, other content: rows were replaced behind the append-only guard. Trust neither version.
                    state.broken = Some(generation);
                }
                Newest::Valid(generation, document) if generation >= state.generation => {
                    if generation > state.generation || state.broken.is_some() {
                        state.digest = document.digest();
                        state.generation = generation;
                        state.document = Arc::new(document);
                    }
                    state.broken = None;
                    state.confirmed = Instant::now();
                }
                Newest::Empty if state.generation == 0 => state.confirmed = Instant::now(),
                // Lower than what this process already applied (a restored copy, a lagging replica, a tampered table): never move back,
                // and do not count it as a fresh read, so the instance goes stale instead of trusting history that shrank.
                Newest::Valid(..) | Newest::Empty => {
                    REFRESH_FAILURES.fetch_add(1, Ordering::Relaxed);
                    return Err(Unread);
                }
                Newest::Broken(generation) => {
                    if generation >= state.generation {
                        state.broken = Some(generation);
                    } else {
                        REFRESH_FAILURES.fetch_add(1, Ordering::Relaxed);
                        return Err(Unread);
                    }
                }
            }
            GENERATION.store(state.generation, Ordering::Relaxed);
            BROKEN.store(i64::from(state.broken.is_some()), Ordering::Relaxed);
            (state.generation, state.broken.is_none())
        };
        if healthy {
            // Visibility for the operator only; a missing privilege never affects serving.
            let _ = tokio::time::timeout(DB_TIMEOUT, store.heartbeat(&self.instance, generation)).await;
        }
        Ok(())
    }

    /// Startup load through PostgreSQL: the table must exist and the newest generation must be valid, or the server does not start.
    pub async fn load_at_startup(&self, db: &tokio_postgres::Client) -> std::io::Result<()> {
        self.load_store_at_startup(&PgStore { db, infra: &self.infra }).await
    }

    pub async fn load_store_at_startup(&self, store: &dyn RolloutStore) -> std::io::Result<()> {
        let present = store.tables_present().await.map_err(|()| std::io::Error::other("rollout tables could not be checked"))?;
        if !present {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "rollout is configured but its tables are missing; run `aip service rollout enable`",
            ));
        }
        match Self::read_newest(store).await.map_err(|()| std::io::Error::other("rollout state could not be read"))? {
            Newest::Empty => {}
            Newest::Valid(..) => {}
            Newest::Broken(_) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "the newest rollout generation is invalid or its digest does not match; apply a new generation or roll back",
                ));
            }
        }
        self.refresh_store(store).await.map_err(|Unread| std::io::Error::other("rollout state could not be read"))
    }
}

/// Keeps the process in step with the table for the server lifetime. A database error only ages the state.
pub(crate) async fn supervise(runtime: Arc<crate::server::Runtime>) {
    let Some(rollout) = runtime.infrastructure.rollout.clone() else { return };
    if let Some(store) = rollout.store.clone() {
        loop {
            tokio::time::sleep(rollout.options.refresh).await;
            let _ = rollout.refresh_store(&*store).await;
        }
    }
    let Some(pool) = runtime.db_pool.clone() else { return };
    loop {
        tokio::time::sleep(rollout.options.refresh).await;
        let Ok(Ok(db)) = tokio::time::timeout(DB_TIMEOUT, pool.acquire()).await else {
            REFRESH_FAILURES.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        let _ = rollout.refresh(&db).await;
        let _ = db.release().await;
    }
}

// ---- operator side (migration role) ----

pub fn ddl(infra: &str) -> String {
    format!(
        "CREATE SCHEMA IF NOT EXISTS {infra};
CREATE TABLE IF NOT EXISTS {infra}.aip_rollout_generation (
  generation bigint PRIMARY KEY CHECK (generation > 0),
  created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  actor text NOT NULL CHECK (length(actor) BETWEEN 1 AND {MAX_ACTOR}),
  note text NOT NULL DEFAULT '' CHECK (length(note) <= {MAX_NOTE}),
  doc jsonb NOT NULL,
  digest text NOT NULL CHECK (digest ~ '^[0-9a-f]{{64}}$'),
  parent bigint
);
CREATE TABLE IF NOT EXISTS {infra}.aip_rollout_instances (
  instance text PRIMARY KEY CHECK (length(instance) <= 64),
  generation bigint NOT NULL,
  seen_at timestamptz NOT NULL
);
CREATE OR REPLACE FUNCTION {infra}.aip_rollout_append_only() RETURNS trigger LANGUAGE plpgsql AS $fn$
BEGIN RAISE EXCEPTION 'aip_rollout_generation is append-only'; END $fn$;
DROP TRIGGER IF EXISTS aip_rollout_append_only ON {infra}.aip_rollout_generation;
CREATE TRIGGER aip_rollout_append_only BEFORE UPDATE OR DELETE ON {infra}.aip_rollout_generation
  FOR EACH ROW EXECUTE FUNCTION {infra}.aip_rollout_append_only();
DROP TRIGGER IF EXISTS aip_rollout_no_truncate ON {infra}.aip_rollout_generation;
CREATE TRIGGER aip_rollout_no_truncate BEFORE TRUNCATE ON {infra}.aip_rollout_generation
  FOR EACH STATEMENT EXECUTE FUNCTION {infra}.aip_rollout_append_only();"
    )
}

fn valid_text(value: &str, max: usize) -> bool {
    value.len() <= max && !value.chars().any(char::is_control)
}

/// Appends a generation. `expected` is the generation the operator last saw; a different newest generation refuses the write.
pub async fn append(
    db: &tokio_postgres::Client,
    infra: &str,
    document: &Document,
    expected: Option<i64>,
    actor: &str,
    note: &str,
    parent: Option<i64>,
) -> Result<i64, String> {
    document.validate()?;
    if actor.is_empty() || !valid_text(actor, MAX_ACTOR) || !valid_text(note, MAX_NOTE) {
        return Err("actor is 1-128 characters and note at most 512, without control characters".into());
    }
    let table = format!("{infra}.aip_rollout_generation");
    db.batch_execute("begin").await.map_err(|_| "database error".to_string())?;
    let result = async {
        db.batch_execute(&format!("LOCK TABLE {table} IN SHARE ROW EXCLUSIVE MODE"))
            .await
            .map_err(|_| "lock failed (migration role?)".to_string())?;
        let newest: i64 =
            db.query_one(&format!("SELECT COALESCE(max(generation), 0) FROM {table}"), &[]).await.map_err(|_| "database error".to_string())?.get(0);
        if let Some(expected) = expected.filter(|expected| *expected != newest) {
            return Err(format!("expected generation {expected} but the newest is {newest}"));
        }
        let next = newest + 1;
        let json = serde_json::to_value(document).map_err(|_| "serialize failed".to_string())?;
        db.execute(
            &format!("INSERT INTO {table}(generation, actor, note, doc, digest, parent) VALUES ($1, $2, $3, $4, $5, $6)"),
            &[&next, &actor, &note, &json, &document.digest(), &parent],
        )
        .await
        .map_err(|_| "insert failed".to_string())?;
        Ok(next)
    }
    .await;
    match result {
        Ok(next) => {
            db.batch_execute("commit").await.map_err(|_| "commit failed".to_string())?;
            Ok(next)
        }
        Err(e) => {
            let _ = db.batch_execute("rollback").await;
            Err(e)
        }
    }
}

pub async fn document_of(db: &tokio_postgres::Client, infra: &str, generation: i64) -> Result<Document, String> {
    let row = db
        .query_opt(&format!("SELECT doc::text, digest FROM {infra}.aip_rollout_generation WHERE generation = $1"), &[&generation])
        .await
        .map_err(|_| "database error".to_string())?
        .ok_or_else(|| "no such generation".to_string())?;
    let (text, digest): (String, String) = (row.get(0), row.get(1));
    let document = Document::parse(&text).map_err(|_| "stored generation is invalid".to_string())?;
    if document.digest() != digest {
        return Err("stored generation does not match its digest".into());
    }
    Ok(document)
}

pub async fn history(db: &tokio_postgres::Client, infra: &str, limit: i64) -> Result<Vec<serde_json::Value>, String> {
    let rows = db
        .query(
            &format!(
                "SELECT generation, created_at::text, actor, note, digest, parent FROM {infra}.aip_rollout_generation ORDER BY generation DESC LIMIT $1"
            ),
            &[&limit.clamp(1, 500)],
        )
        .await
        .map_err(|_| "database error".to_string())?;
    Ok(rows
        .iter()
        .map(|r| {
            serde_json::json!({"generation":r.get::<_,i64>(0),"createdAt":r.get::<_,String>(1),"actor":r.get::<_,String>(2),"note":r.get::<_,String>(3),"digest":r.get::<_,String>(4),"parent":r.get::<_,Option<i64>>(5)})
        })
        .collect())
}

/// Newest generation and the instances that reported within `within_secs`.
pub async fn status(db: &tokio_postgres::Client, infra: &str, within_secs: i64) -> Result<serde_json::Value, String> {
    let newest: i64 = db
        .query_one(&format!("SELECT COALESCE(max(generation), 0) FROM {infra}.aip_rollout_generation"), &[])
        .await
        .map_err(|_| "database error".to_string())?
        .get(0);
    let rows = db
        .query(
            &format!(
                "SELECT instance, generation, extract(epoch FROM clock_timestamp() - seen_at)::bigint FROM {infra}.aip_rollout_instances \
                 WHERE seen_at > clock_timestamp() - make_interval(secs => $1::double precision) ORDER BY instance"
            ),
            &[&(within_secs as f64)],
        )
        .await
        .map_err(|_| "database error".to_string())?;
    let instances: Vec<_> = rows
        .iter()
        .map(|r| serde_json::json!({"instance":r.get::<_,String>(0),"generation":r.get::<_,i64>(1),"ageSecs":r.get::<_,i64>(2)}))
        .collect();
    let converged = !instances.is_empty() && instances.iter().all(|i| i["generation"] == newest);
    Ok(serde_json::json!({"newestGeneration":newest,"instances":instances,"converged":converged}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Result<Document, String> {
        Document::parse(text)
    }

    #[test]
    fn validation_refuses_what_it_does_not_understand() {
        assert!(doc(r#"{"version":"aip-rollout/1"}"#).is_ok());
        for bad in [
            r#"{"version":"aip-rollout/2"}"#,
            r#"{"version":"aip-rollout/1","extra":1}"#,
            r#"{"version":"aip-rollout/1","flags":{"A":{"enabled":true}}}"#,
            r#"{"version":"aip-rollout/1","flags":{"a":{"enabled":true,"percent":101}}}"#,
            r#"{"version":"aip-rollout/1","flags":{"a":{"enabled":true,"unknown":1}}}"#,
            r#"{"version":"aip-rollout/1","flags":{"a":{"enabled":true,"allow":[0]}}}"#,
            r#"{"version":"aip-rollout/1","gates":{"operation:x":"nope"}}"#,
            r#"{"version":"aip-rollout/1","flags":{"a":{"enabled":true}},"gates":{"operation:x;y":"a"}}"#,
            r#"{"version":"aip-rollout/1","flags":{"a":{"enabled":true}},"gates":{"extension:NoDot":"a"}}"#,
            r#"{"version":"aip-rollout/1","flags":{"a":{"enabled":true}},"gates":{"route:/read":"a"}}"#,
        ] {
            assert!(doc(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn flags_restrict_in_a_fixed_order() {
        let document = doc(r#"{"version":"aip-rollout/1","flags":{
              "off":{"enabled":false,"percent":100,"allow":[7]},
              "half":{"enabled":true,"percent":50,"allow":[7],"deny":[8]},
              "none":{"enabled":true,"percent":0},
              "all":{"enabled":true}}}"#)
        .unwrap();
        assert!(!document.enabled("off", Some(7)), "kill switch beats allow");
        assert!(!document.enabled("half", Some(8)), "deny beats everything");
        assert!(document.enabled("half", Some(7)), "allow beats percent");
        assert!(!document.enabled("none", Some(1)));
        assert!(document.enabled("all", Some(1)));
        assert!(!document.enabled("all", None), "an unknown caller is never in a cohort");
        assert!(!document.enabled("missing", Some(1)), "an undefined flag is off");
        // The cohort is stable and close to the requested share.
        let in_half = (1..=2000).filter(|id| document.enabled("half", Some(*id))).count();
        assert!((850..=1150).contains(&in_half), "{in_half}");
        assert_eq!(document.enabled("half", Some(1234)), document.enabled("half", Some(1234)));
    }

    #[test]
    fn digest_is_canonical() {
        let a = doc(r#"{"version":"aip-rollout/1","flags":{"b":{"enabled":true,"allow":[3,1]},"a":{"enabled":false}}}"#).unwrap();
        let b = doc(r#"{"flags":{"a":{"enabled":false},"b":{"allow":[1,3,1],"enabled":true}},"version":"aip-rollout/1"}"#).unwrap();
        assert_eq!(a.digest(), b.digest());
        let c = doc(r#"{"version":"aip-rollout/1","flags":{"b":{"enabled":true,"allow":[1]},"a":{"enabled":false}}}"#).unwrap();
        assert_ne!(a.digest(), c.digest());
    }

    #[test]
    fn staleness_and_broken_state_fail_closed_only_for_gated_targets() {
        let rollout = Rollout::new("aip_x", Options { refresh: Duration::from_secs(1), max_staleness: Duration::from_millis(30) }).unwrap();
        *rollout.state.write().unwrap() = State {
            generation: 3,
            digest: String::new(),
            document: Arc::new(doc(r#"{"version":"aip-rollout/1","flags":{"on":{"enabled":true}},"gates":{"operation:g":"on"}}"#).unwrap()),
            confirmed: Instant::now(),
            broken: None,
        };
        assert_eq!(rollout.admit("operation:g", Some(1)), Ok(()));
        assert_eq!(rollout.admit("operation:other", Some(1)), Ok(()));
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(rollout.admit("operation:g", Some(1)), Err(Denial::Unavailable));
        assert_eq!(rollout.admit("operation:other", Some(1)), Ok(()), "ungated targets are not affected by staleness");
        let mut state = rollout.state.write().unwrap();
        state.confirmed = Instant::now();
        state.broken = Some(4);
        drop(state);
        assert_eq!(rollout.admit("operation:g", Some(1)), Err(Denial::Unavailable));
    }
}
