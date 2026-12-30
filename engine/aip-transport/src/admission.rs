use crate::{auth::Session, pool::ConnectionPool};
use aip_execution::rate_limit::{Decision, Policy, RateLimiter, RateStore, Spend};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{fmt, future::Future, pin::Pin, sync::Arc, time::Duration};
use tokio::time::Instant;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Route {
    Read,
    Write,
    Session,
    Extension,
    Operation,
    Managed,
    Objects,
    Messages,
    Rag,
    Realtime,
    Static,
    ManagedFiles,
    Other,
}

impl Route {
    pub(crate) fn from_request(path: &str, _method: &str) -> Self {
        match path {
            "/read" => Self::Read,
            "/apply" | "/status" => Self::Write,
            "/session" | "/capabilities" => Self::Session,
            "/extension" => Self::Extension,
            "/operation" | "/operation/stream" => Self::Operation,
            "/events/read" | "/events/head" => Self::Managed,
            "/events/subscribe" | "/events/socket" => Self::Realtime,
            path if path.starts_with("/objects/") => Self::Objects,
            path if path.starts_with("/messages/") => Self::Messages,
            "/rag" => Self::Rag,
            path if path.starts_with("/rag/") => Self::Rag,
            path if path.starts_with("/jobs/") || path.starts_with("/files/") || path.starts_with("/oauth/") => Self::Managed,
            _ => Self::Other,
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Session => "session",
            Self::Extension => "extension",
            Self::Operation => "operation",
            Self::Managed => "managed",
            Self::Objects => "objects",
            Self::Messages => "messages",
            Self::Rag => "rag",
            Self::Realtime => "realtime",
            Self::Static => "static",
            Self::ManagedFiles => "managed-files",
            Self::Other => "other",
        }
    }
}

/// Route classes a rate policy may name, as `Route::key` spells them.
pub const ROUTE_KEYS: [&str; 13] =
    ["read", "write", "session", "extension", "operation", "managed", "objects", "messages", "rag", "realtime", "static", "managed-files", "other"];

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum PolicyScope {
    /// One window per verified principal.
    Principal,
    /// One window per active tenant (SEC-02); a request without an active tenant does not count against it.
    Tenant,
    /// One window for the whole deployment, shared by every instance.
    Global,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum PolicyUnit {
    /// Each admitted request (or each matching action of a bundle) spends one unit.
    #[default]
    Request,
    /// A read spends its planned cost estimate, so the limit is a cost budget per window (reads only).
    Cost,
}

/// An operator-declared limit in addition to the per-principal route limit (SEC-12). All instances share its window in PostgreSQL.
/// Design: plan-docs/decisions/SEC-12-rate-policies-2026-12-26-claude.md.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RatePolicy {
    pub name: String,
    pub scope: PolicyScope,
    /// Route classes this policy covers (`read`, `write`, `extension`, ...).
    pub routes: Vec<String>,
    /// Restricts the policy to named actions: `Resource.transition`, `Resource.$create`, an extension or operation name, a read
    /// resource (`Note`) or an aggregate (`Note.total`). Empty means every request of the routes.
    #[serde(default)]
    pub actions: Vec<String>,
    #[serde(default)]
    pub unit: PolicyUnit,
    pub limit: u32,
    pub window_ms: u64,
}

/// At most this many policies; with the principal route limit they must fit one atomic admission (8 scopes).
pub const MAX_POLICIES: usize = 7;

impl RatePolicy {
    fn policy(&self) -> Policy {
        Policy { limit: self.limit, window: Duration::from_millis(self.window_ms) }
    }

    pub fn validate(&self) -> Result<(), String> {
        let name_ok = !self.name.is_empty()
            && self.name.len() <= 48
            && self.name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
        if !name_ok {
            return Err(format!("rate policy name `{}`: 1-48 characters of a-z, 0-9, - or _", self.name));
        }
        self.policy().validate().map_err(|_| format!("rate policy `{}`: limit 1..=1000000 and window_ms 100..=86400000", self.name))?;
        if self.routes.is_empty() || self.routes.iter().any(|route| !ROUTE_KEYS.contains(&route.as_str())) {
            return Err(format!("rate policy `{}`: routes must name route classes ({})", self.name, ROUTE_KEYS.join(", ")));
        }
        if self.actions.len() > 64 || self.actions.iter().any(|a| a.is_empty() || a.len() > 128 || a.chars().any(char::is_control)) {
            return Err(format!("rate policy `{}`: at most 64 well-formed action names", self.name));
        }
        if self.unit == PolicyUnit::Cost && self.routes != ["read"] {
            return Err(format!("rate policy `{}`: unit cost applies to reads only (routes [\"read\"])", self.name));
        }
        Ok(())
    }

    fn covers(&self, route: Route) -> bool {
        self.routes.iter().any(|r| r == route.key())
    }

    /// Spent before the request body is read: no action filter and one unit per request.
    fn is_route_level(&self) -> bool {
        self.actions.is_empty() && self.unit == PolicyUnit::Request
    }
}

pub fn validate_policies(policies: &[RatePolicy]) -> Result<(), String> {
    if policies.len() > MAX_POLICIES {
        return Err(format!("at most {MAX_POLICIES} rate policies"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for policy in policies {
        policy.validate()?;
        if !seen.insert(policy.name.as_str()) {
            return Err(format!("rate policy `{}` is declared twice", policy.name));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    Allowed,
    Limited { retry_after_ms: u64 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AdmissionError {
    Unavailable,
}

impl fmt::Display for AdmissionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => formatter.write_str("rate limiter unavailable"),
        }
    }
}

/// The PostgreSQL counters: one pooled connection and one transaction per decision.
pub(crate) struct PgRateStore {
    pool: Arc<ConnectionPool>,
    limiter: RateLimiter,
}

impl PgRateStore {
    pub(crate) fn new(pool: Arc<ConnectionPool>, limiter: RateLimiter) -> Self {
        Self { pool, limiter }
    }
}

impl RateStore for PgRateStore {
    fn check_weighted<'a>(
        &'a self,
        scopes: &'a [Spend<'a>],
        deadline: Instant,
    ) -> Pin<Box<dyn Future<Output = Result<Decision, String>> + Send + 'a>> {
        Box::pin(async move {
            let mut db = self.pool.acquire_until(deadline).await.map_err(|_| "rate storage unavailable".to_owned())?;
            let decision = self.limiter.check_weighted(&mut db, scopes).await?;
            db.release().await.map_err(|_| "rate storage unavailable".to_owned())?;
            Ok(decision)
        })
    }
}

#[derive(Clone)]
pub(crate) struct Admission {
    store: Arc<dyn RateStore>,
    base: Option<Policy>,
    policies: Vec<RatePolicy>,
}

impl Admission {
    pub(crate) fn new(store: Arc<dyn RateStore>, base: Option<Policy>, policies: Vec<RatePolicy>) -> Result<Self, AdmissionError> {
        let base = base.map(|policy| policy.validate().map_err(|_| AdmissionError::Unavailable)).transpose()?;
        validate_policies(&policies).map_err(|_| AdmissionError::Unavailable)?;
        Ok(Self { store, base, policies })
    }

    /// Whether any declared policy needs the request body (an action filter or a cost unit) on this route.
    pub(crate) fn wants_actions(&self, route: Route) -> bool {
        self.policies.iter().any(|policy| policy.covers(route) && !policy.is_route_level())
    }

    pub(crate) fn wants_cost(&self, route: Route) -> bool {
        self.policies.iter().any(|policy| policy.covers(route) && policy.unit == PolicyUnit::Cost)
    }

    /// The route-level stage: the principal limit and every policy of this route that needs no body, in one atomic admission.
    pub(crate) async fn check(&self, principal: &str, route: Route, deadline: Instant) -> Result<Outcome, AdmissionError> {
        let mut scopes = Vec::new();
        if let Some(base) = self.base {
            scopes.push((principal.to_owned(), route.key().to_owned(), base, 1_u32));
        }
        for policy in self.policies.iter().filter(|p| p.covers(route) && p.is_route_level()) {
            if let Some(scope) = self.scope_of(policy, principal, 1) {
                scopes.push(scope);
            }
        }
        self.run(scopes, deadline).await
    }

    /// The action stage, after the request is read and validated: policies naming actions or spending cost.
    pub(crate) async fn check_actions(
        &self,
        principal: &str,
        route: Route,
        actions: &[String],
        cost: Option<i64>,
        deadline: Instant,
    ) -> Result<Outcome, AdmissionError> {
        let mut scopes = Vec::new();
        for policy in self.policies.iter().filter(|p| p.covers(route) && !p.is_route_level()) {
            let matched = if policy.actions.is_empty() { 1 } else { actions.iter().filter(|a| policy.actions.contains(a)).count() as u32 };
            if matched == 0 {
                continue;
            }
            let weight = match policy.unit {
                PolicyUnit::Request => matched,
                // A read whose cost is unknown (it failed planning) has nothing to charge; the handler reports its own error.
                PolicyUnit::Cost => match cost {
                    Some(cost) => u32::try_from(cost.max(1)).unwrap_or(u32::MAX),
                    None => continue,
                },
            };
            if let Some(scope) = self.scope_of(policy, principal, weight) {
                scopes.push(scope);
            }
        }
        if scopes.is_empty() {
            return Ok(Outcome::Allowed);
        }
        self.run(scopes, deadline).await
    }

    fn scope_of(&self, policy: &RatePolicy, principal: &str, weight: u32) -> Option<(String, String, Policy, u32)> {
        let owner = match policy.scope {
            PolicyScope::Principal => principal.to_owned(),
            PolicyScope::Tenant => format!("tenant:{}", crate::tenancy::current()?.tenant),
            PolicyScope::Global => "global".to_owned(),
        };
        Some((owner, format!("policy:{}", policy.name), policy.policy(), weight))
    }

    async fn run(&self, scopes: Vec<(String, String, Policy, u32)>, deadline: Instant) -> Result<Outcome, AdmissionError> {
        if scopes.is_empty() {
            return Ok(Outcome::Allowed);
        }
        tokio::time::timeout_at(deadline, async {
            let borrowed: Vec<Spend<'_>> = scopes.iter().map(|(a, b, c, d)| (a.as_str(), b.as_str(), *c, *d)).collect();
            let decision = self.store.check_weighted(&borrowed, deadline).await.map_err(|_| AdmissionError::Unavailable)?;
            Ok(match decision {
                Decision::Allowed => Outcome::Allowed,
                Decision::Limited { retry_after_ms } => Outcome::Limited { retry_after_ms },
            })
        })
        .await
        .map_err(|_| AdmissionError::Unavailable)?
    }
}

pub(crate) fn principal(session: Option<&Session>) -> String {
    let Some(session) = session else { return "anonymous".to_owned() };
    if let Some(grant) = &session.durable {
        let value = format!("{}\0{}\0{}", grant.issuer, grant.subject, grant.actor_id);
        return format!("durable:{:x}", Sha256::digest(value.as_bytes()));
    }
    format!("actor:{}", session.actor_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use serde_json::json;
    use std::{
        future::Future,
        pin::Pin,
        sync::atomic::{AtomicU64, Ordering},
        sync::Arc,
        time::Duration,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::Instant;
    use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

    static NEXT_SCHEMA: AtomicU64 = AtomicU64::new(0);

    async fn setup() -> (Arc<crate::pool::ConnectionPool>, Admission, String) {
        let schema = format!("aip_admission_{}_{}", std::process::id(), NEXT_SCHEMA.fetch_add(1, Ordering::Relaxed));
        let pool = Arc::new(
            crate::pool::ConnectionPool::new(aip_test_support::test_database_url!(), crate::pool::PoolOptions { max_size: 12, ..Default::default() })
                .unwrap(),
        );
        let db = pool.acquire().await.unwrap();
        db.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        db.release().await.unwrap();
        let limiter = aip_execution::rate_limit::RateLimiter::new(&schema).unwrap();
        let db = pool.acquire().await.unwrap();
        limiter.install(&*db).await.unwrap();
        db.release().await.unwrap();
        let store = Arc::new(PgRateStore::new(pool.clone(), limiter));
        let admission =
            Admission::new(store, Some(aip_execution::rate_limit::Policy { limit: 3, window: Duration::from_secs(60) }), Vec::new()).unwrap();
        (pool, admission, schema)
    }

    #[tokio::test]
    async fn rate_storage_work_obeys_the_request_deadline() {
        let (pool, admission, schema) = setup().await;
        let mut blocker = pool.acquire().await.unwrap();
        let tx = blocker.transaction().await.unwrap();
        tx.batch_execute(&format!("LOCK TABLE {schema}.aip_rate_limits IN ACCESS EXCLUSIVE MODE")).await.unwrap();
        let started = Instant::now();
        let result = admission.check("deadline", Route::Read, started + Duration::from_millis(20)).await;
        let elapsed = started.elapsed();
        tx.rollback().await.unwrap();
        blocker.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
        blocker.release().await.unwrap();
        pool.close();
        assert_eq!(result, Err(AdmissionError::Unavailable));
        assert!(elapsed < Duration::from_millis(80), "admission exceeded absolute request deadline: {elapsed:?}");
    }

    #[tokio::test]
    async fn simultaneous_connections_share_one_principal_route_quota() {
        let (pool, _admission, schema) = setup().await;
        let limiter = aip_execution::rate_limit::RateLimiter::new(&schema).unwrap();
        let policy = aip_execution::rate_limit::Policy { limit: 3, window: Duration::from_secs(60) };
        // Twelve separate live connections, each its own backend process, count against one scope.
        let mut clients = Vec::new();
        for _ in 0..12 {
            let (client, driver) = tokio_postgres::connect(aip_test_support::test_database_url!(), tokio_postgres::NoTls).await.unwrap();
            tokio::spawn(driver);
            clients.push(client);
        }
        let pids = futures_util::future::join_all(
            clients.iter().map(|db| async move { db.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get::<_, i32>(0) }),
        )
        .await;
        assert_eq!(pids.iter().copied().collect::<std::collections::HashSet<_>>().len(), 12, "all requests must hold distinct live DB connections");
        let barrier = Arc::new(tokio::sync::Barrier::new(12));
        let mut tasks = Vec::new();
        for mut db in clients {
            let (limiter, barrier) = (limiter.clone(), barrier.clone());
            tasks.push(tokio::spawn(async move {
                barrier.wait().await;
                let result =
                    limiter.check(&mut db, "principal-generation-1", Route::Read.key(), policy).await.map_err(|_| AdmissionError::Unavailable);
                let release: Result<(), ()> = Ok(());
                (
                    result.map(|decision| match decision {
                        Decision::Allowed => Outcome::Allowed,
                        Decision::Limited { retry_after_ms } => Outcome::Limited { retry_after_ms },
                    }),
                    release,
                )
            }));
        }
        let mut allowed = 0;
        let mut limited = 0;
        for task in tasks {
            let (result, release) = task.await.unwrap();
            assert!(release.is_ok());
            match result.unwrap() {
                Outcome::Allowed => allowed += 1,
                Outcome::Limited { retry_after_ms } => {
                    assert!((1..=60_000).contains(&retry_after_ms));
                    limited += 1;
                }
            }
        }
        assert_eq!((allowed, limited), (3, 9));
        let db = pool.acquire().await.unwrap();
        db.batch_execute(&format!(
            "DROP SCHEMA {schema} CASCADE; DROP SCHEMA IF EXISTS {} CASCADE",
            aip_execution::infrastructure_schema(&schema).unwrap()
        ))
        .await
        .unwrap();
        db.release().await.unwrap();
        pool.close();
    }

    #[tokio::test]
    async fn backend_errors_fail_closed_and_route_keys_are_bounded() {
        let (pool, admission, schema) = setup().await;
        assert_eq!(Route::from_request("/objects/0123456789abcdef", "PUT"), Route::Objects);
        assert_eq!(Route::from_request("/anything", "GET"), Route::Other);
        let db = pool.acquire().await.unwrap();
        db.batch_execute(&format!(
            "DROP SCHEMA {schema} CASCADE; DROP SCHEMA IF EXISTS {} CASCADE",
            aip_execution::infrastructure_schema(&schema).unwrap()
        ))
        .await
        .unwrap();
        db.release().await.unwrap();
        assert_eq!(
            admission.check("principal-generation-1", Route::Read, Instant::now() + Duration::from_secs(2)).await,
            Err(AdmissionError::Unavailable)
        );
        pool.close();
    }

    struct DurableAuth;
    impl crate::auth::Authenticator for DurableAuth {
        fn verify_session<'a>(
            &'a self,
            token: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<crate::auth::Session, crate::auth::AuthError>> + Send + 'a>> {
            Box::pin(async move {
                if token != "admission-test" {
                    return Err(crate::auth::AuthError::BadSignature);
                }
                crate::auth::Session::new_durable(
                    crate::auth::DurablePrincipal {
                        issuer: "https://issuer.example".into(),
                        subject: "subject-1".into(),
                        actor_id: 42,
                        issued_at: 1,
                        min_iat: 1,
                    },
                    i64::MAX,
                )
            })
        }
    }

    async fn session_request(address: std::net::SocketAddr) -> String {
        let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
        stream.write_all(b"POST /session HTTP/1.1\r\nauthorization: Bearer admission-test\r\ncontent-length: 2\r\n\r\n{}").await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    }

    async fn browser_socket(
        address: std::net::SocketAddr,
    ) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
        let mut request = format!("ws://{address}/events/socket").into_client_request().unwrap();
        request.headers_mut().insert("origin", format!("http://{address}").parse().unwrap());
        tokio_tungstenite::connect_async(request).await.unwrap().0
    }

    #[tokio::test]
    async fn enabled_limiter_returns_http_429_with_retry_after() {
        let (pool, _admission, schema) = setup().await;
        let infrastructure =
            crate::infrastructure::Infrastructure { rate_limit: Some(Policy { limit: 1, window: Duration::from_secs(60) }), ..Default::default() };
        let runtime = crate::server::Runtime {
            infrastructure,
            db_pool: None,
            admission: None,
            realtime_slots: tokio::sync::Semaphore::new(8),
            realtime_preauth: tokio::sync::Semaphore::new(8),
            object_slots: tokio::sync::Semaphore::new(4),
            db_url: aip_test_support::test_database_url!().into(),
            broker: None,
            enable_file_uploads: false,
            fault_injection: false,
            extensions: None,
            write_extensions: false,
            extension_slots: tokio::sync::Semaphore::new(4),
            principal_slots: crate::slots::PrincipalSlotSet::unlimited(),
            options: crate::server::ServerOptions::default(),
            authenticator: Some(Arc::new(DurableAuth)),
            deployment: Some(crate::server::DeploymentFence::new(schema.clone(), "a".repeat(64)).unwrap()),
            otlp: None,
        };
        let facts = json!({"resources":{}});
        let fingerprint = spike_v5_sdk::contract_fingerprint_with_wire(&facts, spike_v2_read::id_wire::IdWire::Legacy).into();
        let server = crate::server::listen_with_fingerprint(
            facts,
            spike_v2_read::id_wire::IdWire::Legacy,
            "127.0.0.1:0".parse().unwrap(),
            runtime,
            Some(fingerprint),
        )
        .await
        .unwrap();
        let first = session_request(server.address).await;
        let second = session_request(server.address).await;
        assert!(first.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(second.starts_with("HTTP/1.1 429 Too Many Requests\r\n"));
        assert!(second.contains("Retry-After: 60\r\n"));
        assert!(second.contains("\"code\":\"WIRE.RATE_LIMITED\""));
        server.shutdown().await.unwrap();
        let db = pool.acquire().await.unwrap();
        db.batch_execute(&format!(
            "DROP SCHEMA {schema} CASCADE; DROP SCHEMA IF EXISTS {} CASCADE",
            aip_execution::infrastructure_schema(&schema).unwrap()
        ))
        .await
        .unwrap();
        db.release().await.unwrap();
        pool.close();
    }

    #[tokio::test]
    async fn browser_websocket_is_limited_after_its_auth_frame() {
        let (pool, _admission, schema) = setup().await;
        let infrastructure =
            crate::infrastructure::Infrastructure { rate_limit: Some(Policy { limit: 1, window: Duration::from_secs(60) }), ..Default::default() };
        let runtime = crate::server::Runtime {
            infrastructure,
            db_pool: None,
            admission: None,
            realtime_slots: tokio::sync::Semaphore::new(8),
            realtime_preauth: tokio::sync::Semaphore::new(8),
            object_slots: tokio::sync::Semaphore::new(4),
            db_url: aip_test_support::test_database_url!().into(),
            broker: None,
            enable_file_uploads: false,
            fault_injection: false,
            extensions: None,
            write_extensions: false,
            extension_slots: tokio::sync::Semaphore::new(4),
            principal_slots: crate::slots::PrincipalSlotSet::unlimited(),
            options: crate::server::ServerOptions::default(),
            authenticator: Some(Arc::new(DurableAuth)),
            deployment: Some(crate::server::DeploymentFence::new(schema.clone(), "a".repeat(64)).unwrap()),
            otlp: None,
        };
        let facts = json!({"resources":{}});
        let fingerprint = spike_v5_sdk::contract_fingerprint_with_wire(&facts, spike_v2_read::id_wire::IdWire::Legacy).into();
        let server = crate::server::listen_with_fingerprint(
            facts,
            spike_v2_read::id_wire::IdWire::Legacy,
            "127.0.0.1:0".parse().unwrap(),
            runtime,
            Some(fingerprint),
        )
        .await
        .unwrap();
        let mut first = browser_socket(server.address).await;
        first.send(Message::Text(json!({"type":"auth","token":"admission-test"}).to_string().into())).await.unwrap();
        let first_reply = tokio::time::timeout(Duration::from_secs(2), first.next()).await.unwrap().unwrap().unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&first_reply.into_text().unwrap()).unwrap(), json!({"type":"authenticated"}));
        drop(first);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let mut second = browser_socket(server.address).await;
        second.send(Message::Text(json!({"type":"auth","token":"admission-test"}).to_string().into())).await.unwrap();
        let second_reply = tokio::time::timeout(Duration::from_secs(2), second.next()).await.unwrap().unwrap().unwrap();
        let second_reply: serde_json::Value = serde_json::from_str(&second_reply.into_text().unwrap()).unwrap();
        assert_eq!(second_reply["type"], "error");
        assert_eq!(second_reply["code"], "WIRE.RATE_LIMITED");
        drop(second);
        server.shutdown().await.unwrap();
        let db = pool.acquire().await.unwrap();
        db.batch_execute(&format!(
            "DROP SCHEMA {schema} CASCADE; DROP SCHEMA IF EXISTS {} CASCADE",
            aip_execution::infrastructure_schema(&schema).unwrap()
        ))
        .await
        .unwrap();
        db.release().await.unwrap();
        pool.close();
    }

    #[tokio::test]
    async fn rate_limit_rejects_prototype_without_durable_auth_at_startup() {
        let infrastructure =
            crate::infrastructure::Infrastructure { rate_limit: Some(Policy { limit: 1, window: Duration::from_secs(60) }), ..Default::default() };
        let runtime = crate::server::Runtime {
            infrastructure,
            db_pool: None,
            admission: None,
            realtime_slots: tokio::sync::Semaphore::new(8),
            realtime_preauth: tokio::sync::Semaphore::new(8),
            object_slots: tokio::sync::Semaphore::new(4),
            db_url: aip_test_support::test_database_url!().into(),
            broker: None,
            enable_file_uploads: false,
            fault_injection: false,
            extensions: None,
            write_extensions: false,
            extension_slots: tokio::sync::Semaphore::new(4),
            principal_slots: crate::slots::PrincipalSlotSet::unlimited(),
            options: crate::server::ServerOptions::default(),
            authenticator: None,
            deployment: None,
            otlp: None,
        };
        let result = crate::server::listen_with_fingerprint(
            json!({"schema":"aip_prototype","resources":{}}),
            spike_v2_read::id_wire::IdWire::Legacy,
            "127.0.0.1:0".parse().unwrap(),
            runtime,
            None,
        )
        .await;
        match result {
            Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput),
            Ok(server) => panic!("unexpected server startup: {}", server.address),
        }
    }

    #[test]
    fn principal_quota_stays_stable_across_session_generation_changes() {
        let make_session = |min_iat, actor_id| {
            crate::auth::Session::new_durable(
                crate::auth::DurablePrincipal {
                    issuer: "https://issuer.example".into(),
                    subject: "subject-1".into(),
                    actor_id,
                    issued_at: min_iat,
                    min_iat,
                },
                i64::MAX,
            )
            .unwrap()
        };
        let current = make_session(1, 42);
        let renewed = make_session(10, 42);
        let other_account = make_session(1, 43);
        assert_eq!(principal(Some(&current)), principal(Some(&renewed)));
        assert_ne!(principal(Some(&current)), principal(Some(&other_account)));
    }

    fn rate_policy(extra: serde_json::Value) -> Result<RatePolicy, serde_json::Error> {
        let mut base = serde_json::json!({"name":"p","scope":"tenant","routes":["read"],"limit":10,"window_ms":1000});
        base.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        serde_json::from_value(base)
    }

    #[test]
    fn rate_policy_declarations_are_validated_before_anything_is_served() {
        assert!(validate_policies(&[rate_policy(serde_json::json!({})).unwrap()]).is_ok());
        let cost = rate_policy(serde_json::json!({"unit":"cost","actions":["Note"]})).unwrap();
        assert!(validate_policies(&[cost]).is_ok(), "a cost budget may name read resources");
        for (extra, why) in [
            (serde_json::json!({"name":""}), "empty name"),
            (serde_json::json!({"name":"Bad Name"}), "characters"),
            (serde_json::json!({"limit":0}), "zero limit"),
            (serde_json::json!({"limit":1_000_001}), "limit too large"),
            (serde_json::json!({"window_ms":99}), "window too short"),
            (serde_json::json!({"routes":[]}), "no routes"),
            (serde_json::json!({"routes":["reads"]}), "unknown route class"),
            (serde_json::json!({"unit":"cost","routes":["write"]}), "cost applies to reads"),
            (serde_json::json!({"actions":[""]}), "empty action"),
        ] {
            assert!(validate_policies(&[rate_policy(extra).unwrap()]).is_err(), "{why}");
        }
        for unknown in [serde_json::json!({"scope":"galaxy"}), serde_json::json!({"unit":"bytes"}), serde_json::json!({"burst":3})] {
            assert!(rate_policy(unknown).is_err(), "unknown scope, unit or key is a parse error, never ignored");
        }
        let one = rate_policy(serde_json::json!({})).unwrap();
        assert!(validate_policies(&[one.clone(), one.clone()]).is_err(), "names are unique");
        let many: Vec<_> = (0..=MAX_POLICIES).map(|n| RatePolicy { name: format!("p{n}"), ..one.clone() }).collect();
        assert!(validate_policies(&many).is_err(), "the policies and the principal limit must fit one atomic admission");
    }
}
