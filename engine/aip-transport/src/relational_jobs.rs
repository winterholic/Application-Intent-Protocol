//! Adapter-owned durable execution. The transport retains authentication, contract and request limits;
//! the provider owns its database transactions, leases and worker lifetime.
use crate::auth::DurablePrincipal;
use crate::triggers::ServicePrincipal;
use serde_json::Value;
use spike_v2_read::backend::BackendFuture;
use std::sync::Arc;

/// Adapter requests use the transport's key grammar, including Unicode and invisible-character rejection.
pub fn valid_key(key: &str) -> bool {
    crate::valid_key(key)
}

/// Salt of the extension bundle digest on both adapters' managed execution. `/2` covers nested module files; see
/// `extension_file_digests`. A deployment upgraded across this change reports `WIRE.IMPLEMENTATION_CHANGED` once for an
/// in-flight durable job, because the stored implementation value of every job accepted before the upgrade was computed over
/// the top-level files only.
pub const MANAGED_EXECUTION_SALT: &str = "aip-managed-execution/2";

const EXTENSION_BUNDLE_BYTES: usize = 32 << 20;
const EXTENSION_BUNDLE_FILES: usize = 4096;
const EXTENSION_BUNDLE_DEPTH: usize = 16;

/// Digest of every module file below the extension directory: `.mjs`, `.js`, `.cjs`, `.json` and `.py` files at any depth,
/// each named by its path relative to `dir` with `/` separators. `node_modules`, `__pycache__` and dot-directories are not
/// part of the bundle (installed packages are pinned by the deployer, see MANAGED-EXECUTION.md). A symlink that leaves `dir`
/// is an implementation change, not a file. The whole walk is bounded: 32 MiB, 4096 files, 16 directory levels
/// (`WIRE.COST_EXCEEDED`). `dir` must already be canonical.
pub fn extension_file_digests(dir: &std::path::Path) -> Result<Vec<Value>, &'static str> {
    fn walk(
        root: &std::path::Path,
        dir: &std::path::Path,
        depth: usize,
        bytes: &mut usize,
        out: &mut Vec<(String, Vec<u8>)>,
    ) -> Result<(), &'static str> {
        if depth > EXTENSION_BUNDLE_DEPTH {
            return Err("WIRE.COST_EXCEEDED");
        }
        let mut entries = std::fs::read_dir(dir)
            .map_err(|_| "WIRE.DB_UNAVAILABLE")?
            .map(|entry| entry.map(|e| e.path()))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| "WIRE.DB_UNAVAILABLE")?;
        entries.sort();
        for path in entries {
            let name = path.file_name().and_then(|n| n.to_str()).ok_or("WIRE.BAD_CONFIGURATION")?.to_owned();
            let kind = std::fs::symlink_metadata(&path).map_err(|_| "WIRE.DB_UNAVAILABLE")?.file_type();
            if kind.is_dir() {
                if name == "node_modules" || name == "__pycache__" || name.starts_with('.') {
                    continue;
                }
                walk(root, &path, depth + 1, bytes, out)?;
                continue;
            }
            let module = path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e, "mjs" | "js" | "cjs" | "json" | "py"));
            if !module {
                continue;
            }
            // A symlink to a file is followed only when its target stays inside the extension directory.
            let canonical = path.canonicalize().map_err(|_| "WIRE.DB_UNAVAILABLE")?;
            if !canonical.starts_with(root) || !canonical.is_file() {
                return Err("WIRE.IMPLEMENTATION_CHANGED");
            }
            let content = std::fs::read(&canonical).map_err(|_| "WIRE.DB_UNAVAILABLE")?;
            *bytes = bytes.saturating_add(content.len());
            if *bytes > EXTENSION_BUNDLE_BYTES || out.len() >= EXTENSION_BUNDLE_FILES {
                return Err("WIRE.COST_EXCEEDED");
            }
            let relative = path.strip_prefix(root).map_err(|_| "WIRE.BAD_CONFIGURATION")?;
            let relative = relative.components().map(|c| c.as_os_str().to_str().ok_or("WIRE.BAD_CONFIGURATION")).collect::<Result<Vec<_>, _>>()?;
            out.push((relative.join("/"), content));
        }
        Ok(())
    }
    let mut files = Vec::new();
    let mut bytes = 0usize;
    walk(dir, dir, 0, &mut bytes, &mut files)?;
    Ok(files.into_iter().map(|(name, content)| serde_json::json!([name, spike_v1_fixture::digest(&serde_json::json!(content))])).collect())
}

/// The parent's output obeys its declared contract like any job output. A value that does not is a failure, never delivered.
pub fn checked_workflow_finish(
    facts: &Value,
    wire: spike_v2_read::id_wire::IdWire,
    operation: &str,
    finish: aip_execution::workflow::Finish,
) -> aip_execution::workflow::Finish {
    let aip_execution::workflow::Finish::Succeeded(output) = &finish else { return finish };
    if serde_json::to_vec(output).map_or(true, |bytes| bytes.len() > 1 << 20) {
        return aip_execution::workflow::Finish::Failed("WIRE.OUTPUT_TOO_LARGE".into());
    }
    match spike_v4_worker::validate_output_record(facts, &facts["operations"][operation]["output"], output, wire) {
        Ok(()) => finish,
        Err(_) => aip_execution::workflow::Finish::Failed("WIRE.OUTPUT_INVALID".into()),
    }
}

/// Declared `priority` per worker-run operation: low 0, normal 1 (the default, so it is not listed), high 2.
pub fn claim_priorities(facts: &Value) -> Vec<(String, i32)> {
    let mut levels = vec![];
    if let Some(operations) = facts["operations"].as_object() {
        for (name, operation) in operations {
            match operation["priority"].as_str() {
                Some("low") => levels.push((name.clone(), 0)),
                Some("high") => levels.push((name.clone(), 2)),
                _ => {}
            }
        }
    }
    levels
}

#[cfg(test)]
mod extension_bundle_tests {
    use super::*;

    fn tree() -> (std::path::PathBuf, std::path::PathBuf) {
        let base = std::env::temp_dir().join(format!("aip-bundle-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("ext");
        std::fs::create_dir_all(dir.join("lib/deep")).unwrap();
        std::fs::write(dir.join("job.mjs"), "export default 1").unwrap();
        std::fs::write(dir.join("lib/math.mjs"), "export const a = 1").unwrap();
        std::fs::write(dir.join("lib/deep/x.py"), "A = 1").unwrap();
        let dir = dir.canonicalize().unwrap();
        (base, dir)
    }

    #[test]
    fn a_nested_module_change_changes_the_digest_and_unrelated_files_do_not() {
        let (base, dir) = tree();
        let before = extension_file_digests(&dir).unwrap();
        let names: Vec<_> = before.iter().map(|f| f[0].as_str().unwrap().to_owned()).collect();
        assert_eq!(names, ["job.mjs", "lib/deep/x.py", "lib/math.mjs"]);
        // Not module files: notes, caches and installed packages are outside the bundle.
        std::fs::write(dir.join("README.md"), "notes").unwrap();
        std::fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
        std::fs::write(dir.join("node_modules/pkg/index.js"), "x").unwrap();
        std::fs::create_dir_all(dir.join("__pycache__")).unwrap();
        std::fs::write(dir.join("__pycache__/m.py"), "x").unwrap();
        std::fs::create_dir_all(dir.join(".hidden")).unwrap();
        std::fs::write(dir.join(".hidden/m.py"), "x").unwrap();
        assert_eq!(extension_file_digests(&dir).unwrap(), before);
        std::fs::write(dir.join("lib/deep/x.py"), "A = 2").unwrap();
        assert_ne!(extension_file_digests(&dir).unwrap(), before);
        std::fs::write(dir.join("lib/deep/x.py"), "A = 1").unwrap();
        assert_eq!(extension_file_digests(&dir).unwrap(), before);
        std::fs::write(dir.join("lib/new.mjs"), "x").unwrap();
        assert_ne!(extension_file_digests(&dir).unwrap(), before);
        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_leaving_the_directory_is_an_implementation_change_and_directory_links_are_not_followed() {
        let (base, dir) = tree();
        std::fs::write(base.join("outside.py"), "SECRET = 1").unwrap();
        std::os::unix::fs::symlink(base.join("outside.py"), dir.join("lib/escape.py")).unwrap();
        assert_eq!(extension_file_digests(&dir), Err("WIRE.IMPLEMENTATION_CHANGED"));
        std::fs::remove_file(dir.join("lib/escape.py")).unwrap();
        std::os::unix::fs::symlink(&base, dir.join("lib/up")).unwrap();
        assert!(extension_file_digests(&dir).is_ok(), "a directory symlink is skipped, not walked");
        std::os::unix::fs::symlink(dir.join("job.mjs"), dir.join("alias.mjs")).unwrap();
        assert!(extension_file_digests(&dir).unwrap().iter().any(|f| f[0] == "alias.mjs"));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn the_walk_is_bounded() {
        let (base, dir) = tree();
        let mut deep = dir.clone();
        for level in 0..=EXTENSION_BUNDLE_DEPTH + 1 {
            deep = deep.join(format!("d{level}"));
        }
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("m.py"), "x").unwrap();
        assert_eq!(extension_file_digests(&dir), Err("WIRE.COST_EXCEEDED"));
        let _ = std::fs::remove_dir_all(base);
    }
}

/// Bind the verified stored grant to the actor and owner of the claimed run.
/// A valid grant belonging to another principal is not authority for this run.
pub fn check_job_grant_identity(grant: &DurablePrincipal, actor: i64, owner: &str) -> Result<(), &'static str> {
    if grant.actor_id != actor || crate::durable::owner(grant) != owner {
        return Err("WIRE.UNAUTHENTICATED");
    }
    Ok(())
}

#[cfg(test)]
mod job_grant_identity_tests {
    use super::*;

    #[test]
    fn stored_grant_must_bind_both_actor_and_owner() {
        let grant = DurablePrincipal { issuer: "https://issuer.example".into(), subject: "user-1".into(), actor_id: 42, issued_at: 10, min_iat: 0 };
        let owner = crate::durable::owner(&grant);
        assert_eq!(check_job_grant_identity(&grant, 42, &owner), Ok(()));
        assert_eq!(check_job_grant_identity(&grant, 43, &owner), Err("WIRE.UNAUTHENTICATED"));
        assert_eq!(check_job_grant_identity(&grant, 42, "other-owner"), Err("WIRE.UNAUTHENTICATED"));
        let other = DurablePrincipal { subject: "user-2".into(), ..grant };
        assert_eq!(check_job_grant_identity(&other, 42, &owner), Err("WIRE.UNAUTHENTICATED"));
    }
}

/// Replayed business rejections keep the same public code on every database adapter.
pub fn data_error(code: &str) -> &'static str {
    crate::durable::data_error(code)
}

/// Project a known nested worker failure consistently on first delivery and journal replay.
pub fn nested_error(code: &str) -> &'static str {
    crate::durable::nested_error(code)
}

/// Validate the nested call envelope, typed input, depth and non-amplifying grants
/// before claiming an effect key or replaying a stored result.
pub fn nested_job_capabilities(
    facts: &Value,
    name: &str,
    input: &Value,
    wire: spike_v2_read::id_wire::IdWire,
    parent_caps: &[String],
    depth: usize,
) -> Result<Vec<String>, &'static str> {
    crate::durable::nested_job_capabilities(facts, name, input, wire, parent_caps, depth)
}

/// Both relational adapters use the same retry marker grammar and evidence rules.
pub fn pure_nested_operation(operation: &Value) -> bool {
    crate::durable::pure_nested_operation(operation)
}

pub fn retryable_nested_journal_result(operation: &Value, result: &Value) -> bool {
    crate::durable::retryable_nested_journal_result(operation, result)
}

pub fn nested_retry_marker(operation: &Value, code: &str, failed_before_invoke: bool, prior_uncertain: bool) -> Option<Value> {
    crate::durable::nested_retry_marker(operation, code, failed_before_invoke, prior_uncertain)
}

/// An unresolved nested outcome must not become a terminal failure receipt.
pub fn nested_unresolved_code(code: &str) -> Option<&'static str> {
    crate::durable::nested_unresolved_code(code)
}

/// A failed replay of a previously unresolved managed child is not proof
/// that the earlier invocation never completed. Pure children cannot perform
/// managed effects; their existing retry rules remain unchanged.
pub fn nested_recovery_error(operation: &Value, code: &str, prior_uncertain: bool) -> Option<&'static str> {
    nested_unresolved_code(code).or_else(|| (prior_uncertain && !pure_nested_operation(operation)).then_some("WIRE.EFFECT_UNKNOWN"))
}

pub fn retryable_http_journal_result(result: &Value, webhook: bool, query: bool) -> bool {
    crate::durable::retryable_http_journal_result(result, webhook, query)
}

/// Preserve existing provider keys byte-for-byte. Deep PostgreSQL nested
/// effect paths can exceed the broker's bound; those keys could never have
/// reached a provider. Hash only that previously unsendable case, in a
/// namespace distinct from valid effect paths (which start with a capability).
pub fn job_http_provider_key(run_id: &str, effect_path: &str) -> String {
    let raw = format!("{run_id}:{effect_path}");
    if raw.len() <= aip_execution::integrations::MAX_EFFECT_KEY_BYTES {
        raw
    } else {
        format!("{run_id}:bounded:{}", spike_v1_fixture::digest(&serde_json::json!(effect_path)))
    }
}

/// A declared provider status (D-8b): journaled as a retryable failure, ends the job attempt as a retryable code.
pub const RETRY_STATUS_CODE: &str = "WIRE.INTEGRATION_RETRY_STATUS";

/// Normal HTTP and query endpoints use one classifier on both providers.
/// A mutation without a response is unknown; a read-only query can be repeated.
pub fn http_effect_outcome(
    response: Result<aip_execution::integrations::IntegrationResponse, aip_execution::integrations::Error>,
    query: bool,
) -> Result<Value, Option<&'static str>> {
    use aip_execution::integrations::Error as E;
    match response {
        Ok(r) => Ok(serde_json::json!({"status":r.status,"body":r.body,"retryAfterSeconds":r.retry_after_seconds})),
        Err(E::CircuitOpen) => Err(Some("WIRE.CIRCUIT_OPEN")),
        // Refused before any byte left: a certain not-sent, repeatable under the same key, never UNKNOWN.
        Err(E::RateLimited { .. }) => Err(Some("WIRE.INTEGRATION_RATE_LIMITED")),
        Err(E::RateLimitUnavailable) => Err(Some("WIRE.INTEGRATION_LIMIT_UNAVAILABLE")),
        Err(E::NotSent) => Err(Some("WIRE.DELIVERY_FAILED")),
        // The provider answered with a status this endpoint declared retryable: a received answer that says "not processed", resendable
        // under the same key. Only `Broker::call_durable` of an endpoint that opted in produces it.
        Err(E::RetryStatus { .. }) => Err(Some(RETRY_STATUS_CODE)),
        Err(E::TokenUnavailable) => Err(Some("WIRE.INTEGRATION_AUTH_FAILED")),
        Err(E::UserAuthorizationRequired) => Err(Some("WIRE.USER_AUTHORIZATION_REQUIRED")),
        Err(E::InvalidQuery | E::RequestTooLarge) => Err(Some("WIRE.BAD_VALUE")),
        Err(_) if query => Err(Some("WIRE.DELIVERY_FAILED")),
        Err(_) => Err(None),
    }
}

/// Acknowledged non-2xx responses retain the established delivery-failure
/// contract. A lost response, however, is not an acknowledged rejection.
/// The subscriber's dedupe key permits a resend, not a claim that no effect occurred.
pub fn webhook_effect_outcome(response: Result<u16, aip_execution::integrations::Error>, id: &str) -> Result<Value, Option<&'static str>> {
    use aip_execution::integrations::Error as E;
    use serde_json::json;
    let outcome = match response {
        Ok(status) if (200..300).contains(&status) => Ok(json!({"status":status,"id":id})),
        Ok(_) | Err(E::NotSent) => Err(Some("WIRE.DELIVERY_FAILED")),
        Err(E::DestinationRejected) => Err(Some("WIRE.DESTINATION_REJECTED")),
        Err(E::RequestTooLarge) => Err(Some("WIRE.BAD_VALUE")),
        Err(_) => Err(None),
    };
    // One count per attempt that reached the sender, for both relational adapters. A replay from the effect journal never gets here.
    crate::metrics::observe_webhook_outbound(match &outcome {
        Ok(_) => "delivered",
        Err(Some(_)) => "failed",
        Err(None) => "unknown",
    });
    outcome
}

/// Match only native adapter codes that establish a refusal, rather than
/// treating an arbitrary new adapter error as proof that a write never happened.
pub fn native_write_refused(code: &str) -> bool {
    matches!(
        code,
        "WIRE.BAD_VALUE"
            | "WIRE.CONFLICT"
            | "WIRE.ACCESS_DENIED"
            | "WIRE.ACCESS_NOT_DECLARED"
            | "WIRE.CAPABILITY_DENIED"
            | "WIRE.NOT_EXPOSED"
            | "WIRE.BAD_CONFIG"
    )
}

pub fn retryable_native_journal_result(result: &Value) -> bool {
    result["code"].as_str().is_some_and(|code| native_write_refused(code) && *result == serde_json::json!({"code":code,"retryableNative":true}))
}

/// SQL predicates for unsettled effects, with fixed aliases e (effect) and j
/// (owning job). Expired terminal receipts may have been legitimately pruned;
/// they cannot be redriven. Only exact terminal states qualify for that
/// exception; unrecognized states remain unresolved even after expiry.
pub const PG_UNSETTLED_EFFECT: &str = aip_execution::durable_lifecycle::PG_UNSETTLED_EFFECT;
pub const MYSQL_UNSETTLED_EFFECT: &str = "(e.state IS NULL OR CAST(e.state AS BINARY) NOT IN ('SUCCEEDED','FAILED') OR ((j.result_expires_at IS NULL OR j.result_expires_at>UTC_TIMESTAMP(6)) AND (e.state='SUCCEEDED' AND e.result IS NULL OR e.state='FAILED' AND (e.result IS NULL OR COALESCE(JSON_TYPE(JSON_EXTRACT(e.result,'$.code')),'')<>'STRING' OR OCTET_LENGTH(JSON_UNQUOTE(JSON_EXTRACT(e.result,'$.code')))=0 OR CAST(JSON_UNQUOTE(JSON_EXTRACT(e.result,'$.code')) AS BINARY) IN ('WIRE.EFFECT_UNKNOWN','WIRE.COMMIT_UNKNOWN','WIRE.CANCELLATION_UNCONFIRMED')))))";

/// Report the same terminal uncertainty on both relational providers. A
/// cancellation request with unsettled effects cannot confirm cancellation;
/// ordinary status must not erase a previously recorded specific error.
pub fn unsettled_run_error(stored: Option<&str>, cancelling: bool) -> &'static str {
    if cancelling || stored == Some("WIRE.CANCELLATION_UNCONFIRMED") {
        "WIRE.CANCELLATION_UNCONFIRMED"
    } else if stored == Some("WIRE.COMMIT_UNKNOWN") {
        "WIRE.COMMIT_UNKNOWN"
    } else {
        "WIRE.EFFECT_UNKNOWN"
    }
}

/// Project terminal state conservatively when the journal contradicts it.
pub fn project_unsettled_run(run: &mut aip_execution::Run, cancelling: bool) {
    let cancellation = run.state == "CANCELLED" || cancelling;
    run.state = "FAILED".into();
    run.error = Some(unsettled_run_error(run.error.as_deref(), cancellation).into());
    run.output = None;
    // The projected error is a platform code about an uncertain effect; the extension's reason no longer describes the run.
    run.rejection = None;
}

/// Pending intents and ordinary unknown receipts do not carry a result.
/// A non-null value is not evidence of a replayable intent. MySQL's native
/// recovery marker is checked separately against its exact command contract.
pub fn empty_unresolved_receipt(state: &str, result: Option<&Value>) -> bool {
    matches!(state, "PENDING" | "UNKNOWN") && result.is_none()
}

/// A terminal effect journal row must contain an actual receipt. SQL NULL is
/// distinct from an acknowledged JSON null output. A failed receipt must carry
/// a nonempty, settled code; a contradictory uncertainty code is not a
/// known business rejection even if the stored state says FAILED.
pub fn checked_effect_receipt(state: &str, result: Option<Value>) -> Result<Value, &'static str> {
    let result = result.ok_or("WIRE.EFFECT_UNKNOWN")?;
    match state {
        "SUCCEEDED" => Ok(result),
        "FAILED" if result.get("code").and_then(Value::as_str).is_some_and(|code| !code.is_empty() && nested_unresolved_code(code).is_none()) => {
            Ok(result)
        }
        _ => Err("WIRE.EFFECT_UNKNOWN"),
    }
}

#[cfg(test)]
mod effect_receipt_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unresolved_receipt_requires_sql_absence_not_json_null_or_marker() {
        for state in ["PENDING", "UNKNOWN"] {
            assert!(empty_unresolved_receipt(state, None));
            for result in [json!(null), json!({}), json!({"code":"WIRE.ADAPTER_UNAVAILABLE","retryableNativeUnknown":true})] {
                assert!(!empty_unresolved_receipt(state, Some(&result)));
            }
        }
        for state in ["FAILED", "SUCCEEDED", "pending", "UNKNOWN "] {
            assert!(!empty_unresolved_receipt(state, None));
        }
    }

    #[test]
    fn missing_or_malformed_terminal_receipt_is_not_a_known_outcome() {
        for state in ["SUCCEEDED", "FAILED"] {
            assert_eq!(checked_effect_receipt(state, None), Err("WIRE.EFFECT_UNKNOWN"));
        }
        for value in [json!(null), json!([]), json!({}), json!({"code":false}), json!({"code":""})] {
            assert_eq!(checked_effect_receipt("FAILED", Some(value)), Err("WIRE.EFFECT_UNKNOWN"));
        }
        for code in ["WIRE.EFFECT_UNKNOWN", "WIRE.COMMIT_UNKNOWN", "WIRE.CANCELLATION_UNCONFIRMED"] {
            assert_eq!(checked_effect_receipt("FAILED", Some(json!({"code":code}))), Err("WIRE.EFFECT_UNKNOWN"));
            assert_eq!(checked_effect_receipt("FAILED", Some(json!({"code":code,"retryableHttp":true}))), Err("WIRE.EFFECT_UNKNOWN"));
        }
        for state in ["UNKNOWN", "PENDING", "INVALID", "succeeded", "FAILED "] {
            assert_eq!(checked_effect_receipt(state, Some(json!({}))), Err("WIRE.EFFECT_UNKNOWN"));
        }
    }

    #[tokio::test]
    async fn postgres_unsettled_predicate_matches_retained_receipt_contract() {
        let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        let query = format!(
            "SELECT {PG_UNSETTLED_EFFECT} FROM (SELECT $1::text AS state,$2::jsonb AS result) e CROSS JOIN (SELECT CASE WHEN $3::bool THEN clock_timestamp()-interval '1 day' ELSE NULL::timestamptz END AS result_expires_at) j"
        );
        // A missing state is not a terminal receipt, even after expiry.
        for expired in [false, true] {
            let state: Option<&str> = None;
            let result = Some(json!({}));
            let actual: bool = db.query_one(&query, &[&state, &result, &expired]).await.unwrap().get(0);
            assert!(actual);
        }
        for (state, result, expired, expected) in [
            ("PENDING", None, false, true),
            ("UNKNOWN", None, true, true),
            ("INVALID", Some(json!({})), false, true),
            ("INVALID", None, true, true),
            ("succeeded", Some(json!({})), false, true),
            ("FAILED ", Some(json!({"code":"WIRE.BAD_VALUE"})), false, true),
            ("SUCCEEDED", None, false, true),
            ("SUCCEEDED", Some(json!(null)), false, false),
            ("SUCCEEDED", Some(json!({})), false, false),
            ("FAILED", None, false, true),
            ("FAILED", Some(json!({})), false, true),
            ("FAILED", Some(json!({"code":null})), false, true),
            ("FAILED", Some(json!({"code":false})), false, true),
            ("FAILED", Some(json!({"code":""})), false, true),
            ("FAILED", Some(json!({"code":"WIRE.BAD_VALUE"})), false, false),
            ("FAILED", Some(json!({"code":"WIRE.EFFECT_UNKNOWN"})), false, true),
            ("FAILED", Some(json!({"code":"WIRE.COMMIT_UNKNOWN"})), false, true),
            ("FAILED", Some(json!({"code":"WIRE.CANCELLATION_UNCONFIRMED"})), false, true),
            ("FAILED", Some(json!({"code":"WIRE.EFFECT_UNKNOWN","retryableHttp":true})), false, true),
            ("FAILED", Some(json!({"code":"wire.effect_unknown"})), false, false),
            ("FAILED", Some(json!({"code":"WIRE.EFFECT_UNKNOWN"})), true, false),
            ("SUCCEEDED", None, true, false),
            ("FAILED", None, true, false),
        ] {
            let actual: bool = db.query_one(&query, &[&state, &result, &expired]).await.unwrap().get(0);
            assert_eq!(actual, expected, "{state} {result:?} expired={expired}");
            if !expired {
                assert_eq!(actual, checked_effect_receipt(state, result).is_err());
            }
        }
    }

    #[test]
    fn nested_http_provider_key_is_bounded_without_changing_legacy_keys() {
        use aip_execution::integrations::MAX_EFFECT_KEY_BYTES;
        let run_id = "00000000-0000-4000-8000-000000000000";
        let short = "http.mail:abc";
        assert_eq!(job_http_provider_key(run_id, short), format!("{run_id}:{short}"));
        let exact = format!("http.{}", "x".repeat(MAX_EFFECT_KEY_BYTES - run_id.len() - 1 - 5));
        assert_eq!(job_http_provider_key(run_id, &exact), format!("{run_id}:{exact}"));
        let deep = format!("{}http.mail:{}", format!("jobs.child:{}/", "a".repeat(64)).repeat(8), "b".repeat(64));
        assert!(format!("{run_id}:{deep}").len() > MAX_EFFECT_KEY_BYTES);
        let bounded = job_http_provider_key(run_id, &deep);
        assert!(bounded.len() <= MAX_EFFECT_KEY_BYTES);
        assert!(bounded.starts_with(&format!("{run_id}:bounded:")));
        assert_eq!(bounded, job_http_provider_key(run_id, &deep));
        assert_ne!(bounded, job_http_provider_key(run_id, &format!("{deep}x")));
        assert_ne!(bounded, job_http_provider_key("10000000-0000-4000-8000-000000000000", &deep));
    }

    #[test]
    fn http_outcomes_are_safe_to_repeat_only_with_evidence_or_query_contract() {
        use aip_execution::integrations::Error as E;
        assert_eq!(http_effect_outcome(Err(E::NotSent), false), Err(Some("WIRE.DELIVERY_FAILED")));
        assert_eq!(http_effect_outcome(Err(E::CircuitOpen), false), Err(Some("WIRE.CIRCUIT_OPEN")));
        for query in [false, true] {
            assert_eq!(http_effect_outcome(Err(E::RateLimited { retry_after_ms: 5 }), query), Err(Some("WIRE.INTEGRATION_RATE_LIMITED")));
            assert_eq!(http_effect_outcome(Err(E::RateLimitUnavailable), query), Err(Some("WIRE.INTEGRATION_LIMIT_UNAVAILABLE")));
        }
        for query in [false, true] {
            // A declared provider status is a received answer that says "not processed": resendable under the same key, for a query endpoint too.
            let retry = E::RetryStatus { status: 429, retry_after_ms: Some(7_000) };
            assert_eq!(http_effect_outcome(Err(retry), query), Err(Some(RETRY_STATUS_CODE)));
            assert!(retryable_http_journal_result(&json!({"code":RETRY_STATUS_CODE,"retryableHttp":true}), false, query));
        }
        assert_eq!(http_effect_outcome(Err(E::TokenUnavailable), false), Err(Some("WIRE.INTEGRATION_AUTH_FAILED")));
        assert_eq!(http_effect_outcome(Err(E::RequestTooLarge), false), Err(Some("WIRE.BAD_VALUE")));
        assert_eq!(http_effect_outcome(Err(E::InvalidJsonResponse), false), Err(None));
        assert_eq!(http_effect_outcome(Err(E::ResponseTooLarge), false), Err(None));
        assert_eq!(http_effect_outcome(Err(E::Transport("lost".into())), false), Err(None));
        assert_eq!(http_effect_outcome(Err(E::Transport("lost".into())), true), Err(Some("WIRE.DELIVERY_FAILED")));
        assert_eq!(http_effect_outcome(Err(E::InvalidJsonResponse), true), Err(Some("WIRE.DELIVERY_FAILED")));
        for query in [false, true] {
            let Err(Some(code)) = http_effect_outcome(Err(E::NotSent), query) else { panic!("local refusal is certain") };
            assert!(retryable_http_journal_result(&json!({"code":code,"retryableHttp":true}), false, query));
        }
        let Err(Some(code)) = webhook_effect_outcome(Err(E::NotSent), "id") else { panic!("local refusal is certain") };
        assert!(retryable_http_journal_result(&json!({"code":code,"retryableHttp":true}), true, false));
    }

    #[test]
    fn external_effect_outcomes_distinguish_refusal_from_unknown() {
        use aip_execution::integrations::Error as E;
        assert_eq!(webhook_effect_outcome(Ok(204), "id"), Ok(json!({"status":204,"id":"id"})));
        assert_eq!(webhook_effect_outcome(Ok(500), "id"), Err(Some("WIRE.DELIVERY_FAILED")));
        assert_eq!(webhook_effect_outcome(Err(E::NotSent), "id"), Err(Some("WIRE.DELIVERY_FAILED")));
        assert_eq!(webhook_effect_outcome(Err(E::DestinationRejected), "id"), Err(Some("WIRE.DESTINATION_REJECTED")));
        assert_eq!(webhook_effect_outcome(Err(E::RequestTooLarge), "id"), Err(Some("WIRE.BAD_VALUE")));
        assert_eq!(webhook_effect_outcome(Err(E::Transport("lost".into())), "id"), Err(None));
        for code in ["WIRE.BAD_VALUE", "WIRE.CONFLICT", "WIRE.CAPABILITY_DENIED"] {
            assert!(retryable_native_journal_result(&json!({"code":code,"retryableNative":true})));
        }
        for code in ["WIRE.EFFECT_UNKNOWN", "WIRE.COMMIT_UNKNOWN", "WIRE.ADAPTER_UNAVAILABLE", "WIRE.OUTPUT_INVALID", "WIRE.FUTURE_ERROR"] {
            assert!(!native_write_refused(code));
            assert!(!retryable_native_journal_result(&json!({"code":code,"retryableNative":true})));
        }
        assert!(!retryable_native_journal_result(&json!({"code":"WIRE.BAD_VALUE","retryableNative":true,"extra":true})));
    }

    #[test]
    fn unsettled_status_preserves_specific_uncertainty_and_cancel_context() {
        for (stored, expected) in [
            (None, "WIRE.EFFECT_UNKNOWN"),
            (Some("attempts_exhausted"), "WIRE.EFFECT_UNKNOWN"),
            (Some("WIRE.EFFECT_UNKNOWN"), "WIRE.EFFECT_UNKNOWN"),
            (Some("WIRE.COMMIT_UNKNOWN"), "WIRE.COMMIT_UNKNOWN"),
            (Some("WIRE.CANCELLATION_UNCONFIRMED"), "WIRE.CANCELLATION_UNCONFIRMED"),
        ] {
            assert_eq!(unsettled_run_error(stored, false), expected);
            assert_eq!(unsettled_run_error(stored, true), "WIRE.CANCELLATION_UNCONFIRMED");
        }
    }

    #[test]
    fn managed_child_recovery_does_not_turn_previous_uncertainty_into_a_known_refusal() {
        let managed = json!({"kind":"job","effect":"managed","access":{"http.send":true}});
        let pure = json!({"kind":"job","effect":"none","access":{}});
        for code in ["WIRE.WORKER_FAILED", "WIRE.EXTENSION_ERROR", "WIRE.BAD_VALUE", "WIRE.UNAUTHENTICATED"] {
            assert_eq!(nested_recovery_error(&managed, code, true), Some("WIRE.EFFECT_UNKNOWN"));
            assert_eq!(nested_recovery_error(&managed, code, false), None);
            assert_eq!(nested_recovery_error(&pure, code, true), None);
        }
        for operation in [&managed, &pure] {
            assert_eq!(nested_recovery_error(operation, "WIRE.COMMIT_UNKNOWN", true), Some("WIRE.COMMIT_UNKNOWN"));
            assert_eq!(nested_recovery_error(operation, "WIRE.CANCELLATION_UNCONFIRMED", false), Some("WIRE.EFFECT_UNKNOWN"));
        }
    }

    #[test]
    fn unsettled_terminal_states_never_project_success_or_confirmed_cancellation() {
        for (state, expected) in
            [("CANCELLED", "WIRE.CANCELLATION_UNCONFIRMED"), ("SUCCEEDED", "WIRE.EFFECT_UNKNOWN"), ("FAILED", "WIRE.EFFECT_UNKNOWN")]
        {
            let mut run = aip_execution::Run {
                id: "id".into(),
                operation: "op".into(),
                state: state.into(),
                attempt: 1,
                output: Some(json!(42)),
                error: None,
                rejection: None,
                replayed: false,
            };
            project_unsettled_run(&mut run, false);
            assert_eq!(run.state, "FAILED");
            assert_eq!(run.error.as_deref(), Some(expected));
            assert!(run.output.is_none());
        }
    }

    #[test]
    fn existing_acknowledged_receipts_preserve_their_exact_json() {
        for value in [json!(null), json!(42), json!({"status":200,"body":null})] {
            assert_eq!(checked_effect_receipt("SUCCEEDED", Some(value.clone())), Ok(value));
        }
        let failure = json!({"code":"WIRE.DELIVERY_FAILED","retryableHttp":true});
        assert_eq!(checked_effect_receipt("FAILED", Some(failure.clone())), Ok(failure));
    }
}

/// Preserve uncertainty when the direct worker exit or configured cgroup
/// cleanup could not be observed.
pub fn stopped_worker_outcome(result: Result<Value, &'static str>, stopped: bool) -> Result<Value, &'static str> {
    crate::durable::stopped_worker_outcome(result, stopped)
}

pub fn cancellation_can_be_confirmed(result: &Result<Value, &'static str>, pending: bool) -> bool {
    crate::durable::cancellation_can_be_confirmed(result, pending)
}

/// Convert a database-clock budget into a conservative local monotonic deadline.
/// Sample the local clock before querying the remaining time, so latency cannot
/// extend the attempt. The renewable heartbeat lease is checked separately.
pub fn attempt_deadline_from_sample(sample: tokio::time::Instant, remaining_ms: i64) -> Result<tokio::time::Instant, &'static str> {
    if remaining_ms <= 0 {
        return Err("WIRE.DEADLINE_EXCEEDED");
    }
    let deadline = sample.checked_add(std::time::Duration::from_millis(remaining_ms as u64)).ok_or("WIRE.DEADLINE_EXCEEDED")?;
    if deadline <= tokio::time::Instant::now() {
        return Err("WIRE.DEADLINE_EXCEEDED");
    }
    Ok(deadline)
}

/// Bound the business invocation independently of heartbeat availability. A
/// timed-out future is dropped; the caller still owns and must stop the worker.
/// Never turn an already returned specific error into a confirmed success.
pub async fn within_attempt_deadline<T>(
    deadline: tokio::time::Instant,
    operation: impl std::future::Future<Output = Result<T, &'static str>>,
) -> Result<T, &'static str> {
    if deadline <= tokio::time::Instant::now() {
        return Err("WIRE.DEADLINE_EXCEEDED");
    }
    match tokio::time::timeout_at(deadline, operation).await {
        Ok(Ok(_)) if deadline <= tokio::time::Instant::now() => Err("WIRE.DEADLINE_EXCEEDED"),
        Ok(result) => result,
        Err(_) => Err("WIRE.DEADLINE_EXCEEDED"),
    }
}

#[cfg(test)]
mod attempt_deadline_tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn database_sample_does_not_reset_budget_after_admission() {
        let sample = tokio::time::Instant::now() - Duration::from_millis(100);
        assert_eq!(attempt_deadline_from_sample(sample, 50), Err("WIRE.DEADLINE_EXCEEDED"));
        assert_eq!(attempt_deadline_from_sample(sample, 0), Err("WIRE.DEADLINE_EXCEEDED"));
        assert_eq!(attempt_deadline_from_sample(sample, -1), Err("WIRE.DEADLINE_EXCEEDED"));
        let deadline = attempt_deadline_from_sample(sample, 1000).unwrap();
        assert_eq!(deadline, sample + Duration::from_millis(1000));
    }

    #[tokio::test]
    async fn expired_or_stalled_invocation_cannot_publish_success() {
        let mut entered = false;
        let expired = tokio::time::Instant::now() - Duration::from_millis(1);
        assert_eq!(
            within_attempt_deadline(expired, async {
                entered = true;
                Ok(42)
            })
            .await,
            Err("WIRE.DEADLINE_EXCEEDED")
        );
        assert!(!entered);
        struct DropProbe<'a>(&'a std::cell::Cell<bool>);
        impl Drop for DropProbe<'_> {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }
        let dropped = std::cell::Cell::new(false);
        let probe = DropProbe(&dropped);
        let deadline = tokio::time::Instant::now() + Duration::from_millis(20);
        assert_eq!(
            within_attempt_deadline(deadline, async move {
                let _probe = probe;
                std::future::pending::<Result<(), &'static str>>().await
            })
            .await,
            Err("WIRE.DEADLINE_EXCEEDED")
        );
        assert!(dropped.get(), "timed-out invocation must be dropped before worker cleanup");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        assert_eq!(within_attempt_deadline(deadline, async { Ok(42) }).await, Ok(42));
        assert_eq!(within_attempt_deadline(deadline, async { Err::<(), _>("WIRE.COMMIT_UNKNOWN") }).await, Err("WIRE.COMMIT_UNKNOWN"));
    }
}

/// Internal supervisor budget. Expiry abandons the local wait, not a possibly
/// committed transaction; durable claim/trigger identity remains authoritative.
pub const MAINTENANCE_BUDGET: std::time::Duration = std::time::Duration::from_secs(12);

/// Rotate a bounded sweep's start even when the previous sweep timed out.
pub fn next_sweep_start(cursor: &mut usize, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    let start = *cursor % count;
    *cursor = (start + 1) % count;
    start
}

/// Iterate in stable cyclic order, without allocating or duplicating a handler.
pub fn sweep_order<T>(items: &[T], start: usize) -> impl Iterator<Item = &T> {
    let start = if items.is_empty() { 0 } else { start % items.len() };
    items[start..].iter().chain(items[..start].iter())
}

/// Preserve a failed sweep observation without stopping independent routes.
/// A later success cannot erase an earlier failure.
/// One outbox route that failed in a relay tick (both adapters): counted per configured topic for `aip_outbox_route_failures_total`.
pub fn observe_outbox_route_failure(topic: &str, code: &str) {
    crate::metrics::observe_outbox_route_failure(topic, code);
}

pub fn remember_route_failure(first_error: &mut Option<&'static str>, result: Result<(), &'static str>) {
    if let Err(code) = result {
        first_error.get_or_insert(code);
    }
}

/// Fixed internal labels shared by the native and alternate job supervisors.
#[derive(Clone, Copy, Debug)]
pub enum MaintenanceBackend {
    Postgres,
    Mysql,
}

#[derive(Clone, Copy, Debug)]
pub enum MaintenanceLane {
    Claim,
    Schedule,
    Outbox,
    Message,
    Cleanup,
    /// Advances managed workflow instances (job DAG, fan-out/fan-in, signal waits).
    Workflow,
}

/// Settlement events are local observations, not new business outcomes.
#[derive(Clone, Copy, Debug)]
pub enum SettlementEvent {
    Confirmed,
    PrecommitError,
    AckUnknown,
    LeaseLost,
    AbandonedUnknown,
    AbandonedOther,
}

pub fn observe_settlement(backend: MaintenanceBackend, event: SettlementEvent) {
    crate::metrics::observe_settlement(backend, event);
}

/// An abandoned sequence with a potentially sent commit remains uncertain.
pub fn observe_abandoned_settlement(backend: MaintenanceBackend, possible_commit: bool) {
    let event = if possible_commit { SettlementEvent::AbandonedUnknown } else { SettlementEvent::AbandonedOther };
    observe_settlement(backend, event);
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum MaintenanceOutcome {
    Completed,
    Error,
    Timeout,
    Cancelled,
}

struct MaintenanceObservation {
    backend: MaintenanceBackend,
    lane: MaintenanceLane,
    finished: bool,
}

impl Drop for MaintenanceObservation {
    fn drop(&mut self) {
        if !self.finished {
            crate::metrics::observe_maintenance(self.backend, self.lane, MaintenanceOutcome::Cancelled);
        }
    }
}

/// Observe local supervisor waits, not delivered jobs or remote commit outcomes.
pub async fn observed_maintenance<T>(
    backend: MaintenanceBackend,
    lane: MaintenanceLane,
    operation: impl std::future::Future<Output = Result<T, &'static str>>,
) -> Result<T, &'static str> {
    observed_maintenance_with_budget(backend, lane, MAINTENANCE_BUDGET, operation).await
}

async fn observed_maintenance_with_budget<T>(
    backend: MaintenanceBackend,
    lane: MaintenanceLane,
    budget: std::time::Duration,
    operation: impl std::future::Future<Output = Result<T, &'static str>>,
) -> Result<T, &'static str> {
    let mut observation = MaintenanceObservation { backend, lane, finished: false };
    let (result, outcome) = match tokio::time::timeout(budget, operation).await {
        Ok(Ok(value)) => (Ok(value), MaintenanceOutcome::Completed),
        Ok(Err(code)) => (Err(code), MaintenanceOutcome::Error),
        Err(_) => (Err("WIRE.DB_UNAVAILABLE"), MaintenanceOutcome::Timeout),
    };
    crate::metrics::observe_maintenance(backend, lane, outcome);
    observation.finished = true;
    result
}

pub async fn bounded_maintenance<T>(operation: impl std::future::Future<Output = Result<T, &'static str>>) -> Result<T, &'static str> {
    maintenance_with_budget(MAINTENANCE_BUDGET, operation).await
}

async fn maintenance_with_budget<T>(
    budget: std::time::Duration,
    operation: impl std::future::Future<Output = Result<T, &'static str>>,
) -> Result<T, &'static str> {
    tokio::time::timeout(budget, operation).await.unwrap_or(Err("WIRE.DB_UNAVAILABLE"))
}

#[cfg(test)]
mod maintenance_tests {
    use super::*;

    #[test]
    fn independent_route_success_does_not_erase_prior_failure() {
        let mut first = None;
        remember_route_failure(&mut first, Ok(()));
        assert_eq!(first, None);
        remember_route_failure(&mut first, Err("WIRE.COMMIT_UNKNOWN"));
        remember_route_failure(&mut first, Ok(()));
        remember_route_failure(&mut first, Err("WIRE.DB_UNAVAILABLE"));
        assert_eq!(first, Some("WIRE.COMMIT_UNKNOWN"));
    }

    #[tokio::test]
    async fn stalled_maintenance_drops_local_wait_without_blocking_other_lane() {
        use std::time::Duration;
        let budget = Duration::from_millis(10);
        let stalled = maintenance_with_budget(budget, std::future::pending::<Result<(), &'static str>>());
        let ready = maintenance_with_budget(budget, async { Ok(42) });
        let (stalled, ready) = tokio::join!(stalled, ready);
        assert_eq!(stalled, Err("WIRE.DB_UNAVAILABLE"));
        assert_eq!(ready, Ok(42));
        assert_eq!(maintenance_with_budget(budget, async { Err::<(), _>("WIRE.COMMIT_UNKNOWN") }).await, Err("WIRE.COMMIT_UNKNOWN"));
    }

    #[tokio::test]
    async fn observed_wait_distinguishes_timeout_error_completion_and_drop() {
        use std::time::Duration;
        let backend = MaintenanceBackend::Postgres;
        let lane = MaintenanceLane::Cleanup;
        let before = crate::metrics::snapshot();
        let budget = Duration::from_millis(5);
        assert_eq!(observed_maintenance_with_budget(backend, lane, budget, async { Ok(42) }).await, Ok(42));
        assert_eq!(
            observed_maintenance_with_budget(backend, lane, budget, async { Err::<(), _>("WIRE.DB_UNAVAILABLE") }).await,
            Err("WIRE.DB_UNAVAILABLE")
        );
        assert_eq!(
            observed_maintenance_with_budget(backend, lane, budget, std::future::pending::<Result<(), &'static str>>()).await,
            Err("WIRE.DB_UNAVAILABLE")
        );

        let (entered, ready) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(observed_maintenance(backend, lane, async {
            let _ = entered.send(());
            std::future::pending::<Result<(), &'static str>>().await
        }));
        ready.await.unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());

        let after = crate::metrics::snapshot();
        assert_eq!(after.maintenance_outcomes.len(), 48);
        let mut compared = 0;
        for ((labels, old), (next_labels, new)) in before.maintenance_outcomes.iter().zip(&after.maintenance_outcomes) {
            assert_eq!(labels, next_labels);
            if labels.0 == "postgres" && labels.1 == "cleanup" {
                assert!(new > old, "{labels:?}");
                compared += 1;
            }
        }
        assert_eq!(compared, 4);
        let scrape = crate::metrics::render();
        for outcome in ["completed", "error", "timeout", "cancelled"] {
            assert!(scrape.contains(&format!("aip_job_supervisor_waits_total{{backend=\"postgres\",lane=\"cleanup\",outcome=\"{outcome}\"}} ")));
        }
    }

    #[test]
    fn bounded_sweep_rotates_after_abandoning_one_handler() {
        let mut cursor = 0;
        let items = ["first", "second", "third"];
        assert_eq!(sweep_order(&items, next_sweep_start(&mut cursor, items.len())).copied().collect::<Vec<_>>(), items);
        assert_eq!(sweep_order(&items, next_sweep_start(&mut cursor, items.len())).copied().collect::<Vec<_>>(), ["second", "third", "first"]);
        assert_eq!(sweep_order(&items, next_sweep_start(&mut cursor, items.len())).copied().collect::<Vec<_>>(), ["third", "first", "second"]);
        assert_eq!(cursor, 0);
        assert_eq!(sweep_order::<u8>(&[], next_sweep_start(&mut cursor, 0)).count(), 0);
    }
}

pub trait RelationalJobs: Send + Sync {
    fn handle<'a>(&'a self, path: &'a str, body: &'a Value, grant: &'a DurablePrincipal) -> BackendFuture<'a, Value>;
    /// Dropping this future must also stop its workers. The server owns and cancels it on shutdown.
    fn supervise(self: Arc<Self>) -> BackendFuture<'static, ()>;
    /// Whether this supervisor honors a graceful stop (FINAL-06): after [`begin_drain`](Self::begin_drain) it claims nothing new,
    /// lets the runs it already started finish and returns. The server waits for such a supervisor during a drain. One that does not
    /// is aborted at once with the other background tasks, which is the pre-drain behavior.
    fn drains(&self) -> bool {
        false
    }
    /// Stops claiming new runs; runs already claimed continue. Called once, when the server starts draining.
    fn begin_drain(&self) {}
    /// Hands the adapter the server's OTLP exporter once it has started (the adapter is built before the listener). Spans are only
    /// observability: an adapter that does not export keeps the default, and a missing exporter never changes a job's behaviour.
    fn install_otlp(&self, exporter: Arc<crate::otlp::OtlpExporter>) {
        let _ = exporter;
    }
    /// Accepts a job for a server trigger (inbound webhook) as the operator-bound service principal. The adapter reads the
    /// principal binding at submission time, so a revoked or disabled principal stops future triggers without a restart.
    fn submit_service<'a>(
        &'a self,
        principal: &'a ServicePrincipal,
        operation: &'a str,
        input: &'a Value,
        key: &'a str,
    ) -> BackendFuture<'a, Result<aip_execution::Run, &'static str>> {
        let _ = (principal, operation, input, key);
        Box::pin(async { Err("WIRE.NOT_AVAILABLE") })
    }
}
