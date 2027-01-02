//! `principal revoke` with several issuers (AUTH-05, D-3): the other principals of the same actor, so a revoke that cuts one login of a
//! person is never mistaken for cutting the person off.
use super::{Config, error, idp_config};
use serde_json::{Value, json};

/// The principals that share the revoked principal's actor, when `auth.issuers` is configured (`None` otherwise, so the output of a
/// single-issuer deployment is unchanged). At most 50 are listed; `truncated` says when there were more.
pub(crate) async fn remaining(tx: &tokio_postgres::Transaction<'_>, config: &Config, issuer: &str, subject: &str) -> Result<Option<Value>, Value> {
    if config.auth.issuers.is_empty() {
        return Ok(None);
    }
    let rows = tx
        .query(
            &format!(
                "SELECT issuer, subject, enabled FROM {schema}.aip_principals \
                 WHERE actor_id = (SELECT actor_id FROM {schema}.aip_principals WHERE issuer = $1 AND subject = $2) \
                   AND NOT (issuer = $1 AND subject = $2) ORDER BY issuer, subject LIMIT 51",
                schema = config.schema
            ),
            &[&issuer, &subject],
        )
        .await
        .map_err(|_| error("PRINCIPAL_FAILED", "같은 actor의 나머지 principal 조회 실패"))?;
    let mut listed = Vec::new();
    for row in rows.iter().take(50) {
        let (other_issuer, other_subject, enabled): (String, String, bool) = (
            row.try_get(0).map_err(|_| error("PRINCIPAL_FAILED", "principal 조회 결과 오류"))?,
            row.try_get(1).map_err(|_| error("PRINCIPAL_FAILED", "principal 조회 결과 오류"))?,
            row.try_get(2).map_err(|_| error("PRINCIPAL_FAILED", "principal 조회 결과 오류"))?,
        );
        listed.push(json!({"issuer": idp_config::issuer_label(config, &other_issuer), "subject": other_subject, "enabled": enabled}));
    }
    Ok(Some(json!({"principals": listed, "truncated": rows.len() > 50})))
}
