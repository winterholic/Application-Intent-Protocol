//! Local, redacted workload budget projection. Only already parsed typed
//! values are included; no provider names, endpoints, model IDs, paths,
//! credentials, environment names or headers are copied or resolved.
use super::{entry, source};
use serde_json::{Map, Value, json};

pub(super) const SCHEMA: &str = "aip-workload-budgets/1";

fn values(raw: Option<&Value>, fields: &[(&str, Value)]) -> Value {
    Value::Object(fields.iter().map(|(key, value)| ((*key).to_owned(), entry(value.clone(), source(raw.and_then(|row| row.get(*key)))))).collect())
}

fn item<'a>(raw: &'a Value, section: &str, index: usize) -> Option<&'a Value> {
    raw.get(section).and_then(|items| items.get(index))
}

fn slot(index: usize, fields: Value) -> Value {
    json!({"index": index, "fields": fields})
}

fn configured(raw: Option<&Value>, enabled: bool) -> Value {
    entry(json!(enabled), source(raw))
}

fn rag_report(config: Option<&super::super::rag::Config>, raw: Option<&Value>) -> Value {
    let mut report = json!({"configured":configured(raw,config.is_some())});
    let Some(config) = config else { return report };
    let empty = Value::Null;
    let raw = raw.unwrap_or(&empty);
    report["corpora"] = Value::Array(
        config
            .corpora
            .iter()
            .enumerate()
            .map(|(index, corpus)| {
                slot(
                    index,
                    values(
                        item(raw, "corpora", index),
                        &[
                            ("dimensions", json!(corpus.dimensions)),
                            ("chunk_chars", json!(corpus.chunk_chars)),
                            ("overlap_chars", json!(corpus.overlap_chars)),
                            ("max_document_bytes", json!(corpus.max_document_bytes)),
                            ("max_document_chunks", json!(corpus.max_document_chunks)),
                            ("max_corpus_chunks", json!(corpus.max_corpus_chunks)),
                            ("max_owner_chunks", json!(corpus.max_owner_chunks)),
                            ("max_top_k", json!(corpus.max_top_k)),
                            ("max_context_chars", json!(corpus.max_context_chars)),
                            ("max_prompt_tokens", json!(corpus.max_prompt_tokens)),
                            ("max_answer_tokens", json!(corpus.max_answer_tokens)),
                            ("timeout_ms", json!(corpus.timeout_ms)),
                        ],
                    ),
                )
            })
            .collect(),
    );
    report["embeddingProviders"] = Value::Array(
        config
            .embedding_providers
            .iter()
            .enumerate()
            .map(|(index, provider)| {
                slot(
                    index,
                    values(
                        item(raw, "embedding_providers", index),
                        &[
                            ("timeout_ms", json!(provider.timeout_ms)),
                            ("max_batch_items", json!(provider.max_batch_items)),
                            ("max_in_flight", json!(provider.max_in_flight)),
                        ],
                    ),
                )
            })
            .collect(),
    );
    report["answerProviders"] = Value::Array(
        config
            .answer_providers
            .iter()
            .enumerate()
            .map(|(index, provider)| {
                slot(
                    index,
                    values(
                        item(raw, "answer_providers", index),
                        &[("timeout_ms", json!(provider.timeout_ms)), ("max_in_flight", json!(provider.max_in_flight))],
                    ),
                )
            })
            .collect(),
    );
    report
}

fn worker_report(config: Option<&super::super::Workers>, raw: Option<&Value>) -> Value {
    let mut report = json!({"configured":configured(raw,config.is_some())});
    let Some(config) = config else { return report };
    let empty = Value::Null;
    let raw = raw.unwrap_or(&empty);
    let raw_limits = raw.get("resource_limits");
    report["resourceLimits"] = json!({"configured":configured(raw_limits,config.resource_limits.is_some())});
    if let Some(limits) = &config.resource_limits {
        report["resourceLimits"]["fields"] = values(
            raw_limits,
            &[
                ("memory_bytes", json!(limits.memory_bytes)),
                ("pids_max", json!(limits.pids_max)),
                ("cpu_quota_micros", json!(limits.cpu_quota_micros)),
                ("cpu_period_micros", json!(limits.cpu_period_micros)),
            ],
        );
    }
    report["integrations"] = Value::Array(
        config
            .integrations
            .iter()
            .enumerate()
            .map(|(index, integration)| {
                let row = item(raw, "integrations", index);
                let raw_stream = row.and_then(|item| item.get("stream"));
                let mut out = slot(
                    index,
                    values(
                        row,
                        &[
                            ("timeout_ms", json!(integration.timeout_ms)),
                            ("max_request_bytes", json!(integration.max_request_bytes)),
                            ("max_response_bytes", json!(integration.max_response_bytes)),
                        ],
                    ),
                );
                out["stream"] = json!({"configured":configured(raw_stream,integration.stream.is_some())});
                if let Some(stream) = &integration.stream {
                    out["stream"]["fields"] = values(
                        raw_stream,
                        &[
                            ("max_frame_bytes", json!(stream.max_frame_bytes)),
                            ("max_frames", json!(stream.max_frames)),
                            ("timeout_ms", json!(stream.timeout_ms)),
                        ],
                    );
                }
                out
            })
            .collect(),
    );
    report["models"] = Value::Array(
        config
            .models
            .iter()
            .enumerate()
            .map(|(index, model)| {
                let row = item(raw, "models", index);
                let raw_budget = row.and_then(|item| item.get("budget"));
                let mut out = slot(
                    index,
                    values(row, &[("max_input_bytes", json!(model.max_input_bytes)), ("max_output_tokens", json!(model.max_output_tokens))]),
                );
                out["tokenBudget"] = json!({"configured":configured(raw_budget,model.budget.is_some())});
                if let Some(budget) = &model.budget {
                    out["tokenBudget"]["fields"] =
                        values(raw_budget, &[("tokens", json!(budget.tokens)), ("window_seconds", json!(budget.window_seconds))]);
                }
                out
            })
            .collect(),
    );
    report["outboundWebhooks"] = Value::Array(
        config
            .outbound_webhooks
            .iter()
            .enumerate()
            .map(|(index, webhook)| {
                slot(
                    index,
                    values(
                        item(raw, "outbound_webhooks", index),
                        &[("timeout_ms", json!(webhook.timeout_ms)), ("max_request_bytes", json!(webhook.max_request_bytes))],
                    ),
                )
            })
            .collect(),
    );
    report
}

/// Report only explicitly supplied/configured workload sections; a config
/// with all of these settings absent retains the old effective-config shape.
/// Explicit null is not omission. This is typed static interpretation, not
/// capacity measured at a provider, worker startup or deployment readiness.
pub(super) fn report(config: &super::super::Config, raw: &Value) -> Option<Value> {
    let mut groups = Map::new();
    let raw_rag = raw.get("rag");
    if raw_rag.is_some() || config.rag.is_some() {
        groups.insert("rag".into(), rag_report(config.rag.as_ref(), raw_rag));
    }
    let raw_workers = raw.get("workers");
    if raw_workers.is_some() || config.workers.is_some() {
        groups.insert("workers".into(), worker_report(config.workers.as_ref(), raw_workers));
    }
    let raw_otlp = raw.get("otlp");
    if raw_otlp.is_some() || config.otlp.is_some() {
        let mut out = json!({"configured":configured(raw_otlp,config.otlp.is_some())});
        if let Some(otlp) = &config.otlp {
            out["fields"] = values(raw_otlp, &[("timeout_ms", json!(otlp.timeout_ms))]);
        }
        groups.insert("otlp".into(), out);
    }
    if groups.is_empty() {
        return None;
    }
    groups.insert("schema".into(), json!(SCHEMA));
    groups.insert("scope".into(), json!("static-config-only"));
    groups.insert("readinessChecked".into(), json!(false));
    Some(Value::Object(groups))
}

#[cfg(test)]
mod tests;
