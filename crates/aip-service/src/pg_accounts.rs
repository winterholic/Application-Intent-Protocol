//! The built-in account provider of a PostgreSQL deployment: `/auth/signup`, `login`, `reissue`, `logout`, the mailbox routes and the
//! API-key bearer, served by the service itself when the `accounts` section of the service configuration is present.
//!
//! Every credential ends up as the same thing an external identity provider's token ends up as: a principal bound to
//! `(auth.issuer, subject)` in `aip_principals`, resolved by the unchanged `aip_auth::AuthenticatorImpl`. Signup creates the actor row
//! (or the managed actor) and that binding in one transaction; the access token is an RS256 `at+jwt` of at most 900 seconds signed with
//! `signing_key_file` whose public key is in `auth.jwks`; the refresh token is a rotating HttpOnly cookie whose family is revoked on
//! reuse. Nothing in a request names an actor, role or owner: the subject is the account row the service itself looked up or created,
//! and a body that carries an unknown key is refused.
//!
//! The reply bodies, status codes, error codes and `Set-Cookie` shape of every route are those of the MySQL compatibility adapter
//! (`mysql_auth`), so one client serves both. Differences are additive: `signup` needs `accounts.signup = "open"`, and the mailbox routes
//! also answer callers without a session (password recovery), see `send_email_code`.
use crate::accounts_config::{AccountsConfig, SessionMode, Signup};
use crate::accounts_limit::AuthLimits;
use crate::diagnostics::error;
use aip_auth::issuer::LocalIssuer;
use aip_auth::{AuthenticatorImpl, VerifiedClaims};
use aip_migrate::pg_auth::{self, Account, Consume, Issued, PgAuthStore, Purpose, Verdict};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use spike_v2_read::id_wire::IdWire;
use spike_v2_read::sqlgen::{self, Dialect};
use spike_v6_transport::auth::{AuthError as TransportError, Authenticator, DurablePrincipal, Session};
use spike_v6_transport::credential_auth::{AuthReply, AuthRequest, CredentialAuth};
use spike_v6_transport::pool::{ConnectionPool, PooledConnection};
use spike_v6_transport::session_cookie::BEARER_PREFIX as SESSION_BEARER;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;
use tokio_postgres::Transaction;

type Future<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// Hashing is deliberately expensive, so unbounded concurrency is a way to exhaust the host. Requests beyond the bound wait a few
/// seconds and are then told to come back.
const MAX_CONCURRENT_HASHING: usize = 4;
const HASH_QUEUE: Duration = Duration::from_secs(5);
const DB_TIMEOUT: Duration = Duration::from_secs(5);
/// Recovery mail of the session-less routes is sent after the answer; at most this many deliveries are in flight, the rest are skipped
/// (the per-address and global limits already bound how many requests get here).
const MAX_MAIL_TASKS: usize = 32;
/// About one login or reissue in this many clears ended sessions and spent challenges, a few hundred rows at a time. A replayed refresh
/// token is only recognised while its session row exists, so ended sessions are kept this long first.
const PURGE_ODDS: u128 = 32;
const PURGE_GRACE_SECS: i64 = 7 * 86_400;
const PURGE_BATCH: i64 = 200;
/// A subject no account has: the work of a lookup that found nothing is the work of one that found something.
const NO_SUBJECT: &str = "-";
/// A session of an API key is only a horizon for the request: the key row is re-read at every use.
const KEY_SESSION_SECS: i64 = 900;
/// argon2id, 19 MiB, 2 passes, 1 lane: the OWASP minimum for argon2id. A stored hash keeps the parameters it was made with and is
/// replaced at the next good login when they are weaker than these.
const ARGON_MEMORY_KIB: u32 = 19 * 1024;
const ARGON_PASSES: u32 = 2;
const ARGON_LANES: u32 = 1;

fn argon() -> Argon2<'static> {
    let params = Params::new(ARGON_MEMORY_KIB, ARGON_PASSES, ARGON_LANES, None).unwrap_or_default();
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

/// A PHC-format argon2id hash with a fresh random salt. CPU and memory heavy: call it from a blocking thread.
pub(crate) fn hash_password_blocking(password: &str) -> Result<String, ()> {
    let salt = SaltString::encode_b64(uuid::Uuid::new_v4().as_bytes()).map_err(|_| ())?;
    argon().hash_password(password.as_bytes(), &salt).map(|hash| hash.to_string()).map_err(|_| ())
}

/// `(password matches, stored parameters are weaker than today's)`.
fn verify_password_blocking(hash: &str, password: &str) -> (bool, bool) {
    let Ok(parsed) = PasswordHash::new(hash) else { return (false, false) };
    let ok = argon().verify_password(password.as_bytes(), &parsed).is_ok();
    let current = Params::new(ARGON_MEMORY_KIB, ARGON_PASSES, ARGON_LANES, None).ok();
    let stored = Params::try_from(&parsed).ok();
    let weaker = match (stored, current) {
        (Some(stored), Some(current)) => {
            parsed.algorithm.as_str() != "argon2id"
                || stored.m_cost() < current.m_cost()
                || stored.t_cost() < current.t_cost()
                || stored.p_cost() < current.p_cost()
        }
        _ => true,
    };
    (ok, ok && weaker)
}

#[derive(Debug)]
enum Fail {
    Status(u16, &'static str, &'static str),
}

impl From<Fail> for AuthReply {
    fn from(Fail::Status(status, code, reason): Fail) -> Self {
        AuthReply::fail(status, code, reason)
    }
}

type Outcome<T> = Result<T, Fail>;

fn db<T>(_: T) -> Fail {
    Fail::Status(503, "WIRE.DB_UNAVAILABLE", "database_unavailable")
}

fn bad(reason: &'static str) -> Fail {
    Fail::Status(422, "WIRE.BAD_VALUE", reason)
}

fn invalid_credentials() -> Fail {
    Fail::Status(401, "WIRE.UNAUTHENTICATED", "invalid_credentials")
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// An address the provider accepts: a local part of letters, digits and `._%+-` (no leading, trailing or doubled dot), and a domain of
/// at least two ASCII labels (letters, digits, inner hyphens; an internationalised name must be given in its `xn--` form) whose last
/// label is not all digits. Stricter than RFC 5322 on purpose: what is stored is what a mail provider and a template can carry.
pub(crate) fn valid_email(email: &str) -> bool {
    if email.len() < 3 || email.len() > 255 {
        return false;
    }
    let Some((local, domain)) = email.split_once('@') else { return false };
    let local_ok = !local.is_empty()
        && local.len() <= 64
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && local.bytes().all(|b| b.is_ascii_alphanumeric() || b"._%+-".contains(&b));
    let labels: Vec<&str> = domain.split('.').collect();
    let label_ok = |label: &&str| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    local_ok
        && labels.len() >= 2
        && labels.iter().all(label_ok)
        && labels.last().is_some_and(|tld| tld.len() >= 2 && !tld.bytes().all(|b| b.is_ascii_digit()))
}

/// How accounts become actors: the provider writes exactly the columns `accounts.actor_fields` names, or only an id for a managed actor.
pub(crate) struct ActorSetup {
    schema: String,
    managed: bool,
    uuid: bool,
    id_wire: IdWire,
    table: String,
    email: Option<String>,
    name: Option<String>,
    role: Option<String>,
    verified: Option<String>,
    default_role: Option<String>,
    pub(crate) takes_name: bool,
}

pub(crate) enum CreateFail {
    Duplicate,
    Invalid,
    Database,
}

impl ActorSetup {
    pub(crate) fn build(config: &AccountsConfig, facts: &Value, schema: &str, id_wire: IdWire) -> Result<Self, Value> {
        let bad_config = |message: &str| error("ACCOUNTS_CONFIG", message);
        if facts["actor"] != config.actor.as_str() {
            return Err(bad_config("accounts.actor는 정의의 actor여야 함"));
        }
        if !facts["externalStorage"].is_null() {
            return Err(error("ACCOUNTS_UNSUPPORTED", "accounts는 external storage 배포를 아직 지원하지 않음: actor 행을 AIP가 만들 수 없음"));
        }
        let managed = facts["actorMode"] == "principal";
        let uuid = spike_v2_read::id_wire::id_kind(facts, &config.actor) == "uuid";
        let fields = &config.actor_fields;
        let mapped = [fields.email.as_deref(), fields.display_name.as_deref(), fields.role.as_deref(), fields.email_verified.as_deref()];
        if managed {
            if mapped.iter().any(Option::is_some) {
                return Err(bad_config("managed principal 배포에는 accounts.actor_fields가 없어야 함"));
            }
            return Ok(Self {
                schema: schema.to_owned(),
                managed,
                uuid,
                id_wire,
                table: String::new(),
                email: None,
                name: None,
                role: None,
                verified: None,
                default_role: None,
                takes_name: false,
            });
        }
        let resource = &facts["resources"][config.actor.as_str()];
        let declared = resource["fields"].as_object().ok_or_else(|| bad_config("actor resource를 정의에서 찾지 못함"))?;
        let column = |field: &Option<String>, allowed: &[&str]| -> Result<Option<String>, Value> {
            let Some(field) = field else { return Ok(None) };
            let ty = declared
                .get(field)
                .and_then(|f| f["ty"].as_str())
                .ok_or_else(|| bad_config("accounts.actor_fields가 actor resource에 없는 필드를 가리킴"))?;
            let base = ty.trim_end_matches('?');
            if !(allowed.contains(&base) || (allowed.contains(&"Enum") && base.starts_with("Enum<"))) || declared[field].get("encrypted").is_some() {
                return Err(bad_config(
                    "accounts.actor_fields 필드의 타입이 용도와 맞지 않음(email·display_name·role은 Text/Email/Enum, email_verified는 Bool, 암호화 필드 불가)",
                ));
            }
            Ok(sqlgen::column(facts, &config.actor, field).map(|raw| Dialect::Postgres.ident(&raw)))
        };
        let email = column(&fields.email, &["Text", "Email"])?;
        let name = column(&fields.display_name, &["Text"])?;
        let role = column(&fields.role, &["Text", "Enum"])?;
        let verified = column(&fields.email_verified, &["Bool"])?;
        if let (Some(field), Some(default_role)) = (&fields.role, &config.default_role) {
            let ty = declared[field.as_str()]["ty"].as_str().unwrap_or("").trim_end_matches('?');
            if let Some(name) = ty.strip_prefix("Enum<").and_then(|rest| rest.strip_suffix('>'))
                && !facts["enums"][name].as_array().is_some_and(|members| members.iter().any(|member| member == default_role.as_str()))
            {
                return Err(bad_config("accounts.default_role이 role 필드의 enum 값이 아님"));
            }
        }
        // The provider writes no value the definition did not name, so a required field it cannot fill would fail at the first signup.
        for (field, declaration) in declared {
            let optional = declaration["ty"].as_str().is_some_and(|ty| ty.ends_with('?'));
            if field != "id" && !optional && !mapped.contains(&Some(field.as_str())) {
                return Err(bad_config(&format!(
                    "actor resource의 필수 필드 `{field}`를 accounts.actor_fields로 채울 수 없음: 선택 필드(?)로 바꾸거나 매핑한다"
                )));
            }
        }
        Ok(Self {
            schema: schema.to_owned(),
            managed,
            uuid,
            id_wire,
            table: Dialect::Postgres.table(&config.actor),
            takes_name: name.is_some(),
            email,
            name,
            role,
            verified,
            default_role: config.default_role.clone(),
        })
    }

    /// The column set to `true` when the mailbox is confirmed, if the actor has one.
    pub(crate) fn verified_sql(&self) -> Option<String> {
        self.verified.as_ref().map(|column| format!("UPDATE {} SET {column} = true WHERE id = ", self.table))
    }

    /// Creates the actor and the `aip_principals` binding inside the caller's transaction; returns nothing the caller did not make.
    /// The handle is the numeric actor id every authenticated session carries (`aip_principals.actor_id`).
    pub(crate) async fn create_actor(&self, tx: &Transaction<'_>, email: &str, name: Option<&str>) -> Result<i64, CreateFail> {
        let handle = if self.managed {
            tx.execute("SELECT pg_advisory_xact_lock(hashtextextended($1, 0::bigint))", &[&format!("aip-accounts-actor:{}", self.schema)])
                .await
                .map_err(|_| CreateFail::Database)?;
            let next: i64 = tx
                .query_one(&format!("SELECT COALESCE(MAX(id), 0) + 1 FROM {}.aip_actors", self.schema), &[])
                .await
                .and_then(|row| row.try_get(0))
                .map_err(|_| CreateFail::Database)?;
            if self.id_wire == IdWire::SafeNumber && next > spike_v2_read::id_wire::MAX_SAFE_ID {
                return Err(CreateFail::Invalid);
            }
            tx.execute(&format!("INSERT INTO {}.aip_actors(id) VALUES($1)", self.schema), &[&next]).await.map_err(|_| CreateFail::Database)?;
            next
        } else {
            let mut columns: Vec<&str> = Vec::new();
            let mut values: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = Vec::new();
            let verified = false;
            if let Some(column) = &self.email {
                columns.push(column);
                values.push(&email);
            }
            if let Some(column) = &self.name {
                columns.push(column);
                values.push(&name);
            }
            if let Some(column) = &self.role {
                columns.push(column);
                values.push(&self.default_role);
            }
            if let Some(column) = &self.verified {
                columns.push(column);
                values.push(&verified);
            }
            let returning = if self.uuid { "id::text" } else { "id" };
            let sql = if columns.is_empty() {
                format!("INSERT INTO {} DEFAULT VALUES RETURNING {returning}", self.table)
            } else {
                let placeholders: Vec<String> = (1..=columns.len()).map(|n| format!("${n}")).collect();
                format!("INSERT INTO {} ({}) VALUES ({}) RETURNING {returning}", self.table, columns.join(", "), placeholders.join(", "))
            };
            let row = tx.query_one(&sql, &values).await.map_err(|error| match error.code().map(|code| code.code()) {
                Some("23505") => CreateFail::Duplicate,
                Some(code) if code.starts_with("23") || code == "22001" => CreateFail::Invalid,
                _ => CreateFail::Database,
            })?;
            if self.uuid {
                let id: String = row.try_get(0).map_err(|_| CreateFail::Database)?;
                tx.query_one(
                    &format!(
                        "INSERT INTO {}.aip_actor_identities(resource_id) VALUES($1::text::uuid) ON CONFLICT(resource_id) DO UPDATE SET resource_id=EXCLUDED.resource_id RETURNING id",
                        self.schema
                    ),
                    &[&id],
                )
                .await
                .and_then(|row| row.try_get::<_, i64>(0))
                .map_err(|_| CreateFail::Database)?
            } else {
                let id: i64 = row.try_get(0).map_err(|_| CreateFail::Database)?;
                if id <= 0 || (self.id_wire == IdWire::SafeNumber && id > spike_v2_read::id_wire::MAX_SAFE_ID) {
                    return Err(CreateFail::Invalid);
                }
                id
            }
        };
        Ok(handle)
    }

    /// `aip service principal bind` for a subject that cannot exist yet, inside the caller's transaction. Unlike that command this never
    /// re-enables a revoked binding: the subject is a fresh account id.
    pub(crate) async fn bind_principal(&self, tx: &Transaction<'_>, issuer: &str, subject: &str, actor: i64) -> Result<(), CreateFail> {
        tx.execute(
            &format!("INSERT INTO {}.aip_principals(issuer,subject,actor_id,enabled,min_iat) VALUES($1,$2,$3,true,0)", self.schema),
            &[&issuer, &subject, &actor],
        )
        .await
        .map(|_| ())
        .map_err(|_| CreateFail::Database)
    }
}

/// Creates the account row, the actor and the binding. Shared by `/auth/signup` and `aip service accounts create`.
pub(crate) async fn create_account(
    tx: &Transaction<'_>,
    store: &PgAuthStore,
    actor: &ActorSetup,
    issuer: &str,
    email: &str,
    name: Option<&str>,
    password_hash: &str,
) -> Result<String, CreateFail> {
    // The deployment identity contract, shared like `aip service principal bind` takes it: a migration that changes how actors are
    // stored waits for in-flight signups and signups wait for it.
    tx.execute("SELECT pg_advisory_xact_lock_shared(1095323725, hashtext($1))", &[&actor.schema]).await.map_err(|_| CreateFail::Database)?;
    let subject = store.create_account(tx, email, password_hash).await.map_err(|failure| match failure {
        pg_auth::Error::Duplicate => CreateFail::Duplicate,
        _ => CreateFail::Database,
    })?;
    let handle = actor.create_actor(tx, email, name).await?;
    actor.bind_principal(tx, issuer, &subject, handle).await?;
    Ok(subject)
}

struct Mail {
    broker: Arc<aip_execution::integrations::Broker>,
    integration: String,
    code_ttl: u32,
    reset_ttl: u32,
    resend_interval: u32,
}

/// Everything the routes and the authenticator share.
pub(crate) struct AccountsRuntime {
    verifier: AuthenticatorImpl,
    store: PgAuthStore,
    actor: ActorSetup,
    /// Signs access tokens; absent in `cookie` session mode, which issues none.
    issuer: Option<LocalIssuer>,
    issuer_name: String,
    /// `accounts.issuer` is set: account principals live in a namespace no external issuer shares, so an external token cannot name one.
    /// Unset: the namespace is `auth.issuer`, shared with an external provider, and the account-id guard below stays on.
    separate: bool,
    schema: String,
    pool: OnceLock<Arc<ConnectionPool>>,
    mail: Option<Mail>,
    signup_open: bool,
    api_keys_enabled: bool,
    cookie: String,
    cookie_path: String,
    cookie_secure: bool,
    cookie_same_site: String,
    /// Lifetime of the cookie in the browser: the idle window for a refresh cookie, the absolute window for a session cookie (the server
    /// decides idleness, so the browser must not drop the cookie before the session's own end).
    refresh_max_age: u32,
    /// Server-session cookie mode (`accounts.session.mode = "cookie"`), see the transport's `session_cookie`.
    cookie_mode: bool,
    /// A use of a session cookie moves the idle horizon only when less than `idle - slide_after` of it is left.
    slide_after: i64,
    password: (usize, usize),
    name: (usize, usize),
    lockout: (i32, i64),
    hashing: tokio::sync::Semaphore,
    decoy_hash: String,
    /// `kid` of `signing_key_file`: the mark of a token this provider issued. Decided after the signature is verified.
    own_kid: Option<String>,
    limits: AuthLimits,
    mail_tasks: Arc<tokio::sync::Semaphore>,
    me: Weak<AccountsRuntime>,
}

pub(crate) struct Built {
    pub runtime: Arc<AccountsRuntime>,
    pub authenticator: Arc<AccountsAuthenticator>,
}

pub(crate) struct Inputs<'a> {
    pub config: &'a AccountsConfig,
    pub facts: &'a Value,
    pub schema: &'a str,
    pub db_url: &'a str,
    pub id_wire: IdWire,
    pub issuer: &'a str,
    pub audience: &'a str,
    pub broker: Option<Arc<aip_execution::integrations::Broker>>,
}

/// Installs the provider's tables the way every other infrastructure object is installed: the server creates them when its role may,
/// and accepts tables that `aip service provision` made under the migration role when it may not.
async fn install_storage(db_url: &str, infra: &str) -> Result<(), Value> {
    let work = async {
        let db = spike_v2_read::connect_owned_with_url(db_url).await.map_err(|_| error("ACCOUNTS_STORAGE", "DB 연결 실패"))?;
        match db.batch_execute(&pg_auth::ddl(infra)).await {
            Ok(()) => Ok(()),
            Err(failure) if failure.code() == Some(&tokio_postgres::error::SqlState::INSUFFICIENT_PRIVILEGE) => {
                let _ = db.batch_execute("ROLLBACK").await;
                let present: bool = db
                    .query_one(
                        "SELECT to_regclass($1) IS NOT NULL AND to_regclass($2) IS NOT NULL",
                        &[&format!("{infra}.aip_accounts"), &format!("{infra}.aip_api_keys")],
                    )
                    .await
                    .and_then(|row| row.try_get(0))
                    .unwrap_or(false);
                if present {
                    Ok(())
                } else {
                    Err(error(
                        "ACCOUNTS_STORAGE",
                        "계정 테이블이 없고 이 DB 역할은 만들 수 없음: migration 역할로 `aip service provision`을 실행해야 함",
                    ))
                }
            }
            Err(_) => Err(error("ACCOUNTS_STORAGE", "계정 테이블 설치 실패")),
        }
    };
    tokio::time::timeout(Duration::from_secs(15), work).await.map_err(|_| error("ACCOUNTS_STORAGE", "계정 테이블 설치 시간 초과"))?
}

pub(crate) async fn build(inputs: Inputs<'_>, verifier: AuthenticatorImpl) -> Result<Built, Value> {
    let config = inputs.config;
    let checked = config.check().map_err(|reason| error("ACCOUNTS_CONFIG", reason))?;
    let separate = verifier.issuer_name(inputs.issuer) != Some(aip_auth::multi::DEFAULT_NAME);
    // Server-session cookie mode has no token to verify, so its separate issuer is only the namespace of the account principals.
    let verifier = if separate { verifier.with_principal_namespace(inputs.issuer) } else { verifier };
    let actor = ActorSetup::build(config, inputs.facts, inputs.schema, inputs.id_wire)?;
    let infra = aip_execution::infrastructure_schema(inputs.schema).map_err(|_| error("ACCOUNTS_CONFIG", "schema 이름 오류"))?;
    let mut store = PgAuthStore::new(infra.clone(), checked.policy, config.mail.as_ref().map_or(5, |mail| mail.max_attempts))
        .map_err(|_| error("ACCOUNTS_CONFIG", "세션 정책이 올바르지 않음"))?;
    if let Some(mail) = &config.mail {
        store = store
            .with_recovery_limit(mail.recovery_max_failures, mail.recovery_window_secs)
            .map_err(|_| error("ACCOUNTS_CONFIG", "accounts.mail의 복구 실패 한도가 올바르지 않음"))?;
    }
    let cookie_mode = config.session.mode == SessionMode::Cookie;
    if cookie_mode {
        store = store.with_cookie_sessions();
    }
    let issuer = match (&config.signing_key_file, &config.kid) {
        (Some(file), Some(kid)) if !cookie_mode => {
            let pem = std::fs::read(file).map_err(|_| error("ACCOUNTS_CONFIG", "signing_key_file을 읽을 수 없음"))?;
            let issuer = LocalIssuer::from_pem(&pem, kid, inputs.issuer, inputs.audience, config.session.access_ttl())
                .map_err(|_| error("ACCOUNTS_CONFIG", "서명 키·kid·access_ttl_secs가 올바르지 않음"))?;
            // A signing key whose public half is not in `auth.jwks` would mint tokens this very server rejects.
            let probe = issuer.issue("startup-probe", "startup-probe").map_err(|_| error("ACCOUNTS_CONFIG", "서명 키로 토큰을 만들 수 없음"))?;
            verifier
                .verify_token(&probe.token)
                .await
                .map_err(|_| {
                    error(
                        "ACCOUNTS_CONFIG",
                        "signing_key_file의 공개 키가 auth.jwks(accounts.issuer를 쓰면 그 auth.issuers 항목의 jwks)에 없거나 issuer·audience가 일치하지 않음",
                    )
                })?;
            Some(issuer)
        }
        _ => None,
    };
    let mail = match &config.mail {
        None => None,
        Some(mail) => {
            let broker = inputs
                .broker
                .filter(|broker| broker.contains(&mail.integration))
                .ok_or_else(|| error("ACCOUNTS_CONFIG", "accounts.mail.integration이 workers.integrations에 없음"))?;
            Some(Mail {
                broker,
                integration: mail.integration.clone(),
                code_ttl: mail.code_ttl_secs,
                reset_ttl: mail.reset_ttl_secs,
                resend_interval: mail.resend_interval_secs,
            })
        }
    };
    install_storage(inputs.db_url, &infra).await?;
    let decoy_hash = tokio::task::spawn_blocking(|| hash_password_blocking(&uuid::Uuid::new_v4().to_string()))
        .await
        .map_err(|_| error("ACCOUNTS_CONFIG", "해시 초기화 실패"))?
        .map_err(|_| error("ACCOUNTS_CONFIG", "해시 초기화 실패"))?;
    let cookie = &config.session.cookie;
    let mode = config.session.mode;
    let runtime = Arc::new_cyclic(|me| AccountsRuntime {
        me: me.clone(),
        own_kid: config.kid.clone().filter(|_| !cookie_mode),
        limits: AuthLimits::new(config.rate_limit.global_per_minute, config.rate_limit.per_email_per_minute),
        mail_tasks: Arc::new(tokio::sync::Semaphore::new(MAX_MAIL_TASKS)),
        verifier,
        store,
        actor,
        issuer,
        issuer_name: inputs.issuer.to_owned(),
        separate,
        schema: inputs.schema.to_owned(),
        pool: OnceLock::new(),
        mail,
        signup_open: config.signup == Signup::Open,
        api_keys_enabled: config.api_keys.enabled,
        cookie: cookie.name(mode).to_owned(),
        cookie_path: cookie.path(mode).to_owned(),
        cookie_secure: cookie.secure,
        cookie_same_site: cookie.same_site.clone(),
        refresh_max_age: if cookie_mode { checked.policy.absolute_secs } else { checked.policy.idle_secs },
        cookie_mode,
        slide_after: i64::from(checked.policy.idle_secs / 10).clamp(1, 60),
        password: (config.password.min_chars, config.password.max_chars),
        name: (config.name.min_chars, config.name.max_chars),
        lockout: (i32::try_from(config.login_lockout.max_failures).unwrap_or(i32::MAX), i64::from(config.login_lockout.lock_secs)),
        hashing: tokio::sync::Semaphore::new(MAX_CONCURRENT_HASHING),
        decoy_hash,
    });
    Ok(Built { authenticator: Arc::new(AccountsAuthenticator(runtime.clone())), runtime })
}

/// The session cookie (refresh cookie in token mode) is the only cookie read: exactly one cookie of that name, 64 lowercase hex characters.
/// The transport parses the same cookie with the same function, so what it turns into a session bearer is what this provider would read.
fn refresh_cookie(name: &str, header: Option<&str>) -> Option<String> {
    spike_v6_transport::session_cookie::cookie_token(name, header?).map(str::to_owned)
}

fn set_cookie(name: &str, path: &str, secure: bool, same_site: &str, token: &str, max_age: u32) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{name}={token}; Max-Age={max_age}; Path={path}; HttpOnly{secure}; SameSite={same_site}")
}

impl AccountsRuntime {
    fn pool(&self) -> Outcome<&Arc<ConnectionPool>> {
        self.pool.get().ok_or(Fail::Status(503, "WIRE.DB_UNAVAILABLE", "database_unavailable"))
    }

    async fn conn(&self) -> Outcome<PooledConnection> {
        self.pool()?.acquire().await.map_err(db)
    }

    async fn begin<'a>(conn: &'a mut PooledConnection) -> Outcome<Transaction<'a>> {
        let tx = conn.transaction().await.map_err(db)?;
        tx.batch_execute("SET LOCAL lock_timeout = '3s'; SET LOCAL statement_timeout = '5s'").await.map_err(db)?;
        Ok(tx)
    }

    async fn commit(tx: Transaction<'_>) -> Outcome<()> {
        tx.commit().await.map_err(|_| Fail::Status(503, "WIRE.COMMIT_UNKNOWN", "commit_unknown"))
    }

    fn cookie_value(&self, token: &str, max_age: u32) -> String {
        set_cookie(&self.cookie, &self.cookie_path, self.cookie_secure, &self.cookie_same_site, token, max_age)
    }

    fn clear_cookie(&self) -> String {
        self.cookie_value("", 0)
    }

    async fn hash(&self, password: &str) -> Outcome<String> {
        let Ok(Ok(_permit)) = tokio::time::timeout(HASH_QUEUE, self.hashing.acquire()).await else {
            return Err(Fail::Status(429, "WIRE.RATE_LIMITED", "busy"));
        };
        let password = password.to_owned();
        tokio::task::spawn_blocking(move || hash_password_blocking(&password))
            .await
            .map_err(|_| Fail::Status(503, "WIRE.WORKER_FAILED", "worker_failed"))?
            .map_err(|_| Fail::Status(503, "WIRE.OUTPUT_INVALID", "hash_invalid"))
    }

    /// `(verified, stored hash is weaker than today's)`.
    async fn verify(&self, hash: &str, password: &str) -> Outcome<(bool, bool)> {
        let Ok(Ok(_permit)) = tokio::time::timeout(HASH_QUEUE, self.hashing.acquire()).await else {
            return Err(Fail::Status(429, "WIRE.RATE_LIMITED", "busy"));
        };
        let (hash, password) = (hash.to_owned(), password.to_owned());
        tokio::task::spawn_blocking(move || verify_password_blocking(&hash, &password))
            .await
            .map_err(|_| Fail::Status(503, "WIRE.WORKER_FAILED", "worker_failed"))
    }

    fn email(&self, body: &Value) -> Outcome<String> {
        let email = body["email"].as_str().ok_or(bad("email_required"))?;
        valid_email(email).then(|| email.to_owned()).ok_or(bad("email_invalid"))
    }

    /// The credential routes are not behind the service's own rate limit, so the provider keeps its own. `email` is the address the
    /// request concerns, when it names one.
    fn throttle_heavy(&self, email: Option<&str>) -> Outcome<()> {
        let limited = || Fail::Status(429, "WIRE.RATE_LIMITED", "rate_limited");
        if !self.limits.allow_heavy() || email.is_some_and(|email| !self.limits.allow_email(&email.to_lowercase())) {
            return Err(limited());
        }
        Ok(())
    }

    fn throttle_light(&self) -> Outcome<()> {
        self.limits.allow_light().then_some(()).ok_or(Fail::Status(429, "WIRE.RATE_LIMITED", "rate_limited"))
    }

    /// Now and then, after the answer is decided, clears what ended long ago. Never on the request's path and never an error.
    fn maybe_purge(&self) {
        if !uuid::Uuid::new_v4().as_u128().is_multiple_of(PURGE_ODDS) {
            return;
        }
        let Some(me) = self.me.upgrade() else { return };
        tokio::spawn(async move {
            if let Ok(conn) = me.conn().await {
                let _ = tokio::time::timeout(DB_TIMEOUT, me.store.purge(&*conn, PURGE_GRACE_SECS, PURGE_BATCH)).await;
                let _ = conn.release().await;
            }
        });
    }

    /// A revocation raises the principal's `min_iat` to the next second. Returns once that second has come, so the first token issued
    /// after the answer is not below the floor.
    async fn wait_for_floor(&self, subject: &str) {
        let Ok(conn) = self.conn().await else { return };
        let wait: Option<i64> = conn
            .query_opt(
                &format!(
                    "SELECT min_iat - floor(extract(epoch FROM clock_timestamp()))::bigint FROM {}.aip_principals WHERE issuer = $1 AND subject = $2",
                    self.schema
                ),
                &[&self.issuer_name, &subject],
            )
            .await
            .ok()
            .flatten()
            .and_then(|row| row.try_get(0).ok());
        let _ = conn.release().await;
        if let Some(wait) = wait.filter(|wait| (0..=2).contains(wait)) {
            tokio::time::sleep(Duration::from_millis(u64::try_from(wait).unwrap_or(0) * 1000 + 100)).await;
        }
    }

    fn only_keys(body: &Value, allowed: &[&str]) -> Outcome<()> {
        match body.as_object() {
            Some(object) if object.keys().all(|key| allowed.contains(&key.as_str())) => Ok(()),
            _ => Err(bad("unknown_field")),
        }
    }

    fn password_in_range(&self, password: &str) -> bool {
        (self.password.0..=self.password.1).contains(&password.chars().count())
    }

    fn tokens(&self, subject: &str, session: &Issued, status: u16, min_iat: i64) -> Outcome<AuthReply> {
        let issuer = self.issuer.as_ref().ok_or(Fail::Status(503, "WIRE.DB_UNAVAILABLE", "token_unavailable"))?;
        let access = issuer.issue(subject, &session.family).map_err(|_| Fail::Status(503, "WIRE.DB_UNAVAILABLE", "token_unavailable"))?;
        if access.issued_at < min_iat {
            return Err(Fail::Status(403, "WIRE.ACCESS_DENIED", "account_disabled"));
        }
        Ok(AuthReply {
            status,
            body: json!({"ok": true, "access_token": access.token, "expires_at": access.expires_at, "token_type": "Bearer"}),
            set_cookie: Some(self.cookie_value(&session.refresh_token, self.refresh_max_age)),
        })
    }

    /// What login and signup answer: the access token and refresh cookie, or in cookie mode the session cookie alone. The session cookie
    /// carries the credential itself, so the body holds no token, only when the session ends if nothing uses it.
    async fn started(&self, tx: &Transaction<'_>, subject: &str, session: &Issued, status: u16, min_iat: i64) -> Outcome<AuthReply> {
        if !self.cookie_mode {
            return self.tokens(subject, session, status, min_iat);
        }
        // Read back through the same check every request goes through, so a login below the principal's revocation floor is refused here
        // exactly as a token issued below it is.
        let live = self.store.cookie_session(tx, &session.refresh_token, self.slide_after).await.map_err(db)?.ok_or_else(|| db(()))?;
        if live.created_at < min_iat {
            return Err(Fail::Status(403, "WIRE.ACCESS_DENIED", "account_disabled"));
        }
        Ok(AuthReply {
            status,
            body: json!({"ok": true, "token_type": "Cookie", "expires_at": live.expires_at}),
            set_cookie: Some(self.cookie_value(&session.refresh_token, self.refresh_max_age)),
        })
    }

    /// The binding of an account, locked shared: `(enabled, min_iat)`. A missing binding is refused like a revoked one.
    async fn principal_state(&self, tx: &Transaction<'_>, subject: &str) -> Outcome<Option<(i64, i64)>> {
        let row = tx
            .query_opt(
                &format!("SELECT actor_id, enabled, min_iat FROM {}.aip_principals WHERE issuer = $1 AND subject = $2 FOR SHARE", self.schema),
                &[&self.issuer_name, &subject],
            )
            .await
            .map_err(db)?;
        let Some(row) = row else { return Ok(None) };
        let (actor, enabled, floor): (i64, bool, i64) = (row.try_get(0).map_err(db)?, row.try_get(1).map_err(db)?, row.try_get(2).map_err(db)?);
        Ok((enabled && floor >= 0).then_some((actor, floor)))
    }

    // ---- routes ---------------------------------------------------------------------------------------------------------------

    async fn check_email(&self, body: &Value) -> Outcome<AuthReply> {
        if !self.signup_open {
            return Err(Fail::Status(403, "WIRE.ACCESS_DENIED", "signup_closed"));
        }
        Self::only_keys(body, &["email"])?;
        let email = self.email(body)?;
        self.throttle_light()?;
        let conn = self.conn().await?;
        let duplicate = self.store.email_taken(&*conn, &email).await.map_err(db)?;
        let _ = conn.release().await;
        let message = if duplicate { "이미 가입된 이메일입니다." } else { "사용 가능한 이메일입니다." };
        Ok(AuthReply { status: 200, body: json!({"ok": true, "is_duplicate": duplicate, "message": message}), set_cookie: None })
    }

    async fn signup(&self, body: &Value) -> Outcome<AuthReply> {
        if !self.signup_open {
            return Err(Fail::Status(403, "WIRE.ACCESS_DENIED", "signup_closed"));
        }
        let allowed: &[&str] = if self.actor.takes_name { &["email", "password", "name"] } else { &["email", "password"] };
        Self::only_keys(body, allowed)?;
        let email = self.email(body)?;
        let password = body["password"].as_str().ok_or(bad("password_required"))?;
        if !self.password_in_range(password) {
            return Err(bad("password_length"));
        }
        let name = if self.actor.takes_name {
            let name = body["name"].as_str().ok_or(bad("name_required"))?;
            if !(self.name.0..=self.name.1).contains(&name.chars().count()) || name.chars().any(char::is_control) {
                return Err(bad("name_length"));
            }
            Some(name)
        } else {
            None
        };
        self.throttle_heavy(Some(&email))?;
        let hash = self.hash(password).await?;
        let mut conn = self.conn().await?;
        let tx = Self::begin(&mut conn).await?;
        // No look-before-insert: the unique index on the normalised address decides, so two concurrent signups cannot both win.
        let subject =
            create_account(&tx, &self.store, &self.actor, &self.issuer_name, &email, name, &hash).await.map_err(|failure| match failure {
                CreateFail::Duplicate => Fail::Status(409, "WIRE.ALREADY_EXISTS", "duplicate_email"),
                CreateFail::Invalid => bad("account_invalid"),
                CreateFail::Database => db(()),
            })?;
        let session = self.store.open(&tx, &subject).await.map_err(db)?;
        let reply = self.started(&tx, &subject, &session, 201, 0).await?;
        Self::commit(tx).await?;
        let _ = conn.release().await;
        Ok(reply)
    }

    async fn login(&self, body: &Value) -> Outcome<AuthReply> {
        Self::only_keys(body, &["email", "password"])?;
        let email = self.email(body)?;
        let password = body["password"].as_str().ok_or(bad("password_required"))?;
        if password.is_empty() || password.chars().count() > self.password.1 {
            return Err(invalid_credentials());
        }
        self.throttle_heavy(Some(&email))?;
        self.maybe_purge();
        // The pooled connection is given back before any hashing: a request that waits for a hashing slot must not hold one of the
        // database's.
        let conn = self.conn().await?;
        let account = self.store.account_by_email(&*conn, &email).await.map_err(db)?;
        let _ = conn.release().await;
        let Some(account) = account.filter(|account| !account.disabled && !account.locked) else {
            // Same work as a wrong password, so the answer's timing does not tell which emails exist (or are locked).
            let _ = self.verify(&self.decoy_hash, password).await?;
            return Err(invalid_credentials());
        };
        let (verified, weaker) = self.verify(&account.password_hash, password).await?;
        if !verified {
            let conn = self.conn().await?;
            self.store.record_login_failure(&*conn, &account.id, self.lockout.0, self.lockout.1).await.map_err(db)?;
            let _ = conn.release().await;
            return Err(invalid_credentials());
        }
        // A hash made with weaker parameters than today's is replaced after the proof of the password. The new hash is made before the
        // transaction opens, so the account row is not locked while it is computed. It is an improvement, not a condition of the login.
        let upgraded = if weaker { self.hash(password).await.ok() } else { None };
        let mut conn = self.conn().await?;
        let tx = Self::begin(&mut conn).await?;
        // The account or its password may have changed while hashing: the proof is bound to the exact locked row.
        let current = self.store.account_locked(&tx, &account.id).await.map_err(db)?;
        if !current.as_ref().is_some_and(|current| verified_login_row(current, &account)) {
            return Err(invalid_credentials());
        }
        if let Some(upgraded) = &upgraded {
            self.store.replace_password(&tx, &account.id, upgraded).await.map_err(db)?;
        }
        self.store.record_login_success(&tx, &account.id).await.map_err(db)?;
        let Some((_, min_iat)) = self.principal_state(&tx, &account.id).await? else {
            return Err(Fail::Status(403, "WIRE.ACCESS_DENIED", "account_disabled"));
        };
        let session = self.store.open(&tx, &account.id).await.map_err(db)?;
        let reply = self.started(&tx, &account.id, &session, 200, min_iat).await?;
        Self::commit(tx).await?;
        let _ = conn.release().await;
        Ok(reply)
    }

    async fn reissue(&self, cookie: Option<&str>) -> Outcome<AuthReply> {
        let denied =
            |reason: &'static str| AuthReply { set_cookie: Some(self.clear_cookie()), ..AuthReply::fail(401, "WIRE.UNAUTHENTICATED", reason) };
        self.throttle_light()?;
        self.maybe_purge();
        let Some(presented) = refresh_cookie(&self.cookie, cookie) else { return Ok(denied("refresh_token_missing")) };
        let mut conn = self.conn().await?;
        let tx = Self::begin(&mut conn).await?;
        let consumed = match self.store.consume(&tx, &presented).await.map_err(db)? {
            Consume::Fresh(consumed) => consumed,
            other => {
                // A replay revoked its session inside `consume`; that has to commit.
                Self::commit(tx).await?;
                let _ = conn.release().await;
                return Ok(denied(match other {
                    Consume::Replayed { .. } => "refresh_token_reused",
                    Consume::Expired => "refresh_token_expired",
                    Consume::Revoked => "session_revoked",
                    _ => "refresh_token_invalid",
                }));
            }
        };
        let active: Option<bool> = tx
            .query_opt(
                &format!("SELECT NOT disabled FROM {} WHERE id = $1::text::uuid FOR SHARE", self.store_table("aip_accounts")),
                &[&consumed.subject],
            )
            .await
            .map_err(db)?
            .map(|row| row.get(0));
        let floor = self.principal_state(&tx, &consumed.subject).await?.map(|(_, floor)| floor);
        let (true, Some(min_iat)) = (active == Some(true), floor) else {
            // Every session of the account ends, not only this one: its other devices must not outlive the suspension.
            self.store.revoke_subject(&tx, &consumed.subject, "account_inactive").await.map_err(db)?;
            Self::commit(tx).await?;
            let _ = conn.release().await;
            return Ok(denied("account_inactive"));
        };
        let session = match self.store.issue_next(&tx, &consumed).await {
            Ok(session) => session,
            Err(pg_auth::Error::Revoked) => {
                Self::commit(tx).await?;
                let _ = conn.release().await;
                return Ok(denied("session_revoked"));
            }
            Err(_) => return Err(db(())),
        };
        let reply = self.tokens(&consumed.subject, &session, 200, min_iat)?;
        Self::commit(tx).await?;
        let _ = conn.release().await;
        Ok(reply)
    }

    fn store_table(&self, name: &str) -> String {
        aip_execution::infrastructure_schema(&self.schema).map_or_else(|_| name.to_owned(), |infra| format!("{infra}.{name}"))
    }

    /// Server-session mode only. The answer to `/auth/reissue`, which has no token to mint: whether the session cookie still names a
    /// live session (after the same checks a service request makes), and when it ends if it is not used. The use slides the idle window.
    /// A page that has lost its in-memory state asks this to learn whether the user is still signed in.
    async fn session_status(&self, request: &AuthRequest<'_>) -> Outcome<AuthReply> {
        let denied =
            |reason: &'static str| AuthReply { set_cookie: Some(self.clear_cookie()), ..AuthReply::fail(401, "WIRE.UNAUTHENTICATED", reason) };
        self.throttle_light()?;
        if !request.session_marker {
            return Ok(AuthReply::fail(403, "WIRE.FORBIDDEN", "session_header_required"));
        }
        self.maybe_purge();
        let Some(presented) = refresh_cookie(&self.cookie, request.cookie) else { return Ok(denied("session_missing")) };
        match self.verify_cookie_session(&presented, true).await {
            Ok((_, _, expires_at)) => {
                Ok(AuthReply { status: 200, body: json!({"ok": true, "token_type": "Cookie", "expires_at": expires_at}), set_cookie: None })
            }
            Err(TransportError::Unavailable) => Err(db(())),
            Err(_) => Ok(denied("session_ended")),
        }
    }

    async fn logout(&self, request: &AuthRequest<'_>) -> Outcome<AuthReply> {
        let cookie = request.cookie;
        self.throttle_light()?;
        // A cookie that authenticates service requests is also a CSRF target here: ending a session is done by the application's own
        // client, which sends the marker.
        if self.cookie_mode && !request.session_marker {
            return Ok(AuthReply::fail(403, "WIRE.FORBIDDEN", "session_header_required"));
        }
        if let Some(presented) = refresh_cookie(&self.cookie, cookie) {
            let conn = self.conn().await?;
            self.store.revoke_by_token(&*conn, &presented, "logout").await.map_err(db)?;
            let _ = conn.release().await;
        }
        // The answer is the same whether or not a session ended, so it is no oracle for a token's state.
        Ok(AuthReply { status: 200, body: json!({"ok": true, "message": "로그아웃되었습니다."}), set_cookie: Some(self.clear_cookie()) })
    }

    fn mail(&self) -> Outcome<&Mail> {
        self.mail.as_ref().ok_or(Fail::Status(404, "WIRE.NOT_FOUND", "unknown_route"))
    }

    /// The logged-in account of a request: its session and the login family. A token that does not verify is not an identity.
    async fn caller(&self, bearer: Option<&str>) -> Outcome<(Session, String)> {
        let token = bearer.ok_or(Fail::Status(401, "WIRE.UNAUTHENTICATED", "token_invalid"))?;
        let (session, family) = self.verified(token, true).await.map_err(|failure| match failure {
            TransportError::Unavailable => db(()),
            _ => Fail::Status(401, "WIRE.UNAUTHENTICATED", "token_invalid"),
        })?;
        Ok((session, family.ok_or(Fail::Status(401, "WIRE.UNAUTHENTICATED", "token_invalid"))?))
    }

    /// Lock the current login family, account and principal before consuming a challenge or mutating the account: an earlier bearer
    /// observation is not trusted across password hashing or a lock wait.
    async fn lock_caller(&self, tx: &Transaction<'_>, session: &Session, family: &str) -> Outcome<Account> {
        let denied = || Fail::Status(401, "WIRE.UNAUTHENTICATED", "account_inactive");
        if session.remaining_ms() == 0 {
            return Err(Fail::Status(401, "WIRE.UNAUTHENTICATED", "token_invalid"));
        }
        let grant = session.durable.as_ref().ok_or_else(denied)?;
        if grant.issuer != self.issuer_name || grant.actor_id != session.actor_id {
            return Err(denied());
        }
        // The account row first, then the session rows: the order every other writer of the account uses (a password change locks the
        // account and then ends the other sessions), so two requests of one account cannot wait on each other.
        let account = self
            .store
            .account_locked(tx, &grant.subject)
            .await
            .map_err(db)?
            .filter(|account| !account.disabled && account.id == grant.subject)
            .ok_or_else(denied)?;
        if !self.store.is_active_locked(tx, family, &grant.subject).await.map_err(db)? {
            return Err(denied());
        }
        let state = self.principal_state(tx, &grant.subject).await?;
        if !state.is_some_and(|(actor, floor)| grant.matches_binding(actor, true, floor)) {
            return Err(denied());
        }
        Ok(account)
    }

    /// A numeric code from 128 random bits; the reduction modulo 10^6 or 10^8 bends nothing measurable. A code asked for without a
    /// session (recovery) has eight digits, one asked for with a session six (the length the MySQL adapter uses).
    fn new_code(digits: usize) -> String {
        if digits >= 8 {
            format!("{:08}", uuid::Uuid::new_v4().as_u128() % 100_000_000)
        } else {
            format!("{:06}", uuid::Uuid::new_v4().as_u128() % 1_000_000)
        }
    }

    fn code_of(body: &Value) -> Outcome<&str> {
        body["code"].as_str().filter(|code| matches!(code.len(), 6 | 8) && code.bytes().all(|b| b.is_ascii_digit())).ok_or(bad("code_invalid"))
    }

    /// Reply for a spent challenge. A wrong or missing secret is a 400; too many wrong ones lock until a new issue.
    fn judged(verdict: &Verdict) -> Option<Fail> {
        match verdict {
            Verdict::Accepted => None,
            Verdict::Wrong | Verdict::Absent => Some(Fail::Status(400, "WIRE.BAD_VALUE", "verification_invalid")),
            Verdict::Locked => Some(Fail::Status(429, "WIRE.RATE_LIMITED", "too_many_attempts")),
        }
    }

    /// Issues a code for the subject and sends it. The provider call holds no database lock or pool slot.
    async fn deliver_code(&self, mail: &Mail, subject: &str, email: &str, template: &str, digits: usize) -> Outcome<()> {
        let code = Self::new_code(digits);
        let mut conn = self.conn().await?;
        let tx = Self::begin(&mut conn).await?;
        self.store.issue_challenge(&tx, subject, Purpose::EmailCode, &code, i64::from(mail.code_ttl)).await.map_err(db)?;
        Self::commit(tx).await?;
        let _ = conn.release().await;
        let request = json!({"to": email, "template": template, "code": code, "expires_in_secs": mail.code_ttl});
        let sent = mail.broker.call(&mail.integration, &request).await;
        if !sent.as_ref().is_ok_and(|answer| (200..300).contains(&answer.status)) {
            // Do not erase a different challenge issued while this delivery was in flight.
            let conn = self.conn().await?;
            self.store.clear_matching(&*conn, subject, Purpose::EmailCode, &code).await.map_err(db)?;
            let _ = conn.release().await;
            return Err(Fail::Status(503, "WIRE.ADAPTER_UNAVAILABLE", "mail_failed"));
        }
        Ok(())
    }

    /// The work of a recovery request, after its answer has gone out: nothing here can change what the caller is told, so neither the
    /// time it takes nor a mail failure says whether the address has an account. A failure is logged without the address.
    async fn recovery_mail(&self, mail: &Mail, email: &str) {
        let delivered = async {
            let conn = self.conn().await?;
            let account = self.store.account_by_email(&*conn, email).await.map_err(db)?.filter(|account| !account.disabled);
            let recent = match &account {
                Some(account) => {
                    self.store.challenge_recent(&*conn, &account.id, Purpose::EmailCode, i64::from(mail.resend_interval)).await.map_err(db)?
                }
                None => false,
            };
            let _ = conn.release().await;
            match account.filter(|_| !recent) {
                Some(account) => self.deliver_code(mail, &account.id, &account.email, "password-reset", 8).await,
                None => Ok(()),
            }
        };
        if delivered.await.is_err() {
            eprintln!("accounts: a recovery code could not be delivered");
        }
    }

    /// With a session: a code to the account's own address (email confirmation, or the first step of a password change), answered 429 when
    /// the previous one is newer than `resend_interval_secs`. Without one: `{email}` asks for a recovery code. Every recovery answer is the
    /// same 200, whether or not the address has an account, is disabled, or was throttled, so the route is no oracle.
    async fn send_email_code(&self, bearer: Option<&str>, body: &Value) -> Outcome<AuthReply> {
        let mail = self.mail()?;
        let sent = || AuthReply { status: 200, body: json!({"ok": true, "message": "인증번호가 발송되었습니다."}), set_cookie: None };
        let Some(_) = bearer else {
            Self::only_keys(body, &["email"])?;
            let email = self.email(body)?;
            self.throttle_heavy(Some(&email))?;
            // The answer is the same whatever the address is; everything that depends on it happens afterwards.
            if let (Some(me), Ok(permit)) = (self.me.upgrade(), self.mail_tasks.clone().try_acquire_owned()) {
                tokio::spawn(async move {
                    let _permit = permit;
                    if let Some(mail) = me.mail.as_ref() {
                        me.recovery_mail(mail, &email).await;
                    }
                });
            }
            return Ok(sent());
        };
        let (session, family) = self.caller(bearer).await?;
        Self::only_keys(body, &[])?;
        self.throttle_heavy(None)?;
        let mut conn = self.conn().await?;
        let tx = Self::begin(&mut conn).await?;
        let account = self.lock_caller(&tx, &session, &family).await?;
        if self.store.challenge_recent(&tx, &account.id, Purpose::EmailCode, i64::from(mail.resend_interval)).await.map_err(db)? {
            return Err(Fail::Status(429, "WIRE.RATE_LIMITED", "resend_too_soon"));
        }
        Self::commit(tx).await?;
        let _ = conn.release().await;
        self.deliver_code(mail, &account.id, &account.email, "email-verification", 6).await?;
        Ok(sent())
    }

    async fn verify_email_code(&self, bearer: Option<&str>, body: &Value) -> Outcome<AuthReply> {
        self.mail()?;
        let (session, family) = self.caller(bearer).await?;
        Self::only_keys(body, &["code"])?;
        let code = Self::code_of(body)?;
        self.throttle_heavy(None)?;
        let mut conn = self.conn().await?;
        let tx = Self::begin(&mut conn).await?;
        let account = self.lock_caller(&tx, &session, &family).await?;
        let verdict = self.store.redeem(&tx, &account.id, Purpose::EmailCode, code).await.map_err(db)?;
        if verdict == Verdict::Accepted {
            self.store.mark_verified(&tx, &account.id).await.map_err(db)?;
            if let Some(update) = self.actor.verified_sql() {
                let handle = session.actor_id;
                self.mark_actor_verified(&tx, &update, handle).await?;
            }
        }
        // A wrong answer is counted, so every verdict commits.
        Self::commit(tx).await?;
        let _ = conn.release().await;
        match Self::judged(&verdict) {
            Some(fail) => Err(fail),
            None => {
                Ok(AuthReply { status: 200, body: json!({"ok": true, "message": "이메일 인증이 완료되었습니다."}), set_cookie: None })
            }
        }
    }

    /// The `email_verified` column of the actor row, when the definition has one. The actor row is found by the binding's handle.
    async fn mark_actor_verified(&self, tx: &Transaction<'_>, update: &str, handle: i64) -> Outcome<()> {
        // `update` ends with `WHERE id = `; a uuid actor's id is reached through `aip_actor_identities`.
        let target =
            if self.actor.uuid { format!("(SELECT resource_id FROM {}.aip_actor_identities WHERE id = $1)", self.schema) } else { "$1".to_owned() };
        tx.execute(&format!("{update}{target}"), &[&handle]).await.map_err(db)?;
        Ok(())
    }

    async fn exchange_code_for_reset_token(&self, bearer: Option<&str>, body: &Value) -> Outcome<AuthReply> {
        let mail = self.mail()?;
        let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let reset = |token: String| AuthReply {
            status: 200,
            body: json!({"ok": true, "reset_token": token, "message": "비밀번호 재설정 토큰이 생성되었습니다."}),
            set_cookie: None,
        };
        let Some(_) = bearer else {
            // Recovery without a session: the code proves the mailbox. Locked and unknown answer like a wrong code.
            Self::only_keys(body, &["email", "code"])?;
            let email = self.email(body)?;
            let code = Self::code_of(body)?;
            let invalid = || Fail::Status(400, "WIRE.BAD_VALUE", "verification_invalid");
            self.throttle_heavy(Some(&email))?;
            let mut conn = self.conn().await?;
            let account = self.store.account_by_email(&*conn, &email).await.map_err(db)?.filter(|account| !account.disabled);
            // An address without an account goes through the same transaction and the same kind of lookup as one with an account.
            let tx = Self::begin(&mut conn).await?;
            let subject = account.as_ref().map_or(NO_SUBJECT, |account| account.id.as_str());
            let verdict = self.store.redeem(&tx, subject, Purpose::EmailCode, code).await.map_err(db)?;
            let accepted = verdict == Verdict::Accepted && account.is_some();
            if accepted {
                self.store.issue_challenge(&tx, subject, Purpose::ResetToken, &token, i64::from(mail.reset_ttl)).await.map_err(db)?;
            }
            Self::commit(tx).await?;
            let _ = conn.release().await;
            return if accepted { Ok(reset(token)) } else { Err(invalid()) };
        };
        let (session, family) = self.caller(bearer).await?;
        Self::only_keys(body, &["code"])?;
        let code = Self::code_of(body)?;
        self.throttle_heavy(None)?;
        let mut conn = self.conn().await?;
        let tx = Self::begin(&mut conn).await?;
        let account = self.lock_caller(&tx, &session, &family).await?;
        let verdict = self.store.redeem(&tx, &account.id, Purpose::EmailCode, code).await.map_err(db)?;
        if verdict == Verdict::Accepted {
            self.store.issue_challenge(&tx, &account.id, Purpose::ResetToken, &token, i64::from(mail.reset_ttl)).await.map_err(db)?;
        }
        Self::commit(tx).await?;
        let _ = conn.release().await;
        match Self::judged(&verdict) {
            Some(fail) => Err(fail),
            None => Ok(reset(token)),
        }
    }

    /// With a session: the reset token of the caller's own account; every other login of the account ends and this one stays. Without one
    /// (`{email, reset_token, new_password}`): a recovery, which ends every session of the account and raises its `min_iat` floor, so no
    /// access token issued before the reset is accepted anywhere, API keys included.
    async fn change_password(&self, bearer: Option<&str>, body: &Value) -> Outcome<AuthReply> {
        self.mail()?;
        let changed = || AuthReply { status: 200, body: json!({"ok": true, "message": "비밀번호가 변경되었습니다."}), set_cookie: None };
        let reset_failed = |fail: Fail| match fail {
            Fail::Status(400, code, _) => Fail::Status(400, code, "reset_token_invalid"),
            other => other,
        };
        let parts = |allowed: &[&str]| -> Outcome<(String, String)> {
            Self::only_keys(body, allowed)?;
            let token = body["reset_token"].as_str().filter(|token| !token.is_empty() && token.len() <= 128).ok_or(bad("reset_token_required"))?;
            let password = body["new_password"].as_str().ok_or(bad("password_required"))?;
            if !self.password_in_range(password) {
                return Err(bad("password_length"));
            }
            Ok((token.to_owned(), password.to_owned()))
        };
        let Some(_) = bearer else {
            let (token, password) = parts(&["email", "reset_token", "new_password"])?;
            let email = self.email(body)?;
            let invalid = || Fail::Status(400, "WIRE.BAD_VALUE", "reset_token_invalid");
            self.throttle_heavy(Some(&email))?;
            let conn = self.conn().await?;
            let account = self.store.account_by_email(&*conn, &email).await.map_err(db)?.filter(|account| !account.disabled);
            // Only a request whose token looks right is worth a hash: anyone can send this route a wrong token for any address.
            let plausible = match &account {
                Some(account) => self.store.peek_challenge(&*conn, &account.id, Purpose::ResetToken, &token).await.map_err(db)?,
                None => false,
            };
            let _ = conn.release().await;
            // Hashed before the transaction opens, so the challenge row is not locked while the hash is made.
            let hash = if plausible { Some(self.hash(&password).await?) } else { None };
            let mut conn = self.conn().await?;
            let tx = Self::begin(&mut conn).await?;
            let locked = match &account {
                Some(account) => self.store.account_locked(&tx, &account.id).await.map_err(db)?.filter(|account| !account.disabled),
                None => None,
            };
            let subject = locked.as_ref().map_or(NO_SUBJECT, |account| account.id.as_str());
            let verdict = self.store.redeem(&tx, subject, Purpose::ResetToken, &token).await.map_err(db)?;
            let (true, Some(locked), Some(hash)) = (verdict == Verdict::Accepted, &locked, &hash) else {
                // A wrong token is counted and must commit. A right one that arrived after the look above has no hash: the
                // transaction ends without it, so the token is not spent for nothing.
                if verdict == Verdict::Accepted {
                    return Err(invalid());
                }
                Self::commit(tx).await?;
                let _ = conn.release().await;
                return Err(invalid());
            };
            self.store.replace_password(&tx, &locked.id, hash).await.map_err(db)?;
            self.store.revoke_subject(&tx, &locked.id, "password_reset").await.map_err(db)?;
            self.store.clear_challenges(&tx, &locked.id).await.map_err(db)?;
            // The same floor `aip service accounts disable` and `principal revoke` set: the next second, so nothing issued before
            // the reset (API keys included) is accepted.
            tx.execute(
                &format!(
                    "UPDATE {}.aip_principals SET min_iat = GREATEST(min_iat, floor(extract(epoch FROM clock_timestamp()))::bigint + 1) WHERE issuer = $1 AND subject = $2",
                    self.schema
                ),
                &[&self.issuer_name, &locked.id],
            )
            .await
            .map_err(db)?;
            Self::commit(tx).await?;
            let _ = conn.release().await;
            self.wait_for_floor(&locked.id).await;
            return Ok(changed());
        };
        let (session, family) = self.caller(bearer).await?;
        let (token, password) = parts(&["reset_token", "new_password"])?;
        self.throttle_heavy(None)?;
        let subject =
            session.durable.as_ref().map(|grant| grant.subject.clone()).ok_or(Fail::Status(401, "WIRE.UNAUTHENTICATED", "token_invalid"))?;
        let conn = self.conn().await?;
        let plausible = self.store.peek_challenge(&*conn, &subject, Purpose::ResetToken, &token).await.map_err(db)?;
        let _ = conn.release().await;
        let hash = if plausible { Some(self.hash(&password).await?) } else { None };
        let mut conn = self.conn().await?;
        let tx = Self::begin(&mut conn).await?;
        let account = self.lock_caller(&tx, &session, &family).await?;
        let verdict = self.store.redeem(&tx, &account.id, Purpose::ResetToken, &token).await.map_err(db)?;
        let (true, Some(hash)) = (verdict == Verdict::Accepted, &hash) else {
            if verdict == Verdict::Accepted {
                return Err(reset_failed(Fail::Status(400, "WIRE.BAD_VALUE", "verification_invalid")));
            }
            Self::commit(tx).await?;
            let _ = conn.release().await;
            return Err(match Self::judged(&verdict) {
                Some(fail) => reset_failed(fail),
                None => Fail::Status(400, "WIRE.BAD_VALUE", "reset_token_invalid"),
            });
        };
        self.store.replace_password(&tx, &account.id, hash).await.map_err(db)?;
        // Whoever else was logged in with the old password is logged out; the session that changed it stays.
        self.store.revoke_others(&tx, &account.id, &family, "password_changed").await.map_err(db)?;
        self.store.clear_challenges(&tx, &account.id).await.map_err(db)?;
        Self::commit(tx).await?;
        let _ = conn.release().await;
        Ok(changed())
    }

    // ---- verification of a bearer ---------------------------------------------------------------------------------------------

    /// The session of a bearer and the login family it carries. An API key resolves to its bound principal. Any other bearer is a JWT
    /// that went through the unchanged authenticator; whether it is this provider's is decided by the `kid` of its (verified) header,
    /// never by a claim an identity provider may also send: a token signed with `accounts.kid` must carry a live login session, and a
    /// token of any other key, `sid` claim or not, is an external token and takes the external path as before.
    async fn verified(&self, token: &str, shared_pool: bool) -> Result<(Session, Option<String>), TransportError> {
        if let Some(secret) = self.session_secret(token) {
            return self
                .verify_cookie_session(secret, shared_pool)
                .await
                .map(|(session, family, _)| (credential_kind(session, "accounts_cookie"), Some(family)));
        }
        if let Some((key_id, secret)) = pg_auth::parse_api_key(token) {
            if !self.api_keys_enabled {
                // The same refusal as a key that does not exist, so a deployment without keys does not look different.
                return Err(TransportError::Rejected("auth.api_key_invalid"));
            }
            return self.verify_api_key(key_id, secret, shared_pool).await.map(|session| (credential_kind(session, "api_key"), None));
        }
        let claims = self.verifier.verify_token(token).await.map_err(aip_auth::AuthError::into_transport)?;
        let own = self.is_own(token, &claims);
        let sid = claims.claims.get("sid").and_then(Value::as_str);
        if own && sid.is_none() {
            return Err(TransportError::Rejected("auth.session_ended"));
        }
        self.refuse_account_claim(&claims, own, shared_pool).await?;
        let session = self.verifier.session_for_verified_claims(&claims, shared_pool).await.map_err(aip_auth::AuthError::into_transport)?;
        let (true, Some(sid)) = (own, sid) else { return Ok((session, None)) };
        let session = credential_kind(session, "accounts_session");
        let lookup = self.verifier.lookup(shared_pool).await.map_err(aip_auth::AuthError::into_transport)?;
        let live = tokio::time::timeout(DB_TIMEOUT, self.store.is_active(lookup.client(), sid, &claims.subject)).await;
        lookup.finish().await;
        match live {
            Ok(Ok(true)) => Ok((session, Some(sid.to_owned()))),
            Ok(Ok(false)) => Err(TransportError::Rejected("auth.session_ended")),
            _ => Err(TransportError::Unavailable),
        }
    }

    /// Built-in accounts are principals of `(auth.issuer, <account id>)`, and an external identity provider's tokens carry the same
    /// `iss`, so a token of another key whose `sub` is an account id would otherwise resolve to that account's actor. The account's
    /// own credentials (login session, cookie session, API key) never come through here. The refusal is the one of any unbound
    /// subject, so it does not tell a caller which subjects are accounts, and a lookup failure refuses rather than admits.
    async fn refuse_account_subject(&self, subject: &str, shared_pool: bool) -> Result<(), TransportError> {
        let lookup = self.verifier.lookup(shared_pool).await.map_err(aip_auth::AuthError::into_transport)?;
        let found = tokio::time::timeout(DB_TIMEOUT, self.store.is_account_id(lookup.client(), subject)).await;
        lookup.finish().await;
        match found {
            Ok(Ok(false)) => Ok(()),
            Ok(Ok(true)) => Err(TransportError::Rejected("auth.principal_unbound")),
            _ => Err(TransportError::Unavailable),
        }
    }

    /// Whether the header of an already verified token names the provider's own signing key.
    fn is_own_kid(&self, token: &str) -> bool {
        self.own_kid.as_deref().is_some_and(|own| token_kid(token).is_some_and(|kid| kid == own))
    }

    /// Whether an already verified token is one this provider issued: signed with its key and naming its issuer. The issuer matters once
    /// several issuers exist: another provider's key set may hold a key with the same `kid`, and that token is still an external one.
    fn is_own(&self, token: &str, claims: &VerifiedClaims) -> bool {
        claims.issuer == self.issuer_name && self.is_own_kid(token)
    }

    /// An external token must not reach an account principal. Only a token naming the accounts' issuer can: with a separate
    /// `accounts.issuer` none but the provider's own key may use it, and with the shared `auth.issuer` a `sub` that is an account id is
    /// refused (see `refuse_account_subject`). A token of any other issuer is a different `(issuer, subject)` namespace by construction.
    async fn refuse_account_claim(&self, claims: &VerifiedClaims, own: bool, shared_pool: bool) -> Result<(), TransportError> {
        if own || claims.issuer != self.issuer_name {
            return Ok(());
        }
        if self.separate {
            return Err(TransportError::Rejected("auth.principal_unbound"));
        }
        self.refuse_account_subject(&claims.subject, shared_pool).await
    }

    /// The opaque token inside a session bearer (`aips_<64 hex>`). Only a cookie-mode deployment has such bearers; elsewhere the value
    /// is no credential of this provider and goes the way of any other unrecognised bearer.
    fn session_secret<'t>(&self, bearer: &'t str) -> Option<&'t str> {
        let secret = bearer.strip_prefix(SESSION_BEARER).filter(|_| self.cookie_mode)?;
        (secret.len() == 64 && secret.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then_some(secret)
    }

    /// A server-session cookie as a credential: the live session row (idle and absolute lifetime, revocation, sliding renewal), resolved
    /// through the unchanged principal lookup like a token or an API key. The principal's `enabled` and `min_iat` are checked by that
    /// lookup, with the login time of the session as the issue time. Returns the session, its login family and the idle horizon.
    async fn verify_cookie_session(&self, secret: &str, shared_pool: bool) -> Result<(Session, String, i64), TransportError> {
        let lookup = self.verifier.lookup(shared_pool).await.map_err(aip_auth::AuthError::into_transport)?;
        let found = tokio::time::timeout(DB_TIMEOUT, self.store.cookie_session(lookup.client(), secret, self.slide_after)).await;
        lookup.finish().await;
        let live = found.map_err(|_| TransportError::Unavailable)?.map_err(|_| TransportError::Unavailable)?;
        let live = live.ok_or(TransportError::Rejected("auth.session_ended"))?;
        let claims = VerifiedClaims {
            issuer: self.issuer_name.clone(),
            subject: live.subject,
            issued_at: live.created_at,
            // The request is served within the horizon; the row, not this value, says when the session ends.
            expires_at: live.expires_at.min(now_secs() + KEY_SESSION_SECS),
            claims: HashMap::new(),
        };
        let session = self.verifier.session_for_verified_claims(&claims, shared_pool).await.map_err(aip_auth::AuthError::into_transport)?;
        Ok((session, live.family, live.expires_at))
    }

    async fn verify_api_key(&self, key_id: &str, secret: &str, shared_pool: bool) -> Result<Session, TransportError> {
        let invalid = TransportError::Rejected("auth.api_key_invalid");
        let lookup = self.verifier.lookup(shared_pool).await.map_err(aip_auth::AuthError::into_transport)?;
        let row = tokio::time::timeout(DB_TIMEOUT, self.store.api_key(lookup.client(), key_id)).await;
        lookup.finish().await;
        let row = row.map_err(|_| TransportError::Unavailable)?.map_err(|_| TransportError::Unavailable)?.ok_or(invalid)?;
        // Unknown key and wrong secret answer alike; the digest comparison does not exit early.
        if !pg_auth::constant_time_eq(&row.secret_hash, &PgAuthStore::api_key_digest(secret))
            || (row.issuer != self.issuer_name && self.verifier.issuer_name(&row.issuer).is_none())
        {
            return Err(TransportError::Rejected("auth.api_key_invalid"));
        }
        if row.revoked {
            return Err(TransportError::Rejected("auth.api_key_revoked"));
        }
        if row.expired {
            return Err(TransportError::Rejected("auth.api_key_expired"));
        }
        let now = now_secs();
        let horizon = now + KEY_SESSION_SECS;
        let claims = VerifiedClaims {
            issuer: row.issuer,
            subject: row.subject,
            // The key counts as issued when it was created: a revocation floor raised since then refuses it, as for a token.
            issued_at: row.created_at,
            expires_at: row.expires_at.map_or(horizon, |end| end.min(horizon)),
            claims: HashMap::new(),
        };
        self.verifier.session_for_verified_claims(&claims, shared_pool).await.map_err(aip_auth::AuthError::into_transport)
    }
}

/// The kind of credential a route policy (`auth.route_policies`) sees for the built-in accounts' own credentials: what they are, not
/// which issuer's namespace their principal lives in.
fn credential_kind(mut session: Session, kind: &str) -> Session {
    session.credential = Some(kind.to_owned());
    session
}

/// The exact row the password was checked against: same account, same hash, still active and not locked.
fn verified_login_row(current: &Account, checked: &Account) -> bool {
    current.id == checked.id && current.password_hash == checked.password_hash && !current.disabled && !current.locked
}

impl CredentialAuth for AccountsRuntime {
    fn session_cookie_name(&self) -> Option<&str> {
        self.cookie_mode.then_some(self.cookie.as_str())
    }

    fn session_cookie_clear(&self) -> Option<String> {
        self.cookie_mode.then(|| self.clear_cookie())
    }

    fn handle<'a>(&'a self, request: AuthRequest<'a>) -> Future<'a, AuthReply> {
        Box::pin(async move {
            // The routes that act for a logged-in account take its bearer; in cookie mode the marked session cookie stands in for it.
            let mailbox =
                matches!(request.route, "/auth/email/verification" | "/auth/email/verify" | "/auth/password/verification" | "/auth/password");
            let presented = (self.cookie_mode && mailbox && request.bearer.is_none() && request.session_marker)
                .then(|| refresh_cookie(&self.cookie, request.cookie))
                .flatten();
            // A cookie that no longer names a live session (idle or absolute end, logout elsewhere, a password reset) must not lock its holder
            // out of the routes that work without a session: the request is then the anonymous one, and the dead cookie is cleared.
            let mut dead_cookie = false;
            let mut cookie_bearer = None;
            if let Some(token) = presented {
                match self.verify_cookie_session(&token, true).await {
                    Ok(_) => cookie_bearer = Some(format!("{SESSION_BEARER}{token}")),
                    Err(TransportError::Unavailable) => return AuthReply::from(db(())),
                    Err(_) => dead_cookie = true,
                }
            }
            let bearer = request.bearer.or(cookie_bearer.as_deref());
            let result = match request.route {
                "/auth/check-email" => self.check_email(&request.body).await,
                "/auth/signup" => self.signup(&request.body).await,
                "/auth/login" => self.login(&request.body).await,
                "/auth/reissue" if self.cookie_mode => self.session_status(&request).await,
                "/auth/reissue" => self.reissue(request.cookie).await,
                "/auth/logout" => self.logout(&request).await,
                "/auth/email/verification" => self.send_email_code(bearer, &request.body).await,
                "/auth/email/verify" => self.verify_email_code(bearer, &request.body).await,
                "/auth/password/verification" => self.exchange_code_for_reset_token(bearer, &request.body).await,
                "/auth/password" => self.change_password(bearer, &request.body).await,
                _ => Err(Fail::Status(404, "WIRE.NOT_FOUND", "unknown_route")),
            };
            let mut reply = result.unwrap_or_else(AuthReply::from);
            if dead_cookie && reply.set_cookie.is_none() {
                reply.set_cookie = Some(self.clear_cookie());
            }
            reply
        })
    }
}

/// The authenticator the server uses when accounts are on: the unchanged JWT authenticator plus the login-session check and API keys.
pub(crate) struct AccountsAuthenticator(Arc<AccountsRuntime>);

impl Authenticator for AccountsAuthenticator {
    fn verify_session<'a>(&'a self, token: &'a str) -> Future<'a, Result<Session, TransportError>> {
        Box::pin(async move { self.0.verified(token, true).await.map(|(session, _)| session) })
    }

    fn verify_session_for_result<'a>(&'a self, token: &'a str) -> Future<'a, Result<Session, TransportError>> {
        Box::pin(async move { self.0.verified(token, false).await.map(|(session, _)| session) })
    }

    fn provision_or_verify_session<'a>(&'a self, token: &'a str) -> Future<'a, Result<Session, TransportError>> {
        Box::pin(async move {
            // Auto-provisioning is for identity-provider tokens. A token of this provider or an API key never creates a principal.
            if pg_auth::parse_api_key(token).is_some() || self.0.session_secret(token).is_some() || self.0.is_own_token(token).await {
                return self.0.verified(token, true).await.map(|(session, _)| session);
            }
            // Auto-provisioning finds an existing principal before it creates one, so it needs the same refusal as `verified`. A token
            // that does not verify falls through to the unchanged path, which reports why.
            if let Ok(claims) = self.0.verifier.verify_token(token).await {
                self.0.refuse_account_claim(&claims, false, true).await?;
            }
            self.0.verifier.provision_or_session_for(token).await.map_err(aip_auth::AuthError::into_transport)
        })
    }

    fn verify_durable<'a>(&'a self, grant: &'a DurablePrincipal) -> Future<'a, Result<(), TransportError>> {
        self.0.verifier.verify_durable(grant)
    }

    fn verify_durable_in<'a>(
        &'a self,
        grant: &'a DurablePrincipal,
        tx: &'a tokio_postgres::Transaction<'_>,
    ) -> Future<'a, Result<(), TransportError>> {
        self.0.verifier.verify_durable_in(grant, tx)
    }

    fn actor_resource<'a>(&'a self, grant: &'a DurablePrincipal) -> Future<'a, Result<Option<String>, TransportError>> {
        self.0.verifier.actor_resource(grant)
    }

    fn use_pool(&self, pool: Arc<ConnectionPool>) {
        let _ = self.0.pool.set(pool.clone());
        self.0.verifier.use_pool(pool);
    }
}

impl AccountsRuntime {
    /// Whether a token verifies and was signed with the provider's own key. Only called to route, never to trust.
    async fn is_own_token(&self, token: &str) -> bool {
        self.verifier.verify_token(token).await.is_ok_and(|claims| self.is_own(token, &claims))
    }
}

/// The `kid` of a JWT header. Read only from a token whose signature has been verified, which is what selected that key.
fn token_kid(token: &str) -> Option<String> {
    let header = URL_SAFE_NO_PAD.decode(token.split('.').next()?).ok()?;
    serde_json::from_slice::<Value>(&header).ok()?.get("kid")?.as_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argon2id_hashes_verify_and_weaker_parameters_are_flagged() {
        let hash = hash_password_blocking("correct horse battery").unwrap();
        assert!(hash.starts_with("$argon2id$"), "{hash}");
        assert_eq!(verify_password_blocking(&hash, "correct horse battery"), (true, false));
        assert_eq!(verify_password_blocking(&hash, "correct horse batterx"), (false, false));
        assert_eq!(verify_password_blocking("not a hash", "x"), (false, false));
        let weak = Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(8, 1, 1, None).unwrap());
        let salt = SaltString::encode_b64(b"0123456789abcdef").unwrap();
        let weak_hash = weak.hash_password(b"pw-pw-pw-pw", &salt).unwrap().to_string();
        assert_eq!(verify_password_blocking(&weak_hash, "pw-pw-pw-pw"), (true, true));
        assert_eq!(verify_password_blocking(&weak_hash, "other-other"), (false, false));
    }

    #[test]
    fn refresh_cookie_selection_and_clearing_use_the_same_scope() {
        let token = "ab".repeat(32);
        let header = format!("other=1; custom={token}; extra=2");
        assert_eq!(refresh_cookie("custom", Some(&header)), Some(token.clone()));
        assert_eq!(refresh_cookie("refresh_token", Some(&header)), None);
        assert_eq!(refresh_cookie("custom", Some(&format!("custom={token}; custom={token}"))), None);
        assert_eq!(refresh_cookie("custom", Some("custom=short")), None);
        assert_eq!(
            set_cookie("custom", "/auth", true, "Lax", &token, 600),
            format!("custom={token}; Max-Age=600; Path=/auth; HttpOnly; Secure; SameSite=Lax")
        );
        assert_eq!(set_cookie("custom", "/auth", true, "None", "", 0), "custom=; Max-Age=0; Path=/auth; HttpOnly; Secure; SameSite=None");
    }

    #[test]
    fn addresses_are_read_conservatively() {
        assert!(valid_email("a@b.co"));
        assert!(valid_email("first.last+tag@sub-domain.example.co.kr") && valid_email("xn--a@xn--p1ai.xn--p1ai"));
        for bad in [
            "",
            "a",
            "a@b",
            "a@b.c",
            "a@b.123",
            "@b.co",
            "a@@b.co",
            "a b@c.co",
            "a@b..co",
            "a@.co",
            "a@b.co.",
            ".a@b.co",
            "a.@b.co",
            "a..b@b.co",
            "a<b@c.co",
            "a,b@c.co",
            "a;b@c.co",
            "a\"b@c.co",
            "a(b)@c.co",
            "a'b@c.co",
            "é@b.co",
            "a@é.co",
            "a@b_c.co",
            "a@-b.co",
            "a@b-.co",
            &format!("{}@b.co", "x".repeat(65)),
            &format!("a@{}.co", "x".repeat(64)),
        ] {
            assert!(!valid_email(bad), "{bad}");
        }
    }

    #[test]
    fn the_signing_key_of_a_token_is_read_from_its_header_only() {
        let header = |json: &str| format!("{}.e30.sig", URL_SAFE_NO_PAD.encode(json));
        assert_eq!(token_kid(&header(r#"{"alg":"RS256","kid":"acct"}"#)).as_deref(), Some("acct"));
        assert_eq!(token_kid(&header(r#"{"alg":"RS256"}"#)), None);
        assert_eq!(token_kid(&header(r#"{"kid":7}"#)), None);
        assert_eq!(token_kid("not-a-token"), None);
        assert_eq!(token_kid(""), None);
    }

    #[test]
    fn codes_have_the_requested_length() {
        assert!((0..50).all(|_| AccountsRuntime::new_code(6).len() == 6 && AccountsRuntime::new_code(8).len() == 8));
        assert!(AccountsRuntime::code_of(&json!({"code": "123456"})).is_ok() && AccountsRuntime::code_of(&json!({"code": "12345678"})).is_ok());
        assert!(AccountsRuntime::code_of(&json!({"code": "1234567"})).is_err() && AccountsRuntime::code_of(&json!({"code": "12345a"})).is_err());
    }

    #[test]
    fn a_password_proof_is_bound_to_the_exact_locked_row() {
        let row = |id: &str, hash: &str, disabled: bool, locked: bool| Account {
            id: id.into(),
            email: "a@b.co".into(),
            password_hash: hash.into(),
            disabled,
            locked,
            verified: false,
        };
        let checked = row("A", "h1", false, false);
        assert!(verified_login_row(&row("A", "h1", false, false), &checked));
        assert!(!verified_login_row(&row("A", "h2", false, false), &checked));
        assert!(!verified_login_row(&row("B", "h1", false, false), &checked));
        assert!(!verified_login_row(&row("A", "h1", true, false), &checked));
        assert!(!verified_login_row(&row("A", "h1", false, true), &checked));
    }
}
