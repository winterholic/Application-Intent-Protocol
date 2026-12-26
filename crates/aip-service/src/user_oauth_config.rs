//! Service configuration of the user OAuth authorization-code flow (HTTP-06). Every value that decides where a user's browser
//! goes and where tokens are fetched is operator configuration resolved at startup; the client credentials and the token
//! encryption key come from the secret provider (`secrets::var`) and never appear in output.
use super::{OAuthClientAuth, error, resolve_destination, secrets, valid_env_name};
use aip_crypto::cell::DataKey;
use aip_execution::user_oauth::{ProviderConfig, UserOAuth};
use base64::Engine as _;
use serde::Deserialize;
use serde_json::Value;
use std::{sync::Arc, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserOAuthConfig {
    /// Environment variable holding the 32-byte token encryption key, base64 (standard or URL-safe). Replacing it needs every
    /// user to authorize again: stored tokens are sealed under it and are not re-encrypted.
    pub encryption_key_env: String,
    /// Identifier written in the frame header of every sealed token (`[A-Za-z0-9._-]`, at most 64).
    #[serde(default = "default_key_id")]
    pub key_id: String,
    #[serde(default = "default_key_version")]
    pub key_version: u32,
    pub providers: Vec<UserOAuthProviderConfig>,
}

fn default_key_id() -> String {
    "user-oauth".into()
}
fn default_key_version() -> u32 {
    1
}
fn default_timeout_ms() -> u64 {
    10_000
}
fn default_flow_ttl() -> u64 {
    600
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
    for provider in &config.providers {
        if !valid_env_name(&provider.client_id_env) || !valid_env_name(&provider.client_secret_env) {
            return Some(format!("'{}': client_id_env·client_secret_env는 대문자·숫자·'_'로 된 환경 변수 이름이어야 함", provider.name));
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
    let raw = secrets::var(&config.encryption_key_env)
        .map_err(|_| error("USER_OAUTH_CONFIG", "user_oauth.encryption_key_env가 가리키는 환경 변수가 없음(값은 출력하지 않음)"))?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(raw.trim())
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(raw.trim()))
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| error("USER_OAUTH_CONFIG", "user_oauth 암호화 키는 base64로 인코딩한 32바이트여야 함(값은 출력하지 않음)"))?;
    let key = DataKey::new(&config.key_id, config.key_version, decoded)
        .map_err(|_| error("USER_OAUTH_CONFIG", "user_oauth.key_id는 [A-Za-z0-9._-] 64자 이하이고 key_version은 1 이상이어야 함"))?;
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
        });
    }
    let service = UserOAuth::new(providers, key, schema).map_err(|_| {
        error(
            "USER_OAUTH_CONFIG",
            "user_oauth 설정 검증 실패: 이름은 [A-Za-z0-9_-] 64자 이하이고 중복이 없어야 하며, authorize_url·redirect_uri는 query·fragment 없는 https(loopback은 allow_loopback), \
             token_url·revoke_url은 공개 주소의 https, flow_ttl_seconds는 30~3600, timeout_ms는 1~60000이어야 함",
        )
    })?;
    Ok(Some(Arc::new(service)))
}
