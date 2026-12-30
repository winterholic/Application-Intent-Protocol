//! SEC-10: named secrets from a Vault-compatible provider instead of the process environment.
//!
//! `service.json` keeps saying `"database_url_env": "AIP_DB_URL"`, `"secret_header_env": {"env": "PARTNER_KEY"}` and so on; the
//! optional `secrets` section says which of those names the provider answers. Every secret read of the service goes through
//! [`var`], which consults the provider's values first and the process environment for every other name. The values live in this
//! process only: they are never written back into the environment, so a worker process (which starts from an empty environment)
//! and a child process cannot inherit them.
//!
//! Resolution happens once, before any command that reads the configuration. A provider that cannot answer stops the command
//! with a stable code, never with the value of the same name in the environment (fail closed). Rotation is a new version in the
//! provider followed by a restart of the service, and `aip service secrets check` shows which version each name resolves to
//! without printing a value. Design: plan-docs/decisions/SEC-10-secret-provider-2026-12-26-claude.md.
//!
//! Hot reload (`secrets.refresh`, opt in): `serve` re-reads the whole mapped set every `interval_seconds` and replaces the resolved
//! set atomically only when every name answered. A failed refresh keeps the last good values for at most `max_stale_seconds`
//! after the last success; after that every mapped name has no value at all (never the environment's), so each consumer that reads
//! at use time fails closed. Which consumers read at use time is listed in the decision file
//! plan-docs/decisions/SEC-10-hot-reload-2026-12-26-claude.md; the others keep the value they were built with until a restart.
use super::{Command, error};
use aip_execution::secret_provider::{SecretError, SecretRef, VaultConfig};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretsConfig {
    pub provider: ProviderConfig,
    /// Environment-variable names the provider answers, and where each value is stored.
    pub map: BTreeMap<String, SecretRef>,
    /// Hot reload while serving. Absent: values are read once and rotation needs a restart.
    #[serde(default)]
    pub refresh: Option<RefreshConfig>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RefreshConfig {
    /// How often the mapped set is re-read, 1..=3600 seconds.
    pub interval_seconds: u64,
    /// How long the last good values stay usable after the last successful read, from `interval_seconds` to 86400. Past it every
    /// mapped name resolves to nothing until a read succeeds again.
    pub max_stale_seconds: u64,
}

impl RefreshConfig {
    fn validate(&self) -> Result<(), String> {
        if !(1..=3600).contains(&self.interval_seconds) {
            return Err("secrets.refresh.interval_seconds must be 1..=3600".into());
        }
        if self.max_stale_seconds < self.interval_seconds || self.max_stale_seconds > 86_400 {
            return Err("secrets.refresh.max_stale_seconds must be at least interval_seconds and at most 86400".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    /// Only `vault` (the KV v2 API, which OpenBao also serves).
    pub kind: String,
    pub addr: String,
    #[serde(default = "default_mount")]
    pub mount: String,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
    /// Environment variable holding the provider token (a bootstrap credential, never a mapped secret). Exactly one of
    /// `token_env` and `token_file`.
    #[serde(default)]
    pub token_env: Option<String>,
    #[serde(default)]
    pub token_file: Option<PathBuf>,
}

fn default_mount() -> String {
    "secret".to_owned()
}

fn default_timeout_ms() -> u64 {
    3000
}

const MAX_MAPPED: usize = 64;

/// The same set as the names the workers read (`crate::valid_env_name`): upper case, digits and `_`, not starting with a digit, at most
/// 128 bytes. Two spellings of one rule had drifted before; this is a call, not a copy.
pub(crate) fn valid_name(name: &str) -> bool {
    crate::valid_env_name(name)
}

impl SecretsConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.provider.kind != "vault" {
            return Err("secrets.provider.kind must be \"vault\"".into());
        }
        if self.map.is_empty() || self.map.len() > MAX_MAPPED {
            return Err(format!("secrets.map needs 1..={MAX_MAPPED} entries"));
        }
        for name in self.map.keys() {
            if !valid_name(name) {
                return Err("secrets.map names must be upper-case environment variable names".into());
            }
        }
        match (&self.provider.token_env, &self.provider.token_file) {
            (Some(name), None) => {
                if !valid_name(name) {
                    return Err("secrets.provider.token_env must be an upper-case environment variable name".into());
                }
                if self.map.contains_key(name) {
                    return Err("secrets.provider.token_env cannot be a mapped secret: the provider token is the bootstrap credential".into());
                }
            }
            (None, Some(_)) => {}
            _ => return Err("secrets.provider needs exactly one of token_env and token_file".into()),
        }
        if let Some(refresh) = &self.refresh {
            refresh.validate()?;
        }
        self.vault().validate()
    }

    fn vault(&self) -> VaultConfig {
        VaultConfig {
            addr: self.provider.addr.clone(),
            mount: self.provider.mount.clone(),
            namespace: self.provider.namespace.clone(),
            timeout_ms: self.provider.timeout_ms,
            ca_file: self.provider.ca_file.clone(),
        }
    }

    /// The operator's token: an environment variable or a file (a mounted secret), trimmed. Never printed.
    pub fn token(&self) -> Result<String, Value> {
        let missing = || error("SECRET_TOKEN_MISSING", "secret provider token을 읽을 수 없음(토큰 값과 변수 이름은 출력하지 않음)");
        let raw = match (&self.provider.token_env, &self.provider.token_file) {
            (Some(name), None) => std::env::var(name).map_err(|_| missing())?,
            (None, Some(path)) => {
                let metadata = std::fs::metadata(path).map_err(|_| missing())?;
                if metadata.len() > 8192 {
                    return Err(missing());
                }
                std::fs::read_to_string(path).map_err(|_| missing())?
            }
            _ => return Err(missing()),
        };
        let token = raw.trim().to_owned();
        if token.is_empty() { Err(missing()) } else { Ok(token) }
    }
}

struct Resolved {
    values: HashMap<String, String>,
    versions: BTreeMap<String, u64>,
    /// When the whole set last resolved successfully.
    fetched: Instant,
    /// Set when hot reload is on: the values stop answering this long after `fetched`.
    max_stale: Option<Duration>,
}

impl Resolved {
    fn expired(&self, now: Instant) -> bool {
        self.max_stale.is_some_and(|limit| now.saturating_duration_since(self.fetched) > limit)
    }
}

static RESOLVED: Mutex<Option<Resolved>> = Mutex::new(None);

/// The value of a configured secret name: the provider's when the name is mapped, otherwise the process environment. A mapped name
/// whose last good value outlived `max_stale_seconds` has no value: the environment is never a fallback for a mapped name.
pub(crate) fn var(name: &str) -> Result<String, std::env::VarError> {
    if let Some(resolved) = RESOLVED.lock().ok().as_deref().and_then(Option::as_ref)
        && let Some(value) = resolved.values.get(name)
    {
        return if resolved.expired(Instant::now()) { Err(std::env::VarError::NotPresent) } else { Ok(value.clone()) };
    }
    std::env::var(name)
}

/// Whether the name is answered by the provider (so its value can change while serving when hot reload is on).
pub(crate) fn is_live(name: &str) -> bool {
    RESOLVED
        .lock()
        .ok()
        .as_deref()
        .and_then(Option::as_ref)
        .is_some_and(|resolved| resolved.max_stale.is_some() && resolved.values.contains_key(name))
}

/// A use-time reader of one secret name, for consumers that outlive a rotation. `None` when the name is not live, so a consumer keeps
/// the value it was built with unless hot reload is on and the provider answers this name.
pub(crate) fn live_source(name: &str) -> Option<Arc<dyn Fn() -> Option<String> + Send + Sync>> {
    if !is_live(name) {
        return None;
    }
    let name = name.to_owned();
    Some(Arc::new(move || var(&name).ok()))
}

/// What the refresh loop did last, for `/metrics`-less diagnostics and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RefreshStats {
    pub successes: u64,
    pub failures: u64,
    pub changed: u64,
}

static STATS: Mutex<RefreshStats> = Mutex::new(RefreshStats { successes: 0, failures: 0, changed: 0 });
static REFRESHER: Mutex<Option<tokio::task::JoinHandle<()>>> = Mutex::new(None);

#[allow(dead_code)]
pub(crate) fn refresh_stats() -> RefreshStats {
    STATS.lock().map(|stats| *stats).unwrap_or_default()
}

fn provider_failure(error_kind: SecretError, name: &str) -> Value {
    // The mapped name is operator configuration, not a secret; the path, key and value stay out.
    let message = match error_kind {
        SecretError::Unavailable => "secret provider에 연결하지 못했거나 응답이 없음. 환경 변수로 대체하지 않고 중단함",
        SecretError::Denied => "secret provider가 토큰을 거부했거나 이 경로를 읽을 권한이 없음",
        SecretError::NotFound => "secret provider에 해당 secret 또는 필드가 없음",
        SecretError::Invalid => "secret provider 응답이 올바른 KV v2 secret이 아니거나 값이 1~8192바이트가 아님",
    };
    let mut value = error(error_kind.code(), message);
    value["name"] = json!(name);
    value
}

/// One read of the whole mapped set; nothing is installed here.
async fn fetch_all(config: &SecretsConfig) -> Result<(HashMap<String, String>, BTreeMap<String, u64>), Value> {
    let token = config.token()?;
    let vault = config.vault();
    let mut tasks = tokio::task::JoinSet::new();
    for (name, reference) in &config.map {
        let (vault, token, name, reference) = (vault.clone(), token.clone(), name.clone(), reference.clone());
        tasks.spawn(async move { (name.clone(), vault.fetch(&token, &reference).await) });
    }
    let mut values = HashMap::new();
    let mut versions = BTreeMap::new();
    let mut failure: Option<(String, SecretError)> = None;
    while let Some(joined) = tasks.join_next().await {
        let (name, result) = joined.map_err(|_| error("SECRET_PROVIDER_UNAVAILABLE", "secret 조회 작업이 중단됨"))?;
        match result {
            Ok(fetched) => {
                versions.insert(name.clone(), fetched.version);
                values.insert(name, fetched.value);
            }
            // Report the first failing name in map order so the message is deterministic.
            Err(kind) if failure.as_ref().is_none_or(|(current, _)| name < *current) => failure = Some((name, kind)),
            Err(_) => {}
        }
    }
    match failure {
        Some((name, kind)) => Err(provider_failure(kind, &name)),
        None => Ok((values, versions)),
    }
}

/// Resolves every mapped name once and replaces the resolved set only when all of them succeeded.
///
/// `serving` is true only for `serve`: hot reload (and with it the staleness limit) belongs to a long-running listener, never to a
/// one-shot command that resolves once and exits.
pub(crate) async fn install(config: &SecretsConfig, serving: bool) -> Result<(), Value> {
    config.validate().map_err(|why| error("BAD_CONFIG", &format!("secrets 설정 오류: {why}")))?;
    stop_refresher();
    match fetch_all(config).await {
        Ok((values, versions)) => {
            let max_stale = config.refresh.filter(|_| serving).map(|refresh| Duration::from_secs(refresh.max_stale_seconds));
            *RESOLVED.lock().map_err(|_| error("SECRET_PROVIDER_UNAVAILABLE", "내부 상태 오류"))? =
                Some(Resolved { values, versions, fetched: Instant::now(), max_stale });
            Ok(())
        }
        Err(failure) => {
            *RESOLVED.lock().map_err(|_| error("SECRET_PROVIDER_UNAVAILABLE", "내부 상태 오류"))? = None;
            Err(failure)
        }
    }
}

/// Starts the bounded refresh loop of a serving process. A refresh that fails leaves the last good set in place, and the set stops
/// answering `max_stale_seconds` after its last success (see [`Resolved::expired`]); a refresh that succeeds replaces the whole set at
/// once, so a consumer never sees a mix of old and new values of one read.
pub(crate) fn start_refresh(config: &SecretsConfig) {
    let Some(refresh) = config.refresh else { return };
    stop_refresher();
    let config = config.clone();
    let handle = tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(refresh.interval_seconds));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await; // the first tick is immediate; install() just read the set
        loop {
            ticker.tick().await;
            // A hung provider must not stall the loop past the next interval.
            let outcome = tokio::time::timeout(Duration::from_secs(refresh.interval_seconds.max(1) + 5), fetch_all(&config)).await;
            let mut stats = STATS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            match outcome {
                Ok(Ok((values, versions))) => {
                    stats.successes += 1;
                    if let Ok(mut resolved) = RESOLVED.lock() {
                        if resolved.as_ref().is_none_or(|current| current.versions != versions) {
                            stats.changed += 1;
                        }
                        *resolved = Some(Resolved {
                            values,
                            versions,
                            fetched: Instant::now(),
                            max_stale: Some(Duration::from_secs(refresh.max_stale_seconds)),
                        });
                    }
                }
                Ok(Err(_)) | Err(_) => stats.failures += 1,
            }
        }
    });
    if let Ok(mut slot) = REFRESHER.lock() {
        *slot = Some(handle);
    }
}

fn stop_refresher() {
    if let Ok(mut slot) = REFRESHER.lock()
        && let Some(handle) = slot.take()
    {
        handle.abort();
    }
}

fn clear() {
    stop_refresher();
    if let Ok(mut resolved) = RESOLVED.lock() {
        *resolved = None;
    }
}

/// The configuration file path a command reads, if it reads one.
fn config_path(command: &Command) -> Option<&Path> {
    match command {
        Command::Introspect { config, .. }
        | Command::AdoptExternal { config, .. }
        | Command::Init { config, .. }
        | Command::Migrate { config, .. }
        | Command::BackfillPlan { config, .. }
        | Command::BackfillStart { config, .. }
        | Command::BackfillStep { config, .. }
        | Command::BackfillStatus { config, .. }
        | Command::Adopt { config, .. }
        | Command::Provision { config }
        | Command::Rekey { config, .. }
        | Command::Serve { config, .. }
        | Command::Principal { config, .. }
        | Command::Jobs { config, .. }
        | Command::Audit { config, .. }
        | Command::Delegation { config, .. }
        | Command::Objects { config, .. }
        | Command::Privacy { config, .. }
        | Command::Rollout { config, .. }
        | Command::Tenancy { config, .. }
        | Command::Secrets { config, .. } => Some(config),
        _ => None,
    }
}

/// Resolves the provider's secrets for the command about to run. A configuration without a `secrets` section clears any earlier
/// resolution, so one process never carries a previous configuration's values into the next command.
pub(crate) async fn prepare(command: &Command) -> Result<(), Value> {
    let Some(path) = config_path(command) else { return Ok(()) };
    // The same bounded, non-blocking read as the configuration loader: a FIFO without a writer must be refused, not waited for.
    let Ok(source) = super::read_bounded(path, super::CONFIG_BYTES, "CONFIG_IO") else {
        clear();
        return Ok(()); // the command's own configuration loading reports the read failure
    };
    let Ok(document) = serde_json::from_str::<Value>(&source) else {
        clear();
        return Ok(());
    };
    match document.get("secrets") {
        None | Some(Value::Null) => {
            clear();
            Ok(())
        }
        Some(section) => {
            let config: SecretsConfig =
                serde_json::from_value(section.clone()).map_err(|e| super::json_error("BAD_CONFIG", "secrets 설정 형식 오류", &e))?;
            let serving = matches!(command, Command::Serve { .. });
            install(&config, serving).await?;
            if serving {
                start_refresh(&config);
            }
            Ok(())
        }
    }
}

/// `aip service secrets check`: re-reads every mapped secret and reports the KV version it resolved to. Values are never shown.
pub(crate) fn report(config: &super::Config) -> Result<Value, Value> {
    if config.secrets.is_none() {
        return Err(error("SECRETS_UNAVAILABLE", "service.json에 secrets 설정이 없음"));
    }
    let resolved = RESOLVED.lock().map_err(|_| error("SECRET_PROVIDER_UNAVAILABLE", "내부 상태 오류"))?;
    let resolved = resolved.as_ref().ok_or_else(|| error("SECRET_PROVIDER_UNAVAILABLE", "해석된 secret이 없음"))?;
    let hot_reload = config
        .secrets
        .as_ref()
        .and_then(|secrets| secrets.refresh)
        .map(|refresh| json!({"interval_seconds": refresh.interval_seconds, "max_stale_seconds": refresh.max_stale_seconds}));
    Ok(
        json!({"ok":true,"provider":"vault","hot_reload":hot_reload,"secrets":resolved.versions.iter().map(|(name, version)| (name.clone(), json!({"version": version}))).collect::<serde_json::Map<_, _>>()}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The resolved set is process-wide; tests that install one take turns.
    static TURN: Mutex<()> = Mutex::new(());

    fn config(extra: Value) -> Result<SecretsConfig, serde_json::Error> {
        let mut base = json!({
            "provider": {"kind": "vault", "addr": "https://vault.internal:8200", "token_env": "AIP_VAULT_TOKEN"},
            "map": {"AIP_DB_URL": {"path": "aip/prod/db", "key": "url"}}
        });
        for (key, value) in extra.as_object().cloned().unwrap_or_default() {
            base[key] = value;
        }
        serde_json::from_value(base)
    }

    #[test]
    fn a_valid_declaration_passes_and_every_mistake_is_refused_before_a_request() {
        assert!(config(json!({})).unwrap().validate().is_ok());
        for (extra, why) in [
            (json!({"map": {}}), "empty map"),
            (json!({"map": {"lower": {"path": "a", "key": "k"}}}), "not an environment name"),
            (json!({"map": {"1BAD": {"path": "a", "key": "k"}}}), "starts with a digit"),
            (json!({"map": {"AIP_VAULT_TOKEN": {"path": "a", "key": "k"}}}), "maps the bootstrap token"),
            (json!({"provider": {"kind": "kms", "addr": "https://x", "token_env": "T"}}), "unknown provider kind"),
            (json!({"provider": {"kind": "vault", "addr": "https://x"}}), "no token source"),
            (json!({"provider": {"kind": "vault", "addr": "https://x", "token_env": "T", "token_file": "/t"}}), "two token sources"),
            (json!({"provider": {"kind": "vault", "addr": "http://vault.internal", "token_env": "T"}}), "plain http to a remote host"),
        ] {
            assert!(config(extra).unwrap().validate().is_err(), "{why}");
        }
        assert!(config(json!({"unknown": 1})).is_err(), "an unknown key is a parse error");
        assert!(config(json!({"provider": {"kind": "vault", "addr": "https://x", "token_env": "T", "token": "inline"}})).is_err(), "no inline token");
    }

    #[test]
    fn mapped_names_come_from_the_provider_and_everything_else_from_the_environment() {
        let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        // SAFETY: the only test of this binary that touches these two variables.
        unsafe {
            std::env::set_var("AIP_SECRETS_UNIT_MAPPED", "from-the-environment");
            std::env::set_var("AIP_SECRETS_UNIT_PLAIN", "plain");
        }
        let mut values = HashMap::new();
        values.insert("AIP_SECRETS_UNIT_MAPPED".to_owned(), "from-the-provider".to_owned());
        *RESOLVED.lock().unwrap() = Some(Resolved { values, versions: BTreeMap::new(), fetched: Instant::now(), max_stale: None });
        assert_eq!(var("AIP_SECRETS_UNIT_MAPPED").unwrap(), "from-the-provider");
        assert_eq!(var("AIP_SECRETS_UNIT_PLAIN").unwrap(), "plain");
        assert!(var("AIP_SECRETS_UNIT_ABSENT").is_err());
        clear();
        assert_eq!(var("AIP_SECRETS_UNIT_MAPPED").unwrap(), "from-the-environment");
    }

    #[test]
    fn the_refresh_declaration_is_bounded_and_a_stale_set_answers_nothing() {
        let valid =
            |interval: u64, stale: u64| config(json!({"refresh": {"interval_seconds": interval, "max_stale_seconds": stale}})).unwrap().validate();
        assert!(valid(30, 300).is_ok() && valid(1, 1).is_ok() && valid(3600, 86_400).is_ok());
        for (interval, stale, why) in [
            (0, 10, "no interval"),
            (3601, 4000, "interval past an hour"),
            (30, 29, "grace shorter than the interval"),
            (30, 86_401, "grace past a day"),
        ] {
            assert!(valid(interval, stale).is_err(), "{why}");
        }
        assert!(config(json!({"refresh": {"interval_seconds": 5}})).is_err(), "the grace must be explicit");
        assert!(config(json!({"refresh": {"interval_seconds": 5, "max_stale_seconds": 9, "x": 1}})).is_err());

        let started = Instant::now();
        let set = |max_stale| Resolved { values: HashMap::new(), versions: BTreeMap::new(), fetched: started, max_stale };
        let hot = set(Some(Duration::from_secs(10)));
        assert!(!hot.expired(started) && !hot.expired(started + Duration::from_secs(10)));
        assert!(hot.expired(started + Duration::from_secs(11)), "one tick past the grace the set is closed");
        assert!(!set(None).expired(started + Duration::from_secs(10_000)), "without hot reload a value never goes stale");
    }

    #[test]
    fn an_expired_mapped_name_is_closed_not_read_from_the_environment() {
        let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        // SAFETY: the only test of this binary that touches this variable.
        unsafe { std::env::set_var("AIP_SECRETS_UNIT_EXPIRED", "from-the-environment") };
        let mut values = HashMap::new();
        values.insert("AIP_SECRETS_UNIT_EXPIRED".to_owned(), "from-the-provider".to_owned());
        let long_ago = Instant::now().checked_sub(Duration::from_secs(120)).unwrap();
        *RESOLVED.lock().unwrap() = Some(Resolved { values, versions: BTreeMap::new(), fetched: long_ago, max_stale: Some(Duration::from_secs(60)) });
        assert!(var("AIP_SECRETS_UNIT_EXPIRED").is_err(), "a withdrawn mapped name has no value at all");
        assert!(live_source("AIP_SECRETS_UNIT_EXPIRED").is_some_and(|source| source().is_none()));
        assert!(live_source("AIP_SECRETS_UNIT_OTHER").is_none(), "an unmapped name is never live");
        clear();
        assert_eq!(var("AIP_SECRETS_UNIT_EXPIRED").unwrap(), "from-the-environment");
    }

    #[test]
    fn the_debug_form_of_the_declaration_has_no_token_or_value() {
        let text = format!("{:?}", config(json!({})).unwrap());
        assert!(!text.contains("hvs.") && text.contains("AIP_VAULT_TOKEN"), "{text}");
    }
}
