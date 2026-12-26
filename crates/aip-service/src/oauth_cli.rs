//! `aip service oauth` (HTTP-06): operator tools for the stored user OAuth links. They run with the service's runtime role (the
//! tables are plain DML), read the same `user_oauth` configuration the server does and never print a token, a key or a frame.
//!
//! - `list` pages through the links with their provider, scopes, expiry, state and the key their frames name.
//! - `unlink` deletes one link, revoking it at the provider unless `--no-revoke`.
//! - `rekey` re-encrypts every stored token under the active key, so a key rotation needs no user to authorize again.
use crate::diagnostics::error;
use crate::{Config, OauthCommand};
use aip_execution::user_oauth::UserOAuth;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

const WORK_BUDGET: Duration = Duration::from_secs(900);

fn owner_digest(issuer: &str, subject: &str, actor: &str) -> String {
    // The same digest the server derives from a verified principal (`durable::owner`, `mysql_jobs::owner`); the revocation
    // floor is not part of it.
    let actor: Value = match actor.parse::<i64>() {
        Ok(number) => json!(number),
        Err(_) => json!(actor),
    };
    spike_v1_fixture::digest(&json!([issuer, subject, actor, 0]))
}

/// The owner an operator named: a stored digest, or the principal the digest is made from.
fn resolve_owner(
    config: &Config,
    owner: Option<String>,
    subject: Option<String>,
    actor: Option<String>,
    issuer: Option<String>,
) -> Result<Option<String>, Value> {
    match (owner, subject, actor) {
        (None, None, None) => Ok(None),
        (Some(owner), None, None) if owner.len() <= 128 && owner.bytes().all(|byte| byte.is_ascii_alphanumeric()) => Ok(Some(owner)),
        (None, Some(subject), Some(actor)) => {
            let issuer = issuer.unwrap_or_else(|| config.auth.issuer.clone());
            Ok(Some(owner_digest(&issuer, &subject, &actor)))
        }
        _ => Err(error("BAD_ARGUMENT", "--owner(저장된 digest) 하나, 또는 --subject와 --actor(필요하면 --issuer)를 함께 지정해야 함")),
    }
}

pub(crate) async fn execute(service: Arc<UserOAuth>, config: &Config, command: OauthCommand) -> Result<Value, Value> {
    let failed = |code: &str, message: &str| error(code, message);
    let work = async {
        match command {
            OauthCommand::List { provider, owner, subject, actor, issuer, limit, after_owner, after_provider } => {
                let owner = resolve_owner(config, owner, subject, actor, issuer)?;
                let after = match (&after_owner, &after_provider) {
                    (Some(owner), Some(provider)) => Some((owner.as_str(), provider.as_str())),
                    (None, None) => None,
                    _ => return Err(failed("BAD_ARGUMENT", "--after-owner와 --after-provider는 함께 지정해야 함")),
                };
                let links = service
                    .list_links(provider.as_deref(), owner.as_deref(), after, limit.clamp(1, 1000))
                    .await
                    .map_err(|_| failed("OAUTH_FAILED", "저장된 link를 읽지 못함"))?;
                let next = (links.len() == limit.clamp(1, 1000))
                    .then(|| links.last().map(|last| json!({"owner":last.owner,"provider":last.provider})))
                    .flatten();
                let links: Vec<Value> = links
                    .iter()
                    .map(|link| {
                        json!({"owner":link.owner,"provider":link.provider,"scopes":link.scopes,"expiresAt":link.expires_at,
                               "needsReauthorization":link.needs_reauthorization,"hasRefreshToken":link.has_refresh_token,
                               "key":link.key,"readable":link.readable})
                    })
                    .collect();
                Ok(json!({"ok":true,"links":links,"next":next}))
            }
            OauthCommand::Unlink { provider, owner, subject, actor, issuer, no_revoke } => {
                let owner = resolve_owner(config, owner, subject, actor, issuer)?
                    .ok_or_else(|| failed("BAD_ARGUMENT", "--owner 또는 --subject와 --actor가 필요함"))?;
                let (unlinked, revoked) = service.unlink_with(&owner, &provider, !no_revoke).await.map_err(|error_kind| match error_kind {
                    aip_execution::user_oauth::Error::UnknownProvider => failed("OAUTH_UNKNOWN_PROVIDER", "설정에 없는 provider"),
                    _ => failed("OAUTH_FAILED", "link를 지우지 못함"),
                })?;
                Ok(json!({"ok":true,"unlinked":unlinked,"revoked":revoked}))
            }
            OauthCommand::Rekey { dry_run } => {
                let report = service.rekey(dry_run).await.map_err(|_| failed("OAUTH_FAILED", "재암호화를 끝내지 못함"))?;
                let clean = report.unreadable == 0 && report.raced == 0;
                let summary = json!({"ok":clean,"dryRun":dry_run,"scanned":report.scanned,"rewritten":report.rewritten,"alreadyCurrent":report.current,
                          "withoutTokens":report.empty,"unreadable":report.unreadable,"raced":report.raced});
                // An unreadable or raced row is not a finished rotation: the exit status says so (the report is on stderr).
                if clean { Ok(summary) } else { Err(summary) }
            }
        }
    };
    tokio::time::timeout(WORK_BUDGET, work).await.map_err(|_| error("OAUTH_FAILED", "작업 기한 초과"))?
}

async fn service_from(config: &Config) -> Result<Arc<UserOAuth>, Value> {
    crate::user_oauth_config::build(config.user_oauth.as_ref(), &config.schema)
        .await?
        .ok_or_else(|| error("OAUTH_UNAVAILABLE", "service.json에 user_oauth 설정이 없음"))
}

pub(crate) async fn run(config: Config, command: OauthCommand) -> Result<Value, Value> {
    let service = service_from(&config).await?;
    let url = crate::database_url(&config)?;
    let infra = aip_execution::infrastructure_schema(&config.schema).map_err(|_| error("OAUTH_FAILED", "schema 이름 오류"))?;
    let pool = Arc::new(
        spike_v6_transport::pool::ConnectionPool::new(url, spike_v6_transport::pool::PoolOptions { max_size: 2, ..Default::default() })
            .map_err(|_| error("DB_CONNECT", "DB 연결 설정 오류"))?,
    );
    let store = spike_v6_transport::user_oauth_store::PgUserOAuthStore::new(pool, &infra).map_err(|_| error("OAUTH_FAILED", "저장소 설정 오류"))?;
    service.install_store(Arc::new(store));
    execute(service, &config, command).await
}

#[cfg(feature = "mysql")]
pub(crate) async fn run_mysql(config: Config, command: OauthCommand) -> Result<Value, Value> {
    let service = service_from(&config).await?;
    let url = crate::database_url(&config)?;
    let driver = crate::mysql_service::driver_for(&config, &url)?;
    let store =
        aip_migrate::mysql_user_oauth::MysqlUserOAuthStore::new(driver, &config.schema).map_err(|_| error("OAUTH_FAILED", "저장소 설정 오류"))?;
    store.check_storage().await.map_err(|_| error("OAUTH_FAILED", "user_oauth 저장소 테이블이 없음"))?;
    service.install_store(Arc::new(store));
    execute(service, &config, command).await
}
