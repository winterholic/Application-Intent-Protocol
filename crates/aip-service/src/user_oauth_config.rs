//! Service configuration of the user OAuth authorization-code flow (HTTP-06). Every value that decides where a user's browser
//! goes and where tokens are fetched is operator configuration resolved at startup; the client credentials and the token
//! encryption key come from the secret provider (`secrets::var`) and never appear in output.
use super::{OAuthClientAuth, error, resolve_destination, secrets, valid_env_name};
use aip_crypto::cell::DataKey;
use aip_execution::user_oauth::{
    DEFAULT_DNS_REFRESH, DEFAULT_FLOW_TTL, DEFAULT_PROVIDER_TIMEOUT, ProviderConfig, ProviderPolicy, UserOAuth,
    id_token::{DEFAULT_LEEWAY, DEFAULT_MAX_AGE, IdTokenAlgorithm, IdTokenConfig},
};
use base64::Engine as _;
use serde::Deserialize;
use serde_json::Value;
use std::{sync::Arc, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserOAuthConfig {
    /// Environment variable holding the 32-byte token encryption key, base64 (standard or URL-safe). It seals every new token.
    /// To rotate it, give the new key here, move the old one to `previous_keys` and run `aip service oauth rekey`: stored tokens
    /// stay usable meanwhile and are re-encrypted without any user authorizing again.
    pub encryption_key_env: String,
    /// Identifier written in the frame header of every sealed token (`[A-Za-z0-9._-]`, at most 64).
    #[serde(default = "default_key_id")]
    pub key_id: String,
    #[serde(default = "default_key_version")]
    pub key_version: u32,
    /// Retired keys that may still open stored tokens (at most 8). They never seal. Remove an entry once
    /// `aip service oauth rekey` reports no row left under it.
    #[serde(default)]
    pub previous_keys: Vec<PreviousKeyConfig>,
    pub providers: Vec<UserOAuthProviderConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviousKeyConfig {
    pub encryption_key_env: String,
    pub key_id: String,
    pub key_version: u32,
}

/// OpenID Connect settings of a provider. Presence turns on the `nonce` and requires a valid ID token for every link.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdTokenSection {
    /// The exact `iss` of the provider's ID tokens (Keycloak: `https://host/realms/<realm>`).
    pub issuer: String,
    pub jwks_url: String,
    /// Allowed signature algorithms, `RS256` and `ES256`. Default `["RS256"]`.
    #[serde(default)]
    pub algorithms: Vec<String>,
    #[serde(default = "default_leeway")]
    pub leeway_seconds: u64,
    #[serde(default = "default_max_age")]
    pub max_age_seconds: u64,
}

fn default_leeway() -> u64 {
    DEFAULT_LEEWAY.as_secs()
}
fn default_max_age() -> u64 {
    DEFAULT_MAX_AGE.as_secs()
}
fn default_dns_refresh() -> u64 {
    DEFAULT_DNS_REFRESH.as_secs()
}
fn default_key_id() -> String {
    "user-oauth".into()
}
fn default_key_version() -> u32 {
    1
}
fn default_timeout_ms() -> u64 {
    DEFAULT_PROVIDER_TIMEOUT.as_millis() as u64
}
fn default_flow_ttl() -> u64 {
    DEFAULT_FLOW_TTL.as_secs()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserOAuthProviderConfig {
    pub name: String,
    /// The provider page the user's browser opens. Shown to the user, never fetched by the server.
    pub authorize_url: String,
    pub token_url: String,
    /// RFC 7009 revocation endpoint; when absent, unlinking only deletes the local tokens.
    #[serde(default)]
    pub revoke_url: Option<String>,
    pub client_id_env: String,
    pub client_secret_env: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    /// The exact redirect URI registered at the provider.
    pub redirect_uri: String,
    #[serde(default)]
    pub auth_method: OAuthClientAuth,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_flow_ttl")]
    pub flow_ttl_seconds: u64,
    #[serde(default)]
    pub allow_loopback: bool,
    #[serde(default)]
    pub allow_private_networks: bool,
    /// OpenID Connect ID token and nonce validation. The scopes must then include `openid`.
    #[serde(default)]
    pub id_token: Option<IdTokenSection>,
    /// Seconds between background re-resolutions of the token, revocation and JWKS hosts (0 turns it off, at most 86400).
    #[serde(default = "default_dns_refresh")]
    pub dns_refresh_seconds: u64,
}

fn fail(provider: &str, step: &str) -> Value {
    error("USER_OAUTH_CONFIG", &format!("user_oauth '{provider}' 검증 실패: {step}"))
}

pub(crate) fn shape_problem(config: &UserOAuthConfig) -> Option<String> {
    if !valid_env_name(&config.encryption_key_env) {
        return Some("encryption_key_env는 대문자·숫자·'_'로 된 환경 변수 이름이어야 함".into());
    }
    if config.providers.is_empty() || config.providers.len() > 32 {
        return Some("providers는 1~32개여야 함".into());
    }
    if config.previous_keys.len() > 8 || config.previous_keys.iter().any(|key| !valid_env_name(&key.encryption_key_env)) {
        return Some("previous_keys는 8개 이하이고 대문자·숫자·'_'로 된 환경 변수 이름이어야 함".into());
    }
    let mut key_names = std::collections::HashSet::new();
    for (id, version) in std::iter::once((config.key_id.as_str(), config.key_version))
        .chain(config.previous_keys.iter().map(|key| (key.key_id.as_str(), key.key_version)))
    {
        if !DataKey::valid_identity(id, version) || !key_names.insert((id, version)) {
            return Some("key_id·key_version이 올바르지 않거나 중복됨".into());
        }
    }
    let mut names = std::collections::HashSet::new();
    for (index, provider) in config.providers.iter().enumerate() {
        let problem = |field: &str| format!("providers[{index}].{field} 설정이 올바르지 않음");
        if !valid_env_name(&provider.client_id_env) || !valid_env_name(&provider.client_secret_env) {
            return Some(problem("client_id_env·client_secret_env"));
        }
        if !names.insert(provider.name.as_str()) {
            return Some(problem("name (duplicate)"));
        }
        let policy = ProviderPolicy {
            name: &provider.name,
            authorize_url: &provider.authorize_url,
            redirect_uri: &provider.redirect_uri,
            scopes: &provider.scopes,
            allow_loopback: provider.allow_loopback,
            timeout: Duration::from_millis(provider.timeout_ms),
            flow_ttl: Duration::from_secs(provider.flow_ttl_seconds),
            dns_refresh: Duration::from_secs(provider.dns_refresh_seconds),
            requires_id_token: provider.id_token.is_some(),
        };
        if let Err(field) = policy.validate() {
            return Some(problem(field.strip_prefix("provider.").unwrap_or(field)));
        }
        if let Some(oidc) = &provider.id_token {
            if !IdTokenConfig::valid_policy(&oidc.issuer, Duration::from_secs(oidc.leeway_seconds), Duration::from_secs(oidc.max_age_seconds)) {
                return Some(problem("id_token.issuer·leeway_seconds·max_age_seconds"));
            }
            if !oidc.algorithms.iter().all(|alg| matches!(alg.as_str(), "RS256" | "ES256")) {
                return Some(problem("id_token.algorithms (RS256, ES256)"));
            }
        }
    }
    None
}

/// Builds the service, or `None` when no `user_oauth` section is configured. The storage is installed later by the adapter.
pub(crate) async fn build(config: Option<&UserOAuthConfig>, schema: &str) -> Result<Option<Arc<UserOAuth>>, Value> {
    let Some(config) = config else { return Ok(None) };
    if let Some(problem) = shape_problem(config) {
        return Err(error("USER_OAUTH_CONFIG", &format!("user_oauth 설정 형식 오류: {problem}")));
    }
    let key = data_key(&config.encryption_key_env, &config.key_id, config.key_version)?;
    let previous =
        config.previous_keys.iter().map(|old| data_key(&old.encryption_key_env, &old.key_id, old.key_version)).collect::<Result<Vec<_>, _>>()?;
    let mut providers = Vec::with_capacity(config.providers.len());
    for item in &config.providers {
        let secret = |env: &str, field: &str| {
            secrets::var(env)
                .ok()
                .filter(|value| !value.is_empty() && value.len() <= 8192)
                .ok_or_else(|| fail(&item.name, &format!("{field}가 가리키는 환경 변수가 없거나 1~8192바이트가 아님(값은 출력하지 않음)")))
        };
        let token_resolved =
            resolve_destination(&item.name, "token_url", &item.token_url).await.map_err(|_| fail(&item.name, "token_url을 해석할 수 없음"))?;
        let (revoke_url, revoke_resolved) = match &item.revoke_url {
            Some(url) => (
                Some(url.clone()),
                resolve_destination(&item.name, "revoke_url", url).await.map_err(|_| fail(&item.name, "revoke_url을 해석할 수 없음"))?,
            ),
            None => (None, Vec::new()),
        };
        let id_token = match &item.id_token {
            Some(oidc) => {
                let jwks_resolved = resolve_destination(&item.name, "id_token.jwks_url", &oidc.jwks_url)
                    .await
                    .map_err(|_| fail(&item.name, "id_token.jwks_url을 해석할 수 없음"))?;
                let mut settings = IdTokenConfig::new(&oidc.issuer, &oidc.jwks_url, jwks_resolved);
                settings.algorithms =
                    oidc.algorithms.iter().map(|alg| if alg == "ES256" { IdTokenAlgorithm::Es256 } else { IdTokenAlgorithm::Rs256 }).collect();
                settings.leeway = Duration::from_secs(oidc.leeway_seconds);
                settings.max_age = Duration::from_secs(oidc.max_age_seconds);
                Some(settings)
            }
            None => None,
        };
        providers.push(ProviderConfig {
            name: item.name.clone(),
            authorize_url: item.authorize_url.clone(),
            token_url: item.token_url.clone(),
            token_resolved,
            revoke_url,
            revoke_resolved,
            client_id: secret(&item.client_id_env, "client_id_env")?,
            client_secret: secret(&item.client_secret_env, "client_secret_env")?,
            scopes: item.scopes.clone(),
            redirect_uri: item.redirect_uri.clone(),
            basic_auth: item.auth_method == OAuthClientAuth::ClientSecretBasic,
            allow_loopback: item.allow_loopback,
            allow_private_networks: item.allow_private_networks,
            timeout: Duration::from_millis(item.timeout_ms),
            flow_ttl: Duration::from_secs(item.flow_ttl_seconds),
            id_token,
            dns_refresh: Duration::from_secs(item.dns_refresh_seconds),
        });
    }
    let service = UserOAuth::new(providers, key, schema).and_then(|service| service.with_previous_keys(previous)).map_err(|_| {
        error(
            "USER_OAUTH_CONFIG",
            "user_oauth 설정 검증 실패: 이름은 [A-Za-z0-9_-] 64자 이하이고 중복이 없어야 하며, authorize_url·redirect_uri는 query·fragment 없는 https(loopback은 allow_loopback), \
             token_url·revoke_url은 공개 주소의 https, flow_ttl_seconds는 30~3600, timeout_ms는 1~60000이어야 함",
        )
    })?;
    let service = Arc::new(service);
    // The token, revocation and JWKS hosts are re-resolved in the background (HTTP-11); an answer is vetted like startup.
    service.start_dns_refresh(Arc::new(aip_execution::integrations::SystemResolver));
    Ok(Some(service))
}

fn data_key(env: &str, key_id: &str, version: u32) -> Result<DataKey, Value> {
    let raw = secrets::var(env)
        .map_err(|_| error("USER_OAUTH_CONFIG", "user_oauth의 암호화 키 환경 변수(encryption_key_env)가 없음(값은 출력하지 않음)"))?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(raw.trim())
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(raw.trim()))
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| error("USER_OAUTH_CONFIG", "user_oauth 암호화 키는 base64로 인코딩한 32바이트여야 함(값은 출력하지 않음)"))?;
    DataKey::new(key_id, version, decoded)
        .map_err(|_| error("USER_OAUTH_CONFIG", "user_oauth key_id는 [A-Za-z0-9._-] 64자 이하이고 key_version은 1 이상이어야 함"))
}

#[cfg(test)]
mod policy_tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> UserOAuthConfig {
        serde_json::from_value(json!({
            "encryption_key_env":"OAUTH_DATA_KEY",
            "providers":[{
                "name":"fixture", "authorize_url":"https://idp.example.test/authorize",
                "token_url":"https://idp.example.test/token",
                "client_id_env":"OAUTH_CLIENT_ID", "client_secret_env":"OAUTH_CLIENT_SECRET",
                "redirect_uri":"https://app.example.test/callback?source=fixture",
                "scopes":["openid"],
                "id_token":{"issuer":"https://idp.example.test","jwks_url":"https://idp.example.test/jwks"}
            }]
        }))
        .unwrap()
    }

    #[test]
    fn defaults_and_partial_overrides_follow_runtime_policy() {
        let mut c = fixture();
        assert!(shape_problem(&c).is_none());
        let p = &mut c.providers[0];
        assert_eq!(p.flow_ttl_seconds, DEFAULT_FLOW_TTL.as_secs());
        assert_eq!(p.dns_refresh_seconds, DEFAULT_DNS_REFRESH.as_secs());
        assert_eq!(p.timeout_ms, DEFAULT_PROVIDER_TIMEOUT.as_millis() as u64);
        let oidc = p.id_token.as_ref().unwrap();
        assert_eq!(oidc.leeway_seconds, DEFAULT_LEEWAY.as_secs());
        assert_eq!(oidc.max_age_seconds, DEFAULT_MAX_AGE.as_secs());
        p.dns_refresh_seconds = 0;
        p.flow_ttl_seconds = 30;
        assert!(shape_problem(&c).is_none());
    }

    #[test]
    fn preflight_refuses_invalid_provider_policy_before_io() {
        let edits: [fn(&mut UserOAuthProviderConfig); 8] = [
            |p| p.name.clear(),
            |p| p.timeout_ms = 0,
            |p| p.flow_ttl_seconds = 3601,
            |p| p.dns_refresh_seconds = 86401,
            |p| p.scopes.clear(),
            |p| p.authorize_url = "not a URL".into(),
            |p| p.id_token.as_mut().unwrap().max_age_seconds = 0,
            |p| p.id_token.as_mut().unwrap().issuer.clear(),
        ];
        for edit in edits {
            let mut c = fixture();
            edit(&mut c.providers[0]);
            assert!(shape_problem(&c).is_some());
        }
    }

    #[test]
    fn provider_and_key_identity_metadata_are_checked_without_secrets() {
        let mut c = fixture();
        c.previous_keys.push(PreviousKeyConfig { encryption_key_env: "OLD_KEY".into(), key_id: c.key_id.clone(), key_version: c.key_version });
        assert!(shape_problem(&c).is_some());
        c.previous_keys[0].key_version = 2;
        assert!(shape_problem(&c).is_none());
        c.previous_keys[0].key_version = 0;
        assert!(shape_problem(&c).is_some());
        let mut c = fixture();
        c.providers.push(fixture().providers.remove(0));
        assert!(shape_problem(&c).unwrap().contains("duplicate"));
    }
}
