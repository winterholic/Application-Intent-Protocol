//! OpenID Connect ID token validation for the user OAuth code flow (HTTP-06).
//!
//! A provider that is configured with an `id_token` section is an OpenID Provider: the platform sends a `nonce` with the
//! authorization request and refuses to store a link unless the token response carries an ID token that
//!
//! - is signed with an algorithm the operator allowed (RS256, ES256; never `none` or a MAC) by a key of the provider's JWKS,
//!   named by `kid`, with no header that makes the verifier fetch or trust a key from the token itself;
//! - names the configured issuer and this client as audience (`azp` must be this client when there are several audiences);
//! - is neither expired nor issued in the future (bounded clock leeway) and was issued recently enough to belong to this exchange;
//! - repeats the `nonce` of this very authorization request;
//! - when it carries `at_hash`, matches the access token that came with it.
//!
//! The JWKS is fetched from the configured URL through a pinned, vetted address set that the periodic DNS refresh also moves.
//! An unknown `kid` triggers at most one re-fetch per `jwks_min_refresh`, so a rotated provider key is picked up without letting
//! a stream of forged `kid` values turn into a stream of outbound requests.
use crate::integrations::{DnsRefresh, Pinned, pinned_client, read_bounded, refresh_pin, vet_destination};
use base64::Engine as _;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use reqwest::Url;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const MAX_JWKS_BYTES: usize = 64 * 1024;
const MAX_KEYS: usize = 32;
pub const MAX_ID_TOKEN_BYTES: usize = 16 * 1024;
pub const DEFAULT_LEEWAY: Duration = Duration::from_secs(60);
const MAX_LEEWAY: Duration = Duration::from_secs(300);
pub const DEFAULT_MAX_AGE: Duration = Duration::from_secs(600);
const DEFAULT_JWKS_MIN_REFRESH: Duration = Duration::from_secs(30);
const JWKS_TTL: Duration = Duration::from_secs(3600);

/// Signature algorithms an operator can allow. HMAC algorithms are not offered: the client secret is not a signing key a
/// third party's token may be verified with, and accepting one would let any holder of the secret mint identities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IdTokenAlgorithm {
    Rs256,
    Es256,
}

impl IdTokenAlgorithm {
    fn jose(self) -> Algorithm {
        match self {
            Self::Rs256 => Algorithm::RS256,
            Self::Es256 => Algorithm::ES256,
        }
    }
}

/// What the operator configured for one OpenID Provider.
#[derive(Clone, Debug)]
pub struct IdTokenConfig {
    /// The exact `iss` the provider puts in its ID tokens.
    pub issuer: String,
    pub jwks_url: String,
    /// Vetted DNS answers for the JWKS endpoint, pinned like the token endpoint's.
    pub jwks_resolved: Vec<SocketAddr>,
    /// Allowed algorithms; empty means RS256 only.
    pub algorithms: Vec<IdTokenAlgorithm>,
    /// Clock difference tolerated on `exp`, `nbf` and `iat`. At most 300 seconds.
    pub leeway: Duration,
    /// How long before now an ID token may have been issued and still belong to the exchange that just happened.
    pub max_age: Duration,
    /// Minimum time between two JWKS fetches caused by an unknown `kid`.
    pub jwks_min_refresh: Duration,
}

impl IdTokenConfig {
    pub fn valid_policy(issuer: &str, leeway: Duration, max_age: Duration) -> bool {
        !issuer.is_empty() && issuer.len() <= 512 && leeway <= MAX_LEEWAY
            && !max_age.is_zero() && max_age <= Duration::from_secs(3600)
    }

    pub fn new(issuer: &str, jwks_url: &str, jwks_resolved: Vec<SocketAddr>) -> Self {
        Self {
            issuer: issuer.to_owned(),
            jwks_url: jwks_url.to_owned(),
            jwks_resolved,
            algorithms: Vec::new(),
            leeway: DEFAULT_LEEWAY,
            max_age: DEFAULT_MAX_AGE,
            jwks_min_refresh: DEFAULT_JWKS_MIN_REFRESH,
        }
    }
}

/// Why an ID token was refused. Never carries token text or claim values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Malformed,
    Header,
    UnknownKey,
    Signature,
    Issuer,
    Audience,
    Expired,
    NotYetValid,
    Stale,
    Nonce,
    AccessTokenHash,
    Subject,
    /// The JWKS could not be fetched or was unusable while the key was needed.
    KeysUnavailable,
}

struct Cached {
    keys: HashMap<String, (IdTokenAlgorithm, Arc<DecodingKey>)>,
    fetched: Option<Instant>,
    /// The last fetch attempt, successful or not, for the rate limit on `kid`-driven re-fetches.
    attempted: Option<Instant>,
}

pub struct IdTokenVerifier {
    config: IdTokenConfig,
    algorithms: HashSet<IdTokenAlgorithm>,
    pub(crate) url: Url,
    pub(crate) pinned: Mutex<Pinned>,
    cache: tokio::sync::Mutex<Cached>,
    timeout: Duration,
    allow_loopback: bool,
    allow_private_networks: bool,
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    aud: Audience,
    exp: i64,
    iat: Option<i64>,
    nbf: Option<i64>,
    nonce: Option<String>,
    azp: Option<String>,
    at_hash: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

/// The verified result. The subject is the provider's stable identifier of the user; it is not stored by the platform.
#[derive(Debug, PartialEq, Eq)]
pub struct Identity {
    pub subject: String,
}

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_secs() as i64).unwrap_or(0)
}

/// The `nonce` sent for the authorization request identified by `state`. It is derived from the single-use state, so nothing
/// extra is stored; an ID token minted for any other authorization request carries a different value.
pub fn nonce_for_state(state: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"aip-user-oauth-nonce\0");
    hash.update(state.as_bytes());
    b64url(&hash.finalize())
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut difference = (a.len() ^ b.len()) as u8;
    for index in 0..a.len().max(b.len()) {
        difference |= a.get(index).copied().unwrap_or(0) ^ b.get(index).copied().unwrap_or(0);
    }
    difference == 0
}

impl IdTokenVerifier {
    pub(crate) fn new(
        config: IdTokenConfig,
        timeout: Duration,
        allow_loopback: bool,
        allow_private_networks: bool,
    ) -> Result<Self, crate::integrations::Error> {
        if !IdTokenConfig::valid_policy(&config.issuer, config.leeway, config.max_age) {
            return Err(crate::integrations::Error::InvalidConfiguration);
        }
        let url = vet_destination(&config.jwks_url, &config.jwks_resolved, allow_loopback, allow_private_networks)?;
        let client = pinned_client(&url, &config.jwks_resolved, timeout)?;
        let algorithms: HashSet<_> =
            if config.algorithms.is_empty() { [IdTokenAlgorithm::Rs256].into_iter().collect() } else { config.algorithms.iter().copied().collect() };
        let pinned = Mutex::new(Pinned::new(client, config.jwks_resolved.clone()));
        Ok(Self {
            config,
            algorithms,
            url,
            pinned,
            cache: tokio::sync::Mutex::new(Cached { keys: HashMap::new(), fetched: None, attempted: None }),
            timeout,
            allow_loopback,
            allow_private_networks,
        })
    }

    pub(crate) async fn refresh_dns(&self, resolver: &dyn crate::integrations::Resolver) -> DnsRefresh {
        refresh_pin(resolver, &self.url, &self.pinned, self.timeout, self.allow_loopback, self.allow_private_networks).await
    }

    async fn fetch(&self) -> Result<HashMap<String, (IdTokenAlgorithm, Arc<DecodingKey>)>, Refusal> {
        let client = self.pinned.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).client.clone();
        let response = tokio::time::timeout(self.timeout, client.get(self.url.clone()).header(reqwest::header::ACCEPT, "application/json").send())
            .await
            .map_err(|_| Refusal::KeysUnavailable)?
            .map_err(|_| Refusal::KeysUnavailable)?;
        if !response.status().is_success() {
            return Err(Refusal::KeysUnavailable);
        }
        let body = tokio::time::timeout(self.timeout, read_bounded(response, MAX_JWKS_BYTES))
            .await
            .map_err(|_| Refusal::KeysUnavailable)?
            .map_err(|_| Refusal::KeysUnavailable)?;
        parse_jwks(&body, &self.algorithms)
    }

    /// The key for `kid`, fetching the JWKS when it is missing and the rate limit allows.
    async fn key_for(&self, kid: &str, algorithm: IdTokenAlgorithm) -> Result<Arc<DecodingKey>, Refusal> {
        let mut cache = self.cache.lock().await;
        let stale = cache.fetched.is_none_or(|at| at.elapsed() > JWKS_TTL);
        let known = cache.keys.get(kid).filter(|(alg, _)| *alg == algorithm).map(|(_, key)| key.clone());
        if let Some(key) = known.filter(|_| !stale) {
            return Ok(key);
        }
        let may_fetch = cache.attempted.is_none_or(|at| at.elapsed() >= self.config.jwks_min_refresh);
        if may_fetch {
            cache.attempted = Some(Instant::now());
            match self.fetch().await {
                Ok(keys) => {
                    cache.keys = keys;
                    cache.fetched = Some(Instant::now());
                }
                // A failed fetch keeps serving a still-listed key (the provider may be briefly down), never an absent one.
                Err(refusal) if !cache.keys.contains_key(kid) => return Err(refusal),
                Err(_) => {}
            }
        }
        cache
            .keys
            .get(kid)
            .filter(|(alg, _)| *alg == algorithm)
            .map(|(_, key)| key.clone())
            .ok_or_else(|| if cache.fetched.is_none() { Refusal::KeysUnavailable } else { Refusal::UnknownKey })
    }

    /// Validates `token` for the authorization request whose nonce is `expected_nonce`. `access_token` is the one that came
    /// with it in the same token response.
    pub async fn verify(&self, token: &str, client_id: &str, expected_nonce: &str, access_token: &str) -> Result<Identity, Refusal> {
        if token.len() > MAX_ID_TOKEN_BYTES || token.split('.').count() != 3 {
            return Err(Refusal::Malformed);
        }
        let header = decode_header(token).map_err(|_| Refusal::Malformed)?;
        let algorithm = match header.alg {
            Algorithm::RS256 => IdTokenAlgorithm::Rs256,
            Algorithm::ES256 => IdTokenAlgorithm::Es256,
            _ => return Err(Refusal::Header),
        };
        if !self.algorithms.contains(&algorithm)
            || header.jku.is_some()
            || header.jwk.is_some()
            || header.x5u.is_some()
            || header.x5c.is_some()
            || header.crit.is_some()
            || header.zip.is_some()
            || header.typ.as_deref().is_some_and(|typ| !typ.eq_ignore_ascii_case("jwt"))
        {
            return Err(Refusal::Header);
        }
        let kid = header.kid.as_deref().filter(|kid| !kid.is_empty() && kid.len() <= 128).ok_or(Refusal::Header)?;
        let key = self.key_for(kid, algorithm).await?;
        let mut validation = Validation::new(algorithm.jose());
        validation.leeway = 0;
        validation.validate_exp = false;
        validation.validate_nbf = false;
        validation.validate_aud = false;
        validation.set_required_spec_claims::<&str>(&[]);
        let claims = decode::<Claims>(token, &key, &validation).map_err(|_| Refusal::Signature)?.claims;

        // Everything below runs on a token whose signature is already known to be the provider's.
        if claims.iss != self.config.issuer {
            return Err(Refusal::Issuer);
        }
        let audiences: Vec<&str> = match &claims.aud {
            Audience::One(one) => vec![one.as_str()],
            Audience::Many(many) => many.iter().map(String::as_str).collect(),
        };
        if !audiences.contains(&client_id)
            || claims.azp.as_deref().is_some_and(|azp| azp != client_id)
            || (audiences.len() > 1 && claims.azp.is_none())
        {
            return Err(Refusal::Audience);
        }
        let now = unix_now();
        let leeway = self.config.leeway.as_secs() as i64;
        if claims.exp <= now - leeway {
            return Err(Refusal::Expired);
        }
        if claims.nbf.is_some_and(|nbf| nbf > now + leeway) {
            return Err(Refusal::NotYetValid);
        }
        let issued = claims.iat.ok_or(Refusal::Stale)?;
        if issued > now + leeway {
            return Err(Refusal::NotYetValid);
        }
        if now - issued > self.config.max_age.as_secs() as i64 + leeway {
            return Err(Refusal::Stale);
        }
        match claims.nonce.as_deref() {
            Some(nonce) if constant_time_eq(nonce, expected_nonce) => {}
            _ => return Err(Refusal::Nonce),
        }
        if let Some(at_hash) = claims.at_hash.as_deref() {
            let digest = Sha256::digest(access_token.as_bytes());
            if !constant_time_eq(at_hash, &b64url(&digest[..16])) {
                return Err(Refusal::AccessTokenHash);
            }
        }
        if claims.sub.is_empty() || claims.sub.len() > 255 || claims.sub.chars().any(char::is_control) {
            return Err(Refusal::Subject);
        }
        Ok(Identity { subject: claims.sub })
    }
}

type KeyMap = HashMap<String, (IdTokenAlgorithm, Arc<DecodingKey>)>;

/// Public RSA (2048 to 4096 bits) and EC P-256 keys with a `kid`. Private members anywhere in the set are refused, as are
/// duplicate or missing `kid`s; a key type the operator did not allow is skipped, not an error.
pub(crate) fn parse_jwks(bytes: &[u8], allowed: &HashSet<IdTokenAlgorithm>) -> Result<KeyMap, Refusal> {
    let document: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| Refusal::KeysUnavailable)?;
    let items = document.get("keys").and_then(|keys| keys.as_array()).ok_or(Refusal::KeysUnavailable)?;
    if items.is_empty() || items.len() > MAX_KEYS {
        return Err(Refusal::KeysUnavailable);
    }
    let mut out = HashMap::new();
    let mut seen = HashSet::new();
    for item in items {
        let kid = item.get("kid").and_then(|value| value.as_str()).ok_or(Refusal::KeysUnavailable)?;
        if kid.is_empty() || kid.len() > 128 || !seen.insert(kid) {
            return Err(Refusal::KeysUnavailable);
        }
        if ["d", "p", "q", "dp", "dq", "qi", "oth", "k"].iter().any(|name| item.get(*name).is_some()) {
            return Err(Refusal::KeysUnavailable);
        }
        let text = |name: &str| item.get(name).map(|value| value.as_str().ok_or(Refusal::KeysUnavailable)).transpose();
        let (kty, alg, usage) = (text("kty")?.ok_or(Refusal::KeysUnavailable)?, text("alg")?, text("use")?);
        if usage.is_some_and(|usage| usage != "sig") {
            continue;
        }
        match kty {
            "RSA" if allowed.contains(&IdTokenAlgorithm::Rs256) && alg.is_none_or(|alg| alg == "RS256") => {
                let (n, e) = (text("n")?.ok_or(Refusal::KeysUnavailable)?, text("e")?.ok_or(Refusal::KeysUnavailable)?);
                let modulus = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(n).map_err(|_| Refusal::KeysUnavailable)?;
                let bits = modulus.first().map(|first| (modulus.len() - 1) * 8 + (8 - first.leading_zeros() as usize)).unwrap_or(0);
                if modulus.first() == Some(&0) || !(2048..=4096).contains(&bits) {
                    return Err(Refusal::KeysUnavailable);
                }
                let key = DecodingKey::from_rsa_components(n, e).map_err(|_| Refusal::KeysUnavailable)?;
                out.insert(kid.to_owned(), (IdTokenAlgorithm::Rs256, Arc::new(key)));
            }
            "EC" if allowed.contains(&IdTokenAlgorithm::Es256) && alg.is_none_or(|alg| alg == "ES256") => {
                if text("crv")? != Some("P-256") {
                    return Err(Refusal::KeysUnavailable);
                }
                let (x, y) = (text("x")?.ok_or(Refusal::KeysUnavailable)?, text("y")?.ok_or(Refusal::KeysUnavailable)?);
                let key = DecodingKey::from_ec_components(x, y).map_err(|_| Refusal::KeysUnavailable)?;
                out.insert(kid.to_owned(), (IdTokenAlgorithm::Es256, Arc::new(key)));
            }
            _ => {}
        }
    }
    if out.is_empty() {
        return Err(Refusal::KeysUnavailable);
    }
    Ok(out)
}
