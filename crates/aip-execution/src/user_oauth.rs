//! User OAuth 2.0 authorization code with PKCE (HTTP-06).
//!
//! Distinct from the client-credentials grant of `integrations`: here a signed-in end user links their own account at an
//! external provider, and later jobs run by that user call the provider with that user's token. The platform owns
//! everything an application would otherwise get wrong:
//!
//! - the provider, its client secret and the exact redirect URI are server configuration, never request input;
//! - `begin` creates a random single-use `state` and a PKCE (S256) verifier bound to the calling principal and provider,
//!   valid for a short time; only the state's hash and the encrypted verifier are stored;
//! - `complete` is an authenticated call by the same principal with the `state` and `code` the provider returned; a state
//!   that is unknown, replayed, expired or belongs to another principal is refused before any token exchange, and
//!   a consumed state is never usable again;
//! - tokens are stored per (principal, provider) as AES-256-GCM frames whose associated data binds the deployment, the
//!   principal and the provider, so a copied row cannot be opened under another identity;
//! - refresh is exclusive per link across server instances (a database row lock around the provider call), uses the stored
//!   refresh token at most once concurrently, keeps a rotated refresh token, and marks the link as needing re-authorization
//!   when the provider rejects it;
//! - unlinking deletes the local tokens first and then revokes at the provider (RFC 7009) when the provider has a
//!   revocation endpoint;
//! - a provider that is down or slow never produces a success and never changes stored tokens.
//!
//! Tokens appear only inside this module and in the `Authorization` header of the outbound call; errors, `Debug` output and
//! logs carry no token, code, state, verifier or provider response text.
use crate::integrations::{DnsRefresh, DnsRefreshReport, Pinned, Resolver, pinned_client, read_bounded, refresh_pin, vet_destination};
use aip_crypto::cell::{Context, DataKey};
use base64::Engine as _;
use reqwest::Url;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    future::Future,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

pub mod id_token;
use id_token::{IdTokenConfig, IdTokenVerifier};

pub const MIN_FLOW_TTL: Duration = Duration::from_secs(30);
pub const MAX_FLOW_TTL: Duration = Duration::from_secs(3600);
pub const DEFAULT_FLOW_TTL: Duration = Duration::from_secs(600);
pub const DEFAULT_PROVIDER_TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_PROVIDER_TIMEOUT: Duration = Duration::from_secs(60);
pub const MAX_DNS_REFRESH: Duration = Duration::from_secs(86_400);
/// Pending authorizations one principal may hold; the oldest expire on their own, further ones are refused.
pub const MAX_PENDING_FLOWS: usize = 10;
/// Default period of the background re-resolution of a provider's token, revocation and JWKS hosts (HTTP-11 mechanism).
pub const DEFAULT_DNS_REFRESH: Duration = Duration::from_secs(300);
/// Links per page when the operator tools walk the table.
pub const ADMIN_PAGE: usize = 100;
/// A token that expires within this many seconds is refreshed before use.
pub const REFRESH_MARGIN_SECONDS: i64 = 60;
const MAX_TOKEN_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_TOKEN_BYTES: usize = 8192;
const DEFAULT_ACCESS_LIFETIME_SECONDS: i64 = 300;
const MAX_ACCESS_LIFETIME_SECONDS: i64 = 24 * 3600;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The provider name is not configured.
    UnknownProvider,
    /// The state is unknown, already used, expired, malformed or belongs to another principal. These are not told apart.
    InvalidState,
    /// The provider's token endpoint refused the code or the refresh token (`invalid_grant` and similar).
    ProviderRejected,
    /// The provider could not be reached, timed out or answered with a server error or an unusable body.
    ProviderUnavailable,
    /// The principal has not linked this provider (or unlinked it).
    NotLinked,
    /// The link exists but the provider no longer honors it; the user must authorize again.
    ReauthRequired,
    /// The principal already has the maximum number of pending authorizations.
    TooManyFlows,
    /// The token response had no ID token, or it failed validation (signature, issuer, audience, nonce, expiry, `at_hash`).
    /// Nothing is stored and the tokens the provider just issued are revoked when the provider has a revocation endpoint.
    IdTokenInvalid,
    Storage,
    Crypto,
    InvalidInput,
}

/// A provider as the operator configured it. The secret and the endpoints never reach a caller.
#[derive(Clone)]
pub struct ProviderConfig {
    pub name: String,
    pub authorize_url: String,
    pub token_url: String,
    /// Vetted DNS answers for the token endpoint, pinned like an integration's.
    pub token_resolved: Vec<SocketAddr>,
    pub revoke_url: Option<String>,
    pub revoke_resolved: Vec<SocketAddr>,
    pub client_id: String,
    pub client_secret: String,
    pub scopes: Vec<String>,
    /// The exact redirect URI registered at the provider; sent verbatim and never taken from a request.
    pub redirect_uri: String,
    /// HTTP Basic client authentication when true, otherwise form fields.
    pub basic_auth: bool,
    pub allow_loopback: bool,
    pub allow_private_networks: bool,
    pub timeout: Duration,
    pub flow_ttl: Duration,
    /// OpenID Connect: when set, the `openid` scope is required, a `nonce` is sent and a valid ID token is required.
    pub id_token: Option<IdTokenConfig>,
    /// Period of the background re-resolution of this provider's hosts; zero disables it.
    pub dns_refresh: Duration,
}

impl std::fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderConfig").field("name", &self.name).finish_non_exhaustive()
    }
}

struct Provider {
    config: ProviderConfig,
    authorize: Url,
    token_url: Url,
    token: Mutex<Pinned>,
    revoke: Option<(Url, Mutex<Pinned>)>,
    id_token: Option<IdTokenVerifier>,
}

impl Provider {
    fn token_client(&self) -> reqwest::Client {
        self.token.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).client.clone()
    }
}

/// What an application may learn about a link. Never a token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkInfo {
    pub provider: String,
    pub scopes: Vec<String>,
    pub expires_at: i64,
    pub needs_reauthorization: bool,
}

/// What an operator may learn about a stored link: no token, no key material, and the owner only as the stored digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkSummary {
    pub owner: String,
    pub provider: String,
    pub scopes: Vec<String>,
    pub expires_at: i64,
    pub needs_reauthorization: bool,
    pub has_refresh_token: bool,
    /// `id:version` of the key the access token frame names, `None` when no access token is stored, `unreadable` for a frame
    /// that is not a well-formed cell.
    pub key: Option<String>,
    /// Whether the stored frames open under a configured key.
    pub readable: bool,
}

/// Result of one re-encryption pass.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RekeyReport {
    pub scanned: u64,
    /// Rows whose frames were rewritten under the active key (or would be, in a dry run).
    pub rewritten: u64,
    /// Rows already sealed under the active key.
    pub current: u64,
    /// Rows with no token to re-encrypt (waiting for re-authorization).
    pub empty: u64,
    /// Rows with a frame no configured key opens: left untouched, the user must link again.
    pub unreadable: u64,
    /// Rows another instance changed between the read and the compare-and-set; run the tool again.
    pub raced: u64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct NewFlow {
    pub state_hash: String,
    pub owner: String,
    pub provider: String,
    pub verifier_sealed: String,
    pub expires_at: i64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Flow {
    pub provider: String,
    pub verifier_sealed: String,
}

/// A stored link. Both tokens are sealed frames.
#[derive(Clone, PartialEq, Eq)]
pub struct LinkRow {
    pub owner: String,
    pub provider: String,
    pub access_sealed: Option<String>,
    pub refresh_sealed: Option<String>,
    pub expires_at: i64,
    pub scopes: String,
    pub needs_reauthorization: bool,
}

impl std::fmt::Debug for LinkRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkRow").field("provider", &self.provider).finish_non_exhaustive()
    }
}

/// What the provider said while a link was locked for refresh.
pub enum RefreshStep {
    Refreshed(LinkRow),
    /// The provider refused the refresh token: the link needs a new authorization.
    Rejected,
    /// The provider could not be asked or did not answer usably: change nothing.
    Unavailable,
}

pub enum RefreshOutcome {
    /// The link, current (possibly refreshed by another instance in the meantime).
    Current(LinkRow),
    NotLinked,
    ReauthRequired,
    Unavailable,
}

pub type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;
pub type RefreshFuture<'a> = Pin<Box<dyn Future<Output = RefreshStep> + Send + 'a>>;
pub type RefreshFn<'a> = dyn Fn(LinkRow) -> RefreshFuture<'a> + Send + Sync + 'a;

/// Durable state of the flows and links. PostgreSQL and MySQL implement it; the protocol above is the same for both.
pub trait Store: Send + Sync {
    /// Stores a flow after removing the owner's expired ones; `TooManyFlows` when the owner has `MAX_PENDING_FLOWS` live ones.
    fn put_flow(&self, flow: NewFlow, now: i64) -> StoreFuture<'_, ()>;
    /// Atomically removes and returns the unexpired flow with this state hash that belongs to `owner`. Anything else is `None`
    /// and leaves other principals' flows untouched.
    fn take_flow<'a>(&'a self, state_hash: &'a str, owner: &'a str, now: i64) -> StoreFuture<'a, Option<Flow>>;
    fn save_link(&self, link: LinkRow, now: i64) -> StoreFuture<'_, ()>;
    fn load_link<'a>(&'a self, owner: &'a str, provider: &'a str) -> StoreFuture<'a, Option<LinkRow>>;
    fn delete_link<'a>(&'a self, owner: &'a str, provider: &'a str) -> StoreFuture<'a, Option<LinkRow>>;
    /// Links ordered by (owner, provider), optionally filtered, strictly after the keyset cursor, at most `limit`.
    fn list_links<'a>(
        &'a self,
        provider: Option<&'a str>,
        owner: Option<&'a str>,
        after: Option<(&'a str, &'a str)>,
        limit: usize,
    ) -> StoreFuture<'a, Vec<LinkRow>>;
    /// Compare-and-set of the two sealed columns: stores `access` and `refresh` only if the row still holds exactly the frames of
    /// `old`. Returns whether it did. Nothing else on the row changes.
    fn replace_frames<'a>(&'a self, old: &'a LinkRow, access: Option<String>, refresh: Option<String>, now: i64) -> StoreFuture<'a, bool>;
    /// Locks the link row, re-reads it and, when it still expires within `margin` seconds of `now`, calls `step` while the
    /// lock is held and stores a refreshed row or marks the link as needing re-authorization.
    fn refresh_locked<'a>(
        &'a self,
        owner: &'a str,
        provider: &'a str,
        now: i64,
        margin: i64,
        step: &'a RefreshFn<'a>,
    ) -> StoreFuture<'a, RefreshOutcome>;
}

pub struct UserOAuth {
    providers: HashMap<String, Provider>,
    /// Seals every new frame.
    key: DataKey,
    /// Keys that may still open stored frames (a rotation in progress). They never seal.
    previous: Vec<DataKey>,
    store: OnceLock<Arc<dyn Store>>,
    schema: String,
    refresh_tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl Drop for UserOAuth {
    fn drop(&mut self) {
        for task in self.refresh_tasks.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).drain(..) {
            task.abort();
        }
    }
}

fn sha256_hex(value: &str) -> String {
    Sha256::digest(value.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn random_token(bytes: usize) -> Result<String, Error> {
    let mut buffer = vec![0u8; bytes];
    getrandom::fill(&mut buffer).map_err(|_| Error::Crypto)?;
    Ok(b64url(&buffer))
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_secs() as i64).unwrap_or(0)
}

pub fn valid_provider_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn valid_token_text(token: &str) -> bool {
    let core = token.trim_end_matches('=');
    !core.is_empty() && token.len() <= MAX_TOKEN_BYTES && core.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/".contains(&byte))
}

fn valid_scope_token(scope: &str) -> bool {
    !scope.is_empty() && scope.len() <= 128 && scope.bytes().all(|byte| (0x21..=0x7e).contains(&byte) && byte != b'"' && byte != b'\\')
}

/// Pure operator policy shared by configuration preflight and runtime construction.
pub struct ProviderPolicy<'a> {
    pub name: &'a str,
    pub authorize_url: &'a str,
    pub redirect_uri: &'a str,
    pub scopes: &'a [String],
    pub allow_loopback: bool,
    pub timeout: Duration,
    pub flow_ttl: Duration,
    pub dns_refresh: Duration,
    pub requires_id_token: bool,
}

impl ProviderPolicy<'_> {
    /// Returns the parsed browser destination; server-side destinations are
    /// resolved and vetted separately by the existing pinned-client path.
    pub fn validate(&self) -> Result<Url, &'static str> {
        if !valid_provider_name(self.name) {
            return Err("provider.name");
        }
        if self.scopes.len() > 32
            || !self.scopes.iter().all(|scope| valid_scope_token(scope))
            || (self.requires_id_token && !self.scopes.iter().any(|scope| scope == "openid"))
        {
            return Err("provider.scopes");
        }
        if !(MIN_FLOW_TTL..=MAX_FLOW_TTL).contains(&self.flow_ttl) {
            return Err("provider.flow_ttl_seconds");
        }
        if self.timeout.is_zero() || self.timeout > MAX_PROVIDER_TIMEOUT {
            return Err("provider.timeout_ms");
        }
        if self.dns_refresh > MAX_DNS_REFRESH {
            return Err("provider.dns_refresh_seconds");
        }
        let authorize = Url::parse(self.authorize_url).map_err(|_| "provider.authorize_url")?;
        let scheme_ok = |url: &Url| url.scheme() == "https" || (self.allow_loopback && url.scheme() == "http" && is_loopback_host(url));
        if authorize.query().is_some()
            || authorize.fragment().is_some()
            || !authorize.username().is_empty()
            || authorize.password().is_some()
            || authorize.host_str().is_none()
            || !scheme_ok(&authorize)
        {
            return Err("provider.authorize_url");
        }
        let redirect = Url::parse(self.redirect_uri).map_err(|_| "provider.redirect_uri")?;
        if redirect.fragment().is_some() || !scheme_ok(&redirect) || self.redirect_uri.len() > 2048 {
            return Err("provider.redirect_uri");
        }
        Ok(authorize)
    }
}

impl ProviderConfig {
    fn policy(&self) -> ProviderPolicy<'_> {
        ProviderPolicy {
            name: &self.name,
            authorize_url: &self.authorize_url,
            redirect_uri: &self.redirect_uri,
            scopes: &self.scopes,
            allow_loopback: self.allow_loopback,
            timeout: self.timeout,
            flow_ttl: self.flow_ttl,
            dns_refresh: self.dns_refresh,
            requires_id_token: self.id_token.is_some(),
        }
    }
}

impl UserOAuth {
    pub fn new(providers: Vec<ProviderConfig>, key: DataKey, schema: &str) -> Result<Self, Error> {
        if providers.is_empty() || providers.len() > 32 || schema.is_empty() || schema.len() > 256 {
            return Err(Error::InvalidInput);
        }
        let mut map = HashMap::new();
        for config in providers {
            if config.client_id.is_empty() || config.client_id.len() > 512 || config.client_secret.is_empty() || config.client_secret.len() > 8192 {
                return Err(Error::InvalidInput);
            }
            let authorize = config.policy().validate().map_err(|_| Error::InvalidInput)?;
            let token_url = vet_destination(&config.token_url, &config.token_resolved, config.allow_loopback, config.allow_private_networks)
                .map_err(|_| Error::InvalidInput)?;
            let token_client = pinned_client(&token_url, &config.token_resolved, config.timeout).map_err(|_| Error::InvalidInput)?;
            let token = Mutex::new(Pinned::new(token_client, config.token_resolved.clone()));
            let revoke = match &config.revoke_url {
                Some(raw) => {
                    let url = vet_destination(raw, &config.revoke_resolved, config.allow_loopback, config.allow_private_networks)
                        .map_err(|_| Error::InvalidInput)?;
                    let client = pinned_client(&url, &config.revoke_resolved, config.timeout).map_err(|_| Error::InvalidInput)?;
                    Some((url, Mutex::new(Pinned::new(client, config.revoke_resolved.clone()))))
                }
                None => None,
            };
            let id_token = match &config.id_token {
                Some(oidc) => Some(
                    IdTokenVerifier::new(oidc.clone(), config.timeout, config.allow_loopback, config.allow_private_networks)
                        .map_err(|_| Error::InvalidInput)?,
                ),
                None => None,
            };
            let name = config.name.clone();
            if map.insert(name, Provider { config, authorize, token_url, token, revoke, id_token }).is_some() {
                return Err(Error::InvalidInput);
            }
        }
        Ok(Self {
            providers: map,
            key,
            previous: Vec::new(),
            store: OnceLock::new(),
            schema: schema.to_owned(),
            refresh_tasks: Mutex::new(Vec::new()),
        })
    }

    /// Keys that still open frames sealed before a rotation. New frames are always sealed with the active key; once
    /// `rekey` reports nothing readable under an old key the operator removes it. A key whose id and version equal another
    /// configured key is refused, because a frame header could then not name its key.
    pub fn with_previous_keys(mut self, previous: Vec<DataKey>) -> Result<Self, Error> {
        let mut named = std::collections::HashSet::new();
        named.insert((self.key.id().to_owned(), self.key.version()));
        if previous.len() > 8 || !previous.iter().all(|key| named.insert((key.id().to_owned(), key.version()))) {
            return Err(Error::InvalidInput);
        }
        self.previous = previous;
        Ok(self)
    }

    pub fn install_store(&self, store: Arc<dyn Store>) {
        let _ = self.store.set(store);
    }

    pub fn has_store(&self) -> bool {
        self.store.get().is_some()
    }

    pub fn provider_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.providers.keys().cloned().collect();
        names.sort();
        names
    }

    pub fn knows(&self, provider: &str) -> bool {
        self.providers.contains_key(provider)
    }

    fn store(&self) -> Result<&Arc<dyn Store>, Error> {
        self.store.get().ok_or(Error::Storage)
    }

    fn provider(&self, name: &str) -> Result<&Provider, Error> {
        self.providers.get(name).ok_or(Error::UnknownProvider)
    }

    fn context<'a>(&'a self, field: &'a str, row: &'a str) -> Context<'a> {
        Context { schema: &self.schema, resource: "user_oauth", field, row_id: row, scope_kind: "service", scope_id: "global" }
    }

    /// Row identity inside the associated data: binds the principal and the provider without putting the principal's name
    /// (which may be long) into the frame header.
    fn row_id(owner: &str, provider: &str) -> String {
        format!("{}|{provider}", &sha256_hex(owner)[..32])
    }

    fn seal(&self, field: &str, row: &str, plaintext: &str) -> Result<String, Error> {
        self.key.seal(&self.context(field, row), plaintext.as_bytes()).map_err(|_| Error::Crypto)
    }

    /// The configured key a frame header names: the active key or a previous one.
    fn key_for_frame(&self, frame: &str) -> Option<&DataKey> {
        let header = aip_crypto::cell::parse_header(frame).ok()?;
        std::iter::once(&self.key).chain(&self.previous).find(|key| key.id() == header.dek_id && key.version() == header.version)
    }

    fn open(&self, field: &str, row: &str, frame: &str) -> Result<String, Error> {
        let key = self.key_for_frame(frame).ok_or(Error::Crypto)?;
        let bytes = key.open(&self.context(field, row), frame).map_err(|_| Error::Crypto)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| Error::Crypto)
    }

    /// Starts an authorization for `owner`. Returns the URL the user's browser must open and the seconds until it expires.
    pub async fn begin(&self, owner: &str, provider_name: &str) -> Result<(String, u64), Error> {
        let provider = self.provider(provider_name)?;
        let store = self.store()?;
        let state = random_token(32)?;
        let verifier = random_token(48)?;
        let state_hash = sha256_hex(&state);
        let now = unix_now();
        let ttl = provider.config.flow_ttl.as_secs();
        let verifier_sealed = self.seal(&format!("verifier:{}", &state_hash[..32]), &Self::row_id(owner, provider_name), &verifier)?;
        store
            .put_flow(
                NewFlow { state_hash, owner: owner.to_owned(), provider: provider_name.to_owned(), verifier_sealed, expires_at: now + ttl as i64 },
                now,
            )
            .await?;
        let challenge = b64url(&Sha256::digest(verifier.as_bytes()));
        let mut url = provider.authorize.clone();
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("response_type", "code");
            pairs.append_pair("client_id", &provider.config.client_id);
            pairs.append_pair("redirect_uri", &provider.config.redirect_uri);
            if !provider.config.scopes.is_empty() {
                pairs.append_pair("scope", &provider.config.scopes.join(" "));
            }
            pairs.append_pair("state", &state);
            if provider.id_token.is_some() {
                pairs.append_pair("nonce", &id_token::nonce_for_state(&state));
            }
            pairs.append_pair("code_challenge", &challenge);
            pairs.append_pair("code_challenge_method", "S256");
        }
        Ok((url.to_string(), ttl))
    }

    /// Finishes an authorization: `owner` presents the `state` and `code` the provider sent to the redirect URI.
    pub async fn complete(&self, owner: &str, state: &str, code: &str) -> Result<LinkInfo, Error> {
        // Cheap shape checks first; none of them reveals whether a state exists.
        if state.len() != 43 || !state.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_') {
            return Err(Error::InvalidState);
        }
        if code.is_empty() || code.len() > 2048 || !code.bytes().all(|byte| (0x21..=0x7e).contains(&byte)) {
            return Err(Error::InvalidInput);
        }
        let store = self.store()?;
        let state_hash = sha256_hex(state);
        // Single use and principal binding are one atomic statement: nothing is exchanged unless this returns a flow.
        let flow = store.take_flow(&state_hash, owner, unix_now()).await?.ok_or(Error::InvalidState)?;
        let provider = self.provider(&flow.provider)?;
        let verifier = self.open(&format!("verifier:{}", &state_hash[..32]), &Self::row_id(owner, &flow.provider), &flow.verifier_sealed)?;
        let granted = self
            .token_request(
                provider,
                &[
                    ("grant_type", "authorization_code"),
                    ("code", code),
                    ("redirect_uri", &provider.config.redirect_uri),
                    ("code_verifier", &verifier),
                ],
            )
            .await?;
        let row_id = Self::row_id(owner, &flow.provider);
        if let Some(verifier) = &provider.id_token {
            let verdict = match granted.id_token.as_deref() {
                Some(token) => {
                    verifier.verify(token, &provider.config.client_id, &id_token::nonce_for_state(state), &granted.access_token).await.map(|_| ())
                }
                None => Err(id_token::Refusal::Malformed),
            };
            if verdict.is_err() {
                // The provider already issued tokens for a grant the platform refuses to keep: end that grant.
                self.revoke_remote(provider, Some(&granted.access_token), granted.refresh_token.as_deref()).await;
                return Err(Error::IdTokenInvalid);
            }
        }
        let access = granted.access_token;
        let link = LinkRow {
            owner: owner.to_owned(),
            provider: flow.provider.clone(),
            access_sealed: Some(self.seal("access", &row_id, &access)?),
            refresh_sealed: granted.refresh_token.as_deref().map(|token| self.seal("refresh", &row_id, token)).transpose()?,
            expires_at: unix_now().saturating_add(granted.lifetime),
            scopes: granted.scope.unwrap_or_else(|| provider.config.scopes.join(" ")),
            needs_reauthorization: false,
        };
        let info = Self::info(&link);
        store.save_link(link, unix_now()).await?;
        Ok(info)
    }

    fn info(link: &LinkRow) -> LinkInfo {
        LinkInfo {
            provider: link.provider.clone(),
            scopes: link.scopes.split(' ').filter(|scope| !scope.is_empty()).map(str::to_owned).collect(),
            expires_at: link.expires_at,
            needs_reauthorization: link.needs_reauthorization,
        }
    }

    pub async fn status(&self, owner: &str, provider_name: &str) -> Result<Option<LinkInfo>, Error> {
        self.provider(provider_name)?;
        Ok(self.store()?.load_link(owner, provider_name).await?.map(|link| Self::info(&link)))
    }

    /// Deletes the local link, then asks the provider to revoke. Returns whether the provider confirmed the revocation
    /// (`None`: no revocation endpoint or nothing was stored). The local tokens are gone either way.
    pub async fn unlink(&self, owner: &str, provider_name: &str) -> Result<(bool, Option<bool>), Error> {
        self.unlink_with(owner, provider_name, true).await
    }

    /// As `unlink`; `revoke_at_provider = false` is the operator purge that only deletes the stored row (a provider that is
    /// gone or an owner whose tokens must not be sent anywhere).
    pub async fn unlink_with(&self, owner: &str, provider_name: &str, revoke_at_provider: bool) -> Result<(bool, Option<bool>), Error> {
        let provider = self.provider(provider_name)?;
        let Some(link) = self.store()?.delete_link(owner, provider_name).await? else { return Ok((false, None)) };
        if !revoke_at_provider || provider.revoke.is_none() {
            return Ok((true, None));
        }
        let row_id = Self::row_id(owner, provider_name);
        let access = link.access_sealed.as_deref().and_then(|frame| self.open("access", &row_id, frame).ok());
        let refresh = link.refresh_sealed.as_deref().and_then(|frame| self.open("refresh", &row_id, frame).ok());
        Ok((true, self.revoke_remote(provider, access.as_deref(), refresh.as_deref()).await.or(Some(false))))
    }

    /// RFC 7009 revocation at the provider. Prefers the refresh token: revoking it ends the whole grant at most providers.
    /// `None` when the provider has no revocation endpoint; `Some(false)` when there was no token to send or the provider did
    /// not confirm.
    async fn revoke_remote(&self, provider: &Provider, access: Option<&str>, refresh: Option<&str>) -> Option<bool> {
        let (url, pinned) = provider.revoke.as_ref()?;
        let client = pinned.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).client.clone();
        let (token, hint) = match (refresh, access) {
            (Some(token), _) => (token, "refresh_token"),
            (None, Some(token)) => (token, "access_token"),
            _ => return Some(false),
        };
        let mut form = vec![("token", token), ("token_type_hint", hint)];
        let mut request = client.post(url.clone());
        request = self.authenticate(provider, request, &mut form);
        Some(match request.form(&form).send().await {
            Ok(response) => response.status().is_success(),
            Err(_) => false,
        })
    }

    /// Operator view of the stored links, one page: no token, no key. `owner` is the stored digest.
    pub async fn list_links(
        &self,
        provider: Option<&str>,
        owner: Option<&str>,
        after: Option<(&str, &str)>,
        limit: usize,
    ) -> Result<Vec<LinkSummary>, Error> {
        if provider.is_some_and(|name| !valid_provider_name(name)) || limit == 0 || limit > 1000 {
            return Err(Error::InvalidInput);
        }
        let rows = self.store()?.list_links(provider, owner, after, limit).await?;
        Ok(rows.iter().map(|row| self.summary(row)).collect())
    }

    fn summary(&self, row: &LinkRow) -> LinkSummary {
        let row_id = Self::row_id(&row.owner, &row.provider);
        let frames = [("access", &row.access_sealed), ("refresh", &row.refresh_sealed)];
        let readable = frames.iter().all(|(field, frame)| frame.as_deref().is_none_or(|frame| self.open(field, &row_id, frame).is_ok()));
        let key = row.access_sealed.as_deref().or(row.refresh_sealed.as_deref()).map(|frame| match aip_crypto::cell::parse_header(frame) {
            Ok(header) => format!("{}:{}", header.dek_id, header.version),
            Err(_) => "unreadable".to_owned(),
        });
        LinkSummary {
            owner: row.owner.clone(),
            provider: row.provider.clone(),
            scopes: row.scopes.split(' ').filter(|scope| !scope.is_empty()).map(str::to_owned).collect(),
            expires_at: row.expires_at,
            needs_reauthorization: row.needs_reauthorization,
            has_refresh_token: row.refresh_sealed.is_some(),
            key,
            readable,
        }
    }

    /// Re-encrypts every stored token under the active key without relinking. Each row is opened with whichever configured
    /// key its frames name and sealed again under the active key (same associated data: the row identity does not change),
    /// then stored by compare-and-set on the old frames, so a refresh that runs meanwhile wins and the row is reported
    /// `raced` instead of being overwritten. A row no configured key opens is left as it is. `dry_run` changes nothing.
    pub async fn rekey(&self, dry_run: bool) -> Result<RekeyReport, Error> {
        let store = self.store()?;
        let mut report = RekeyReport::default();
        let mut cursor: Option<(String, String)> = None;
        loop {
            let page = store.list_links(None, None, cursor.as_ref().map(|(owner, provider)| (owner.as_str(), provider.as_str())), ADMIN_PAGE).await?;
            let Some(last) = page.last() else { break };
            cursor = Some((last.owner.clone(), last.provider.clone()));
            for row in &page {
                report.scanned += 1;
                if row.access_sealed.is_none() && row.refresh_sealed.is_none() {
                    report.empty += 1;
                    continue;
                }
                let row_id = Self::row_id(&row.owner, &row.provider);
                let reseal = |field: &str, frame: &Option<String>| -> Result<(Option<String>, bool), Error> {
                    let Some(frame) = frame else { return Ok((None, false)) };
                    let header = aip_crypto::cell::parse_header(frame).map_err(|_| Error::Crypto)?;
                    let active = header.dek_id == self.key.id() && header.version == self.key.version();
                    let plaintext = self.open(field, &row_id, frame)?;
                    if active { Ok((Some(frame.clone()), false)) } else { Ok((Some(self.seal(field, &row_id, &plaintext)?), true)) }
                };
                let (Ok((access, access_changed)), Ok((refresh, refresh_changed))) =
                    (reseal("access", &row.access_sealed), reseal("refresh", &row.refresh_sealed))
                else {
                    report.unreadable += 1;
                    continue;
                };
                if !access_changed && !refresh_changed {
                    report.current += 1;
                } else if dry_run || store.replace_frames(row, access, refresh, unix_now()).await? {
                    report.rewritten += 1;
                } else {
                    report.raced += 1;
                }
            }
            if page.len() < ADMIN_PAGE {
                break;
            }
        }
        Ok(report)
    }

    /// Re-resolves the token, revocation and JWKS hosts of every provider, vetting each answer set exactly like startup
    /// (HTTP-11). An in-flight request keeps the client it started with. Nothing is swapped on a failed or rejected answer.
    pub async fn refresh_dns(&self, resolver: &dyn Resolver) -> Vec<DnsRefreshReport> {
        let mut reports = Vec::new();
        for name in self.provider_names() {
            reports.extend(self.refresh_provider_dns(&name, resolver).await);
        }
        reports
    }

    /// As `refresh_dns`, for one provider. Empty for an unknown name.
    pub async fn refresh_provider_dns(&self, name: &str, resolver: &dyn Resolver) -> Vec<DnsRefreshReport> {
        let Some(provider) = self.providers.get(name) else { return Vec::new() };
        let config = &provider.config;
        let report = |target: &'static str, outcome: DnsRefresh| DnsRefreshReport { endpoint: name.to_owned(), target, outcome };
        let mut reports = vec![report(
            "token_url",
            refresh_pin(resolver, &provider.token_url, &provider.token, config.timeout, config.allow_loopback, config.allow_private_networks).await,
        )];
        if let Some((url, pinned)) = &provider.revoke {
            reports.push(report(
                "revoke_url",
                refresh_pin(resolver, url, pinned, config.timeout, config.allow_loopback, config.allow_private_networks).await,
            ));
        }
        if let Some(verifier) = &provider.id_token {
            reports.push(report("jwks_url", verifier.refresh_dns(resolver).await));
        }
        reports
    }

    /// The addresses currently pinned for `target` (`token_url`, `revoke_url` or `jwks_url`) of a provider.
    pub fn pinned_addresses(&self, provider: &str, target: &str) -> Option<(Vec<SocketAddr>, DnsRefresh)> {
        let provider = self.providers.get(provider)?;
        let pinned = match target {
            "token_url" => &provider.token,
            "revoke_url" => &provider.revoke.as_ref()?.1,
            "jwks_url" => &provider.id_token.as_ref()?.pinned,
            _ => return None,
        };
        let state = pinned.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        Some((state.addresses.clone(), state.last))
    }

    /// Starts one background task per provider that re-resolves its hosts every `dns_refresh` until this service is dropped.
    /// Providers whose hosts are all IP literals, or with `dns_refresh` zero, start nothing. Call it inside a Tokio runtime.
    pub fn start_dns_refresh(self: &Arc<Self>, resolver: Arc<dyn Resolver>) -> usize {
        let mut started = 0;
        for (name, provider) in &self.providers {
            let interval = provider.config.dns_refresh;
            let names_host = provider.token_url.domain().is_some()
                || provider.revoke.as_ref().is_some_and(|(url, _)| url.domain().is_some())
                || provider.id_token.as_ref().is_some_and(|verifier| verifier.url.domain().is_some());
            if interval.is_zero() || !names_host {
                continue;
            }
            let (weak, name, resolver) = (Arc::downgrade(self), name.clone(), resolver.clone());
            let task = tokio::spawn(async move {
                let mut ticker = tokio::time::interval(interval);
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                ticker.tick().await;
                loop {
                    ticker.tick().await;
                    let Some(service) = weak.upgrade() else { return };
                    let _ = service.refresh_provider_dns(&name, resolver.as_ref()).await;
                }
            });
            self.refresh_tasks.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(task);
            started += 1;
        }
        started
    }

    /// The `Authorization` header value for a call made on behalf of `owner`, refreshed when it is about to expire.
    pub async fn bearer(&self, owner: &str, provider_name: &str) -> Result<String, Error> {
        let provider = self.provider(provider_name)?;
        let store = self.store()?;
        let row_id = Self::row_id(owner, provider_name);
        let now = unix_now();
        let link = store.load_link(owner, provider_name).await?.ok_or(Error::NotLinked)?;
        if link.needs_reauthorization {
            return Err(Error::ReauthRequired);
        }
        let link = if link.expires_at - now > REFRESH_MARGIN_SECONDS && link.access_sealed.is_some() {
            link
        } else {
            if link.refresh_sealed.is_none() {
                return if link.expires_at > now && link.access_sealed.is_some() {
                    Ok(self.format_bearer(&row_id, &link)?)
                } else {
                    Err(Error::ReauthRequired)
                };
            }
            let step = |current: LinkRow| -> RefreshFuture<'_> { Box::pin(self.refresh_step(provider, current)) };
            match store.refresh_locked(owner, provider_name, now, REFRESH_MARGIN_SECONDS, &step).await? {
                RefreshOutcome::Current(link) => link,
                RefreshOutcome::NotLinked => return Err(Error::NotLinked),
                RefreshOutcome::ReauthRequired => return Err(Error::ReauthRequired),
                RefreshOutcome::Unavailable => return Err(Error::ProviderUnavailable),
            }
        };
        self.format_bearer(&row_id, &link)
    }

    fn format_bearer(&self, row_id: &str, link: &LinkRow) -> Result<String, Error> {
        let frame = link.access_sealed.as_deref().ok_or(Error::ReauthRequired)?;
        // A frame that cannot be opened (rotated key, tampered row) is a link that must be made again, not an outage.
        let token = self.open("access", row_id, frame).map_err(|_| Error::ReauthRequired)?;
        Ok(format!("Bearer {token}"))
    }

    async fn refresh_step(&self, provider: &Provider, current: LinkRow) -> RefreshStep {
        let row_id = Self::row_id(&current.owner, &current.provider);
        let Some(frame) = &current.refresh_sealed else { return RefreshStep::Rejected };
        let Ok(refresh) = self.open("refresh", &row_id, frame) else { return RefreshStep::Rejected };
        match self.token_request(provider, &[("grant_type", "refresh_token"), ("refresh_token", &refresh)]).await {
            Ok(granted) => {
                let refresh_sealed = match granted.refresh_token {
                    // Providers that rotate refresh tokens invalidate the old one: the new one must replace it.
                    Some(new) => self.seal("refresh", &row_id, &new),
                    None => Ok(frame.clone()),
                };
                let access_sealed = self.seal("access", &row_id, &granted.access_token);
                match (access_sealed, refresh_sealed) {
                    (Ok(access_sealed), Ok(refresh_sealed)) => RefreshStep::Refreshed(LinkRow {
                        access_sealed: Some(access_sealed),
                        refresh_sealed: Some(refresh_sealed),
                        expires_at: unix_now().saturating_add(granted.lifetime),
                        scopes: granted.scope.unwrap_or(current.scopes.clone()),
                        needs_reauthorization: false,
                        ..current
                    }),
                    _ => RefreshStep::Unavailable,
                }
            }
            Err(Error::ProviderRejected) => RefreshStep::Rejected,
            Err(_) => RefreshStep::Unavailable,
        }
    }

    fn authenticate<'a>(
        &self,
        provider: &'a Provider,
        request: reqwest::RequestBuilder,
        form: &mut Vec<(&'a str, &'a str)>,
    ) -> reqwest::RequestBuilder {
        if provider.config.basic_auth {
            // RFC 6749 section 2.3.1: form-encode each credential before they are joined by the Basic separator.
            let id: String = url::form_urlencoded::byte_serialize(provider.config.client_id.as_bytes()).collect();
            let secret: String = url::form_urlencoded::byte_serialize(provider.config.client_secret.as_bytes()).collect();
            request.basic_auth(id, Some(secret))
        } else {
            form.push(("client_id", &provider.config.client_id));
            form.push(("client_secret", &provider.config.client_secret));
            request
        }
    }

    async fn token_request(&self, provider: &Provider, params: &[(&str, &str)]) -> Result<Granted, Error> {
        let mut form: Vec<(&str, &str)> = params.to_vec();
        let request = provider.token_client().post(provider.token_url.clone()).header(reqwest::header::ACCEPT, "application/json");
        let request = self.authenticate(provider, request, &mut form);
        let response = tokio::time::timeout(provider.config.timeout, request.form(&form).send())
            .await
            .map_err(|_| Error::ProviderUnavailable)?
            .map_err(|_| Error::ProviderUnavailable)?;
        let status = response.status();
        let body = tokio::time::timeout(provider.config.timeout, read_bounded(response, MAX_TOKEN_RESPONSE_BYTES))
            .await
            .map_err(|_| Error::ProviderUnavailable)?
            .map_err(|_| Error::ProviderUnavailable)?;
        if status.is_client_error() {
            // 400 invalid_grant / invalid_client / unauthorized_client: the grant is not usable. 429 is an outage, not a verdict.
            return if status.as_u16() == 429 || status.as_u16() == 408 { Err(Error::ProviderUnavailable) } else { Err(Error::ProviderRejected) };
        }
        if !status.is_success() {
            return Err(Error::ProviderUnavailable);
        }
        parse_token_response(&body)
    }
}

fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

struct Granted {
    id_token: Option<String>,
    access_token: String,
    refresh_token: Option<String>,
    lifetime: i64,
    scope: Option<String>,
}

/// Duplicate JSON members are ambiguous token metadata and are refused, like the client-credentials parser does.
#[derive(serde::Deserialize)]
struct TokenFields {
    #[serde(rename = "access_token")]
    _a: Option<serde::de::IgnoredAny>,
    #[serde(rename = "refresh_token")]
    _r: Option<serde::de::IgnoredAny>,
    #[serde(rename = "token_type")]
    _t: Option<serde::de::IgnoredAny>,
    #[serde(rename = "expires_in")]
    _e: Option<serde::de::IgnoredAny>,
    #[serde(rename = "scope")]
    _s: Option<serde::de::IgnoredAny>,
    #[serde(rename = "id_token")]
    _i: Option<serde::de::IgnoredAny>,
}

fn parse_token_response(body: &[u8]) -> Result<Granted, Error> {
    serde_json::from_slice::<TokenFields>(body).map_err(|_| Error::ProviderUnavailable)?;
    let value: Value = serde_json::from_slice(body).map_err(|_| Error::ProviderUnavailable)?;
    let access = value["access_token"].as_str().filter(|token| valid_token_text(token)).ok_or(Error::ProviderUnavailable)?;
    if !value["token_type"].as_str().is_some_and(|kind| kind.eq_ignore_ascii_case("bearer")) {
        return Err(Error::ProviderUnavailable);
    }
    let refresh = match value.get("refresh_token") {
        None | Some(Value::Null) => None,
        Some(Value::String(token)) if valid_token_text(token) => Some(token.clone()),
        Some(_) => return Err(Error::ProviderUnavailable),
    };
    let lifetime = match value.get("expires_in") {
        None | Some(Value::Null) => DEFAULT_ACCESS_LIFETIME_SECONDS,
        Some(number) => number
            .as_i64()
            .filter(|seconds| *seconds > 0)
            .map(|seconds| seconds.min(MAX_ACCESS_LIFETIME_SECONDS))
            .ok_or(Error::ProviderUnavailable)?,
    };
    let scope = match value.get("scope") {
        None | Some(Value::Null) => None,
        Some(Value::String(scope)) if scope.len() <= 2048 && scope.split(' ').all(|part| part.is_empty() || valid_scope_token(part)) => {
            Some(scope.clone())
        }
        Some(_) => return Err(Error::ProviderUnavailable),
    };
    let id_token = match value.get("id_token") {
        None | Some(Value::Null) => None,
        // Any bounded string: a malformed ID token is a refusal of this grant (and revokes it), not an unusable response.
        Some(Value::String(token)) if token.len() <= id_token::MAX_ID_TOKEN_BYTES => Some(token.clone()),
        Some(_) => return Err(Error::ProviderUnavailable),
    };
    Ok(Granted { id_token, access_token: access.to_owned(), refresh_token: refresh, lifetime, scope })
}

#[cfg(test)]
mod oidc_keys;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_oidc;
