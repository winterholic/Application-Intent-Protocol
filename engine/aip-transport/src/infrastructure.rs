use std::sync::Arc;

fn prefixes_overlap(left: &str, right: &str) -> bool {
    left == right
        || left.strip_prefix(right).is_some_and(|rest| rest.starts_with('/'))
        || right.strip_prefix(left).is_some_and(|rest| rest.starts_with('/'))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceLimits {
    pub connections: usize,
    pub workers: usize,
    pub jobs: usize,
    /// How many ctx calls (reads, effects, nested jobs) one durable job run may make.
    pub job_calls: usize,
    /// How many ctx calls one transactional write extension call may make (`WIRE.CALL_LIMIT` beyond it). 1..=200.
    pub write_calls: usize,
    /// How many jobs of one principal may hold a result at once: queued or running, or finished less than a result TTL ago. Finished
    /// jobs whose result expired are only idempotency tombstones and do not count. Service principals (triggers) are exempt.
    pub jobs_retained: usize,
    pub uploads: usize,
    /// How many realtime connections, workers and uploads one principal may hold at once. Without these a single
    /// authenticated principal could occupy every shared slot and lock the others out (O-05).
    pub per_principal_realtime: usize,
    pub per_principal_workers: usize,
    pub per_principal_uploads: usize,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            connections: 64,
            workers: 4,
            jobs: 2,
            job_calls: 64,
            write_calls: spike_v4_worker::write::MAX_CTX_CALLS,
            jobs_retained: 10_000,
            uploads: 4,
            per_principal_realtime: 4,
            per_principal_workers: 2,
            per_principal_uploads: 2,
        }
    }
}

impl ResourceLimits {
    pub fn realtime_capacity(&self, requested: usize) -> usize {
        let available = self.connections.saturating_sub(1);
        usize::min(requested, available)
    }

    pub fn validate(&self) -> std::io::Result<()> {
        if self.connections == 0
            || self.connections > 1024
            || self.workers == 0
            || self.workers > 32
            || self.jobs == 0
            || self.jobs > 32
            || self.job_calls == 0
            || self.job_calls > 2000
            || self.write_calls == 0
            || self.write_calls > spike_v4_worker::write::MAX_CTX_CALLS_CEILING
            || self.jobs_retained == 0
            || self.jobs_retained > 10_000_000
            || self.uploads == 0
            || self.uploads > 32
            || self.per_principal_realtime == 0
            || self.per_principal_workers == 0
            || self.per_principal_uploads == 0
        {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid resource limits"));
        }
        Ok(())
    }
}

/// How long the server keeps history that nothing else removes. Every limit is in whole days; `None` keeps the history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retention {
    /// A dispatched outbox row and its dispatch record are removed this long after the relay turned the row into a job.
    pub outbox_dispatched_days: u32,
    /// An outbox row whose topic has no handler is removed this long after it was written. Rows of a handled topic that were
    /// not dispatched yet are never removed, because they are still owed to a job.
    pub outbox_unhandled_days: Option<u32>,
    /// An event is removed this long after it was published, on top of the 1,000 most recent events a stream always keeps.
    pub events_days: Option<u32>,
}

impl Retention {
    pub const MAX_DAYS: u32 = 3650;

    pub fn validate(&self) -> std::io::Result<()> {
        let valid = |days: u32| (1..=Self::MAX_DAYS).contains(&days);
        if !valid(self.outbox_dispatched_days) || self.outbox_unhandled_days.is_some_and(|d| !valid(d)) || self.events_days.is_some_and(|d| !valid(d))
        {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid retention"));
        }
        Ok(())
    }
}

impl Default for Retention {
    fn default() -> Self {
        Self { outbox_dispatched_days: 30, outbox_unhandled_days: None, events_days: None }
    }
}

#[derive(Clone)]
pub enum ObjectStorage {
    Local(Arc<aip_execution::objects::LocalStore>),
    S3(Arc<aip_execution::objects::S3Store>),
    GcsHmac(Arc<aip_execution::gcs::GcsStore>),
}

/// The signal a committed write gives to the data subscriptions of this process. It carries no data: a subscription
/// re-runs its read as its own subscriber, which is the only way to know what that subscriber may now see.
#[derive(Clone)]
pub struct DataChanges(Arc<tokio::sync::watch::Sender<u64>>);

impl Default for DataChanges {
    fn default() -> Self {
        Self(Arc::new(tokio::sync::watch::channel(0).0))
    }
}

impl DataChanges {
    /// Called after a commit that changed business data (a transition from `/apply`, a write extension or a job).
    pub fn notify(&self) {
        self.0.send_modify(|count| *count = count.wrapping_add(1));
    }

    pub(crate) fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.0.subscribe()
    }
}

/// Opt-in `ListObjectsV2` scan that adopts bucket objects the ledger never counted (uploaded before the ledger, or after a
/// reservation's hold ran out). Every list request is billed by the provider, so the scan is off unless configured and
/// bounded in three ways: how often one owner is listed again, how many keys one page holds, and how many pages one
/// reconcile tick may request across all owners. Spending is therefore at most `max_pages_per_tick` requests per tick per
/// instance, and a provider cost cap is still the operator's to set (see the release gate).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectScan {
    /// Time between two complete listings of one owner's prefix.
    pub interval: std::time::Duration,
    pub page_keys: u16,
    pub max_pages_per_tick: u16,
    /// How long a claimed owner is left alone by other instances, and after a failed list call.
    pub lease: std::time::Duration,
}

impl ObjectScan {
    pub const MIN_INTERVAL_SECS: u64 = 60;
    pub const MAX_INTERVAL_SECS: u64 = 7 * 24 * 3600;

    pub fn validate(&self) -> std::io::Result<()> {
        let invalid = |message| Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, message));
        if !(Self::MIN_INTERVAL_SECS..=Self::MAX_INTERVAL_SECS).contains(&self.interval.as_secs()) || self.interval.subsec_nanos() != 0 {
            return invalid("object scan interval must be 60 to 604800 whole seconds");
        }
        if !(1..=aip_execution::objects::MAX_LIST_KEYS).contains(&self.page_keys) {
            return invalid("object scan page size must be 1 to 1000 keys");
        }
        if !(1..=100).contains(&self.max_pages_per_tick) {
            return invalid("object scan page budget must be 1 to 100 pages per tick");
        }
        if !(1..=86_400).contains(&self.lease.as_secs()) || self.lease.subsec_nanos() != 0 {
            return invalid("object scan lease must be 1 to 86400 whole seconds");
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct Infrastructure {
    pub db_pool: crate::pool::PoolOptions,
    pub rate_limit: Option<aip_execution::rate_limit::Policy>,
    /// Operator-declared tenant, action, global and cost policies on top of `rate_limit` (SEC-12).
    pub rate_policies: Vec<crate::admission::RatePolicy>,
    /// Which credential kinds may call which routes (`auth.route_policies`, AUTH-05). Empty: no route is narrowed.
    pub route_policies: Vec<crate::route_policy::RoutePolicy>,
    pub mounts: Vec<crate::hosting::StaticMount>,
    pub file_mounts: Vec<crate::hosting::ManagedFileMount>,
    /// Explicit bounded browser multipart/form-data encoding for /files/put.
    pub multipart_file_ingress: bool,
    /// Explicit /rest aliases; empty preserves the former route namespace.
    pub rest_routes: Vec<crate::rest_transport::RestRoute>,
    pub objects: Option<ObjectStorage>,
    pub realtime: crate::realtime::RealTimeOptions,
    /// The Socket.IO-compatible endpoint (`/socket.io/`) of the FaceReview watch player. Off unless configured; it shares the
    /// realtime connection slots, so `realtime.max_connections` bounds it too.
    pub socketio: Option<crate::socketio::SocketIoOptions>,
    pub worker_launch: spike_v4_worker::WorkerLaunchConfig,
    pub messaging: bool,
    pub client_publish: bool,
    pub client_consume: bool,
    pub resource_limits: ResourceLimits,
    /// Worker pools by queue (JOB-12): the queues this instance serves and how many jobs each runs at once. `None` runs one pool over
    /// every queue with `resource_limits.jobs` slots.
    pub job_pools: Option<std::collections::BTreeMap<String, usize>>,
    pub object_transfer_lifetime: std::time::Duration,
    /// How often expired S3 reservations are checked against the store. Tests shorten it; production keeps the default.
    pub object_reconcile_interval: std::time::Duration,
    /// `None` (the default) never lists the bucket.
    pub object_scan: Option<ObjectScan>,
    pub rag: Option<Arc<aip_execution::rag::RagEngine>>,
    pub rag_client_index: bool,
    pub triggers: Arc<crate::triggers::Triggers>,
    /// Retry policy by job operation name. Jobs without an entry use `JobPolicy::default()`.
    pub job_policies: std::collections::HashMap<String, crate::triggers::JobPolicy>,
    /// Optional service-owned timing overrides; omission keeps the existing curve.
    pub job_backoffs: std::collections::HashMap<String, aip_execution::job_backoff::BackoffPolicy>,
    /// Content policy per managed-file bucket (RT-05). A bucket without an entry accepts any well-formed bytes as before.
    pub file_policies: std::collections::HashMap<String, aip_execution::file_policy::FilePolicy>,
    /// Quarantine and asynchronous scanning of the listed buckets (RT-05). `None`: every bucket behaves as before.
    pub file_scan: Option<aip_execution::file_scan::Quarantine>,
    /// User OAuth authorization-code links (HTTP-06). Its store is installed at startup (PostgreSQL here, MySQL by the service).
    pub user_oauth: Option<Arc<aip_execution::user_oauth::UserOAuth>>,
    /// Bearer token for `GET /metrics`. Without one the path is not served.
    pub metrics_token: Option<String>,
    /// Live source of the metrics token (SEC-10): when set it is read per request and replaces `metrics_token`'s value; a source with
    /// no answer refuses the request.
    pub metrics_token_source: Option<Arc<dyn Fn() -> Option<String> + Send + Sync>>,
    /// Membership answer of an adapter that does not use the PostgreSQL pool (MySQL), consulted before the tenant is bound.
    pub tenant_membership: Option<Arc<dyn crate::tenancy::Membership>>,
    /// Live source of the PostgreSQL URL (SEC-10): new pool connections use its current answer.
    pub db_url_source: Option<crate::pool::UrlSource>,
    /// Wakes data subscriptions after a commit; see [`DataChanges`].
    pub data_changes: DataChanges,
    pub otlp: Option<crate::otlp::OtlpConfig>,
    pub otlp_exporter: Option<Arc<crate::otlp::OtlpExporter>>,
    /// A non-PostgreSQL relational store. When set, the PostgreSQL pool is not used; requests the adapter cannot serve are
    /// refused with `WIRE.ADAPTER_UNSUPPORTED` instead of being emulated.
    pub relational: Option<Arc<dyn spike_v2_read::backend::RelationalBackend>>,
    /// Where a relational adapter counts the inbound limits (`rate_limit`, `rate_policies`); the PostgreSQL path uses its own pool.
    pub rate_store: Option<Arc<dyn aip_execution::rate_limit::RateStore>>,
    pub relational_jobs: Option<Arc<dyn crate::relational_jobs::RelationalJobs>>,
    /// Password login, signup and refresh under the `/auth/*` paths. Without one those paths do not exist.
    pub credential_auth: Option<Arc<dyn crate::credential_auth::CredentialAuth>>,
    pub mongo: Option<Arc<dyn spike_v4_worker::MongoCapability>>,
    pub redis: Option<Arc<dyn spike_v4_worker::RedisCapability>>,
    pub retention: Retention,
    /// Identity verification, consent, export and erase (SEC-13, SEC-14). The routes exist only when this is set.
    pub privacy: Option<Arc<crate::privacy::PrivacyRuntime>>,
    /// `operation stream` delivery: revocation re-check cadence, keepalive and the slow-reader bound.
    pub streams: crate::stream_transport::StreamOptions,
    /// Automatic tenant isolation (SEC-02). When set, the server refuses to start unless the row-level-security fence is installed and
    /// the database role cannot bypass it.
    pub tenancy: Option<Arc<crate::tenancy::TenancyRuntime>>,
    /// Operator rollout gates (OPS-11). Off unless configured; the server then requires the tables and a valid newest generation.
    pub rollout: Option<Arc<crate::rollout::Rollout>>,
    /// Operator-approved contract pairs for cross-version shared synchronous reads (OPS-01). Off unless configured.
    pub compatibility: Option<Arc<spike_v5_sdk::compatibility_manifest::CompatibilityAdmission>>,
    /// The encryption boundary (SEC-09): key source, data-key store, sealer, opener and blind index of this deployment. A deployment
    /// that declares encrypted fields serves only when this is set (PostgreSQL only).
    pub encryption: Option<Arc<aip_execution::encryption_boundary::EncryptionBoundary>>,
    /// How long a stopping server waits for in-flight requests and running jobs before it aborts them (FINAL-06).
    pub shutdown_grace: std::time::Duration,
    /// The drain signal of the server built from this value. Each server replaces it with its own at start, so cloning an
    /// `Infrastructure` never ties two servers together.
    pub drain: crate::shutdown::Drain,
}

impl Default for Infrastructure {
    fn default() -> Self {
        Self {
            db_pool: crate::pool::PoolOptions::default(),
            rate_limit: None,
            rate_policies: Vec::new(),
            route_policies: Vec::new(),
            mounts: Vec::new(),
            file_mounts: Vec::new(),
            multipart_file_ingress: false,
            rest_routes: Vec::new(),
            objects: None,
            realtime: crate::realtime::RealTimeOptions::default(),
            socketio: None,
            worker_launch: spike_v4_worker::WorkerLaunchConfig::default(),
            messaging: false,
            client_publish: false,
            client_consume: false,
            resource_limits: ResourceLimits::default(),
            job_pools: None,
            object_transfer_lifetime: std::time::Duration::from_secs(15 * 60),
            object_reconcile_interval: std::time::Duration::from_secs(60),
            object_scan: None,
            rag: None,
            rag_client_index: false,
            triggers: Arc::default(),
            job_policies: Default::default(),
            job_backoffs: Default::default(),
            file_policies: Default::default(),
            file_scan: None,
            user_oauth: None,
            metrics_token: None,
            metrics_token_source: None,
            tenant_membership: None,
            db_url_source: None,
            data_changes: DataChanges::default(),
            otlp: None,
            otlp_exporter: None,
            relational: None,
            rate_store: None,
            relational_jobs: None,
            credential_auth: None,
            mongo: None,
            redis: None,
            retention: Retention::default(),
            privacy: None,
            streams: Default::default(),
            tenancy: None,
            rollout: None,
            compatibility: None,
            encryption: None,
            shutdown_grace: crate::shutdown::DEFAULT_GRACE,
            drain: crate::shutdown::Drain::default(),
        }
    }
}

impl Infrastructure {
    pub fn catalog(&self) -> serde_json::Value {
        use serde_json::json;
        let backend = self.objects.as_ref().map(|store| match store {
            ObjectStorage::Local(_) => "local",
            ObjectStorage::S3(_) => "s3",
            ObjectStorage::GcsHmac(_) => "gcs_hmac",
        });
        let static_mounts: Vec<_> = self.mounts.iter().map(|mount| json!({"prefix":mount.prefix,"access":match mount.access {crate::hosting::MountAccess::Public=>"public", crate::hosting::MountAccess::Authenticated=>"authenticated"}})).collect();
        let file_mounts: Vec<_> =
            self.file_mounts.iter().map(|mount| json!({"prefix":mount.prefix,"bucket":mount.bucket,"access":"owner"})).collect();
        let mut catalog = json!({
            "version":"aip-infrastructure/1", "staticMounts":static_mounts, "fileMounts":file_mounts,
            "objects":{"backend":backend,"transferLifetimeMs":self.object_transfer_lifetime.as_millis()},
            "events":{"polling":true,"sse":self.realtime.enabled,"websocket":self.realtime.enabled,"dataSubscriptions":self.realtime.enabled,"maxConnections":self.resource_limits.realtime_capacity(self.realtime.max_connections)},
            "socketio":{"enabled":self.socketio.is_some()},
            "messages":{"enabled":self.messaging,"clientPublish":self.client_publish,"clientConsume":self.client_consume,"delivery":"at-least-once"},
            "readAdapters":{
                "mongo":{"configured":self.mongo.is_some(),"status":if self.mongo.is_some() {"ready"} else {"unavailable"}},
                "redis":{"configured":self.redis.is_some(),"status":if self.redis.is_some() {"ready"} else {"unavailable"}}
            },
            "limits":{"connections":self.resource_limits.connections,"workers":self.resource_limits.workers,"jobs":self.resource_limits.jobs,"uploads":self.resource_limits.uploads},
            "rag":{"enabled":self.rag.is_some(),"clientIndex":self.rag.is_some() && self.rag_client_index},
            "otlp":{"enabled":self.otlp.is_some()}
        });
        if self.multipart_file_ingress {
            catalog["multipartFileIngress"] = json!({"path":"/files/put","mediaType":"multipart/form-data","maxBodyBytes":crate::MAX_BODY,"maxFileBytes":crate::MAX_MANAGED_UPLOAD_BYTES,"parts":["bucket","file"]});
        }
        if !self.rest_routes.is_empty() {
            catalog["restRoutes"] = json!(self.rest_routes.iter().map(|route| json!({"method":route.method(),"mapping":route})).collect::<Vec<_>>());
        }
        catalog
    }

    pub fn validate(&self) -> std::io::Result<()> {
        self.db_pool.validate().map_err(|message| std::io::Error::new(std::io::ErrorKind::InvalidInput, message))?;
        if let Some(policy) = self.rate_limit {
            policy.validate().map_err(|message| std::io::Error::new(std::io::ErrorKind::InvalidInput, message))?;
        }
        crate::admission::validate_policies(&self.rate_policies).map_err(|message| std::io::Error::new(std::io::ErrorKind::InvalidInput, message))?;
        crate::route_policy::validate_policies(&self.route_policies)
            .map_err(|message| std::io::Error::new(std::io::ErrorKind::InvalidInput, message))?;
        crate::rest_transport::validate_routes(&self.rest_routes)
            .map_err(|message| std::io::Error::new(std::io::ErrorKind::InvalidInput, message))?;
        if !self.rest_routes.is_empty()
            && (self.mounts.iter().any(|mount| crate::rest_transport::overlaps_namespace(&mount.prefix))
                || self.file_mounts.iter().any(|mount| crate::rest_transport::overlaps_namespace(&mount.prefix)))
        {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "REST routes conflict with a mounted namespace"));
        }
        self.realtime.validate()?;
        self.streams.validate()?;
        if let Some(socketio) = &self.socketio {
            socketio.validate()?;
        }
        self.resource_limits.validate()?;
        self.retention.validate()?;
        if let Some(scan) = &self.object_scan {
            scan.validate()?;
        }
        if !(std::time::Duration::from_secs(1)..=std::time::Duration::from_secs(24 * 60 * 60)).contains(&self.object_transfer_lifetime) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid object transfer lifetime"));
        }
        for (index, mount) in self.mounts.iter().enumerate() {
            if self.mounts[..index].iter().any(|other| prefixes_overlap(&other.prefix, &mount.prefix))
                || [
                    "/session",
                    "/read",
                    "/apply",
                    "/status",
                    "/extension",
                    "/operation",
                    "/capabilities",
                    "/jobs",
                    "/files",
                    "/events",
                    "/objects",
                    "/messages",
                    "/rag",
                ]
                .iter()
                .any(|route| prefixes_overlap(&mount.prefix, route))
            {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "overlapping or reserved static mount"));
            }
        }
        for (index, mount) in self.file_mounts.iter().enumerate() {
            mount.validate()?;
            if self.file_mounts[..index].iter().any(|other| prefixes_overlap(&other.prefix, &mount.prefix))
                || self.mounts.iter().any(|other| prefixes_overlap(&other.prefix, &mount.prefix))
                || [
                    "/session",
                    "/read",
                    "/apply",
                    "/status",
                    "/extension",
                    "/operation",
                    "/capabilities",
                    "/jobs",
                    "/files",
                    "/events",
                    "/objects",
                    "/messages",
                    "/rag",
                ]
                .iter()
                .any(|route| prefixes_overlap(&mount.prefix, route))
            {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "overlapping or reserved managed file mount"));
            }
        }
        if let Some(otlp) = &self.otlp {
            otlp.validate()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod object_transfer_lifetime_tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn object_transfer_lifetime_has_a_bounded_default_and_valid_range() {
        let defaults = Infrastructure::default();
        assert_eq!(defaults.object_transfer_lifetime, Duration::from_secs(900));
        assert!(defaults.validate().is_ok());

        let mut config = defaults.clone();
        config.object_transfer_lifetime = Duration::from_millis(999);
        assert!(config.validate().is_err());
        config.object_transfer_lifetime = Duration::from_secs(1);
        assert!(config.validate().is_ok());
        config.object_transfer_lifetime = Duration::from_secs(24 * 60 * 60);
        assert!(config.validate().is_ok());
        config.object_transfer_lifetime += Duration::from_millis(1);
        assert!(config.validate().is_err());
    }
}

#[cfg(test)]
mod catalog_tests {
    use super::*;

    #[test]
    fn catalog_marks_unconfigured_optional_read_adapters_unavailable() {
        let catalog = Infrastructure::default().catalog();
        assert_eq!(catalog["readAdapters"]["mongo"], serde_json::json!({"configured":false,"status":"unavailable"}));
        assert_eq!(catalog["readAdapters"]["redis"], serde_json::json!({"configured":false,"status":"unavailable"}));
    }

    #[test]
    fn catalog_describes_runtime_choices_without_host_paths_or_environment() {
        let mut infrastructure = Infrastructure::default();
        infrastructure.worker_launch.environment.insert("PRIVATE_VALUE".into(), "do-not-publish".into());
        let catalog = infrastructure.catalog();
        assert_eq!(catalog["version"], "aip-infrastructure/1");
        assert_eq!(catalog["limits"]["connections"], 64);
        assert_eq!(catalog["objects"]["backend"], serde_json::Value::Null);
        assert!(!catalog.to_string().contains("do-not-publish"));
        infrastructure.realtime.enabled = false;
        assert_eq!(infrastructure.catalog()["events"]["sse"], false);
    }
}

#[cfg(test)]
mod admission_tests {
    use super::*;
    #[test]
    fn realtime_admission_leaves_a_connection_for_regular_requests() {
        let limits = ResourceLimits { connections: 3, ..Default::default() };
        assert_eq!(limits.realtime_capacity(32), 2);
        assert_eq!(limits.realtime_capacity(1), 1);
        assert_eq!(ResourceLimits { connections: 1, ..limits }.realtime_capacity(32), 0);
    }
}
