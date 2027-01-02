//! `aip service accounts` and `aip service api-key`: operator administration of the built-in account provider. Runs with the
//! migration role, like `aip service privacy`. Nothing here prints a password, a password hash or a stored key digest; an API key's
//! bearer value is printed exactly once, by `issue` and `rotate`.
use crate::diagnostics::error;
use crate::idp_config;
use crate::pg_accounts::{ActorSetup, CreateFail, create_account, hash_password_blocking, valid_email};
use crate::{Config, migrate_database_url};
use aip_migrate::pg_auth::PgAuthStore;
use clap::Subcommand;
use serde_json::{Value, json};
use spike_v2_read::sqlgen;
use std::time::Duration;

#[derive(Subcommand)]
pub enum AccountsCommand {
    /// Create an account. This is how accounts are added while `accounts.signup` is `closed`. The password is read from the named
    /// environment variable, never from an argument, so it is not in the process list or the shell history.
    Create {
        #[arg(long)]
        email: String,
        /// The display name, when `accounts.actor_fields.display_name` is set
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        password_env: String,
    },
    /// Show an account's id (the principal subject), whether it is disabled and whether its mailbox was confirmed
    Show {
        #[arg(long)]
        email: String,
    },
    /// Disable an account: login is refused, every session ends, and its principal is revoked (tokens issued before now stop working)
    Disable {
        #[arg(long)]
        email: String,
    },
    /// Enable a disabled account again. Sessions and tokens that ended stay ended.
    Enable {
        #[arg(long)]
        email: String,
    },
}

#[derive(Subcommand)]
pub enum ApiKeyCommand {
    /// Issue an API key bound to an existing principal (`--subject` is the subject of its `aip service principal bind`, or an account id).
    /// The key never has more authority than that principal. The bearer value is printed once and is not stored.
    Issue {
        #[arg(long)]
        subject: String,
        #[arg(long)]
        label: Option<String>,
        /// Lifetime in days; at most `accounts.api_keys.max_lifetime_days`, which is also the default
        #[arg(long)]
        ttl_days: Option<u32>,
        /// The issuer of the principal: omitted for a built-in account (its issuer, `accounts.issuer` or `auth.issuer`), or `default`, an
        /// `auth.issuers[].name` or an exact issuer value for a service account bound to an external identity's `(issuer, subject)`.
        #[arg(long)]
        issuer: Option<String>,
    },
    /// List keys (id, principal, label, expiry, state). Never a secret.
    List {
        #[arg(long)]
        subject: Option<String>,
    },
    /// Issue a new key for the same principal and revoke the old one at once
    Rotate {
        #[arg(long)]
        key_id: String,
        #[arg(long)]
        ttl_days: Option<u32>,
    },
    /// Revoke a key
    Revoke {
        #[arg(long)]
        key_id: String,
    },
}

const DEPLOYED: crate::deployed::Caller = crate::deployed::Caller { code: "ACCOUNTS_FAILED", unreadable: "배포 facts 읽기 실패" };

struct Context {
    db: spike_v2_read::OwnedConnection,
    store: PgAuthStore,
}

async fn connect(config: &Config) -> Result<Context, Value> {
    let accounts = config.accounts.as_ref().ok_or_else(|| error("ACCOUNTS_UNAVAILABLE", "service.json에 accounts 설정이 없음"))?;
    let checked = accounts.check().map_err(|reason| error("ACCOUNTS_CONFIG", reason))?;
    let infra = aip_execution::infrastructure_schema(&config.schema).map_err(|_| error("ACCOUNTS_FAILED", "schema 이름 오류"))?;
    let db = tokio::time::timeout(Duration::from_secs(5), spike_v2_read::connect_owned_with_url(&migrate_database_url(config)?))
        .await
        .map_err(|_| error("DB_CONNECT", "DB 연결 기한 초과"))?
        .map_err(|_| error("DB_CONNECT", "DB 연결 실패"))?;
    let present: bool = db
        .query_one(
            "SELECT to_regclass($1) IS NOT NULL AND to_regclass($2) IS NOT NULL",
            &[&format!("{infra}.aip_accounts"), &format!("{infra}.aip_api_keys")],
        )
        .await
        .map_err(|_| error("ACCOUNTS_FAILED", "계정 테이블 확인 실패"))?
        .get(0);
    if !present {
        return Err(error("ACCOUNTS_UNAVAILABLE", "계정 테이블이 없음: aip service provision을 먼저 실행"));
    }
    let store = PgAuthStore::new(infra, checked.policy, 5).map_err(|_| error("ACCOUNTS_CONFIG", "세션 정책이 올바르지 않음"))?;
    Ok(Context { db, store })
}

const OPERATION: Duration = Duration::from_secs(30);

pub(crate) async fn run_accounts(config: Config, command: AccountsCommand) -> Result<Value, Value> {
    tokio::time::timeout(OPERATION, accounts(config, command))
        .await
        .map_err(|_| error("ACCOUNTS_UNSETTLED", "계정 변경 결과 불명; 상태 확인 필요"))?
}

pub(crate) async fn run_api_key(config: Config, command: ApiKeyCommand) -> Result<Value, Value> {
    tokio::time::timeout(OPERATION, api_key(config, command))
        .await
        .map_err(|_| error("API_KEY_UNSETTLED", "API key 변경 결과 불명; 상태 확인 필요"))?
}

async fn accounts(config: Config, command: AccountsCommand) -> Result<Value, Value> {
    let failed = |message: &str| error("ACCOUNTS_FAILED", message);
    let Context { mut db, store, .. } = connect(&config).await?;
    let settings = config.accounts.as_ref().ok_or_else(|| failed("accounts 설정 없음"))?;
    match command {
        AccountsCommand::Create { email, name, password_env } => {
            if !valid_email(&email) {
                return Err(error("BAD_ACCOUNT", "이메일 형식이 올바르지 않음"));
            }
            let password = crate::secrets::var(&password_env).map_err(|_| error("BAD_ACCOUNT", "password-env가 가리키는 환경 변수가 없음"))?;
            if !(settings.password.min_chars..=settings.password.max_chars).contains(&password.chars().count()) {
                return Err(error("BAD_ACCOUNT", "비밀번호 길이가 accounts.password 범위를 벗어남"));
            }
            let facts = crate::deployed::read(&*db, &config.schema, false, DEPLOYED).await?;
            sqlgen::try_set_schema(&config.schema).map_err(|_| failed("schema 이름 오류"))?;
            let actor = ActorSetup::build(settings, &facts, &config.schema, config.wire.id_wire())?;
            if name.is_some() != actor.takes_name {
                return Err(error("BAD_ACCOUNT", "--name은 accounts.actor_fields.display_name이 있을 때만, 그리고 그때는 반드시 필요함"));
            }
            if name.as_deref().is_some_and(|name| !(settings.name.min_chars..=settings.name.max_chars).contains(&name.chars().count())) {
                return Err(error("BAD_ACCOUNT", "이름 길이가 accounts.name 범위를 벗어남"));
            }
            let hash = tokio::task::spawn_blocking(move || hash_password_blocking(&password))
                .await
                .map_err(|_| failed("해시 실패"))?
                .map_err(|_| failed("해시 실패"))?;
            let tx = db.transaction().await.map_err(|_| failed("트랜잭션 시작 실패"))?;
            let id = create_account(&tx, &store, &actor, idp_config::accounts_issuer(&config), &email, name.as_deref(), &hash).await.map_err(
                |failure| match failure {
                    CreateFail::Duplicate => error("ACCOUNT_EXISTS", "이미 있는 이메일"),
                    CreateFail::Invalid => error("BAD_ACCOUNT", "정의가 받아들이지 않는 값(이름 범위 등)"),
                    CreateFail::Database => failed("계정 생성 실패(actor 테이블·권한 확인)"),
                },
            )?;
            tx.commit().await.map_err(|_| error("ACCOUNTS_UNSETTLED", "커밋 결과 불명; `accounts show`로 확인"))?;
            Ok(json!({"ok": true, "id": id, "email": email}))
        }
        AccountsCommand::Show { email } => {
            let account = store.account_by_email(&*db, &email).await.map_err(|_| failed("계정 조회 실패"))?;
            Ok(match account {
                Some(account) => {
                    json!({"ok": true, "found": true, "id": account.id, "disabled": account.disabled, "emailVerified": account.verified})
                }
                None => json!({"ok": true, "found": false}),
            })
        }
        AccountsCommand::Disable { email } => set_disabled(&mut db, &store, &config, &email, true).await,
        AccountsCommand::Enable { email } => set_disabled(&mut db, &store, &config, &email, false).await,
    }
}

async fn set_disabled(
    db: &mut spike_v2_read::OwnedConnection,
    store: &PgAuthStore,
    config: &Config,
    email: &str,
    disabled: bool,
) -> Result<Value, Value> {
    let failed = |message: &str| error("ACCOUNTS_FAILED", message);
    let tx = db.transaction().await.map_err(|_| failed("트랜잭션 시작 실패"))?;
    let account = store
        .account_by_email(&tx, email)
        .await
        .map_err(|_| failed("계정 조회 실패"))?
        .ok_or_else(|| error("ACCOUNT_NOT_FOUND", "해당 이메일의 계정이 없음"))?;
    store.set_disabled(&tx, &account.id, disabled).await.map_err(|_| failed("계정 변경 실패"))?;
    let schema = &config.schema;
    if disabled {
        store.revoke_subject(&tx, &account.id, "account_disabled").await.map_err(|_| failed("세션 종료 실패"))?;
        store.clear_challenges(&tx, &account.id).await.map_err(|_| failed("인증 번호 삭제 실패"))?;
        // The same revocation `aip service principal revoke` makes: tokens issued before now stop working.
        tx.execute(
            &format!("UPDATE {schema}.aip_principals SET enabled=false,min_iat=GREATEST(min_iat,floor(extract(epoch FROM clock_timestamp()))::bigint+1) WHERE issuer=$1 AND subject=$2"),
            &[&idp_config::accounts_issuer(config), &account.id],
        )
        .await
        .map_err(|_| failed("principal 폐기 실패"))?;
    } else {
        tx.execute(
            &format!("UPDATE {schema}.aip_principals SET enabled=true WHERE issuer=$1 AND subject=$2"),
            &[&idp_config::accounts_issuer(config), &account.id],
        )
        .await
        .map_err(|_| failed("principal 복구 실패"))?;
    }
    tx.commit().await.map_err(|_| error("ACCOUNTS_UNSETTLED", "커밋 결과 불명; `accounts show`로 확인"))?;
    if !disabled {
        // A disable raised the principal's `min_iat` floor to the next second. Enabling returns once that second has passed, so the
        // first login after `enable` is not refused for a token that would be issued below the floor.
        let wait = db
            .query_one(
                &format!(
                    "SELECT COALESCE(MAX(min_iat), 0) - floor(extract(epoch FROM clock_timestamp()))::bigint FROM {schema}.aip_principals WHERE issuer=$1 AND subject=$2"
                ),
                &[&idp_config::accounts_issuer(config), &account.id],
            )
            .await
            .ok()
            .and_then(|row| row.try_get::<_, i64>(0).ok())
            .unwrap_or(0);
        if (0..=5).contains(&wait) {
            tokio::time::sleep(Duration::from_millis(u64::try_from(wait).unwrap_or(0) * 1000 + 100)).await;
        }
    }
    Ok(json!({"ok": true, "id": account.id, "disabled": disabled}))
}

async fn api_key(config: Config, command: ApiKeyCommand) -> Result<Value, Value> {
    let failed = |message: &str| error("API_KEY_FAILED", message);
    let Context { mut db, store, .. } = connect(&config).await?;
    let settings = config.accounts.as_ref().ok_or_else(|| failed("accounts 설정 없음"))?;
    if !settings.api_keys.enabled && !matches!(command, ApiKeyCommand::List { .. } | ApiKeyCommand::Revoke { .. }) {
        return Err(error("API_KEYS_DISABLED", "accounts.api_keys.enabled가 false임"));
    }
    let max_days = settings.api_keys.max_lifetime_days;
    let ttl_secs = |days: Option<u32>| -> Result<i64, Value> {
        let days = days.unwrap_or(max_days);
        if days == 0 || days > max_days {
            return Err(error("BAD_API_KEY", "ttl-days는 1 이상 accounts.api_keys.max_lifetime_days 이하여야 함"));
        }
        Ok(i64::from(days) * 86_400)
    };
    let schema = config.schema.clone();
    match command {
        ApiKeyCommand::Issue { subject, label, ttl_days, issuer } => {
            let issuer = idp_config::resolve_key_issuer(&config, issuer.as_deref()).map_err(|reason| error("BAD_API_KEY", reason))?;
            let ttl = ttl_secs(ttl_days)?;
            if label.as_deref().is_some_and(|label| label.is_empty() || label.len() > 100 || label.chars().any(char::is_control)) {
                return Err(error("BAD_API_KEY", "label이 올바르지 않음"));
            }
            let tx = db.transaction().await.map_err(|_| failed("트랜잭션 시작 실패"))?;
            require_enabled_principal(&tx, &schema, &issuer, &subject).await?;
            let issued = store.issue_api_key(&tx, &issuer, &subject, label.as_deref(), Some(ttl)).await.map_err(|_| failed("key 발급 실패"))?;
            tx.commit().await.map_err(|_| error("API_KEY_UNSETTLED", "커밋 결과 불명; `api-key list`로 확인"))?;
            Ok(json!({"ok": true, "keyId": issued.key_id, "apiKey": issued.token, "expiresAt": issued.expires_at, "subject": subject}))
        }
        ApiKeyCommand::List { subject } => {
            let keys = store.list_api_keys(&*db, subject.as_deref()).await.map_err(|_| failed("key 조회 실패"))?;
            Ok(json!({"ok": true, "keys": keys}))
        }
        ApiKeyCommand::Rotate { key_id, ttl_days } => {
            let ttl = ttl_secs(ttl_days)?;
            let tx = db.transaction().await.map_err(|_| failed("트랜잭션 시작 실패"))?;
            let rotated = store.rotate_api_key(&tx, &key_id, Some(ttl)).await.map_err(|_| failed("key 회전 실패"))?;
            let Some((issued, subject)) = rotated else {
                return Err(error("API_KEY_NOT_FOUND", "회전할 수 있는 key가 없음(없거나 이미 폐기·만료됨)"));
            };
            // A key of a revoked principal is not rotated into a fresh one: the whole transaction is dropped. The new key carries the old
            // key's issuer, which is what the principal is looked up under.
            let infra = aip_execution::infrastructure_schema(&schema).map_err(|_| failed("schema 이름 오류"))?;
            let issuer: String = tx
                .query_one(&format!("SELECT issuer FROM {infra}.aip_api_keys WHERE key_id = $1"), &[&issued.key_id])
                .await
                .and_then(|row| row.try_get(0))
                .map_err(|_| failed("key 조회 실패"))?;
            require_enabled_principal(&tx, &schema, &issuer, &subject).await?;
            tx.commit().await.map_err(|_| error("API_KEY_UNSETTLED", "커밋 결과 불명; `api-key list`로 확인"))?;
            Ok(
                json!({"ok": true, "keyId": issued.key_id, "apiKey": issued.token, "expiresAt": issued.expires_at, "subject": subject, "revoked": key_id}),
            )
        }
        ApiKeyCommand::Revoke { key_id } => {
            let changed = store.revoke_api_key(&*db, &key_id, "operator").await.map_err(|_| failed("key 폐기 실패"))?;
            if !changed {
                return Err(error("API_KEY_NOT_FOUND", "폐기할 수 있는 key가 없음(없거나 이미 폐기됨)"));
            }
            Ok(json!({"ok": true, "keyId": key_id, "revoked": true}))
        }
    }
}

async fn require_enabled_principal(tx: &tokio_postgres::Transaction<'_>, schema: &str, issuer: &str, subject: &str) -> Result<(), Value> {
    let row = tx
        .query_opt(&format!("SELECT enabled FROM {schema}.aip_principals WHERE issuer=$1 AND subject=$2 FOR SHARE"), &[&issuer, &subject])
        .await
        .map_err(|_| error("API_KEY_FAILED", "principal 조회 실패"))?;
    match row.map(|row| row.get::<_, bool>(0)) {
        Some(true) => Ok(()),
        Some(false) => Err(error("PRINCIPAL_DISABLED", "폐기된 principal에는 API key를 발급할 수 없음")),
        None => Err(error("PRINCIPAL_NOT_FOUND", "연결된 principal이 없음: 먼저 `aip service principal bind`로 service account를 연결한다")),
    }
}
