//! How `auth.issuers`, `accounts.issuer` and `principal --issuer` fit together (AUTH-05, decisions D-1 and D-3). The verifier side is
//! `aip_auth::multi`; this file only holds the rules that need both the `auth` and the `accounts` section, as pure functions of the
//! parsed configuration. Reasons are fixed sentences that name a setting and never a configured value.
use super::Config;
use super::accounts_config::SessionMode;

/// The issuer of built-in tokens, sessions, API keys and account principals: `accounts.issuer` when set, otherwise `auth.issuer` exactly as
/// before.
pub(crate) fn accounts_issuer(config: &Config) -> &str {
    config.accounts.as_ref().and_then(|accounts| accounts.issuer.as_deref()).unwrap_or(&config.auth.issuer)
}

/// Whether the built-in accounts live in a namespace of their own (`accounts.issuer` is set).
pub(crate) fn accounts_issuer_is_separate(config: &Config) -> bool {
    config.accounts.as_ref().is_some_and(|accounts| accounts.issuer.is_some())
}

/// The audience built-in access tokens are minted with: `auth.audience` for the shared issuer, the first audience of the `auth.issuers`
/// entry that verifies them for a separate one.
pub(crate) fn accounts_audience(config: &Config) -> String {
    if let Some(issuer) = config.accounts.as_ref().and_then(|accounts| accounts.issuer.as_deref())
        && let Some(entry) = config.auth.issuers.iter().find(|entry| entry.issuer == issuer)
        && let Some(first) = entry.audience.values().first()
    {
        return (*first).to_owned();
    }
    config.auth.audience.clone()
}

/// Relative key set files of `auth.issuers` follow the configuration file, as `auth.jwks` does.
pub(crate) fn anchor_paths(config: &mut Config, parent: &std::path::Path) {
    for entry in &mut config.auth.issuers {
        if let aip_auth::JwksSource::File { path } = &mut entry.jwks
            && !path.as_os_str().is_empty()
            && path.is_relative()
        {
            *path = parent.join(&*path);
        }
    }
}

/// `fields` rows of the effective configuration for the identity providers beyond `auth` itself: how many, never which. Nothing is added
/// for a configuration without `auth.issuers`, so the report of an unchanged configuration is unchanged.
pub(crate) fn effective_fields(config: &Config, fields: &mut serde_json::Map<String, serde_json::Value>) {
    if !config.auth.issuers.is_empty() {
        fields.insert("auth.issuers.count".into(), serde_json::json!({"value": config.auth.issuers.len(), "source": "explicit"}));
    }
}

/// The rules between sections. Each section's own shape is checked where it is parsed (`Config::validate_shape`, `AccountsConfig::check`).
pub(crate) fn check(config: &Config) -> Result<(), &'static str> {
    let Some(accounts) = &config.accounts else { return Ok(()) };
    let Some(issuer) = accounts.issuer.as_deref() else { return Ok(()) };
    if issuer == config.auth.issuer {
        return Err("accounts.issuer는 auth.issuer와 달라야 함: 같은 issuer를 계속 쓰려면 accounts.issuer를 생략한다");
    }
    let entry = config.auth.issuers.iter().find(|entry| entry.issuer == issuer);
    match (accounts.session.mode, entry) {
        (SessionMode::Token, None) => Err(
            "accounts.issuer는 auth.issuers 한 항목의 issuer와 같아야 함: 그 항목의 jwks가 accounts.signing_key_file의 공개 키를 가진다",
        ),
        (SessionMode::Cookie, Some(_)) => Err(
            "서버 세션 쿠키 모드는 access token을 만들지 않으므로 accounts.issuer는 auth.issuers의 issuer와 달라야 함: 이름공간으로만 쓴다",
        ),
        _ => Ok(()),
    }
}

/// The `iss` half of a principal an operator names with `--issuer`: an issuer name (`default` or an `auth.issuers[].name`) or its exact
/// issuer string. `None` is `auth.issuer`, the behaviour before `--issuer` existed. An unknown issuer is refused rather than bound, because a
/// principal under an issuer nobody verifies can never authenticate and is almost certainly a typo. The namespace of separate built-in
/// accounts is refused too: those principals belong to `aip service accounts`.
pub(crate) fn resolve_issuer(config: &Config, requested: Option<&str>) -> Result<String, &'static str> {
    let Some(requested) = requested else { return Ok(config.auth.issuer.clone()) };
    let resolved = if requested == aip_auth::multi::DEFAULT_NAME || requested == config.auth.issuer {
        Some(config.auth.issuer.as_str())
    } else {
        config.auth.issuers.iter().find(|entry| entry.name == requested || entry.issuer == requested).map(|entry| entry.issuer.as_str())
    };
    let resolved = resolved.ok_or("--issuer는 auth의 default 또는 auth.issuers에 설정된 issuer의 이름이나 issuer 값이어야 함")?;
    if accounts_issuer_is_separate(config) && resolved == accounts_issuer(config) {
        return Err("--issuer가 내장 계정의 issuer임: 그 principal은 `aip service accounts`가 관리함");
    }
    Ok(resolved.to_owned())
}

/// The issuer of an API key's principal. Omitted: the issuer of built-in accounts, which is what `api-key issue --subject <account id>`
/// always meant. Named: as for `principal`, and additionally the built-in accounts' own issuer value.
pub(crate) fn resolve_key_issuer(config: &Config, requested: Option<&str>) -> Result<String, &'static str> {
    match requested {
        None => Ok(accounts_issuer(config).to_owned()),
        Some(value) if accounts_issuer_is_separate(config) && value == accounts_issuer(config) => Ok(value.to_owned()),
        Some(value) => resolve_issuer(config, Some(value)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn config(accounts: Value, issuers: Value) -> Config {
        let mut raw = json!({
            "schema": "s",
            "auth": {"issuer": "https://idp.example", "audience": "api", "jwks": {"kind": "file", "path": "j.json"}, "issuers": issuers},
        });
        if !accounts.is_null() {
            raw["accounts"] = accounts;
        }
        crate::parse_configuration(&raw.to_string()).expect("parses")
    }

    const TOKEN: fn() -> Value = || json!({"actor": "Member", "signing_key_file": "k.pem", "kid": "acct", "issuer": "https://accounts.example"});
    fn local_entry() -> Value {
        json!([{"name": "local", "issuer": "https://accounts.example", "audience": ["api-accounts", "x"], "jwks": {"kind": "file", "path": "a.json"}}])
    }

    #[test]
    fn without_accounts_issuer_everything_is_as_before() {
        let c = config(json!({"actor": "Member", "signing_key_file": "k.pem", "kid": "acct"}), json!([]));
        assert_eq!(accounts_issuer(&c), "https://idp.example");
        assert_eq!(accounts_audience(&c), "api");
        assert!(!accounts_issuer_is_separate(&c));
        assert_eq!(check(&c), Ok(()));
        assert_eq!(resolve_issuer(&c, None).unwrap(), "https://idp.example");
        assert_eq!(resolve_issuer(&c, Some("default")).unwrap(), "https://idp.example");
        assert_eq!(resolve_issuer(&c, Some("https://idp.example")).unwrap(), "https://idp.example");
        assert!(resolve_issuer(&c, Some("other")).is_err());
        // No accounts section at all.
        let c = config(Value::Null, json!([]));
        assert_eq!((check(&c), accounts_issuer(&c)), (Ok(()), "https://idp.example"));
    }

    #[test]
    fn relative_key_set_files_of_extra_issuers_follow_the_configuration_file() {
        let mut config = config(Value::Null, local_entry());
        config.auth.issuers[0].jwks = aip_auth::JwksSource::File { path: "extra.json".into() };
        anchor_paths(&mut config, std::path::Path::new("/srv/app"));
        assert!(matches!(&config.auth.issuers[0].jwks, aip_auth::JwksSource::File { path } if path == std::path::Path::new("/srv/app/extra.json")));
    }

    #[test]
    fn the_effective_report_mentions_extra_issuers_only_when_there_are_some() {
        let mut fields = serde_json::Map::new();
        effective_fields(&config(Value::Null, json!([])), &mut fields);
        assert!(fields.is_empty());
        effective_fields(&config(TOKEN(), local_entry()), &mut fields);
        assert_eq!(fields["auth.issuers.count"], json!({"value": 1, "source": "explicit"}));
        assert!(!Value::Object(fields.clone()).to_string().contains("accounts.example"), "no issuer value is copied into the report");
    }

    #[test]
    fn a_separate_accounts_issuer_is_the_issuer_of_one_auth_issuers_entry_in_token_mode() {
        let c = config(TOKEN(), local_entry());
        assert_eq!(check(&c), Ok(()));
        assert_eq!(accounts_issuer(&c), "https://accounts.example");
        assert_eq!(accounts_audience(&c), "api-accounts", "built-in tokens carry the first audience of their entry");
        assert!(accounts_issuer_is_separate(&c));
        // Names and exact values both resolve; the accounts namespace does not, because `accounts` owns it.
        assert_eq!(resolve_issuer(&c, Some("default")).unwrap(), "https://idp.example");
        assert!(resolve_issuer(&c, Some("local")).is_err());
        assert!(resolve_issuer(&c, Some("https://accounts.example")).is_err());
        // Missing entry, or the issuer of `auth` itself.
        assert!(check(&config(TOKEN(), json!([]))).is_err());
        let mut same = TOKEN();
        same["issuer"] = json!("https://idp.example");
        assert!(check(&config(same, local_entry())).is_err());
        let mut plain = TOKEN();
        plain["issuer"] = json!("http://accounts.example");
        assert!(config_error(plain).contains("accounts.issuer"));
    }

    fn config_error(accounts: Value) -> String {
        let raw = json!({"schema": "s", "auth": {"issuer": "https://idp.example", "audience": "api", "jwks": {"kind": "file", "path": "j.json"}}, "accounts": accounts});
        let config = crate::parse_configuration(&raw.to_string()).expect("parses");
        config.accounts.as_ref().unwrap().check().err().unwrap_or_default().to_owned()
    }

    #[test]
    fn cookie_mode_uses_a_bare_namespace_that_no_external_issuer_shares() {
        let cookie = |issuer: &str| json!({"actor": "Member", "session": {"mode": "cookie"}, "issuer": issuer});
        let c = config(cookie("https://accounts.example"), json!([]));
        assert_eq!(check(&c), Ok(()));
        assert_eq!(accounts_issuer(&c), "https://accounts.example");
        assert_eq!(accounts_audience(&c), "api");
        assert!(check(&config(cookie("https://accounts.example"), local_entry())).is_err(), "an entry would verify nothing and invite confusion");
        assert!(check(&config(cookie("https://idp.example"), json!([]))).is_err());
    }
}
