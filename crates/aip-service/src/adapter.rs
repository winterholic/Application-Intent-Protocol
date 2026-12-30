//! FINAL-03: which database adapter a configuration selects, and what each adapter does in `aip service`.
//!
//! The selection used to be a `String` that eleven places compared against `"mysql"`, `"mariadb"` and `"postgres"`, and
//! `Adapter::of` turned any other string into PostgreSQL. The family test (is this a MySQL-family adapter or scheme) was written out
//! three times, the MariaDB refusal sentence four times (two of them different), and the per-adapter command table of the pre-flight
//! report was a literal that no test held to the gate it describes. This module is the one place that
//!
//! - parses the selection (`Adapter::parse`, no silent default; only a connection-string scheme maps `postgresql` to PostgreSQL),
//! - resolves it from `database_adapter`, `database_adapter_env` and the two connection-string schemes (`resolve`),
//! - states which command surface an adapter serves (`Adapter::refusal_on`), from which both the start gate
//!   (`require_built_features_mode`) and the `commands` table of `aip service preflight` are derived.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Adapter {
    Postgres,
    Mysql,
    Mariadb,
}

/// The kind of command a gate protects. Which commands belong to which surface is `Adapter::commands`; the dispatcher in
/// `run_command` picks the matching configuration loader for each command.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Surface {
    /// `init`, `migrate`, `adopt` and the commands that only the PostgreSQL implementation has.
    PostgresOnly,
    /// `introspect`: reads the catalog and changes nothing.
    Introspection,
    /// `adopt-external`, `serve`, `principal`, `jobs`, `oauth`, `rollout`, `tenancy`: what the MySQL adapter implements.
    Runtime,
}

/// The one sentence for a MariaDB deployment that asks to be served or adopted. Code `DB_ADAPTER_UNSUPPORTED`.
pub(crate) const MARIADB_UNSUPPORTED: &str =
    "MariaDB는 서빙·채택을 아직 지원하지 않음: read compiler가 쓰는 LATERAL을 MariaDB가 제공하지 않으며 별도 호환 게이트가 필요함";

const POSTGRES_ONLY_COMMAND: &str = "이 명령은 PostgreSQL 전용임. MySQL feature 빌드는 introspect/adopt-external/principal/serve의 별도 경로만 제공하며 MariaDB는 catalog introspection만 허용함";

impl Adapter {
    pub(crate) const ALL: [Adapter; 3] = [Adapter::Postgres, Adapter::Mysql, Adapter::Mariadb];

    /// Exactly `postgres`, `mysql` or `mariadb`. Anything else is `None`; there is no default.
    pub(crate) fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|adapter| adapter.name() == name)
    }

    /// The spelling of `database_adapter` and of the adapter environment variable: surrounding spaces and case do not matter.
    pub(crate) fn parse_setting(raw: &str) -> Option<Self> {
        Self::parse(&raw.trim().to_ascii_lowercase())
    }

    /// The adapter a connection-string scheme selects. A keyword DSN and `postgresql` select PostgreSQL. The scheme was already
    /// validated by `database_scheme`, so an unknown scheme cannot reach here.
    pub(crate) fn of_scheme(scheme: &str) -> Self {
        match scheme {
            "mysql" => Self::Mysql,
            "mariadb" => Self::Mariadb,
            _ => Self::Postgres,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Postgres => "postgres",
            Self::Mysql => "mysql",
            Self::Mariadb => "mariadb",
        }
    }

    /// MySQL and MariaDB share one cargo feature and one connection-string family; PostgreSQL is the other.
    pub(crate) fn is_mysql_family(self) -> bool {
        self != Self::Postgres
    }

    /// The cargo feature this binary needs to serve the adapter, and whether it was built with it.
    pub(crate) fn build(self) -> Option<(&'static str, bool)> {
        match self {
            Self::Postgres => None,
            Self::Mysql | Self::Mariadb => Some(("mysql", cfg!(feature = "mysql"))),
        }
    }

    /// Why this adapter does not serve a command surface, `None` when it does. This is the one statement of the rule: the start
    /// gate returns the refusal, and the `commands` table of the pre-flight report is the same function asked once per command.
    pub(crate) fn refusal_on(self, surface: Surface) -> Option<Value> {
        match (self, surface) {
            (Self::Postgres, _) | (_, Surface::Introspection) => None,
            (_, Surface::PostgresOnly) => Some(error("DB_ADAPTER_UNSUPPORTED", POSTGRES_ONLY_COMMAND)),
            (Self::Mysql, Surface::Runtime) => None,
            (Self::Mariadb, Surface::Runtime) => Some(error("DB_ADAPTER_UNSUPPORTED", MARIADB_UNSUPPORTED)),
        }
    }

    /// What the adapter does in `aip service`, per command.
    pub(crate) fn commands(self) -> Value {
        let serves = |surface| self.refusal_on(surface).is_none();
        json!({
            "init": serves(Surface::PostgresOnly),
            "migrate": serves(Surface::PostgresOnly),
            "adopt": serves(Surface::PostgresOnly),
            "adoptExternal": serves(Surface::Runtime),
            "introspect": serves(Surface::Introspection),
            "serve": serves(Surface::Runtime),
            "principal": serves(Surface::Runtime),
            "jobs": serves(Surface::Runtime),
        })
    }
}

/// `external_mapping` for a command that cannot work without one (adopting or serving an existing MySQL business database).
pub(crate) fn required_mapping(config: &Config) -> Result<spike_v2_read::external::Mapping, Value> {
    external_mapping(config)?.ok_or_else(|| error("EXTERNAL_MAPPING_REQUIRED", "external_mapping 설정이 필요함"))
}

/// The scheme a connection string selects (`postgres`, `postgresql`, `mysql`, `mariadb`). A keyword DSN is `postgres`; an empty
/// value selects nothing. Neither the DSN nor the parser's complaint reaches a diagnostic.
pub(crate) fn database_scheme(raw: &str) -> Result<Option<String>, Value> {
    if raw.trim().is_empty() {
        return Ok(None);
    }
    // Keyword-style PostgreSQL DSNs may contain `://` in a quoted password or another value. Only a leading URI scheme can select a URL adapter.
    if let Some((prefix, _)) = raw.split_once("://")
        && !prefix.contains('=')
        && !prefix.chars().any(char::is_whitespace)
    {
        let scheme = prefix.to_ascii_lowercase();
        return match scheme.as_str() {
            "postgres" | "postgresql" | "mysql" | "mariadb" => Ok(Some(scheme)),
            _ => Err(error("DB_CONFIG", "지원하지 않는 DB 연결 방식")),
        };
    }
    // Use the same parser as the PostgreSQL connection path without connecting.
    raw.parse::<tokio_postgres::Config>().map(|_| Some("postgres".to_string())).map_err(|_| error("DB_CONFIG", "DB 연결 문자열 형식 오류"))
}

fn url_scheme(env_name: &str) -> Result<Option<String>, Value> {
    match secrets::var(env_name) {
        Ok(raw) => database_scheme(&raw),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(error("DB_CONFIG", "DB 연결 문자열 인코딩 오류")),
    }
}

/// Both configured connection strings must agree about the family, and so must an explicitly selected adapter.
fn check_family(adapter: Adapter, scheme: &str, env_label: &str) -> Result<(), Value> {
    if adapter.is_mysql_family() != Adapter::of_scheme(scheme).is_mysql_family() {
        return Err(error("DB_ADAPTER_MISMATCH", &format!("database_adapter '{}'와 {env_label} scheme '{scheme}'가 일치하지 않음", adapter.name())));
    }
    Ok(())
}

/// The scheme (not the adapter) of the runtime and of the migration connection string, for a message that names it.
struct Schemes {
    runtime: Option<String>,
    migrate: Option<String>,
}

fn schemes(config: &Config) -> Result<Schemes, Value> {
    let runtime = url_scheme(&config.database_url_env)?;
    let migrate = match &config.migrate_database_url_env {
        Some(name) => url_scheme(name)?,
        None => None,
    };
    Ok(Schemes { runtime, migrate })
}

/// Resolve the selected database adapter from `database_adapter`, `database_adapter_env` and the schemes of the connection strings,
/// and check that they agree. With no explicit selection the migration URL, then the runtime URL, decides; none means PostgreSQL.
pub(crate) fn resolve(config: &Config) -> Result<Adapter, Value> {
    let from_env = match config.database_adapter_env.as_deref().and_then(|name| secrets::var(name).ok()) {
        Some(value) if !value.trim().is_empty() => Some(
            Adapter::parse_setting(&value).ok_or_else(|| error("BAD_CONFIG", "환경변수 database_adapter는 postgres, mysql 또는 mariadb여야 함"))?,
        ),
        _ => None,
    };
    let from_config = match &config.database_adapter {
        Some(raw) => Some(Adapter::parse_setting(raw).ok_or_else(|| error("BAD_CONFIG", "database_adapter는 postgres, mysql 또는 mariadb여야 함"))?),
        None => None,
    };
    if let (Some(env), Some(setting)) = (from_env, from_config)
        && env != setting
    {
        return Err(error("BAD_CONFIG", "database_adapter 설정값과 database_adapter_env 환경변수 값이 일치하지 않음"));
    }

    let schemes = schemes(config)?;
    if let (Some(runtime), Some(migrate)) = (&schemes.runtime, &schemes.migrate)
        && Adapter::of_scheme(runtime).is_mysql_family() != Adapter::of_scheme(migrate).is_mysql_family()
    {
        return Err(error(
            "DB_ADAPTER_MISMATCH",
            &format!("runtime DB URL scheme '{runtime}'와 migration DB URL scheme '{migrate}'가 일치하지 않음"),
        ));
    }

    if let Some(adapter) = from_env.or(from_config) {
        if let Some(scheme) = &schemes.runtime {
            check_family(adapter, scheme, "database_url")?;
        }
        if let Some(scheme) = &schemes.migrate {
            check_family(adapter, scheme, "migrate_database_url")?;
        }
        return Ok(adapter);
    }
    Ok(schemes.migrate.or(schemes.runtime).map_or(Adapter::Postgres, |scheme| Adapter::of_scheme(&scheme)))
}

/// The adapter a MySQL-family deployment really talks to: an explicit `mysql` next to a `mariadb://` connection string is MariaDB.
/// The family check lets that pair through (both are the MySQL family); a gate that serves must not.
pub(crate) fn effective(config: &Config, adapter: Adapter) -> Result<Adapter, Value> {
    if adapter != Adapter::Mysql {
        return Ok(adapter);
    }
    let schemes = schemes(config)?;
    let mariadb = [schemes.runtime, schemes.migrate].into_iter().flatten().any(|scheme| scheme == "mariadb");
    Ok(if mariadb { Adapter::Mariadb } else { adapter })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_has_no_default_and_the_setting_spelling_ignores_case_and_spaces() {
        assert_eq!(Adapter::parse("postgres"), Some(Adapter::Postgres));
        assert_eq!(Adapter::parse("mariadb"), Some(Adapter::Mariadb));
        // What `Adapter::of` used to turn into PostgreSQL.
        for unknown in ["", "oracle", "postgresql", "MySQL", " mysql"] {
            assert_eq!(Adapter::parse(unknown), None, "{unknown:?}");
        }
        assert_eq!(Adapter::parse_setting(" MySQL "), Some(Adapter::Mysql));
        assert_eq!(Adapter::parse_setting("sqlite"), None);
    }

    #[test]
    fn a_scheme_selects_its_adapter_and_postgresql_is_postgres() {
        for (scheme, adapter) in
            [("postgres", Adapter::Postgres), ("postgresql", Adapter::Postgres), ("mysql", Adapter::Mysql), ("mariadb", Adapter::Mariadb)]
        {
            assert_eq!(Adapter::of_scheme(scheme), adapter);
        }
        assert!(Adapter::Mysql.is_mysql_family() && Adapter::Mariadb.is_mysql_family() && !Adapter::Postgres.is_mysql_family());
    }

    /// The command table is not a second copy of the gate: it is the gate asked per command. This pins the answer the table gave
    /// as a literal before FINAL-03, so deriving it changed nothing the report says.
    #[test]
    fn the_command_table_keeps_what_the_report_always_said() {
        let expected = |init: bool, adopt_external: bool, introspect: bool, serve: bool| json!({"init":init,"migrate":init,"adopt":init,"adoptExternal":adopt_external,"introspect":introspect,"serve":serve,"principal":serve,"jobs":serve});
        assert_eq!(Adapter::Postgres.commands(), expected(true, true, true, true));
        assert_eq!(Adapter::Mysql.commands(), expected(false, true, true, true));
        assert_eq!(Adapter::Mariadb.commands(), expected(false, false, true, false));
    }

    fn bare_config(extra: Value) -> Config {
        let mut config =
            json!({"schema":"aip_test","auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}});
        for (key, value) in extra.as_object().unwrap() {
            config[key] = value.clone();
        }
        serde_json::from_value(config).unwrap()
    }

    /// With the MySQL feature built, the gate itself must answer what the table says, for every adapter and every command surface.
    #[cfg(feature = "mysql")]
    #[test]
    fn the_start_gate_and_the_command_table_agree_for_every_adapter_and_surface() {
        for adapter in Adapter::ALL {
            let config = bare_config(json!({"database_adapter": adapter.name()}));
            for (surface, commands) in [
                (Surface::PostgresOnly, ["init", "migrate", "adopt"].as_slice()),
                (Surface::Introspection, ["introspect"].as_slice()),
                (Surface::Runtime, ["adoptExternal", "serve", "principal", "jobs"].as_slice()),
            ] {
                let gate = require_built_features_mode(&config, surface);
                for command in commands {
                    assert_eq!(gate.is_ok(), adapter.commands()[command] == true, "{} {command}", adapter.name());
                }
            }
        }
    }

    #[test]
    fn explicit_mysql_next_to_a_mariadb_url_is_mariadb_for_the_serving_gate() {
        let name = "TEST_AIP_ADAPTER_EFFECTIVE_URL";
        unsafe { std::env::set_var(name, "mariadb://app:secret@127.0.0.1:3306/db") };
        let config = bare_config(json!({"database_adapter": "mysql", "database_url_env": name}));
        assert_eq!(resolve(&config).unwrap(), Adapter::Mysql, "the family check lets the pair through");
        assert_eq!(effective(&config, Adapter::Mysql).unwrap(), Adapter::Mariadb);
        assert_eq!(effective(&config, Adapter::Postgres).unwrap(), Adapter::Postgres);
        unsafe { std::env::remove_var(name) };
    }
}
