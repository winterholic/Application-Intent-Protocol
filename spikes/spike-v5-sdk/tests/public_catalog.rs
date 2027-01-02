//! DX-01 / DX-02: the public declaration projection and the feature registry.
use serde_json::{json, Value};
use spike_v1_fixture::{digest, load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::public_catalog::{feature_registry, features_in_use, public_declarations, registry_ids, VERSION};

const SOURCE: &str = include_str!("../../spike-v6-transport/tests/fixtures/public-catalog.aip");

fn facts(source: &str) -> Value {
    load_str(source, Form::A).unwrap_or_else(|errors| panic!("{:?}", errors.iter().map(|e| e.msg.clone()).collect::<Vec<_>>())).execution
}

#[test]
fn projection_carries_every_declared_family_and_feature() {
    let facts = facts(SOURCE);
    let declarations = public_declarations(&facts, IdWire::DecimalString);
    assert_eq!(declarations["version"], VERSION);
    assert_eq!(declarations["authorization"], "checked-on-call");
    let counter = &declarations["resources"]["Counter"];
    assert_eq!(counter["read"]["filter"], json!(["id.eq"]));
    assert!(counter["apply"]["bump"].is_object());
    assert!(counter["apply"].get("hidden").is_none(), "internal transition stays private");
    assert!(counter["create"]["fields"]["code"].is_object());
    assert_eq!(counter["upsert"]["key"], json!(["owner", "code"]));
    assert!(counter["aggregates"]["tallyCount"].is_object());
    assert!(declarations["resources"]["Trade"]["read"]["window"]["windows"]["top"].is_object());
    assert!(declarations["resources"]["Trade"]["read"]["window"].get("definition").is_none());
    assert_eq!(declarations["operations"]["fetch"]["priority"], "high");
    assert!(declarations["operations"]["fetch"].get("queue").is_none(), "the queue name is operator topology, not part of the caller's view");
    assert_eq!(declarations["operations"]["fetch"]["accessKinds"], json!(["events"]));
    let workflow = &declarations["operations"]["pipeline"]["workflow"];
    assert_eq!(workflow["failure"], "collect");
    assert_eq!(workflow["steps"][0]["fanOut"], json!({"bound":8,"max":2}));
    assert_eq!(workflow["steps"][2]["kind"], "wait");
    assert_eq!(workflow["signals"]["approve"]["payload"]["approved"]["type"], "Bool");
    assert_eq!(declarations["operations"]["ask"]["lifetime"], "stream");
    let used = &declarations["featuresInUse"];
    for id in [
        "expose.read",
        "expose.apply",
        "expose.create",
        "expose.upsert",
        "expose.aggregate",
        "aggregate.count-public",
        "expose.window",
        "operation.stream",
        "operation.stream.outbound",
        "operation.stream.model",
        "operation.job",
        "operation.priority",
        "operation.queue",
        "operation.workflow",
        "operation.workflow.fan-out",
        "operation.workflow.wait",
        "operation.access.events",
    ] {
        assert!(used[id].is_array(), "{id} not reported: {used}");
    }
}

#[test]
fn every_reported_feature_is_in_the_registry_and_the_registry_names_the_2026_12_26_features() {
    let ids = registry_ids();
    for id in features_in_use(&facts(SOURCE)).keys() {
        assert!(ids.contains(&id.as_str()), "{id} missing from the registry");
    }
    for required in [
        "operation.stream",
        "operation.stream.outbound",
        "operation.stream.model",
        "operation.workflow",
        "operation.workflow.wait",
        "jobs.signal",
        "operation.priority",
        "operation.queue",
        "jobs.queue-pools",
        "expose.upsert",
        "expose.window",
        "security.consent",
        "security.delegation",
        "security.identity-verification",
        "security.export-erase",
        "http.outbound-rate-limit",
        "jobs.settle",
        "http.provider-modules",
        "store.redis-tls",
        "aggregate.count-public",
    ] {
        assert!(ids.contains(&required), "{required}");
    }
    for entry in feature_registry().as_array().unwrap() {
        assert!(["definition", "operator", "access"].contains(&entry["source"].as_str().unwrap()));
        assert!(entry["adapters"].as_array().is_some_and(|a| !a.is_empty()));
        assert!(entry["docs"].as_str().unwrap().starts_with("product/") || entry["docs"].as_str().unwrap().starts_with("spec/"));
    }
}

/// Privacy negative oracle: change only private metadata and the public projection must not move.
#[test]
fn private_metadata_never_changes_the_projection() {
    let base = public_declarations(&facts(SOURCE), IdWire::DecimalString);
    let rendered = base.to_string();
    for secret in [
        "billingProviderSecretName",
        "assistantSecretName",
        "hiddenTopic",
        "private.relay",
        "private.fetch",
        "private.merge",
        "hiddenAccessName",
        "rows read",
        "owner = actor",
    ] {
        assert!(!rendered.contains(secret), "{secret} leaked");
    }
    for key in ["executionDigest", "readOnlyContractFingerprint", "implementation", "nativePlan", "sources", "constants"] {
        assert!(!rendered.contains(&format!("\"{key}\"")), "{key} leaked");
    }
    let renamed = SOURCE
        .replace("billingProviderSecretName", "otherName1")
        .replace("assistantSecretName", "otherName2")
        .replace("hiddenTopic", "otherTopic")
        .replace("private.", "other.")
        .replace("rows read when owner = actor\n  unique", "rows read when owner = actor or hits = 0\n  unique")
        .replace("field secret read when owner = actor", "field secret read when actor != null");
    let renamed_facts = facts(&renamed);
    assert_ne!(digest(&facts(SOURCE)), digest(&renamed_facts), "the mutation must change the author facts");
    assert_eq!(public_declarations(&renamed_facts, IdWire::DecimalString), base);
}

#[test]
fn projection_is_deterministic_and_wire_specific() {
    let facts = facts(SOURCE);
    let decimal = public_declarations(&facts, IdWire::DecimalString);
    assert_eq!(decimal, public_declarations(&facts, IdWire::DecimalString));
    let safe = public_declarations(&facts, IdWire::SafeNumber);
    assert_eq!(safe["idWire"], "safe-number-v13");
    assert_ne!(decimal["idWire"], safe["idWire"]);
}

#[test]
fn a_definition_without_new_features_reports_only_what_it_uses() {
    let plain = "actor Member\nresource Member { fields { id: Id } rows read when id = actor expose read { select id; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } } }";
    let used = features_in_use(&facts(plain));
    assert_eq!(used.keys().map(String::as_str).collect::<Vec<_>>(), vec!["expose.read"]);
}

/// FLOW-02: `compensate` marks one PostgreSQL-only feature, and only on an operation whose workflow declares it.
#[test]
fn a_workflow_compensation_is_reported_only_when_declared_and_is_a_postgres_feature() {
    let base = include_str!("../../spike-v6-transport/tests/fixtures/workflow-saga-base.aip");
    let with = "with { orderId: input.orderId }";
    let saga = base.replace(
        &format!("step reserve {{ operation reserveStock; {with} }}"),
        &format!("step reserve {{ operation reserveStock; {with}; compensate releaseStock {with} }}"),
    );
    assert_ne!(saga, base);
    assert_eq!(features_in_use(&facts(&saga)).get("operation.workflow.compensate"), Some(&vec!["placeOrder".to_owned()]));
    let plain = features_in_use(&facts(base));
    assert!(!plain.contains_key("operation.workflow.compensate"), "no declaration, no feature");
    assert!(plain.contains_key("operation.workflow"));
    let entry =
        feature_registry().as_array().unwrap().iter().find(|entry| entry["id"] == "operation.workflow.compensate").cloned().expect("registered");
    assert_eq!(entry["adapters"], json!(["postgres"]), "a feature missing an adapter is refused there, never emulated");
    assert_eq!(entry["source"], "definition");
    // The caller-visible projection of the workflow is unchanged by the declaration: the undo is server-owned.
    let shown = |facts: &Value| public_declarations(facts, IdWire::DecimalString)["operations"]["placeOrder"]["workflow"].clone();
    assert_eq!(shown(&facts(&saga)), shown(&facts(base)));
}
