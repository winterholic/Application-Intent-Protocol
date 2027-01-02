//! DX-01 / DX-02: the caller-visible declaration catalog (`aip-public-declarations/1`) and the framework feature registry
//! (`aip-feature-catalog/1`).
//!
//! One projector below the CLI and the transport. The local `aip service catalog`, the authenticated `POST /capabilities`
//! (opt-in) and the TypeScript and Python SDKs all carry exactly this value, so a parity test compares bytes, not intent.
//!
//! The projection is built from an explicit allowlist of names, types, ranges and bounds that a caller needs to form a
//! valid request. It is never an erased copy of the author facts. Not in it, by construction: the execution digest and the
//! read-only fingerprint, policy and default expressions, implementation names, the names behind an `access` grant (only the
//! grant kind is shown), raw report and window definitions, compose source maps, internal transitions and extensions,
//! resources that expose nothing, row values. A declaration is not an authorization: every call is still checked on call.

use super::{
    aggregate_contract_descriptors, apply_input_descriptors, callable_fields, compose_contract_descriptors, create_contract_descriptors,
    extension_descriptors, operation_descriptors, read_descriptors, write_extension_descriptors,
};
use serde_json::{json, Map, Value};
use spike_v1_fixture::contract_metadata::IdWire;
use std::collections::BTreeMap;

pub const VERSION: &str = "aip-public-declarations/1";
pub const FEATURE_VERSION: &str = "aip-feature-catalog/1";

/// The one request member a client sends to `/capabilities` to opt in: `{"projection":"aip-public-declarations/1"}`.
/// Any other member or value is refused, so an unknown future projection can never be mistaken for this one.
pub fn projection_request(body: &Value) -> Result<bool, &'static str> {
    let Some(body) = body.as_object() else { return Err("capabilities 본문은 객체") };
    match (body.len(), body.get("projection")) {
        (0, _) => Ok(false),
        (1, Some(Value::String(name))) if name == VERSION => Ok(true),
        (1, Some(_)) => Err("알 수 없는 capabilities projection"),
        _ => Err("capabilities 본문은 빈 객체 또는 {projection}"),
    }
}

fn without(value: &Value, keys: &[&str]) -> Value {
    match value.as_object() {
        Some(map) => Value::Object(map.iter().filter(|(key, _)| !keys.contains(&key.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()),
        None => value.clone(),
    }
}

fn read_entry(facts: &Value, descriptors: &Value, resource: &str) -> Option<Value> {
    let expose = &facts["resources"][resource]["exposeRead"];
    if !expose.is_object() {
        return None;
    }
    let mut entry = without(&descriptors[resource], &["report", "window"]);
    entry["filter"] = expose["filter"].clone();
    entry["sort"] = expose["sort"].clone();
    entry["budget"] = expose["budget"].clone();
    // A report's result shape and explicitly selected caller filter keys are public inputs.
    // The underlying grouping, aggregation and policy definitions remain private.
    if descriptors[resource]["report"].is_object() {
        entry["report"] = without(&descriptors[resource]["report"], &["definition"]);
        if expose["report"]["filter"].is_array() {
            entry["report"]["filter"] = expose["report"]["filter"].clone();
        }
    }
    if descriptors[resource]["window"].is_object() {
        entry["window"] = without(&descriptors[resource]["window"], &["definition"]);
    }
    Some(entry)
}

fn operation_entries(facts: &Value) -> Value {
    let mut operations = operation_descriptors(facts);
    for (name, descriptor) in operations.as_object_mut().into_iter().flatten() {
        let declaration = &facts["operations"][name.as_str()];
        // Grant kinds only. `files.uploads` or `http.billing` name server-side configuration the caller does not need.
        let mut kinds: Vec<&str> = declaration["access"].as_object().into_iter().flatten().filter_map(|(grant, _)| grant.split('.').next()).collect();
        kinds.sort_unstable();
        kinds.dedup();
        if !kinds.is_empty() {
            descriptor["accessKinds"] = json!(kinds);
        }
        if let Some(priority) = declaration["priority"].as_str() {
            descriptor["priority"] = json!(priority);
        }
        if declaration["workflow"].is_object() {
            descriptor["workflow"] = workflow_entry(facts, &declaration["workflow"]);
        }
        if let Some(errors) = crate::refusal_sidecar::contract_errors(facts, &declaration["requires"]) {
            descriptor["errors"] = errors;
        }
        // `dependencies.nativePlan` is an implementation detail of a keyed native operation.
        descriptor["dependencies"] = without(&descriptor["dependencies"], &["nativePlan"]);
    }
    operations
}

fn workflow_entry(facts: &Value, workflow: &Value) -> Value {
    let mut steps = Vec::new();
    let mut signals = Map::new();
    for step in workflow["steps"].as_array().into_iter().flatten() {
        let mut entry = json!({"name":step["name"],"after":step["after"]});
        if let Some(each) = step["each"].as_object() {
            entry["fanOut"] = json!({"bound":each["bound"],"max":each["max"]});
        }
        if step["wait"].is_object() {
            entry["kind"] = json!("wait");
            entry["signal"] = step["wait"]["signal"].clone();
            entry["timeoutMs"] = step["wait"]["timeoutMs"].clone();
            let payload = callable_fields(facts, step["payload"].as_array().map(Vec::as_slice).unwrap_or_default(), true);
            if let Some(name) = step["wait"]["signal"].as_str() {
                signals.insert(name.to_owned(), json!({"step":step["name"],"payload":payload}));
            }
        } else {
            entry["kind"] = json!("operation");
            entry["operation"] = step["operation"].clone();
        }
        steps.push(entry);
    }
    let mut results: Vec<&String> = workflow["result"].as_object().into_iter().flatten().map(|(name, _)| name).collect();
    results.sort_unstable();
    json!({"expireMs":workflow["expireMs"],"failure":workflow["failure"],"steps":steps,"signals":signals,"result":results})
}

/// Resource-level declarations for the six direct families, from the same descriptor builders the generated bindings use.
fn resource_entries(facts: &Value, wire: IdWire) -> Value {
    let reads = read_descriptors(facts);
    let apply_inputs = apply_input_descriptors(facts);
    let creates = create_contract_descriptors(facts, wire);
    let composes = compose_contract_descriptors(facts, wire);
    let aggregates = aggregate_contract_descriptors(facts);
    let read_extensions = extension_descriptors(facts);
    let write_extensions = write_extension_descriptors(facts);
    let mut resources = Map::new();
    for (resource, body) in facts["resources"].as_object().into_iter().flatten() {
        let mut entry = Map::new();
        if let Some(read) = read_entry(facts, &reads, resource) {
            entry.insert("read".into(), read);
        }
        let mut applies = Map::new();
        for (name, exposure) in body["exposeApply"].as_object().into_iter().flatten() {
            if exposure["internal"] != true {
                let input = &apply_inputs[format!("{resource}.{name}")];
                let mut entry = if input.is_object() { input.clone() } else { json!({}) };
                // BIZ-03: the declared refusals of this transition, only when it declares some.
                if let Some(errors) = crate::refusal_sidecar::contract_errors(facts, &body["transitions"][name.as_str()]["requires"]) {
                    entry["errors"] = errors;
                }
                applies.insert(name.clone(), entry);
            }
        }
        if !applies.is_empty() {
            entry.insert("apply".into(), Value::Object(applies));
        }
        if body["exposeCreate"].is_object() {
            entry.insert("create".into(), creates[resource].clone());
        }
        if body["exposeCompose"].is_object() {
            let mut compose = composes[resource].clone();
            for create in compose["creates"].as_object_mut().into_iter().flat_map(|map| map.values_mut()) {
                *create = without(create, &["constants", "sources"]);
            }
            entry.insert("compose".into(), compose);
        }
        if body["exposeUpsert"].is_object() {
            entry.insert("upsert".into(), json!({"key":body["exposeUpsert"]["key"],"onConflict":body["exposeUpsert"]["onConflict"]}));
        }
        let prefix = format!("{resource}.");
        let mut by_name = |source: &Value, target: &str, strip: &[&str]| {
            let mut items = Map::new();
            for (full, descriptor) in source.as_object().into_iter().flatten() {
                if let Some(name) = full.strip_prefix(&prefix) {
                    items.insert(name.to_owned(), without(descriptor, strip));
                }
            }
            if !items.is_empty() {
                entry.insert(target.into(), Value::Object(items));
            }
        };
        by_name(&aggregates, "aggregates", &[]);
        by_name(&read_extensions, "readExtensions", &[]);
        // The `access` of a write extension lists the transitions it may call. Those names are implementation, not contract.
        by_name(&write_extensions, "writeExtensions", &["access"]);
        if !entry.is_empty() {
            resources.insert(resource.clone(), Value::Object(entry));
        }
    }
    Value::Object(resources)
}

/// The feature ids a definition uses, with the names that use them (resource, `Resource.member` or operation names).
/// Operator-level features (providers, privacy, rate limits ...) are not in a definition and never appear here.
pub fn features_in_use(facts: &Value) -> BTreeMap<String, Vec<String>> {
    let mut used: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut mark = |id: &str, name: String| used.entry(id.to_owned()).or_default().push(name);
    for (resource, body) in facts["resources"].as_object().into_iter().flatten() {
        let read = &body["exposeRead"];
        if read.is_object() {
            mark("expose.read", resource.clone());
            if read["report"].is_object() {
                mark("expose.report", resource.clone());
            }
            if read["windows"].as_object().is_some_and(|windows| !windows.is_empty()) {
                mark("expose.window", resource.clone());
            }
        }
        for (name, exposure) in body["exposeApply"].as_object().into_iter().flatten() {
            if exposure["internal"] != true {
                mark("expose.apply", format!("{resource}.{name}"));
            }
        }
        for (id, key) in [("expose.create", "exposeCreate"), ("expose.compose", "exposeCompose"), ("expose.upsert", "exposeUpsert")] {
            if body[key].is_object() {
                mark(id, resource.clone());
            }
        }
        for name in body["exposeAggregates"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            mark("expose.aggregate", format!("{resource}.{name}"));
            if body["aggregates"][name]["countScope"] == "public" {
                mark("aggregate.count-public", format!("{resource}.{name}"));
            }
        }
        for (name, extension) in body["extensions"].as_object().into_iter().flatten() {
            if extension["internal"] != true {
                mark("expose.extension", format!("{resource}.{name}"));
            }
        }
    }
    for (name, operation) in facts["operations"].as_object().into_iter().flatten() {
        let kind = operation["kind"].as_str().unwrap_or("read");
        mark(
            match kind {
                "job" => "operation.job",
                "stream" => "operation.stream",
                _ => "operation.read",
            },
            name.clone(),
        );
        for grant in operation["access"].as_object().into_iter().flatten().map(|(grant, _)| grant.as_str()) {
            let access = grant.split('.').next().unwrap_or_default();
            mark(&format!("operation.access.{access}"), name.clone());
            if kind == "stream" && access == "http" {
                mark("operation.stream.outbound", name.clone());
            }
            if kind == "stream" && access == "model" {
                mark("operation.stream.model", name.clone());
            }
        }
        if operation["priority"].is_string() {
            mark("operation.priority", name.clone());
        }
        // The queue name itself stays off the public projection: it names how the operator splits the deployment.
        if operation["queue"].is_string() {
            mark("operation.queue", name.clone());
        }
        if let Some(workflow) = operation["workflow"].as_object() {
            mark("operation.workflow", name.clone());
            for step in workflow["steps"].as_array().into_iter().flatten() {
                if step["each"].is_object() {
                    mark("operation.workflow.fan-out", name.clone());
                }
                if step["wait"].is_object() {
                    mark("operation.workflow.wait", name.clone());
                }
                if step["compensate"].is_object() {
                    mark("operation.workflow.compensate", name.clone());
                }
            }
        }
    }
    for names in used.values_mut() {
        names.sort_unstable();
        names.dedup();
    }
    used
}

struct Feature {
    id: &'static str,
    area: &'static str,
    /// `definition`: declared in the `.aip` source. `operator`: configured or run by the operator. `access`: a managed
    /// worker capability an operation declares.
    source: &'static str,
    /// Adapters with a supported implementation. A feature missing an adapter is refused there, never emulated.
    adapters: &'static [&'static str],
    title: &'static str,
    docs: &'static str,
}

const PG: &[&str] = &["postgres"];
/// The Mongo and Redis worker capabilities are built only by the MySQL `service serve` path today.
const MYSQL: &[&str] = &["mysql"];
const PG_MYSQL: &[&str] = &["postgres", "mysql"];

#[rustfmt::skip]
const FEATURES: &[Feature] = &[
    Feature { id:"expose.read", area:"data", source:"definition", adapters:PG_MYSQL, title:"Typed read with filter, sort, traversal and a row/cost budget", docs:"product/SDK.md#읽기-질의-모양" },
    Feature { id:"expose.report", area:"data", source:"definition", adapters:PG, title:"Grouped report read", docs:"product/SDK.md#그룹-보고서-제한된-main-후보-실제-postgresql-회귀" },
    Feature { id:"expose.window", area:"data", source:"definition", adapters:PG_MYSQL, title:"Window projections (rank, running sum) over policy-visible rows (DATA-14)", docs:"spec/definition-syntax.md" },
    Feature { id:"expose.apply", area:"data", source:"definition", adapters:PG_MYSQL, title:"Declared transition with typed patch and bulk bound", docs:"product/SDK.md" },
    Feature { id:"expose.create", area:"data", source:"definition", adapters:PG_MYSQL, title:"Create with declared fields", docs:"product/SDK.md#묶음bundle과-조합compose" },
    Feature { id:"expose.compose", area:"data", source:"definition", adapters:PG_MYSQL, title:"Compose: create rows and run a transition in one transaction", docs:"product/SDK.md#묶음bundle과-조합compose" },
    Feature { id:"expose.upsert", area:"data", source:"definition", adapters:PG_MYSQL, title:"Natural-key upsert (DATA-21)", docs:"spec/definition-syntax.md" },
    Feature { id:"expose.aggregate", area:"data", source:"definition", adapters:PG_MYSQL, title:"Standalone and per-row aggregates", docs:"product/SDK.md#aggregate-authorization-contract" },
    Feature { id:"aggregate.count-public", area:"security", source:"definition", adapters:PG_MYSQL, title:"Explicit public count that also counts rows the caller cannot read (SEC-01)", docs:"product/SDK.md#public-count-contract-공개-count-계약" },
    Feature { id:"expose.extension", area:"execution", source:"definition", adapters:PG_MYSQL, title:"Resource read and write extension run by a managed worker", docs:"product/MANAGED-EXECUTION.md" },
    Feature { id:"operation.read", area:"execution", source:"definition", adapters:PG_MYSQL, title:"Synchronous operation without a business resource", docs:"product/SDK.md#resource-독립-operation" },
    Feature { id:"operation.job", area:"execution", source:"definition", adapters:PG_MYSQL, title:"Durable job with journal, lease, retry and unknown-outcome handling", docs:"product/MANAGED-EXECUTION.md" },
    Feature { id:"operation.stream", area:"communication", source:"definition", adapters:PG, title:"Streaming operation: typed chunks over SSE, one terminal frame (HTTP-05)", docs:"product/MANAGED-EXECUTION.md#스트리밍-operation-operation-stream" },
    Feature { id:"operation.stream.outbound", area:"communication", source:"access", adapters:PG, title:"Outbound provider stream from an extension (ctx.http.stream)", docs:"product/MANAGED-EXECUTION.md#outbound-stream-ctxhttpstream" },
    Feature { id:"operation.stream.model", area:"communication", source:"access", adapters:PG, title:"Governed model call with a token budget (ctx.model.stream)", docs:"product/MANAGED-EXECUTION.md#model-호출-ctxmodelstream" },
    Feature { id:"operation.workflow", area:"execution", source:"definition", adapters:PG_MYSQL, title:"Server-owned job graph with failure policy and typed result (JOB-02)", docs:"product/MANAGED-EXECUTION.md#워크플로-job-그래프-fan-outfan-in-신호-대기" },
    Feature { id:"operation.workflow.fan-out", area:"execution", source:"definition", adapters:PG_MYSQL, title:"Bounded fan-out and fan-in over a list input (JOB-03)", docs:"product/MANAGED-EXECUTION.md#워크플로-job-그래프-fan-outfan-in-신호-대기" },
    Feature { id:"operation.workflow.wait", area:"execution", source:"definition", adapters:PG_MYSQL, title:"Durable wait for a signal with a timeout, no worker held (JOB-04)", docs:"product/MANAGED-EXECUTION.md#신호-대기-wait" },
    Feature { id:"operation.workflow.compensate", area:"execution", source:"definition", adapters:PG, title:"Per-step compensation: a declared undo job runs in reverse order when a workflow ends without success (FLOW-02)", docs:"product/MANAGED-EXECUTION.md#워크플로-job-그래프-fan-outfan-in-신호-대기" },
    Feature { id:"operation.priority", area:"execution", source:"definition", adapters:PG_MYSQL, title:"Job priority and per-owner fair claim (JOB-12)", docs:"product/MANAGED-EXECUTION.md#우선순위와-공정-claim" },
    Feature { id:"operation.queue", area:"execution", source:"definition", adapters:PG_MYSQL, title:"Named job queues: `queue` on an operation job (JOB-12)", docs:"product/MANAGED-EXECUTION.md#queue와-worker-pool" },
    Feature { id:"operation.access.files", area:"execution", source:"access", adapters:PG_MYSQL, title:"Managed file read and write from a worker", docs:"product/MANAGED-EXECUTION.md" },
    Feature { id:"operation.access.events", area:"execution", source:"access", adapters:PG_MYSQL, title:"Managed event publish from a worker", docs:"product/MANAGED-EXECUTION.md" },
    Feature { id:"operation.access.http", area:"communication", source:"access", adapters:PG_MYSQL, title:"Named outbound HTTP integration with egress policy and effect journal", docs:"product/MANAGED-EXECUTION.md" },
    Feature { id:"operation.access.model", area:"communication", source:"access", adapters:PG, title:"Server-bound model endpoint", docs:"product/MANAGED-EXECUTION.md#model-호출-ctxmodelstream" },
    Feature { id:"operation.access.read", area:"data", source:"access", adapters:PG_MYSQL, title:"Worker reads rows through a declared public read under the caller's policy (ctx.data.read)", docs:"product/MANAGED-EXECUTION.md#업무-데이터-읽기와-전이" },
    Feature { id:"operation.access.create", area:"data", source:"access", adapters:PG_MYSQL, title:"Worker creates rows through a declared public create (ctx.data.create)", docs:"product/MANAGED-EXECUTION.md#업무-데이터-읽기와-전이" },
    Feature { id:"operation.access.apply", area:"data", source:"access", adapters:PG_MYSQL, title:"Worker runs a declared transition under the caller's policy (ctx.data.apply)", docs:"product/MANAGED-EXECUTION.md#업무-데이터-읽기와-전이" },
    Feature { id:"operation.access.mongo", area:"data", source:"access", adapters:MYSQL, title:"Declared MongoDB collection grant", docs:"product/INFRASTRUCTURE.md" },
    Feature { id:"operation.access.redis", area:"data", source:"access", adapters:MYSQL, title:"Declared Redis key grant", docs:"product/INFRASTRUCTURE.md" },
    Feature { id:"jobs.queue-pools", area:"operations", source:"operator", adapters:PG_MYSQL, title:"Per-queue worker pools with caps and Prometheus queue-depth and lease-contention metrics (JOB-12)", docs:"product/MANAGED-EXECUTION.md#queue와-worker-pool" },
    Feature { id:"jobs.signal", area:"execution", source:"operator", adapters:PG_MYSQL, title:"jobs.signal in the TypeScript and Python SDKs", docs:"product/SDK.md#durable-job-file-event-api" },
    Feature { id:"jobs.settle", area:"operations", source:"operator", adapters:PG_MYSQL, title:"Audited operator settlement and redrive of unknown external effects (JOB-07)", docs:"product/OPERATIONS.md#실패-job-조회와-재처리" },
    Feature { id:"http.outbound-rate-limit", area:"communication", source:"operator", adapters:PG_MYSQL, title:"Operator-declared outbound rate limits per named integration (HTTP-11)", docs:"product/MANAGED-EXECUTION.md#outbound-rate-limit" },
    Feature { id:"http.dns-refresh", area:"communication", source:"operator", adapters:PG_MYSQL, title:"Periodic DNS re-resolution of pinned integrations (HTTP-11)", docs:"product/MANAGED-EXECUTION.md" },
    Feature { id:"http.provider-modules", area:"communication", source:"operator", adapters:PG_MYSQL, title:"Provider-neutral notify and payment modules (HTTP-09, HTTP-10)", docs:"product/MANAGED-EXECUTION.md#알림과-결제-모듈" },
    Feature { id:"security.delegation", area:"security", source:"operator", adapters:PG, title:"Operator-created delegation grants with x-aip-on-behalf-of (SEC-07)", docs:"product/OPERATIONS.md#위임-접근sec-07" },
    Feature { id:"security.identity-verification", area:"security", source:"operator", adapters:PG, title:"Verification codes and account lifecycle (SEC-13)", docs:"product/OPERATIONS.md#본인-확인동의exporterasesec-13-sec-14" },
    Feature { id:"security.consent", area:"security", source:"operator", adapters:PG, title:"Consent ledger and operator consent gate (SEC-14)", docs:"product/OPERATIONS.md#본인-확인동의exporterasesec-13-sec-14" },
    Feature { id:"security.export-erase", area:"security", source:"operator", adapters:PG, title:"Personal data export and per-target erase (SEC-14)", docs:"product/OPERATIONS.md#본인-확인동의exporterasesec-13-sec-14" },
    Feature { id:"store.redis-tls", area:"operations", source:"operator", adapters:MYSQL, title:"Redis over TLS with verified chain and host name (RT-12)", docs:"product/INFRASTRUCTURE.md" },
    Feature { id:"data.query-cache", area:"data", source:"operator", adapters:PG_MYSQL, title:"No server-side query cache: pinned client opt-in only (DATA-22, decision)", docs:"product/SDK.md" },
];

/// The framework feature registry. Static: it describes what this engine can do, not what a given deployment enabled.
pub fn feature_registry() -> Value {
    Value::Array(
        FEATURES.iter().map(|f| json!({"id":f.id,"area":f.area,"source":f.source,"adapters":f.adapters,"title":f.title,"docs":f.docs})).collect(),
    )
}

/// Every id a definition can mark must be in the registry; the tests enforce it.
pub fn registry_ids() -> Vec<&'static str> {
    FEATURES.iter().map(|f| f.id).collect()
}

/// The caller-visible declarations of a definition. Deterministic (sorted maps), so two sources of the same facts agree byte for byte.
pub fn public_declarations(facts: &Value, wire: IdWire) -> Value {
    let used: Map<String, Value> = features_in_use(facts).into_iter().map(|(id, names)| (id, json!(names))).collect();
    json!({
        "version":VERSION,
        "scope":"declared-public",
        "authorization":"checked-on-call",
        "idWire":wire.label(),
        "resources":resource_entries(facts, wire),
        "operations":operation_entries(facts),
        "featuresInUse":used,
        "featureCatalog":FEATURE_VERSION
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_request_is_exact() {
        assert_eq!(projection_request(&json!({})), Ok(false));
        assert_eq!(projection_request(&json!({"projection":VERSION})), Ok(true));
        assert!(projection_request(&json!({"projection":"aip-public-declarations/2"})).is_err());
        assert!(projection_request(&json!({"projection":VERSION,"extra":1})).is_err());
        assert!(projection_request(&json!({"projection":1})).is_err());
        assert!(projection_request(&json!({"compatibility":"x"})).is_err());
        assert!(projection_request(&json!([])).is_err());
    }

    #[test]
    fn registry_ids_are_unique_and_sorted_groups_are_stable() {
        let mut ids = registry_ids();
        let before = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), before);
    }
}
