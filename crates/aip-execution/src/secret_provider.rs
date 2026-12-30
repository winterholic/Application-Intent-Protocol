//! SEC-10: a secret provider with the HashiCorp Vault KV version 2 HTTP API (OpenBao speaks the same API).
//!
//! The provider is an operator-declared source for named secrets that would otherwise come from the process environment. It is
//! read at startup only; a value never appears in an error, a log line or a status report, and the provider token is a
//! bootstrap credential the operator hands the process through an environment variable or a file.
//!
//! Failure is closed. An unreachable, unauthorised or malformed provider is one of four stable errors and the caller refuses to
//! start: there is no fallback to a value that happens to be in the environment, because that would let an outage (or a deleted
//! secret) silently run the service on a stale credential.
use serde::Deserialize;
use std::time::Duration;

/// A response larger than this is not a KV secret.
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
/// A secret value must be usable as an environment value: the same 1..=8192 bytes the service enforces for its own secrets.
pub const MAX_SECRET_BYTES: usize = 8192;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VaultConfig {
    /// `https://host:8200`. Plain `http` is accepted only for a loopback address (a local dev server).
    pub addr: String,
    /// KV version 2 mount, default `secret`.
    #[serde(default = "default_mount")]
    pub mount: String,
    /// Enterprise or OpenBao namespace.
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    /// PEM bundle for a private CA.
    #[serde(default)]
    pub ca_file: Option<std::path::PathBuf>,
}

fn default_mount() -> String {
    "secret".to_owned()
}

fn default_timeout_ms() -> u64 {
    3000
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SecretRef {
    /// Path below the mount, e.g. `aip/prod/database`.
    pub path: String,
    /// Field inside the secret.
    pub key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretError {
    /// Network failure, timeout, a sealed or erroring server.
    Unavailable,
    /// The token was rejected or may not read this path.
    Denied,
    /// No such secret, version or field.
    NotFound,
    /// The answer was not a usable KV v2 secret (wrong shape, too large, empty or oversized value).
    Invalid,
}

impl SecretError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Unavailable => "SECRET_PROVIDER_UNAVAILABLE",
            Self::Denied => "SECRET_PROVIDER_DENIED",
            Self::NotFound => "SECRET_NOT_FOUND",
            Self::Invalid => "SECRET_INVALID",
        }
    }
}

pub struct Fetched {
    pub value: String,
    /// The KV version the value came from, for operators comparing a rotation.
    pub version: u64,
}

fn valid_segment(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 256
        && !text.starts_with('/')
        && !text.contains("//")
        && !text.split('/').any(|part| part == "." || part == "..")
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'/' | b'.'))
}

impl VaultConfig {
    pub fn validate(&self) -> Result<(), String> {
        let url = url::Url::parse(&self.addr).map_err(|_| "secrets.provider.addr is not a URL".to_owned())?;
        let loopback = url
            .host_str()
            .map(|host| host.trim_start_matches('[').trim_end_matches(']'))
            .is_some_and(|host| host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback()));
        match url.scheme() {
            "https" => {}
            "http" if loopback => {}
            _ => return Err("secrets.provider.addr must be https (http only for a loopback address)".into()),
        }
        if url.username() != "" || url.password().is_some() || url.query().is_some() || url.fragment().is_some() || url.path() != "/" {
            return Err("secrets.provider.addr must be a bare origin".into());
        }
        if !valid_segment(&self.mount) {
            return Err("secrets.provider.mount is not a valid mount name".into());
        }
        if self.namespace.as_deref().is_some_and(|ns| !valid_segment(ns)) {
            return Err("secrets.provider.namespace is not valid".into());
        }
        if !(100..=30_000).contains(&self.timeout_ms) {
            return Err("secrets.provider.timeout_ms must be 100..=30000".into());
        }
        Ok(())
    }

    fn client(&self) -> Result<reqwest::Client, SecretError> {
        let mut builder =
            reqwest::Client::builder().timeout(Duration::from_millis(self.timeout_ms)).redirect(reqwest::redirect::Policy::none()).no_proxy();
        if let Some(path) = &self.ca_file {
            let pem = std::fs::read(path).map_err(|_| SecretError::Invalid)?;
            let certificate = reqwest::Certificate::from_pem(&pem).map_err(|_| SecretError::Invalid)?;
            builder = builder.add_root_certificate(certificate);
        }
        builder.build().map_err(|_| SecretError::Invalid)
    }

    /// Reads one field of one KV v2 secret (its latest version). Nothing from the response is kept besides the value and version.
    pub async fn fetch(&self, token: &str, secret: &SecretRef) -> Result<Fetched, SecretError> {
        if token.is_empty()
            || token.len() > 4096
            || token.bytes().any(|b| b.is_ascii_control())
            || !valid_segment(&secret.path)
            || secret.key.is_empty()
        {
            return Err(SecretError::Invalid);
        }
        let url = format!("{}/v1/{}/data/{}", self.addr.trim_end_matches('/'), self.mount, secret.path);
        let mut request = self.client()?.get(url).header("X-Vault-Token", token);
        if let Some(namespace) = &self.namespace {
            request = request.header("X-Vault-Namespace", namespace);
        }
        let response = request.send().await.map_err(|_| SecretError::Unavailable)?;
        match response.status().as_u16() {
            200 => {}
            401 | 403 => return Err(SecretError::Denied),
            404 => return Err(SecretError::NotFound),
            _ => return Err(SecretError::Unavailable),
        }
        if response.content_length().is_some_and(|length| length > MAX_RESPONSE_BYTES as u64) {
            return Err(SecretError::Invalid);
        }
        let bytes = response.bytes().await.map_err(|_| SecretError::Unavailable)?;
        if bytes.len() > MAX_RESPONSE_BYTES {
            return Err(SecretError::Invalid);
        }
        let body: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| SecretError::Invalid)?;
        // A deleted or destroyed version answers 404 with data null; a soft-deleted one can still carry metadata only.
        let data = body["data"]["data"].as_object().ok_or(SecretError::NotFound)?;
        let value = data.get(&secret.key).ok_or(SecretError::NotFound)?.as_str().ok_or(SecretError::Invalid)?;
        if value.is_empty() || value.len() > MAX_SECRET_BYTES {
            return Err(SecretError::Invalid);
        }
        Ok(Fetched { value: value.to_owned(), version: body["data"]["metadata"]["version"].as_u64().unwrap_or(0) })
    }

    /// Writes (creates a new version of) a secret. Used by operators' tooling and tests, never by the serving path.
    pub async fn put(&self, token: &str, path: &str, fields: &serde_json::Value) -> Result<u64, SecretError> {
        if !valid_segment(path) {
            return Err(SecretError::Invalid);
        }
        let url = format!("{}/v1/{}/data/{}", self.addr.trim_end_matches('/'), self.mount, path);
        let mut request = self.client()?.post(url).header("X-Vault-Token", token).json(&serde_json::json!({"data": fields}));
        if let Some(namespace) = &self.namespace {
            request = request.header("X-Vault-Namespace", namespace);
        }
        let response = request.send().await.map_err(|_| SecretError::Unavailable)?;
        match response.status().as_u16() {
            200 => {}
            401 | 403 => return Err(SecretError::Denied),
            _ => return Err(SecretError::Unavailable),
        }
        let body: serde_json::Value = response.json().await.map_err(|_| SecretError::Invalid)?;
        body["data"]["version"].as_u64().ok_or(SecretError::Invalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(addr: &str) -> VaultConfig {
        VaultConfig { addr: addr.into(), mount: "secret".into(), namespace: None, timeout_ms: 1000, ca_file: None }
    }

    #[test]
    fn the_provider_address_must_be_a_bare_https_origin_or_a_loopback_http_one() {
        for good in ["https://vault.internal:8200", "https://vault.internal", "http://127.0.0.1:8200", "http://localhost:8200", "http://[::1]:8200"] {
            assert!(config(good).validate().is_ok(), "{good}");
        }
        for bad in [
            "http://vault.internal:8200",
            "http://10.0.0.5:8200",
            "ftp://127.0.0.1",
            "https://user:pass@vault.internal",
            "https://vault.internal/v1",
            "https://vault.internal?x=1",
            "vault.internal",
            "",
        ] {
            assert!(config(bad).validate().is_err(), "{bad}");
        }
        let mut bad = config("https://vault.internal");
        bad.mount = "../sys".into();
        assert!(bad.validate().is_err());
        bad.mount = "secret".into();
        bad.timeout_ms = 5;
        assert!(bad.validate().is_err());
    }

    #[test]
    fn paths_cannot_leave_the_mount() {
        for bad in ["", "/abs", "a//b", "a/../b", "a/./b", "a b", "a?x", "a#b", "é"] {
            assert!(!valid_segment(bad), "{bad}");
        }
        assert!(valid_segment("aip/prod/db-url_1.v2"));
    }
}
