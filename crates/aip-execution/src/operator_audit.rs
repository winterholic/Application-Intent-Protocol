//! SEC-11: operator maintenance commands (`aip service rekey`, the `backfill-*` family) leave rows in the business audit table.
//!
//! These commands run outside any request, under the migration role, so they never reach the transition audit that
//! `/apply`, extensions and jobs write. A row here has `via = 'operator'`, no actor id (an operator is not a principal of the
//! application), the operator's declared name in `operator`, the database role that did the work in the detail
//! (`dbRole`, which the database authenticated, unlike the declared name), a `$`-prefixed transition that cannot collide with a
//! declared one, and a trace id: the caller's `TRACEPARENT` environment variable when it holds a valid W3C value (so a scheduler
//! that already traces the job correlates), otherwise one generated for the command.
//!
//! The detail never holds a key, a secret or a row value: counts, digests, scope kinds and the ids the command itself returns.
use serde_json::Value;
use tokio_postgres::GenericClient;

use crate::trace_context::TraceContext;

/// Longest operator name kept; a longer or unsafe `AIP_OPERATOR` is ignored in favour of the login name.
const MAX_OPERATOR: usize = 128;

fn safe_name(value: &str) -> bool {
    (1..=MAX_OPERATOR).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'@' | b'+'))
}

/// Who ran the command: `AIP_OPERATOR`, else the login name (`USER`, `LOGNAME`), else `unknown`. The value is a declaration of the
/// process environment, not an authentication; the authenticated identity is the database role recorded next to it.
pub fn operator_identity() -> String {
    ["AIP_OPERATOR", "USER", "LOGNAME"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| safe_name(value))
        .unwrap_or_else(|| "unknown".to_string())
}

/// The trace of one operator command: `TRACEPARENT` when valid, otherwise a new trace.
pub fn command_trace() -> TraceContext {
    std::env::var("TRACEPARENT").ok().and_then(|value| TraceContext::parse(&value)).unwrap_or_else(TraceContext::generate)
}

/// Writes one operator audit row (`request_key` is the command's own idempotency handle, such as a backfill step key), in the caller's transaction when `db` is one. `Ok(false)` means the deployment has no audit table
/// yet (no server has started on this schema and nobody ran `provision`), so nothing could be recorded; the command reports it.
/// A table that exists without the operator columns is an error: the command must not run unrecorded on an audited deployment.
pub async fn record(
    db: &impl GenericClient,
    deployment_schema: &str,
    resource: &str,
    transition: &str,
    request_key: Option<&str>,
    detail: &Value,
    trace_id: &str,
) -> Result<bool, String> {
    let infra = crate::infrastructure_schema(deployment_schema).map_err(|e| e.to_string())?;
    let table = format!("{infra}.aip_audit");
    let probe = db
        .query_one(
            "SELECT to_regclass($1) IS NOT NULL, \
             (SELECT count(*) FROM pg_catalog.pg_attribute WHERE attrelid = to_regclass($1) AND attname IN ('trace_id','operator') AND NOT attisdropped)",
            &[&table],
        )
        .await
        .map_err(|_| "audit table lookup failed".to_string())?;
    if !probe.get::<_, bool>(0) {
        return Ok(false);
    }
    if probe.get::<_, i64>(1) != 2 {
        return Err("the audit table lacks its operator columns; run `aip service provision` with the migration role".into());
    }
    let operator = operator_identity();
    db.execute(
        &format!(
            "INSERT INTO {table}(actor_id, via, request_key, resource, transition, target_id, before, after, trace_id, operator) \
             VALUES (NULL, 'operator', $6, $1, $2, NULL, '{{}}'::jsonb, $3::jsonb || jsonb_build_object('dbRole', session_user::text), $4, $5)"
        ),
        &[&resource, &transition, &detail, &trace_id, &operator, &request_key],
    )
    .await
    .map_err(|_| "audit row could not be written".to_string())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operator_names_are_short_safe_tokens() {
        assert!(safe_name("alice@example.com"));
        assert!(safe_name("ops-bot_1"));
        assert!(!safe_name(""));
        assert!(!safe_name("two words"));
        assert!(!safe_name("quote'"));
        assert!(!safe_name(&"a".repeat(MAX_OPERATOR + 1)));
    }

    #[test]
    fn a_valid_traceparent_is_adopted_and_anything_else_starts_a_trace() {
        // SAFETY of env mutation: single test touching TRACEPARENT in this crate's unit tests.
        unsafe { std::env::set_var("TRACEPARENT", "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01") };
        assert_eq!(command_trace().trace_id(), "0af7651916cd43dd8448eb211c80319c");
        unsafe { std::env::set_var("TRACEPARENT", "garbage") };
        assert_eq!(command_trace().trace_id().len(), 32);
        unsafe { std::env::remove_var("TRACEPARENT") };
    }
}
