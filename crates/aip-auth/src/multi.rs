//! Several identity providers in one service (AUTH-05, decision D-1): `auth.issuers`.
//!
//! `auth` keeps its single `issuer`/`audience`/`jwks` exactly as before; it is the issuer named `default`. Each `auth.issuers` entry adds
//! one more provider with its own name, issuer string, audience(s), key source and optional clock skew. A token is verified against the
//! issuer its (still unverified) `iss` names, with that issuer's key set, so a `kid` is only ever looked up in the key set of the issuer
//! that claims it. The chosen issuer then enforces `iss`, audience, signature and lifetime on its own, so the peek at `iss` grants nothing.
//!
//! A principal is the pair `(issuer, subject)` (`aip_principals`, job grants, API keys all carry the issuer). Two issuers may therefore
//! send the same `sub` and get two unrelated principals, and linking them to one actor is an explicit operator act
//! (`aip service principal bind --issuer`), never something the verifier infers.
use super::{ConfigFailure, JwksSource, invalid, validate_issuer_parts};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use std::collections::HashSet;

/// The name of the issuer configured by `auth.issuer` itself.
pub const DEFAULT_NAME: &str = "default";
/// Credential kinds of the built-in account provider. An issuer may not take one of these names, so a route policy that lists a name
/// always means one thing.
pub use spike_v6_transport::route_policy::ACCOUNT_KINDS;
/// Upper bound on `auth.issuers`: every entry owns a key cache and possibly a remote key fetch.
pub const MAX_ISSUERS: usize = 16;
/// Upper bound on one issuer's `clock_skew_secs`.
pub const MAX_SKEW_SECS: u32 = 300;
/// Upper bound on the audiences of one issuer.
pub const MAX_AUDIENCES: usize = 8;

/// `"aud": "x"` or `"aud": ["x", "y"]`. A token is accepted when its `aud` contains any of the configured values.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Audience {
    One(String),
    Many(Vec<String>),
}

impl Audience {
    pub fn values(&self) -> Vec<&str> {
        match self {
            Self::One(one) => vec![one.as_str()],
            Self::Many(many) => many.iter().map(String::as_str).collect(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssuerConfig {
    /// `[a-z0-9_-]{1,32}`, unique, not `default` and not one of [`ACCOUNT_KINDS`]. Route policies and `principal bind --issuer` use it.
    pub name: String,
    pub issuer: String,
    pub audience: Audience,
    pub jwks: JwksSource,
    /// How far ahead of this server's clock the issuer's `iat` and `nbf` may be. Never extends `exp` or the 900-second lifetime.
    #[serde(default)]
    pub clock_skew_secs: u32,
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 32 && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// The shape of `auth.issuers` (no file, network or database access). Names the setting, never its value.
pub(crate) fn validate_entries(config: &super::Config) -> Result<(), ConfigFailure> {
    if config.issuers.len() > MAX_ISSUERS {
        return Err(invalid("auth.issuers는 16개 이하여야 함"));
    }
    let mut names: HashSet<&str> = HashSet::new();
    let mut issuers: HashSet<&str> = HashSet::from([config.issuer.as_str()]);
    let mut sources: HashSet<String> = HashSet::from([source_key(&config.jwks)]);
    for entry in &config.issuers {
        if !valid_name(&entry.name) || entry.name == DEFAULT_NAME || ACCOUNT_KINDS.contains(&entry.name.as_str()) {
            return Err(invalid(
                "auth.issuers[].name은 a-z, 0-9, _, -로 1~32자여야 하고 default와 내장 계정 자격 이름(accounts_session, accounts_cookie, api_key)은 쓸 수 없음",
            ));
        }
        if !names.insert(entry.name.as_str()) {
            return Err(invalid("auth.issuers[].name이 겹침"));
        }
        let audiences = entry.audience.values();
        if audiences.len() > MAX_AUDIENCES || audiences.iter().enumerate().any(|(index, audience)| audiences[..index].contains(audience)) {
            return Err(invalid("auth.issuers[].audience는 서로 다른 값 8개 이하여야 함"));
        }
        validate_issuer_parts(&entry.issuer, &audiences, &entry.jwks)?;
        // Two issuers reading one key set would accept each other's tokens under either name: the point of separate issuers is separate keys.
        if !sources.insert(source_key(&entry.jwks)) {
            return Err(invalid("auth.jwks와 auth.issuers[].jwks는 서로 다른 키 집합이어야 함: 같은 파일·URL을 두 발급자가 쓸 수 없음"));
        }
        if !issuers.insert(entry.issuer.as_str()) {
            return Err(invalid("issuer가 겹침: auth.issuer와 auth.issuers[].issuer는 서로 달라야 함"));
        }
        if entry.clock_skew_secs > MAX_SKEW_SECS {
            return Err(invalid("auth.issuers[].clock_skew_secs는 300 이하여야 함"));
        }
    }
    Ok(())
}

/// Identity of a key set source: a file by its resolved path (symlinks and `..` do not make a second source), a URL as written.
fn source_key(source: &super::JwksSource) -> String {
    match source {
        super::JwksSource::File { path } => format!("file:{}", std::fs::canonicalize(path).unwrap_or_else(|_| path.clone()).display()),
        super::JwksSource::Https { url } => format!("https:{url}"),
    }
}

/// The `iss` claim of a compact JWT before any signature check; `None` when the payload is not a JSON object with a string `iss`.
/// Only ever used to choose among the configured issuers.
pub(crate) fn unverified_issuer(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    value.get("iss")?.as_str().map(str::to_owned)
}
