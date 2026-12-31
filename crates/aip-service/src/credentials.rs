//! Settings of the service's own password login (`credentials` in the service configuration). The login itself is the
//! MySQL adapter's `mysql_auth`; the settings are plain data and parse on every build.
use aip_migrate::session_policy::{DEFAULT_ABSOLUTE_DAYS, DEFAULT_IDLE_DAYS, PolicyError, SessionPolicy};
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialsConfig {
    /// The resource whose rows are accounts; it is the deployment's actor.
    pub resource: String,
    /// Physical column holding the password hash. It must not be mapped to any resource field, so no read can return it.
    pub secret_column: String,
    /// Fields of `resource`, by their names in the definition.
    pub identifier_field: String,
    pub name_field: String,
    pub role_field: String,
    /// The account is active while this field is false. A NULL counts as not active, as in the original `filter_by(is_deleted=False)`.
    pub active_field: String,
    /// Fields a new account starts false in (tutorial and verification flags).
    #[serde(default)]
    pub false_fields: Vec<String>,
    /// Fields set to the database clock on insert, for tables without defaults.
    #[serde(default)]
    pub time_fields: Vec<String>,
    /// The role of every new account. It is not a request field.
    pub default_role: String,
    /// Genres chosen at signup, stored as rows of another resource.
    #[serde(default)]
    pub favorites: Option<FavoritesConfig>,
    /// Definition operations (`operation read`) that run `password_auth.verify_password` and `password_auth.hash_password`.
    pub verify_operation: String,
    pub hash_operation: String,
    /// RSA private key (PKCS#1 or PKCS#8 PEM) and its key id. The matching public key must be in `auth.jwks`.
    pub signing_key_file: PathBuf,
    pub kid: String,
    #[serde(default = "default_access_ttl")]
    pub access_ttl_secs: u32,
    #[serde(default = "default_idle_days")]
    pub refresh_idle_days: u32,
    #[serde(default = "default_absolute_days")]
    pub refresh_absolute_days: u32,
    #[serde(default = "default_cookie_name")]
    pub cookie_name: String,
    #[serde(default = "default_cookie_path")]
    pub cookie_path: String,
    /// A browser only keeps a `SameSite=None` cookie when it is `Secure`. Turn this off only for a loopback test.
    #[serde(default = "default_true")]
    pub cookie_secure: bool,
    #[serde(default = "default_same_site")]
    pub cookie_same_site: String,
    #[serde(default = "default_password_min")]
    pub password_min_chars: usize,
    #[serde(default = "default_password_max")]
    pub password_max_chars: usize,
    #[serde(default = "default_name_min")]
    pub name_min_chars: usize,
    #[serde(default = "default_name_max")]
    pub name_max_chars: usize,
    /// Mailbox proof for a logged-in account: the six-digit email code, the password reset token and the mail that carries the code.
    #[serde(default)]
    pub mail: Option<MailConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailConfig {
    /// A `workers.integrations` endpoint (POST, JSON) the service calls to send the code. It receives `{to, template, code, expires_in_secs}`.
    pub integration: String,
    /// The account field set true when the code is confirmed.
    pub verified_field: String,
    /// The account field the service sets to the clock when it confirms the address (the original's `updated_at`), if the table keeps one.
    #[serde(default)]
    pub updated_field: Option<String>,
    #[serde(default = "default_code_ttl")]
    pub code_ttl_secs: u32,
    #[serde(default = "default_reset_ttl")]
    pub reset_ttl_secs: u32,
    /// Wrong answers a code or token accepts before it locks.
    #[serde(default = "default_attempts")]
    pub max_attempts: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FavoritesConfig {
    pub resource: String,
    /// The field that points at the account, and the field holding the value (an enum of the definition).
    pub user_field: String,
    pub value_field: String,
    #[serde(default)]
    pub time_fields: Vec<String>,
    #[serde(default = "default_one")]
    pub min: usize,
}

fn default_true() -> bool {
    true
}
fn default_access_ttl() -> u32 {
    600
}
fn default_idle_days() -> u32 {
    DEFAULT_IDLE_DAYS
}
fn default_absolute_days() -> u32 {
    DEFAULT_ABSOLUTE_DAYS
}
fn default_cookie_name() -> String {
    "refresh_token".into()
}
fn default_cookie_path() -> String {
    "/auth".into()
}
fn default_same_site() -> String {
    "None".into()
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
    10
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
fn default_one() -> usize {
    1
}

impl CredentialsConfig {
    /// Common pure admission for config validation and adapter startup. Days are
    /// converted exactly once to the seconds representable by SessionPolicy.
    pub(crate) fn checked_refresh_seconds(&self) -> Result<(u32, u32), &'static str> {
        if self.signing_key_file.as_os_str().is_empty() {
            return Err("signing_key_file이 비어 있음");
        }
        if self.cookie_name.is_empty()
            || !self.cookie_name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            || !self.cookie_path.starts_with('/')
            || self.cookie_path.bytes().any(|b| b.is_ascii_control() || b == b';' || b == b' ')
            || !matches!(self.cookie_same_site.as_str(), "None" | "Lax" | "Strict")
            || (self.cookie_same_site == "None" && !self.cookie_secure)
            || self.password_min_chars == 0
            || self.password_max_chars < self.password_min_chars
            || self.name_min_chars == 0
            || self.name_max_chars < self.name_min_chars
        {
            return Err("쿠키·길이·수명 설정이 올바르지 않음 (SameSite=None은 Secure가 필요)");
        }
        if !(1..=aip_auth::issuer::MAX_ACCESS_TTL_SECS).contains(&self.access_ttl_secs) {
            return Err("access_ttl_secs가 올바르지 않음");
        }
        if self.mail.as_ref().is_some_and(|mail| mail.code_ttl_secs == 0 || mail.reset_ttl_secs == 0 || mail.max_attempts == 0) {
            return Err("credentials.mail의 수명·시도 횟수는 0보다 커야 함");
        }
        let policy = SessionPolicy::from_days(self.refresh_idle_days, self.refresh_absolute_days).map_err(|failure| match failure {
            PolicyError::InvalidWindow => "쿠키·길이·수명 설정이 올바르지 않음 (SameSite=None은 Secure가 필요)",
            PolicyError::Overflow => "refresh 수명이 초 단위 범위를 초과함",
        })?;
        Ok((policy.idle_secs, policy.absolute_secs))
    }
}

/// The only cookie accepted by the credential adapter is the configured one.
/// Ambiguous repeated cookie names are refused rather than picking a session.
#[cfg(any(feature = "mysql", test))]
pub(crate) fn refresh_cookie(name: &str, header: Option<&str>) -> Option<String> {
    let prefix = format!("{name}=");
    let mut found = None;
    for part in header?.split(';').map(str::trim) {
        if let Some(value) = part.strip_prefix(&prefix) {
            if found.is_some() || value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            found = Some(value);
        }
    }
    found.map(str::to_owned)
}

#[cfg(any(feature = "mysql", test))]
pub(crate) fn refresh_set_cookie(name: &str, path: &str, secure: bool, same_site: &str, token: &str, max_age: u32) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{name}={token}; Max-Age={max_age}; Path={path}; HttpOnly{secure}; SameSite={same_site}")
}

#[cfg(test)]
mod policy_tests {
    use super::*;
    use serde_json::json;

    fn config() -> CredentialsConfig {
        serde_json::from_value(json!({
            "resource":"Account", "secret_column":"password_hash", "identifier_field":"email",
            "name_field":"name", "role_field":"role", "active_field":"disabled",
            "default_role":"Member", "verify_operation":"VerifyPassword", "hash_operation":"HashPassword",
            "signing_key_file":"fixture.pem", "kid":"fixture"
        }))
        .unwrap()
    }

    #[test]
    fn defaults_and_partial_overrides_preserve_the_refresh_contract() {
        let mut c = config();
        assert_eq!(c.checked_refresh_seconds(), Ok((7 * 86_400, 30 * 86_400)));
        assert_eq!(c.access_ttl_secs, 600);
        c.refresh_idle_days = 2;
        assert_eq!(c.checked_refresh_seconds(), Ok((2 * 86_400, 30 * 86_400)));
        c.refresh_absolute_days = u32::MAX / 86_400;
        assert!(c.checked_refresh_seconds().is_ok());
        c.refresh_absolute_days += 1;
        assert!(c.checked_refresh_seconds().is_err());
    }

    #[test]
    fn invalid_policy_is_refused_without_accessing_storage_or_keys() {
        let edits: [fn(&mut CredentialsConfig); 9] = [
            |c| c.signing_key_file.clear(),
            |c| c.refresh_idle_days = 0,
            |c| c.refresh_absolute_days = 1,
            |c| c.refresh_absolute_days = u32::MAX,
            |c| c.cookie_secure = false,
            |c| c.cookie_same_site = "unknown".into(),
            |c| c.cookie_path = "relative".into(),
            |c| c.password_max_chars = 1,
            |c| c.access_ttl_secs = aip_auth::issuer::MAX_ACCESS_TTL_SECS + 1,
        ];
        for edit in edits {
            let mut c = config();
            edit(&mut c);
            assert!(c.checked_refresh_seconds().is_err());
        }
        let mut c = config();
        c.mail = Some(serde_json::from_value(json!({"integration":"mail","verified_field":"verified","code_ttl_secs":0})).unwrap());
        assert!(c.checked_refresh_seconds().is_err());
    }

    #[test]
    fn refresh_cookie_selection_and_clearing_use_the_same_scope() {
        let token = "ab".repeat(32);
        let header = format!("other=1; custom={token}; extra=2");
        assert_eq!(refresh_cookie("custom", Some(&header)), Some(token.clone()));
        assert_eq!(refresh_cookie("refresh_token", Some(&header)), None);
        assert_eq!(refresh_cookie("custom", Some(&format!("custom={token}; custom={token}"))), None);
        assert_eq!(refresh_cookie("custom", Some("custom=short")), None);
        assert_eq!(refresh_cookie("custom", None), None);
        assert_eq!(
            refresh_set_cookie("custom", "/auth", true, "None", &token, 600),
            format!("custom={token}; Max-Age=600; Path=/auth; HttpOnly; Secure; SameSite=None")
        );
        assert_eq!(refresh_set_cookie("custom", "/auth", true, "None", "", 0), "custom=; Max-Age=0; Path=/auth; HttpOnly; Secure; SameSite=None");
    }
}
