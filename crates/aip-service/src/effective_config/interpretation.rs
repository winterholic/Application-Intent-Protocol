//! The formal interpretation law for service configuration (DEFAULT-01, DEFAULT-03).
//!
//! One machine-readable registry says, for every key of the service config, what an omitted key, an explicit value and an
//! explicit `null` mean, how a given value combines with the default (per-key merge, whole replacement, variant choice),
//! which bounds the runtime enforces and which protection the key carries (a hard floor, or a safety default that an
//! explicit setting can switch off). It documents the behaviour exactly as it is: nothing here changes how a key is read.
//!
//! Adding a key: add one `Entry` to `ENTRIES` (or one name to the `keys` of its container). `tests::completeness` fails
//! until that is done, because it discovers the keys from serde's own `deny_unknown_fields` errors, and
//! `tests::documented_behaviour_matches_serde` fails when an entry says something the parser does not do.
//!
//! The effective configuration report carries a static `interpretation` object derived from this registry and the raw
//! document: which keys were given, their null meaning, and every safety default an explicit setting disabled. It copies
//! only fixed labels and key names, never a value.
use serde_json::{Map, Value, json};

/// What a key is, for the reader of the table.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    /// One value.
    Scalar,
    /// An object with its own keys.
    Section,
    /// A JSON array; the element is the `[]` entry.
    List,
    /// An object whose keys are data (names), not settings.
    Map,
    /// A `kind`-tagged object; each variant is a `<kind>` entry.
    Variant,
    /// One element of a list.
    Element,
}

/// What the absence of the key means.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Omitted {
    /// The documented default applies.
    Default(&'static str),
    /// The capability the section configures stays off.
    Off,
    /// No value and no limit; the optional behaviour is simply not configured.
    Unset,
    /// Nothing is configured (empty list).
    Empty,
    /// The key must be present; absence is refused.
    Required,
    /// Not a key of its own (list element or variant).
    NotApplicable,
}

/// What an explicit JSON `null` means.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum NullRule {
    /// The typed parser refuses it.
    Refused,
    /// Accepted and identical to omitting the key.
    SameAsOmitted,
    /// Accepted and different from omitting: it switches the default protection off.
    DisablesDefault,
}

/// How a given value combines with the default.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Merge {
    /// One value; it replaces the default.
    Leaf,
    /// An object: keys you omit keep their default, keys you give replace it (partial override).
    PerKey,
    /// The given list or map replaces the default as a whole; nothing is merged element by element.
    Replace,
    /// The `kind` picks one variant; only that variant's keys exist.
    Variant,
}

/// Numeric bounds the runtime enforces when it builds the configuration.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Bounds {
    None,
    /// Inclusive range checked by `tests::bounds_match_the_runtime`.
    Range(u64, u64),
    /// A rule that is not a single range, stated in words.
    Text(&'static str),
}

/// The explicit setting that switches a safety default off.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Relax {
    Null,
    True,
    False,
    /// A specific string value.
    Is(&'static str),
}

impl Relax {
    fn how(self) -> &'static str {
        match self {
            Self::Null => "explicit-null",
            Self::True => "explicit-true",
            Self::False => "explicit-false",
            Self::Is(_) => "explicit-value",
        }
    }

    fn matches(self, value: &Value) -> bool {
        match self {
            Self::Null => value.is_null(),
            Self::True => value == &Value::Bool(true),
            Self::False => value == &Value::Bool(false),
            Self::Is(text) => value.as_str() == Some(text),
        }
    }
}

/// The security floor of a key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Floor {
    None,
    /// No setting relaxes it; an attempt is refused when the configuration is read or built.
    Hard(&'static str),
    /// The safe default is on unless this explicit setting turns it off. Allowed (existing configurations keep working)
    /// but always reported as a disabled safety default, never silently.
    SafeDefault(Relax, &'static str),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    /// Dotted path. `[]` is a list element, `<v>` the variant of a `kind`-tagged object.
    pub key: &'static str,
    pub kind: Kind,
    pub omitted: Omitted,
    pub null: NullRule,
    pub merge: Merge,
    pub bounds: Bounds,
    pub floor: Floor,
    /// Direct children that have no entry of their own, frozen by name. `name!` is required, `name?` accepts `null`
    /// (an optional value). Their omitted/null/merge rule is the one of the key's own list element semantics: a key
    /// without `!` is optional with the default documented by the feature, and `null` is refused unless marked `?`.
    pub keys: &'static [&'static str],
}

impl Entry {
    const fn new(key: &'static str, kind: Kind, omitted: Omitted, null: NullRule, merge: Merge) -> Self {
        Self { key, kind, omitted, null, merge, bounds: Bounds::None, floor: Floor::None, keys: &[] }
    }
    const fn range(mut self, min: u64, max: u64) -> Self {
        self.bounds = Bounds::Range(min, max);
        self
    }
    const fn text(mut self, rule: &'static str) -> Self {
        self.bounds = Bounds::Text(rule);
        self
    }
    const fn floor(mut self, floor: Floor) -> Self {
        self.floor = floor;
        self
    }
    const fn keys(mut self, keys: &'static [&'static str]) -> Self {
        self.keys = keys;
        self
    }
}

// Row constructors. They only fix the common shapes so the table below reads as the law, not as plumbing.
/// A scalar with a documented default; `null` is refused.
const fn dflt(key: &'static str, default: &'static str) -> Entry {
    Entry::new(key, Kind::Scalar, Omitted::Default(default), NullRule::Refused, Merge::Leaf)
}
/// A scalar that must be given.
const fn req(key: &'static str) -> Entry {
    Entry::new(key, Kind::Scalar, Omitted::Required, NullRule::Refused, Merge::Leaf)
}
/// An optional scalar: omitted and `null` both mean "not set".
const fn opt(key: &'static str) -> Entry {
    Entry::new(key, Kind::Scalar, Omitted::Unset, NullRule::SameAsOmitted, Merge::Leaf)
}
/// An optional object: omitted and `null` both leave the capability off; a given object overrides per key.
const fn opt_section(key: &'static str) -> Entry {
    Entry::new(key, Kind::Section, Omitted::Off, NullRule::SameAsOmitted, Merge::PerKey)
}
/// An object with per-key defaults: omitting it is the same as `{}`; `null` is refused.
const fn section(key: &'static str) -> Entry {
    Entry::new(key, Kind::Section, Omitted::Default("every key at its default"), NullRule::Refused, Merge::PerKey)
}
/// An object that must be given.
const fn req_section(key: &'static str) -> Entry {
    Entry::new(key, Kind::Section, Omitted::Required, NullRule::Refused, Merge::PerKey)
}
/// A list that is empty unless given; a given list replaces it as a whole.
const fn list(key: &'static str) -> Entry {
    Entry::new(key, Kind::List, Omitted::Empty, NullRule::Refused, Merge::Replace)
}
/// One element of a list.
const fn element(key: &'static str) -> Entry {
    Entry::new(key, Kind::Element, Omitted::NotApplicable, NullRule::Refused, Merge::PerKey)
}
/// A `kind`-tagged object that is off unless given.
const fn opt_variant(key: &'static str) -> Entry {
    Entry::new(key, Kind::Variant, Omitted::Off, NullRule::SameAsOmitted, Merge::Variant)
}
/// A `kind`-tagged object that must be given.
const fn req_variant(key: &'static str) -> Entry {
    Entry::new(key, Kind::Variant, Omitted::Required, NullRule::Refused, Merge::Variant)
}
/// One variant of a tagged object.
const fn variant(key: &'static str) -> Entry {
    Entry::new(key, Kind::Element, Omitted::NotApplicable, NullRule::Refused, Merge::PerKey)
}
/// A map whose keys are data.
const fn map(key: &'static str, omitted: Omitted, null: NullRule) -> Entry {
    Entry::new(key, Kind::Map, omitted, null, Merge::Replace)
}

const SSRF_LOOPBACK: Floor = Floor::SafeDefault(Relax::True, "loopback 주소로의 outbound 연결 제한이 풀림");
const SSRF_PRIVATE: Floor = Floor::SafeDefault(Relax::True, "사설망 주소로의 outbound 연결 제한이 풀림");
const INSECURE_TRANSPORT: Floor = Floor::SafeDefault(Relax::True, "암호화되지 않은 전송이 허용됨");

/// The registry. Order is the documentation order.
pub(crate) const ENTRIES: &[Entry] = &[
    // --- top level -------------------------------------------------------------------------------------------------
    req("schema"),
    opt("external_mapping"),
    dflt("database_url_env", "\"AIP_DATABASE_URL\"").text("environment variable name, not a URL"),
    opt("migrate_database_url_env").text("environment variable name, not a URL"),
    opt("database_adapter").text("postgres, mysql or mariadb"),
    opt("database_adapter_env").text("environment variable name"),
    section("db_pool").keys(&[]),
    dflt("listen", "127.0.0.1:8080").floor(Floor::Hard("loopback address only; TLS terminates at a reverse proxy in front")),
    dflt("wire", "decimal").text("safe or decimal"),
    req_section("auth"),
    list("allowed_origins").floor(Floor::Hard("normalized https origins or local http origins; no path, trailing slash or wildcard")),
    dflt("developer_diagnostics", "false").floor(Floor::SafeDefault(Relax::True, "실패 응답이 원인과 상세를 함께 돌려줌(개발 전용)")),
    opt_section("workers").keys(&["directory!", "language!"]),
    list("static_mounts"),
    list("file_mounts"),
    list("rest_routes"),
    opt_variant("objects"),
    section("realtime"),
    opt_section("socketio"),
    section("messaging"),
    opt_section("broker"),
    Entry::new("rate_limit", Kind::Section, Omitted::Default("{\"limit\":600,\"window_ms\":60000}"), NullRule::DisablesDefault, Merge::PerKey)
        .floor(Floor::SafeDefault(Relax::Null, "요청 속도 제한(limiter)이 꺼짐")),
    opt_section("secrets"),
    list("rate_policies"),
    opt_section("limits"),
    map("job_pools", Omitted::Unset, NullRule::SameAsOmitted).text("each cap 1..=32, sum at most 32"),
    dflt("object_transfer_lifetime_ms", "900000"),
    opt("database_ca_file"),
    opt_section("rag"),
    opt_variant("encryption"),
    opt_section("encryption_index").keys(&["key!", "next?"]),
    list("schedules"),
    list("webhooks"),
    list("outbox_handlers"),
    list("job_policies"),
    list("file_policies"),
    dflt("multipart_file_ingress", "false").text("requires workers.enable_file_uploads"),
    opt_section("file_scan").keys(&["buckets!", "poll_ms?", "batch?", "lease_seconds?", "max_pending_seconds?"]),
    opt_section("user_oauth").keys(&["encryption_key_env!", "key_id", "key_version"]),
    list("message_handlers"),
    opt_section("metrics").keys(&["token_env!"]),
    opt_section("credentials").keys(&[
        "resource!",
        "secret_column!",
        "identifier_field!",
        "name_field!",
        "role_field!",
        "active_field!",
        "default_role!",
        "verify_operation!",
        "hash_operation!",
        "signing_key_file!",
        "kid!",
    ]),
    opt_section("accounts").keys(&["actor!", "signing_key_file", "kid", "issuer"]),
    opt_section("otlp").keys(&["endpoint!", "timeout_ms"]),
    section("retention"),
    opt_section("privacy"),
    opt_section("tenancy").keys(&["root!", "scoped!", "global"]),
    opt_section("rollout"),
    opt_section("compatibility").keys(&["manifest!"]),
    // --- db_pool ---------------------------------------------------------------------------------------------------
    dflt("db_pool.max_size", "16").range(1, 1024),
    dflt("db_pool.acquire_timeout_ms", "2000").range(1, 30_000),
    dflt("db_pool.idle_timeout_ms", "60000").range(1, 3_600_000),
    // --- limits (omitted and null both inherit the built-in defaults) ----------------------------------------------
    dflt("limits.connections", "64").range(1, 1024),
    dflt("limits.workers", "4").range(1, 32),
    dflt("limits.jobs", "2").range(1, 32),
    dflt("limits.job_calls", "64").range(1, 2000),
    dflt("limits.write_calls", "20").range(1, 200),
    dflt("limits.jobs_retained", "10000").range(1, 10_000_000),
    dflt("limits.uploads", "4").range(1, 32),
    dflt("limits.per_principal_realtime", "4").text("at least 1"),
    dflt("limits.per_principal_workers", "2").text("at least 1"),
    dflt("limits.per_principal_uploads", "2").text("at least 1"),
    dflt("limits.shutdown_grace_ms", "15000").range(0, 300_000),
    // --- realtime --------------------------------------------------------------------------------------------------
    dflt("realtime.enabled", "true"),
    dflt("realtime.max_connections", "32").range(1, 1024),
    dflt("realtime.max_lifetime_ms", "900000").range(1, 86_400_000),
    dflt("realtime.heartbeat_ms", "15000").text("at least 1; not below poll_ms"),
    dflt("realtime.poll_ms", "250").text("at least 1; not above heartbeat_ms"),
    dflt("realtime.query_poll_ms", "5000").range(1, 3_600_000),
    // --- socketio (a given object turns it on; enabled:false keeps it off) ------------------------------------------
    dflt("socketio.enabled", "true"),
    dflt("socketio.max_packet_bytes", "524288").range(1024, 8_388_608),
    dflt("socketio.ping_interval_ms", "25000").range(1000, 600_000),
    dflt("socketio.ping_timeout_ms", "20000").range(1000, 600_000),
    dflt("socketio.connect_timeout_ms", "5000").range(1000, 60_000),
    dflt("socketio.max_lifetime_ms", "21600000").range(1000, 86_400_000),
    // --- messaging -------------------------------------------------------------------------------------------------
    dflt("messaging.enabled", "false"),
    dflt("messaging.client_publish", "false"),
    dflt("messaging.client_consume", "false"),
    // --- rate_limit ------------------------------------------------------------------------------------------------
    dflt("rate_limit.limit", "600").range(1, 1_000_000),
    dflt("rate_limit.window_ms", "60000").range(100, 86_400_000),
    // --- retention -------------------------------------------------------------------------------------------------
    dflt("retention.outbox_dispatched_days", "30").range(1, 3650),
    opt("retention.outbox_unhandled_days").range(1, 3650),
    opt("retention.events_days").range(1, 3650),
    // --- auth ------------------------------------------------------------------------------------------------------
    req("auth.issuer").floor(Floor::Hard("https URL without credentials, query or fragment")),
    req("auth.audience").range(1, 256),
    req_variant("auth.jwks").floor(Floor::Hard("a remote key set must be an https URL without credentials")),
    variant("auth.jwks<file>").keys(&["path!"]),
    variant("auth.jwks<https>").keys(&["url!"]),
    // Further identity providers (AUTH-05, D-1): absent means the one issuer above and nothing else.
    list("auth.issuers").text("at most 16; names and issuer values unique and different from auth.issuer"),
    element("auth.issuers[]").keys(&["name!", "issuer!", "audience!"]),
    req_variant("auth.issuers[].jwks").floor(Floor::Hard("a remote key set must be an https URL without credentials")),
    variant("auth.issuers[].jwks<file>").keys(&["path!"]),
    variant("auth.issuers[].jwks<https>").keys(&["url!"]),
    dflt("auth.issuers[].clock_skew_secs", "0").range(0, 300),
    // Which credential kinds may call which routes (AUTH-05, D-2): only ever narrows; absent means no route is narrowed.
    list("auth.route_policies").text("at most 32; policies that cover one request must all allow its credential"),
    element("auth.route_policies[]").keys(&["name!", "routes!", "actions", "credentials", "anonymous"]),
    section("auth.provisioning"),
    dflt("auth.provisioning.enabled", "false"),
    dflt("auth.provisioning.actor_resource", "\"User\""),
    dflt("auth.provisioning.username_claim", "\"preferred_username\""),
    dflt("auth.provisioning.email_claim", "\"email\""),
    dflt("auth.provisioning.require_email_verified", "true").floor(Floor::SafeDefault(Relax::False, "검증되지 않은 이메일로도 계정이 자동 생성됨")),
    section("auth.provisioning.fixed_defaults"),
    dflt("auth.provisioning.fixed_defaults.primary_group_name", "\"Member\""),
    dflt("auth.provisioning.fixed_defaults.activated", "true"),
    // --- credentials (MySQL adapter only) --------------------------------------------------------------------------
    list("credentials.false_fields"),
    list("credentials.time_fields"),
    dflt("credentials.access_ttl_secs", "600").range(1, 900),
    dflt("credentials.refresh_idle_days", "7").text("at least 1; not above refresh_absolute_days"),
    dflt("credentials.refresh_absolute_days", "30").text("at least refresh_idle_days; must fit in seconds"),
    dflt("credentials.cookie_name", "\"refresh_token\"").text("ASCII letters, digits, _ and -"),
    dflt("credentials.cookie_path", "\"/auth\"").text("starts with /, no control characters, ; or space"),
    dflt("credentials.cookie_secure", "true").floor(Floor::SafeDefault(Relax::False, "refresh cookie에 Secure 속성이 붙지 않음")),
    dflt("credentials.cookie_same_site", "\"None\"").text("None, Lax or Strict; None requires cookie_secure"),
    dflt("credentials.password_min_chars", "8").text("at least 1"),
    dflt("credentials.password_max_chars", "128").text("at least password_min_chars"),
    dflt("credentials.name_min_chars", "2").text("at least 1"),
    dflt("credentials.name_max_chars", "10").text("at least name_min_chars"),
    opt_section("credentials.favorites").keys(&["resource!", "user_field!", "value_field!", "time_fields", "min"]),
    opt_section("credentials.mail").keys(&["integration!", "verified_field!", "updated_field?"]),
    dflt("credentials.mail.code_ttl_secs", "300").text("at least 1"),
    dflt("credentials.mail.reset_ttl_secs", "600").text("at least 1"),
    dflt("credentials.mail.max_attempts", "5").text("at least 1"),
    // --- accounts (the built-in account provider, PostgreSQL only; independent of `credentials`) ---------------------
    opt("accounts.default_role").text("requires accounts.actor_fields.role, and the reverse"),
    dflt("accounts.signup", "\"closed\"").text(
        "open or closed; open lets anyone register an account and is a deliberate product choice, not a safety downgrade, so it is not reported as one",
    ),
    section("accounts.actor_fields").keys(&["email?", "display_name?", "role?", "email_verified?"]),
    section("accounts.password").floor(Floor::Hard("min_chars is at least 8")),
    dflt("accounts.password.min_chars", "8").text("at least 8"),
    dflt("accounts.password.max_chars", "128").text("at least min_chars, at most 1024"),
    section("accounts.name"),
    dflt("accounts.name.min_chars", "2").text("at least 1"),
    dflt("accounts.name.max_chars", "50").text("at least min_chars, at most 200"),
    section("accounts.session"),
    dflt("accounts.session.mode", "\"token\"").text(
        "token or cookie; cookie is an explicit opt-in to an opaque server-session cookie that authenticates service requests directly, and then signing_key_file, kid and access_ttl_secs must be absent (no access token is issued)",
    ),
    dflt("accounts.session.access_ttl_secs", "900").text("1 to 900; token mode only, refused in cookie mode"),
    dflt("accounts.session.refresh_idle_secs", "604800").text("at least 60; not above refresh_absolute_secs"),
    dflt("accounts.session.refresh_absolute_secs", "2592000").text("at least refresh_idle_secs, at most 365 days"),
    section("accounts.session.cookie"),
    dflt("accounts.session.cookie.name", "\"refresh_token\"").text("default __Host-aip_session in cookie mode (aip_session when secure is off); ASCII letters, digits, _ and -"),
    dflt("accounts.session.cookie.path", "\"/auth\"").text("default / in cookie mode, where nothing else is accepted; starts with /, no control characters, ; or space"),
    dflt("accounts.session.cookie.secure", "true")
        .text("false is accepted only together with insecure_loopback_test")
        .floor(Floor::SafeDefault(Relax::False, "refresh cookie에 Secure 속성이 붙지 않음(loopback 시험 전용)")),
    dflt("accounts.session.cookie.insecure_loopback_test", "false")
        .text("only meaningful with secure=false")
        .floor(Floor::SafeDefault(Relax::True, "Secure 없는 cookie를 허용하는 loopback 시험 표시가 켜짐")),
    dflt("accounts.session.cookie.same_site", "\"Lax\"")
        .text("None, Lax or Strict; None requires secure")
        .floor(Floor::SafeDefault(Relax::Is("None"), "SameSite=None: 기본 Lax보다 cross-site 전송 제한이 느슨함(Secure 필요)")),
    opt_section("accounts.mail").keys(&[
        "integration!",
        "code_ttl_secs",
        "reset_ttl_secs",
        "max_attempts",
        "resend_interval_secs",
        "recovery_max_failures",
        "recovery_window_secs",
    ]),
    section("accounts.api_keys"),
    dflt("accounts.api_keys.enabled", "false").floor(Floor::SafeDefault(Relax::True, "API key bearer 인증이 켜짐(기본은 꺼짐)")),
    dflt("accounts.api_keys.max_lifetime_days", "365").range(1, 3650),
    section("accounts.login_lockout"),
    dflt("accounts.login_lockout.max_failures", "10").range(1, 1000),
    dflt("accounts.login_lockout.lock_secs", "300").range(1, 86_400),
    section("accounts.rate_limit"),
    dflt("accounts.rate_limit.global_per_minute", "600").range(1, 1_000_000),
    dflt("accounts.rate_limit.per_email_per_minute", "10").range(1, 10_000),
    // --- workers ---------------------------------------------------------------------------------------------------
    // `workers.resource_limits` and `workers.cgroup_root` are given together or not at all.
    dflt("workers.enable_writes", "false"),
    dflt("workers.enable_file_uploads", "false"),
    list("workers.integrations"),
    element("workers.integrations[]").keys(&[
        "name!",
        "url!",
        "method!",
        "timeout_ms!",
        "max_request_bytes!",
        "max_response_bytes!",
        "query_params",
        "dns_refresh_seconds",
        "user_oauth?",
    ]),
    opt_section("workers.integrations[].secret_header_env").keys(&["name!", "env!"]),
    opt_section("workers.integrations[].secret_query_env").keys(&["name!", "env!"]),
    dflt("workers.integrations[].allow_loopback", "false").floor(SSRF_LOOPBACK),
    dflt("workers.integrations[].allow_private_networks", "false").floor(SSRF_PRIVATE),
    opt_section("workers.integrations[].circuit_breaker").keys(&["failure_threshold!", "open_ms!"]),
    opt_section("workers.integrations[].rate_limit").keys(&["limit!", "window_ms!", "burst?", "burst_window_ms?"]),
    opt_section("workers.integrations[].principal_rate_limit").keys(&["limit!", "window_ms!", "burst?", "burst_window_ms?"]),
    Entry::new("workers.integrations[].retry", Kind::Section, Omitted::Off, NullRule::Refused, Merge::PerKey),
    Entry::new("workers.integrations[].retry.statuses", Kind::List, Omitted::Required, NullRule::Refused, Merge::Replace).text("1..32 distinct 400..599"),
    dflt("workers.integrations[].retry.honor_retry_after", "false"),
    opt_section("workers.integrations[].oauth2").keys(&["token_url!", "client_id_env!", "client_secret_env!", "scope?", "auth_method"]),
    opt_section("workers.integrations[].status_lookup").keys(&[
        "endpoint!",
        "key_param!",
        "applied_statuses",
        "applied_json_pointer?",
        "applied_values",
        "not_applied_statuses",
    ]),
    opt_section("workers.integrations[].stream").keys(&["format!", "max_frame_bytes!", "max_frames!", "timeout_ms!"]),
    list("workers.outbound_webhooks"),
    element("workers.outbound_webhooks[]").keys(&["name!", "signing_secret_env!", "previous_signing_secret_envs", "timeout_ms", "max_request_bytes"]),
    dflt("workers.outbound_webhooks[].allow_loopback", "false").floor(SSRF_LOOPBACK),
    list("workers.models"),
    element("workers.models[]").keys(&[
        "name!",
        "integration!",
        "provider_model!",
        "max_input_bytes!",
        "max_output_tokens!",
        "allow_system_messages",
    ]),
    opt_section("workers.models[].budget").keys(&["tokens!", "window_seconds!"]),
    opt("workers.runtime_executable"),
    list("workers.read_only_paths"),
    map("workers.environment", Omitted::Empty, NullRule::Refused).text("at most 32 entries, valid names, values up to 8192 bytes"),
    dflt("workers.isolation", "\"auto\"")
        .text("auto, mac_net_deny, mac_sandbox or linux_bubblewrap")
        .floor(Floor::Hard("no value turns worker isolation off")),
    opt("workers.cgroup_root").text("absolute path; requires workers.resource_limits"),
    opt_section("workers.resource_limits").keys(&["memory_bytes!", "pids_max!", "cpu_quota_micros!", "cpu_period_micros!"]),
    opt_section("workers.mongo").keys(&["uri_env!", "database!", "max_pool_size", "timeout_ms", "write_collections", "ensure_indexes"]),
    opt_section("workers.redis").keys(&["uri_env!", "prefixes!", "timeout_ms", "max_in_flight", "tls_ca_file?"]),
    // --- mounts and REST aliases -----------------------------------------------------------------------------------
    element("static_mounts[]").keys(&["prefix!", "directory!", "timeout_ms", "max_lifetime_ms", "access"]),
    element("file_mounts[]").keys(&["prefix!", "bucket!"]),
    element("rest_routes[]"),
    variant("rest_routes[]<read>").keys(&["path!", "operation!"]),
    variant("rest_routes[]<apply>").keys(&["path!", "transition!"]),
    variant("rest_routes[]<create>").keys(&["path!", "resource!"]),
    // --- objects ---------------------------------------------------------------------------------------------------
    variant("objects<local>").keys(&["directory!"]),
    dflt("objects<local>.max_bytes", "5368709120").text("at least 1"),
    dflt("objects<local>.max_total_bytes", "10737418240").text("at least 1; per owner"),
    dflt("objects<local>.max_objects", "1000").text("at least 1; per owner"),
    variant("objects<s3>").keys(&["endpoint!", "bucket!", "region!", "access_key_env!", "secret_key_env!", "session_token_env?", "ca_file?"]),
    dflt("objects<s3>.max_total_bytes", "10737418240").text("1..=i64::MAX; per owner"),
    dflt("objects<s3>.max_objects", "1000").range(1, 100_000),
    opt("objects<s3>.scan_interval_secs").range(60, 604_800),
    dflt("objects<s3>.scan_page_keys", "250").range(1, 1000),
    dflt("objects<s3>.scan_max_pages_per_tick", "4").range(1, 100),
    dflt("objects<s3>.scan_lease_secs", "300").range(1, 86_400),
    variant("objects<gcs_hmac>").keys(&["bucket!", "access_key_env!", "secret_key_env!"]),
    dflt("objects<gcs_hmac>.max_total_bytes", "10737418240").text("1..=i64::MAX; per owner"),
    dflt("objects<gcs_hmac>.max_objects", "1000").range(1, 100_000),
    opt("objects<gcs_hmac>.scan_interval_secs").range(60, 604_800),
    dflt("objects<gcs_hmac>.scan_page_keys", "250").range(1, 1000),
    dflt("objects<gcs_hmac>.scan_max_pages_per_tick", "4").range(1, 100),
    dflt("objects<gcs_hmac>.scan_lease_secs", "300").range(1, 86_400),
    // --- brokers ---------------------------------------------------------------------------------------------------
    list("broker.providers"),
    element("broker.providers[]"),
    variant("broker.providers[]<kafka>").keys(&["name!", "bootstrap_servers!", "timeout_ms"]),
    req_variant("broker.providers[]<kafka>.security"),
    variant("broker.providers[]<kafka>.security<tls>").keys(&["ca_location?"]),
    variant("broker.providers[]<kafka>.security<sasl_tls>").keys(&["mechanism!", "username!", "password_env!", "ca_location?"]),
    variant("broker.providers[]<kafka>.security<plaintext>"),
    dflt("broker.providers[]<kafka>.security<plaintext>.allow_insecure_transport", "false").floor(INSECURE_TRANSPORT),
    dflt("broker.providers[]<kafka>.allow_private_networks", "false").floor(SSRF_PRIVATE),
    variant("broker.providers[]<rabbit_mq>").keys(&["name!", "uri_env!", "timeout_ms"]),
    dflt("broker.providers[]<rabbit_mq>.allow_private_networks", "false").floor(SSRF_PRIVATE),
    dflt("broker.providers[]<rabbit_mq>.allow_insecure_transport", "false").floor(INSECURE_TRANSPORT),
    list("broker.outbound"),
    element("broker.outbound[]").keys(&["owner!", "queue!"]),
    req_variant("broker.outbound[].destination"),
    variant("broker.outbound[].destination<kafka>").keys(&["provider!", "topic!"]),
    variant("broker.outbound[].destination<rabbit_mq>").keys(&["provider!", "exchange!", "routing_key!"]),
    list("broker.inbound"),
    element("broker.inbound[]").keys(&["provider!", "owner!", "queue!", "max_deliveries", "ttl_ms"]),
    req_variant("broker.inbound[].source"),
    variant("broker.inbound[].source<kafka>").keys(&["topic!", "group_id!", "dead_letter_topic!"]),
    variant("broker.inbound[].source<rabbit_mq>").keys(&["queue_name!", "dead_letter_exchange!", "dead_letter_routing_key!"]),
    dflt("broker.lease_ms", "15000"),
    dflt("broker.poll_ms", "250"),
    // --- secrets, rate policies, RAG, encryption -------------------------------------------------------------------
    req_section("secrets.provider").keys(&["kind!", "addr!", "mount", "namespace?", "timeout_ms", "ca_file?", "token_env?", "token_file?"]),
    map("secrets.map", Omitted::Required, NullRule::Refused),
    opt_section("secrets.refresh").keys(&["interval_seconds!", "max_stale_seconds!"]),
    element("rate_policies[]").keys(&["name!", "scope!", "routes!", "actions", "unit", "limit!", "window_ms!"]),
    dflt("rag.client_index", "false").text("requires max_owner_chunks on every corpus"),
    Entry::new("rag.corpora", Kind::List, Omitted::Required, NullRule::Refused, Merge::Replace),
    element("rag.corpora[]").keys(&[
        "name!",
        "embedding_provider!",
        "answer_provider?",
        "dimensions!",
        "chunk_chars!",
        "overlap_chars",
        "max_document_bytes!",
        "max_document_chunks!",
        "max_corpus_chunks!",
        "max_owner_chunks?",
        "max_top_k!",
        "max_context_chars!",
        "max_prompt_tokens!",
        "max_answer_tokens!",
        "timeout_ms!",
    ]),
    list("rag.embedding_providers"),
    element("rag.embedding_providers[]").keys(&["name!", "endpoint!", "model!", "api_key_env!", "timeout_ms", "max_batch_items", "max_in_flight"]),
    list("rag.answer_providers"),
    element("rag.answer_providers[]").keys(&["name!", "endpoint!", "model!", "api_key_env!", "timeout_ms", "max_in_flight"]),
    variant("encryption<env>").keys(&["name!", "active!"]),
    variant("encryption<file>").keys(&["path!", "active!"]),
    variant("encryption<spec>").keys(&["spec!", "active!"]),
    // --- triggers and job policy -----------------------------------------------------------------------------------
    element("schedules[]").keys(&[
        "name!",
        "operation!",
        "cron!",
        "timezone",
        "input?",
        "principal!",
        "tenant?",
        "misfire_grace_ms",
        "catch_up_limit",
    ]),
    element("webhooks[]").keys(&["name!", "path!", "operation!", "principal!", "tenant?", "secret_env!", "previous_secret_envs", "max_body_bytes"]),
    req_variant("webhooks[].signature"),
    variant("webhooks[].signature<hmac-sha256>").keys(&["header!", "prefix", "base64"]),
    variant("webhooks[].signature<stripe>").keys(&["tolerance_seconds"]),
    variant("webhooks[].signature<standard-webhooks>").keys(&["tolerance_seconds"]),
    element("outbox_handlers[]").keys(&["topic!", "operation!", "principal!", "tenant?"]),
    element("message_handlers[]").keys(&["queue!", "operation!", "principal!", "tenant?", "owner?"]),
    // `job_policies[]` is an untagged enum (one operation or a group); serde cannot list its keys, so the key names are
    // pinned here (including the explicitly described nested backoff key); `tests::completeness` asserts it is still undiscoverable.
    element("job_policies[]").keys(&["operation", "operations", "max_attempts", "retry_uncaught_errors", "backoff"]),
    section("job_policies[].backoff").keys(&["initial_ms", "max_ms", "multiplier", "jitter"]),
    dflt("job_policies[].backoff.initial_ms", "1000").range(100, 60_000),
    dflt("job_policies[].backoff.max_ms", "30000").range(100, 3_600_000),
    dflt("job_policies[].backoff.multiplier", "2").range(1, 4),
    dflt("job_policies[].backoff.jitter", "none").text("none or full"),
    // --- file policies and scanning --------------------------------------------------------------------------------
    element("file_policies[]").keys(&["bucket!", "max_bytes?"]),
    Entry::new("file_policies[].types", Kind::List, Omitted::Required, NullRule::Refused, Merge::Replace),
    element("file_policies[].types[]").keys(&["media_type!", "extensions!"]),
    section("file_policies[].archive").keys(&["max_entries", "max_expanded_bytes", "max_ratio", "allow_nested"]),
    req_variant("file_scan.scanner"),
    variant("file_scan.scanner<clamd>").keys(&["address!", "timeout_ms"]),
    dflt("file_scan.scanner<clamd>.allow_loopback", "false").floor(SSRF_LOOPBACK),
    dflt("file_scan.scanner<clamd>.allow_private_networks", "false").floor(SSRF_PRIVATE),
    // --- user OAuth ------------------------------------------------------------------------------------------------
    list("user_oauth.previous_keys"),
    element("user_oauth.previous_keys[]").keys(&["encryption_key_env!", "key_id!", "key_version!"]),
    Entry::new("user_oauth.providers", Kind::List, Omitted::Required, NullRule::Refused, Merge::Replace),
    element("user_oauth.providers[]").keys(&[
        "name!",
        "authorize_url!",
        "token_url!",
        "revoke_url?",
        "client_id_env!",
        "client_secret_env!",
        "scopes",
        "redirect_uri!",
        "auth_method",
        "timeout_ms",
        "flow_ttl_seconds",
        "dns_refresh_seconds",
    ]),
    dflt("user_oauth.providers[].allow_loopback", "false").floor(SSRF_LOOPBACK),
    dflt("user_oauth.providers[].allow_private_networks", "false").floor(SSRF_PRIVATE),
    opt_section("user_oauth.providers[].id_token").keys(&["issuer!", "jwks_url!", "algorithms", "leeway_seconds", "max_age_seconds"]),
    // --- privacy ---------------------------------------------------------------------------------------------------
    opt_section("privacy.verification").keys(&["purposes!", "min_response_ms"]),
    opt_section("privacy.verification.delivery").keys(&["url!", "secret_env!", "timeout_ms", "max_attempts"]),
    opt_section("privacy.consent").keys(&["purposes!"]),
    opt_section("privacy.export").keys(&["ttl_secs"]),
    list("privacy.export.reads"),
    element("privacy.export.reads[]").keys(&["name!", "query!?"]),
    opt_section("privacy.erase"),
    list("privacy.erase.resources"),
    element("privacy.erase.resources[]").keys(&["resource!", "owner_field!", "disposition!", "anonymize"]),
    // --- tenancy, rollout, metrics, otlp, compatibility ------------------------------------------------------------
    req_section("tenancy.membership").keys(&["resource!", "actor!", "tenant!", "active!"]),
    map("otlp.headers", Omitted::Empty, NullRule::Refused).text("no credential-looking header names"),
    map("otlp.header_envs", Omitted::Empty, NullRule::Refused),
    dflt("rollout.refresh_secs", "5").range(1, 300),
    dflt("rollout.max_staleness_secs", "30").text("at least twice refresh_secs, at most 3600"),
];

// ------------------------------------------------------------------------------------------------------------------
// Lookup helpers

#[cfg(test)]
pub(crate) fn entry(key: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|entry| entry.key == key)
}

/// The path of the container of `key`: `a.b` → `a`, `a[]` → `a`, `a<v>` → `a`, `a[].b` → `a[]`.
#[cfg(test)]
pub(crate) fn parent(key: &str) -> Option<&str> {
    if let Some(stripped) = key.strip_suffix("[]") {
        return Some(stripped);
    }
    if key.ends_with('>') {
        return key.rfind('<').map(|at| &key[..at]);
    }
    key.rfind('.').map(|at| &key[..at])
}

/// A frozen name without its `!` / `?` marker.
#[cfg(test)]
pub(crate) fn bare(name: &str) -> &str {
    name.trim_end_matches(['!', '?'])
}

// ------------------------------------------------------------------------------------------------------------------
// Labels shared by the report and the documentation table

fn omitted_label(omitted: Omitted) -> &'static str {
    match omitted {
        Omitted::Default(_) => "default",
        Omitted::Off => "off",
        Omitted::Unset => "unset",
        Omitted::Empty => "empty",
        Omitted::Required => "required",
        Omitted::NotApplicable => "n/a",
    }
}

fn null_label(null: NullRule) -> &'static str {
    match null {
        NullRule::Refused => "refused",
        NullRule::SameAsOmitted => "same-as-omitted",
        NullRule::DisablesDefault => "disables-default",
    }
}

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Scalar => "scalar",
        Kind::Section => "section",
        Kind::List => "list",
        Kind::Map => "map",
        Kind::Variant => "variant",
        Kind::Element => "element",
    }
}

fn merge_label(merge: Merge) -> &'static str {
    match merge {
        Merge::Leaf => "leaf",
        Merge::PerKey => "per-key",
        Merge::Replace => "replace",
        Merge::Variant => "variant",
    }
}

// ------------------------------------------------------------------------------------------------------------------
// Raw document access (presence only; a value is never copied out)

#[derive(Clone, Copy)]
enum Seg<'a> {
    Key(&'a str),
    Elem,
    Tag(&'a str),
}

fn segments(key: &str) -> Vec<Seg<'_>> {
    let mut out = Vec::new();
    let mut rest = key;
    while !rest.is_empty() {
        if let Some(next) = rest.strip_prefix("[]") {
            out.push(Seg::Elem);
            rest = next;
        } else if let Some(next) = rest.strip_prefix('<') {
            let end = next.find('>').unwrap_or(next.len());
            out.push(Seg::Tag(&next[..end]));
            rest = next.get(end + 1..).unwrap_or("");
        } else {
            let rest_trimmed = rest.strip_prefix('.').unwrap_or(rest);
            let end = rest_trimmed.find(['.', '[', '<']).unwrap_or(rest_trimmed.len());
            out.push(Seg::Key(&rest_trimmed[..end]));
            rest = &rest_trimmed[end..];
        }
    }
    out
}

/// Every place in `raw` that `key` addresses, as a concrete path with list ordinals and the value found there. A `null`
/// or missing intermediate object addresses nothing. Variants match by their `kind`.
fn resolve<'a>(raw: &'a Value, key: &str) -> Vec<(String, &'a Value)> {
    let mut found = vec![(String::new(), raw)];
    for segment in segments(key) {
        let mut next = Vec::new();
        for (path, value) in found {
            match segment {
                Seg::Key(name) => {
                    if let Some(child) = value.get(name) {
                        next.push((if path.is_empty() { name.to_owned() } else { format!("{path}.{name}") }, child));
                    }
                }
                Seg::Elem => {
                    for (index, child) in value.as_array().into_iter().flatten().enumerate() {
                        next.push((format!("{path}[{index}]"), child));
                    }
                }
                Seg::Tag(kind) => {
                    if value.get("kind").and_then(Value::as_str) == Some(kind) {
                        next.push((path, value));
                    }
                }
            }
        }
        found = next;
    }
    found
}

fn lookup<'a>(raw: &'a Value, key: &str) -> Option<&'a Value> {
    resolve(raw, key).into_iter().next().map(|(_, value)| value)
}

fn given(raw: &Value, key: &str) -> &'static str {
    match lookup(raw, key) {
        None => "omitted",
        Some(Value::Null) => "null",
        Some(_) => "value",
    }
}

// ------------------------------------------------------------------------------------------------------------------
// The report

/// Derived values of the effective report and the keys they are computed from. The values themselves stay in the
/// existing `derived` section; this only names their inputs so a reader can tell "override" from "derived".
const DERIVED: &[(&str, &[&str])] = &[
    ("realtime_slots", &["limits.connections", "realtime.enabled", "realtime.max_connections"]),
    ("job_slots", &["limits.jobs", "job_pools"]),
    ("job_pool_count", &["job_pools"]),
    ("job_pool_mode", &["job_pools"]),
];

/// Safe, static interpretation of one service configuration document. Never fails: a document the typed loader accepted
/// is valid JSON, and anything else reports itself as unavailable.
pub(super) fn report(original: &str) -> Value {
    let Ok(raw) = serde_json::from_str::<Value>(original) else {
        return json!({"schema":"aip-config-interpretation/1","status":"unavailable"});
    };
    let mut keys = Map::new();
    let mut disabled = Vec::new();
    for entry in ENTRIES {
        let concrete = !entry.key.contains(['[', '<']);
        let presence = if concrete { given(&raw, entry.key) } else { "omitted" };
        // Top-level keys are always listed; a nested key only when the document wrote it (its default is already in
        // `fields` with source `default`).
        if concrete && (!entry.key.contains('.') || presence != "omitted") {
            let mut item = json!({
                "kind": kind_label(entry.kind),
                "given": presence,
                "valueSource": if presence == "omitted" { "default" } else { "override" },
                "omitted": omitted_label(entry.omitted),
                "null": null_label(entry.null),
                "merge": merge_label(entry.merge),
            });
            if let Omitted::Default(text) = entry.omitted {
                item["default"] = json!(text);
            }
            if let Floor::SafeDefault(relax, _) = entry.floor
                && lookup(&raw, entry.key).is_some_and(|value| relax.matches(value))
            {
                item["safetyDefaultDisabled"] = json!(true);
            }
            keys.insert(entry.key.to_owned(), item);
        }
        if let Floor::SafeDefault(relax, meaning) = entry.floor {
            for (at, value) in resolve(&raw, entry.key) {
                if relax.matches(value) {
                    disabled.push(json!({"key":entry.key,"at":at,"how":relax.how(),"status":"safe default disabled","meaning":meaning}));
                }
            }
        }
    }
    let derived: Map<String, Value> =
        DERIVED.iter().map(|(name, inputs)| ((*name).to_owned(), json!({"valueSource":"derived","inputs":inputs}))).collect();
    json!({
        "schema": "aip-config-interpretation/1",
        "scope": "static-config-only",
        "registryKeys": ENTRIES.len(),
        "keys": keys,
        "derived": derived,
        "safetyDefaultsDisabled": disabled,
    })
}

// ------------------------------------------------------------------------------------------------------------------
// Documentation table (kept in sync with product/CONFIG-INTERPRETATION.md by `tests::documentation_matches_registry`)

#[cfg(test)]
fn bounds_text(bounds: Bounds) -> String {
    match bounds {
        Bounds::None => String::new(),
        Bounds::Range(min, max) => format!("{min}..={max}"),
        Bounds::Text(text) => text.to_owned(),
    }
}

#[cfg(test)]
fn floor_text(floor: Floor) -> String {
    match floor {
        Floor::None => String::new(),
        Floor::Hard(text) => format!("하한: {text}"),
        Floor::SafeDefault(relax, meaning) => format!("안전 기본값 해제({}): {meaning}", relax.how()),
    }
}

#[cfg(test)]
fn cell(text: &str) -> String {
    text.replace('|', "\\|")
}

/// The Markdown table of the whole registry, one row per entry.
#[cfg(test)]
pub(crate) fn markdown_table() -> String {
    let mut out =
        String::from("| 키 | 생략 | `null` | 병합 | 범위 | 안전장치 | 이름만 고정한 하위 키 |\n| --- | --- | --- | --- | --- | --- | --- |\n");
    for entry in ENTRIES {
        let omitted = match entry.omitted {
            Omitted::Default(text) => format!("default `{}`", cell(text)),
            other => omitted_label(other).to_owned(),
        };
        let keys = entry.keys.iter().map(|name| format!("`{name}`")).collect::<Vec<_>>().join(" ");
        out.push_str(&format!(
            "| `{}` | {} | {} | {} | {} | {} | {} |\n",
            cell(entry.key),
            omitted,
            null_label(entry.null),
            merge_label(entry.merge),
            cell(&bounds_text(entry.bounds)),
            cell(&floor_text(entry.floor)),
            keys
        ));
    }
    out
}

#[cfg(test)]
mod tests;
