use crate::auth::Keyring;
use serde_json::Value;
use spike_v2_read::id_wire::IdWire;
use std::{io, net::SocketAddr, sync::Arc};
use tokio::{
    net::TcpListener,
    sync::oneshot,
    task::{JoinHandle, JoinSet},
};

pub use crate::cors::ServerOptions;
pub use spike_v4_worker::{Isolation as WorkerIsolation, Lang as WorkerLang, WorkerLaunchConfig, WorkerResourceLimits};

pub const MAX_CONNECTIONS: usize = 64;
pub const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
pub const DB_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
pub const DB_PREFLIGHT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// Paths the server owns. A schedule, webhook or mount may not take one; `aip service preflight` checks against this same list.
pub const RESERVED_ROUTES: &[&str] = &[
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
    "/rag",
    "/objects",
    "/messages",
    "/auth",
    "/health",
    "/ready",
    "/metrics",
];

#[derive(Clone)]
pub struct ReadExtensions {
    pub lang: WorkerLang,
    pub dir: std::path::PathBuf,
}

#[derive(Clone)]
pub struct DeploymentFence {
    pub(crate) schema: String,
    pub(crate) expected_digest: String,
}

impl DeploymentFence {
    pub fn new(schema: String, expected_digest: String) -> io::Result<Self> {
        let bytes = schema.as_bytes();
        if bytes.len() > 63
            || !bytes.starts_with(b"aip_")
            || !bytes.get(4).is_some_and(u8::is_ascii_lowercase)
            || !bytes[5..].iter().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_')
            || expected_digest.len() != 64
            || !expected_digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid deployment fence"));
        }
        Ok(Self { schema, expected_digest })
    }
}

fn rate_limiter_ddl(storage_schema: &str) -> String {
    format!(
        "CREATE SCHEMA IF NOT EXISTS {storage_schema}; {}",
        aip_execution::rate_limit::RateLimiter::ddl(storage_schema).expect("storage schema was validated")
    )
}

fn outbox_ddl(infra: &str) -> String {
    format!("CREATE SCHEMA IF NOT EXISTS {infra}; {}", crate::durable::outbox_dispatch_ddl(infra))
}

fn object_ledger_ddl(infra: &str) -> String {
    format!(
        "CREATE SCHEMA IF NOT EXISTS {infra}; {}",
        aip_execution::object_ledger::ObjectLedger::ddl(infra).expect("infrastructure schema was validated")
    )
}

fn audit_ddl(infra: &str) -> String {
    format!("CREATE SCHEMA IF NOT EXISTS {infra}; {}", spike_v3_write::audit_ddl(infra))
}

/// Runs an infrastructure installation. Even `CREATE ... IF NOT EXISTS` needs CREATE privileges, so a runtime role that
/// was deliberately denied them (O-22) would never start. If the statement is refused for privileges and `probe` already
/// exists, the objects were provisioned by `provision_infrastructure` under a migration role and the runtime proceeds.
async fn install_or_accept_provisioned(db: &tokio_postgres::Client, ddl: &str, probe: &str, what: &str) -> io::Result<()> {
    match db.batch_execute(ddl).await {
        Ok(()) => Ok(()),
        Err(error) if error.code() == Some(&tokio_postgres::error::SqlState::INSUFFICIENT_PRIVILEGE) => {
            // The installation may have been inside an explicit transaction that is now aborted.
            let _ = db.batch_execute("ROLLBACK").await;
            let exists = db.query_one("SELECT to_regclass($1) IS NOT NULL", &[&probe]).await.map(|row| row.get::<_, bool>(0)).unwrap_or(false);
            if exists {
                Ok(())
            } else {
                // InvalidInput: the service reports this class of startup error verbatim, and the sentence names no value.
                Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "{what} tables are missing and this database role may not create them; run `aip service provision` with the migration role"
                    ),
                ))
            }
        }
        Err(_) => Err(io::Error::other(format!("{what} installation failed"))),
    }
}

/// Creates the infrastructure schema and tables (rate limits, outbox dispatch, business audit) with the connection's
/// role, so the server can later run under a role that has no CREATE privileges. Idempotent.
pub async fn provision_infrastructure(db_url: &str, deployment_schema: &str) -> io::Result<()> {
    provision_infrastructure_with(db_url, deployment_schema, true).await
}

/// `file_scan_table: false` leaves the quarantine table (the one object here that lives in the deployment schema itself) out, for
/// callers that run right after `init`: the schema's recorded structure must still match until the operator opts into file scanning.
pub async fn provision_infrastructure_with(db_url: &str, deployment_schema: &str, file_scan_table: bool) -> io::Result<()> {
    let infra = aip_execution::infrastructure_schema(deployment_schema).map_err(|_| io::Error::other("invalid deployment schema"))?;
    let db = spike_v2_read::connect_owned_with_url(db_url).await.map_err(|_| io::Error::other("database unavailable"))?;
    let facts: Value =
        db.query_one(&format!("SELECT facts FROM {deployment_schema}.aip_migrate_meta WHERE singleton"), &[]).await.map_err(io::Error::other)?.get(0);
    let uuid_audit = facts["resources"].as_object().is_some_and(|rs| rs.values().any(|r| r["idKind"] == "uuid"));
    let audit =
        if uuid_audit { format!("CREATE SCHEMA IF NOT EXISTS {infra}; {}", spike_v3_write::audit_ddl_with_uuid(&infra)) } else { audit_ddl(&infra) };
    let encryption = aip_execution::encryption::DekStore::new(deployment_schema).map_err(|_| io::Error::other("invalid deployment schema"))?.ddl();
    let scan = if file_scan_table {
        aip_execution::files::Store::new(deployment_schema).map_err(|_| io::Error::other("invalid deployment schema"))?.scan_ddl()
    } else {
        String::new()
    };
    for (ddl, what) in [
        (rate_limiter_ddl(&infra), "rate limiter"),
        (outbox_ddl(&infra), "outbox relay"),
        (object_ledger_ddl(&infra), "object ledger"),
        (audit, "audit"),
        (encryption, "encryption metadata"),
        (aip_execution::effect_settlement::install_sql(&infra), "effect settlement"),
        (aip_execution::stream_effects::install_sql(&infra), "stream effects"),
        (aip_execution::model_usage::install_sql(&infra), "model usage"),
        (crate::user_oauth_store::ddl(&infra), "user oauth"),
        (scan, "file scan"),
    ] {
        if ddl.is_empty() {
            continue;
        }
        tokio::time::timeout(DB_PREFLIGHT_TIMEOUT, db.batch_execute(&ddl))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, format!("{what} provisioning timed out")))?
            .map_err(|_| io::Error::other(format!("{what} provisioning failed; this role needs CREATE on the database")))?;
    }
    Ok(())
}

pub(crate) struct Runtime {
    pub infrastructure: crate::infrastructure::Infrastructure,
    pub db_pool: Option<Arc<crate::pool::ConnectionPool>>,
    pub admission: Option<Arc<crate::admission::Admission>>,
    pub realtime_slots: tokio::sync::Semaphore,
    /// 인증 전 브라우저 WebSocket 핸드셰이크 전용 슬롯. 익명 연결이 인증된 연결의 `realtime_slots`를 점유하지 못하게 분리한다.
    pub realtime_preauth: tokio::sync::Semaphore,
    pub object_slots: tokio::sync::Semaphore,
    pub db_url: String,
    pub broker: Option<Arc<aip_execution::integrations::Broker>>,
    pub enable_file_uploads: bool,
    pub fault_injection: bool,
    pub extensions: Option<ReadExtensions>,
    pub write_extensions: bool,
    pub extension_slots: tokio::sync::Semaphore,
    /// Per-principal shares of the realtime, worker and upload slots (O-05).
    pub principal_slots: crate::slots::PrincipalSlotSet,
    pub options: ServerOptions,
    pub authenticator: Option<Arc<dyn crate::auth::Authenticator>>,
    pub deployment: Option<DeploymentFence>,
    pub otlp: Option<Arc<crate::otlp::OtlpExporter>>,
}

pub struct Server {
    pub address: SocketAddr,
    pub keys: Keyring,
    pub(crate) task: Option<JoinHandle<io::Result<()>>>,
    shutdown: Option<oneshot::Sender<()>>,
}

impl Server {
    pub async fn wait(&mut self) -> io::Result<()> {
        let result = match self.task.as_mut() {
            Some(task) => task.await.map_err(io::Error::other)?,
            None => return Ok(()),
        };
        self.task.take();
        result
    }

    pub async fn shutdown(mut self) -> io::Result<()> {
        if let Some(task) = self.task.take() {
            if let Some(shutdown) = self.shutdown.take() {
                let _ = shutdown.send(());
            }
            match task.await {
                Ok(result) => result,
                Err(e) if e.is_cancelled() => Ok(()),
                Err(e) => Err(io::Error::other(e)),
            }
        } else {
            Ok(())
        }
    }

    #[cfg(feature = "test-db")]
    pub(crate) fn detach(mut self) {
        self.task.take();
        self.shutdown.take();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

pub async fn listen_with_apply_contract(facts: Value, wire: IdWire, address: SocketAddr, db_url: String) -> io::Result<Server> {
    let fingerprint = facts["resources"].is_object().then(|| spike_v5_sdk::contract_fingerprint_with_apply(&facts, wire).into());
    listen_with_fingerprint(
        facts,
        wire,
        address,
        Runtime {
            infrastructure: crate::infrastructure::Infrastructure::default(),
            db_pool: None,
            admission: None,
            realtime_slots: tokio::sync::Semaphore::new(32),
            realtime_preauth: tokio::sync::Semaphore::new(32),
            object_slots: tokio::sync::Semaphore::new(4),
            db_url,
            broker: None,
            enable_file_uploads: false,
            fault_injection: false,
            extensions: None,
            write_extensions: false,
            extension_slots: tokio::sync::Semaphore::new(4),
            principal_slots: crate::slots::PrincipalSlotSet::unlimited(),
            options: ServerOptions::default(),
            authenticator: None,
            deployment: None,
            otlp: None,
        },
        fingerprint,
    )
    .await
}

/// The start-time refusals that need nothing but the configured infrastructure and the definition's facts, in the order the server
/// applies them, each with the configuration section it belongs to. `listen` stops at the first; `aip service preflight` reports all of
/// them, so the two cannot disagree about what a start refuses. Checks that need a running runtime (authentication, workers, a pool)
/// stay in `listen`.
pub fn static_infrastructure_problems(
    infrastructure: &crate::infrastructure::Infrastructure,
    facts: &Value,
    wire: IdWire,
) -> Vec<(&'static str, String)> {
    let mut problems = Vec::new();
    if infrastructure.multipart_file_ingress && !spike_v1_fixture::jobs::job_holds_domain(facts, "files.") {
        problems.push(("config.multipart_file_ingress","multipart_file_ingress requires a declared managed files bucket".to_owned()));
    }
    if let Err(message) = crate::rest_transport::validate_facts(&infrastructure.rest_routes, facts) {
        problems.push(("config.rest_routes", message.to_owned()));
    }
    if !infrastructure.rest_routes.is_empty() {
        if infrastructure.mounts.iter().any(|mount| crate::rest_transport::overlaps_namespace(&mount.prefix))
            || infrastructure.file_mounts.iter().any(|mount| crate::rest_transport::overlaps_namespace(&mount.prefix))
            || infrastructure.triggers.webhooks.iter().any(|hook| crate::rest_transport::overlaps_namespace(&hook.path))
        {
            problems.push(("config.rest_routes", "REST routes conflict with an existing mount or webhook namespace".to_owned()));
        }
        if infrastructure.relational.is_some() && infrastructure.rest_routes.iter().any(|route| route.method() == "GET") {
            problems.push(("config.rest_routes", "REST native keyed read is not supported by this relational adapter".to_owned()));
        }
    }
    if !infrastructure.triggers.is_empty() {
        if !infrastructure.triggers.messages.is_empty() && !infrastructure.messaging {
            problems.push(("config.triggers", "message handlers require messaging to be enabled".to_owned()));
        }
        let mut reserved: Vec<&str> = RESERVED_ROUTES.to_vec();
        reserved.extend(infrastructure.mounts.iter().map(|mount| mount.prefix.as_str()));
        reserved.extend(infrastructure.file_mounts.iter().map(|mount| mount.prefix.as_str()));
        if let Err(message) = infrastructure.triggers.validate(facts, wire, &reserved) {
            problems.push(("config.triggers", message.to_string()));
        }
    }
    if let Err(message) = crate::triggers::validate_job_policies(&infrastructure.job_policies, facts) {
        problems.push(("config.job_policies", message.to_string()));
    }
    for (bucket, policy) in &infrastructure.file_policies {
        // A policy for a bucket no job declares would silently protect nothing; refuse the typo instead.
        if let Err(message) = policy.validate() {
            problems.push(("config.file_policies", message.to_string()));
        }
        if bucket != &policy.bucket || !crate::durable::bucket_declared(facts, bucket) {
            problems.push(("config.file_policies", "file policy bucket must be a declared `files` bucket".to_owned()));
        }
    }
    if let Some(scan) = &infrastructure.file_scan {
        // A quarantined bucket that no job declares would silently quarantine nothing; refuse the typo instead.
        if scan.buckets.is_empty() || scan.buckets.iter().any(|bucket| !crate::durable::bucket_declared(facts, bucket)) {
            problems.push(("config.file_scan", "file_scan buckets must be declared `files` buckets".to_owned()));
        }
        if let Some(message) = scan.settings.problem() {
            problems.push(("config.file_scan", message.to_string()));
        }
    }
    problems
}

pub(crate) async fn listen_with_fingerprint(
    facts: Value,
    wire: IdWire,
    address: SocketAddr,
    mut runtime: Runtime,
    fingerprint: Option<Arc<str>>,
) -> io::Result<Server> {
    if runtime.infrastructure.multipart_file_ingress
        && (runtime.authenticator.is_none() || (runtime.infrastructure.relational_jobs.is_none()
            && (!runtime.enable_file_uploads || runtime.deployment.is_none() || runtime.extensions.is_none()))) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput,"multipart_file_ingress requires the existing authenticated managed upload runtime"));
    }
    // A process-local key map does not establish deployment key readiness, scope isolation, writer fencing, or journal safety.
    // Only the product boundary built from the operator's key source (`Infrastructure::encryption`) opens a deployment that
    // declares encrypted fields, and only on PostgreSQL; every other constructor still refuses.
    if crate::encryption::needs_crypto(&facts) && (runtime.infrastructure.encryption.is_none() || runtime.infrastructure.relational.is_some()) {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "field encryption storage is not enabled in this runtime"));
    }
    if !address.ip().is_loopback() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "prototype server requires loopback"));
    }
    if let Some(otlp_cfg) = &runtime.infrastructure.otlp {
        let exporter = crate::otlp::OtlpExporter::start(otlp_cfg.clone())?;
        runtime.infrastructure.otlp_exporter = Some(exporter.clone());
        if let Some(jobs) = &runtime.infrastructure.relational_jobs {
            jobs.install_otlp(exporter.clone());
        }
        runtime.otlp = Some(exporter);
    }
    if let Some(extensions) = &runtime.extensions {
        runtime.infrastructure.worker_launch.probe(extensions.lang, &extensions.dir).await?;
    }
    if !runtime.infrastructure.triggers.is_empty() {
        // A relational adapter keeps its jobs in the adapter's own database and runs the schedule and outbox loops itself.
        let relational_jobs = runtime.infrastructure.relational_jobs.is_some();
        let ready = if relational_jobs {
            runtime.authenticator.is_some() && runtime.extensions.is_some()
        } else {
            runtime.authenticator.is_some() && runtime.deployment.is_some() && runtime.extensions.is_some() && crate::durable::enabled(&facts)
        };
        if !ready {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "schedules and webhooks require durable jobs, workers and authentication"));
        }
    }
    // Everything that depends only on the configured infrastructure and the definition: `aip service preflight` asks the same function.
    if let Some((_, message)) = static_infrastructure_problems(&runtime.infrastructure, &facts, wire).into_iter().next() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, message));
    }
    if runtime.db_pool.is_none() && runtime.infrastructure.relational.is_none() {
        let pool = match runtime.infrastructure.db_url_source.clone() {
            Some(source) => crate::pool::ConnectionPool::with_url_source(runtime.db_url.clone(), runtime.infrastructure.db_pool, source),
            None => crate::pool::ConnectionPool::new(runtime.db_url.clone(), runtime.infrastructure.db_pool),
        }
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid database pool options"))?;
        runtime.db_pool = Some(Arc::new(pool));
    }
    if let (Some(authenticator), Some(pool)) = (&runtime.authenticator, &runtime.db_pool) {
        authenticator.use_pool(pool.clone());
    }
    if let (true, Some(boundary)) = (crate::encryption::needs_crypto(&facts), runtime.infrastructure.encryption.clone()) {
        let pool =
            runtime.db_pool.as_ref().ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "field encryption requires the PostgreSQL pool"))?;
        let infra = boundary.store.infrastructure_schema().to_owned();
        tokio::time::timeout(DB_PREFLIGHT_TIMEOUT, async {
            let db = pool.acquire().await.map_err(|_| io::Error::other("encryption metadata database unavailable"))?;
            install_or_accept_provisioned(&db, &boundary.store.ddl(), &format!("{infra}.aip_encryption_deks"), "encryption metadata").await?;
            boundary.verify_ready(&db).await.map_err(|error| {
                use aip_execution::encryption_boundary::BoundaryError;
                match error {
                    BoundaryError::MissingKeks(ids) => io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("stored data keys are wrapped under key ids this deployment's key source does not supply: {}", ids.join(", ")),
                    ),
                    BoundaryError::WrongKeks(ids) => io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("stored data keys wrapped under these key ids do not unwrap with the supplied key material: {}", ids.join(", ")),
                    ),
                    BoundaryError::NotProvisioned => io::Error::new(io::ErrorKind::InvalidInput, "encryption metadata tables are missing"),
                    _ => io::Error::other("encryption readiness check failed"),
                }
            })?;
            db.release().await.map_err(|_| io::Error::other("encryption readiness connection reset failed"))?;
            Ok::<_, io::Error>(())
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "encryption readiness check timed out"))??;
        crate::encryption::set_boundary(Some(boundary));
    }
    // The quarantine table of RT-05. Provisioned like the other additive tables: created when the role may, otherwise it must exist.
    // A relational adapter brings its own store and has already checked its table.
    if let Some(scan) = runtime.infrastructure.file_scan.as_ref().filter(|scan| scan.store.is_none()) {
        let (Some(pool), Some(deployment)) = (&runtime.db_pool, &runtime.deployment) else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "file_scan requires deployment fencing and the PostgreSQL pool"));
        };
        let _ = scan;
        let files = aip_execution::files::Store::new(&deployment.schema).map_err(|_| io::Error::other("invalid deployment schema"))?;
        tokio::time::timeout(DB_PREFLIGHT_TIMEOUT, async {
            let db = pool.acquire().await.map_err(|_| io::Error::other("file scan database unavailable"))?;
            install_or_accept_provisioned(&db, &files.scan_ddl(), &format!("{}.{}", deployment.schema, aip_execution::file_scan::TABLE), "file scan")
                .await?;
            db.release().await.map_err(|_| io::Error::other("file scan connection reset failed"))?;
            Ok::<_, io::Error>(())
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "file scan installation timed out"))??;
    }
    // A relational adapter's admission is built with its own store before this point.
    if runtime.infrastructure.relational.is_none()
        && (runtime.infrastructure.rate_limit.is_some() || !runtime.infrastructure.rate_policies.is_empty())
    {
        if runtime.authenticator.is_none() || runtime.deployment.is_none() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "rate limiting requires durable authentication and deployment fencing"));
        }
        let schema = &runtime.deployment.as_ref().expect("deployment checked").schema;
        let storage_schema = aip_execution::infrastructure_schema(schema).map_err(|_| io::Error::other("invalid deployment schema"))?;
        let limiter = aip_execution::rate_limit::RateLimiter::new(&storage_schema)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid rate limiter schema"))?;
        let pool = runtime.db_pool.as_ref().expect("pool initialized");
        let store = Arc::new(crate::admission::PgRateStore::new(pool.clone(), limiter.clone()));
        let admission = crate::admission::Admission::new(store, runtime.infrastructure.rate_limit, runtime.infrastructure.rate_policies.clone())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid rate limiter policy"))?;
        let install = tokio::time::timeout(DB_PREFLIGHT_TIMEOUT, async {
            let db = pool.acquire().await.map_err(|_| io::Error::other("rate limiter database unavailable"))?;
            install_or_accept_provisioned(&db, &rate_limiter_ddl(&storage_schema), &format!("{storage_schema}.aip_rate_limits"), "rate limiter")
                .await?;
            // A table provisioned before the sliding window lacks its columns; a role that may not alter it must be provisioned again.
            if !limiter.storage_is_current(&*db).await {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "rate limiter table predates the sliding window; run `aip service provision` with the migration role",
                ));
            }
            db.release().await.map_err(|_| io::Error::other("rate limiter connection reset failed"))?;
            Ok::<_, io::Error>(())
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "rate limiter installation timed out"))?;
        install?;
        runtime.admission = Some(Arc::new(admission));
    }
    // Outbound rate limits of HTTP integrations (HTTP-11) count in the same database, so every instance shares them. Refuse to
    // serve with a declared limit that nothing can enforce instead of sending unlimited.
    if let Some(broker) = runtime.broker.as_ref().filter(|broker| broker.has_egress_limits()) {
        let (Some(deployment), Some(pool)) = (&runtime.deployment, &runtime.db_pool) else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "integration rate limits require deployment fencing and the PostgreSQL pool"));
        };
        let storage_schema = aip_execution::infrastructure_schema(&deployment.schema).map_err(|_| io::Error::other("invalid deployment schema"))?;
        let limiter = crate::egress::PgEgressLimiter::new(pool.clone(), &storage_schema)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid rate limiter schema"))?;
        tokio::time::timeout(DB_PREFLIGHT_TIMEOUT, async {
            let db = pool.acquire().await.map_err(|_| io::Error::other("rate limiter database unavailable"))?;
            install_or_accept_provisioned(&db, &rate_limiter_ddl(&storage_schema), &format!("{storage_schema}.aip_rate_limits"), "rate limiter")
                .await?;
            db.release().await.map_err(|_| io::Error::other("rate limiter connection reset failed"))
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "rate limiter installation timed out"))??;
        broker.install_egress_limiter(Arc::new(limiter));
    }
    // User OAuth links (HTTP-06): an integration that calls with the caller's own token needs the service and its storage. Refuse to
    // serve without them rather than call the provider with no credential or with another one.
    if let Some(service) = runtime.infrastructure.user_oauth.clone() {
        if !service.has_store() {
            let (Some(deployment), Some(pool)) = (&runtime.deployment, &runtime.db_pool) else {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "user OAuth requires deployment fencing and the PostgreSQL pool"));
            };
            let infra = aip_execution::infrastructure_schema(&deployment.schema).map_err(|_| io::Error::other("invalid deployment schema"))?;
            let store = crate::user_oauth_store::PgUserOAuthStore::new(pool.clone(), &infra)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid user OAuth schema"))?;
            tokio::time::timeout(DB_PREFLIGHT_TIMEOUT, async {
                let db = pool.acquire().await.map_err(|_| io::Error::other("user OAuth database unavailable"))?;
                install_or_accept_provisioned(&db, &crate::user_oauth_store::ddl(&infra), &format!("{infra}.aip_oauth_links"), "user OAuth").await?;
                db.release().await.map_err(|_| io::Error::other("user OAuth connection reset failed"))
            })
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "user OAuth installation timed out"))??;
            service.install_store(Arc::new(store));
        }
        if let Some(broker) = runtime.broker.as_ref() {
            if broker.user_oauth_providers().iter().any(|name| !service.knows(name)) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "an integration names a user OAuth provider that is not configured"));
            }
            broker.install_user_oauth(service);
        }
    } else if runtime.broker.as_ref().is_some_and(|broker| broker.has_user_oauth_endpoints()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "an integration uses user OAuth but no user_oauth providers are configured"));
    }
    if !runtime.infrastructure.triggers.outbox.is_empty() && runtime.infrastructure.relational_jobs.is_none() {
        let schema = &runtime.deployment.as_ref().expect("triggers require deployment").schema;
        let infra = aip_execution::infrastructure_schema(schema).map_err(|_| io::Error::other("invalid deployment schema"))?;
        let pool = runtime.db_pool.as_ref().expect("pool initialized");
        tokio::time::timeout(DB_PREFLIGHT_TIMEOUT, async {
            let db = pool.acquire().await.map_err(|_| io::Error::other("outbox relay database unavailable"))?;
            install_or_accept_provisioned(&db, &outbox_ddl(&infra), &format!("{infra}.aip_outbox_dispatch"), "outbox relay").await?;
            db.release().await.map_err(|_| io::Error::other("outbox relay connection reset failed"))
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "outbox relay installation timed out"))??;
    }
    if matches!(runtime.infrastructure.objects, Some(crate::infrastructure::ObjectStorage::S3(_) | crate::infrastructure::ObjectStorage::GcsHmac(_)))
    {
        let deployment = runtime
            .deployment
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "S3 object storage requires deployment fencing"))?;
        let infra = aip_execution::infrastructure_schema(&deployment.schema).map_err(|_| io::Error::other("invalid deployment schema"))?;
        let pool = runtime.db_pool.as_ref().expect("pool initialized");
        tokio::time::timeout(DB_PREFLIGHT_TIMEOUT, async {
            let db = pool.acquire().await.map_err(|_| io::Error::other("object ledger database unavailable"))?;
            // The owner-seed marker is the newest object of the ledger DDL: a database provisioned before it existed
            // must be provisioned again, not accepted on the strength of the older owner table.
            install_or_accept_provisioned(&db, &object_ledger_ddl(&infra), &format!("{infra}.aip_object_owner_seed"), "object ledger").await?;
            db.release().await.map_err(|_| io::Error::other("object ledger connection reset failed"))
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "object ledger installation timed out"))??;
    }
    if let Some(deployment) = &runtime.deployment {
        // 배포된 서비스의 전이는 모두 업무 감사 행을 남긴다. 기존 배포 schema를 바꾸지 않도록 infra schema에 둔다.
        let infra = aip_execution::infrastructure_schema(&deployment.schema).map_err(|_| io::Error::other("invalid deployment schema"))?;
        let pool = runtime.db_pool.as_ref().expect("pool initialized");
        tokio::time::timeout(DB_PREFLIGHT_TIMEOUT, async {
            let db = pool.acquire().await.map_err(|_| io::Error::other("audit database unavailable"))?;
            let audit = if facts["resources"].as_object().is_some_and(|rs| rs.values().any(|r| r["idKind"] == "uuid")) {
                format!("CREATE SCHEMA IF NOT EXISTS {infra}; {}", spike_v3_write::audit_ddl_with_uuid(&infra))
            } else {
                audit_ddl(&infra)
            };
            install_or_accept_provisioned(&db, &audit, &format!("{infra}.aip_audit"), "audit").await?;
            // SEC-11: every audit row names its trace. A table that a migration role provisioned before the trace column existed
            // cannot be used by a runtime role that may not alter it, and writing without the column would silently drop the
            // correlation, so the server refuses to start instead.
            let columns: i64 = db
                .query_one(
                    "SELECT count(*) FROM pg_catalog.pg_attribute WHERE attrelid=$1::text::regclass AND attname IN ('trace_id','operator') AND NOT attisdropped",
                    &[&format!("{infra}.aip_audit")],
                )
                .await
                .map_err(io::Error::other)?
                .get(0);
            if columns != 2 {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "the audit table lacks its trace columns and this database role may not alter it; run `aip service provision` with the migration role"));
            }
            if facts["resources"].as_object().is_some_and(|rs|rs.values().any(|r|r["idKind"]=="uuid")) {
                let text:bool=db.query_one("SELECT a.atttypid='pg_catalog.text'::regtype FROM pg_catalog.pg_attribute a WHERE a.attrelid=$1::text::regclass AND a.attname='target_id'",&[&format!("{infra}.aip_audit")]).await.map_err(io::Error::other)?.get(0);
                if !text{return Err(io::Error::new(io::ErrorKind::InvalidInput,"UUID audit requires service provision with the migration role"));}
            }
            db.release().await.map_err(|_| io::Error::other("audit connection reset failed"))
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "audit installation timed out"))??;
        spike_v3_write::set_audit_table(Some(format!("{infra}.aip_audit"))).map_err(io::Error::other)?;
        // SEC-07: delegation is opt-in. The operator creates the tables (`aip service delegation enable`); the server never does,
        // so a deployment without them behaves exactly as before and a request naming a subject is refused.
        let pool = runtime.db_pool.as_ref().expect("pool initialized");
        let tables = tokio::time::timeout(DB_PREFLIGHT_TIMEOUT, async {
            let db = pool.acquire().await.map_err(|_| io::Error::other("delegation database unavailable"))?;
            let present: bool = db
                .query_one("SELECT to_regclass($1) IS NOT NULL AND to_regclass($2) IS NOT NULL", &[&format!("{infra}.aip_delegations"), &format!("{infra}.aip_delegation_required")])
                .await
                .map_err(io::Error::other)?
                .get(0);
            let owner_table: bool = db
                .query_one("SELECT to_regclass($1) IS NOT NULL", &[&format!("{infra}.aip_delegation_owner")])
                .await
                .map_err(io::Error::other)?
                .get(0);
            if present {
                let columns: i64 = db
                    .query_one(
                        "SELECT count(*) FROM pg_catalog.pg_attribute WHERE attrelid=$1::text::regclass AND attname IN ('subject_id','delegation_id') AND NOT attisdropped",
                        &[&format!("{infra}.aip_audit")],
                    )
                    .await
                    .map_err(io::Error::other)?
                    .get(0);
                if columns != 2 {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, "delegation tables exist but the audit table lacks its columns; run `aip service delegation enable`"));
                }
            }
            db.release().await.map_err(|_| io::Error::other("delegation connection reset failed"))?;
            Ok::<(bool, bool), io::Error>((present, owner_table))
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "delegation check timed out"))??;
        let (tables, owner_table) = tables;
        spike_v3_write::delegation::set_delegation_tables(tables.then(|| spike_v3_write::delegation::DelegationTables {
            grants: format!("{infra}.aip_delegations"),
            required: format!("{infra}.aip_delegation_required"),
            owner: owner_table.then(|| format!("{infra}.aip_delegation_owner")),
        }))
        .map_err(io::Error::other)?;
    } else {
        // 같은 process에서 먼저 뜬 배포 서버의 감사 테이블을 배포 없는 서버가 물려받지 않게 한다.
        spike_v3_write::set_audit_table(None).map_err(io::Error::other)?;
        spike_v3_write::delegation::set_delegation_tables(None).map_err(io::Error::other)?;
    }
    let outbound_streams = facts["operations"].as_object().into_iter().flatten().any(|(_, operation)| {
        operation["kind"] == "stream"
            && operation["access"]
                .as_object()
                .is_some_and(|access| access.keys().any(|capability| capability.starts_with("http.") || capability.starts_with("model.")))
    });
    if outbound_streams {
        let deployment = runtime
            .deployment
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "outbound streams require deployment fencing for their effect journal"))?;
        let infra = aip_execution::infrastructure_schema(&deployment.schema).map_err(|_| io::Error::other("invalid deployment schema"))?;
        let pool = runtime.db_pool.as_ref().expect("pool initialized");
        tokio::time::timeout(DB_PREFLIGHT_TIMEOUT, async {
            let db = pool.acquire().await.map_err(|_| io::Error::other("stream journal database unavailable"))?;
            install_or_accept_provisioned(
                &db,
                &aip_execution::stream_effects::install_sql(&infra),
                &format!("{infra}.aip_stream_effects"),
                "stream effects",
            )
            .await?;
            install_or_accept_provisioned(&db, &aip_execution::model_usage::install_sql(&infra), &format!("{infra}.aip_model_usage"), "model usage")
                .await?;
            db.release().await.map_err(|_| io::Error::other("stream journal connection reset failed"))
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "stream journal installation timed out"))??;
    }
    // A server without privacy must not inherit the consent requirements of an earlier server in the same process.
    spike_v3_write::consent_gate::set_consent_tables(None).map_err(io::Error::other)?;
    if let (Some(_), Some(deployment)) = (&runtime.infrastructure.privacy, &runtime.deployment) {
        let infra = aip_execution::infrastructure_schema(&deployment.schema).map_err(|_| io::Error::other("invalid deployment schema"))?;
        let pool = runtime.db_pool.as_ref().expect("pool initialized");
        let present = tokio::time::timeout(DB_PREFLIGHT_TIMEOUT, async {
            let db = pool.acquire().await.map_err(|_| io::Error::other("privacy database unavailable"))?;
            let present: bool = db
                .query_one(
                    "SELECT to_regclass($1) IS NOT NULL AND to_regclass($2) IS NOT NULL AND to_regclass($3) IS NOT NULL",
                    &[
                        &format!("{infra}.aip_verification_challenges"),
                        &format!("{infra}.aip_erase_targets"),
                        &format!("{infra}.aip_consent_required"),
                    ],
                )
                .await
                .map_err(io::Error::other)?
                .get(0);
            // The erase functions arrived after the tables; a database enabled by an earlier build must run `enable` again.
            let present = present
                && crate::privacy::erase_functions_installed(&*db, &infra).await.map_err(|_| io::Error::other("privacy function check failed"))?;
            db.release().await.map_err(|_| io::Error::other("privacy connection reset failed"))?;
            Ok::<bool, io::Error>(present)
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "privacy check timed out"))??;
        if !present {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "privacy is configured but its tables are missing; run `aip service privacy enable`",
            ));
        }
        spike_v3_write::consent_gate::set_consent_tables(Some(spike_v3_write::consent_gate::ConsentTables {
            required: format!("{infra}.aip_consent_required"),
            events: format!("{infra}.aip_consent_events"),
        }))
        .map_err(io::Error::other)?;
    }
    if runtime.infrastructure.tenancy.is_none() {
        for principal in runtime.infrastructure.triggers.principals() {
            crate::tenancy::trigger_tenant(None, principal.tenant.as_deref())
                .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, format!("trigger of `{}`: {message}", principal.subject)))?;
        }
    }
    if let Some(tenancy) = runtime.infrastructure.tenancy.clone() {
        let infra = &runtime.infrastructure;
        // Every route that would run outside the fence is refused at start, not at the first request.
        let outside = [
            // A relational adapter brings its own fence and its own membership answer, checked by the adapter before it listens.
            (infra.relational.is_some() && infra.tenant_membership.is_none(), "a non-PostgreSQL adapter without its own tenant fence"),
            (infra.mongo.is_some() || infra.redis.is_some(), "Mongo/Redis capabilities"),
        ];
        if let Some((_, what)) = outside.iter().find(|(on, _)| *on) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("tenancy is configured but {what} would run outside the tenant fence")));
        }
        // A trigger has no request header: the tenant it acts for is its configuration, and a firing runs inside that tenant's fence.
        for principal in infra.triggers.principals() {
            crate::tenancy::trigger_tenant(Some(tenancy.model.root_kind()), principal.tenant.as_deref())
                .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, format!("trigger of `{}`: {message}", principal.subject)))?;
        }
        if infra.relational.is_none() {
            let pool = runtime.db_pool.as_ref().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "tenancy requires the PostgreSQL pool"))?;
            let schema = tenancy.schema.clone();
            let verified = tokio::time::timeout(DB_PREFLIGHT_TIMEOUT, async {
                let db = pool.acquire().await.map_err(|_| io::Error::other("tenancy database unavailable"))?;
                let verified = tenancy.model.verify(&db, &schema).await;
                db.release().await.map_err(|_| io::Error::other("tenancy connection reset failed"))?;
                Ok::<_, io::Error>(verified)
            })
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "tenancy check timed out"))??;
            verified.map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
        }
    }
    if let Some(rollout) = runtime.infrastructure.rollout.clone() {
        if let Some(store) = rollout.store_handle() {
            // A relational adapter reads its generations through its own store; the PostgreSQL pool is not involved.
            tokio::time::timeout(DB_PREFLIGHT_TIMEOUT, rollout.load_store_at_startup(&*store))
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "rollout check timed out"))??;
        } else {
            if runtime.infrastructure.relational.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "rollout gates on a non-PostgreSQL adapter need that adapter's rollout store",
                ));
            }
            let pool =
                runtime.db_pool.as_ref().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "rollout gates require the PostgreSQL pool"))?;
            tokio::time::timeout(DB_PREFLIGHT_TIMEOUT, async {
                let db = pool.acquire().await.map_err(|_| io::Error::other("rollout database unavailable"))?;
                let loaded = rollout.load_at_startup(&db).await;
                let _ = db.release().await;
                loaded
            })
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "rollout check timed out"))??;
        }
    }
    // JOB-12: a pool for a queue nothing declares, or caps beyond the instance bound, is a configuration mistake and stops the start.
    crate::job_pools::plan(&facts, runtime.infrastructure.job_pools.as_ref(), runtime.infrastructure.resource_limits.jobs)
        .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
    let listener = TcpListener::bind(address).await?;
    let address = listener.local_addr()?;
    // Each server owns its drain signal, so two servers built from clones of one `Infrastructure` never stop together.
    runtime.infrastructure.drain = crate::shutdown::Drain::default();
    let drain = runtime.infrastructure.drain.clone();
    let grace = runtime.infrastructure.shutdown_grace.min(crate::shutdown::MAX_GRACE);
    let facts = Arc::new(facts);
    let runtime = Arc::new(runtime);
    let keys = Keyring::generate();
    let request_keys = keys.clone();
    let (shutdown, mut stop) = oneshot::channel();
    let task = tokio::spawn(async move {
        let mut requests = JoinSet::new();
        let mut background = JoinSet::new();
        // The loops that claim and run jobs. They are the only background tasks a drain waits for.
        let mut job_loops = JoinSet::new();
        if let Some(jobs) = &runtime.infrastructure.relational_jobs {
            if jobs.drains() {
                job_loops.spawn(jobs.clone().supervise());
            } else {
                background.spawn(jobs.clone().supervise());
            }
        }
        if crate::durable::enabled(&facts) && runtime.authenticator.is_some() && runtime.deployment.is_some() {
            job_loops.spawn(crate::durable::supervisor(runtime.clone(), facts.clone(), wire));
        }
        if runtime.infrastructure.privacy.is_some() && runtime.deployment.is_some() {
            background.spawn(crate::privacy::supervise(runtime.clone()));
        }
        if runtime.infrastructure.rollout.is_some() {
            background.spawn(crate::rollout::supervise(runtime.clone()));
        }
        if matches!(
            runtime.infrastructure.objects,
            Some(crate::infrastructure::ObjectStorage::S3(_) | crate::infrastructure::ObjectStorage::GcsHmac(_))
        ) {
            background.spawn(crate::object_transport::reconcile_loop(runtime.clone()));
        }
        if let Some(scan) = &runtime.infrastructure.file_scan {
            let store = scan.store.clone().or_else(|| {
                let (pool, deployment) = (runtime.db_pool.as_ref()?, runtime.deployment.as_ref()?);
                let store = crate::file_scan_store::PgFileScanStore::new(pool.clone(), &deployment.schema).ok()?;
                Some(Arc::new(store) as Arc<dyn aip_execution::file_scan::ScanStore>)
            });
            if let Some(store) = store {
                background.spawn(aip_execution::file_scan::run(
                    store,
                    scan.scanner.clone(),
                    scan.settings.clone(),
                    crate::metrics::file_scan_observer(),
                ));
            }
        }
        let connections = Arc::new(tokio::sync::Semaphore::new(runtime.infrastructure.resource_limits.connections));
        let mut stop_open = true;
        let result = loop {
            tokio::select! {
                signal=&mut stop, if stop_open => {
                    if signal.is_ok() { break Ok(()); }
                    // Legacy test wrappers detach; losing their sender doesn't stop them.
                    stop_open=false;
                }
                connection=listener.accept()=> match connection {
                    Ok((sock,_))=>{
                        spawn_connection(&mut requests, &connections, sock, &facts, &request_keys, &fingerprint, wire, &runtime, &drain);
                    }
                    Err(e)=>{
                        // EMFILE·ECONNABORTED 같은 일시 오류가 진행 중인 요청과 listener 전체를 내리면 한 연결 폭주로 서비스가 멈춘다.
                        crate::log_line!("{{\"event\":\"accept_failed\",\"kind\":\"{:?}\"}}", e.kind());
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    }
                },
                Some(result)=background.join_next(), if !background.is_empty()=> {
                    // Background loops are intended to live for the server lifetime.
                    // Do not keep reporting a healthy listener after a supervisor has died.
                    let reason = if result.is_err() { "background task failed" } else { "background task exited unexpectedly" };
                    crate::log_line!("{}", serde_json::json!({"event":"background_task_failed","reason":reason}));
                    break Err(io::Error::other(reason));
                }
                Some(result)=job_loops.join_next(), if !job_loops.is_empty()=> {
                    let reason = if result.is_err() { "job supervisor failed" } else { "job supervisor exited unexpectedly" };
                    crate::log_line!("{}", serde_json::json!({"event":"background_task_failed","reason":reason}));
                    break Err(io::Error::other(reason));
                }
                Some(result)=requests.join_next(), if !requests.is_empty()=> {
                    // 요청 하나의 panic이 다른 연결과 listener 전체를 내리지 않게 한다. 취소는 종료 중에만 생긴다.
                    if let Err(e)=result {
                        if !e.is_panic() {break Err(io::Error::other(e));}
                        crate::log_line!("{{\"event\":\"request_panicked\"}}");
                    }
                }
            }
        };
        // FINAL-06 drain. Order matters: not-ready and the stream close first, so a balancer and a client move away; then the listener,
        // after taking what the kernel already queued; then the claim stop. In-flight work gets the bounded grace.
        let started = tokio::time::Instant::now();
        drain.begin();
        if let Some(jobs) = &runtime.infrastructure.relational_jobs {
            jobs.begin_drain();
        }
        while let Ok(Ok((sock, _))) = tokio::time::timeout(std::time::Duration::ZERO, listener.accept()).await {
            spawn_connection(&mut requests, &connections, sock, &facts, &request_keys, &fingerprint, wire, &runtime, &drain);
        }
        drop(listener);
        crate::log_line!(
            "{}",
            serde_json::json!({"event":"shutdown_draining","requests":requests.len(),"jobLoops":job_loops.len(),"graceMs":grace.as_millis() as u64})
        );
        let settled = tokio::time::timeout(grace, async {
            while requests.join_next().await.is_some() {}
            while job_loops.join_next().await.is_some() {}
        })
        .await
        .is_ok();
        let (aborted_requests, aborted_job_loops) = (requests.len(), job_loops.len());
        // Whatever is left is aborted. A job aborted here keeps its lease and journal: it resumes by takeover once the lease expires.
        requests.shutdown().await;
        job_loops.shutdown().await;
        background.shutdown().await;
        if let Some(pool) = &runtime.db_pool {
            pool.close();
        }
        crate::log_line!(
            "{}",
            serde_json::json!({"event":"shutdown_complete","drained":settled,"abortedRequests":aborted_requests,"abortedJobLoops":aborted_job_loops,
                "elapsedMs":started.elapsed().as_millis() as u64})
        );
        result
    });
    Ok(Server { address, keys, task: Some(task), shutdown: Some(shutdown) })
}

/// Starts one connection's task if the connection limit allows it; a refused connection is simply dropped.
#[allow(clippy::too_many_arguments)] // The per-connection state the server task already holds.
fn spawn_connection(
    requests: &mut JoinSet<()>,
    connections: &Arc<tokio::sync::Semaphore>,
    sock: tokio::net::TcpStream,
    facts: &Arc<Value>,
    keys: &Keyring,
    fingerprint: &Option<Arc<str>>,
    wire: IdWire,
    runtime: &Arc<Runtime>,
    drain: &crate::shutdown::Drain,
) {
    let Ok(permit) = connections.clone().try_acquire_owned() else { return };
    let deadline = tokio::time::Instant::now() + REQUEST_TIMEOUT;
    let (facts, keys, fingerprint, runtime, drain) = (facts.clone(), keys.clone(), fingerprint.clone(), runtime.clone(), drain.clone());
    requests.spawn(async move {
        let _permit = permit;
        // The scope holds the W3C trace context of this request for the outbound calls it makes, and the drain signal for its streams.
        crate::shutdown::scope(
            drain,
            aip_execution::trace_context::scope(crate::serve_conn(sock, facts, keys, fingerprint, wire, runtime, deadline)),
        )
        .await;
    });
}

pub async fn listen_with_extensions(
    facts: Value,
    wire: IdWire,
    address: SocketAddr,
    db_url: String,
    extensions: Option<ReadExtensions>,
) -> io::Result<Server> {
    listen_with_options(facts, wire, address, db_url, extensions, ServerOptions::default()).await
}

pub async fn listen_with_options(
    facts: Value,
    wire: IdWire,
    address: SocketAddr,
    db_url: String,
    extensions: Option<ReadExtensions>,
    options: ServerOptions,
) -> io::Result<Server> {
    options.validate()?;
    let extensions = extensions.map(|config| config.validate(&facts, wire)).transpose()?;
    let fingerprint = facts["resources"].is_object().then(|| spike_v5_sdk::contract_fingerprint_with_extensions(&facts, wire).into());
    listen_with_fingerprint(
        facts,
        wire,
        address,
        Runtime {
            infrastructure: crate::infrastructure::Infrastructure::default(),
            db_pool: None,
            admission: None,
            realtime_slots: tokio::sync::Semaphore::new(32),
            realtime_preauth: tokio::sync::Semaphore::new(32),
            object_slots: tokio::sync::Semaphore::new(4),
            db_url,
            broker: None,
            enable_file_uploads: false,
            fault_injection: false,
            extensions,
            write_extensions: false,
            extension_slots: tokio::sync::Semaphore::new(4),
            principal_slots: crate::slots::PrincipalSlotSet::unlimited(),
            options,
            authenticator: None,
            deployment: None,
            otlp: None,
        },
        fingerprint,
    )
    .await
}

pub async fn listen_with_prototype_options(
    facts: Value,
    wire: IdWire,
    address: SocketAddr,
    db_url: String,
    extensions: Option<ReadExtensions>,
    options: ServerOptions,
    enable_write: bool,
) -> io::Result<Server> {
    listen_with_prototype_launch(facts, wire, address, db_url, extensions, options, enable_write, WorkerLaunchConfig::default()).await
}

/// Same as `listen_with_prototype_options` with an explicit worker launch configuration, for
/// trusted fixtures that must write files the default worker sandbox forbids.
#[allow(clippy::too_many_arguments)]
pub async fn listen_with_prototype_launch(
    facts: Value,
    wire: IdWire,
    address: SocketAddr,
    db_url: String,
    extensions: Option<ReadExtensions>,
    options: ServerOptions,
    enable_write: bool,
    worker_launch: WorkerLaunchConfig,
) -> io::Result<Server> {
    options.validate()?;
    if enable_write && extensions.is_none() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "WRITE extensions require configured workers"));
    }
    let extensions =
        extensions.map(|config| if enable_write { config.validate_with_writes(&facts, wire) } else { config.validate(&facts, wire) }).transpose()?;
    let fingerprint = facts["resources"].is_object().then(|| spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire).into());
    listen_with_fingerprint(
        facts,
        wire,
        address,
        Runtime {
            infrastructure: crate::infrastructure::Infrastructure { worker_launch, ..crate::infrastructure::Infrastructure::default() },
            db_pool: None,
            admission: None,
            realtime_slots: tokio::sync::Semaphore::new(32),
            realtime_preauth: tokio::sync::Semaphore::new(32),
            object_slots: tokio::sync::Semaphore::new(4),
            db_url,
            broker: None,
            enable_file_uploads: false,
            fault_injection: false,
            extensions,
            write_extensions: enable_write,
            extension_slots: tokio::sync::Semaphore::new(4),
            principal_slots: crate::slots::PrincipalSlotSet::unlimited(),
            options,
            authenticator: None,
            deployment: None,
            otlp: None,
        },
        fingerprint,
    )
    .await
}

/// Test-only prototype server with an explicit deployment fence and response-loss switch.
#[cfg(feature = "test-db")]
#[allow(clippy::too_many_arguments)]
pub async fn listen_with_prototype_deployment_launch(
    facts: Value,
    wire: IdWire,
    address: SocketAddr,
    db_url: String,
    extensions: Option<ReadExtensions>,
    options: ServerOptions,
    enable_write: bool,
    worker_launch: WorkerLaunchConfig,
    deployment: Option<DeploymentFence>,
    fault_injection: bool,
) -> io::Result<Server> {
    options.validate()?;
    if enable_write && extensions.is_none() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "WRITE extensions require configured workers"));
    }
    let extensions =
        extensions.map(|config| if enable_write { config.validate_with_writes(&facts, wire) } else { config.validate(&facts, wire) }).transpose()?;
    let fingerprint = facts["resources"].is_object().then(|| spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire).into());
    listen_with_fingerprint(
        facts,
        wire,
        address,
        Runtime {
            infrastructure: crate::infrastructure::Infrastructure { worker_launch, ..crate::infrastructure::Infrastructure::default() },
            db_pool: None,
            admission: None,
            realtime_slots: tokio::sync::Semaphore::new(32),
            realtime_preauth: tokio::sync::Semaphore::new(32),
            object_slots: tokio::sync::Semaphore::new(4),
            db_url,
            broker: None,
            enable_file_uploads: false,
            fault_injection,
            extensions,
            write_extensions: enable_write,
            extension_slots: tokio::sync::Semaphore::new(4),
            principal_slots: crate::slots::PrincipalSlotSet::unlimited(),
            options,
            authenticator: None,
            deployment,
            otlp: None,
        },
        fingerprint,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn listen_with_authenticator(
    facts: Value,
    wire: IdWire,
    address: SocketAddr,
    db_url: String,
    extensions: Option<ReadExtensions>,
    options: ServerOptions,
    enable_write: bool,
    authenticator: Arc<dyn crate::auth::Authenticator>,
) -> io::Result<Server> {
    listen_with_authenticator_and_deployment(facts, wire, address, db_url, extensions, options, enable_write, authenticator, None).await
}

#[allow(clippy::too_many_arguments)]
pub async fn listen_with_authenticator_and_deployment(
    facts: Value,
    wire: IdWire,
    address: SocketAddr,
    db_url: String,
    extensions: Option<ReadExtensions>,
    options: ServerOptions,
    enable_write: bool,
    authenticator: Arc<dyn crate::auth::Authenticator>,
    deployment: Option<DeploymentFence>,
) -> io::Result<Server> {
    listen_with_managed(facts, wire, address, db_url, extensions, options, enable_write, authenticator, deployment, None, false).await
}

#[allow(clippy::too_many_arguments)]
pub async fn listen_with_managed(
    facts: Value,
    wire: IdWire,
    address: SocketAddr,
    db_url: String,
    extensions: Option<ReadExtensions>,
    options: ServerOptions,
    enable_write: bool,
    authenticator: Arc<dyn crate::auth::Authenticator>,
    deployment: Option<DeploymentFence>,
    broker: Option<Arc<aip_execution::integrations::Broker>>,
    enable_file_uploads: bool,
) -> io::Result<Server> {
    listen_with_infrastructure(
        facts,
        wire,
        address,
        db_url,
        extensions,
        options,
        enable_write,
        authenticator,
        deployment,
        broker,
        enable_file_uploads,
        crate::infrastructure::Infrastructure::default(),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn listen_with_infrastructure(
    facts: Value,
    wire: IdWire,
    address: SocketAddr,
    db_url: String,
    extensions: Option<ReadExtensions>,
    options: ServerOptions,
    enable_write: bool,
    authenticator: Arc<dyn crate::auth::Authenticator>,
    deployment: Option<DeploymentFence>,
    broker: Option<Arc<aip_execution::integrations::Broker>>,
    enable_file_uploads: bool,
    infrastructure: crate::infrastructure::Infrastructure,
) -> io::Result<Server> {
    infrastructure.validate()?;
    let resource_limits = infrastructure.resource_limits;
    options.validate_product()?;
    validate_job_broker(&facts, extensions.is_some(), broker.as_deref())?;
    if enable_write && extensions.is_none() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "WRITE extensions require configured workers"));
    }
    let extensions =
        extensions.map(|config| if enable_write { config.validate_with_writes(&facts, wire) } else { config.validate(&facts, wire) }).transpose()?;
    let fingerprint = facts["resources"].is_object().then(|| spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire).into());
    listen_with_fingerprint(
        facts,
        wire,
        address,
        Runtime {
            realtime_slots: tokio::sync::Semaphore::new(resource_limits.realtime_capacity(infrastructure.realtime.max_connections)),
            realtime_preauth: tokio::sync::Semaphore::new(resource_limits.realtime_capacity(infrastructure.realtime.max_connections)),
            object_slots: tokio::sync::Semaphore::new(resource_limits.uploads),
            infrastructure,
            db_pool: None,
            admission: None,
            db_url,
            broker,
            enable_file_uploads,
            fault_injection: false,
            extensions,
            write_extensions: enable_write,
            extension_slots: tokio::sync::Semaphore::new(resource_limits.workers),
            principal_slots: crate::slots::PrincipalSlotSet::from_limits(&resource_limits),
            options,
            authenticator: Some(authenticator),
            deployment,
            otlp: None,
        },
        fingerprint,
    )
    .await
}

fn validate_job_broker(facts: &Value, workers_configured: bool, broker: Option<&aip_execution::integrations::Broker>) -> io::Result<()> {
    if !workers_configured {
        return Ok(());
    }
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "durable job references an unconfigured HTTP integration");
    for operation in facts["operations"].as_object().into_iter().flatten().map(|(_, operation)| operation) {
        let stream = operation["kind"] == "stream";
        if operation["kind"] != "job" && !stream {
            continue;
        }
        for capability in operation["access"].as_object().into_iter().flatten().map(|(capability, _)| capability) {
            if let Some(name) = capability.strip_prefix("model.") {
                // A model call is a managed effect of a stream: it spends budget and reaches a provider.
                if !stream || operation["effect"] != "managed" || !broker.is_some_and(|configured| configured.model(name).is_some()) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "model access needs a configured model and an `effect managed` operation stream",
                    ));
                }
                continue;
            }
            let Some(name) = capability.strip_prefix("http.") else { continue };
            if !broker.is_some_and(|configured| configured.contains(name)) {
                return Err(invalid());
            }
            if stream && operation["effect"] != "managed" {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "outbound access in an operation stream needs `effect managed`"));
            }
            // A stream reads a streaming endpoint; a job calls a fixed one. Mixing them would fail at the first call, so refuse at startup.
            if broker.is_some_and(|configured| configured.is_stream(name)) != stream {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "operation references an HTTP integration of the other kind (stream vs fixed)",
                ));
            }
            // The endpoint of a model carries that model's credential and is reachable only as `model.<name>`.
            if broker.is_some_and(|configured| configured.is_model_endpoint(name)) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "an HTTP integration that backs a model is reachable only as model.<name>"));
            }
        }
    }
    Ok(())
}

impl ReadExtensions {
    pub fn validate(&self, facts: &Value, wire: IdWire) -> io::Result<Self> {
        self.validate_kinds(facts, wire, false)
    }

    pub fn validate_with_writes(&self, facts: &Value, wire: IdWire) -> io::Result<Self> {
        self.validate_kinds(facts, wire, true)
    }

    fn validate_kinds(&self, facts: &Value, wire: IdWire, include_write: bool) -> io::Result<Self> {
        // Each failure names its cause and the extension involved (a contract name, never a path or a secret), so the
        // operator can repair the worker directory or the declaration without reading the server source.
        let invalid = |reason: &str| io::Error::new(io::ErrorKind::InvalidInput, format!("local extension configuration: {reason}"));
        if !cfg!(any(target_os = "macos", target_os = "linux")) {
            return Err(invalid("local workers are supported only on macOS and Linux"));
        }
        if wire == IdWire::Legacy {
            return Err(invalid("local workers require a safe id wire, not the legacy one"));
        }
        let dir = self.dir.canonicalize().map_err(|_| invalid("the worker directory does not exist or cannot be resolved"))?;
        if !dir.is_dir() || dir.to_str().is_none() {
            return Err(invalid("the worker directory is not a directory or its path is not UTF-8"));
        }
        let resource_extensions =
            facts["resources"].as_object().into_iter().flatten().flat_map(|(_, resource)| {
                resource["extensions"].as_object().into_iter().flatten().map(|(name, extension)| (name.as_str(), extension))
            });
        let operations = facts["operations"]
            .as_object()
            .into_iter()
            .flatten()
            // A workflow runs no code of its own; each of its steps is a job with an implementation that is checked here.
            .filter(|(_, operation)| operation["nativePlan"]["kind"] != "keyed" && operation.get("workflow").is_none_or(Value::is_null))
            .map(|(name, operation)| (name.as_str(), operation));
        for (name, ext) in resource_extensions.chain(operations) {
            let read = (ext["kind"] == "read" && ext["effect"] == "none")
                || ((ext["kind"] == "job" || ext["kind"] == "stream") && (ext["effect"] == "none" || ext["effect"] == "managed"));
            let write = include_write && ext["kind"] == "write" && ext["effect"] == "db";
            if !read && !write {
                continue;
            }
            let implementation = ext["implementation"].as_str().ok_or_else(|| invalid(&format!("extension `{name}` declares no implementation")))?;
            let (module, function) = implementation
                .split_once('.')
                .ok_or_else(|| invalid(&format!("extension `{name}` implementation must be written module.function")))?;
            let identifier = |part: &str| {
                let mut bytes = part.bytes();
                bytes.next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_') && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
            };
            if !identifier(module) || !identifier(function) {
                return Err(invalid(&format!("extension `{name}` implementation module and function must be identifiers")));
            }
            let suffix = match self.lang {
                WorkerLang::Node => "mjs",
                WorkerLang::Python => "py",
            };
            let file = dir
                .join(format!("{module}.{suffix}"))
                .canonicalize()
                .map_err(|_| invalid(&format!("extension `{name}` needs {module}.{suffix} in the worker directory, which does not exist")))?;
            if !file.starts_with(&dir) || !file.is_file() {
                return Err(invalid(&format!("extension `{name}` module {module}.{suffix} must be a regular file inside the worker directory")));
            }
        }
        Ok(Self { lang: self.lang, dir })
    }
}

/// Serve over a non-PostgreSQL relational adapter. Only what the adapter implements is served; infrastructure that needs
/// the PostgreSQL pool (durable jobs, files, rate limits, product authentication) is not configured here and its paths
/// answer `WIRE.ADAPTER_UNSUPPORTED`.
pub async fn listen_relational(
    facts: Value,
    wire: IdWire,
    address: SocketAddr,
    backend: Arc<dyn spike_v2_read::backend::RelationalBackend>,
    options: ServerOptions,
    infrastructure: crate::infrastructure::Infrastructure,
    authenticator: Option<Arc<dyn crate::auth::Authenticator>>,
) -> io::Result<Server> {
    listen_relational_with_extensions(facts, wire, address, backend, None, options, infrastructure, authenticator).await
}

#[allow(clippy::too_many_arguments)]
pub async fn listen_relational_with_extensions(
    facts: Value,
    wire: IdWire,
    address: SocketAddr,
    backend: Arc<dyn spike_v2_read::backend::RelationalBackend>,
    extensions: Option<ReadExtensions>,
    options: ServerOptions,
    infrastructure: crate::infrastructure::Infrastructure,
    authenticator: Option<Arc<dyn crate::auth::Authenticator>>,
) -> io::Result<Server> {
    listen_relational_with_worker_writes(facts, wire, address, backend, extensions, false, options, infrastructure, authenticator).await
}

#[allow(clippy::too_many_arguments)]
pub async fn listen_relational_with_worker_writes(
    facts: Value,
    wire: IdWire,
    address: SocketAddr,
    backend: Arc<dyn spike_v2_read::backend::RelationalBackend>,
    extensions: Option<ReadExtensions>,
    enable_write_extensions: bool,
    options: ServerOptions,
    infrastructure: crate::infrastructure::Infrastructure,
    authenticator: Option<Arc<dyn crate::auth::Authenticator>>,
) -> io::Result<Server> {
    options.validate()?;
    let admission = if infrastructure.rate_limit.is_some() || !infrastructure.rate_policies.is_empty() {
        // A declared limit with nothing to count it would be dropped silently: refuse to serve instead.
        let (Some(store), true) = (infrastructure.rate_store.clone(), authenticator.is_some()) else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "rate limiting requires a rate store and durable authentication"));
        };
        Some(Arc::new(
            crate::admission::Admission::new(store, infrastructure.rate_limit, infrastructure.rate_policies.clone())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid rate limiter policy"))?,
        ))
    } else {
        None
    };
    let extensions = extensions
        .map(|config| if enable_write_extensions { config.validate_with_writes(&facts, wire) } else { config.validate(&facts, wire) })
        .transpose()?;
    if let Some(extensions) = &extensions {
        infrastructure.worker_launch.probe(extensions.lang, &extensions.dir).await?;
    }
    // The same contract the PostgreSQL listeners announce and `aip service gen` writes: the adapter does not change what a client is built against.
    let fingerprint = facts["resources"].is_object().then(|| spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire).into());
    listen_with_fingerprint(
        facts,
        wire,
        address,
        Runtime {
            infrastructure: crate::infrastructure::Infrastructure { relational: Some(backend), ..infrastructure },
            db_pool: None,
            admission,
            realtime_slots: tokio::sync::Semaphore::new(32),
            realtime_preauth: tokio::sync::Semaphore::new(32),
            object_slots: tokio::sync::Semaphore::new(4),
            db_url: String::new(),
            broker: None,
            enable_file_uploads: false,
            fault_injection: false,
            extensions,
            write_extensions: enable_write_extensions,
            extension_slots: tokio::sync::Semaphore::new(4),
            principal_slots: crate::slots::PrincipalSlotSet::unlimited(),
            options,
            authenticator,
            deployment: None,
            otlp: None,
        },
        fingerprint,
    )
    .await
}

#[cfg(test)]
mod extension_config_tests {
    use super::*;
    use serde_json::json;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    use std::sync::atomic::{AtomicU64, Ordering};

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    static NEXT_PROBE_DIR: AtomicU64 = AtomicU64::new(0);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    struct ProbeAuth;

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    impl crate::auth::Authenticator for ProbeAuth {
        fn verify_session<'a>(
            &'a self,
            _token: &'a str,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<crate::auth::Session, crate::auth::AuthError>> + Send + 'a>> {
            Box::pin(async { Err(crate::auth::AuthError::Unavailable) })
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    struct ProbeDir(std::path::PathBuf);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    impl ProbeDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "aip-worker-probe-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
                NEXT_PROBE_DIR.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            std::fs::write(path.join("probe.mjs"), "export function run() { return {}; }\n").unwrap();
            Self(path)
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    impl Drop for ProbeDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    async fn start_with_probe_runtime(runtime: std::path::PathBuf, dir: &ProbeDir) -> io::Result<Server> {
        let mut infrastructure = crate::infrastructure::Infrastructure::default();
        infrastructure.worker_launch.runtime_executable = Some(runtime);
        // The OS sandbox is not under test; without this a Linux host lacking bwrap would fail startup for the wrong reason.
        infrastructure.worker_launch.isolation = spike_v4_worker::Isolation::None;
        let mut facts =
            spike_v1_fixture::load_str(include_str!("../../../spikes/spike-v1-fixture/fixture/recruitment.aip"), spike_v1_fixture::Form::A)
                .unwrap()
                .execution;
        facts["resources"]["Recruitment"]["extensions"]["stats"]["implementation"] = json!("probe.run");
        listen_with_infrastructure(
            facts,
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().unwrap(),
            "host=127.0.0.1 port=1 dbname=postgres connect_timeout=1".into(),
            Some(ReadExtensions { lang: WorkerLang::Node, dir: dir.0.clone() }),
            ServerOptions::default(),
            false,
            Arc::new(ProbeAuth),
            None,
            None,
            false,
            infrastructure,
        )
        .await
    }

    #[tokio::test]
    async fn product_start_fails_when_worker_runtime_is_missing() {
        let dir = ProbeDir::new();
        let result = start_with_probe_runtime(dir.0.join("missing-node"), &dir).await;
        assert!(result.is_err(), "product startup must reject a missing worker runtime");
    }

    #[tokio::test]
    async fn product_start_fails_when_worker_runtime_exits_nonzero() {
        use std::os::unix::fs::PermissionsExt;
        let dir = ProbeDir::new();
        let runtime = dir.0.join("broken-node");
        std::fs::write(&runtime, "#!/bin/sh\necho probe-failed >&2\nexit 42\n").unwrap();
        let mut permissions = std::fs::metadata(&runtime).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&runtime, permissions).unwrap();
        let result = start_with_probe_runtime(runtime, &dir).await;
        assert!(result.is_err(), "product startup must reject a worker runtime that exits nonzero");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn worker_isolation_selection_respects_custom_mode_without_bwrap_in_path() {
        const CHILD_MODE: &str = "AIP_ISOLATION_SELECTION_TEST_CHILD";
        if let Ok(mode) = std::env::var(CHILD_MODE) {
            use std::os::unix::fs::PermissionsExt;
            let dir = ProbeDir::new();
            let runtime = dir.0.join("node-runtime");
            std::fs::write(&runtime, "#!/bin/sh\necho node-fixture-1\n").unwrap();
            let mut permissions = std::fs::metadata(&runtime).unwrap().permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(&runtime, permissions).unwrap();

            let mut infrastructure = crate::infrastructure::Infrastructure::default();
            infrastructure.worker_launch.isolation = if mode == "none" { spike_v4_worker::Isolation::None } else { spike_v4_worker::Isolation::Auto };
            infrastructure.worker_launch.runtime_executable = Some(runtime);
            let result = listen_with_infrastructure(
                json!({}),
                IdWire::SafeNumber,
                "127.0.0.1:0".parse().unwrap(),
                "host=127.0.0.1 port=1 dbname=postgres connect_timeout=1".into(),
                Some(ReadExtensions { lang: WorkerLang::Node, dir: dir.0.clone() }),
                ServerOptions::default(),
                false,
                Arc::new(ProbeAuth),
                None,
                None,
                false,
                infrastructure,
            )
            .await;
            if mode == "none" {
                result.expect("explicit trusted None mode must start without bubblewrap").shutdown().await.unwrap();
            } else {
                assert!(result.is_err(), "Auto mode must fail closed when bubblewrap is missing");
            }
            return;
        }

        let dir = ProbeDir::new();
        let empty_path = dir.0.join("empty-path");
        std::fs::create_dir(&empty_path).unwrap();
        let test_executable = std::env::current_exe().unwrap();
        for mode in ["none", "auto"] {
            let mut command = tokio::process::Command::new(&test_executable);
            command
                .args(["--exact", "server::extension_config_tests::worker_isolation_selection_respects_custom_mode_without_bwrap_in_path"])
                .env(CHILD_MODE, mode)
                .env("PATH", &empty_path)
                .kill_on_drop(true);
            let status = tokio::time::timeout(std::time::Duration::from_secs(5), command.status())
                .await
                .expect("isolation selection subprocess exceeded its deadline")
                .unwrap();
            assert!(status.success(), "{mode} isolation subprocess failed with {status}");
        }
    }

    #[test]
    fn configured_job_workers_require_each_declared_http_broker() {
        let facts = json!({"operations":{"root":{"kind":"job","access":{"http.billing":true}}}});
        assert!(validate_job_broker(&facts, false, None).is_ok());
        assert!(validate_job_broker(&facts, true, None).is_err());

        let broker = aip_execution::integrations::Broker::new(vec![aip_execution::integrations::EndpointConfig {
            name: "other".into(),
            url: "http://127.0.0.1:9000/call".into(),
            method: "POST".into(),
            timeout: std::time::Duration::from_secs(1),
            max_request_bytes: 1024,
            max_response_bytes: 1024,
            secret_header: None,
            resolved: vec!["127.0.0.1:9000".parse().unwrap()],
            allow_loopback: true,
            allow_private_networks: false,
            circuit_breaker: None,
            oauth: None,
            query: None,
        }])
        .unwrap();
        assert!(validate_job_broker(&facts, true, Some(&broker)).is_err());

        let broker = aip_execution::integrations::Broker::new(vec![aip_execution::integrations::EndpointConfig {
            name: "billing".into(),
            url: "http://127.0.0.1:9000/call".into(),
            method: "POST".into(),
            timeout: std::time::Duration::from_secs(1),
            max_request_bytes: 1024,
            max_response_bytes: 1024,
            secret_header: None,
            resolved: vec!["127.0.0.1:9000".parse().unwrap()],
            allow_loopback: true,
            allow_private_networks: false,
            circuit_breaker: None,
            oauth: None,
            query: None,
        }])
        .unwrap();
        assert!(validate_job_broker(&facts, true, Some(&broker)).is_ok());
    }
    #[test]
    fn stream_access_needs_matching_integrations_managed_effect_and_exclusive_model_credentials() {
        use aip_execution::integrations::{Broker, EndpointConfig, ModelConfig, ModelProtocol, StreamEndpointConfig, StreamFormat};
        let addr: std::net::SocketAddr = "127.0.0.1:9000".parse().unwrap();
        let endpoint = |name: &str| EndpointConfig {
            name: name.into(),
            url: "http://127.0.0.1:9000/call".into(),
            method: "POST".into(),
            timeout: std::time::Duration::from_secs(1),
            max_request_bytes: 1024,
            max_response_bytes: 1024,
            secret_header: None,
            resolved: vec![addr],
            allow_loopback: true,
            allow_private_networks: false,
            circuit_breaker: None,
            oauth: None,
            query: None,
        };
        let stream = |name: &str| StreamEndpointConfig {
            endpoint: endpoint(name),
            format: StreamFormat::Sse,
            max_frame_bytes: 512,
            max_frames: 100,
            stream_timeout: std::time::Duration::from_secs(5),
        };
        let model = ModelConfig {
            name: "assistant".into(),
            endpoint: "llm".into(),
            protocol: ModelProtocol::ChatCompletions,
            provider_model: "m".into(),
            max_input_bytes: 100,
            max_output_tokens: 10,
            allow_system_messages: false,
            budget: None,
        };
        let broker = Broker::new(vec![endpoint("fixed")])
            .unwrap()
            .with_streams(vec![stream("feed"), stream("llm")])
            .unwrap()
            .with_models(vec![model])
            .unwrap();
        let facts = |access: Value, kind: &str, effect: &str| json!({"operations":{"op":{"kind":kind,"effect":effect,"access":access}}});
        let check = |facts: Value| validate_job_broker(&facts, true, Some(&broker));
        assert!(check(facts(json!({"http.feed":true}), "stream", "managed")).is_ok());
        assert!(check(facts(json!({"model.assistant":true}), "stream", "managed")).is_ok());
        assert!(check(facts(json!({"http.feed":true,"model.assistant":true}), "stream", "managed")).is_ok());
        assert!(check(facts(json!({"http.feed":true}), "stream", "none")).is_err(), "outbound access is a managed effect");
        assert!(check(facts(json!({"model.assistant":true}), "stream", "none")).is_err(), "a model call is a managed effect");
        assert!(check(facts(json!({"model.missing":true}), "stream", "managed")).is_err(), "an unconfigured model");
        assert!(check(facts(json!({"model.assistant":true}), "job", "managed")).is_err(), "only a stream may call a model");
        assert!(check(facts(json!({"http.fixed":true}), "stream", "managed")).is_err(), "a stream cannot use a fixed endpoint");
        assert!(check(facts(json!({"http.feed":true}), "job", "managed")).is_err(), "a job cannot use a streaming endpoint");
        assert!(check(facts(json!({"http.llm":true}), "stream", "managed")).is_err(), "a model's credential is reachable only as model.<name>");
        assert!(validate_job_broker(&facts(json!({"model.assistant":true}), "stream", "managed"), true, None).is_err());
    }

    #[test]
    fn rejects_an_extension_module_symlink_outside_its_directory() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("aip-module-boundary-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let outside =
            std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../spikes/spike-v4-worker/extensions/values.mjs")).canonicalize().unwrap();
        symlink(&outside, dir.join("values.mjs")).unwrap();
        let config = ReadExtensions { lang: WorkerLang::Node, dir: dir.clone() };
        let facts = json!({"resources":{"Echo":{"extensions":{"echo":{"kind":"read","effect":"none","implementation":"values.echo"}}}}});
        let result = config.validate(&facts, IdWire::SafeNumber);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(result.is_err(), "existing module outside configured directory cannot be selected by symlink");
    }

    #[test]
    fn rejects_implementation_paths_before_listening() {
        let config = ReadExtensions {
            lang: WorkerLang::Node,
            dir: std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../spikes/spike-v4-worker/extensions")),
        };
        for implementation in ["/tmp/escape.echo", "../escape.echo", "values.echo.extra", "values.", "values/other.echo"] {
            let facts = json!({"resources":{"Echo":{"extensions":{"echo":{"kind":"read","effect":"none","implementation":implementation}}}}});
            assert!(config.validate(&facts, IdWire::SafeNumber).is_err(), "accepted {implementation}");
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn extension_configuration_failures_name_their_cause_without_paths() {
        let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../spikes/spike-v4-worker/extensions"));
        let config = ReadExtensions { lang: WorkerLang::Node, dir };
        let declare = |implementation: serde_json::Value| json!({"resources":{"Echo":{"extensions":{"echo":{"kind":"read","effect":"none","implementation":implementation}}}}});
        let message = |facts: Value| config.validate(&facts, IdWire::SafeNumber).err().unwrap().to_string();
        let missing_module = message(declare(json!("no_such_module.echo")));
        assert!(missing_module.contains("`echo`") && missing_module.contains("no_such_module.mjs"), "{missing_module}");
        assert!(!missing_module.contains("spike-v4-worker"), "the configured path must not be echoed: {missing_module}");
        let malformed = message(declare(json!("values")));
        assert!(malformed.contains("module.function"), "{malformed}");
        let identifier = message(declare(json!("values.1bad")));
        assert!(identifier.contains("identifiers"), "{identifier}");
        let absent = message(declare(serde_json::Value::Null));
        assert!(absent.contains("no implementation"), "{absent}");
        let legacy = config.validate(&declare(json!("values.echo")), IdWire::Legacy).err().unwrap().to_string();
        assert!(legacy.contains("safe id wire"), "{legacy}");
        let gone = ReadExtensions { lang: WorkerLang::Node, dir: "/nonexistent/aip-workers".into() };
        let gone_message = gone.validate(&declare(json!("values.echo")), IdWire::SafeNumber).err().unwrap().to_string();
        assert!(gone_message.contains("worker directory") && !gone_message.contains("nonexistent"), "{gone_message}");
        let all = [missing_module, malformed, identifier, absent, legacy, gone_message];
        assert_eq!(all.iter().collect::<std::collections::HashSet<_>>().len(), all.len(), "each cause has its own sentence");
    }
}
