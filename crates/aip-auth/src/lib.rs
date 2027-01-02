use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, errors::ErrorKind};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{io::AsyncReadExt, sync::Mutex};

pub mod issuer;
pub mod multi;

const MAX_JWKS_BYTES: usize = 256 * 1024;
const MAX_TOKEN_BYTES: usize = 4096;
const KEY_TTL: Duration = Duration::from_secs(60);
const UNKNOWN_KID_REFRESH: Duration = Duration::from_secs(5);
/// Oldest cached key set that may still verify tokens while the key endpoint is unreachable.
const MAX_STALE_KEYS: Duration = Duration::from_secs(300);
const REMOTE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_DISCOVERY_BYTES: usize = 64 * 1024;
const DB_TIMEOUT: Duration = Duration::from_secs(5);
/// Principal lookups open their own connection. Without a bound, a flood of correctly signed tokens for unknown
/// subjects (checked before any rate limit) opens one PostgreSQL connection per request until `max_connections`.
const MAX_LOOKUP_CONNECTIONS: usize = 16;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub issuer: String,
    pub audience: String,
    pub jwks: JwksSource,
    #[serde(default)]
    pub provisioning: ProvisioningConfig,
    /// More identity providers next to the one above (`auth.issuers`, see [`multi`]). Omitted: the single issuer above, exactly as before.
    #[serde(default)]
    pub issuers: Vec<multi::IssuerConfig>,
    /// Which credential kinds may call which routes (`auth.route_policies`, see `spike_v6_transport::route_policy`). Omitted: none narrowed.
    #[serde(default)]
    pub route_policies: Vec<spike_v6_transport::route_policy::RoutePolicy>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProvisioningConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_actor_resource")]
    pub actor_resource: String,
    #[serde(default = "default_username_claim")]
    pub username_claim: String,
    #[serde(default = "default_email_claim")]
    pub email_claim: String,
    #[serde(default = "default_true")]
    pub require_email_verified: bool,
    #[serde(default)]
    pub fixed_defaults: ProvisioningFixedDefaults,
}

impl Default for ProvisioningConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            actor_resource: default_actor_resource(),
            username_claim: default_username_claim(),
            email_claim: default_email_claim(),
            require_email_verified: default_true(),
            fixed_defaults: ProvisioningFixedDefaults::default(),
        }
    }
}

fn default_actor_resource() -> String {
    "User".to_string()
}
fn default_username_claim() -> String {
    "preferred_username".to_string()
}
fn default_email_claim() -> String {
    "email".to_string()
}
fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProvisioningFixedDefaults {
    #[serde(default = "default_primary_group")]
    pub primary_group_name: String,
    #[serde(default = "default_true")]
    pub activated: bool,
}

impl Default for ProvisioningFixedDefaults {
    fn default() -> Self {
        Self { primary_group_name: default_primary_group(), activated: default_true() }
    }
}

fn default_primary_group() -> String {
    "Member".to_string()
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum JwksSource {
    File { path: PathBuf },
    Https { url: String },
}

#[derive(Debug, PartialEq, Eq)]
pub enum AuthError {
    /// Refused without a more specific class.
    Invalid,
    /// Refused for a named reason (`auth.bad_signature`, `auth.principal_unbound`, ...). The caller of the service still sees only the
    /// generic `WIRE.UNAUTHENTICATED`; the class goes to the request log and to `developer_diagnostics` responses.
    Rejected(&'static str),
    Expired,
    Unavailable,
}

impl AuthError {
    /// The error as the transport sees it, keeping the named reason.
    pub fn into_transport(self) -> spike_v6_transport::auth::AuthError {
        match self {
            AuthError::Invalid => spike_v6_transport::auth::AuthError::BadSignature,
            AuthError::Rejected(cause) => spike_v6_transport::auth::AuthError::Rejected(cause),
            AuthError::Expired => spike_v6_transport::auth::AuthError::Expired,
            AuthError::Unavailable => spike_v6_transport::auth::AuthError::Unavailable,
        }
    }
}

/// Safe operational metadata returned after a read-only OIDC discovery and JWKS check.
#[derive(Debug, PartialEq, Eq)]
pub struct OidcReadiness {
    pub key_count: usize,
    pub algorithms: Vec<String>,
}

/// A bounded, read-only probe for the explicitly configured issuer and optional discovery URL.
/// Failures expose only a fixed stage name, never a URL, body, key or credential.
#[derive(Debug, PartialEq, Eq)]
pub struct OidcReadinessFailure {
    pub stage: &'static str,
}

pub async fn oidc_readiness(expected_issuer: &str, discovery_endpoint: Option<&str>) -> Result<OidcReadiness, OidcReadinessFailure> {
    let issuer = validate_https_url(expected_issuer, "input")?;
    let discovery_url = match discovery_endpoint {
        Some(value) => validate_https_url(value, "input")?,
        None => {
            let mut base = issuer.clone();
            let path = base.path().trim_end_matches('/');
            base.set_path(&format!("{path}/.well-known/openid-configuration"));
            base
        }
    };
    let mut builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(REMOTE_TIMEOUT);
    if let Some(ca_path) = std::env::var_os("SSL_CERT_FILE").or_else(|| std::env::var_os("AIP_AUTH_CA_PEM"))
        && let Ok(bytes) = std::fs::read(ca_path)
        && let Ok(certificate) = reqwest::Certificate::from_pem(&bytes)
    {
        builder = builder.add_root_certificate(certificate);
    }
    let http = builder.build().map_err(|_| OidcReadinessFailure { stage: "discovery" })?;
    oidc_readiness_with_client(expected_issuer, discovery_url.as_str(), &http).await
}

pub async fn oidc_readiness_with_client(
    expected_issuer: &str,
    discovery_endpoint: &str,
    http: &reqwest::Client,
) -> Result<OidcReadiness, OidcReadinessFailure> {
    validate_https_url(expected_issuer, "input")?;
    let discovery_url = validate_https_url(discovery_endpoint, "input")?;
    let discovery_bytes = read_bounded_https(&discovery_url, http, MAX_DISCOVERY_BYTES, "discovery").await?;
    let discovery: Value = serde_json::from_slice(&discovery_bytes).map_err(|_| OidcReadinessFailure { stage: "discovery" })?;
    let issuer = discovery.get("issuer").and_then(Value::as_str).ok_or(OidcReadinessFailure { stage: "discovery" })?;
    if issuer != expected_issuer {
        return Err(OidcReadinessFailure { stage: "issuer" });
    }
    let jwks_uri = discovery.get("jwks_uri").and_then(Value::as_str).ok_or(OidcReadinessFailure { stage: "jwks_uri" })?;
    let jwks_url = validate_https_url(jwks_uri, "jwks_uri")?;
    let jwks = read_bounded_https(&jwks_url, http, MAX_JWKS_BYTES, "jwks").await?;
    validate_public_jwks(&jwks)?;
    let keys = parse_jwks(&jwks).map_err(|_| OidcReadinessFailure { stage: "jwks" })?;
    Ok(OidcReadiness { key_count: keys.len(), algorithms: vec!["RS256".to_owned()] })
}

fn validate_public_jwks(bytes: &[u8]) -> Result<(), OidcReadinessFailure> {
    let document: Value = serde_json::from_slice(bytes).map_err(|_| OidcReadinessFailure { stage: "jwks" })?;
    let items = document
        .get("keys")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty() && items.len() <= 32)
        .ok_or(OidcReadinessFailure { stage: "jwks" })?;
    const PRIVATE_FIELDS: [&str; 8] = ["d", "p", "q", "dp", "dq", "qi", "oth", "k"];
    if items.iter().any(|item| PRIVATE_FIELDS.iter().any(|field| item.get(*field).is_some())) {
        return Err(OidcReadinessFailure { stage: "jwks" });
    }
    Ok(())
}

fn validate_https_url(value: &str, stage: &'static str) -> Result<reqwest::Url, OidcReadinessFailure> {
    let url = reqwest::Url::parse(value).map_err(|_| OidcReadinessFailure { stage })?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(OidcReadinessFailure { stage });
    }
    Ok(url)
}

async fn read_bounded_https(url: &reqwest::Url, http: &reqwest::Client, limit: usize, stage: &'static str) -> Result<Vec<u8>, OidcReadinessFailure> {
    let mut response = http.get(url.clone()).send().await.map_err(|_| OidcReadinessFailure { stage })?;
    if !response.status().is_success() || response.content_length().is_some_and(|size| size > limit as u64) {
        return Err(OidcReadinessFailure { stage });
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| OidcReadinessFailure { stage })? {
        if body.len().saturating_add(chunk.len()) > limit {
            return Err(OidcReadinessFailure { stage });
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct VerifiedClaims {
    pub issuer: String,
    pub subject: String,
    pub issued_at: i64,
    pub expires_at: i64,
    pub claims: HashMap<String, Value>,
}

struct KeyState {
    keys: HashMap<String, Arc<DecodingKey>>,
    loaded: Instant,
    last_attempt: Option<Instant>,
    failed_until: Option<Instant>,
    /// Size, modification time and inode of the JWKS file the cached keys came from.
    file_stamp: Option<FileStamp>,
}

type FileStamp = (u64, SystemTime, u64);

/// A cheap change detector for the JWKS file, so tokens do not re-read and re-parse it every time.
fn stamp_of(metadata: &std::fs::Metadata) -> Option<FileStamp> {
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(metadata);
    #[cfg(not(unix))]
    let inode = 0;
    Some((metadata.len(), metadata.modified().ok()?, inode))
}

#[cfg(test)]
fn file_stamp(path: &std::path::Path) -> Option<FileStamp> {
    std::fs::metadata(path).ok().and_then(|metadata| stamp_of(&metadata))
}

enum Lookup<'a> {
    Pooled(spike_v6_transport::pool::PooledConnection),
    Private(spike_v2_read::OwnedConnection, #[allow(dead_code)] tokio::sync::SemaphorePermit<'a>),
}

impl Lookup<'_> {
    fn client(&self) -> &tokio_postgres::Client {
        match self {
            Self::Pooled(connection) => connection,
            Self::Private(connection, _) => connection,
        }
    }

    /// Do not wait indefinitely for rollback behind an unanswered SQL
    /// request. If rollback cannot be acknowledged, discard the lease.
    async fn rollback(self) {
        if matches!(tokio::time::timeout(DB_TIMEOUT, self.client().batch_execute("ROLLBACK")).await, Ok(Ok(()))) {
            self.finish().await;
        }
    }

    /// Returns a pooled connection for reuse; a private one is simply dropped.
    async fn finish(self) {
        if let Self::Pooled(connection) = self {
            let _ = connection.release().await;
        }
    }
}

/// A connection for look-ups that a wrapping authenticator makes next to the principal look-up (the built-in account provider checks the
/// login session and API-key rows with it). It shares this authenticator's pool, limits and deadline.
pub struct AuthLookup<'a>(Lookup<'a>);

impl AuthLookup<'_> {
    pub fn client(&self) -> &tokio_postgres::Client {
        self.0.client()
    }

    pub async fn finish(self) {
        self.0.finish().await
    }
}

// The private semaphore wait and connection handshake share one budget.
// Tokio may return a ready value at the deadline; reject it rather than
// handing an already-expired connection to authentication.
async fn before_lookup_deadline<T, E>(deadline: tokio::time::Instant, future: impl Future<Output = Result<T, E>>) -> Result<T, AuthError> {
    if tokio::time::Instant::now() >= deadline {
        return Err(AuthError::Unavailable);
    }
    let value = tokio::time::timeout_at(deadline, future).await.map_err(|_| AuthError::Unavailable)?.map_err(|_| AuthError::Unavailable)?;
    if tokio::time::Instant::now() >= deadline {
        return Err(AuthError::Unavailable);
    }
    Ok(value)
}

enum CacheDecision {
    Use(Arc<DecodingKey>),
    Reject(AuthError),
    Refresh,
}

/// One issuer's key set as the verifier reads it: the source, the cache, the single-flight lock for refreshes and the HTTP client.
/// The primary issuer and every `auth.issuers` entry own separate caches, so one provider's outage or key churn never reaches another.
struct KeySource<'a> {
    jwks: &'a JwksSource,
    keys: &'a Mutex<KeyState>,
    refresh: &'a Mutex<()>,
    http: &'a reqwest::Client,
}

impl KeySource<'_> {
    async fn key_for(&self, kid: &str) -> Result<Arc<DecodingKey>, AuthError> {
        match self.jwks {
            JwksSource::File { path } => self.file_key(path, kid).await,
            JwksSource::Https { .. } => self.remote_key(kid).await,
        }
    }

    /// File mode re-reads the file only when its size, modification time or inode changed, so a token costs one `stat`.
    async fn file_key(&self, path: &std::path::Path, kid: &str) -> Result<Arc<DecodingKey>, AuthError> {
        let mut state = self.keys.lock().await;
        // Observe the file after acquiring the cache lock, not before
        // waiting behind another reload that may have installed new keys.
        let stamp = tokio::time::timeout(REMOTE_TIMEOUT, tokio::fs::metadata(path))
            .await
            .map_err(|_| AuthError::Unavailable)?
            .ok()
            .and_then(|metadata| if metadata.is_file() { stamp_of(&metadata) } else { None });
        if stamp.is_none() || stamp != state.file_stamp {
            let (bytes, loaded_stamp) = read_stamped_jwks(path).await?;
            let fresh = parse_jwks(&bytes)?;
            state.keys = fresh;
            state.loaded = Instant::now();
            state.file_stamp = Some(loaded_stamp);
        }
        state.keys.get(kid).cloned().ok_or(AuthError::Rejected("auth.unknown_kid"))
    }

    /// Decides whether `kid` can be answered from the cache or needs a fetch. Never touches the network.
    async fn cache_decision(&self, kid: &str) -> CacheDecision {
        let state = self.keys.lock().await;
        let age = state.loaded.elapsed();
        let known = state.keys.get(kid).cloned();
        if let Some(key) = known.as_ref().filter(|_| age < KEY_TTL) {
            return CacheDecision::Use(key.clone());
        }
        if state.failed_until.is_some_and(|until| Instant::now() < until) {
            // The key endpoint just failed. A key we already hold keeps working for a bounded time; nothing else can be decided.
            return match known {
                Some(key) if age < MAX_STALE_KEYS => CacheDecision::Use(key),
                _ => CacheDecision::Reject(AuthError::Unavailable),
            };
        }
        if known.is_none() && state.last_attempt.is_some_and(|at| at.elapsed() < UNKNOWN_KID_REFRESH) {
            // Unauthenticated senders choose the kid, so unknown kids may trigger a fetch only every few seconds.
            return CacheDecision::Reject(AuthError::Rejected("auth.unknown_kid"));
        }
        CacheDecision::Refresh
    }

    async fn remote_key(&self, kid: &str) -> Result<Arc<DecodingKey>, AuthError> {
        match self.cache_decision(kid).await {
            CacheDecision::Use(key) => return Ok(key),
            CacheDecision::Reject(error) => return Err(error),
            CacheDecision::Refresh => {}
        }
        let _single_flight = self.refresh.lock().await;
        // Another request may have refreshed (or failed) while this one waited for its turn.
        match self.cache_decision(kid).await {
            CacheDecision::Use(key) => return Ok(key),
            CacheDecision::Reject(error) => return Err(error),
            CacheDecision::Refresh => {}
        }
        self.keys.lock().await.last_attempt = Some(Instant::now());
        let fetched = read_jwks(self.jwks, self.http).await.and_then(|bytes| parse_jwks(&bytes));
        let mut state = self.keys.lock().await;
        match fetched {
            Ok(fresh) => {
                state.keys = fresh;
                state.loaded = Instant::now();
                state.failed_until = None;
                state.keys.get(kid).cloned().ok_or(AuthError::Rejected("auth.unknown_kid"))
            }
            Err(error) => {
                state.failed_until = Some(Instant::now() + UNKNOWN_KID_REFRESH);
                match state.keys.get(kid) {
                    Some(key) if state.loaded.elapsed() < MAX_STALE_KEYS => Ok(key.clone()),
                    _ => Err(error),
                }
            }
        }
    }
}

/// One `auth.issuers` entry at run time: what it accepts and its own key cache.
struct ExtraIssuer {
    name: String,
    issuer: String,
    audience: Vec<String>,
    jwks: JwksSource,
    skew: i64,
    keys: Mutex<KeyState>,
    refresh: Mutex<()>,
}

/// The issuer a token is verified against: its settings and where its keys are cached.
struct Selected<'a> {
    issuer: &'a str,
    audience: Vec<&'a str>,
    skew: i64,
    source: KeySource<'a>,
}

pub struct AuthenticatorImpl {
    actor_resource_sql: Option<String>,
    config: Config,
    db_url: String,
    schema: String,
    http: reqwest::Client,
    keys: Mutex<KeyState>,
    /// Single flight for remote key refreshes; the network fetch must not run under the `keys` lock.
    refresh: Mutex<()>,
    lookups: tokio::sync::Semaphore,
    /// The server's own pool, handed over by `use_pool`; principal lookups prefer it to private connections.
    pool: std::sync::OnceLock<Arc<spike_v6_transport::pool::ConnectionPool>>,
    /// `auth.issuers`: further providers, each with its own audience, keys and cache. Empty means the single-issuer verifier of before.
    extra: Vec<ExtraIssuer>,
    /// Issuer strings that own principals but verify no token here (the built-in accounts' namespace in server-session cookie mode).
    /// A durable grant under one of them is valid; a bearer naming one as `iss` is not.
    namespaces: Vec<String>,
}

/// A COMMIT that the database answered with an error did not persist the provisioned actor, exactly like one that timed out.
fn commit_succeeded<E>(outcome: Result<Result<(), E>, tokio::time::error::Elapsed>) -> bool {
    matches!(outcome, Ok(Ok(())))
}

fn now_secs() -> Result<i64, AuthError> {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| AuthError::Unavailable)?.as_secs();
    i64::try_from(seconds).map_err(|_| AuthError::Unavailable)
}

fn valid_identifier(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 63
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

fn parse_jwks(bytes: &[u8]) -> Result<HashMap<String, Arc<DecodingKey>>, AuthError> {
    if bytes.len() > MAX_JWKS_BYTES {
        return Err(AuthError::Unavailable);
    }
    let json: Value = serde_json::from_slice(bytes).map_err(|_| AuthError::Unavailable)?;
    let items = json.get("keys").and_then(Value::as_array).ok_or(AuthError::Unavailable)?;
    if items.is_empty() || items.len() > 32 {
        return Err(AuthError::Unavailable);
    }
    let mut out = HashMap::new();
    let mut seen = HashSet::new();
    for item in items {
        let kid = item.get("kid").and_then(Value::as_str).ok_or(AuthError::Unavailable)?;
        if kid.is_empty() || kid.len() > 128 || kid.bytes().any(|b| b.is_ascii_control()) || !seen.insert(kid) {
            return Err(AuthError::Unavailable);
        }
        // A public JWKS must not contain private material, including keys we
        // would otherwise skip. Malformed optional metadata is not omission.
        if ["d", "p", "q", "dp", "dq", "qi", "oth", "k"].iter().any(|name| item.get(*name).is_some()) {
            return Err(AuthError::Unavailable);
        }
        let kty = item.get("kty").and_then(Value::as_str).ok_or(AuthError::Unavailable)?;
        let alg = item.get("alg").map(|value| value.as_str().ok_or(AuthError::Unavailable)).transpose()?;
        let usage = item.get("use").map(|value| value.as_str().ok_or(AuthError::Unavailable)).transpose()?;
        // Validate metadata shape even for keys not used by RS256.
        // Other algorithms may legitimately advertise other operations.
        let operations = item.get("key_ops").map(|value| value.as_array().ok_or(AuthError::Unavailable)).transpose()?;
        if let Some(operations) = operations {
            let mut seen_ops = HashSet::new();
            for operation in operations {
                let operation = operation.as_str().filter(|value| !value.is_empty()).ok_or(AuthError::Unavailable)?;
                if !seen_ops.insert(operation) {
                    return Err(AuthError::Unavailable);
                }
            }
        }
        if kty != "RSA" || alg.is_some_and(|alg| alg != "RS256") || usage.is_some_and(|usage| usage != "sig") {
            continue;
        }
        if operations.is_some_and(|operations| operations.len() != 1 || operations[0].as_str() != Some("verify")) {
            return Err(AuthError::Unavailable);
        }
        let n = item.get("n").and_then(Value::as_str).ok_or(AuthError::Unavailable)?;
        let e = item.get("e").and_then(Value::as_str).ok_or(AuthError::Unavailable)?;
        let modulus = URL_SAFE_NO_PAD.decode(n).map_err(|_| AuthError::Unavailable)?;
        let exponent = URL_SAFE_NO_PAD.decode(e).map_err(|_| AuthError::Unavailable)?;
        let bits = modulus.first().map(|first| (modulus.len() - 1) * 8 + (8 - first.leading_zeros() as usize)).unwrap_or(0);
        let exponent_value = exponent.iter().fold(0u64, |value, byte| (value << 8) | u64::from(*byte));
        if modulus.first() == Some(&0)
            || !(2048..=4096).contains(&bits)
            || exponent.is_empty()
            || exponent.len() > 8
            || exponent.first() == Some(&0)
            || exponent_value < 3
            || exponent_value % 2 == 0
        {
            return Err(AuthError::Unavailable);
        }
        let key = DecodingKey::from_rsa_components(n, e).map_err(|_| AuthError::Unavailable)?;
        out.insert(kid.to_string(), Arc::new(key));
    }
    if out.is_empty() {
        return Err(AuthError::Unavailable);
    }
    Ok(out)
}

/// Read bytes and their stamp from the same open file, then verify the
/// path still names that file. Never label an old key set with a newer
/// replacement file's stamp, including during authenticator startup.
async fn read_stamped_jwks(path: &std::path::Path) -> Result<(Vec<u8>, FileStamp), AuthError> {
    tokio::time::timeout(REMOTE_TIMEOUT, async {
        let path_metadata = tokio::fs::metadata(path).await.map_err(|_| AuthError::Unavailable)?;
        if !path_metadata.is_file() || path_metadata.len() > MAX_JWKS_BYTES as u64 {
            return Err(AuthError::Unavailable);
        }
        let mut file = tokio::fs::File::open(path).await.map_err(|_| AuthError::Unavailable)?;
        let before = file.metadata().await.map_err(|_| AuthError::Unavailable)?;
        if !before.is_file() || before.len() > MAX_JWKS_BYTES as u64 {
            return Err(AuthError::Unavailable);
        }
        let stamp = stamp_of(&before).ok_or(AuthError::Unavailable)?;
        let mut bytes = Vec::new();
        (&mut file).take((MAX_JWKS_BYTES + 1) as u64).read_to_end(&mut bytes).await.map_err(|_| AuthError::Unavailable)?;
        let after = file.metadata().await.map_err(|_| AuthError::Unavailable)?;
        let current = tokio::fs::metadata(path).await.map_err(|_| AuthError::Unavailable)?;
        if bytes.len() > MAX_JWKS_BYTES || bytes.len() as u64 != before.len() || stamp_of(&after) != Some(stamp) || stamp_of(&current) != Some(stamp)
        {
            return Err(AuthError::Unavailable);
        }
        Ok((bytes, stamp))
    })
    .await
    .map_err(|_| AuthError::Unavailable)?
}

async fn read_jwks(source: &JwksSource, http: &reqwest::Client) -> Result<Vec<u8>, AuthError> {
    match source {
        JwksSource::File { path } => read_stamped_jwks(path).await.map(|(bytes, _)| bytes),
        JwksSource::Https { url } => {
            let mut response = http.get(url).send().await.map_err(|_| AuthError::Unavailable)?;
            if !response.status().is_success() || response.content_length().is_some_and(|n| n > MAX_JWKS_BYTES as u64) {
                return Err(AuthError::Unavailable);
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| AuthError::Unavailable)? {
                if bytes.len().saturating_add(chunk.len()) > MAX_JWKS_BYTES {
                    return Err(AuthError::Unavailable);
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(bytes)
        }
    }
}

/// Why an authenticator could not be built. `reason` is a fixed sentence that names the offending setting but
/// never its value, so an operator or an AI can repair the file and the log of a failed start holds no secret.
#[derive(Debug, PartialEq, Eq)]
pub struct ConfigFailure {
    pub kind: AuthError,
    pub reason: &'static str,
}

fn invalid(reason: &'static str) -> ConfigFailure {
    ConfigFailure { kind: AuthError::Invalid, reason }
}

fn unavailable(reason: &'static str) -> ConfigFailure {
    ConfigFailure { kind: AuthError::Unavailable, reason }
}

/// An issuer string is an https URL with a host and no credentials, query or fragment. Shared by `auth.issuer`, `auth.issuers[]` and
/// the built-in accounts' own issuer (`accounts.issuer`), which is a name that is never fetched.
pub fn validate_issuer_url(issuer: &str) -> Result<(), ConfigFailure> {
    let issuer = reqwest::Url::parse(issuer).map_err(|_| invalid("issuer가 URL이 아님"))?;
    if issuer.scheme() != "https" {
        return Err(invalid("issuer는 https여야 함"));
    }
    if issuer.host_str().is_none() {
        return Err(invalid("issuer에 호스트가 없음"));
    }
    if !issuer.username().is_empty() || issuer.password().is_some() {
        return Err(invalid("issuer에 자격 증명을 넣을 수 없음"));
    }
    if issuer.fragment().is_some() || issuer.query().is_some() {
        return Err(invalid("issuer에 query·fragment를 넣을 수 없음"));
    }
    Ok(())
}

pub(crate) fn validate_issuer_parts(issuer: &str, audiences: &[&str], jwks: &JwksSource) -> Result<(), ConfigFailure> {
    if audiences.is_empty() || audiences.iter().any(|audience| audience.is_empty() || audience.len() > 256) {
        return Err(invalid("audience는 1~256바이트여야 함"));
    }
    validate_issuer_url(issuer)?;
    match jwks {
        JwksSource::File { path } if path.as_os_str().is_empty() => return Err(invalid("jwks.path가 비어 있음")),
        JwksSource::Https { url } => {
            let parsed = reqwest::Url::parse(url).map_err(|_| invalid("jwks.url이 URL이 아님"))?;
            if parsed.scheme() != "https" || parsed.host_str().is_none() {
                return Err(invalid("jwks.url은 호스트가 있는 https여야 함"));
            }
            if !parsed.username().is_empty() || parsed.password().is_some() || parsed.fragment().is_some() {
                return Err(invalid("jwks.url에 자격 증명·fragment를 넣을 수 없음"));
            }
        }
        _ => {}
    }
    Ok(())
}

/// The first key set of one issuer. A provider whose keys cannot be read at start stops the start, for every issuer alike: serving
/// with an issuer that can verify nothing would only turn its users away later and less visibly.
async fn load_initial_keys(
    jwks: &JwksSource,
    http: &reqwest::Client,
) -> Result<(HashMap<String, Arc<DecodingKey>>, Option<FileStamp>), ConfigFailure> {
    let loaded = match jwks {
        JwksSource::File { path } => read_stamped_jwks(path).await.map(|(bytes, stamp)| (bytes, Some(stamp))),
        JwksSource::Https { .. } => read_jwks(jwks, http).await.map(|bytes| (bytes, None)),
    };
    let (document, stamp) = loaded.map_err(|_| match jwks {
        JwksSource::File { .. } => unavailable("jwks.path 파일을 읽을 수 없음(없음, 일반 파일 아님, 크기 상한 초과, 읽기 기한 초과 중 하나)"),
        JwksSource::Https { .. } => unavailable("jwks.url에서 공개키 집합을 받지 못함(연결, TLS, 성공 상태 코드, 크기 상한, 기한 중 하나)"),
    })?;
    let keys = parse_jwks(&document)
        .map_err(|_| unavailable("공개키 집합(JWKS) 형식 오류: 키가 하나 이상이고 각 키가 RSA 서명용 kid·n·e와 지원 알고리즘을 가져야 함"))?;
    Ok((keys, stamp))
}

impl Config {
    /// Static shape admission shared by preflight and both runtime adapters.
    /// No filesystem, network, database or secret resolution occurs here.
    pub fn validate_shape(&self) -> Result<(), ConfigFailure> {
        validate_issuer_parts(&self.issuer, &[self.audience.as_str()], &self.jwks)?;
        if self.provisioning.enabled {
            if !valid_identifier(&self.provisioning.actor_resource) {
                return Err(invalid("provisioning actor_resource가 유효한 식별자가 아님"));
            }
            if self.provisioning.username_claim.is_empty() {
                return Err(invalid("provisioning username_claim이 비어 있음"));
            }
            if self.provisioning.email_claim.is_empty() {
                return Err(invalid("provisioning email_claim이 비어 있음"));
            }
            if self.provisioning.fixed_defaults.primary_group_name.is_empty() {
                return Err(invalid("provisioning fixed_defaults.primary_group_name이 비어 있음"));
            }
        }
        multi::validate_entries(self)?;
        Ok(())
    }
}

impl AuthenticatorImpl {
    /// Configure from checked server facts, never from a request. Infrastructure handles stay numeric.
    pub fn with_resource_actor(mut self, facts: &serde_json::Value) -> Self {
        let actor = facts["actor"].as_str().unwrap_or("principal");
        let uuid = spike_v2_read::id_wire::id_kind(facts, actor) == "uuid";
        if uuid || (!facts["externalStorage"].is_null() && facts["actorMode"] != "principal") {
            let table = spike_v2_read::sqlgen::snake(actor);
            let lookup = if uuid {
                format!("SELECT i.resource_id FROM \"{}\".aip_actor_identities i WHERE i.id=p.actor_id", self.schema)
            } else {
                "SELECT p.actor_id".into()
            };
            self.actor_resource_sql = Some(format!("SELECT a.id::text FROM \"{}\".{table} a WHERE a.id=({lookup})", self.schema));
        }
        self
    }

    pub async fn new(config: Config, db_url: String, schema: String) -> Result<Self, AuthError> {
        Self::new_explained(config, db_url, schema).await.map_err(|failure| failure.kind)
    }

    /// Builds an authenticator from verified configuration and database settings.
    ///
    /// Custom CA certificates are read from the environment: `SSL_CERT_FILE` takes precedence,
    /// falling back to `AIP_AUTH_CA_PEM`. If the specified file cannot be read or parsed, it is
    /// ignored (.ok()) and client construction continues with standard WebPKI root certificates.
    /// Untrusted root certificates and hostname mismatches remain rejected under all settings.
    pub async fn new_explained(config: Config, db_url: String, schema: String) -> Result<Self, ConfigFailure> {
        Self::new_explained_with_lookup(config, db_url, schema, &|name| std::env::var(name).ok()).await
    }

    pub(crate) async fn new_explained_with_lookup(
        config: Config,
        db_url: String,
        schema: String,
        lookup: &impl Fn(&str) -> Option<String>,
    ) -> Result<Self, ConfigFailure> {
        if !valid_identifier(&schema) {
            return Err(invalid("배포 schema 이름이 올바르지 않음"));
        }
        config.validate_shape()?;
        if db_url.is_empty() {
            return Err(invalid("DB 연결 문자열이 비어 있음"));
        }
        let mut http_builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(REMOTE_TIMEOUT);
        let custom_ca = lookup("SSL_CERT_FILE")
            .or_else(|| lookup("AIP_AUTH_CA_PEM"))
            .and_then(|ca_path| std::fs::read(ca_path).ok())
            .and_then(|bytes| reqwest::Certificate::from_pem(&bytes).ok());
        if let Some(root) = custom_ca {
            http_builder = http_builder.add_root_certificate(root);
        }
        let http = http_builder.build().map_err(|_| unavailable("HTTP client를 만들 수 없음"))?;
        let (keys, loaded_stamp) = load_initial_keys(&config.jwks, &http).await?;
        let mut extra = Vec::with_capacity(config.issuers.len());
        for entry in &config.issuers {
            let (keys, stamp) = load_initial_keys(&entry.jwks, &http).await?;
            extra.push(ExtraIssuer {
                name: entry.name.clone(),
                issuer: entry.issuer.clone(),
                audience: entry.audience.values().into_iter().map(str::to_owned).collect(),
                jwks: entry.jwks.clone(),
                skew: i64::from(entry.clock_skew_secs),
                keys: Mutex::new(KeyState { keys, loaded: Instant::now(), last_attempt: None, failed_until: None, file_stamp: stamp }),
                refresh: Mutex::new(()),
            });
        }
        let now = Instant::now();
        Ok(Self {
            actor_resource_sql: None,
            config,
            db_url,
            schema,
            http,
            keys: Mutex::new(KeyState { keys, loaded: now, last_attempt: None, failed_until: None, file_stamp: loaded_stamp }),
            refresh: Mutex::new(()),
            lookups: tokio::sync::Semaphore::new(MAX_LOOKUP_CONNECTIONS),
            pool: std::sync::OnceLock::new(),
            extra,
            namespaces: Vec::new(),
        })
    }

    /// A bounded principal-lookup connection. `shared_pool` is true only where the caller holds no pool connection of
    /// its own: a durable re-check runs while a job already holds one, and waiting for a second could starve the pool.
    /// Through the server pool it shares that pool's size limit, acquire
    /// deadline and connection reuse; without one (tests, tools) it falls back to a private, semaphore-bounded connection.
    /// `shared_pool: false` is the variant for a caller that already holds a pooled connection or the deployment fence.
    pub async fn lookup(&self, shared_pool: bool) -> Result<AuthLookup<'_>, AuthError> {
        self.lookup_connection(shared_pool).await.map(AuthLookup)
    }

    async fn lookup_connection(&self, shared_pool: bool) -> Result<Lookup<'_>, AuthError> {
        let deadline = tokio::time::Instant::now() + DB_TIMEOUT;
        if let Some(pool) = self.pool.get().filter(|_| shared_pool) {
            let connection = pool.acquire_until(deadline).await.map_err(|_| AuthError::Unavailable)?;
            return Ok(Lookup::Pooled(connection));
        }
        let permit = before_lookup_deadline(deadline, self.lookups.acquire()).await?;
        let db = before_lookup_deadline(deadline, spike_v2_read::connect_owned_with_url(&self.db_url)).await?;
        Ok(Lookup::Private(db, permit))
    }

    /// The issuer `token` is verified against (see `verify_token`).
    fn select(&self, token: &str) -> Selected<'_> {
        let primary = || Selected {
            issuer: &self.config.issuer,
            audience: vec![self.config.audience.as_str()],
            skew: 0,
            source: KeySource { jwks: &self.config.jwks, keys: &self.keys, refresh: &self.refresh, http: &self.http },
        };
        if self.extra.is_empty() {
            return primary();
        }
        let Some(claimed) = multi::unverified_issuer(token) else { return primary() };
        match self.extra.iter().find(|entry| entry.issuer == claimed) {
            Some(entry) => Selected {
                issuer: &entry.issuer,
                audience: entry.audience.iter().map(String::as_str).collect(),
                skew: entry.skew,
                source: KeySource { jwks: &entry.jwks, keys: &entry.keys, refresh: &entry.refresh, http: &self.http },
            },
            None => primary(),
        }
    }

    /// The configured name of an issuer string: `default` for `auth.issuer`, the entry's `name` for an `auth.issuers` entry. `None` for a
    /// string that is not an issuer of this verifier.
    pub fn issuer_name(&self, issuer: &str) -> Option<&str> {
        if issuer == self.config.issuer {
            return Some(multi::DEFAULT_NAME);
        }
        self.extra.iter().find(|entry| entry.issuer == issuer).map(|entry| entry.name.as_str())
    }

    /// Declares `issuer` as a principal namespace that verifies no token here (see the `namespaces` field).
    pub fn with_principal_namespace(mut self, issuer: &str) -> Self {
        if self.issuer_name(issuer).is_none() && !self.namespaces.iter().any(|known| known == issuer) {
            self.namespaces.push(issuer.to_owned());
        }
        self
    }

    /// Whether `issuer` may appear in a durable grant: a verified issuer or a declared principal namespace.
    fn owns_issuer(&self, issuer: &str) -> bool {
        self.issuer_name(issuer).is_some() || self.namespaces.iter().any(|known| known == issuer)
    }

    pub async fn verify_token(&self, token: &str) -> Result<VerifiedClaims, AuthError> {
        if token.is_empty() || token.len() > MAX_TOKEN_BYTES {
            return Err(AuthError::Rejected("auth.malformed"));
        }
        let header = decode_header(token).map_err(|_| AuthError::Rejected("auth.malformed"))?;
        if header.alg != Algorithm::RS256 {
            return Err(AuthError::Rejected("auth.algorithm"));
        }
        if header.typ.as_deref() != Some("at+jwt") {
            return Err(AuthError::Rejected("auth.token_type"));
        }
        if header.jku.is_some()
            || header.jwk.is_some()
            || header.x5u.is_some()
            || header.x5c.is_some()
            || header.crit.is_some()
            || header.zip.is_some()
            || header.cty.is_some()
            || !header.extras.inner().is_empty()
        {
            return Err(AuthError::Rejected("auth.header_rejected"));
        }
        let kid = header
            .kid
            .as_deref()
            .filter(|kid| !kid.is_empty() && kid.len() <= 128 && !kid.bytes().any(|b| b.is_ascii_control()))
            .ok_or(AuthError::Rejected("auth.kid_missing"))?;
        // With several issuers the unverified `iss` only picks which configured issuer to verify against: that issuer's key set, audience
        // and skew, and it then re-enforces `iss` itself below. A token naming no configured issuer goes to the primary one, so the
        // refusal (`auth.unknown_kid`, `auth.bad_signature`, `auth.issuer_mismatch`) is the one a single-issuer service has always given.
        let selected = self.select(token);
        let key = selected.source.key_for(kid).await?;
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[selected.issuer]);
        validation.set_audience(&selected.audience);
        // `nbf` is optional in RFC 7519 and absent from RFC 9068's required set; real providers (Keycloak) do not emit it. It would add
        // nothing here: `iat` is required and may not be in the future, and the lifetime is capped from `iat`, so a token is never usable
        // before it was issued. A present `nbf` is still enforced (`validate_nbf`, no leeway) and must be a sane integer.
        validation.set_required_spec_claims(&["iss", "aud", "sub", "exp"]);
        validation.validate_nbf = true;
        validation.leeway = u64::try_from(selected.skew).unwrap_or(0);
        let decoded = decode::<Claims>(token, &key, &validation).map_err(|error| match error.kind() {
            ErrorKind::ExpiredSignature => AuthError::Expired,
            ErrorKind::InvalidSignature => AuthError::Rejected("auth.bad_signature"),
            ErrorKind::InvalidIssuer => AuthError::Rejected("auth.issuer_mismatch"),
            ErrorKind::InvalidAudience => AuthError::Rejected("auth.audience_mismatch"),
            ErrorKind::ImmatureSignature => AuthError::Rejected("auth.not_yet_valid"),
            ErrorKind::MissingRequiredClaim(_) => AuthError::Rejected("auth.claim_missing"),
            _ => AuthError::Rejected("auth.malformed"),
        })?;
        let claims = decoded.claims;
        let now = now_secs()?;
        if !issuer::valid_subject(&claims.sub)
            || claims.iss != selected.issuer
            || !issuer::valid_access_window_with_skew(claims.iat, claims.nbf, claims.exp, now, selected.skew)
        {
            return Err(if claims.exp <= now { AuthError::Expired } else { AuthError::Rejected("auth.claims_invalid") });
        }
        Ok(VerifiedClaims { issuer: claims.iss, subject: claims.sub, issued_at: claims.iat, expires_at: claims.exp, claims: claims.claims })
    }

    pub async fn session_for(&self, token: &str) -> Result<spike_v6_transport::auth::Session, AuthError> {
        self.session_for_with_pool(token, true).await
    }

    async fn session_for_with_pool(&self, token: &str, shared_pool: bool) -> Result<spike_v6_transport::auth::Session, AuthError> {
        let claims = self.verify_token(token).await?;
        self.session_for_verified_claims(&claims, shared_pool).await
    }

    /// The bound-principal half of `session_for`, for a caller that already ran `verify_token` (to read a claim of its own) or that
    /// holds a credential of another kind that resolves to an issuer and subject (an API key). The principal must be bound, enabled,
    /// not revoked by `min_iat` and its actor must exist, exactly as for a token.
    pub async fn session_for_verified_claims(
        &self,
        claims: &VerifiedClaims,
        shared_pool: bool,
    ) -> Result<spike_v6_transport::auth::Session, AuthError> {
        let lookup = self.lookup_connection(shared_pool).await?;
        let db = lookup.client();
        let extra = self.actor_resource_sql.as_ref().map_or(String::new(), |sql| format!(", ({sql})"));
        let sql = format!("SELECT actor_id, enabled, min_iat{extra} FROM \"{}\".aip_principals p WHERE issuer=$1 AND subject=$2", self.schema);
        let row = tokio::time::timeout(DB_TIMEOUT, db.query_opt(&sql, &[&claims.issuer, &claims.subject]))
            .await
            .map_err(|_| AuthError::Unavailable)?
            .map_err(|_| AuthError::Unavailable)?;
        lookup.finish().await;
        let row = row.ok_or(AuthError::Rejected("auth.principal_unbound"))?;
        self.session_from_principal_row(&row, claims, None)
    }

    pub async fn provision_or_session_for(&self, token: &str) -> Result<spike_v6_transport::auth::Session, AuthError> {
        if !self.config.provisioning.enabled {
            return self.session_for(token).await;
        }
        let claims = self.verify_token(token).await?;
        // Auto-provisioning is a property of `auth` itself. A token of an `auth.issuers` entry resolves only to a principal an operator
        // bound (`principal bind --issuer`), so a second provider never creates actors on its own.
        if claims.issuer != self.config.issuer {
            return self.session_for_verified_claims(&claims, true).await;
        }

        if self.config.provisioning.require_email_verified {
            let email_verified = claims.claims.get("email_verified").and_then(Value::as_bool);
            if email_verified != Some(true) {
                return Err(AuthError::Rejected("auth.email_unverified"));
            }
        }

        let username = claims
            .claims
            .get(&self.config.provisioning.username_claim)
            .and_then(Value::as_str)
            .ok_or(AuthError::Rejected("auth.provision_claims"))?;
        if username.is_empty() || username.len() > 200 || username.trim() != username || username.chars().any(char::is_control) {
            return Err(AuthError::Rejected("auth.provision_claims"));
        }

        let email =
            claims.claims.get(&self.config.provisioning.email_claim).and_then(Value::as_str).ok_or(AuthError::Rejected("auth.provision_claims"))?;
        if email.len() < 3
            || email.len() > 200
            || !spike_v2_read::scalar::valid_email(email)
            || email.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(AuthError::Rejected("auth.provision_claims"));
        }

        let lookup = self.lookup_connection(true).await?;
        let db = lookup.client();
        let extra = self.actor_resource_sql.as_ref().map_or(String::new(), |sql| format!(", ({sql})"));

        let sql = format!("SELECT actor_id, enabled, min_iat{extra} FROM \"{}\".aip_principals p WHERE issuer=$1 AND subject=$2", self.schema);
        let existing = tokio::time::timeout(DB_TIMEOUT, db.query_opt(&sql, &[&claims.issuer, &claims.subject]))
            .await
            .map_err(|_| AuthError::Unavailable)?
            .map_err(|_| AuthError::Unavailable)?;

        if let Some(row) = existing {
            lookup.finish().await;
            return self.session_from_principal_row(&row, &claims, None);
        }

        if tokio::time::timeout(DB_TIMEOUT, db.batch_execute("BEGIN")).await.map_err(|_| AuthError::Unavailable)?.is_err() {
            lookup.finish().await;
            return Err(AuthError::Unavailable);
        }

        let lock_key =
            format!("{}:{}:{}:{}:{}:{}", self.schema.len(), self.schema, claims.issuer.len(), claims.issuer, claims.subject.len(), claims.subject);
        let lock_res =
            tokio::time::timeout(DB_TIMEOUT, db.query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0::bigint))", &[&lock_key])).await;

        if !matches!(lock_res, Ok(Ok(_))) {
            lookup.rollback().await;
            return Err(AuthError::Unavailable);
        }

        let double_check =
            tokio::time::timeout(DB_TIMEOUT, db.query_opt(&sql, &[&claims.issuer, &claims.subject])).await.map_err(|_| AuthError::Unavailable);

        let row_opt = match double_check {
            Ok(Ok(r)) => r,
            _ => {
                lookup.rollback().await;
                return Err(AuthError::Unavailable);
            }
        };

        if let Some(row) = row_opt {
            if !commit_succeeded(tokio::time::timeout(DB_TIMEOUT, db.batch_execute("COMMIT")).await) {
                lookup.rollback().await;
                return Err(AuthError::Unavailable);
            }
            lookup.finish().await;
            return self.session_from_principal_row(&row, &claims, None);
        }

        // A token may expire while waiting for the provisioning lock.
        // Do not create an actor for a credential that is already expired.
        match now_secs() {
            Ok(now) if claims.expires_at > now => {}
            result => {
                lookup.rollback().await;
                return Err(if result.is_ok() { AuthError::Expired } else { AuthError::Unavailable });
            }
        }
        let group_sql = format!(
            "SELECT id FROM \"{}\".\"group\" WHERE name = $1 AND admin = FALSE AND super_mod = FALSE AND mod = FALSE AND banned = FALSE AND guest = FALSE ORDER BY id ASC LIMIT 1 FOR SHARE",
            self.schema
        );
        let group_row =
            match tokio::time::timeout(DB_TIMEOUT, db.query_opt(&group_sql, &[&self.config.provisioning.fixed_defaults.primary_group_name])).await {
                Ok(Ok(Some(r))) => r,
                _ => {
                    lookup.rollback().await;
                    return Err(AuthError::Unavailable);
                }
            };
        let group_id: i64 = match group_row.try_get(0) {
            Ok(id) => id,
            Err(_) => {
                lookup.rollback().await;
                return Err(AuthError::Unavailable);
            }
        };

        let actor_table = spike_v2_read::sqlgen::snake(&self.config.provisioning.actor_resource);
        let user_sql = format!(
            "INSERT INTO \"{}\".\"{}\" (username, email, date_joined, primary_group_id, activated) VALUES ($1, $2, NOW(), $3, $4) RETURNING id",
            self.schema, actor_table
        );
        let activated = self.config.provisioning.fixed_defaults.activated;
        let insert_user_res = tokio::time::timeout(DB_TIMEOUT, db.query_one(&user_sql, &[&username, &email, &group_id, &activated])).await;
        let user_row = match insert_user_res {
            Ok(Ok(row)) => row,
            other => {
                let error = match other {
                    Ok(Err(ref error)) if error.code().is_some_and(|code| code.code().starts_with("23")) => AuthError::Invalid,
                    _ => AuthError::Unavailable,
                };
                lookup.rollback().await;
                return Err(error);
            }
        };
        let actor_id: i64 = match user_row.try_get(0) {
            Ok(id) => id,
            Err(_) => {
                lookup.rollback().await;
                return Err(AuthError::Unavailable);
            }
        };

        let principal_sql =
            format!("INSERT INTO \"{}\".aip_principals (issuer, subject, actor_id, enabled, min_iat) VALUES ($1, $2, $3, TRUE, $4)", self.schema);
        let insert_principal_res =
            tokio::time::timeout(DB_TIMEOUT, db.execute(&principal_sql, &[&claims.issuer, &claims.subject, &actor_id, &claims.issued_at])).await;
        match insert_principal_res {
            Ok(Ok(1)) => {}
            other => {
                let error = match other {
                    Ok(Err(ref error)) if error.code().is_some_and(|code| code.code().starts_with("23")) => AuthError::Invalid,
                    _ => AuthError::Unavailable,
                };
                lookup.rollback().await;
                return Err(error);
            }
        }

        let final_row = match tokio::time::timeout(DB_TIMEOUT, db.query_one(&sql, &[&claims.issuer, &claims.subject])).await {
            Ok(Ok(r)) => r,
            _ => {
                lookup.rollback().await;
                return Err(AuthError::Unavailable);
            }
        };

        // Validate the exact stored binding and construct the session before
        // committing the newly created actor and principal.
        let session = match self.session_from_principal_row(&final_row, &claims, Some(actor_id)) {
            Ok(session) => session,
            Err(error) => {
                lookup.rollback().await;
                return Err(error);
            }
        };
        if !commit_succeeded(tokio::time::timeout(DB_TIMEOUT, db.batch_execute("COMMIT")).await) {
            lookup.rollback().await;
            return Err(AuthError::Unavailable);
        }
        lookup.finish().await;
        // A commit may already be durable when the credential expires.
        // Never return an expired session or claim that the commit rolled back.
        if session.remaining_ms() == 0 {
            return Err(AuthError::Expired);
        }
        Ok(session)
    }

    fn session_from_principal_row(
        &self,
        row: &tokio_postgres::Row,
        claims: &VerifiedClaims,
        expected_actor: Option<i64>,
    ) -> Result<spike_v6_transport::auth::Session, AuthError> {
        let actor_id: i64 = row.try_get(0).map_err(|_| AuthError::Unavailable)?;
        let enabled: bool = row.try_get(1).map_err(|_| AuthError::Unavailable)?;
        let min_iat: i64 = row.try_get(2).map_err(|_| AuthError::Unavailable)?;
        if !enabled {
            return Err(AuthError::Rejected("auth.principal_revoked"));
        }
        if claims.issued_at < min_iat {
            return Err(AuthError::Rejected("auth.token_revoked"));
        }
        if expected_actor.is_some_and(|expected| expected != actor_id) {
            return Err(AuthError::Invalid);
        }
        let public_id = if self.actor_resource_sql.is_some() {
            Some(row.try_get::<_, Option<String>>(3).map_err(|_| AuthError::Unavailable)?.ok_or(AuthError::Rejected("auth.actor_missing"))?)
        } else {
            None
        };
        let grant = spike_v6_transport::auth::DurablePrincipal {
            issuer: claims.issuer.clone(),
            subject: claims.subject.clone(),
            actor_id,
            issued_at: claims.issued_at,
            min_iat,
        };
        // The kind of credential is the configured name of the issuer the token named; the built-in accounts' own credentials override it.
        let credential = self.issuer_name(&claims.issuer).map(str::to_owned);
        spike_v6_transport::auth::Session::new_durable(grant, claims.expires_at)
            .map(|mut session| {
                session.actor_resource_id = public_id;
                session.credential = credential;
                session
            })
            .map_err(|error| match error {
                spike_v6_transport::auth::AuthError::Expired => AuthError::Expired,
                _ => AuthError::Invalid,
            })
    }

    fn validate_durable_grant(&self, grant: &spike_v6_transport::auth::DurablePrincipal) -> Result<(), AuthError> {
        if !self.owns_issuer(&grant.issuer) || !issuer::valid_subject(&grant.subject) || !grant.valid_shape() {
            return Err(AuthError::Invalid);
        }
        Ok(())
    }

    pub async fn verify_durable_principal(&self, grant: &spike_v6_transport::auth::DurablePrincipal) -> Result<(), AuthError> {
        self.validate_durable_grant(grant)?;
        let lookup = self.lookup_connection(false).await?;
        let result = self.verify_durable_row(lookup.client(), grant).await;
        lookup.finish().await;
        result
    }

    async fn verify_durable_in_transaction(
        &self,
        grant: &spike_v6_transport::auth::DurablePrincipal,
        tx: &tokio_postgres::Transaction<'_>,
    ) -> Result<(), AuthError> {
        self.validate_durable_grant(grant)?;
        // Keep the independent fresh observation for resource-backed actors
        // and fixed-snapshot transactions. In READ COMMITTED the existing
        // guard subsequently locks/rechecks the exact principal row.
        if self.actor_resource_sql.is_some() {
            return self.verify_durable_principal(grant).await;
        }
        let isolation: String = tokio::time::timeout(DB_TIMEOUT, tx.query_one("SHOW transaction_isolation", &[]))
            .await
            .map_err(|_| AuthError::Unavailable)?
            .map_err(|_| AuthError::Unavailable)?
            .try_get(0)
            .map_err(|_| AuthError::Unavailable)?;
        if isolation != "read committed" && isolation != "read uncommitted" {
            return self.verify_durable_principal(grant).await;
        }
        self.verify_durable_row(tx, grant).await
    }

    async fn verify_durable_row(
        &self,
        db: &impl tokio_postgres::GenericClient,
        grant: &spike_v6_transport::auth::DurablePrincipal,
    ) -> Result<(), AuthError> {
        let extra = self.actor_resource_sql.as_ref().map_or(String::new(), |sql| format!(",({sql})"));
        let sql = format!(
            "SELECT actor_id, enabled, min_iat, floor(extract(epoch FROM clock_timestamp()))::bigint{extra} FROM \"{}\".aip_principals p WHERE issuer=$1 AND subject=$2",
            self.schema
        );
        let row = tokio::time::timeout(DB_TIMEOUT, db.query_opt(&sql, &[&grant.issuer, &grant.subject]))
            .await
            .map_err(|_| AuthError::Unavailable)?
            .map_err(|_| AuthError::Unavailable)?;
        let row = row.ok_or(AuthError::Invalid)?;
        let actor_id: i64 = row.try_get(0).map_err(|_| AuthError::Unavailable)?;
        let enabled: bool = row.try_get(1).map_err(|_| AuthError::Unavailable)?;
        let min_iat: i64 = row.try_get(2).map_err(|_| AuthError::Unavailable)?;
        let now: i64 = row.try_get(3).map_err(|_| AuthError::Unavailable)?;
        if self.actor_resource_sql.is_some() && row.try_get::<_, Option<String>>(4).map_err(|_| AuthError::Unavailable)?.is_none() {
            return Err(AuthError::Invalid);
        }
        if !grant.matches_binding(actor_id, enabled, min_iat) || grant.issued_at > now {
            return Err(AuthError::Invalid);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    iat: i64,
    /// Absent is fine. Present must be an integer: an explicit `null` or a string fails the whole token.
    #[serde(default, deserialize_with = "present_integer")]
    nbf: Option<i64>,
    exp: i64,
    #[serde(flatten)]
    claims: HashMap<String, Value>,
}

fn present_integer<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<i64>, D::Error> {
    i64::deserialize(deserializer).map(Some)
}

impl spike_v6_transport::auth::Authenticator for AuthenticatorImpl {
    fn use_pool(&self, pool: Arc<spike_v6_transport::pool::ConnectionPool>) {
        let _ = self.pool.set(pool);
    }

    fn verify_session<'a>(
        &'a self,
        token: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<spike_v6_transport::auth::Session, spike_v6_transport::auth::AuthError>> + Send + 'a>> {
        Box::pin(async move { self.session_for(token).await.map_err(AuthError::into_transport) })
    }

    fn actor_resource<'a>(
        &'a self,
        grant: &'a spike_v6_transport::auth::DurablePrincipal,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>, spike_v6_transport::auth::AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let unavailable = || spike_v6_transport::auth::AuthError::Unavailable;
            let Some(sql) = self.actor_resource_sql.as_ref() else { return Ok(None) };
            let lookup = self.lookup_connection(true).await.map_err(|_| unavailable())?;
            let query = format!("SELECT ({sql}) FROM \"{}\".aip_principals p WHERE issuer=$1 AND subject=$2", self.schema);
            let row = tokio::time::timeout(DB_TIMEOUT, lookup.client().query_opt(&query, &[&grant.issuer, &grant.subject]))
                .await
                .map_err(|_| unavailable())?
                .map_err(|_| unavailable());
            lookup.finish().await;
            // A bound principal whose actor row is gone has no resource id: the caller refuses it.
            row?.ok_or(spike_v6_transport::auth::AuthError::BadSignature)?
                .try_get::<_, Option<String>>(0)
                .map_err(|_| unavailable())?
                .map(Some)
                .ok_or(spike_v6_transport::auth::AuthError::BadSignature)
        })
    }

    fn verify_session_for_result<'a>(
        &'a self,
        token: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<spike_v6_transport::auth::Session, spike_v6_transport::auth::AuthError>> + Send + 'a>> {
        Box::pin(async move { self.session_for_with_pool(token, false).await.map_err(AuthError::into_transport) })
    }

    fn provision_or_verify_session<'a>(
        &'a self,
        token: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<spike_v6_transport::auth::Session, spike_v6_transport::auth::AuthError>> + Send + 'a>> {
        Box::pin(async move { self.provision_or_session_for(token).await.map_err(AuthError::into_transport) })
    }

    fn verify_durable_in<'a>(
        &'a self,
        grant: &'a spike_v6_transport::auth::DurablePrincipal,
        tx: &'a tokio_postgres::Transaction<'_>,
    ) -> Pin<Box<dyn Future<Output = Result<(), spike_v6_transport::auth::AuthError>> + Send + 'a>> {
        Box::pin(async move { self.verify_durable_in_transaction(grant, tx).await.map_err(AuthError::into_transport) })
    }

    fn verify_durable<'a>(
        &'a self,
        grant: &'a spike_v6_transport::auth::DurablePrincipal,
    ) -> Pin<Box<dyn Future<Output = Result<(), spike_v6_transport::auth::AuthError>> + Send + 'a>> {
        Box::pin(async move { self.verify_durable_principal(grant).await.map_err(AuthError::into_transport) })
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn private_lookup_steps_share_the_deadline_and_expired_steps_are_not_polled() {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        assert_eq!(before_lookup_deadline(deadline, async { Ok::<_, ()>(42) }).await, Ok(42));
        assert_eq!(before_lookup_deadline(deadline, async { Err::<(), _>(()) }).await, Err(AuthError::Unavailable));
        let expired = tokio::time::Instant::now();
        let result = before_lookup_deadline(
            expired,
            std::future::poll_fn(|_| -> std::task::Poll<Result<(), ()>> { panic!("expired lookup step must not be dispatched") }),
        )
        .await;
        assert_eq!(result, Err(AuthError::Unavailable));
        let deadline = tokio::time::Instant::now() + Duration::from_millis(10);
        let result = before_lookup_deadline(deadline, std::future::pending::<Result<(), ()>>()).await;
        assert_eq!(result, Err(AuthError::Unavailable));
    }

    #[tokio::test]
    async fn a_commit_the_database_rejected_is_not_a_success() {
        use super::commit_succeeded;
        let timed_out = tokio::time::timeout(std::time::Duration::from_millis(1), std::future::pending::<Result<(), ()>>()).await;
        assert!(!commit_succeeded(timed_out));
        assert!(!commit_succeeded(Ok::<Result<(), &str>, tokio::time::error::Elapsed>(Err("deferred constraint violated"))));
        assert!(commit_succeeded(Ok::<Result<(), &str>, tokio::time::error::Elapsed>(Ok(()))));
    }

    use super::*;
    use std::io::{Read, Write};

    fn local_tls_response_with_body(body: Vec<u8>) -> (u16, std::thread::JoinHandle<bool>) {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer};

        let cert = CertificateDer::from(include_bytes!("../../../spikes/spike-v2-read/tests/certs/server.der").to_vec());
        let key = PrivateKeyDer::try_from(include_bytes!("../../../spikes/spike-v2-read/tests/certs/server-key.der").to_vec()).expect("test key");
        let config = rustls::ServerConfig::builder().with_no_client_auth().with_single_cert(vec![cert], key).expect("test TLS server config");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind TLS test server");
        let port = listener.local_addr().expect("bound TLS address").port();
        let worker = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept TLS request");
            stream.set_read_timeout(Some(REMOTE_TIMEOUT)).expect("TLS read timeout");
            stream.set_write_timeout(Some(REMOTE_TIMEOUT)).expect("TLS write timeout");
            let connection = rustls::ServerConnection::new(Arc::new(config)).expect("TLS connection");
            let mut tls = rustls::StreamOwned::new(connection, stream);
            let mut request = [0_u8; 4096];
            if !matches!(tls.read(&mut request), Ok(1..)) {
                return false;
            }
            let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            tls.write_all(reply.as_bytes()).expect("write TLS response headers");
            tls.write_all(&body).expect("write TLS JWKS body");
            tls.flush().expect("flush TLS JWKS response");
            true
        });
        (port, worker)
    }

    fn local_tls_response() -> (u16, std::thread::JoinHandle<bool>) {
        local_tls_response_with_body(br#"{"keys":[]}"#.to_vec())
    }

    fn valid_jwks() -> Vec<u8> {
        use rsa::traits::PublicKeyParts;
        let private = rsa::RsaPrivateKey::new(&mut rand::thread_rng(), 2048).expect("test RSA key");
        let public = private.to_public_key();
        let n = URL_SAFE_NO_PAD.encode(public.n().to_bytes_be());
        let e = URL_SAFE_NO_PAD.encode(public.e().to_bytes_be());
        serde_json::json!({"keys":[{"kty":"RSA","kid":"test-key","alg":"RS256","use":"sig","n":n,"e":e}]}).to_string().into_bytes()
    }

    #[test]
    fn jwks_rejects_malformed_optional_metadata_and_private_material_even_in_skipped_keys() {
        let valid: Value = serde_json::from_slice(&valid_jwks()).expect("valid JWKS fixture");
        assert!(parse_jwks(&serde_json::to_vec(&valid).expect("serialize JWKS fixture")).is_ok());
        for field in ["alg", "use", "kty"] {
            let mut malformed = valid.clone();
            malformed["keys"][0][field] = Value::Null;
            assert!(matches!(parse_jwks(&serde_json::to_vec(&malformed).expect("serialize malformed JWKS fixture")), Err(AuthError::Unavailable)));
        }
        let mut mixed = valid.clone();
        mixed["keys"].as_array_mut().expect("fixture keys array").push(serde_json::json!({"kid":"other","kty":"EC","d":"private"}));
        assert!(matches!(parse_jwks(&serde_json::to_vec(&mixed).expect("serialize mixed JWKS fixture")), Err(AuthError::Unavailable)));
        mixed["keys"][1] = serde_json::json!({"kid":"other","kty":"oct","k":"private"});
        assert!(matches!(parse_jwks(&serde_json::to_vec(&mixed).expect("serialize mixed JWKS fixture")), Err(AuthError::Unavailable)));
        mixed["keys"][1] = serde_json::json!({"kid":"other","kty":"EC","alg":"ES256","use":"sig"});
        assert!(parse_jwks(&serde_json::to_vec(&mixed).expect("serialize mixed JWKS fixture")).is_ok());
        for malformed in
            [Value::Null, serde_json::json!("verify"), serde_json::json!([1]), serde_json::json!([""]), serde_json::json!(["verify", "verify"])]
        {
            mixed["keys"][1]["key_ops"] = malformed;
            assert!(matches!(parse_jwks(&serde_json::to_vec(&mixed).expect("serialize mixed JWKS fixture")), Err(AuthError::Unavailable)));
        }
        mixed["keys"][1]["key_ops"] = serde_json::json!(["verify"]);
        assert!(parse_jwks(&serde_json::to_vec(&mixed).expect("serialize mixed JWKS fixture")).is_ok());
    }

    fn tls_client(ca: &[u8], port: u16) -> reqwest::Client {
        let root = reqwest::Certificate::from_pem(ca).expect("test root certificate");
        reqwest::Client::builder()
            .add_root_certificate(root)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REMOTE_TIMEOUT)
            .no_proxy()
            .resolve("localhost", ([127, 0, 0, 1], port).into())
            .build()
            .expect("TLS test client")
    }

    fn local_response(bytes: Vec<u8>) -> (String, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind local test server");
        let address = format!("http://{}/keys", listener.local_addr().expect("bound address"));
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept request");
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(&bytes);
        });
        (address, worker)
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(REMOTE_TIMEOUT).build().expect("test client")
    }

    #[tokio::test]
    async fn remote_jwks_body_is_bounded_without_content_length() {
        let mut reply = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
        reply.extend(vec![b'x'; MAX_JWKS_BYTES + 1]);
        let (url, worker) = local_response(reply);
        let result = read_jwks(&JwksSource::Https { url }, &client()).await;
        worker.join().expect("server thread");
        assert_eq!(result, Err(AuthError::Unavailable));
    }

    #[tokio::test]
    async fn remote_jwks_redirect_is_not_followed() {
        let (url, worker) = local_response(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/private\r\nContent-Length: 0\r\n\r\n".to_vec());
        let result = read_jwks(&JwksSource::Https { url }, &client()).await;
        worker.join().expect("server thread");
        assert_eq!(result, Err(AuthError::Unavailable));
    }

    #[tokio::test]
    async fn remote_jwks_accepts_trusted_tls_with_matching_hostname() {
        let (port, worker) = local_tls_response();
        let ca = include_bytes!("../../../spikes/spike-v2-read/tests/certs/test-ca.pem");
        let url = format!("https://localhost:{port}/keys");
        let result = read_jwks(&JwksSource::Https { url }, &tls_client(ca, port)).await;
        assert_eq!(result, Ok(br#"{"keys":[]}"#.to_vec()));
        assert!(worker.join().expect("TLS server thread"));
    }

    #[tokio::test]
    async fn remote_jwks_rejects_mismatched_tls_hostname() {
        let (port, worker) = local_tls_response();
        let ca = include_bytes!("../../../spikes/spike-v2-read/tests/certs/test-ca.pem");
        let url = format!("https://127.0.0.1:{port}/keys");
        let result = read_jwks(&JwksSource::Https { url }, &tls_client(ca, port)).await;
        assert_eq!(result, Err(AuthError::Unavailable));
        assert!(!worker.join().expect("TLS server thread"));
    }

    #[tokio::test]
    async fn remote_jwks_rejects_untrusted_tls_root() {
        let (port, worker) = local_tls_response();
        let ca = include_bytes!("../../../spikes/spike-v2-read/tests/certs/untrusted-ca.pem");
        let url = format!("https://localhost:{port}/keys");
        let result = read_jwks(&JwksSource::Https { url }, &tls_client(ca, port)).await;
        assert_eq!(result, Err(AuthError::Unavailable));
        assert!(!worker.join().expect("TLS server thread"));
    }

    #[tokio::test]
    async fn remote_jwks_accepts_ca_from_environment() {
        let (port, worker) = local_tls_response_with_body(valid_jwks());
        let ca_file = tempfile::NamedTempFile::new().expect("create temp CA file");
        std::fs::write(ca_file.path(), include_bytes!("../../../spikes/spike-v2-read/tests/certs/test-ca.pem")).expect("write test CA");
        let ca_path = ca_file.path().to_str().expect("valid CA path").to_owned();

        let config = Config {
            issuer: "https://issuer.example".into(),
            audience: "aip-api".into(),
            jwks: JwksSource::Https { url: format!("https://localhost:{port}/keys") },
            provisioning: Default::default(),
            issuers: Vec::new(),
            route_policies: Vec::new(),
        };

        let env_lookup = |name: &str| if name == "SSL_CERT_FILE" { Some(ca_path.clone()) } else { None };
        let auth = AuthenticatorImpl::new_explained_with_lookup(config, "host=unused".into(), "aip_app".into(), &env_lookup)
            .await
            .expect("SSL_CERT_FILE custom CA should allow HTTPS JWKS fetch via new_explained path");
        assert_eq!(auth.config.audience, "aip-api");
        assert!(worker.join().expect("TLS server thread"));
    }

    #[tokio::test]
    async fn remote_jwks_ca_environment_fallback_and_rejections() {
        let ca_file = tempfile::NamedTempFile::new().expect("create temp CA file");
        std::fs::write(ca_file.path(), include_bytes!("../../../spikes/spike-v2-read/tests/certs/test-ca.pem")).expect("write test CA");
        let ca_path = ca_file.path().to_str().expect("valid CA path").to_owned();

        let untrusted_ca_file = tempfile::NamedTempFile::new().expect("create temp untrusted CA file");
        std::fs::write(untrusted_ca_file.path(), include_bytes!("../../../spikes/spike-v2-read/tests/certs/untrusted-ca.pem"))
            .expect("write untrusted CA");
        let untrusted_path = untrusted_ca_file.path().to_str().expect("valid untrusted CA path").to_owned();

        // 1. SSL_CERT_FILE 부재 시 AIP_AUTH_CA_PEM fallback 성공
        {
            let (port, worker) = local_tls_response_with_body(valid_jwks());
            let config = Config {
                issuer: "https://issuer.example".into(),
                audience: "aip-api".into(),
                jwks: JwksSource::Https { url: format!("https://localhost:{port}/keys") },
                provisioning: Default::default(),
                issuers: Vec::new(),
                route_policies: Vec::new(),
            };
            let env_lookup = |name: &str| if name == "AIP_AUTH_CA_PEM" { Some(ca_path.clone()) } else { None };
            let auth = AuthenticatorImpl::new_explained_with_lookup(config, "host=unused".into(), "aip_app".into(), &env_lookup)
                .await
                .expect("AIP_AUTH_CA_PEM fallback should allow HTTPS JWKS fetch");
            assert_eq!(auth.config.audience, "aip-api");
            assert!(worker.join().expect("TLS server thread"));
        }

        // 2. SSL_CERT_FILE 우선순위: SSL_CERT_FILE 유효 + AIP_AUTH_CA_PEM 잘못된 파일 -> SSL_CERT_FILE 우선으로 성공
        {
            let (port, worker) = local_tls_response_with_body(valid_jwks());
            let config = Config {
                issuer: "https://issuer.example".into(),
                audience: "aip-api".into(),
                jwks: JwksSource::Https { url: format!("https://localhost:{port}/keys") },
                provisioning: Default::default(),
                issuers: Vec::new(),
                route_policies: Vec::new(),
            };
            let env_lookup = |name: &str| match name {
                "SSL_CERT_FILE" => Some(ca_path.clone()),
                "AIP_AUTH_CA_PEM" => Some(untrusted_path.clone()),
                _ => None,
            };
            let auth = AuthenticatorImpl::new_explained_with_lookup(config, "host=unused".into(), "aip_app".into(), &env_lookup)
                .await
                .expect("SSL_CERT_FILE must take priority over AIP_AUTH_CA_PEM");
            assert_eq!(auth.config.audience, "aip-api");
            assert!(worker.join().expect("TLS server thread"));
        }

        // 3. CA 환경 변수 부재 시 거부: 자체 서명 인증서를 신뢰할 수 없어 TLS 실패
        {
            let (port, worker) = local_tls_response_with_body(valid_jwks());
            let config = Config {
                issuer: "https://issuer.example".into(),
                audience: "aip-api".into(),
                jwks: JwksSource::Https { url: format!("https://localhost:{port}/keys") },
                provisioning: Default::default(),
                issuers: Vec::new(),
                route_policies: Vec::new(),
            };
            let no_env = |_: &str| None;
            let err = AuthenticatorImpl::new_explained_with_lookup(config, "host=unused".into(), "aip_app".into(), &no_env)
                .await
                .err()
                .expect("missing custom CA must reject untrusted server cert");
            assert!(err.reason.contains("jwks.url에서 공개키 집합을 받지 못함"));
            assert!(!worker.join().expect("TLS server thread"));
        }

        // 4. 잘못된 CA 파일 경로: .ok()로 무시되어 custom CA 없이 계속하므로 untrusted root로 거부
        {
            let (port, worker) = local_tls_response_with_body(valid_jwks());
            let config = Config {
                issuer: "https://issuer.example".into(),
                audience: "aip-api".into(),
                jwks: JwksSource::Https { url: format!("https://localhost:{port}/keys") },
                provisioning: Default::default(),
                issuers: Vec::new(),
                route_policies: Vec::new(),
            };
            let bad_path_env = |name: &str| if name == "SSL_CERT_FILE" { Some("/nonexistent/invalid-ca.pem".into()) } else { None };
            let err = AuthenticatorImpl::new_explained_with_lookup(config, "host=unused".into(), "aip_app".into(), &bad_path_env)
                .await
                .err()
                .expect("nonexistent CA path must result in rejected TLS without panicking");
            assert!(err.reason.contains("jwks.url에서 공개키 집합을 받지 못함"));
            assert!(!worker.join().expect("TLS server thread"));
        }

        // 5. 호스트명 불일치 거부 보존: 올바른 CA가 있어도 hostname mismatch (127.0.0.1 vs localhost)는 거부
        {
            let (port, worker) = local_tls_response_with_body(valid_jwks());
            let config = Config {
                issuer: "https://issuer.example".into(),
                audience: "aip-api".into(),
                jwks: JwksSource::Https { url: format!("https://127.0.0.1:{port}/keys") },
                provisioning: Default::default(),
                issuers: Vec::new(),
                route_policies: Vec::new(),
            };
            let env_lookup = |name: &str| if name == "SSL_CERT_FILE" { Some(ca_path.clone()) } else { None };
            let err = AuthenticatorImpl::new_explained_with_lookup(config, "host=unused".into(), "aip_app".into(), &env_lookup)
                .await
                .err()
                .expect("mismatched hostname must be rejected even with custom CA");
            assert!(err.reason.contains("jwks.url에서 공개키 집합을 받지 못함"));
            assert!(!worker.join().expect("TLS server thread"));
        }
    }

    async fn explain(issuer: &str, audience: &str, jwks: JwksSource) -> ConfigFailure {
        let config = Config {
            issuer: issuer.into(),
            audience: audience.into(),
            jwks,
            provisioning: Default::default(),
            issuers: Vec::new(),
            route_policies: Vec::new(),
        };
        AuthenticatorImpl::new_explained(config, "host=x".into(), "aip_app".into()).await.err().expect("configuration must be rejected")
    }

    #[tokio::test]
    async fn principal_only_durable_recheck_reuses_read_committed_transaction() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let jwks = dir.path().join("keys.json");
        std::fs::write(&jwks, valid_jwks()).expect("write JWKS");
        let schema = format!("aip_auth_tx_{}", std::process::id());
        let config = Config {
            issuer: "https://issuer.example".into(),
            audience: "aip-api".into(),
            jwks: JwksSource::File { path: jwks },
            provisioning: Default::default(),
            issuers: Vec::new(),
            route_policies: Vec::new(),
        };
        // A deliberately unusable independent connection string proves that
        // this path does not open a second connection.
        let auth = AuthenticatorImpl::new(config, "host=127.0.0.1 port=1".into(), schema.clone()).await.expect("fixture operation");
        let mut db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.expect("fixture operation");
        let tx = db.transaction().await.expect("fixture operation");
        tx.batch_execute(&format!(
            "SET TRANSACTION ISOLATION LEVEL READ COMMITTED; CREATE SCHEMA {schema}; CREATE TABLE {schema}.aip_principals(issuer text,subject text,actor_id bigint,enabled boolean,min_iat bigint); INSERT INTO {schema}.aip_principals VALUES ('https://issuer.example','subject',42,true,0)"
        )).await.expect("fixture operation");
        let grant = spike_v6_transport::auth::DurablePrincipal {
            issuer: "https://issuer.example".into(),
            subject: "subject".into(),
            actor_id: 42,
            issued_at: 1,
            min_iat: 0,
        };
        assert!(auth.verify_durable_in_transaction(&grant, &tx).await.is_ok());
        let future = spike_v6_transport::auth::DurablePrincipal { issued_at: i64::MAX, ..grant.clone() };
        assert!(matches!(auth.verify_durable_in_transaction(&future, &tx).await, Err(AuthError::Invalid)));
        tx.batch_execute(&format!("UPDATE {schema}.aip_principals SET min_iat=2")).await.expect("fixture operation");
        assert!(matches!(auth.verify_durable_in_transaction(&grant, &tx).await, Err(AuthError::Invalid)));
        tx.rollback().await.expect("fixture operation");
    }

    #[tokio::test]
    async fn provisioning_session_validation_rejects_wrong_actor_disabled_binding_and_expiry() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let jwks = dir.path().join("keys.json");
        std::fs::write(&jwks, valid_jwks()).expect("write JWKS");
        let config = Config {
            issuer: "https://issuer.example".into(),
            audience: "aip-api".into(),
            jwks: JwksSource::File { path: jwks },
            provisioning: Default::default(),
            issuers: Vec::new(),
            route_policies: Vec::new(),
        };
        let mut auth = AuthenticatorImpl::new(config, "host=unused".into(), "aip_app".into()).await.expect("fixture operation");
        let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.expect("fixture operation");
        let now = now_secs().expect("current time");
        let mut claims = VerifiedClaims {
            issuer: "https://issuer.example".into(),
            subject: "subject".into(),
            issued_at: now,
            expires_at: now + 900,
            claims: Default::default(),
        };
        let row = db.query_one("SELECT 42::bigint,true,0::bigint,NULL::text", &[]).await.expect("fixture operation");
        assert!(auth.session_from_principal_row(&row, &claims, Some(42)).is_ok());
        assert!(matches!(auth.session_from_principal_row(&row, &claims, Some(43)), Err(AuthError::Invalid)));
        let disabled = db.query_one("SELECT 42::bigint,false,0::bigint", &[]).await.expect("fixture operation");
        assert!(matches!(auth.session_from_principal_row(&disabled, &claims, None), Err(AuthError::Rejected("auth.principal_revoked"))));
        let stale = db.query_one("SELECT 42::bigint,true,9999999999::bigint", &[]).await.expect("fixture operation");
        assert!(matches!(auth.session_from_principal_row(&stale, &claims, None), Err(AuthError::Rejected("auth.token_revoked"))));
        auth.actor_resource_sql = Some("SELECT 1".into());
        assert!(matches!(auth.session_from_principal_row(&row, &claims, Some(42)), Err(AuthError::Rejected("auth.actor_missing"))));
        auth.actor_resource_sql = None;
        claims.expires_at = now;
        assert!(matches!(auth.session_from_principal_row(&row, &claims, Some(42)), Err(AuthError::Expired)));
    }

    #[test]
    fn provisioning_defaults_match_omitted_empty_and_partial_json() {
        let expected = ProvisioningConfig::default();
        let omitted: Config = serde_json::from_value(serde_json::json!({
            "issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}
        }))
        .unwrap();
        assert_eq!(omitted.provisioning, expected);
        assert_eq!(serde_json::from_str::<ProvisioningConfig>("{}").unwrap(), expected);
        let enabled: ProvisioningConfig = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert_eq!(enabled, ProvisioningConfig { enabled: true, ..expected.clone() });
        let partial: ProvisioningConfig = serde_json::from_str(r#"{"fixed_defaults":{"activated":false}}"#).unwrap();
        assert_eq!(partial.fixed_defaults, ProvisioningFixedDefaults { activated: false, ..expected.fixed_defaults.clone() });
        assert!(partial.require_email_verified);
        assert_eq!(partial.actor_resource, "User");
        assert_eq!(partial.fixed_defaults.primary_group_name, "Member");
        assert!(!expected.enabled);
    }

    #[test]
    fn static_auth_admission_needs_no_jwks_file_or_database() {
        let mut config = Config {
            issuer: "https://issuer.example".into(),
            audience: "aip".into(),
            jwks: JwksSource::File { path: "/nonexistent/jwks.json".into() },
            provisioning: ProvisioningConfig { enabled: true, ..Default::default() },
            issuers: Vec::new(),
            route_policies: Vec::new(),
        };
        assert!(config.validate_shape().is_ok());
        config.provisioning.username_claim.clear();
        assert!(config.validate_shape().unwrap_err().reason.contains("username_claim"));
        config.provisioning.enabled = false;
        assert!(config.validate_shape().is_ok(), "disabled provisioning stays inert");
        config.issuer = "http://secret-marker.example".into();
        let failure = config.validate_shape().unwrap_err();
        assert!(failure.reason.contains("https"));
        assert!(!failure.reason.contains("secret-marker"));
    }

    #[tokio::test]
    async fn each_configuration_failure_names_its_setting_and_no_value() {
        let file = || JwksSource::File { path: "/nonexistent/aip-jwks-probe.json".into() };
        let secret_marker = "very-secret-marker-7731";
        let cases = [
            (explain("https://issuer.example", "", file()).await, "audience"),
            (explain("not a url", "aud", file()).await, "issuer가 URL이 아님"),
            (explain("http://issuer.example", "aud", file()).await, "issuer는 https"),
            (explain(&format!("https://user:{secret_marker}@issuer.example"), "aud", file()).await, "issuer에 자격 증명"),
            (explain("https://issuer.example/?a=1", "aud", file()).await, "issuer에 query"),
            (explain("https://issuer.example", "aud", JwksSource::File { path: "".into() }).await, "jwks.path가 비어"),
            (explain("https://issuer.example", "aud", JwksSource::Https { url: "http://keys.example/jwks".into() }).await, "jwks.url은"),
            (explain("https://issuer.example", "aud", file()).await, "jwks.path 파일을 읽을 수 없음"),
        ];
        let mut distinct = std::collections::HashSet::new();
        for (failure, needle) in cases {
            assert!(failure.reason.contains(needle), "{} should contain {needle}", failure.reason);
            assert!(!failure.reason.contains(secret_marker) && !failure.reason.contains("nonexistent"));
            distinct.insert(failure.reason);
        }
        assert_eq!(distinct.len(), 8, "every cause has its own sentence");
    }

    #[tokio::test]
    async fn a_malformed_key_set_is_told_apart_from_an_unreadable_one() {
        let path = std::env::temp_dir().join(format!("aip-auth-jwks-{}.json", std::process::id()));
        std::fs::write(&path, b"{\"keys\":[]}").expect("write test key set");
        let failure = explain("https://issuer.example", "aud", JwksSource::File { path: path.clone() }).await;
        let _ = std::fs::remove_file(&path);
        assert!(failure.reason.contains("(JWKS) 형식 오류"), "{}", failure.reason);
    }
}

#[cfg(test)]
mod idp_tests;
