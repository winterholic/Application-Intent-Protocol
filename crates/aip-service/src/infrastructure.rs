use serde::Deserialize;
use serde_json::Value;
use spike_v6_transport::{
    hosting::{MountAccess, StaticMount},
    infrastructure::{Infrastructure, ObjectStorage},
    realtime::RealTimeOptions,
    socketio::SocketIoOptions,
};
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DbPoolConfig {
    pub max_size: usize,
    pub acquire_timeout_ms: u64,
    pub idle_timeout_ms: u64,
}
impl Default for DbPoolConfig {
    fn default() -> Self {
        let defaults = spike_v6_transport::pool::PoolOptions::default();
        Self {
            max_size: defaults.max_size,
            acquire_timeout_ms: defaults.acquire_timeout.as_millis() as u64,
            idle_timeout_ms: defaults.idle_timeout.as_millis() as u64,
        }
    }
}
impl DbPoolConfig {
    pub(super) fn build(&self) -> Result<spike_v6_transport::pool::PoolOptions, Value> {
        if self.max_size > 1024 || self.acquire_timeout_ms > 30_000 || self.idle_timeout_ms > 3_600_000 {
            return Err(configuration_error());
        }
        let options = spike_v6_transport::pool::PoolOptions {
            max_size: self.max_size,
            acquire_timeout: Duration::from_millis(self.acquire_timeout_ms),
            idle_timeout: Duration::from_millis(self.idle_timeout_ms),
        };
        options.validate().map_err(|_| configuration_error())
    }
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RateLimitConfig {
    pub limit: u32,
    pub window_ms: u64,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self { limit: 600, window_ms: 60_000 }
    }
}

/// Per principal and route class. High enough for an interactive client, low enough that one credential cannot saturate
/// the database. Services with heavier legitimate traffic raise it; `"rate_limit": null` disables it.
pub(crate) fn default_rate_limit() -> Option<RateLimitConfig> {
    Some(RateLimitConfig::default())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MountConfig {
    prefix: String,
    directory: PathBuf,
    #[serde(default = "default_mount_timeout_ms")]
    timeout_ms: u64,
    #[serde(default = "default_mount_lifetime_ms")]
    max_lifetime_ms: u64,
    #[serde(default)]
    access: Access,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileMountConfig {
    prefix: String,
    bucket: String,
}
fn default_mount_timeout_ms() -> u64 {
    5_000
}
fn default_mount_lifetime_ms() -> u64 {
    15 * 60 * 1_000
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "lowercase")]
enum Access {
    Public,
    #[default]
    Authenticated,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum ObjectsConfig {
    Local {
        directory: PathBuf,
        #[serde(default = "max_object_bytes")]
        max_bytes: u64,
        #[serde(default = "owner_object_bytes")]
        max_total_bytes: u64,
        #[serde(default = "owner_object_count")]
        max_objects: usize,
    },
    S3 {
        endpoint: String,
        bucket: String,
        region: String,
        access_key_env: String,
        secret_key_env: String,
        session_token_env: Option<String>,
        /// PEM trust anchor for a private S3-compatible endpoint (an internal CA, a test MinIO). Normal certificate and host
        /// verification stay on; this only adds a root. Omitted: the platform roots.
        #[serde(default)]
        ca_file: Option<PathBuf>,
        /// Per-owner ceiling on bytes signed for or stored, enforced by the server's object ledger.
        #[serde(default = "owner_object_bytes")]
        max_total_bytes: u64,
        #[serde(default = "owner_object_count")]
        max_objects: usize,
        /// Opt-in `ListObjectsV2` scan: seconds between complete listings of one owner (60 to 604800). Omitted: never lists.
        #[serde(default)]
        scan_interval_secs: Option<u64>,
        #[serde(default = "scan_page_keys")]
        scan_page_keys: u16,
        #[serde(default = "scan_max_pages_per_tick")]
        scan_max_pages_per_tick: u16,
        #[serde(default = "scan_lease_secs")]
        scan_lease_secs: u64,
    },
    #[serde(rename = "gcs_hmac")]
    GcsHmac {
        bucket: String,
        access_key_env: String,
        secret_key_env: String,
        #[serde(default = "owner_object_bytes")]
        max_total_bytes: u64,
        #[serde(default = "owner_object_count")]
        max_objects: usize,
        /// Opt-in `ListObjectsV2` scan: seconds between complete listings of one owner (60 to 604800). Omitted: never lists.
        #[serde(default)]
        scan_interval_secs: Option<u64>,
        #[serde(default = "scan_page_keys")]
        scan_page_keys: u16,
        #[serde(default = "scan_max_pages_per_tick")]
        scan_max_pages_per_tick: u16,
        #[serde(default = "scan_lease_secs")]
        scan_lease_secs: u64,
    },
}
fn owner_object_bytes() -> u64 {
    10 * 1024 * 1024 * 1024
}
fn owner_object_count() -> usize {
    1000
}
fn scan_page_keys() -> u16 {
    250
}
fn scan_max_pages_per_tick() -> u16 {
    4
}
fn scan_lease_secs() -> u64 {
    300
}
fn max_object_bytes() -> u64 {
    5 * 1024 * 1024 * 1024
}

/// Retention of server-side history, in whole days (1 to 3650). Omitted limits keep their defaults.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RetentionConfig {
    /// Days after dispatch that an outbox row and its dispatch record are removed. Applies when `outbox_handlers` exist.
    pub outbox_dispatched_days: u32,
    /// Days after which an outbox row whose topic has no handler is removed. `null` (default) keeps such rows forever,
    /// because an operator may read them from the database directly. Undispatched rows of a handled topic are never removed.
    pub outbox_unhandled_days: Option<u32>,
    /// Days after which a published event is removed, in addition to the 1,000 most recent events a stream keeps.
    /// `null` (default) keeps events until the per-stream count limit removes them.
    pub events_days: Option<u32>,
}

impl Default for RetentionConfig {
    fn default() -> Self {
        let defaults = spike_v6_transport::infrastructure::Retention::default();
        Self { outbox_dispatched_days: defaults.outbox_dispatched_days, outbox_unhandled_days: None, events_days: None }
    }
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RealtimeConfig {
    enabled: bool,
    max_connections: usize,
    max_lifetime_ms: u64,
    heartbeat_ms: u64,
    poll_ms: u64,
    /// How often a read subscription re-runs when no commit of this process woke it (the safety net for other writers).
    query_poll_ms: u64,
}
impl Default for RealtimeConfig {
    fn default() -> Self {
        let defaults = RealTimeOptions::default();
        Self {
            enabled: defaults.enabled,
            max_connections: defaults.max_connections,
            max_lifetime_ms: defaults.max_lifetime.as_millis() as u64,
            heartbeat_ms: defaults.heartbeat_interval.as_millis() as u64,
            poll_ms: defaults.poll_interval.as_millis() as u64,
            query_poll_ms: defaults.query_poll_interval.as_millis() as u64,
        }
    }
}
impl RealtimeConfig {
    pub(super) fn runtime(&self) -> RealTimeOptions {
        RealTimeOptions {
            enabled: self.enabled,
            max_connections: self.max_connections,
            max_lifetime: Duration::from_millis(self.max_lifetime_ms),
            heartbeat_interval: Duration::from_millis(self.heartbeat_ms),
            poll_interval: Duration::from_millis(self.poll_ms),
            query_poll_interval: Duration::from_millis(self.query_poll_ms),
        }
    }
}

/// The Socket.IO-compatible endpoint of the FaceReview watch player. An object here turns it on (`enabled: false` keeps it off).
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SocketIoConfig {
    enabled: bool,
    max_packet_bytes: usize,
    ping_interval_ms: u64,
    ping_timeout_ms: u64,
    connect_timeout_ms: u64,
    max_lifetime_ms: u64,
}
impl Default for SocketIoConfig {
    fn default() -> Self {
        let defaults = SocketIoOptions::default();
        Self {
            enabled: true,
            max_packet_bytes: defaults.max_packet_bytes,
            ping_interval_ms: defaults.ping_interval.as_millis() as u64,
            ping_timeout_ms: defaults.ping_timeout.as_millis() as u64,
            connect_timeout_ms: defaults.connect_timeout.as_millis() as u64,
            max_lifetime_ms: defaults.max_lifetime.as_millis() as u64,
        }
    }
}
impl SocketIoConfig {
    pub(super) fn build(&self) -> Option<SocketIoOptions> {
        self.enabled.then(|| SocketIoOptions {
            max_packet_bytes: self.max_packet_bytes,
            ping_interval: Duration::from_millis(self.ping_interval_ms),
            ping_timeout: Duration::from_millis(self.ping_timeout_ms),
            connect_timeout: Duration::from_millis(self.connect_timeout_ms),
            max_lifetime: Duration::from_millis(self.max_lifetime_ms),
        })
    }
}
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct MessagingConfig {
    pub enabled: bool,
    pub client_publish: bool,
    pub client_consume: bool,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ResourceLimitsConfig {
    pub connections: usize,
    pub workers: usize,
    pub jobs: usize,
    /// How many ctx calls (reads, effects, nested jobs) one durable job run may make.
    pub job_calls: usize,
    /// How many ctx calls one transactional write extension call may make (default 20, at most 200). One call is one statement
    /// inside the single open transaction of the extension call; the extension's `deadline` bounds the total either way.
    pub write_calls: usize,
    /// How many jobs of one principal may hold a result at once (queued or running, or finished less than a day ago), 1 to 10,000,000.
    /// A finished job whose result expired is only an idempotency tombstone for 30 days and does not count. A configured service
    /// (trigger) principal is exempt. Default 10,000.
    pub jobs_retained: usize,
    pub uploads: usize,
    pub per_principal_realtime: usize,
    pub per_principal_workers: usize,
    pub per_principal_uploads: usize,
    /// How long a stopping service (SIGTERM, Ctrl-C) waits for in-flight requests and running jobs before it aborts them, in
    /// milliseconds (FINAL-06). `0` aborts at once. At most 300000. Keep it below the orchestrator's kill timeout.
    pub shutdown_grace_ms: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerResourceLimitsConfig {
    pub memory_bytes: u64,
    pub pids_max: u32,
    pub cpu_quota_micros: u64,
    pub cpu_period_micros: u64,
}
impl WorkerResourceLimitsConfig {
    fn build(&self) -> Result<spike_v6_transport::server::WorkerResourceLimits, Value> {
        let limits = spike_v6_transport::server::WorkerResourceLimits {
            memory_bytes: self.memory_bytes,
            pids_max: self.pids_max,
            cpu_quota_micros: self.cpu_quota_micros,
            cpu_period_micros: self.cpu_period_micros,
        };
        limits.validate().map_err(|_| configuration_error())?;
        Ok(limits)
    }
}
impl Default for ResourceLimitsConfig {
    fn default() -> Self {
        let limits = spike_v6_transport::infrastructure::ResourceLimits::default();
        Self {
            connections: limits.connections,
            workers: limits.workers,
            jobs: limits.jobs,
            job_calls: limits.job_calls,
            write_calls: limits.write_calls,
            jobs_retained: limits.jobs_retained,
            uploads: limits.uploads,
            per_principal_realtime: limits.per_principal_realtime,
            per_principal_workers: limits.per_principal_workers,
            per_principal_uploads: limits.per_principal_uploads,
            shutdown_grace_ms: spike_v6_transport::shutdown::DEFAULT_GRACE.as_millis() as u64,
        }
    }
}

impl ResourceLimitsConfig {
    pub(super) fn runtime(&self) -> spike_v6_transport::infrastructure::ResourceLimits {
        spike_v6_transport::infrastructure::ResourceLimits {
            connections: self.connections,
            workers: self.workers,
            jobs: self.jobs,
            job_calls: self.job_calls,
            write_calls: self.write_calls,
            jobs_retained: self.jobs_retained,
            uploads: self.uploads,
            per_principal_realtime: self.per_principal_realtime,
            per_principal_workers: self.per_principal_workers,
            per_principal_uploads: self.per_principal_uploads,
        }
    }
}

/// One resolution path for the infrastructure builder and offline inspection.
/// A missing or null limits object inherits the runtime's existing defaults.
pub(super) fn effective_resource_limits(config: &super::Config) -> (spike_v6_transport::infrastructure::ResourceLimits, Duration) {
    match &config.limits {
        Some(limits) => (limits.runtime(), Duration::from_millis(limits.shutdown_grace_ms)),
        None => (spike_v6_transport::infrastructure::ResourceLimits::default(), spike_v6_transport::shutdown::DEFAULT_GRACE),
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkerIsolation {
    #[default]
    Auto,
    MacNetDeny,
    MacSandbox,
    LinuxBubblewrap,
}
impl WorkerIsolation {
    pub fn runtime(&self) -> spike_v6_transport::server::WorkerIsolation {
        use spike_v6_transport::server::WorkerIsolation as I;
        match self {
            Self::Auto => I::Auto,
            Self::MacNetDeny => I::MacNetDeny,
            Self::MacSandbox => I::MacSandbox,
            Self::LinuxBubblewrap => I::LinuxBubblewrap,
        }
    }
}

/// `otlp` in the service config. Collector credentials follow the same rule as every other secret of the service: the config
/// file names an environment variable (`header_envs`), it never holds the value. A literal header whose name marks it as a
/// credential is refused, so a token cannot be committed with the config by accident.
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct OtlpServiceConfig {
    pub endpoint: String,
    /// Non-secret headers, e.g. a tenant selector.
    #[serde(default)]
    pub headers: std::collections::HashMap<String, String>,
    /// Header name to the environment variable that holds its value, e.g. `{"authorization": "AIP_OTLP_AUTHORIZATION"}`.
    #[serde(default)]
    pub header_envs: std::collections::HashMap<String, String>,
    #[serde(default = "default_otlp_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_otlp_timeout_ms() -> u64 {
    5000
}

fn credential_header_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["auth", "token", "secret", "key", "password", "credential", "cookie", "signature"].iter().any(|marker| name.contains(marker))
}

impl OtlpServiceConfig {
    fn resolve(&self, lookup: &impl Fn(&str) -> Option<String>) -> Result<spike_v6_transport::otlp::OtlpConfig, Value> {
        if self.headers.keys().any(|name| credential_header_name(name)) {
            return Err(configuration_error());
        }
        let mut headers = self.headers.clone();
        for (header, variable) in &self.header_envs {
            let value = credential(variable, lookup)?;
            // A credential variable must not be able to smuggle a second header line or a padded value.
            if value.trim() != value || headers.keys().any(|existing| existing.eq_ignore_ascii_case(header)) {
                return Err(configuration_error());
            }
            headers.insert(header.clone(), value);
        }
        let resolved = spike_v6_transport::otlp::OtlpConfig { endpoint: self.endpoint.clone(), headers, timeout_ms: self.timeout_ms };
        resolved.validate().map_err(|_| configuration_error())?;
        Ok(resolved)
    }
}

fn configuration_error() -> Value {
    super::error("INFRASTRUCTURE_CONFIG", "저장소·마운트·실시간 또는 worker 설정 오류")
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricsConfig {
    pub token_env: String,
}

/// A scrape token must be long enough that guessing it over HTTP is hopeless; the rate limiter does not cover `/metrics`.
fn metrics_token(name: &str, lookup: &impl Fn(&str) -> Option<String>) -> Result<String, Value> {
    if !super::valid_env_name(name) {
        return Err(super::error("METRICS_CONFIG", "metrics.token_env는 대문자·숫자·_ 환경 변수 이름이어야 함"));
    }
    match lookup(name) {
        Some(token) if token.len() >= 32 && token.len() <= 256 && token.bytes().all(|b| b.is_ascii_graphic()) => Ok(token),
        Some(_) => Err(super::error("METRICS_CONFIG", &format!("{name}의 metrics token은 공백 없는 ASCII 32~256자여야 함"))),
        None => Err(super::error("METRICS_CONFIG", &format!("metrics.token_env가 가리키는 {name} 환경 변수가 없음"))),
    }
}

fn privacy_runtime(
    config: &spike_v6_transport::privacy::PrivacyConfig,
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<std::sync::Arc<spike_v6_transport::privacy::PrivacyRuntime>, Value> {
    config.validate().map_err(|e| super::error("BAD_CONFIG", &format!("privacy 설정 오류: {e}")))?;
    let delivery_secret = match config.verification.as_ref().and_then(|v| v.delivery.as_ref()) {
        Some(delivery) => {
            let value = lookup(&delivery.secret_env)
                .filter(|v| v.len() >= 16 && v.len() <= 256)
                .ok_or_else(|| super::error("PRIVACY_CONFIG", "verification.delivery.secret_env가 가리키는 환경 변수가 없거나 16~256자가 아님"))?;
            Some(value.into_bytes())
        }
        None => None,
    };
    Ok(std::sync::Arc::new(spike_v6_transport::privacy::PrivacyRuntime { config: config.clone(), delivery_secret }))
}

fn credential(name: &str, lookup: &impl Fn(&str) -> Option<String>) -> Result<String, Value> {
    if !super::valid_env_name(name) {
        return Err(configuration_error());
    }
    lookup(name).filter(|value| !value.is_empty()).ok_or_else(configuration_error)
}

/// Static namespace/adapter inputs only, shared with the transport gate.
pub(super) fn validate_rest_openapi(config: &super::Config, relational: bool) -> Result<(), Value> {
    let occupied = config
        .static_mounts
        .iter()
        .map(|mount| mount.prefix.as_str())
        .chain(config.file_mounts.iter().map(|mount| mount.prefix.as_str()))
        .chain(config.webhooks.iter().map(|hook| hook.path.as_str()));
    spike_v6_transport::rest_transport::validate_context(&config.rest_routes, occupied, relational)
        .map_err(|message| super::error("REST_CONFIG", message))
}

pub fn build(config: &super::Config) -> Result<Infrastructure, Value> {
    build_with_environment(config, &|name| crate::secrets::var(name).ok())
}

/// Preflight shares the ordinary infrastructure validation but never
/// initializes a configured local object store. Serve still uses build().
pub(super) fn build_for_preflight(config: &super::Config) -> Result<Infrastructure, Value> {
    build_with_environment_mode(config, &|name| crate::secrets::var(name).ok(), true)
}

fn validate_local_object_quotas(max_bytes: u64, max_total_bytes: u64, max_objects: usize) -> Result<(), Value> {
    if max_bytes == 0 || max_bytes > 5 * 1024 * 1024 * 1024 * 1024 || max_total_bytes == 0 || max_objects == 0 || max_objects > 100_000 {
        return Err(configuration_error());
    }
    Ok(())
}

/// The operational store opens and hardens the selected directory and quota
/// lock during startup. Preflight may inspect paths read-only, not perform any
/// of that initialization. Missing roots are allowed when their existing
/// ancestor is a directory; actual writable readiness remains unverified.
fn validate_local_object_path_read_only(directory: &std::path::Path) -> Result<(), Value> {
    #[cfg(not(unix))]
    {
        let _ = directory;
        // LocalStore's quota lock is unavailable on this platform.
        Err(configuration_error())
    }
    #[cfg(unix)]
    {
        use std::{fs, io::ErrorKind, os::unix::fs::OpenOptionsExt, path::Path};
        if directory.as_os_str().is_empty() {
            return Err(configuration_error());
        }
        let mut path = directory;
        let mut root_exists = true;
        loop {
            match fs::symlink_metadata(path) {
                Ok(_) => {
                    // Match the operational store's configured-root
                    // canonicalization, without modifying either path.
                    let resolved = fs::canonicalize(path).map_err(|_| configuration_error())?;
                    let opened = fs::OpenOptions::new()
                        .read(true)
                        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                        .open(&resolved)
                        .map_err(|_| configuration_error())?;
                    if !opened.metadata().map_err(|_| configuration_error())?.is_dir() {
                        return Err(configuration_error());
                    }
                    if root_exists {
                        let lock = resolved.join(".quota-lock");
                        match fs::symlink_metadata(&lock) {
                            Ok(meta) => {
                                if !meta.is_file() {
                                    return Err(configuration_error());
                                }
                                // A present lock must be a regular non-symlink
                                // file, readable without acquiring or changing it.
                                let file = fs::OpenOptions::new()
                                    .read(true)
                                    .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
                                    .open(&lock)
                                    .map_err(|_| configuration_error())?;
                                if !file.metadata().map_err(|_| configuration_error())?.is_file() {
                                    return Err(configuration_error());
                                }
                            }
                            Err(error) if error.kind() == ErrorKind::NotFound => {}
                            Err(_) => return Err(configuration_error()),
                        }
                    }
                    return Ok(());
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    root_exists = false;
                    let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
                    if parent == path {
                        return Err(configuration_error());
                    }
                    path = parent;
                }
                Err(_) => return Err(configuration_error()),
            }
        }
    }
}

/// The configured object store, built from the environment. Shared with `aip service privacy erase-retry`, which has to reach the same
/// store the server wrote to.
pub(super) fn build_objects(config: &super::Config, lookup: &impl Fn(&str) -> Option<String>) -> Result<Option<ObjectStorage>, Value> {
    Ok(match &config.objects {
        None => None,
        Some(ObjectsConfig::Local { directory, max_bytes, max_total_bytes, max_objects }) => {
            validate_local_object_quotas(*max_bytes, *max_total_bytes, *max_objects)?;
            Some(ObjectStorage::Local(Arc::new(
                aip_execution::objects::LocalStore::new(
                    aip_execution::objects::LocalConfig::new(directory).with_max_bytes(*max_bytes).with_owner_quota(*max_total_bytes, *max_objects),
                )
                .map_err(|_| configuration_error())?,
            )))
        }
        Some(ObjectsConfig::S3 {
            endpoint,
            bucket,
            region,
            access_key_env,
            secret_key_env,
            session_token_env,
            ca_file,
            max_total_bytes,
            max_objects,
            ..
        }) => {
            if *max_total_bytes == 0 || *max_total_bytes > i64::MAX as u64 || *max_objects == 0 || *max_objects > 100_000 {
                return Err(configuration_error());
            }
            let mut s = aip_execution::objects::S3Config::new(
                endpoint,
                bucket,
                region,
                credential(access_key_env, lookup)?,
                credential(secret_key_env, lookup)?,
            )
            .with_owner_quota(*max_total_bytes, *max_objects);
            if let Some(name) = session_token_env {
                s = s.with_session_token(credential(name, lookup)?);
            }
            if let Some(path) = ca_file {
                s = s.with_root_certificate_pem(&std::fs::read(path).map_err(|_| configuration_error())?);
            }
            Some(ObjectStorage::S3(Arc::new(aip_execution::objects::S3Store::new(s).map_err(|_| configuration_error())?)))
        }
        Some(ObjectsConfig::GcsHmac { bucket, access_key_env, secret_key_env, max_total_bytes, max_objects, .. }) => {
            if *max_total_bytes == 0 || *max_total_bytes > i64::MAX as u64 || *max_objects == 0 || *max_objects > 100_000 {
                return Err(configuration_error());
            }
            let config = aip_execution::gcs::GcsConfig::new(bucket, credential(access_key_env, lookup)?, credential(secret_key_env, lookup)?)
                .with_owner_quota(*max_total_bytes, *max_objects);
            Some(ObjectStorage::GcsHmac(Arc::new(aip_execution::gcs::GcsStore::new(config).map_err(|_| configuration_error())?)))
        }
    })
}

pub(super) fn build_with_environment(config: &super::Config, lookup: &impl Fn(&str) -> Option<String>) -> Result<Infrastructure, Value> {
    build_with_environment_mode(config, lookup, false)
}

fn build_with_environment_mode(config: &super::Config, lookup: &impl Fn(&str) -> Option<String>, preflight: bool) -> Result<Infrastructure, Value> {
    let mounts = config
        .static_mounts
        .iter()
        .map(|m| {
            StaticMount::new(
                m.prefix.clone(),
                m.directory.clone(),
                match m.access {
                    Access::Public => MountAccess::Public,
                    Access::Authenticated => MountAccess::Authenticated,
                },
            )
            .and_then(|mount| mount.with_timeouts(Duration::from_millis(m.timeout_ms), Duration::from_millis(m.max_lifetime_ms)))
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| configuration_error())?;
    let file_mounts = config
        .file_mounts
        .iter()
        .map(|mount| spike_v6_transport::hosting::ManagedFileMount::new(mount.prefix.clone(), mount.bucket.clone()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| configuration_error())?;
    let objects = match (&config.objects, preflight) {
        (Some(ObjectsConfig::Local { directory, max_bytes, max_total_bytes, max_objects }), true) => {
            validate_local_object_quotas(*max_bytes, *max_total_bytes, *max_objects)?;
            validate_local_object_path_read_only(directory)?;
            // Static transport validation does not use this operational store.
            None
        }
        _ => build_objects(config, lookup)?,
    };
    let object_scan = match &config.objects {
        Some(
            ObjectsConfig::S3 { scan_interval_secs, scan_page_keys, scan_max_pages_per_tick, scan_lease_secs, .. }
            | ObjectsConfig::GcsHmac { scan_interval_secs, scan_page_keys, scan_max_pages_per_tick, scan_lease_secs, .. },
        ) => scan_interval_secs.map(|interval| spike_v6_transport::infrastructure::ObjectScan {
            interval: Duration::from_secs(interval),
            page_keys: *scan_page_keys,
            max_pages_per_tick: *scan_max_pages_per_tick,
            lease: Duration::from_secs(*scan_lease_secs),
        }),
        _ => None,
    };
    let realtime = config.realtime.runtime();
    let worker_launch = match &config.workers {
        Some(w) => {
            if w.environment.len() > 32
                || w.environment.iter().any(|(name, value)| !super::valid_env_name(name) || value.len() > 8192 || value.contains('\0'))
            {
                return Err(configuration_error());
            }
            spike_v6_transport::server::WorkerLaunchConfig {
                isolation: w.isolation.runtime(),
                runtime_executable: w.runtime_executable.clone(),
                environment: w.environment.clone(),
                read_only_paths: w.read_only_paths.clone(),
                cgroup_root: w.cgroup_root.clone(),
                resource_limits: match (&w.cgroup_root, &w.resource_limits) {
                    (None, None) => None,
                    (Some(root), Some(limits)) if root.is_absolute() => Some(limits.build()?),
                    _ => return Err(configuration_error()),
                },
                ..Default::default()
            }
        }
        None => spike_v6_transport::server::WorkerLaunchConfig::default(),
    };
    let (resource_limits, shutdown_grace) = effective_resource_limits(config);
    let worker_launch = spike_v6_transport::server::WorkerLaunchConfig { max_write_ctx_calls: resource_limits.write_calls, ..worker_launch };
    if shutdown_grace > spike_v6_transport::shutdown::MAX_GRACE {
        return Err(configuration_error());
    }
    if let Some(pools) = &config.job_pools {
        spike_v6_transport::job_pools::validate_config(pools).map_err(|_| configuration_error())?;
    }
    let db_pool = config.db_pool.build()?;
    let rate_limit = config
        .rate_limit
        .as_ref()
        .map(|policy| {
            aip_execution::rate_limit::Policy { limit: policy.limit, window: Duration::from_millis(policy.window_ms) }
                .validate()
                .map_err(|_| configuration_error())
        })
        .transpose()?;
    let otlp = config.otlp.as_ref().map(|otlp| otlp.resolve(lookup)).transpose()?;
    let result = Infrastructure {
        tenant_membership: None,
        db_pool,
        rate_limit,
        rate_policies: config.rate_policies.clone(),
        route_policies: config.auth.route_policies.clone(),
        mounts,
        file_mounts,
        multipart_file_ingress: config.multipart_file_ingress,
        rest_routes: config.rest_routes.clone(),
        objects,
        realtime,
        socketio: config.socketio.as_ref().and_then(SocketIoConfig::build),
        worker_launch,
        messaging: config.messaging.enabled,
        client_publish: config.messaging.client_publish,
        client_consume: config.messaging.client_consume,
        resource_limits,
        job_pools: config.job_pools.clone(),
        object_transfer_lifetime: Duration::from_millis(config.object_transfer_lifetime_ms),
        object_reconcile_interval: Duration::from_secs(60),
        object_scan,
        rag: None,
        rag_client_index: false,
        triggers: Default::default(),
        job_policies: Default::default(),
        job_backoffs: Default::default(),
        file_policies: Default::default(),
        file_scan: None,
        user_oauth: None,
        encryption: None,
        relational_jobs: None,
        credential_auth: None,
        metrics_token: config.metrics.as_ref().map(|metrics| metrics_token(&metrics.token_env, lookup)).transpose()?,
        // SEC-10 hot reload: the token and the PostgreSQL URL are read when used if the provider answers their names.
        metrics_token_source: config.metrics.as_ref().and_then(|metrics| crate::secrets::live_source(&metrics.token_env)),
        db_url_source: crate::secrets::live_source(&config.database_url_env),
        data_changes: Default::default(),
        otlp,
        otlp_exporter: None,
        relational: None,
        rate_store: None,
        mongo: None,
        redis: None,
        streams: Default::default(),
        privacy: config.privacy.as_ref().map(|p| privacy_runtime(p, lookup)).transpose()?,
        tenancy: None,
        compatibility: None,
        rollout: config.rollout.as_ref().map(|rollout| rollout.build(&config.schema)).transpose()?,
        retention: spike_v6_transport::infrastructure::Retention {
            outbox_dispatched_days: config.retention.outbox_dispatched_days,
            outbox_unhandled_days: config.retention.outbox_unhandled_days,
            events_days: config.retention.events_days,
        },
        shutdown_grace,
        drain: Default::default(),
    };
    result.validate().map_err(|_| configuration_error())?;
    Ok(result)
}

/// Operator rollout gates (OPS-11). See `spike_v6_transport::rollout`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RolloutConfig {
    /// How often a server reads the newest generation (1..=300).
    #[serde(default = "default_rollout_refresh")]
    pub refresh_secs: u64,
    /// A server that has not read the table for this long refuses gated targets (at least twice `refresh_secs`, at most 3600).
    #[serde(default = "default_rollout_staleness")]
    pub max_staleness_secs: u64,
}

fn default_rollout_refresh() -> u64 {
    5
}

fn default_rollout_staleness() -> u64 {
    60
}

impl RolloutConfig {
    pub fn build(&self, schema: &str) -> Result<std::sync::Arc<spike_v6_transport::rollout::Rollout>, serde_json::Value> {
        self.build_with(schema, None)
    }

    /// The same gates over an adapter's own store (MySQL).
    #[cfg(feature = "mysql")]
    pub fn build_with_store(
        &self,
        schema: &str,
        store: std::sync::Arc<dyn spike_v6_transport::rollout::RolloutStore>,
    ) -> Result<std::sync::Arc<spike_v6_transport::rollout::Rollout>, serde_json::Value> {
        self.build_with(schema, Some(store))
    }

    fn build_with(
        &self,
        schema: &str,
        store: Option<std::sync::Arc<dyn spike_v6_transport::rollout::RolloutStore>>,
    ) -> Result<std::sync::Arc<spike_v6_transport::rollout::Rollout>, serde_json::Value> {
        if !(1..=300).contains(&self.refresh_secs) || self.max_staleness_secs < self.refresh_secs * 2 || self.max_staleness_secs > 3600 {
            return Err(super::error("BAD_CONFIG", "rollout: refresh_secs는 1..=300, max_staleness_secs는 refresh_secs의 2배 이상 3600 이하"));
        }
        let options = spike_v6_transport::rollout::Options {
            refresh: Duration::from_secs(self.refresh_secs),
            max_staleness: Duration::from_secs(self.max_staleness_secs),
        };
        match store {
            Some(store) => spike_v6_transport::rollout::Rollout::with_store(schema, options, store),
            None => spike_v6_transport::rollout::Rollout::new(schema, options),
        }
        .map(std::sync::Arc::new)
        .map_err(|message| super::error("BAD_CONFIG", &format!("rollout: {message}")))
    }
}

pub fn empty_environment() -> HashMap<String, String> {
    HashMap::new()
}

#[cfg(test)]
mod tests {
    use super::{RolloutConfig, metrics_token};

    #[test]
    fn rollout_timing_is_bounded_and_staleness_outlasts_two_refreshes() {
        let build = |refresh_secs, max_staleness_secs| RolloutConfig { refresh_secs, max_staleness_secs }.build("aip_x").is_ok();
        assert!(build(5, 60) && build(1, 2) && build(300, 3600));
        assert!(!build(0, 60) && !build(301, 3600) && !build(5, 9) && !build(5, 3601));
        assert!(serde_json::from_str::<RolloutConfig>(r#"{"refresh_secs":5,"bypass_auth":true}"#).is_err());
        assert!(serde_json::from_str::<RolloutConfig>("{}").is_ok_and(|config| config.refresh_secs == 5 && config.max_staleness_secs == 60));
    }

    #[test]
    fn a_metrics_token_must_come_from_a_named_variable_and_be_long() {
        let env = |name: &str| match name {
            "AIP_METRICS_TOKEN" => Some("t".repeat(32)),
            "SHORT_TOKEN" => Some("short".to_string()),
            "SPACED_TOKEN" => Some(format!("{} x", "t".repeat(32))),
            _ => None,
        };
        assert_eq!(metrics_token("AIP_METRICS_TOKEN", &env).unwrap(), "t".repeat(32));
        for name in ["SHORT_TOKEN", "SPACED_TOKEN", "MISSING_TOKEN", "lower_case"] {
            let error = metrics_token(name, &env).unwrap_err();
            assert_eq!(error["code"], "METRICS_CONFIG", "{name}");
            assert!(!error["message"].as_str().unwrap().contains("ttttt"), "the token value never appears in the message");
        }
    }
    fn otlp_config(otlp: serde_json::Value) -> super::super::Config {
        serde_json::from_value(serde_json::json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "otlp": otlp
        }))
        .unwrap()
    }

    #[test]
    fn otlp_credentials_come_from_named_variables_and_never_from_the_config_file() {
        let secret = "Bearer collector-secret-7731";
        let env = |name: &str| match name {
            "AIP_OTLP_AUTHORIZATION" => Some(secret.to_owned()),
            "PADDED_VALUE" => Some(format!(" {secret}")),
            "EMPTY_VALUE" => Some(String::new()),
            "INJECTED_VALUE" => Some("a\r\nx-evil: 1".to_owned()),
            _ => None,
        };
        let build = |otlp| super::build_with_environment(&otlp_config(otlp), &env);
        let endpoint = "http://collector.example:4318";

        let built = build(
            serde_json::json!({"endpoint":endpoint,"headers":{"x-scope-orgid":"tenant-1"},"header_envs":{"authorization":"AIP_OTLP_AUTHORIZATION"}}),
        )
        .unwrap()
        .otlp
        .unwrap();
        assert_eq!(built.headers.get("authorization").map(String::as_str), Some(secret));
        assert_eq!(built.headers.get("x-scope-orgid").map(String::as_str), Some("tenant-1"));

        // Every rejection is the generic configuration error: no variable name, header name or value is echoed.
        for (label, otlp) in [
            ("literal authorization", serde_json::json!({"endpoint":endpoint,"headers":{"Authorization":secret}})),
            ("literal api key", serde_json::json!({"endpoint":endpoint,"headers":{"x-api-key":"k"}})),
            ("literal token header", serde_json::json!({"endpoint":endpoint,"headers":{"x-collector-token":"t"}})),
            ("missing variable", serde_json::json!({"endpoint":endpoint,"header_envs":{"authorization":"NOT_SET_ANYWHERE"}})),
            ("empty variable", serde_json::json!({"endpoint":endpoint,"header_envs":{"authorization":"EMPTY_VALUE"}})),
            ("padded variable", serde_json::json!({"endpoint":endpoint,"header_envs":{"authorization":"PADDED_VALUE"}})),
            ("header injection", serde_json::json!({"endpoint":endpoint,"header_envs":{"authorization":"INJECTED_VALUE"}})),
            ("variable name is not a name", serde_json::json!({"endpoint":endpoint,"header_envs":{"authorization":"lower case"}})),
            (
                "literal and env for one header",
                serde_json::json!({"endpoint":endpoint,"headers":{"x-tenant":"a"},"header_envs":{"X-Tenant":"AIP_OTLP_AUTHORIZATION"}}),
            ),
            ("reserved header from env", serde_json::json!({"endpoint":endpoint,"header_envs":{"host":"AIP_OTLP_AUTHORIZATION"}})),
        ] {
            let error = build(otlp).err().unwrap_or_else(|| panic!("{label} must be refused"));
            assert_eq!(error["code"], "INFRASTRUCTURE_CONFIG", "{label}");
            let text = error.to_string();
            for leak in ["collector-secret-7731", "AIP_OTLP_AUTHORIZATION", "NOT_SET_ANYWHERE", "evil"] {
                assert!(!text.contains(leak), "{label}: {leak} must not be echoed: {text}");
            }
        }
        // The old field set keeps working, and unknown fields are still refused.
        assert!(build(serde_json::json!({"endpoint":endpoint,"headers":{},"timeout_ms":5000})).is_ok());
        assert!(
            serde_json::from_value::<super::super::Config>(serde_json::json!({
                "schema":"aip_test","auth":{"issuer":"i","audience":"a","jwks":{"kind":"file","path":"j"}},"otlp":{"endpoint":endpoint,"secret":"x"}
            }))
            .is_err()
        );
    }
}

#[cfg(test)]
mod rest_configuration_tests {
    use super::*;

    fn config(extra: Value) -> super::super::Config {
        let mut source = serde_json::json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}
        });
        source.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        serde_json::from_value(source).unwrap()
    }

    #[test]
    fn rest_aliases_are_opt_in_and_constrained_to_operator_static_mapping() {
        let disabled = build_with_environment(&config(serde_json::json!({})), &|_| None).unwrap();
        assert!(disabled.rest_routes.is_empty());
        assert!(disabled.catalog().get("restRoutes").is_none());

        let enabled = build_with_environment(
            &config(serde_json::json!({"rest_routes":[
                {"kind":"read","path":"/rest/items/{item}","operation":"inspect"},
                {"kind":"apply","path":"/rest/items/{id}","transition":"Item.archive"},
                {"kind":"create","path":"/rest/items","resource":"Item"}
            ]})),
            &|_| None,
        )
        .unwrap();
        assert_eq!(enabled.rest_routes.len(), 3);
        assert_eq!(enabled.catalog()["restRoutes"][0]["method"], "GET");
        assert_eq!(enabled.catalog()["restRoutes"][1]["method"], "POST");

        let malformed = config(serde_json::json!({"rest_routes":[{"kind":"read","path":"/read","operation":"inspect"}]}));
        assert_eq!(build_with_environment(&malformed, &|_| None).err().unwrap()["code"], "INFRASTRUCTURE_CONFIG");
        assert!(super::super::parse_configuration(r#"{"schema":"aip_test","auth":{"issuer":"i","audience":"a","jwks":{"kind":"file","path":"j"}},"rest_routes":[{"kind":"read","path":"/rest/a","operation":"inspect","operation":"other"}]}"#).is_err());
    }
}

#[cfg(test)]
mod multipart_configuration_tests {
    use super::*;
    #[test]
    fn managed_multipart_is_explicit_and_keeps_default_catalog_bytes() {
        let mut value = serde_json::json!({"schema":"aip_test","auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}});
        let plain: super::super::Config = serde_json::from_value(value.clone()).unwrap();
        let disabled = build_with_environment(&plain, &|_| None).unwrap();
        assert!(!disabled.multipart_file_ingress);
        assert!(disabled.catalog().get("multipartFileIngress").is_none());
        value["multipart_file_ingress"] = serde_json::json!(true);
        value["workers"] = serde_json::json!({"directory":"w","language":"node","enable_file_uploads":true});
        let config: super::super::Config = serde_json::from_value(value).unwrap();
        let enabled = build_with_environment(&config, &|_| None).unwrap();
        assert!(enabled.multipart_file_ingress);
        assert_eq!(enabled.catalog()["multipartFileIngress"]["maxBodyBytes"], spike_v6_transport::MAX_BODY);
        assert_eq!(enabled.catalog()["multipartFileIngress"]["maxFileBytes"], spike_v6_transport::MAX_MANAGED_UPLOAD_BYTES);
    }
}
