//! Bounded OTLP span shapes of durable jobs, shared by the PostgreSQL job path (`durable.rs`) and the MySQL job path
//! (`aip-service`'s `mysql_jobs`). One place owns the label sets, so the two adapters cannot drift: fixed kind lists, declared names
//! only, the stable AIP code on failure, and never keys, inputs, results, URLs, idempotency keys or provider/driver error text.
use crate::otlp::{now_nanos, random_span_id, SpanData, SpanStatusCode};

/// Host capability kinds a worker can request. Anything else is reported as `other`, so a worker cannot mint span names.
pub const EFFECT_SPAN_KINDS: [&str; 10] = ["read", "aggregate", "apply", "create", "messages", "files", "events", "http", "mongo", "redis"];

/// One managed effect of a running job step as an OTLP child span of that step.
///
/// Bounded on purpose: the kind comes from a fixed list, the capability name is included only when the definition declared it,
/// and the idempotency key, the input, results and provider error text are never attached. Failure is the stable AIP code.
#[allow(clippy::too_many_arguments)]
pub fn effect_span_data(
    context: &aip_execution::trace_context::TraceContext,
    span_id: String,
    run_id: &str,
    op: &str,
    declared_name: Option<&str>,
    depth: usize,
    failure: Option<&str>,
    started: std::time::Instant,
) -> SpanData {
    let kind = EFFECT_SPAN_KINDS.iter().find(|known| **known == op).copied().unwrap_or("other");
    let end_time_nanos = now_nanos();
    let duration_nanos = (started.elapsed().as_nanos() as u64).min(end_time_nanos);
    let mut attributes = vec![
        ("job.id".to_string(), serde_json::Value::String(run_id.to_owned())),
        ("job.depth".to_string(), serde_json::json!(depth)),
        ("aip.effect.kind".to_string(), serde_json::Value::String(kind.to_owned())),
    ];
    if let Some(name) = declared_name.filter(|_| kind != "other") {
        attributes.push(("aip.effect.name".to_string(), serde_json::Value::String(name.to_owned())));
    }
    if let Some(code) = failure {
        attributes.push(("aip.code".to_string(), serde_json::Value::String(code.to_owned())));
    }
    SpanData {
        trace_id: context.trace_id().to_string(),
        span_id,
        parent_span_id: context.span_id().or_else(|| context.parent_span_id()).map(str::to_owned),
        name: format!("EFFECT {kind}"),
        kind: 1,
        start_time_nanos: end_time_nanos.saturating_sub(duration_nanos),
        end_time_nanos,
        attributes,
        status_code: if failure.is_some() { SpanStatusCode::Error } else { SpanStatusCode::Ok },
        status_message: failure.map(ToString::to_string),
    }
}

/// The outbound provider request of an `http` effect, as a CLIENT child of that effect's span.
///
/// It covers only the network exchange with the provider (not the journal, authorization and settlement transactions around it), so a
/// slow provider and a slow database are told apart. Same bounds as the effect span: the integration name only because the definition
/// declared it, a fixed `call`/`webhook` mode, the stable AIP code on failure; never the URL, the idempotency or webhook id, the
/// request or response body, or provider error text.
#[allow(clippy::too_many_arguments)]
pub fn provider_span_data(
    context: &aip_execution::trace_context::TraceContext,
    effect_span_id: &str,
    run_id: &str,
    declared_name: &str,
    webhook: bool,
    depth: usize,
    failure: Option<&str>,
    started: std::time::Instant,
) -> SpanData {
    let end_time_nanos = now_nanos();
    let duration_nanos = (started.elapsed().as_nanos() as u64).min(end_time_nanos);
    let mut attributes = vec![
        ("job.id".to_string(), serde_json::Value::String(run_id.to_owned())),
        ("job.depth".to_string(), serde_json::json!(depth)),
        ("aip.effect.kind".to_string(), serde_json::Value::String("http".to_owned())),
        ("aip.effect.name".to_string(), serde_json::Value::String(declared_name.to_owned())),
        ("aip.provider.mode".to_string(), serde_json::Value::String(if webhook { "webhook" } else { "call" }.to_owned())),
    ];
    if let Some(code) = failure {
        attributes.push(("aip.code".to_string(), serde_json::Value::String(code.to_owned())));
    }
    SpanData {
        trace_id: context.trace_id().to_string(),
        span_id: random_span_id(),
        parent_span_id: Some(effect_span_id.to_owned()),
        name: "HTTP provider".to_owned(),
        kind: 3,
        start_time_nanos: end_time_nanos.saturating_sub(duration_nanos),
        end_time_nanos,
        attributes,
        status_code: if failure.is_some() { SpanStatusCode::Error } else { SpanStatusCode::Ok },
        status_message: failure.map(ToString::to_string),
    }
}

/// One job run (or nested step) as an OTLP span. `state` is the decided job state when known (`SUCCEEDED`, `FAILED`, `CANCELLED`,
/// `RETRY`), anything else is exported as an unset status.
#[allow(clippy::too_many_arguments)]
pub fn job_span_data(
    context: &aip_execution::trace_context::TraceContext,
    operation: &str,
    run_id: &str,
    epoch: i64,
    depth: usize,
    state: &str,
    code: Option<&str>,
    started: std::time::Instant,
) -> SpanData {
    let end_time_nanos = now_nanos();
    let duration_nanos = (started.elapsed().as_nanos() as u64).min(end_time_nanos);
    let mut attributes = vec![
        ("job.operation".to_string(), serde_json::Value::String(operation.to_owned())),
        ("job.id".to_string(), serde_json::Value::String(run_id.to_owned())),
        ("job.depth".to_string(), serde_json::json!(depth)),
        ("job.epoch".to_string(), serde_json::json!(epoch)),
        ("job.state".to_string(), serde_json::Value::String(state.to_owned())),
    ];
    if let Some(code) = code {
        attributes.push(("aip.code".to_string(), serde_json::Value::String(code.to_owned())));
    }
    SpanData {
        trace_id: context.trace_id().to_string(),
        span_id: context.span_id().map_or_else(random_span_id, str::to_owned),
        parent_span_id: context.parent_span_id().map(str::to_owned),
        name: format!("JOB {operation}"),
        kind: 1,
        start_time_nanos: end_time_nanos.saturating_sub(duration_nanos),
        end_time_nanos,
        attributes,
        status_code: SpanStatusCode::from_job_state(state),
        status_message: code.map(ToString::to_string),
    }
}

/// The driver exchange of a native store effect (`mongo` or `redis`), as a CLIENT child of that effect's span.
///
/// It covers only the call to the store, not the journal, authorization and settlement transactions around it, so a slow Redis or Mongo
/// is told apart from a slow relational database. The store system is one of two fixed words; the capability name is the declared one
/// (or absent); never the key, the filter, the document, the command arguments, the URI or driver error text.
#[allow(clippy::too_many_arguments)]
pub fn store_span_data(
    context: &aip_execution::trace_context::TraceContext,
    effect_span_id: &str,
    run_id: &str,
    store: &str,
    declared_name: Option<&str>,
    write: bool,
    depth: usize,
    failure: Option<&str>,
    started: std::time::Instant,
) -> SpanData {
    // Only two stores exist; anything else is reported as the other one rather than minting a label from a caller value.
    let store = if store == "mongo" { "mongo" } else { "redis" };
    let end_time_nanos = now_nanos();
    let duration_nanos = (started.elapsed().as_nanos() as u64).min(end_time_nanos);
    let mut attributes = vec![
        ("job.id".to_string(), serde_json::Value::String(run_id.to_owned())),
        ("job.depth".to_string(), serde_json::json!(depth)),
        ("aip.effect.kind".to_string(), serde_json::Value::String(store.to_owned())),
        ("aip.store.mode".to_string(), serde_json::Value::String(if write { "write" } else { "read" }.to_owned())),
    ];
    if let Some(name) = declared_name {
        attributes.push(("aip.effect.name".to_string(), serde_json::Value::String(name.to_owned())));
    }
    if let Some(code) = failure {
        attributes.push(("aip.code".to_string(), serde_json::Value::String(code.to_owned())));
    }
    SpanData {
        trace_id: context.trace_id().to_string(),
        span_id: random_span_id(),
        parent_span_id: Some(effect_span_id.to_owned()),
        name: format!("STORE {store}"),
        kind: 3,
        start_time_nanos: end_time_nanos.saturating_sub(duration_nanos),
        end_time_nanos,
        attributes,
        status_code: if failure.is_some() { SpanStatusCode::Error } else { SpanStatusCode::Ok },
        status_message: failure.map(ToString::to_string),
    }
}

/// The capability name a span may carry: the exact declared grant, or for a Redis prefix grant the declared pattern that authorized the
/// key (never the key itself). `None` when nothing declared covers the call, so a refused or undeclared request names nothing.
pub fn declared_effect_name(capabilities: &[String], op: &str, name: &str) -> Option<String> {
    if capabilities.iter().any(|grant| *grant == format!("{op}.{name}")) {
        return Some(name.to_owned());
    }
    if op != "redis" {
        return None;
    }
    capabilities
        .iter()
        .filter_map(|grant| grant.strip_prefix("redis."))
        .find(|pattern| pattern.strip_suffix('*').is_some_and(|prefix| !prefix.is_empty() && name.starts_with(prefix)))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aip_execution::trace_context::TraceContext;

    fn keys(span: &SpanData) -> Vec<&str> {
        let mut keys: Vec<&str> = span.attributes.iter().map(|(key, _)| key.as_str()).collect();
        keys.sort_unstable();
        keys
    }

    #[test]
    fn native_store_spans_carry_a_fixed_label_set_and_never_a_key_or_a_minted_name() {
        let context = TraceContext::from_trace_id("4bf92f3577b34da6a3ce929d0e0e4738").with_span_id("00f067aa0ba902b7");
        let started = std::time::Instant::now();
        for (op, kind) in [("redis", "redis"), ("mongo", "mongo")] {
            let effect = effect_span_data(&context, "aaaaaaaaaaaaaaaa".into(), "run-1", op, Some("declared"), 1, None, started);
            assert_eq!(
                (effect.name.as_str(), keys(&effect)),
                (format!("EFFECT {kind}").as_str(), vec!["aip.effect.kind", "aip.effect.name", "job.depth", "job.id"])
            );
            let store =
                store_span_data(&context, "aaaaaaaaaaaaaaaa", "run-1", op, Some("declared"), true, 1, Some("WIRE.ADAPTER_UNAVAILABLE"), started);
            assert_eq!(store.name, format!("STORE {kind}"));
            assert_eq!(store.kind, 3);
            assert_eq!(store.parent_span_id.as_deref(), Some("aaaaaaaaaaaaaaaa"));
            assert_eq!(keys(&store), ["aip.code", "aip.effect.kind", "aip.effect.name", "aip.store.mode", "job.depth", "job.id"]);
            assert_eq!(store.status_code, SpanStatusCode::Error);
        }
        // A worker cannot mint a span name or a store label from a value it controls.
        let minted = effect_span_data(&context, "bbbbbbbbbbbbbbbb".into(), "run-1", "redis:KEY_CANARY", Some("KEY_CANARY"), 0, None, started);
        assert_eq!(minted.name, "EFFECT other");
        assert!(!format!("{minted:?}").contains("KEY_CANARY"));
        let other_store = store_span_data(&context, "bbbbbbbbbbbbbbbb", "run-1", "KEY_CANARY", None, false, 0, None, started);
        assert_eq!(other_store.name, "STORE redis");
        assert!(!format!("{other_store:?}").contains("KEY_CANARY"));
        assert_eq!(keys(&other_store), ["aip.effect.kind", "aip.store.mode", "job.depth", "job.id"], "no declared name, no label");
    }

    #[test]
    fn only_a_declared_grant_names_an_effect() {
        let grants: Vec<String> = ["redis.ext:cache:*", "redis.exact:key", "mongo.docs", "read.Video", "redis.*"].map(String::from).to_vec();
        // The declared pattern, not the key, for a prefix grant; the declared name for an exact grant.
        assert_eq!(declared_effect_name(&grants, "redis", "ext:cache:SECRET").as_deref(), Some("ext:cache:*"));
        assert_eq!(declared_effect_name(&grants, "redis", "exact:key").as_deref(), Some("exact:key"));
        assert_eq!(declared_effect_name(&grants, "mongo", "docs").as_deref(), Some("docs"));
        // Not covered by anything declared: nothing is named. A bare `redis.*` is not a usable pattern.
        assert_eq!(declared_effect_name(&grants, "redis", "other:key"), None);
        assert_eq!(declared_effect_name(&grants, "mongo", "other"), None);
        assert_eq!(declared_effect_name(&grants, "mongo", "ext:cache:x"), None, "prefix patterns exist for Redis only");
    }

    #[test]
    fn job_span_status_follows_the_decided_state_and_names_no_input() {
        let context = TraceContext::from_trace_id("4bf92f3577b34da6a3ce929d0e0e4738").with_span_id("00f067aa0ba902b7");
        let started = std::time::Instant::now();
        for (state, status) in [
            ("SUCCEEDED", SpanStatusCode::Ok),
            ("FAILED", SpanStatusCode::Error),
            ("RETRY", SpanStatusCode::Unset),
            ("UNSETTLED", SpanStatusCode::Unset),
        ] {
            let span = job_span_data(&context, "tally", "run-1", 3, 0, state, None, started);
            assert_eq!((span.name.as_str(), span.status_code), ("JOB tally", status));
            assert_eq!(span.span_id, "00f067aa0ba902b7", "the job span is the span the stored trace context names");
            assert_eq!(keys(&span), ["job.depth", "job.epoch", "job.id", "job.operation", "job.state"]);
        }
    }
}
