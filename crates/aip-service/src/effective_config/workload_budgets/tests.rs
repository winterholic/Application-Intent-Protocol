use super::*;
use std::{fs, path::PathBuf};

const DEFAULTS: &str = include_str!("service-defaults.json");
const OVERRIDES: &str = include_str!("service-overrides.json");
const DEFINITION: &str = include_str!("app.aip");

fn resolved(original: &str) -> (super::super::super::Config, Value) {
    let config = crate::parse_configuration(original).unwrap();
    let report = super::super::report(&config, original).unwrap();
    (config, report)
}

fn expect(report: &Value, path: &str, value: Value, origin: &'static str) {
    assert_eq!(report.pointer(path), Some(&entry(value, origin)), "{path}");
}

#[test]
fn typed_defaults_and_partial_workload_overrides_are_visible() {
    let (default_config, old) = resolved(DEFAULTS);
    let (overridden_config, new) = resolved(OVERRIDES);
    let old = &old["workloadBudgets"];
    let new = &new["workloadBudgets"];
    assert_eq!(old["schema"], SCHEMA);
    assert_eq!(old["scope"], "static-config-only");
    assert_eq!(old["readinessChecked"], false);
    let default_rag = default_config.rag.as_ref().unwrap();
    let new_rag = overridden_config.rag.as_ref().unwrap();
    assert_eq!(default_rag.embedding_providers[0].timeout_ms, 30_000);
    assert_eq!(new_rag.embedding_providers[0].timeout_ms, 12_000);
    expect(old, "/rag/embeddingProviders/0/fields/timeout_ms", json!(default_rag.embedding_providers[0].timeout_ms), "default");
    expect(new, "/rag/embeddingProviders/0/fields/timeout_ms", json!(new_rag.embedding_providers[0].timeout_ms), "explicit");
    expect(old, "/rag/embeddingProviders/0/fields/max_in_flight", json!(8), "default");
    expect(new, "/rag/embeddingProviders/0/fields/max_in_flight", json!(2), "explicit");
    expect(new, "/rag/embeddingProviders/0/fields/max_batch_items", json!(16), "default");
    assert_eq!(old["rag"]["embeddingProviders"][1], new["rag"]["embeddingProviders"][1]);
    assert_eq!(old["rag"]["answerProviders"], new["rag"]["answerProviders"]);
    expect(old, "/rag/embeddingProviders/1/fields/max_in_flight", json!(3), "explicit");
    expect(new, "/rag/corpora/0/fields/overlap_chars", json!(16), "explicit");
    expect(old, "/rag/corpora/0/fields/overlap_chars", json!(0), "default");
    expect(old, "/rag/corpora/0/fields/max_owner_chunks", Value::Null, "default");
    expect(new, "/rag/corpora/0/fields/max_owner_chunks", Value::Null, "explicit-null");
    for key in [
        "dimensions",
        "chunk_chars",
        "max_document_bytes",
        "max_document_chunks",
        "max_corpus_chunks",
        "max_top_k",
        "max_context_chars",
        "max_prompt_tokens",
        "max_answer_tokens",
        "timeout_ms",
    ] {
        assert_eq!(old["rag"]["corpora"][0]["fields"][key], new["rag"]["corpora"][0]["fields"][key], "{key}");
    }
    expect(old, "/workers/resourceLimits/configured", json!(false), "default");
    expect(new, "/workers/resourceLimits/configured", json!(true), "explicit");
    expect(new, "/workers/resourceLimits/fields/memory_bytes", json!(134217728), "explicit");
    expect(new, "/workers/resourceLimits/fields/cpu_period_micros", json!(100000), "explicit");
    expect(old, "/workers/integrations/0/stream/fields/max_frames", json!(64), "explicit");
    expect(old, "/workers/integrations/1/stream/configured", json!(false), "default");
    assert_eq!(old["workers"]["integrations"], new["workers"]["integrations"]);
    expect(old, "/workers/models/0/tokenBudget/configured", json!(false), "default");
    expect(new, "/workers/models/0/tokenBudget/fields/tokens", json!(4096), "explicit");
    expect(new, "/workers/models/0/tokenBudget/fields/window_seconds", json!(3600), "explicit");
    expect(old, "/workers/outboundWebhooks/0/fields/timeout_ms", json!(10000), "default");
    expect(new, "/workers/outboundWebhooks/0/fields/timeout_ms", json!(4000), "explicit");
    expect(new, "/workers/outboundWebhooks/0/fields/max_request_bytes", json!(262144), "default");
    expect(old, "/otlp/fields/timeout_ms", json!(5000), "default");
    expect(new, "/otlp/fields/timeout_ms", json!(2500), "explicit");
    assert_eq!(new["rag"]["embeddingProviders"][0]["index"], 0);
    assert_eq!(new["rag"]["embeddingProviders"][1]["index"], 1);
}

#[test]
fn omitted_workload_sections_keep_old_report_shape_and_null_has_own_origin() {
    let mut base: Value = serde_json::from_str(DEFAULTS).unwrap();
    for section in ["workers", "rag", "otlp"] {
        base.as_object_mut().unwrap().remove(section);
    }
    let (_, old) = resolved(&base.to_string());
    assert!(old.get("workloadBudgets").is_none());
    for actual in [DEFAULTS, OVERRIDES] {
        let (_, mut projection) = resolved(actual);
        projection.as_object_mut().unwrap().remove("workloadBudgets");
        assert_eq!(projection, old, "original effective-config fields must stay unchanged");
    }
    for section in ["workers", "rag", "otlp"] {
        base[section] = Value::Null;
    }
    let (_, mut null_report) = resolved(&base.to_string());
    let added = null_report.as_object_mut().unwrap().remove("workloadBudgets").unwrap();
    assert_eq!(null_report, old);
    for section in ["workers", "rag", "otlp"] {
        assert_eq!(added[section], json!({"configured":entry(json!(false),"explicit-null")}));
    }
    let mut nested: Value = serde_json::from_str(DEFAULTS).unwrap();
    nested["workers"]["models"][0]["budget"] = Value::Null;
    nested["workers"]["resource_limits"] = Value::Null;
    nested["workers"]["integrations"][1]["stream"] = Value::Null;
    let (_, nested_report) = resolved(&nested.to_string());
    let shown = &nested_report["workloadBudgets"];
    expect(shown, "/workers/models/0/tokenBudget/configured", json!(false), "explicit-null");
    expect(shown, "/workers/resourceLimits/configured", json!(false), "explicit-null");
    expect(shown, "/workers/integrations/1/stream/configured", json!(false), "explicit-null");
    assert!(shown.pointer("/workers/models/0/tokenBudget/fields").is_none());
    assert!(shown.pointer("/workers/resourceLimits/fields").is_none());
}

#[test]
fn projection_does_not_copy_names_endpoints_paths_or_secret_material() {
    for input in [DEFAULTS, OVERRIDES] {
        let (_, report) = resolved(input);
        let shown = report["workloadBudgets"].to_string();
        for forbidden in [
            "private-",
            "PRIVATE_",
            "budget-provider.example",
            "budget-observe.example",
            "budget-worker-directory",
            "BUDGET_EXAMPLE_ENV",
            "x-example-marker",
            "authorization",
        ] {
            assert!(!shown.contains(forbidden), "{forbidden}");
        }
        // Report metadata is structural, with only numeric/boolean/null values.
        fn walk(node: &Value) {
            if let Some(value) = node.get("value") {
                assert!(value.is_number() || value.is_boolean() || value.is_null(), "{value}");
            } else if let Some(object) = node.as_object() {
                for child in object.values() {
                    walk(child);
                }
            } else if let Some(array) = node.as_array() {
                for child in array {
                    walk(child);
                }
            }
        }
        walk(&report["workloadBudgets"]);
    }
}

#[test]
fn invalid_values_still_use_original_typed_parser() {
    let mut bad: Value = serde_json::from_str(DEFAULTS).unwrap();
    bad["rag"]["embedding_providers"][0]["timeout_ms"] = Value::Null;
    assert!(crate::parse_configuration(&bad.to_string()).is_err());
    let mut bad: Value = serde_json::from_str(DEFAULTS).unwrap();
    bad["workers"]["models"][0]["budget"] = json!({"tokens":100,"window_millis":50});
    assert!(crate::parse_configuration(&bad.to_string()).is_err());
    let mut bad: Value = serde_json::from_str(DEFAULTS).unwrap();
    bad["otlp"]["timeout_ms"] = json!("2500");
    assert!(crate::parse_configuration(&bad.to_string()).is_err());
}

#[tokio::test]
async fn preflight_projects_workload_budgets_from_the_actual_static_entrypoint() {
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let dir = Temp(std::env::temp_dir().join(format!("aip-workload-budget-{}", uuid::Uuid::new_v4())));
    fs::create_dir(&dir.0).unwrap();
    let app = dir.0.join("app.aip");
    let config = dir.0.join("service.json");
    fs::write(&app, DEFINITION).unwrap();
    for original in [DEFAULTS, OVERRIDES] {
        fs::write(&config, original).unwrap();
        let report = crate::preflight::run(crate::preflight::Request { file: app.clone(), config: Some(config.clone()), adapter: None, live: false })
            .await
            .unwrap_or_else(|error| error);
        assert_eq!(report["schema"], "aip-preflight/1");
        assert_eq!(report["target"]["configChecked"], true, "{report}");
        let (_, direct) = resolved(original);
        assert_eq!(report["effectiveConfig"]["workloadBudgets"], direct["workloadBudgets"]);
        assert_eq!(report["effectiveConfig"]["workloadBudgets"]["readinessChecked"], false);
    }
    let report =
        crate::preflight::run(crate::preflight::Request { file: app, config: None, adapter: None, live: false }).await.unwrap_or_else(|error| error);
    assert!(report.get("effectiveConfig").is_none());
}
