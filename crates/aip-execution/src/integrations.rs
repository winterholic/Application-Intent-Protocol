//! Server-configured outbound HTTP broker. Extension input selects a registered
//! name and supplies JSON only; it cannot choose a URL, method, header, or key.

use crate::egress::{EgressDecision, EgressLimiter, EgressLimits, EgressUnavailable};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue, RETRY_AFTER};
use reqwest::{Client, Method, Url};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAX_BODY_BYTES: usize = 1024 * 1024;
pub const MAX_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_RETRY_AFTER_SECONDS: u64 = 3600;
// v2: the fingerprint names hosts, not the addresses they currently resolve to (periodic DNS refresh changes those).
mod model;
mod policy;
mod status_retry;
mod stream;
pub use model::{
    DEFAULT_ACCOUNTING_WINDOW, FrameMeaning, FrameProblem, MAX_BUDGET_WINDOW, MAX_MODEL_INPUT_BYTES, MAX_MODEL_MESSAGES, MAX_MODEL_OUTPUT_TOKENS,
    MIN_BUDGET_WINDOW, ModelBudget, ModelCall, ModelConfig, ModelProtocol, RequestProblem, read_frame,
};
pub use policy::{EndpointLimits, StreamLimits, query_policy_problem, valid_endpoint_method, valid_endpoint_name};
pub use status_retry::{MAX_HONORED_RETRY_AFTER, RETRYABLE_STATUSES, StatusRetry};
pub use stream::{MAX_STREAM_BYTES, MAX_STREAM_FRAMES, MAX_STREAM_TIMEOUT, StreamEndpointConfig, StreamFormat, StreamResponse};

const BROKER_ABI: &str = "aip-http-broker-v2";

#[derive(Debug, PartialEq)]
pub enum Error {
    InvalidConfiguration,
    UnknownEndpoint,
    RequestTooLarge,
    ResponseTooLarge,
    InvalidJsonResponse,
    Transport(String),
    /// Local request preparation or connection failed before any HTTP request was sent.
    /// Safe to retry without reconciliation of this attempt.
    NotSent,
    /// The endpoint's circuit breaker is open, so the request was not sent. Unlike a transport
    /// error this outcome is certain, so a durable caller can retry it without reconciliation.
    CircuitOpen,
    /// The OAuth token endpoint did not issue a token, so the request was not sent.
    TokenUnavailable,
    /// A subscriber URL was malformed, not HTTPS or resolved to a non-public address; nothing was sent.
    DestinationRejected,
    /// A query-string endpoint got a name it does not allow or a value that is not a short scalar; nothing was sent.
    InvalidQuery,
    /// The endpoint's operator-declared outbound rate limit is full, so the request was not sent. Certain, like
    /// `CircuitOpen`: a durable caller can retry it without reconciliation. `retry_after_ms` is when the fullest bucket resets.
    RateLimited {
        retry_after_ms: u64,
    },
    /// The endpoint declares an outbound rate limit and the shared counter could not be consulted (storage down, no limiter
    /// installed). The server fails closed: the request was not sent, and this is certain.
    RateLimitUnavailable,
    /// The endpoint acts with the calling user's own OAuth link (HTTP-06) and the caller has none, or the provider no longer
    /// honors it. Nothing was sent, and no other credential is substituted; the user has to link the provider again.
    UserAuthorizationRequired,
    /// The provider answered with a status the endpoint declares retryable (`StatusRetry`). Only `call_durable` returns it, and
    /// only for an endpoint that opted in. The answer arrived (unlike a lost response) and the declarable statuses (425, 429, 503) say
    /// the provider did not process the request; a durable caller sends the call again under the same provider key, so a provider
    /// that deduplicates by key applies it at most once. The server cannot verify that the request was not processed. `retry_after_ms` is the provider's `Retry-After`, when honoured.
    RetryStatus {
        status: u16,
        retry_after_ms: Option<u64>,
    },
}

const DNS_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_RESOLVED_ADDRESSES: usize = 32;

/// An outbound webhook sender: the server signs and sends events to subscriber URLs from business data.
pub struct WebhookSenderConfig {
    pub name: String,
    /// Raw signing key bytes (a `whsec_` secret already base64-decoded).
    pub secret: Vec<u8>,
    /// Retired signing keys (at most `MAX_PREVIOUS_WEBHOOK_SECRETS`). While present every delivery carries one `v1,` signature
    /// per key, newest first, space separated as the Standard Webhooks spec describes, so subscribers that have not yet switched
    /// to the new secret keep verifying. Remove them once all subscribers use the new secret.
    pub previous_secrets: Vec<Vec<u8>>,
    pub timeout: Duration,
    pub max_request_bytes: usize,
    /// Test/development-only escape hatch for loopback HTTP subscribers.
    pub allow_loopback: bool,
}

pub const MAX_PREVIOUS_WEBHOOK_SECRETS: usize = 2;

struct WebhookSender {
    config: WebhookSenderConfig,
}

/// Header-safe identity shared by the inbound and outbound Standard Webhooks
/// paths. HTTP removes leading/trailing optional whitespace; signing such an
/// ID would bind bytes different from the actual received header.
#[doc(hidden)]
pub fn valid_webhook_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && id.trim() == id && id.bytes().all(|byte| (b' '..=b'~').contains(&byte))
}

/// `base64(HMAC-SHA256(secret, "{id}.{timestamp}.{body}"))`, the Standard Webhooks v1 signature.
pub fn standard_webhook_signature(secret: &[u8], id: &str, timestamp: u64, body: &[u8]) -> String {
    use base64::Engine;
    use hmac::Mac;
    let mut mac = <hmac::Hmac<Sha256> as Mac>::new_from_slice(secret).expect("HMAC accepts any key length");
    mac.update(format!("{id}.{timestamp}.").as_bytes());
    mac.update(body);
    base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes())
}

/// OAuth 2.0 client-credentials grant (RFC 6749 §4.4) for an endpoint, like Spring OAuth2 Client or
/// authlib. The server fetches and caches the access token; the extension never sees it.
#[derive(Clone)]
pub struct OAuthConfig {
    pub token_url: String,
    /// Vetted DNS answers for the token endpoint, pinned like the API endpoint's.
    pub resolved: Vec<SocketAddr>,
    pub client_id: String,
    pub client_secret: String,
    pub scope: Option<String>,
    /// `client_secret_basic` (HTTP Basic) when true, otherwise `client_secret_post` (form fields).
    pub basic_auth: bool,
}

// A derived Debug would print the client secret into any log line that formats the config.
impl std::fmt::Debug for OAuthConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthConfig")
            .field("token_url", &"<redacted>")
            .field("client_id", &"<redacted>")
            .field("client_secret", &"<redacted>")
            .field("scope", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// A secret read at the moment of use (SEC-10 hot reload): `None` means the value is unavailable right now and the call must fail
/// before anything is sent, never that a stale or default value may be used.
pub type SecretSource = Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// Live sources of the secrets an endpoint was built with. A source replaces the value baked into `EndpointConfig` for every request
/// (and for every new OAuth token request) made after it answers; the baked value stays what the fingerprint was computed from.
#[derive(Clone, Default)]
pub struct EndpointSecretSources {
    pub header: Option<SecretSource>,
    pub query: Option<SecretSource>,
    pub oauth_client_secret: Option<SecretSource>,
}

struct OAuthClient {
    secret_source: Option<SecretSource>,
    config: OAuthConfig,
    token_url: Url,
    client: Mutex<Pinned>,
    cached: Mutex<Option<Arc<CachedToken>>>,
    refresh: tokio::sync::Mutex<()>,
    timeout: Duration,
}

// Each successful token issuance has a distinct identity even when the
// provider reuses the same bearer string. In-flight requests retain only
// their own issuance, so a delayed 401 cannot evict a newer cache entry.
struct CachedToken {
    header: HeaderValue,
    expires: Instant,
}

/// Per-endpoint circuit breaker, like Resilience4j or opossum, kept per server process.
/// Consecutive transport failures or 5xx responses open it; after `open_for` one trial request
/// is let through (half-open) and its outcome closes or reopens the circuit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CircuitBreaker {
    pub failure_threshold: u32,
    pub open_for: Duration,
}

pub const MAX_BREAKER_THRESHOLD: u32 = 1000;
pub const MAX_BREAKER_OPEN: Duration = Duration::from_secs(3600);

impl CircuitBreaker {
    pub fn policy_problem(&self) -> Option<&'static str> {
        if !(1..=MAX_BREAKER_THRESHOLD).contains(&self.failure_threshold) {
            Some("failure_threshold")
        } else if self.open_for.is_zero() || self.open_for > MAX_BREAKER_OPEN {
            Some("open_ms")
        } else {
            None
        }
    }
}

enum BreakerState {
    Closed {
        failures: u32,
    },
    Open {
        until: Instant,
    },
    /// A trial request is in flight. If it never reports (its future was dropped), another trial
    /// is allowed after `open_for`, so a lost trial cannot hold the circuit open forever.
    HalfOpen {
        trial_expires: Instant,
    },
}

struct Breaker {
    config: CircuitBreaker,
    state: Mutex<(u64, BreakerState)>,
}

impl Breaker {
    fn admit(&self, trial_budget: Duration) -> Option<u64> {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        match state.1 {
            BreakerState::Closed { .. } => Some(state.0),
            BreakerState::Open { until } | BreakerState::HalfOpen { trial_expires: until } if now < until => None,
            _ => {
                state.0 = state.0.wrapping_add(1);
                state.1 = BreakerState::HalfOpen { trial_expires: now + self.config.open_for.max(trial_budget) };
                Some(state.0)
            }
        }
    }

    // A local pre-send failure must not strand the only half-open trial.
    // Closed requests need no update; stale generations cannot change state.
    fn abandon(&self, generation: u64) {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.0 == generation && matches!(state.1, BreakerState::HalfOpen { .. }) {
            state.0 = state.0.wrapping_add(1);
            state.1 = BreakerState::Open { until: Instant::now() };
        }
    }

    fn cancel_dispatched(&self, generation: u64) {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.0 == generation && matches!(state.1, BreakerState::HalfOpen { .. }) {
            state.0 = state.0.wrapping_add(1);
            state.1 = BreakerState::Open { until: Instant::now() + self.config.open_for };
        }
    }

    fn record(&self, generation: u64, failed: bool) {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if generation != state.0 {
            return;
        }
        let next = match (&state.1, failed) {
            (_, false) => BreakerState::Closed { failures: 0 },
            (BreakerState::Closed { failures }, true) if failures + 1 < self.config.failure_threshold => {
                BreakerState::Closed { failures: failures + 1 }
            }
            (_, true) => BreakerState::Open { until: Instant::now() + self.config.open_for },
        };
        if !matches!((&state.1, &next), (BreakerState::Closed { .. }, BreakerState::Closed { .. })) {
            state.0 = state.0.wrapping_add(1);
        }
        state.1 = next;
    }
}

// Admission is held across OAuth and the request. Dropping the future before
// dispatch frees the trial; dropping it after dispatch cannot prove a successful
// trial. Never allow a stale guard to alter a newer circuit generation.
struct Admission<'a> {
    breaker: &'a Breaker,
    generation: u64,
    dispatched: bool,
    finished: bool,
}

impl Admission<'_> {
    fn finish(mut self, failed: bool) {
        self.breaker.record(self.generation, failed);
        self.finished = true;
    }
}

impl Drop for Admission<'_> {
    fn drop(&mut self) {
        if !self.finished {
            if self.dispatched {
                self.breaker.cancel_dispatched(self.generation);
            } else {
                self.breaker.abandon(self.generation);
            }
        }
    }
}

/// Trusted server configuration, built at startup. `resolved` must contain the
/// DNS answers vetted by the caller; the broker pins those answers per request.
pub struct EndpointConfig {
    pub name: String,
    pub url: String,
    pub method: String,
    pub timeout: Duration,
    pub max_request_bytes: usize,
    pub max_response_bytes: usize,
    pub secret_header: Option<(String, String)>,
    pub resolved: Vec<SocketAddr>,
    /// Test/development-only escape hatch for a loopback HTTP endpoint.
    pub allow_loopback: bool,
    /// Explicitly permits private unicast and loopback destinations for this endpoint.
    pub allow_private_networks: bool,
    /// Not part of the fingerprint: it changes when requests are sent, not what a request means.
    pub circuit_breaker: Option<CircuitBreaker>,
    pub oauth: Option<OAuthConfig>,
    /// A query-string endpoint (a GET API such as YouTube Data): the extension supplies scalar values for the allowed parameter
    /// names instead of a JSON body, and the server appends a secret parameter the extension never sees.
    pub query: Option<QueryConfig>,
}

pub struct QueryConfig {
    /// The only parameter names a caller may send.
    pub allowed: Vec<String>,
    /// A parameter the server adds to every request (an API key). Its name must not be an allowed one.
    pub secret: Option<(String, String)>,
}

struct EndpointQuery {
    allowed: std::collections::BTreeSet<String>,
    secret: Option<(String, String)>,
}

const MAX_QUERY_PARAMS: usize = 32;
const MAX_QUERY_VALUE_BYTES: usize = 2048;

fn valid_query_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

struct Endpoint {
    url: Url,
    method: Method,
    timeout: Duration,
    max_request_bytes: usize,
    max_response_bytes: usize,
    secret_header: Option<(HeaderName, HeaderValue)>,
    /// The vetted address set this endpoint's connections are pinned to; DNS refresh swaps it as a whole.
    pinned: Mutex<Pinned>,
    allow_loopback: bool,
    allow_private_networks: bool,
    breaker: Option<Breaker>,
    oauth: Option<OAuthClient>,
    query: Option<EndpointQuery>,
    sources: Option<EndpointSecretSources>,
}

pub struct Broker {
    endpoints: HashMap<String, Endpoint>,
    fingerprint: String,
    webhooks: HashMap<String, WebhookSender>,
    streams: HashMap<String, stream::StreamEndpoint>,
    models: HashMap<String, ModelConfig>,
    /// Operator-declared outbound rate limits (HTTP-11), by endpoint name. Not part of the fingerprint: like the circuit
    /// breaker they change when a request is sent, not what it means.
    egress: HashMap<String, EgressLimits>,
    egress_limiter: std::sync::OnceLock<Arc<dyn EgressLimiter>>,
    /// Endpoints that call with the caller's own user OAuth token (HTTP-06): endpoint name to provider name.
    user_endpoints: HashMap<String, String>,
    user_oauth: std::sync::OnceLock<Arc<crate::user_oauth::UserOAuth>>,
    /// An operator command that sends one call by hand does not consume or consult the shared counters.
    egress_bypass: std::sync::atomic::AtomicBool,
    /// Endpoints that turn a declared provider status into a retryable durable failure (D-8b). Not part of the fingerprint: like
    /// the circuit breaker it changes what happens after an answer, not what a call means.
    status_retry: HashMap<String, StatusRetry>,
    refresh_tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl Drop for Broker {
    fn drop(&mut self) {
        for task in self.refresh_tasks.get_mut().unwrap_or_else(|poisoned| poisoned.into_inner()).drain(..) {
            task.abort();
        }
    }
}

/// One vetted DNS answer set and the HTTP client pinned to it. Cloning the client keeps an in-flight call on the set it
/// started with, even when a refresh swaps the endpoint's set meanwhile.
pub(crate) struct Pinned {
    pub(crate) client: Client,
    pub(crate) addresses: Vec<SocketAddr>,
    /// Last refresh result, for operators; the initial resolution counts as `Updated`.
    pub(crate) last: DnsRefresh,
}

impl Pinned {
    pub(crate) fn new(client: Client, addresses: Vec<SocketAddr>) -> Self {
        Self { client, addresses, last: DnsRefresh::Updated }
    }
}

/// How the periodic re-resolution of a pinned endpoint ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DnsRefresh {
    /// The answer set equals the pinned one.
    Unchanged,
    /// The new answer set passed the startup rules and replaced the pinned one for later calls.
    Updated,
    /// The resolver failed or timed out. The previously vetted set stays pinned.
    Unavailable,
    /// An answer broke the destination rules (private or loopback range without permission, too many or no addresses).
    /// No part of the answer is used; the previously vetted set stays pinned.
    Rejected,
    /// The endpoint URL names an IP literal, so there is nothing to resolve.
    NotApplicable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DnsRefreshReport {
    pub endpoint: String,
    /// `url` or `oauth2.token_url`.
    pub target: &'static str,
    pub outcome: DnsRefresh,
}

type ResolveFuture<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = std::io::Result<Vec<SocketAddr>>> + Send + 'a>>;

/// Name resolution used for refreshes. The system resolver is the product default; tests and operators with a
/// controlled resolver supply their own.
pub trait Resolver: Send + Sync {
    fn resolve<'a>(&'a self, host: &'a str, port: u16) -> ResolveFuture<'a>;
}

pub struct SystemResolver;

impl Resolver for SystemResolver {
    fn resolve<'a>(&'a self, host: &'a str, port: u16) -> ResolveFuture<'a> {
        Box::pin(async move { Ok(tokio::net::lookup_host((host, port)).await?.take(MAX_RESOLVED_ADDRESSES + 1).collect()) })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct IntegrationResponse {
    pub status: u16,
    pub body: Value,
    pub retry_after_seconds: Option<u64>,
}

impl Broker {
    pub fn new(configs: Vec<EndpointConfig>) -> Result<Self, Error> {
        let fingerprint = fingerprint(&configs)?;
        let mut endpoints = HashMap::new();
        for config in configs {
            let endpoint = build_endpoint(config)?;
            let name = endpoint.0;
            if endpoints.insert(name, endpoint.1).is_some() {
                return Err(Error::InvalidConfiguration);
            }
        }
        Ok(Self {
            endpoints,
            fingerprint,
            webhooks: HashMap::new(),
            streams: HashMap::new(),
            models: HashMap::new(),
            egress: HashMap::new(),
            egress_limiter: std::sync::OnceLock::new(),
            user_endpoints: HashMap::new(),
            user_oauth: std::sync::OnceLock::new(),
            egress_bypass: std::sync::atomic::AtomicBool::new(false),
            status_retry: HashMap::new(),
            refresh_tasks: Mutex::new(Vec::new()),
        })
    }

    /// Declares which provider statuses a durable effect retries (D-8b). Only fixed endpoints can take part: a streaming endpoint,
    /// a webhook sender or an unknown name is a configuration error, as is a name given twice.
    pub fn with_status_retry(mut self, rules: Vec<(String, StatusRetry)>) -> Result<Self, Error> {
        for (name, rule) in rules {
            if !self.endpoints.contains_key(&name) || self.status_retry.insert(name, rule).is_some() {
                return Err(Error::InvalidConfiguration);
            }
        }
        Ok(self)
    }

    /// Declares the outbound rate limits of fixed and streaming endpoints. A name that is neither (including a webhook sender,
    /// which has no limiter) or a policy that is not valid is a configuration error.
    pub fn with_egress_limits(mut self, limits: Vec<(String, EgressLimits)>) -> Result<Self, Error> {
        for (name, limit) in limits {
            if !(self.endpoints.contains_key(&name) || self.streams.contains_key(&name))
                || !limit.is_valid()
                || self.egress.insert(name, limit).is_some()
            {
                return Err(Error::InvalidConfiguration);
            }
        }
        Ok(self)
    }

    /// Whether `name` declares `StatusRetry` (for tests and operator reports; a call reads the rule itself).
    pub fn has_status_retry(&self, name: &str) -> bool {
        self.status_retry.contains_key(name)
    }

    /// Reads the named endpoints' secrets from live sources instead of the values baked in at build time, so a rotated secret
    /// applies to the next request without a restart (SEC-10). A source can only be bound to a secret the endpoint declares; an
    /// unknown endpoint or a source without its secret is a configuration error. An unavailable source fails the call before
    /// anything is sent.
    pub fn with_secret_sources(mut self, sources: Vec<(String, EndpointSecretSources)>) -> Result<Self, Error> {
        for (name, bound) in sources {
            let endpoint = match self.endpoints.get_mut(&name) {
                Some(endpoint) => endpoint,
                None => &mut self.streams.get_mut(&name).ok_or(Error::InvalidConfiguration)?.endpoint,
            };
            if bound.header.is_some() && endpoint.secret_header.is_none()
                || bound.query.is_some() && endpoint.query.as_ref().is_none_or(|query| query.secret.is_none())
            {
                return Err(Error::InvalidConfiguration);
            }
            match (&mut endpoint.oauth, &bound.oauth_client_secret) {
                (Some(oauth), source) => oauth.secret_source = source.clone(),
                (None, Some(_)) => return Err(Error::InvalidConfiguration),
                (None, None) => {}
            }
            endpoint.sources = Some(bound);
        }
        Ok(self)
    }

    /// Makes fixed endpoints call with the calling user's OAuth token instead of a server credential (HTTP-06). An endpoint
    /// that is unknown, streaming, already authenticated by client credentials or by an `authorization` secret header cannot
    /// take part: two credentials for one call would leave it unclear whose account acts. The mapping joins the fingerprint,
    /// because it decides whose account a call acts on.
    pub fn with_user_oauth(mut self, endpoints: Vec<(String, String)>) -> Result<Self, Error> {
        for (name, provider) in endpoints {
            let Some(endpoint) = self.endpoints.get(&name) else { return Err(Error::InvalidConfiguration) };
            if endpoint.oauth.is_some()
                || endpoint.secret_header.as_ref().is_some_and(|(header, _)| header == AUTHORIZATION)
                || !crate::user_oauth::valid_provider_name(&provider)
                || self.user_endpoints.insert(name, provider).is_some()
            {
                return Err(Error::InvalidConfiguration);
            }
        }
        if !self.user_endpoints.is_empty() {
            let mut mapping: Vec<_> = self.user_endpoints.iter().collect();
            mapping.sort();
            let canonical = serde_json::to_vec(&(&self.fingerprint, mapping)).map_err(|_| Error::InvalidConfiguration)?;
            self.fingerprint = Sha256::digest(canonical).iter().map(|byte| format!("{byte:02x}")).collect();
        }
        Ok(self)
    }

    /// Whether an endpoint needs the user OAuth service, so the server must install one before it serves.
    pub fn has_user_oauth_endpoints(&self) -> bool {
        !self.user_endpoints.is_empty()
    }

    /// The provider names the endpoints refer to, for the startup check against the configured providers.
    pub fn user_oauth_providers(&self) -> Vec<String> {
        let mut names: Vec<String> = self.user_endpoints.values().cloned().collect();
        names.sort();
        names.dedup();
        names
    }

    /// Installs the user OAuth service once. Returns false when one is already installed.
    pub fn install_user_oauth(&self, service: Arc<crate::user_oauth::UserOAuth>) -> bool {
        self.user_oauth.set(service).is_ok()
    }

    /// Whether any endpoint declares an outbound rate limit, so the server must install a shared limiter before it serves.
    pub fn has_egress_limits(&self) -> bool {
        !self.egress.is_empty() && !self.egress_bypassed()
    }

    /// Installs the shared counter once. Returns false when one is already installed (the first one stays).
    pub fn install_egress_limiter(&self, limiter: Arc<dyn EgressLimiter>) -> bool {
        self.egress_limiter.set(limiter).is_ok()
    }

    /// For an operator command that sends a single call on its own (`jobs effects settle --lookup`): it neither consults
    /// nor spends the shared counters. A running server never uses this.
    pub fn bypass_egress_limits(&self) {
        self.egress_bypass.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    fn egress_bypassed(&self) -> bool {
        self.egress_bypass.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Stable digest of the effective server-side endpoint configuration.
    /// Secret values only contribute through a one-way digest.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Checks whether an exact server-configured endpoint name is registered.
    pub fn contains(&self, name: &str) -> bool {
        self.endpoints.contains_key(name) || self.webhooks.contains_key(name) || self.streams.contains_key(name)
    }

    /// Adds outbound webhook senders. Their names share the endpoint namespace (`access http.<name>`),
    /// and their configuration joins the fingerprint so a changed signing secret fences old jobs.
    pub fn with_webhooks(mut self, senders: Vec<WebhookSenderConfig>) -> Result<Self, Error> {
        let mut entries = Vec::new();
        for sender in senders {
            if sender.name.is_empty()
                || sender.name.len() > 128
                || !sender.name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
                || self.endpoints.contains_key(&sender.name)
                || self.streams.contains_key(&sender.name)
                || sender.secret.len() < 16
                || sender.previous_secrets.len() > MAX_PREVIOUS_WEBHOOK_SECRETS
                || sender.previous_secrets.iter().any(|old| old.len() < 16)
                || sender
                    .previous_secrets
                    .iter()
                    .enumerate()
                    .any(|(i, old)| *old == sender.secret || sender.previous_secrets.iter().skip(i + 1).any(|other| other == old))
                || sender.timeout.is_zero()
                || sender.timeout > MAX_TIMEOUT
                || sender.max_request_bytes == 0
                || sender.max_request_bytes > MAX_BODY_BYTES
            {
                return Err(Error::InvalidConfiguration);
            }
            let secret = Sha256::digest(&sender.secret).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
            let mut entry = serde_json::json!([sender.name, secret, sender.timeout.as_millis(), sender.max_request_bytes, sender.allow_loopback]);
            // Only when present, so a deployment without rotation keeps its fingerprint.
            if !sender.previous_secrets.is_empty() {
                let previous: Vec<String> =
                    sender.previous_secrets.iter().map(|old| Sha256::digest(old).iter().map(|byte| format!("{byte:02x}")).collect()).collect();
                entry.as_array_mut().expect("array").push(serde_json::json!(previous));
            }
            entries.push(entry);
            let name = sender.name.clone();
            if self.webhooks.insert(name, WebhookSender { config: sender }).is_some() {
                return Err(Error::InvalidConfiguration);
            }
        }
        if !entries.is_empty() {
            entries.sort_by_key(|entry| entry[0].as_str().unwrap_or_default().to_string());
            let canonical = serde_json::to_vec(&(&self.fingerprint, "aip-webhook-sender-v1", entries)).map_err(|_| Error::InvalidConfiguration)?;
            self.fingerprint = Sha256::digest(canonical).iter().map(|byte| format!("{byte:02x}")).collect();
        }
        Ok(self)
    }

    /// Whether `name` is a query-string endpoint: a GET that reads from the provider, so sending it again after a lost answer
    /// changes nothing there.
    pub fn is_query(&self, name: &str) -> bool {
        self.endpoints.get(name).is_some_and(|endpoint| endpoint.query.is_some())
    }

    /// Whether `name` is an outbound webhook sender rather than a fixed endpoint.
    pub fn is_webhook(&self, name: &str) -> bool {
        self.webhooks.contains_key(name)
    }

    /// Delivers one signed event to a subscriber URL taken from business data, following the Standard
    /// Webhooks spec (`webhook-id`, `webhook-timestamp`, `webhook-signature`). The destination must be
    /// HTTPS on public addresses only; DNS is resolved per call and pinned for the connection, and
    /// redirects are never followed, so a subscriber URL cannot reach internal services.
    /// Receivers dedupe on `webhook-id`. A lost acknowledgement remains uncertain;
    /// the durable caller, not the broker, decides whether a replay is permitted.
    pub async fn deliver_webhook(&self, name: &str, url: &str, payload: &Value, id: &str) -> Result<u16, Error> {
        let sender = self.webhooks.get(name).ok_or(Error::UnknownEndpoint)?;
        let config = &sender.config;
        let started = Instant::now();
        if url.len() > 2048 || !valid_webhook_id(id) {
            return Err(Error::DestinationRejected);
        }
        let id_header = HeaderValue::from_str(id).map_err(|_| Error::DestinationRejected)?;
        let parsed = Url::parse(url).map_err(|_| Error::DestinationRejected)?;
        // Reject invalid URL syntax and oversized payloads before triggering DNS.
        validate_destination_url(&parsed, config.allow_loopback).map_err(|_| Error::DestinationRejected)?;
        let body = serde_json::to_vec(payload).map_err(|_| Error::RequestTooLarge)?;
        if body.len() > config.max_request_bytes {
            return Err(Error::RequestTooLarge);
        }
        let port = parsed.port_or_known_default().ok_or(Error::DestinationRejected)?;
        let resolved: Vec<SocketAddr> = match parsed.host() {
            Some(url::Host::Ipv4(ip)) => vec![SocketAddr::new(IpAddr::V4(ip), port)],
            Some(url::Host::Ipv6(ip)) => vec![SocketAddr::new(IpAddr::V6(ip), port)],
            Some(url::Host::Domain(domain)) => tokio::time::timeout(
                remaining_webhook_budget(config.timeout, started.elapsed())?.min(DNS_TIMEOUT),
                tokio::net::lookup_host((domain, port)),
            )
            .await
            .map_err(|_| Error::DestinationRejected)?
            .map_err(|_| Error::DestinationRejected)?
            .take(MAX_RESOLVED_ADDRESSES + 1)
            .collect(),
            None => return Err(Error::DestinationRejected),
        };
        if resolved.len() > MAX_RESOLVED_ADDRESSES {
            return Err(Error::DestinationRejected);
        }
        // Same rules as a configured endpoint, but private networks are never allowed for subscriber URLs.
        let destination = vet_destination(url, &resolved, config.allow_loopback, false).map_err(|_| Error::DestinationRejected)?;
        let timestamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_| Error::InvalidConfiguration)?.as_secs();
        let signature = std::iter::once(&config.secret)
            .chain(&config.previous_secrets)
            .map(|key| format!("v1,{}", standard_webhook_signature(key, id, timestamp, &body)))
            .collect::<Vec<_>>()
            .join(" ");
        // Building a local client cannot send the signed request.
        let client = pinned_client(&destination, &resolved, config.timeout).map_err(|_| Error::NotSent)?;
        let remaining = remaining_webhook_budget(config.timeout, started.elapsed())?;
        let request = build_outbound_request(
            client
                .post(destination)
                .timeout(remaining)
                .header(CONTENT_TYPE, "application/json")
                .header("webhook-id", id_header)
                .header("webhook-timestamp", timestamp.to_string())
                .header("webhook-signature", signature)
                .body(body),
        )?;
        let response = client.execute(request).await.map_err(dispatch_error)?;
        // The HTTP status is the entire delivery receipt. Do not wait for
        // a subscriber body that is outside the contract: cancellation
        // during that wait would discard an already acknowledged outcome.
        Ok(response.status().as_u16())
    }

    /// Performs one bounded JSON request to a server-registered endpoint.
    /// A response status is returned to the caller; transport and body-limit
    /// failures remain errors so a durable caller can record an unknown result.
    pub async fn call(&self, name: &str, input: &Value) -> Result<IntegrationResponse, Error> {
        self.call_with_key(name, input, None).await
    }

    /// Sends a stable provider idempotency key for a durable effect attempt.
    /// The raw key is never sent or returned; it is scoped to the endpoint name.
    pub async fn call_with_key(&self, name: &str, input: &Value, key: Option<&str>) -> Result<IntegrationResponse, Error> {
        self.call_as(name, input, key, None).await
    }

    /// Like `call_with_key`, naming the principal (a job's owner) the call is made for. The principal selects the
    /// per-principal outbound rate bucket; without one the call counts in the shared system bucket.
    pub async fn call_as(&self, name: &str, input: &Value, key: Option<&str>, principal: Option<&str>) -> Result<IntegrationResponse, Error> {
        self.send(name, input, key, principal, false).await
    }

    /// `call_as` for a durable job effect. An endpoint that declared `StatusRetry` answers a matching provider status with
    /// `Error::RetryStatus` (carrying the honoured `Retry-After`) instead of the response; every other endpoint and status is
    /// exactly `call_as`. The decision is taken from the status line and headers alone: the body of a listed status is never
    /// read, so an HTML error page, an empty body or an oversized one cannot turn the retry into `InvalidJsonResponse` or
    /// `ResponseTooLarge` (which would be journaled as a settled failure or an unknown outcome).
    pub async fn call_durable(&self, name: &str, input: &Value, key: Option<&str>, principal: Option<&str>) -> Result<IntegrationResponse, Error> {
        self.send(name, input, key, principal, true).await
    }

    /// One outbound call. `durable` applies the endpoint's `StatusRetry` declaration, if any.
    async fn send(&self, name: &str, input: &Value, key: Option<&str>, principal: Option<&str>, durable: bool) -> Result<IntegrationResponse, Error> {
        let endpoint = self.endpoints.get(name).ok_or(Error::UnknownEndpoint)?;
        // The address set is chosen once per call; a refresh during the call affects only later calls.
        let client = endpoint.pinned.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).client.clone();
        if key.is_some_and(|value| value.is_empty() || value.len() > MAX_EFFECT_KEY_BYTES || value.chars().any(char::is_control)) {
            return Err(Error::InvalidConfiguration);
        }
        let mut request = endpoint_request(endpoint, &client, name, input, key, endpoint.timeout)?;
        let mut admission = match &endpoint.breaker {
            Some(breaker) => Some(Admission {
                breaker,
                generation: breaker.admit(endpoint.timeout.saturating_mul(2)).ok_or(Error::CircuitOpen)?,
                dispatched: false,
                finished: false,
            }),
            None => None,
        };
        // After the breaker (an open circuit spends no quota) and before the token request and the send: a call refused here
        // is certainly not sent. Dropping the future while waiting frees a half-open trial like any other pre-send exit.
        self.admit_egress(name, principal).await?;
        let bearer = if let Some(oauth) = &endpoint.oauth {
            let token = oauth.bearer().await?;
            request = request.header(AUTHORIZATION, token.header.clone());
            Some(token)
        } else {
            None
        };
        if let Some(provider) = self.user_endpoints.get(name) {
            use crate::user_oauth::Error as UserError;
            // The caller's own link, or nothing: a call without a principal, or one the provider no longer honors for this
            // principal, is refused rather than sent with some other credential.
            let owner = principal.filter(|owner| *owner != crate::egress::SYSTEM_PRINCIPAL).ok_or(Error::UserAuthorizationRequired)?;
            let service = self.user_oauth.get().ok_or(Error::TokenUnavailable)?;
            let header = service.bearer(owner, provider).await.map_err(|error| match error {
                UserError::NotLinked | UserError::ReauthRequired => Error::UserAuthorizationRequired,
                _ => Error::TokenUnavailable,
            })?;
            let mut value = HeaderValue::from_str(&header).map_err(|_| Error::TokenUnavailable)?;
            value.set_sensitive(true);
            request = request.header(AUTHORIZATION, value);
        }
        // A RequestBuilder error is local, before the request can reach the
        // provider. Leave an admitted half-open trial undispatched in that case.
        let request = build_outbound_request(request)?;
        let mut response_status = None;
        let mut status_retried = false;
        if let Some(admission) = admission.as_mut() {
            admission.dispatched = true;
        }
        let outcome = async {
            // pinned_client disables redirects, proxies and automatic retries. A connect-stage failure therefore
            // precedes the only outbound HTTP attempt; failures after connection stay uncertain.
            let response = client.execute(request).await.map_err(dispatch_error)?;
            let status = response.status();
            response_status = Some(status.as_u16());
            // Observe rejection as soon as headers arrive. A stalled or
            // malformed response body must not keep the rejected token cached.
            if status.as_u16() == 401
                && let (Some(oauth), Some(token)) = (&endpoint.oauth, &bearer)
            {
                oauth.invalidate(token);
            }
            let retry_after_seconds = retry_after_hint(response.headers());
            if let Some(rule) = self.status_retry.get(name).filter(|rule| durable && rule.matches(status.as_u16())) {
                // Decided on the status and headers; the body is dropped unread with the connection.
                let date_seconds = retry_after_date_hint(response.headers());
                status_retried = true;
                return Err(Error::RetryStatus { status: status.as_u16(), retry_after_ms: rule.wait_hint_ms(retry_after_seconds, date_seconds) });
            }
            let body = read_bounded(response, endpoint.max_response_bytes).await?;
            let value = if body.is_empty() { Value::Null } else { serde_json::from_slice(&body).map_err(|_| Error::InvalidJsonResponse)? };
            Ok(IntegrationResponse { status: status.as_u16(), body: value, retry_after_seconds })
        }
        .await;
        if let Some(admission) = admission {
            // A malformed or oversized provider response cannot establish
            // recovery of a half-open JSON endpoint. A listed retry status is an answer like any other, judged by its status alone.
            admission.finish((outcome.is_err() && !status_retried) || response_status.is_some_and(|status| status >= 500));
        }
        outcome
    }
}

/// The request every call to `endpoint` is made of: the server's URL and method, the caller's JSON (or allowed query values), the secret
/// header and the provider idempotency key. `timeout` is the whole-request budget (a stream passes its own).
fn endpoint_request(
    endpoint: &Endpoint,
    client: &Client,
    name: &str,
    input: &Value,
    key: Option<&str>,
    timeout: Duration,
) -> Result<reqwest::RequestBuilder, Error> {
    let body = serde_json::to_vec(input).map_err(|_| Error::RequestTooLarge)?;
    if body.len() > endpoint.max_request_bytes {
        return Err(Error::RequestTooLarge);
    }
    let mut request = match &endpoint.query {
        // The caller names allowed parameters and gives scalar values; the URL, the method and the secret stay the server's.
        Some(query) => {
            let mut url = endpoint.url.clone();
            let object = input.as_object().ok_or(Error::InvalidQuery)?;
            {
                let mut pairs = url.query_pairs_mut();
                for (name, value) in object {
                    if !query.allowed.contains(name) {
                        return Err(Error::InvalidQuery);
                    }
                    let text = match value {
                        Value::String(text) => text.clone(),
                        Value::Number(number) => number.to_string(),
                        Value::Bool(flag) => flag.to_string(),
                        _ => return Err(Error::InvalidQuery),
                    };
                    if text.len() > MAX_QUERY_VALUE_BYTES {
                        return Err(Error::InvalidQuery);
                    }
                    pairs.append_pair(name, &text);
                }
                if let Some((name, baked)) = &query.secret {
                    match endpoint.sources.as_ref().and_then(|sources| sources.query.as_ref()) {
                        Some(source) => pairs.append_pair(name, &live_secret(source)?),
                        None => pairs.append_pair(name, baked),
                    };
                }
            }
            client.request(endpoint.method.clone(), url).timeout(timeout)
        }
        None => client
            .request(endpoint.method.clone(), endpoint.url.clone())
            .timeout(endpoint.timeout)
            .header(CONTENT_TYPE, "application/json")
            .body(body),
    };
    if let Some((name, baked)) = &endpoint.secret_header {
        match endpoint.sources.as_ref().and_then(|sources| sources.header.as_ref()) {
            Some(source) => {
                let mut value = HeaderValue::from_bytes(live_secret(source)?.as_bytes()).map_err(|_| Error::NotSent)?;
                value.set_sensitive(true);
                request = request.header(name, value);
            }
            None => request = request.header(name, baked.clone()),
        }
    }
    if let Some(key) = key {
        request = request.header("Idempotency-Key", effect_key(name, key));
    }
    Ok(request)
}

impl Broker {
    async fn admit_egress(&self, name: &str, principal: Option<&str>) -> Result<(), Error> {
        let Some(limits) = self.egress.get(name).filter(|_| !self.egress_bypassed()) else { return Ok(()) };
        let limiter = self.egress_limiter.get().ok_or(Error::RateLimitUnavailable)?;
        let scopes = crate::egress::scopes(name, principal.unwrap_or(crate::egress::SYSTEM_PRINCIPAL), limits);
        match limiter.admit(&scopes).await {
            Ok(EgressDecision::Allowed) => Ok(()),
            Ok(EgressDecision::Limited { retry_after_ms }) => Err(Error::RateLimited { retry_after_ms }),
            Err(EgressUnavailable) => Err(Error::RateLimitUnavailable),
        }
    }
}

fn sorted_distinct(mut addresses: Vec<SocketAddr>) -> Vec<SocketAddr> {
    addresses.sort_unstable();
    addresses.dedup();
    addresses
}

/// Re-resolve one destination and swap its pinned set when the answer is new and passes the startup rules.
/// Nothing is swapped on any failure: the last vetted set keeps serving, so a hostile or broken answer can only
/// leave the destination as it was.
pub(crate) async fn refresh_pin(
    resolver: &dyn Resolver,
    url: &Url,
    pinned: &Mutex<Pinned>,
    timeout: Duration,
    allow_loopback: bool,
    allow_private_networks: bool,
) -> DnsRefresh {
    let (Some(host), Some(port)) = (url.domain(), url.port_or_known_default()) else { return DnsRefresh::NotApplicable };
    let answer = match tokio::time::timeout(DNS_TIMEOUT, resolver.resolve(host, port)).await {
        Ok(Ok(answer)) => answer,
        _ => return record(pinned, DnsRefresh::Unavailable),
    };
    let resolved = sorted_distinct(answer);
    if resolved.is_empty() || resolved.len() > MAX_RESOLVED_ADDRESSES {
        return record(pinned, DnsRefresh::Rejected);
    }
    // The same rules as startup: public addresses, or private/loopback only where this endpoint was allowed them.
    if vet_destination(url.as_str(), &resolved, allow_loopback, allow_private_networks).is_err() {
        return record(pinned, DnsRefresh::Rejected);
    }
    if pinned.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).addresses == resolved {
        return record(pinned, DnsRefresh::Unchanged);
    }
    let Ok(client) = pinned_client(url, &resolved, timeout) else { return record(pinned, DnsRefresh::Unavailable) };
    let mut state = pinned.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *state = Pinned { client, addresses: resolved, last: DnsRefresh::Updated };
    DnsRefresh::Updated
}

fn record(pinned: &Mutex<Pinned>, outcome: DnsRefresh) -> DnsRefresh {
    pinned.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).last = outcome;
    outcome
}

impl Broker {
    /// A fixed or a streaming endpoint by name: both are pinned to vetted DNS answers that a refresh swaps.
    fn any_endpoint(&self, name: &str) -> Option<&Endpoint> {
        self.endpoints.get(name).or_else(|| self.streams.get(name).map(|stream| &stream.endpoint))
    }

    /// Re-resolves every fixed endpoint (and its OAuth token endpoint) whose URL names a host, vetting each answer set
    /// exactly like startup. An in-flight call keeps the set it started with; later calls use the new one.
    pub async fn refresh_dns(&self, resolver: &dyn Resolver) -> Vec<DnsRefreshReport> {
        let mut names: Vec<&String> = self.endpoints.keys().chain(self.streams.keys()).collect();
        names.sort();
        let mut reports = Vec::new();
        for name in names {
            reports.extend(self.refresh_endpoint_dns(name, resolver).await);
        }
        reports
    }

    /// As `refresh_dns`, for one endpoint. Empty for an unknown name.
    pub async fn refresh_endpoint_dns(&self, name: &str, resolver: &dyn Resolver) -> Vec<DnsRefreshReport> {
        let Some(endpoint) = self.any_endpoint(name) else { return Vec::new() };
        let mut reports = vec![DnsRefreshReport {
            endpoint: name.to_owned(),
            target: "url",
            outcome: refresh_pin(
                resolver,
                &endpoint.url,
                &endpoint.pinned,
                endpoint.timeout,
                endpoint.allow_loopback,
                endpoint.allow_private_networks,
            )
            .await,
        }];
        if let Some(oauth) = &endpoint.oauth {
            reports.push(DnsRefreshReport {
                endpoint: name.to_owned(),
                target: "oauth2.token_url",
                outcome: refresh_pin(
                    resolver,
                    &oauth.token_url,
                    &oauth.client,
                    endpoint.timeout,
                    endpoint.allow_loopback,
                    endpoint.allow_private_networks,
                )
                .await,
            });
        }
        reports
    }

    /// The addresses currently pinned for an endpoint's API URL, sorted, and how the last refresh ended.
    pub fn pinned_addresses(&self, name: &str) -> Option<(Vec<SocketAddr>, DnsRefresh)> {
        let state = self.any_endpoint(name)?.pinned.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        Some((state.addresses.clone(), state.last))
    }

    /// Starts a background task that re-resolves one endpoint (and its token endpoint) every `interval` until the broker is
    /// dropped. Returns false, starting nothing, for an unknown endpoint or one whose URLs are all IP literals. Call it from
    /// inside a Tokio runtime.
    pub fn start_dns_refresh(self: &Arc<Self>, name: &str, interval: Duration, resolver: Arc<dyn Resolver>) -> bool {
        let Some(endpoint) = self.any_endpoint(name) else { return false };
        if interval.is_zero() || (endpoint.url.domain().is_none() && endpoint.oauth.as_ref().is_none_or(|oauth| oauth.token_url.domain().is_none())) {
            return false;
        }
        let (weak, name) = (Arc::downgrade(self), name.to_owned());
        let task = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                let Some(broker) = weak.upgrade() else { return };
                let _ = broker.refresh_endpoint_dns(&name, resolver.as_ref()).await;
            }
        });
        self.refresh_tasks.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(task);
        true
    }
}

/// A live secret must be 1..=8192 bytes like the baked one; anything else means the call is not made (nothing was sent).
fn live_secret(source: &SecretSource) -> Result<String, Error> {
    source().filter(|value| !value.is_empty() && value.len() <= 8192).ok_or(Error::NotSent)
}

// Building a request never dispatches it. Do not make a local builder
// failure look like an ambiguous provider outcome or expose a secret URL.
fn build_outbound_request(request: reqwest::RequestBuilder) -> Result<reqwest::Request, Error> {
    request.build().map_err(|_| Error::NotSent)
}

// Redirects and transport retries are disabled by pinned_client. Only a
// connection-stage error establishes that this dispatch never sent a request.
fn dispatch_error(error: reqwest::Error) -> Error {
    if error.is_connect() { Error::NotSent } else { Error::Transport("HTTP transport failed".into()) }
}

fn fingerprint(configs: &[EndpointConfig]) -> Result<String, Error> {
    let mut entries = Vec::with_capacity(configs.len());
    for config in configs {
        let secret = config.secret_header.as_ref().map(|(name, value)| {
            let digest = Sha256::digest(value.as_bytes());
            let encoded = digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
            (name.to_ascii_lowercase(), encoded)
        });
        entries.push(serde_json::json!({
            "name": config.name,
            "url": config.url,
            "method": config.method,
            "timeout_millis": config.timeout.as_millis(),
            "max_request_bytes": config.max_request_bytes,
            "max_response_bytes": config.max_response_bytes,
            "secret": secret,
            "allow_loopback": config.allow_loopback,
            "allow_private_networks": config.allow_private_networks,
            "query": config.query.as_ref().map(|query| {
                let mut allowed = query.allowed.clone();
                allowed.sort();
                let secret = query.secret.as_ref().map(|(name, value)| {
                    let digest = Sha256::digest(value.as_bytes());
                    (name.clone(), digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>())
                });
                serde_json::json!({"allowed": allowed, "secret": secret})
            }),
            // The token identity decides whose account a call acts on, so it is part of the meaning.
            "oauth": config.oauth.as_ref().map(|oauth| {
                let secret = Sha256::digest(oauth.client_secret.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
                serde_json::json!({"token_url":oauth.token_url,"client_id":oauth.client_id,"secret":secret,"scope":oauth.scope,"basic":oauth.basic_auth})
            }),
        }));
    }
    entries.sort_by(|left, right| left["name"].as_str().cmp(&right["name"].as_str()));
    let canonical = serde_json::to_vec(&(BROKER_ABI, entries)).map_err(|_| Error::InvalidConfiguration)?;
    let digest = Sha256::digest(canonical);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn build_endpoint(config: EndpointConfig) -> Result<(String, Endpoint), Error> {
    if !valid_endpoint_name(&config.name)
        || (EndpointLimits { timeout: config.timeout, request_bytes: config.max_request_bytes, response_bytes: config.max_response_bytes })
            .problem(false)
            .is_some()
        || config.resolved.is_empty()
    {
        return Err(Error::InvalidConfiguration);
    }
    let url = vet_destination(&config.url, &config.resolved, config.allow_loopback, config.allow_private_networks)?;
    let method = Method::from_bytes(config.method.as_bytes()).map_err(|_| Error::InvalidConfiguration)?;
    if !valid_endpoint_method(&config.method) {
        return Err(Error::InvalidConfiguration);
    }
    let secret_header = config
        .secret_header
        .map(|(name, value)| {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| Error::InvalidConfiguration)?;
            let lower_name = name.as_str();
            if matches!(
                lower_name,
                "content-type" | "retry-after" | "idempotency-key" | "host" | "content-length" | "transfer-encoding" | "connection"
            ) || (config.oauth.is_some() && lower_name == "authorization")
            {
                return Err(Error::InvalidConfiguration);
            }
            let mut value = HeaderValue::from_bytes(value.as_bytes()).map_err(|_| Error::InvalidConfiguration)?;
            value.set_sensitive(true);
            Ok((name, value))
        })
        .transpose()?;
    let query = config
        .query
        .map(|query| {
            let secret_name = query.secret.as_ref().map(|(name, _)| name.as_str());
            if query_policy_problem(&config.method, &query.allowed, secret_name).is_some()
                || (query.allowed.is_empty() && query.secret.is_none())
                || query.secret.as_ref().is_some_and(|(_, value)| value.is_empty() || value.len() > 8192)
                || url.query().is_some()
            {
                return Err(Error::InvalidConfiguration);
            }
            let allowed = query.allowed.into_iter().collect();
            Ok(EndpointQuery { allowed, secret: query.secret })
        })
        .transpose()?;
    let client = pinned_client(&url, &config.resolved, config.timeout)?;
    let addresses = sorted_distinct(config.resolved.clone());
    let oauth = config
        .oauth
        .map(|oauth| {
            if oauth.client_id.is_empty()
                || oauth.client_id.len() > 512
                || oauth.client_secret.is_empty()
                || oauth.client_secret.len() > 8192
                || oauth.scope.as_ref().is_some_and(|scope| scope.is_empty() || scope.len() > 1024 || scope.chars().any(char::is_control))
            {
                return Err(Error::InvalidConfiguration);
            }
            // The token endpoint passes the same destination rules as the API it authorizes.
            let token_url = vet_destination(&oauth.token_url, &oauth.resolved, config.allow_loopback, config.allow_private_networks)?;
            Ok(OAuthClient {
                secret_source: None,
                client: Mutex::new(Pinned {
                    client: pinned_client(&token_url, &oauth.resolved, config.timeout)?,
                    addresses: sorted_distinct(oauth.resolved.clone()),
                    last: DnsRefresh::Updated,
                }),
                token_url,
                config: oauth,
                cached: Mutex::new(None),
                refresh: tokio::sync::Mutex::new(()),
                timeout: config.timeout,
            })
        })
        .transpose()?;
    let breaker = match config.circuit_breaker {
        Some(breaker) if breaker.policy_problem().is_some() => {
            return Err(Error::InvalidConfiguration);
        }
        Some(breaker) => Some(Breaker { config: breaker, state: Mutex::new((0, BreakerState::Closed { failures: 0 })) }),
        None => None,
    };
    Ok((
        config.name,
        Endpoint {
            url,
            method,
            timeout: config.timeout,
            max_request_bytes: config.max_request_bytes,
            max_response_bytes: config.max_response_bytes,
            secret_header,
            pinned: Mutex::new(Pinned { client, addresses, last: DnsRefresh::Updated }),
            allow_loopback: config.allow_loopback,
            allow_private_networks: config.allow_private_networks,
            breaker,
            oauth,
            query,
            sources: None,
        },
    ))
}

// DNS, request preparation and HTTP share the configured webhook budget.
// Exhaustion before dispatch is a definite not-sent outcome.
fn remaining_webhook_budget(timeout: Duration, elapsed: Duration) -> Result<Duration, Error> {
    timeout.checked_sub(elapsed).filter(|remaining| !remaining.is_zero()).ok_or(Error::NotSent)
}

fn validate_destination_url(url: &Url, allow_loopback: bool) -> Result<(Option<IpAddr>, bool), Error> {
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return Err(Error::InvalidConfiguration);
    }
    let host = url.host_str().ok_or(Error::InvalidConfiguration)?;
    // host_str() includes brackets for IPv6; parsing it as IpAddr would skip
    // literal validation while reqwest still connects directly to that literal.
    let literal_host = host.strip_prefix('[').and_then(|value| value.strip_suffix(']')).unwrap_or(host);
    let literal = literal_host.parse::<IpAddr>().ok();
    let loopback_url = literal.is_some_and(|ip| ip.is_loopback()) || host.eq_ignore_ascii_case("localhost");
    if url.scheme() != "https" && !(allow_loopback && loopback_url && url.scheme() == "http") {
        return Err(Error::InvalidConfiguration);
    }
    Ok((literal, loopback_url))
}

pub(crate) fn vet_destination(raw: &str, resolved: &[SocketAddr], allow_loopback: bool, allow_private_networks: bool) -> Result<Url, Error> {
    if resolved.is_empty() {
        return Err(Error::InvalidConfiguration);
    }
    let url = Url::parse(raw).map_err(|_| Error::InvalidConfiguration)?;
    let (literal, loopback_url) = validate_destination_url(&url, allow_loopback)?;
    let scheme = url.scheme();
    let port = url.port_or_known_default().ok_or(Error::InvalidConfiguration)?;
    // The service resolver deduplicates fixed endpoint answers before its
    // 32-address cap. Enforce the same distinct-address bound here for direct
    // broker configuration without truncating or skipping disallowed answers.
    let mut distinct = std::collections::BTreeSet::new();
    for address in resolved {
        if distinct.insert(*address) && distinct.len() > MAX_RESOLVED_ADDRESSES {
            return Err(Error::InvalidConfiguration);
        }
        if address.port() != port {
            return Err(Error::InvalidConfiguration);
        }
        let permitted = is_public_address(address.ip())
            || (allow_private_networks && is_private_network_address(address.ip()))
            || (allow_loopback && loopback_url && address.ip().is_loopback());
        if !permitted {
            return Err(Error::InvalidConfiguration);
        }
    }
    let loopback_allowed = allow_loopback || (scheme == "https" && allow_private_networks);
    if loopback_url && (!loopback_allowed || resolved.iter().any(|address| !address.ip().is_loopback())) {
        return Err(Error::InvalidConfiguration);
    }
    if let Some(literal) = literal
        && resolved.iter().any(|address| address.ip() != literal)
    {
        return Err(Error::InvalidConfiguration);
    }
    Ok(url)
}

pub(crate) fn pinned_client(url: &Url, resolved: &[SocketAddr], timeout: Duration) -> Result<Client, Error> {
    let mut builder = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .timeout(timeout)
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd();
    if let Some(domain) = url.domain() {
        builder = builder.resolve_to_addrs(domain, resolved);
    }
    builder.build().map_err(|_| Error::Transport("HTTP transport failed".into()))
}

const MAX_TOKEN_RESPONSE_BYTES: usize = 64 * 1024;
const DEFAULT_TOKEN_LIFETIME: Duration = Duration::from_secs(300);
const MAX_TOKEN_LIFETIME: Duration = Duration::from_secs(24 * 3600);

impl OAuthClient {
    /// Coalesce concurrent refreshes. The short cache lock is never held across network I/O.
    async fn bearer(&self) -> Result<Arc<CachedToken>, Error> {
        tokio::time::timeout(self.timeout, self.bearer_inner()).await.map_err(|_| Error::TokenUnavailable)?
    }

    async fn bearer_inner(&self) -> Result<Arc<CachedToken>, Error> {
        if let Some(token) = self.cached.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_ref()
            && Instant::now() < token.expires
        {
            return Ok(Arc::clone(token));
        }
        let _refresh = self.refresh.lock().await;
        if let Some(token) = self.cached.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_ref()
            && Instant::now() < token.expires
        {
            return Ok(Arc::clone(token));
        }
        let mut form = vec![("grant_type", "client_credentials")];
        if let Some(scope) = &self.config.scope {
            form.push(("scope", scope));
        }
        let client = self.client.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).client.clone();
        let mut request = client.post(self.token_url.clone()).header(ACCEPT, "application/json");
        // A rotated client secret applies to the next token request; tokens already issued live out their own lifetime.
        let client_secret = match &self.secret_source {
            Some(source) => live_secret(source).map_err(|_| Error::TokenUnavailable)?,
            None => self.config.client_secret.clone(),
        };
        if self.config.basic_auth {
            // RFC 6749 section 2.3.1: form-encode each credential before
            // joining them with the HTTP Basic separator.
            let id: String = url::form_urlencoded::byte_serialize(self.config.client_id.as_bytes()).collect();
            let secret: String = url::form_urlencoded::byte_serialize(client_secret.as_bytes()).collect();
            request = request.basic_auth(id, Some(secret));
        } else {
            form.push(("client_id", &self.config.client_id));
            form.push(("client_secret", &client_secret));
        }
        let requested_at = Instant::now();
        let response = request.form(&form).send().await.map_err(|_| Error::TokenUnavailable)?;
        if !response.status().is_success() {
            return Err(Error::TokenUnavailable);
        }
        let body = read_bounded(response, MAX_TOKEN_RESPONSE_BYTES).await.map_err(|_| Error::TokenUnavailable)?;
        let (value, lifetime) = parse_token_response_bytes(&body)?;
        // Start the lifetime at request admission, not after downloading
        // the token body. Network latency cannot extend usable lifetime.
        let expires = token_cache_deadline(requested_at, lifetime);
        let mut cache = self.cached.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if Instant::now() >= expires {
            return Err(Error::TokenUnavailable);
        }
        let token = Arc::new(CachedToken { header: value, expires });
        *cache = Some(Arc::clone(&token));
        Ok(token)
    }

    fn invalidate(&self, rejected: &Arc<CachedToken>) {
        let mut cache = self.cached.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if cache.as_ref().is_some_and(|token| Arc::ptr_eq(token, rejected)) {
            *cache = None;
        }
    }
}

fn token_cache_deadline(requested_at: Instant, lifetime: Duration) -> Instant {
    requested_at + lifetime.saturating_sub(Duration::from_secs(30).min(lifetime / 2))
}

// The legacy omission defaults remain; explicit malformed or expired token
// metadata cannot authorize an outbound API request.
// Value silently overwrites duplicate object fields. Reject ambiguous token
// metadata before interpreting the bounded response; unrelated extension
// fields remain ignored as before.
#[derive(serde::Deserialize)]
struct TokenResponseFields {
    #[serde(rename = "access_token")]
    _access_token: Option<serde::de::IgnoredAny>,
    #[serde(rename = "token_type")]
    _token_type: Option<serde::de::IgnoredAny>,
    #[serde(rename = "expires_in")]
    _expires_in: Option<serde::de::IgnoredAny>,
}

fn parse_token_response_bytes(body: &[u8]) -> Result<(HeaderValue, Duration), Error> {
    serde_json::from_slice::<TokenResponseFields>(body).map_err(|_| Error::TokenUnavailable)?;
    let value: Value = serde_json::from_slice(body).map_err(|_| Error::TokenUnavailable)?;
    parse_token_response(&value)
}

fn parse_token_response(body: &Value) -> Result<(HeaderValue, Duration), Error> {
    let token = body["access_token"].as_str().filter(|token| token.len() <= 8192).ok_or(Error::TokenUnavailable)?;
    let core = token.trim_end_matches('=');
    if core.is_empty() || !core.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/".contains(&byte)) {
        return Err(Error::TokenUnavailable);
    }
    if let Some(kind) = body.get("token_type")
        && !kind.as_str().is_some_and(|kind| kind.eq_ignore_ascii_case("bearer"))
    {
        return Err(Error::TokenUnavailable);
    }
    let lifetime = match body.get("expires_in") {
        None => DEFAULT_TOKEN_LIFETIME,
        Some(value) => Duration::from_secs(value.as_u64().filter(|seconds| *seconds > 0).ok_or(Error::TokenUnavailable)?),
    }
    .min(MAX_TOKEN_LIFETIME);
    let mut value = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| Error::TokenUnavailable)?;
    value.set_sensitive(true);
    Ok((value, lifetime))
}

/// Maximum raw provider-key length, checked before any outbound request.
pub const MAX_EFFECT_KEY_BYTES: usize = 512;

/// The `Idempotency-Key` header value a provider received for `key` on `endpoint`, so an operator or a provider status
/// lookup can name exactly that request.
pub fn provider_idempotency_key(endpoint: &str, key: &str) -> String {
    effect_key(endpoint, key)
}

fn effect_key(endpoint: &str, key: &str) -> String {
    let digest = Sha256::digest(format!("aip-effect:{endpoint}:{key}").as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) async fn read_bounded(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, Error> {
    if response.content_length().is_some_and(|size| size > limit as u64) {
        return Err(Error::ResponseTooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport("HTTP transport failed".into()))? {
        if chunk.len() > limit.saturating_sub(body.len()) {
            return Err(Error::ResponseTooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn retry_after_hint(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let all = headers.get_all(RETRY_AFTER);
    let mut values = all.iter();
    let value = values.next()?;
    // Retry-After is a singleton. A duplicate or combined value must not
    // silently select one provider's conflicting delay.
    if values.next().is_some() {
        return None;
    }
    parse_retry_after(value)
}

/// The HTTP-date form of a singleton `Retry-After`, as seconds from now. Separate from `retry_after_hint`, which has always
/// answered `None` for a date and must keep doing so for callers that never opted in.
fn retry_after_date_hint(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let mut values = headers.get_all(RETRY_AFTER).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    status_retry::seconds_until_http_date(value.to_str().ok()?, std::time::SystemTime::now())
}

fn parse_retry_after(value: &HeaderValue) -> Option<u64> {
    let digits = value.as_bytes();
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    // Delta-seconds may exceed u64. Clamp without overflow, after checking
    // every byte is a digit. HTTP-date remains outside the current contract.
    Some(digits.iter().fold(0_u64, |seconds, digit| (seconds * 10 + u64::from(*digit - b'0')).min(MAX_RETRY_AFTER_SECONDS)))
}

pub(crate) fn is_public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let octets = ip.octets();
            !(ip.is_unspecified()
                || ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_broadcast()
                || ip.is_multicast()
                || ip.is_documentation()
                || octets[0] == 0 // "this network" is never a public destination
                // Carrier-grade NAT, IETF protocol assignments and benchmarking ranges.
                || (octets[0] == 100 && (octets[1] & 0xc0) == 64)
                || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0)
                || (octets[0] == 192 && octets[1] == 88 && octets[2] == 99)
                || (octets[0] == 198 && (octets[1] & 0xfe) == 18)
                || octets[0] >= 240)
        }
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return is_public_address(IpAddr::V4(mapped));
            }
            let segments = ip.segments();
            // Only global unicast is accepted. Exclude transition and special-use
            // ranges that can carry an embedded IPv4 destination.
            (segments[0] & 0xe000) == 0x2000
                && !(ip.is_unspecified()
                    || ip.is_loopback()
                    || ip.is_multicast()
                    || segments[..6].iter().all(|segment| *segment == 0)
                    || (segments[0] & 0xfe00) == 0xfc00 // unique-local
                    || (segments[0] & 0xffc0) == 0xfe80 // link-local
                    || (segments[0] & 0xffc0) == 0xfec0 // deprecated site-local
                    || (segments[0] == 0x2001 && segments[1] <= 0x01ff) // IETF protocol assignments, Teredo and benchmarking
                    || (segments[0] == 0x2001 && segments[1] == 0x0db8) // documentation
                    || (segments[0] == 0x2001 && (0x0010..=0x003f).contains(&segments[1])) // ORCHID and protocol entity tags
                    || segments[0] == 0x2002 // 6to4
                    || (segments[0] == 0x3fff && segments[1] & 0xf000 == 0) // documentation
                    || segments[0] == 0x5f00 // SRv6 segment identifiers
                    || (segments[0] == 0x0064 && segments[1] == 0xff9b)) // NAT64
        }
    }
}

fn is_private_network_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_loopback(),
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return is_private_network_address(IpAddr::V4(mapped));
            }
            ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00
        }
    }
}

#[cfg(test)]
mod breaker_tests {
    use super::*;

    #[test]
    fn malformed_local_request_is_not_a_dispatched_effect() {
        let client = Client::new();
        for request in [client.post("not a URL"), client.post("http://127.0.0.1:1/").header("x-test", "bad\nvalue")] {
            assert!(matches!(build_outbound_request(request), Err(Error::NotSent)));
        }
        let request = build_outbound_request(client.post("http://127.0.0.1:1/").body("payload")).unwrap();
        assert_eq!(request.method(), Method::POST);
        assert_eq!(request.url().path(), "/");
    }

    #[test]
    fn webhook_budget_does_not_reset_after_dns() {
        assert_eq!(remaining_webhook_budget(Duration::from_millis(100), Duration::from_millis(40)), Ok(Duration::from_millis(60)));
        assert_eq!(remaining_webhook_budget(Duration::from_millis(100), Duration::from_millis(100)), Err(Error::NotSent));
        assert_eq!(remaining_webhook_budget(Duration::from_millis(100), Duration::from_millis(101)), Err(Error::NotSent));
    }

    #[test]
    fn stale_success_cannot_close_a_newer_open_circuit() {
        let breaker = Breaker {
            config: CircuitBreaker { failure_threshold: 1, open_for: Duration::from_secs(60) },
            state: Mutex::new((0, BreakerState::Closed { failures: 0 })),
        };
        let first = breaker.admit(Duration::from_secs(1)).unwrap();
        let second = breaker.admit(Duration::from_secs(1)).unwrap();
        breaker.record(first, true);
        breaker.record(second, false);
        assert!(breaker.admit(Duration::from_secs(1)).is_none());

        breaker.state.lock().unwrap().1 = BreakerState::Open { until: Instant::now() };
        let trial = breaker.admit(Duration::from_secs(1)).unwrap();
        assert!(breaker.admit(Duration::from_secs(1)).is_none());
        breaker.record(first, false);
        assert!(breaker.admit(Duration::from_secs(1)).is_none());
        breaker.record(trial, false);
        assert!(breaker.admit(Duration::from_secs(1)).is_some());
    }

    #[test]
    fn cancelled_trial_releases_before_dispatch_but_reopens_after_dispatch() {
        let breaker = Breaker {
            config: CircuitBreaker { failure_threshold: 1, open_for: Duration::from_secs(1) },
            state: Mutex::new((0, BreakerState::Open { until: Instant::now() })),
        };
        let budget = Duration::from_secs(10);
        let generation = breaker.admit(budget).unwrap();
        {
            let state = breaker.state.lock().unwrap();
            assert!(matches!(state.1, BreakerState::HalfOpen { trial_expires } if trial_expires > Instant::now() + Duration::from_secs(5)));
        }
        drop(Admission { breaker: &breaker, generation, dispatched: false, finished: false });
        let next = breaker.admit(budget).unwrap();
        drop(Admission { breaker: &breaker, generation, dispatched: true, finished: false });
        assert!(matches!(breaker.state.lock().unwrap().1, BreakerState::HalfOpen { .. }));
        drop(Admission { breaker: &breaker, generation: next, dispatched: true, finished: false });
        assert!(matches!(breaker.state.lock().unwrap().1, BreakerState::Open { .. }));
        assert!(breaker.admit(budget).is_none());
    }

    #[test]
    fn oauth_token_response_rejects_duplicate_recognized_fields() {
        for body in [
            r#"{"access_token":"invalid token","access_token":"valid"}"#,
            r#"{"access_token":"valid","access_token":"valid"}"#,
            r#"{"access_token":"valid","token_type":"Basic","token_type":"Bearer"}"#,
            r#"{"access_token":"valid","token_type":null,"token_type":"Bearer"}"#,
            r#"{"access_token":"valid","expires_in":0,"expires_in":300}"#,
            r#"{"access_token":"valid","expires_in":null,"expires_in":300}"#,
        ] {
            assert_eq!(parse_token_response_bytes(body.as_bytes()).unwrap_err(), Error::TokenUnavailable);
        }
        for body in [
            r#"{"access_token":"valid"}"#,
            r#"{"access_token":"valid","token_type":"bEaReR","expires_in":1}"#,
            r#"{"access_token":"valid","future_field":0,"future_field":1}"#,
        ] {
            let (header, _) = parse_token_response_bytes(body.as_bytes()).unwrap();
            assert_eq!(header, HeaderValue::from_static("Bearer valid"));
            assert!(header.is_sensitive());
        }
        for body in [
            r#"{"access_token":"valid","token_type":null}"#,
            r#"{"access_token":"valid","expires_in":null}"#,
            r#"{"access_token":"valid","expires_in":0}"#,
        ] {
            assert_eq!(parse_token_response_bytes(body.as_bytes()).unwrap_err(), Error::TokenUnavailable);
        }
    }

    #[test]
    fn oauth_token_response_rejects_malformed_explicit_metadata() {
        for body in [
            serde_json::json!({"access_token":""}),
            serde_json::json!({"access_token":"bad token"}),
            serde_json::json!({"access_token":"bad=token"}),
            serde_json::json!({"access_token":"==="}),
            serde_json::json!({"access_token":"비밀"}),
            serde_json::json!({"access_token":"valid","token_type":null}),
            serde_json::json!({"access_token":"valid","token_type":123}),
            serde_json::json!({"access_token":"valid","token_type":"Basic"}),
            serde_json::json!({"access_token":"valid","expires_in":0}),
            serde_json::json!({"access_token":"valid","expires_in":-1}),
            serde_json::json!({"access_token":"valid","expires_in":null}),
            serde_json::json!({"access_token":"valid","expires_in":"3600"}),
            serde_json::json!({"access_token":"valid","expires_in":1.5}),
        ] {
            assert_eq!(parse_token_response(&body).unwrap_err(), Error::TokenUnavailable);
        }
        let (header, lifetime) = parse_token_response(&serde_json::json!({"access_token":"a-._~+/=="})).unwrap();
        assert_eq!(header, HeaderValue::from_static("Bearer a-._~+/=="));
        assert!(header.is_sensitive());
        assert_eq!(lifetime, DEFAULT_TOKEN_LIFETIME);
        let (_, lifetime) = parse_token_response(&serde_json::json!({"access_token":"valid","token_type":"bEaReR","expires_in":1})).unwrap();
        assert_eq!(lifetime, Duration::from_secs(1));
        let (_, lifetime) = parse_token_response(&serde_json::json!({"access_token":"valid","expires_in":u64::MAX})).unwrap();
        assert_eq!(lifetime, MAX_TOKEN_LIFETIME);
    }

    #[test]
    fn token_cache_budget_includes_response_latency() {
        let started = Instant::now();
        assert_eq!(token_cache_deadline(started, Duration::from_secs(1)), started + Duration::from_millis(500));
        assert_eq!(token_cache_deadline(started, Duration::from_secs(3600)), started + Duration::from_secs(3570));
        assert!(token_cache_deadline(started - Duration::from_secs(2), Duration::from_secs(1)) < Instant::now());
    }

    #[test]
    fn retry_after_requires_one_decimal_delta_and_clamps_without_overflow() {
        for (value, expected) in [
            ("0", Some(0)),
            ("00060", Some(60)),
            ("3600", Some(3600)),
            ("3601", Some(3600)),
            ("184467440737095516160000", Some(3600)),
            ("", None),
            ("+5", None),
            ("-5", None),
            ("1.5", None),
            ("5, 10", None),
            ("Wed, 21 Oct 2015 07:28:00 GMT", None),
            ("999999999999999999999x", None),
        ] {
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(RETRY_AFTER, HeaderValue::from_str(value).unwrap());
            assert_eq!(retry_after_hint(&headers), expected, "{value}");
        }
        let mut headers = reqwest::header::HeaderMap::new();
        assert_eq!(retry_after_hint(&headers), None);
        headers.append(RETRY_AFTER, HeaderValue::from_static("5"));
        headers.append(RETRY_AFTER, HeaderValue::from_static("10"));
        assert_eq!(retry_after_hint(&headers), None);
    }

    #[test]
    fn old_unauthorized_response_cannot_evict_a_new_token() {
        let oauth = OAuthClient {
            secret_source: None,
            config: OAuthConfig {
                token_url: "https://auth.example/token".into(),
                resolved: vec!["1.1.1.1:443".parse().unwrap()],
                client_id: "client".into(),
                client_secret: "secret".into(),
                scope: None,
                basic_auth: true,
            },
            token_url: Url::parse("https://auth.example/token").unwrap(),
            client: Mutex::new(Pinned { client: Client::new(), addresses: Vec::new(), last: DnsRefresh::Updated }),
            cached: Mutex::new(None),
            refresh: tokio::sync::Mutex::new(()),
            timeout: Duration::from_secs(1),
        };
        let token = |header: &'static str| {
            Arc::new(CachedToken { header: HeaderValue::from_static(header), expires: Instant::now() + Duration::from_secs(60) })
        };
        let old = token("Bearer old");
        let reissued = token("Bearer old");
        *oauth.cached.lock().unwrap() = Some(Arc::clone(&reissued));
        oauth.invalidate(&old);
        assert!(oauth.cached.lock().unwrap().as_ref().is_some_and(|cached| Arc::ptr_eq(cached, &reissued)));
        oauth.invalidate(&token("Bearer unrelated"));
        assert!(oauth.cached.lock().unwrap().is_some());
        oauth.invalidate(&Arc::clone(&reissued));
        assert!(oauth.cached.lock().unwrap().is_none());
    }
}

#[cfg(test)]
mod outbound_boundary_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, TcpListener};

    #[test]
    fn supplied_destination_addresses_obey_existing_dns_bound_without_truncation() {
        // In-memory loopback addresses under the existing development-only
        // policy. Nothing is contacted by this destination-vetting test.
        let addresses: Vec<SocketAddr> = (1..=33).map(|octet| SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, octet)), 80)).collect();
        assert!(vet_destination("http://localhost/", &addresses[..1], true, false).is_ok());
        assert!(vet_destination("http://localhost/", &addresses[..32], true, false).is_ok());
        assert_eq!(vet_destination("http://localhost/", &addresses, true, false), Err(Error::InvalidConfiguration));
        let repeated = [addresses[0]; 33];
        assert!(vet_destination("http://localhost/", &repeated, true, false).is_ok());
        let mut duplicated = addresses[..32].to_vec();
        duplicated.push(addresses[0]);
        assert!(vet_destination("http://localhost/", &duplicated, true, false).is_ok());
        duplicated.push(addresses[32]);
        assert_eq!(vet_destination("http://localhost/", &duplicated, true, false), Err(Error::InvalidConfiguration));
        let mut mixed = repeated.to_vec();
        mixed.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 80));
        assert_eq!(vet_destination("http://localhost/", &mixed, true, false), Err(Error::InvalidConfiguration));
        let wrong_port = SocketAddr::new(addresses[0].ip(), 81);
        assert_eq!(vet_destination("http://localhost/", &[wrong_port], true, false), Err(Error::InvalidConfiguration));
        assert_eq!(vet_destination("http://localhost/", &addresses[..1], false, false), Err(Error::InvalidConfiguration));
        let https_loopback = SocketAddr::new(addresses[0].ip(), 443);
        assert_eq!(vet_destination("https://fixture.invalid/", &[https_loopback], false, false), Err(Error::InvalidConfiguration));
    }

    #[test]
    fn broker_and_token_endpoint_reject_over_limit_supplied_addresses_at_construction() {
        // Synthetic, explicitly enabled loopback endpoints; constructing the
        // broker never sends an API request or retrieves an OAuth token.
        let addresses: Vec<SocketAddr> = (1..=33).map(|octet| SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, octet)), 80)).collect();
        let config = |resolved| EndpointConfig {
            name: "fixture".into(),
            url: "http://localhost/".into(),
            method: "GET".into(),
            timeout: Duration::from_secs(1),
            max_request_bytes: 8,
            max_response_bytes: 8,
            secret_header: None,
            resolved,
            allow_loopback: true,
            allow_private_networks: false,
            circuit_breaker: None,
            oauth: None,
            query: None,
        };
        assert!(Broker::new(vec![config(addresses[..32].to_vec())]).is_ok());
        assert!(matches!(Broker::new(vec![config(addresses.clone())]), Err(Error::InvalidConfiguration)));
        for len in [32, 33] {
            let mut endpoint = config(addresses[..1].to_vec());
            endpoint.oauth = Some(OAuthConfig {
                token_url: "http://localhost/token".into(),
                resolved: addresses[..len].to_vec(),
                client_id: "fixture-client".into(),
                client_secret: "dummy-fixture-value".into(),
                scope: None,
                basic_auth: false,
            });
            let result = Broker::new(vec![endpoint]);
            if len == 32 {
                assert!(result.is_ok());
            } else {
                assert!(matches!(result, Err(Error::InvalidConfiguration)));
            }
        }
    }

    // The only real socket in these tests is on a dedicated loopback address.
    // Supply the vetted loopback address explicitly to the actual pinned
    // client. A relative redirect could only reach the same test listener.
    fn local_fixture(response: &'static [u8]) -> (SocketAddr, std::thread::JoinHandle<Vec<String>>) {
        // Linux routes all of 127.0.0.0/8 to loopback; macOS only binds 127.0.0.1. The fixture is a single
        // ephemeral listener either way, so fall back instead of failing on developer machines.
        let listener = TcpListener::bind("127.0.0.2:0").or_else(|_| TcpListener::bind("127.0.0.1:0")).unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            let mut deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut socket, _)) => {
                        // macOS gives the accepted socket the listener's O_NONBLOCK, so the read below failed with EAGAIN whenever the request
                        // had not arrived yet (seen under load); Linux does not inherit it. Read with the timeout instead.
                        socket.set_nonblocking(false).unwrap();
                        socket.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
                        socket.set_write_timeout(Some(Duration::from_secs(1))).unwrap();
                        let mut request = Vec::new();
                        let mut buf = [0; 256];
                        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                            let n = socket.read(&mut buf).unwrap();
                            assert!(n > 0);
                            request.extend_from_slice(&buf[..n]);
                            assert!(request.len() <= 4096);
                        }
                        let line = std::str::from_utf8(&request).unwrap().lines().next().unwrap().to_string();
                        seen.push(line);
                        let payload = if seen.len() == 1 { response } else { b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}" };
                        socket.write_all(payload).unwrap();
                        if seen.len() > 1 {
                            break;
                        }
                        deadline = Instant::now() + Duration::from_millis(200);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
                    Err(e) => panic!("loopback fixture failed: {e}"),
                }
            }
            seen
        });
        (address, handle)
    }

    async fn fixture_response(response: &'static [u8], limit: usize) -> (u16, Result<Vec<u8>, Error>, Vec<String>) {
        let (address, server) = local_fixture(response);
        let url = vet_destination(&format!("http://localhost:{}/original", address.port()), &[address], true, false).unwrap();
        let client = pinned_client(&url, &[address], Duration::from_secs(1)).unwrap();
        let reply = client.get(url).send().await.unwrap();
        let status = reply.status().as_u16();
        let body = read_bounded(reply, limit).await;
        (status, body, server.join().unwrap())
    }

    #[tokio::test]
    async fn actual_pinned_loopback_response_does_not_follow_redirect() {
        let (status, body, seen) =
            fixture_response(b"HTTP/1.1 302 Found\r\nLocation: /forbidden\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}", 8).await;
        assert_eq!(status, 302);
        assert_eq!(body.unwrap(), b"{}");
        assert_eq!(seen, ["GET /original HTTP/1.1"]);
    }

    #[tokio::test]
    async fn actual_pinned_loopback_chunked_response_obeys_cumulative_byte_limit() {
        let response = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\nabcd\r\n4\r\nefgh\r\n0\r\n\r\n";
        let (status, body, seen) = fixture_response(response, 8).await;
        assert_eq!(status, 200);
        assert_eq!(body.unwrap(), b"abcdefgh");
        assert_eq!(seen, ["GET /original HTTP/1.1"]);
        let (status, body, seen) = fixture_response(response, 7).await;
        assert_eq!(status, 200);
        assert_eq!(body, Err(Error::ResponseTooLarge));
        assert_eq!(seen, ["GET /original HTTP/1.1"]);
    }
}

// Independent HTTP-04 tests; production module bytes above are unchanged.
#[cfg(test)]
mod outbound_terminal_boundary_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    fn listen() -> (SocketAddr, TcpListener) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        l.set_nonblocking(true).unwrap();
        (addr, l)
    }
    fn accept(l: &TcpListener) -> TcpStream {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match l.accept() {
                Ok((mut s, addr)) => {
                    assert!(addr.ip().is_loopback());
                    s.set_nonblocking(false).unwrap();
                    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                    s.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
                    // One exact JSON request, bounded local fixture reader.
                    let mut buf = Vec::new();
                    let mut tmp = [0_u8; 4096];
                    loop {
                        let n = s.read(&mut tmp).unwrap();
                        assert!(n > 0);
                        buf.extend_from_slice(&tmp[..n]);
                        assert!(buf.len() < 16 * 1024);
                        if let Some(i) = buf.windows(4).position(|v| v == b"\r\n\r\n") {
                            let header = std::str::from_utf8(&buf[..i]).unwrap();
                            assert!(header.starts_with("POST /fixture HTTP/1.1\r\n"));
                            let len = header
                                .lines()
                                .find_map(|line| {
                                    line.split_once(':')
                                        .filter(|(k, _)| k.eq_ignore_ascii_case("Content-Length"))
                                        .map(|(_, v)| v.trim().parse::<usize>().unwrap())
                                })
                                .unwrap();
                            if buf.len() >= i + 4 + len {
                                assert_eq!(serde_json::from_slice::<Value>(&buf[i + 4..i + 4 + len]).unwrap(), serde_json::json!({"q":"fixture"}));
                                return s;
                            }
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                Err(e) => panic!("fixture accept: {e}"),
            }
        }
    }
    fn broker(addr: SocketAddr, cap: usize, timeout: Duration) -> Broker {
        Broker::new(vec![EndpointConfig {
            name: "synthetic".into(),
            url: format!("http://{addr}/fixture"),
            method: "POST".into(),
            timeout,
            max_request_bytes: 128,
            max_response_bytes: cap,
            secret_header: None,
            resolved: vec![addr],
            allow_loopback: true,
            allow_private_networks: false,
            circuit_breaker: None,
            oauth: None,
            query: None,
        }])
        .unwrap()
    }
    fn headers(s: &mut TcpStream) {
        s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: keep-alive\r\n\r\n").unwrap();
    }
    fn chunk(s: &mut TcpStream, data: &[u8]) {
        assert!(!data.is_empty());
        write!(s, "{:x}\r\n", data.len()).unwrap();
        s.write_all(data).unwrap();
        s.write_all(b"\r\n").unwrap();
        s.flush().unwrap();
    }
    fn finish(s: &mut TcpStream) {
        s.write_all(b"0\r\n\r\n").unwrap();
        s.flush().unwrap();
    }
    fn closed(s: &mut TcpStream) {
        let mut b = [0_u8; 1];
        match s.read(&mut b) {
            Ok(0) => (),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe) => (),
            other => panic!("expected prompt peer close/drop, got {other:?}"),
        }
    }
    fn input() -> Value {
        serde_json::json!({"q":"fixture"})
    }
    async fn one(b: &Broker) -> Result<IntegrationResponse, Error> {
        b.call("synthetic", &input()).await
    }
    fn assert_single_request(l: TcpListener) {
        thread::sleep(Duration::from_millis(50));
        assert_eq!(l.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock, "no retry or extra provider attempt");
    }

    #[tokio::test]
    async fn complete_json_in_fragments_is_not_exposed_before_chunked_terminal() {
        let (a, l) = listen();
        let (ready, seen) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let server = thread::spawn(move || {
            let mut s = accept(&l);
            headers(&mut s);
            let bytes = "{\"text\":\"가😀\"}".as_bytes();
            for part in bytes.chunks(2) {
                chunk(&mut s, part);
            }
            ready.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            finish(&mut s);
            drop(s);
            assert_single_request(l);
        });
        let b = Arc::new(broker(a, 128, Duration::from_secs(2)));
        let running = b.clone();
        let mut task = tokio::spawn(async move { one(&running).await });
        tokio::time::timeout(Duration::from_secs(2), seen).await.unwrap().unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(100), &mut task).await.is_err(), "even valid complete JSON waits for HTTP terminal");
        release.send(()).unwrap();
        let result = tokio::time::timeout(Duration::from_secs(2), task).await.unwrap().unwrap().unwrap();
        assert_eq!(result.body, serde_json::json!({"text":"가😀"}));
        assert_eq!(result.status, 200);
        tokio::task::spawn_blocking(move || server.join().unwrap()).await.unwrap();
        println!("fragmented UTF-8 complete JSON withheld until final chunk; exactly one POST");
    }

    #[tokio::test]
    async fn actual_global_one_mib_json_limit_accepts_exact_and_closes_on_one_more() {
        for extra in [0usize, 1] {
            let (a, l) = listen();
            let server = thread::spawn(move || {
                let mut s = accept(&l);
                headers(&mut s);
                let mut value = vec![b'x'; MAX_BODY_BYTES + extra];
                value[0] = b'"';
                let len = value.len();
                value[len - 1] = b'"';
                for bytes in value.chunks(16384) {
                    chunk(&mut s, bytes);
                }
                if extra == 0 {
                    finish(&mut s);
                } else {
                    closed(&mut s);
                }
                drop(s);
                assert_single_request(l);
            });
            let b = broker(a, MAX_BODY_BYTES, Duration::from_secs(3));
            let result = tokio::time::timeout(Duration::from_secs(4), one(&b)).await.unwrap();
            if extra == 0 {
                assert_eq!(result.unwrap().body.as_str().unwrap().len(), MAX_BODY_BYTES - 2);
            } else {
                assert_eq!(result.unwrap_err(), Error::ResponseTooLarge);
            }
            tokio::task::spawn_blocking(move || server.join().unwrap()).await.unwrap();
        }
        println!("actual decoded bytes 1048576 accepted, 1048577 rejected before terminal; peer closed");
    }

    #[tokio::test]
    async fn oversized_declared_length_refuses_before_body_and_closes_peer() {
        let (a, l) = listen();
        let server = thread::spawn(move || {
            let mut s = accept(&l);
            write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
                MAX_BODY_BYTES + 1
            )
            .unwrap();
            s.flush().unwrap();
            closed(&mut s);
            drop(s);
            assert_single_request(l);
        });
        let b = broker(a, MAX_BODY_BYTES, Duration::from_secs(2));
        assert_eq!(tokio::time::timeout(Duration::from_secs(1), one(&b)).await.unwrap().unwrap_err(), Error::ResponseTooLarge);
        tokio::task::spawn_blocking(move || server.join().unwrap()).await.unwrap();
        println!("declared oversized response rejected without waiting for body");
    }

    #[tokio::test]
    async fn stalled_after_valid_json_times_out_without_terminal_success_and_closes_peer() {
        let (a, l) = listen();
        let server = thread::spawn(move || {
            let mut s = accept(&l);
            headers(&mut s);
            chunk(&mut s, b"{\"ok\":true}");
            closed(&mut s);
            drop(s);
            assert_single_request(l);
        });
        let b = broker(a, 128, Duration::from_millis(300));
        let t = Instant::now();
        let err = tokio::time::timeout(Duration::from_secs(2), one(&b)).await.unwrap().unwrap_err();
        assert_eq!(err, Error::Transport("HTTP transport failed".into()));
        assert!(t.elapsed() >= Duration::from_millis(200));
        tokio::task::spawn_blocking(move || server.join().unwrap()).await.unwrap();
        println!("stalled terminal timed out after dispatch as uncertain transport, peer closed");
    }

    #[tokio::test]
    async fn aborting_inflight_broker_future_releases_socket_and_allows_explicit_followup() {
        let (a, l) = listen();
        let (ready, seen) = tokio::sync::oneshot::channel();
        let (closed_tx, closed_rx) = tokio::sync::oneshot::channel();
        let server = thread::spawn(move || {
            let mut s = accept(&l);
            headers(&mut s);
            chunk(&mut s, b"{\"result\":1}");
            ready.send(()).unwrap();
            closed(&mut s);
            drop(s);
            closed_tx.send(()).unwrap();
            let mut s = accept(&l);
            headers(&mut s);
            chunk(&mut s, b"{\"result\":2}");
            finish(&mut s);
            drop(s);
            assert_single_request(l);
        });
        let b = Arc::new(broker(a, 128, Duration::from_secs(3)));
        let running = b.clone();
        let task = tokio::spawn(async move { one(&running).await });
        tokio::time::timeout(Duration::from_secs(2), seen).await.unwrap().unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        tokio::time::timeout(Duration::from_secs(2), closed_rx).await.unwrap().unwrap();
        assert_eq!(tokio::time::timeout(Duration::from_secs(2), one(&b)).await.unwrap().unwrap().body, serde_json::json!({"result":2}));
        tokio::task::spawn_blocking(move || server.join().unwrap()).await.unwrap();
        println!("aborted broker future closed first connection; exactly one explicit follow-up POST succeeded");
    }

    #[tokio::test]
    async fn truncated_or_sse_provider_payload_is_never_a_json_success() {
        for mode in ["chunk", "fixed", "sse"] {
            let (a, l) = listen();
            let server = thread::spawn(move || {
                let mut s = accept(&l);
                if mode == "chunk" {
                    headers(&mut s);
                    chunk(&mut s, b"{\"ok\":true}");
                } else if mode == "fixed" {
                    s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 50\r\nConnection: close\r\n\r\n{\"ok\":true}")
                        .unwrap();
                } else {
                    let data = b"event: token\ndata: {\"text\":\"partial\"}\n\nevent: end\ndata: {}\n\n";
                    write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len())
                        .unwrap();
                    s.write_all(data).unwrap();
                }
                s.flush().unwrap();
                drop(s);
                assert_single_request(l);
            });
            let b = broker(a, 128, Duration::from_secs(2));
            let err = one(&b).await.unwrap_err();
            assert_eq!(err, if mode == "sse" { Error::InvalidJsonResponse } else { Error::Transport("HTTP transport failed".into()) });
            tokio::task::spawn_blocking(move || server.join().unwrap()).await.unwrap();
        }
        println!("fixed/chunk truncated valid prefix and actual SSE event data do not settle JSON response");
    }
}
