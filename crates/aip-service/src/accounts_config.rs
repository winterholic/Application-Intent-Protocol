//! Settings of the built-in account provider (`accounts` in the service configuration, PostgreSQL only). The provider itself is
//! `pg_accounts`; the settings are plain data, parse on every build, and every field except the three that cannot have a default
//! (`actor`, `signing_key_file`, `kid`) is omitted-means-default, present-means-override. Unknown keys are refused at every level.
//!
//! This section never reads or reinterprets `credentials` (the MySQL compatibility settings) or the external JWT profile `auth`.
use aip_migrate::session_policy::{DEFAULT_ABSOLUTE_DAYS, DEFAULT_IDLE_DAYS, SECONDS_PER_DAY, SessionPolicy};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;

/// Refresh lifetimes are bounded so a typo cannot create a session that outlives any reasonable review of its account.
pub const MAX_ABSOLUTE_SECS: u32 = 365 * SECONDS_PER_DAY;
pub const MIN_IDLE_SECS: u32 = 60;
pub const MAX_API_KEY_DAYS: u32 = 3650;

/// A key whose absence means something different from any value: present-but-`null` is refused like a value of the wrong type, as it is for
/// a key with a plain default, so turning an optional key into `Option` does not make `null` a second way to omit it.
fn given<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountsConfig {
    /// The deployment's actor resource (`actor Member` in the definition), or `principal` for a deployment with managed principals.
    pub actor: String,
    /// RSA private key (PKCS#1 or PKCS#8 PEM) and its key id. The matching public key must be in `auth.jwks`; tokens carry the
    /// `auth.issuer` and `auth.audience` of the service, exactly as an external identity provider's tokens do. Required in the default
    /// `token` session mode; refused in `cookie` mode, which issues no token and so has nothing to sign.
    #[serde(default, deserialize_with = "given")]
    pub signing_key_file: Option<PathBuf>,
    #[serde(default, deserialize_with = "given")]
    pub kid: Option<String>,
    /// The issuer name of built-in tokens, sessions and API keys, and with it the namespace of account principals. Omitted: `auth.issuer`,
    /// which is then shared with an external identity provider (the guard against an IdP token naming an account id stays on).
    /// Set (recommended next to an external IdP): a name of its own, so an external token can never reach an account principal. In
    /// `token` mode it must be the `issuer` of one `auth.issuers` entry whose key set holds the public half of `signing_key_file`; in
    /// `cookie` mode it is only a namespace and must differ from every external issuer. See `idp_config`.
    #[serde(default, deserialize_with = "given")]
    pub issuer: Option<String>,
    /// `closed` (default): `/auth/signup` and `/auth/check-email` refuse, and accounts are created by `aip service accounts create`.
    /// `open`: anyone who can reach the service may register. Public registration is a product decision, not a default.
    #[serde(default)]
    pub signup: Signup,
    /// Columns of the actor resource the provider fills when it creates an account. A resource actor needs at least `email`
    /// or nothing at all; every other non-optional field of the actor resource must be listed here, because the provider
    /// writes no value the definition did not name.
    #[serde(default)]
    pub actor_fields: ActorFields,
    /// The role of every new account (an enum member or text). It is not a request field. Required exactly when `actor_fields.role` is set.
    #[serde(default)]
    pub default_role: Option<String>,
    #[serde(default)]
    pub password: PasswordConfig,
    #[serde(default)]
    pub name: NameConfig,
    #[serde(default)]
    pub session: SessionConfig,
    /// Mailbox proof (email confirmation and password reset). Absent: those routes answer 404.
    #[serde(default)]
    pub mail: Option<MailConfig>,
    #[serde(default)]
    pub api_keys: ApiKeysConfig,
    #[serde(default)]
    pub login_lockout: LockoutConfig,
    /// Limits of the `/auth/*` routes enforced by this provider (the credential routes are not behind the service's own rate limit).
    #[serde(default)]
    pub rate_limit: RateLimitConfig,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RateLimitConfig {
    /// Requests per minute the credential routes (login, signup, mailbox, password) accept in total. The routes that only read or end a
    /// session (check-email, reissue, logout) have five times this budget of their own.
    #[serde(default = "default_global_per_minute")]
    pub global_per_minute: u32,
    /// Requests per minute for one address (login, signup and recovery). Not a substitute for a per-client limit in front of the service.
    #[serde(default = "default_email_per_minute")]
    pub per_email_per_minute: u32,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self { global_per_minute: default_global_per_minute(), per_email_per_minute: default_email_per_minute() }
    }
}

#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Signup {
    Open,
    #[default]
    Closed,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ActorFields {
    /// Text or Email field that holds the address.
    #[serde(default)]
    pub email: Option<String>,
    /// Text field that holds the display name the signup body's `name` carries. Absent: `name` is not accepted.
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    /// Bool field set true when the mailbox code is confirmed.
    #[serde(default)]
    pub email_verified: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordConfig {
    #[serde(default = "default_password_min")]
    pub min_chars: usize,
    #[serde(default = "default_password_max")]
    pub max_chars: usize,
}

impl Default for PasswordConfig {
    fn default() -> Self {
        Self { min_chars: default_password_min(), max_chars: default_password_max() }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameConfig {
    #[serde(default = "default_name_min")]
    pub min_chars: usize,
    #[serde(default = "default_name_max")]
    pub max_chars: usize,
}

impl Default for NameConfig {
    fn default() -> Self {
        Self { min_chars: default_name_min(), max_chars: default_name_max() }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionConfig {
    /// `token` (default): a short AIP-signed access token plus a rotating HttpOnly refresh cookie. `cookie`: one opaque HttpOnly server
    /// session cookie that authenticates service requests directly; explicit opt-in, see `session_cookie` in the transport.
    #[serde(default)]
    pub mode: SessionMode,
    /// Access token lifetime (`token` mode only; refused in `cookie` mode). Default and at most 900 (the external JWT profile's
    /// ceiling), which this section cannot raise.
    #[serde(default, deserialize_with = "given")]
    pub access_ttl_secs: Option<u32>,
    /// A refresh token that is not used within this time ends the session (each use issues the next token for this time). In `cookie`
    /// mode the same window is the idle lifetime of the session: every use slides it forward.
    #[serde(default = "default_idle_secs")]
    pub refresh_idle_secs: u32,
    /// The session ends this long after login however often it is refreshed.
    #[serde(default = "default_absolute_secs")]
    pub refresh_absolute_secs: u32,
    #[serde(default)]
    pub cookie: CookieConfig,
}

impl SessionConfig {
    pub fn access_ttl(&self) -> u32 {
        self.access_ttl_secs.unwrap_or_else(default_access_ttl)
    }
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            mode: SessionMode::Token,
            access_ttl_secs: None,
            refresh_idle_secs: default_idle_secs(),
            refresh_absolute_secs: default_absolute_secs(),
            cookie: CookieConfig::default(),
        }
    }
}

#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SessionMode {
    #[default]
    Token,
    Cookie,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CookieConfig {
    /// Default `refresh_token` in `token` mode. In `cookie` mode `__Host-aip_session`, whose prefix makes a browser accept the cookie only
    /// with `Secure`, `Path=/` and no `Domain` (so a sibling subdomain cannot plant or replace it); `aip_session` when `secure` is off.
    #[serde(default, deserialize_with = "given")]
    pub name: Option<String>,
    /// Default `/auth` (the refresh cookie is only sent to the credential routes) in `token` mode. A `cookie`-mode session cookie is
    /// sent with every service request, so its path is `/` and nothing else is accepted.
    #[serde(default, deserialize_with = "given")]
    pub path: Option<String>,
    /// `false` needs `insecure_loopback_test: true` as well, so a plain-HTTP cookie is always a visible, deliberate test setting.
    #[serde(default = "default_true")]
    pub secure: bool,
    #[serde(default)]
    pub insecure_loopback_test: bool,
    /// `Lax` (default) sends the cookie on same-site requests. A front end on another site needs `None`, which requires `secure`.
    #[serde(default = "default_same_site")]
    pub same_site: String,
}

impl Default for CookieConfig {
    fn default() -> Self {
        Self { name: None, path: None, secure: true, insecure_loopback_test: false, same_site: default_same_site() }
    }
}

impl CookieConfig {
    pub fn name(&self, mode: SessionMode) -> &str {
        self.name.as_deref().unwrap_or(match mode {
            SessionMode::Token => "refresh_token",
            SessionMode::Cookie if self.secure => "__Host-aip_session",
            SessionMode::Cookie => "aip_session",
        })
    }

    pub fn path(&self, mode: SessionMode) -> &str {
        self.path.as_deref().unwrap_or(match mode {
            SessionMode::Token => "/auth",
            SessionMode::Cookie => "/",
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailConfig {
    /// A `workers.integrations` endpoint (POST, JSON) the service calls to send the code. It receives `{to, template, code, expires_in_secs}`.
    pub integration: String,
    #[serde(default = "default_code_ttl")]
    pub code_ttl_secs: u32,
    #[serde(default = "default_reset_ttl")]
    pub reset_ttl_secs: u32,
    /// Wrong answers a code or token accepts before it locks.
    #[serde(default = "default_attempts")]
    pub max_attempts: u32,
    /// A new code is refused until this long after the previous one, so the route cannot be used to flood a mailbox.
    #[serde(default = "default_resend")]
    pub resend_interval_secs: u32,
    /// Wrong recovery answers an account accepts per `recovery_window_secs` in total. A fresh code does not reset this count.
    #[serde(default = "default_recovery_failures")]
    pub recovery_max_failures: u32,
    #[serde(default = "default_recovery_window")]
    pub recovery_window_secs: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiKeysConfig {
    /// Off: a bearer value that looks like an API key is refused like any other malformed token.
    #[serde(default)]
    pub enabled: bool,
    /// Every key expires; this is the longest lifetime `aip service api-key issue` accepts and the default when none is given.
    #[serde(default = "default_key_days")]
    pub max_lifetime_days: u32,
}

impl Default for ApiKeysConfig {
    fn default() -> Self {
        Self { enabled: false, max_lifetime_days: default_key_days() }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockoutConfig {
    /// Consecutive wrong passwords that lock an account. Answers during the lock are the same `invalid_credentials` as any wrong
    /// password, so the lock is no oracle for which emails have accounts.
    #[serde(default = "default_lock_failures")]
    pub max_failures: u32,
    #[serde(default = "default_lock_secs")]
    pub lock_secs: u32,
}

impl Default for LockoutConfig {
    fn default() -> Self {
        Self { max_failures: default_lock_failures(), lock_secs: default_lock_secs() }
    }
}

fn default_true() -> bool {
    true
}
fn default_access_ttl() -> u32 {
    aip_auth::issuer::MAX_ACCESS_TTL_SECS
}
fn default_idle_secs() -> u32 {
    DEFAULT_IDLE_DAYS * SECONDS_PER_DAY
}
fn default_absolute_secs() -> u32 {
    DEFAULT_ABSOLUTE_DAYS * SECONDS_PER_DAY
}
fn default_same_site() -> String {
    "Lax".into()
}
fn default_password_min() -> usize {
    8
}
fn default_password_max() -> usize {
    128
}
fn default_name_min() -> usize {
    2
}
fn default_name_max() -> usize {
    50
}
fn default_code_ttl() -> u32 {
    300
}
fn default_reset_ttl() -> u32 {
    600
}
fn default_attempts() -> u32 {
    5
}
fn default_resend() -> u32 {
    60
}
fn default_recovery_failures() -> u32 {
    10
}
fn default_recovery_window() -> u32 {
    3600
}
fn default_global_per_minute() -> u32 {
    600
}
fn default_email_per_minute() -> u32 {
    10
}
fn default_key_days() -> u32 {
    365
}
fn default_lock_failures() -> u32 {
    10
}
fn default_lock_secs() -> u32 {
    300
}

/// The values the runtime uses after validation.
pub struct Checked {
    pub policy: SessionPolicy,
}

impl AccountsConfig {
    /// Every rule a configuration must satisfy on its own: pure, no file, key, database or network. The reasons are fixed labels and
    /// never echo a configured value.
    pub fn check(&self) -> Result<Checked, &'static str> {
        let session = &self.session;
        if self.actor.is_empty() {
            return Err("accounts.actor는 비어 있을 수 없음");
        }
        match session.mode {
            SessionMode::Token => {
                if self.kid.as_deref().is_none_or(str::is_empty) || self.signing_key_file.as_ref().is_none_or(|file| file.as_os_str().is_empty()) {
                    return Err("accounts.signing_key_file과 kid는 token 세션 모드에서 필수이며 비어 있을 수 없음");
                }
            }
            SessionMode::Cookie => {
                if self.kid.is_some() || self.signing_key_file.is_some() || session.access_ttl_secs.is_some() {
                    return Err(
                        "accounts.session.mode=cookie는 access token을 발급하지 않으므로 signing_key_file, kid, session.access_ttl_secs가 없어야 함",
                    );
                }
                if session.cookie.path.as_deref().is_some_and(|path| path != "/") {
                    return Err("accounts.session.mode=cookie의 cookie.path는 /여야 함: 세션 cookie는 모든 서비스 경로로 전송됨");
                }
            }
        }
        if !(1..=aip_auth::issuer::MAX_ACCESS_TTL_SECS).contains(&session.access_ttl()) {
            return Err("accounts.session.access_ttl_secs는 1 이상 900 이하여야 함(외부 JWT 프로필 상한을 넘길 수 없음)");
        }
        if session.refresh_idle_secs < MIN_IDLE_SECS || session.refresh_absolute_secs > MAX_ABSOLUTE_SECS {
            return Err("accounts.session의 refresh 수명이 허용 범위(idle 60초 이상, absolute 365일 이하)를 벗어남");
        }
        let policy = SessionPolicy { idle_secs: session.refresh_idle_secs, absolute_secs: session.refresh_absolute_secs }
            .validate()
            .map_err(|_| "accounts.session.refresh_absolute_secs는 refresh_idle_secs 이상이어야 함")?;
        let cookie = &session.cookie;
        let (name, path) = (cookie.name(session.mode), cookie.path(session.mode));
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            || !path.starts_with('/')
            || path.bytes().any(|b| b.is_ascii_control() || b == b';' || b == b' ')
            || !matches!(cookie.same_site.as_str(), "None" | "Lax" | "Strict")
        {
            return Err("accounts.session.cookie의 이름·경로·same_site가 올바르지 않음");
        }
        if !cookie.secure && !cookie.insecure_loopback_test {
            return Err("accounts.session.cookie.secure=false는 insecure_loopback_test=true와 함께일 때만 허용됨");
        }
        if cookie.secure && cookie.insecure_loopback_test {
            return Err("accounts.session.cookie.insecure_loopback_test는 secure=false일 때만 의미가 있음");
        }
        if cookie.same_site == "None" && !cookie.secure {
            return Err("accounts.session.cookie.same_site=None은 secure가 필요함");
        }
        if let Some(issuer) = &self.issuer {
            aip_auth::validate_issuer_url(issuer).map_err(|_| "accounts.issuer는 자격 증명·query·fragment 없는 https URL이어야 함")?;
        }
        if self.password.min_chars < 8 || self.password.max_chars < self.password.min_chars || self.password.max_chars > 1024 {
            return Err("accounts.password 길이는 min 8 이상, max는 min 이상 1024 이하여야 함");
        }
        if self.name.min_chars == 0 || self.name.max_chars < self.name.min_chars || self.name.max_chars > 200 {
            return Err("accounts.name 길이가 올바르지 않음");
        }
        if self.actor_fields.role.is_some() != self.default_role.is_some() {
            return Err("accounts.actor_fields.role과 default_role은 함께 있어야 함");
        }
        if self.default_role.as_deref().is_some_and(|role| role.is_empty() || role.len() > 100 || role.chars().any(char::is_control)) {
            return Err("accounts.default_role 값이 올바르지 않음");
        }
        for mapped in [&self.actor_fields.email, &self.actor_fields.display_name, &self.actor_fields.role, &self.actor_fields.email_verified]
            .into_iter()
            .flatten()
        {
            if mapped.is_empty() || mapped == "id" {
                return Err("accounts.actor_fields 값은 actor resource의 id가 아닌 필드 이름이어야 함");
            }
        }
        let mapped: Vec<&String> =
            [&self.actor_fields.email, &self.actor_fields.display_name, &self.actor_fields.role, &self.actor_fields.email_verified]
                .into_iter()
                .flatten()
                .collect();
        if mapped.iter().enumerate().any(|(index, field)| mapped[..index].contains(field)) {
            return Err("accounts.actor_fields는 한 필드를 두 용도로 쓸 수 없음");
        }
        if let Some(mail) = &self.mail
            && (mail.integration.is_empty()
                || mail.code_ttl_secs == 0
                || mail.reset_ttl_secs == 0
                || mail.max_attempts == 0
                || mail.resend_interval_secs > 3600
                || mail.recovery_max_failures == 0
                || mail.recovery_window_secs == 0
                || mail.recovery_window_secs > 86_400)
        {
            return Err("accounts.mail의 수명·시도 횟수는 0보다 커야 하고 resend_interval_secs는 3600 이하여야 함");
        }
        if self.api_keys.max_lifetime_days == 0 || self.api_keys.max_lifetime_days > MAX_API_KEY_DAYS {
            return Err("accounts.api_keys.max_lifetime_days는 1 이상 3650 이하여야 함");
        }
        if self.login_lockout.max_failures == 0
            || self.login_lockout.max_failures > 1000
            || self.login_lockout.lock_secs == 0
            || self.login_lockout.lock_secs > 86_400
        {
            return Err("accounts.login_lockout 값이 올바르지 않음");
        }
        if !(1..=1_000_000).contains(&self.rate_limit.global_per_minute) || !(1..=10_000).contains(&self.rate_limit.per_email_per_minute) {
            return Err("accounts.rate_limit 값은 1 이상 global 1000000 이하, per_email 10000 이하여야 함");
        }
        Ok(Checked { policy })
    }
}

/// `field` rows for the effective configuration: a redacted value and whether it is the default or an override. Never a path, key id,
/// integration name, role or column name: only fixed labels, numbers and booleans.
pub(crate) fn effective_fields(config: &crate::Config, raw: &Value, fields: &mut serde_json::Map<String, Value>) {
    let source = |value: Option<&Value>| match value {
        None => "default",
        Some(Value::Null) => "explicit-null",
        Some(_) => "explicit",
    };
    let entry = |value: Value, origin: &'static str| json!({"value": value, "source": origin});
    fields.insert("accounts.enabled".into(), entry(json!(config.accounts.is_some()), source(raw.get("accounts"))));
    let Some(accounts) = &config.accounts else { return };
    let section = raw.get("accounts");
    let at = |path: &[&str]| -> Option<&Value> { path.iter().try_fold(section?, |node, key| node.get(*key)) };
    let mut put = |key: &str, value: Value, path: &[&str]| {
        fields.insert(format!("accounts.{key}"), entry(value, source(at(path))));
    };
    // Only whether the accounts have an issuer of their own, never the name. Absent for an unchanged configuration.
    if accounts.issuer.is_some() {
        put("issuer_separate", json!(true), &["issuer"]);
    }
    put("signup", json!(if accounts.signup == Signup::Open { "open" } else { "closed" }), &["signup"]);
    put("session.mode", json!(if accounts.session.mode == SessionMode::Cookie { "cookie" } else { "token" }), &["session", "mode"]);
    if accounts.session.mode == SessionMode::Token {
        put("session.access_ttl_secs", json!(accounts.session.access_ttl()), &["session", "access_ttl_secs"]);
    }
    put("session.refresh_idle_secs", json!(accounts.session.refresh_idle_secs), &["session", "refresh_idle_secs"]);
    put("session.refresh_absolute_secs", json!(accounts.session.refresh_absolute_secs), &["session", "refresh_absolute_secs"]);
    put("session.cookie.secure", json!(accounts.session.cookie.secure), &["session", "cookie", "secure"]);
    put("session.cookie.same_site", json!(accounts.session.cookie.same_site), &["session", "cookie", "same_site"]);
    put("password.min_chars", json!(accounts.password.min_chars), &["password", "min_chars"]);
    put("password.max_chars", json!(accounts.password.max_chars), &["password", "max_chars"]);
    put("name.min_chars", json!(accounts.name.min_chars), &["name", "min_chars"]);
    put("name.max_chars", json!(accounts.name.max_chars), &["name", "max_chars"]);
    put("login_lockout.max_failures", json!(accounts.login_lockout.max_failures), &["login_lockout", "max_failures"]);
    put("login_lockout.lock_secs", json!(accounts.login_lockout.lock_secs), &["login_lockout", "lock_secs"]);
    put("api_keys.enabled", json!(accounts.api_keys.enabled), &["api_keys", "enabled"]);
    put("api_keys.max_lifetime_days", json!(accounts.api_keys.max_lifetime_days), &["api_keys", "max_lifetime_days"]);
    put("mail.enabled", json!(accounts.mail.is_some()), &["mail"]);
    if let Some(mail) = &accounts.mail {
        put("mail.code_ttl_secs", json!(mail.code_ttl_secs), &["mail", "code_ttl_secs"]);
        put("mail.reset_ttl_secs", json!(mail.reset_ttl_secs), &["mail", "reset_ttl_secs"]);
        put("mail.max_attempts", json!(mail.max_attempts), &["mail", "max_attempts"]);
        put("mail.resend_interval_secs", json!(mail.resend_interval_secs), &["mail", "resend_interval_secs"]);
        put("mail.recovery_max_failures", json!(mail.recovery_max_failures), &["mail", "recovery_max_failures"]);
        put("mail.recovery_window_secs", json!(mail.recovery_window_secs), &["mail", "recovery_window_secs"]);
    }
    put("rate_limit.global_per_minute", json!(accounts.rate_limit.global_per_minute), &["rate_limit", "global_per_minute"]);
    put("rate_limit.per_email_per_minute", json!(accounts.rate_limit.per_email_per_minute), &["rate_limit", "per_email_per_minute"]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(extra: Value) -> Result<AccountsConfig, serde_json::Error> {
        let mut base = json!({"actor": "Member", "signing_key_file": "k.pem", "kid": "k1"});
        base.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        serde_json::from_value(base)
    }

    fn refused(extra: Value) -> bool {
        parse(extra).map_or(true, |config| config.check().is_err())
    }

    #[test]
    fn a_minimal_declaration_gets_every_safe_default() {
        let config = parse(json!({})).unwrap();
        let checked = config.check().unwrap();
        assert_eq!(config.signup, Signup::Closed);
        assert_eq!(config.session.access_ttl(), 900);
        assert_eq!(config.session.mode, SessionMode::Token);
        assert_eq!(checked.policy, SessionPolicy::default());
        assert_eq!((config.session.cookie.secure, config.session.cookie.same_site.as_str()), (true, "Lax"));
        let (name, path) = (config.session.cookie.name(config.session.mode), config.session.cookie.path(config.session.mode));
        assert_eq!((name, path), ("refresh_token", "/auth"));
        assert_eq!((config.password.min_chars, config.password.max_chars), (8, 128));
        assert!(config.mail.is_none() && !config.api_keys.enabled);
        assert_eq!((config.login_lockout.max_failures, config.login_lockout.lock_secs), (10, 300));
        assert_eq!((config.rate_limit.global_per_minute, config.rate_limit.per_email_per_minute), (600, 10));
        let mail = parse(json!({"mail": {"integration": "m"}})).unwrap().mail.unwrap();
        assert_eq!((mail.recovery_max_failures, mail.recovery_window_secs), (10, 3600));
    }

    #[test]
    fn a_partial_override_changes_only_what_it_names() {
        let config = parse(json!({"session": {"refresh_idle_secs": 5400, "refresh_absolute_secs": 5400}})).unwrap();
        let checked = config.check().unwrap();
        assert_eq!(checked.policy, SessionPolicy { idle_secs: 5400, absolute_secs: 5400 });
        assert_eq!(config.session.access_ttl(), 900);
        assert_eq!(config.session.cookie.same_site, "Lax");
        let config = parse(json!({"session": {"cookie": {"name": "sid2"}}})).unwrap();
        config.check().unwrap();
        let mode = config.session.mode;
        assert_eq!((config.session.cookie.name(mode), config.session.cookie.path(mode), config.session.cookie.secure), ("sid2", "/auth", true));
        assert_eq!(config.session.refresh_idle_secs, default_idle_secs());
    }

    #[test]
    fn unknown_keys_are_refused_at_every_level() {
        for extra in [
            json!({"nope": 1}),
            json!({"session": {"nope": 1}}),
            json!({"session": {"cookie": {"nope": 1}}}),
            json!({"password": {"nope": 1}}),
            json!({"mail": {"integration": "m", "nope": 1}}),
            json!({"api_keys": {"nope": 1}}),
            json!({"actor_fields": {"nope": "x"}}),
            json!({"login_lockout": {"nope": 1}}),
            json!({"rate_limit": {"nope": 1}}),
            json!({"signup": "maybe"}),
        ] {
            assert!(parse(extra.clone()).is_err(), "{extra}");
        }
        // `actor` is always required. The signing key and its id are required by `check` in the default token mode (they do not exist
        // in cookie mode, see below), so a declaration without either is still refused there.
        let mut base = json!({"actor": "Member", "signing_key_file": "k.pem", "kid": "k1"});
        base.as_object_mut().unwrap().remove("actor");
        assert!(serde_json::from_value::<AccountsConfig>(base).is_err());
        for missing in ["signing_key_file", "kid"] {
            let mut base = json!({"actor": "Member", "signing_key_file": "k.pem", "kid": "k1"});
            base.as_object_mut().unwrap().remove(missing);
            let config = serde_json::from_value::<AccountsConfig>(base).unwrap();
            assert!(config.check().is_err(), "{missing}");
        }
    }

    #[test]
    fn security_floors_cannot_be_relaxed_silently() {
        assert!(refused(json!({"session": {"access_ttl_secs": 901}})));
        assert!(refused(json!({"session": {"access_ttl_secs": 0}})));
        assert!(refused(json!({"session": {"refresh_idle_secs": 59}})));
        assert!(refused(json!({"session": {"refresh_idle_secs": 7200, "refresh_absolute_secs": 3600}})));
        assert!(refused(json!({"session": {"refresh_absolute_secs": MAX_ABSOLUTE_SECS + 1}})));
        assert!(refused(json!({"session": {"cookie": {"secure": false}}})));
        assert!(refused(json!({"session": {"cookie": {"insecure_loopback_test": true}}})));
        assert!(refused(json!({"session": {"cookie": {"secure": false, "insecure_loopback_test": true, "same_site": "None"}}})));
        assert!(!refused(json!({"session": {"cookie": {"secure": false, "insecure_loopback_test": true}}})));
        assert!(!refused(json!({"session": {"cookie": {"same_site": "None"}}})));
        assert!(refused(json!({"session": {"cookie": {"same_site": "none"}}})));
        assert!(refused(json!({"session": {"cookie": {"name": "a b"}}})));
        assert!(refused(json!({"session": {"cookie": {"path": "auth"}}})));
        assert!(refused(json!({"password": {"min_chars": 7}})));
        assert!(refused(json!({"password": {"min_chars": 20, "max_chars": 10}})));
        assert!(refused(json!({"api_keys": {"max_lifetime_days": 0}})));
        assert!(refused(json!({"api_keys": {"max_lifetime_days": MAX_API_KEY_DAYS + 1}})));
        assert!(refused(json!({"mail": {"integration": "m", "max_attempts": 0}})));
        assert!(refused(json!({"login_lockout": {"max_failures": 0}})));
        assert!(refused(json!({"mail": {"integration": "m", "recovery_max_failures": 0}})));
        assert!(refused(json!({"mail": {"integration": "m", "recovery_window_secs": 0}})));
        assert!(refused(json!({"rate_limit": {"global_per_minute": 0}})));
        assert!(refused(json!({"rate_limit": {"per_email_per_minute": 0}})));
    }

    /// `cookie` mode opts in with one key: the defaults that make sense for a server session replace the refresh-cookie ones, and the
    /// settings that only exist for access tokens are refused instead of silently ignored.
    #[test]
    fn cookie_mode_is_one_explicit_key_with_its_own_defaults_and_bounds() {
        let cookie = |extra: Value| {
            let mut base = json!({"actor": "Member"});
            base.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            serde_json::from_value::<AccountsConfig>(base)
        };
        let config = cookie(json!({"session": {"mode": "cookie"}})).unwrap();
        let checked = config.check().unwrap();
        assert_eq!(config.session.mode, SessionMode::Cookie);
        assert_eq!(checked.policy, SessionPolicy::default());
        let (name, path) = (config.session.cookie.name(config.session.mode), config.session.cookie.path(config.session.mode));
        assert_eq!((name, path), ("__Host-aip_session", "/"));
        assert_eq!((config.session.cookie.secure, config.session.cookie.same_site.as_str()), (true, "Lax"));
        // Partial override inside cookie mode: idle and absolute lifetimes, cookie name and SameSite.
        let config = cookie(json!({"session": {"mode": "cookie", "refresh_idle_secs": 3600, "refresh_absolute_secs": 7200,
                                              "cookie": {"name": "sid", "same_site": "Strict"}}}))
        .unwrap();
        let checked = config.check().unwrap();
        assert_eq!(checked.policy, SessionPolicy { idle_secs: 3600, absolute_secs: 7200 });
        assert_eq!((config.session.cookie.name(config.session.mode), config.session.cookie.same_site.as_str()), ("sid", "Strict"));
        // Without `Secure` (a loopback test) the `__Host-` prefix would make browsers drop the cookie, so the plain name stays.
        let loopback = cookie(json!({"session": {"mode": "cookie", "cookie": {"secure": false, "insecure_loopback_test": true}}})).unwrap();
        assert_eq!(loopback.session.cookie.name(loopback.session.mode), "aip_session");
        // Nothing that belongs to access tokens is accepted, and the cookie is sent to every path.
        for extra in [
            json!({"session": {"mode": "cookie"}, "signing_key_file": "k.pem"}),
            json!({"session": {"mode": "cookie"}, "kid": "k1"}),
            json!({"session": {"mode": "cookie", "access_ttl_secs": 600}}),
            json!({"session": {"mode": "cookie", "cookie": {"path": "/auth"}}}),
            json!({"session": {"mode": "cookie", "refresh_idle_secs": 59}}),
            json!({"session": {"mode": "cookie", "refresh_idle_secs": 7200, "refresh_absolute_secs": 3600}}),
            json!({"session": {"mode": "cookie", "cookie": {"secure": false}}}),
            json!({"session": {"mode": "cookie", "cookie": {"same_site": "none"}}}),
            json!({"session": {"mode": "cookie", "cookie": {"name": "a b"}}}),
        ] {
            assert!(cookie(extra.clone()).map_or(true, |config| config.check().is_err()), "{extra}");
        }
        assert!(cookie(json!({"session": {"mode": "cookie", "cookie": {"path": "/"}}})).unwrap().check().is_ok());
        assert!(cookie(json!({"session": {"mode": "cookie", "cookie": {"same_site": "None"}}})).unwrap().check().is_ok());
        assert!(cookie(json!({"session": {"mode": "server"}})).is_err());
        assert!(cookie(json!({"session": {"mode": null}})).is_err());
        // Token mode keeps needing the signing material.
        assert!(cookie(json!({})).unwrap().check().is_err());
    }

    /// The effective configuration names the mode and where it came from, and reports no access-token lifetime for a mode that has none.
    #[test]
    fn the_effective_fields_report_the_mode_and_only_the_settings_it_has() {
        let fields_of = |accounts: Value| {
            let raw = json!({"schema": "s", "auth": {"issuer": "https://i.example", "audience": "a", "jwks": {"kind": "file", "path": "j.json"}},
                             "accounts": accounts});
            let config = crate::parse_configuration(&raw.to_string()).unwrap();
            let mut fields = serde_json::Map::new();
            effective_fields(&config, &raw, &mut fields);
            fields
        };
        let token = fields_of(json!({"actor": "Member", "signing_key_file": "k.pem", "kid": "k1"}));
        assert_eq!(token["accounts.session.mode"], json!({"value": "token", "source": "default"}));
        assert_eq!(token["accounts.session.access_ttl_secs"], json!({"value": 900, "source": "default"}));
        let cookie = fields_of(json!({"actor": "Member", "session": {"mode": "cookie", "refresh_idle_secs": 3600, "refresh_absolute_secs": 7200}}));
        assert_eq!(cookie["accounts.session.mode"], json!({"value": "cookie", "source": "explicit"}));
        assert_eq!(cookie["accounts.session.refresh_idle_secs"], json!({"value": 3600, "source": "explicit"}));
        assert_eq!(cookie["accounts.session.cookie.same_site"], json!({"value": "Lax", "source": "default"}));
        assert!(!cookie.contains_key("accounts.session.access_ttl_secs"));
    }

    #[test]
    fn field_mapping_rules() {
        assert!(refused(json!({"actor_fields": {"role": "role"}})));
        assert!(refused(json!({"default_role": "Member"})));
        assert!(!refused(json!({"actor_fields": {"role": "role"}, "default_role": "Member"})));
        assert!(refused(json!({"actor_fields": {"email": "email", "display_name": "email"}})));
        assert!(refused(json!({"actor_fields": {"email": "id"}})));
    }
}
