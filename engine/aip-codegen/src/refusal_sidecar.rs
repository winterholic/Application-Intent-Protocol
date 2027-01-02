//! BIZ-03: opt-in typed declared refusals. The canonical and public bindings stay frozen; this sidecar lists, for every exposed
//! transition and every operation that declares `require ... else NAME`, the error names a caller can receive as `WIRE.RULE_REFUSED`
//! (the declared `appCode` and text), and gives a checked reader that narrows a failure result to exactly those names.
//! A definition without `error` or `require` produces a sidecar with empty tables, never a change to the normal binding.
use crate::aggregate_sidecar::{import_valid, Language};
use serde_json::{json, Value};
use spike_v1_fixture::contract_metadata::IdWire;
use std::{collections::BTreeMap, fmt::Write};

pub const VERSION: &str = "aip-rule-refusal-sidecar/1";

/// `(text of every declared error, error names per `Resource.transition`, error names per operation)`. An error name appears once per
/// action, in the order of its first `require`.
type Tables = (BTreeMap<String, String>, BTreeMap<String, Vec<String>>, BTreeMap<String, Vec<String>>);

fn names(requires: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for require in requires.as_array().into_iter().flatten() {
        if let Some(name) = require["error"].as_str() {
            if !out.iter().any(|seen| seen == name) {
                out.push(name.to_owned());
            }
        }
    }
    out
}

fn tables(facts: &Value) -> Tables {
    let errors = facts["errors"].as_object().into_iter().flatten().filter_map(|(name, text)| Some((name.clone(), text.as_str()?.to_owned()))).collect();
    let mut applies = BTreeMap::new();
    for (resource, rf) in facts["resources"].as_object().into_iter().flatten() {
        // Only what a caller can reach: an `internal` transition is not part of the public apply surface.
        for (action, ex) in rf["exposeApply"].as_object().into_iter().flatten().filter(|(_, ex)| ex["internal"] != true) {
            let found = names(&rf["transitions"][action.as_str()]["requires"]);
            if !found.is_empty() {
                applies.insert(format!("{resource}.{action}"), found);
            }
            let _ = ex;
        }
    }
    let mut operations = BTreeMap::new();
    for (name, operation) in facts["operations"].as_object().into_iter().flatten() {
        let found = names(&operation["requires"]);
        if !found.is_empty() {
            operations.insert(name.clone(), found);
        }
    }
    (errors, applies, operations)
}

/// The declared refusals of one action as part of the canonical contract: `{NAME: text}` for every error its `require` items can
/// answer with, or `None` when it declares none, so a definition without `require` keeps its exact contract and fingerprint.
pub(crate) fn contract_errors(facts: &Value, requires: &Value) -> Option<Value> {
    let found: serde_json::Map<String, Value> =
        names(requires).into_iter().map(|name| (facts["errors"][name.as_str()].clone(), name)).map(|(text, name)| (name, text)).collect();
    (!found.is_empty()).then_some(Value::Object(found))
}

/// The same tables as data, for a local catalog or a test.
pub fn descriptors(facts: &Value, wire: IdWire) -> Value {
    let (errors, applies, operations) = tables(facts);
    json!({
        "sidecarVersion": VERSION,
        "idWire": wire.label(),
        "errors": errors,
        "apply": applies,
        "operations": operations,
    })
}

fn ts_union(names: &[String]) -> String {
    names.iter().map(|name| format!("{name:?}")).collect::<Vec<_>>().join(" | ")
}

pub fn generate(facts: &Value, wire: IdWire, binding_import: &str, sdk_import: &str, lang: Language) -> Result<String, &'static str> {
    if binding_import.trim().is_empty() || sdk_import.trim().is_empty() || (matches!(lang, Language::Python) && !import_valid(binding_import)) {
        return Err("BAD_REFUSAL_BINDING_IMPORT");
    }
    let (errors, applies, operations) = tables(facts);
    let fingerprint = crate::contract_fingerprint_with_all_extensions(facts, wire);
    let mut out = String::new();
    match lang {
        Language::Ts => {
            let binding = serde_json::to_string(binding_import).expect("module path");
            let sdk = serde_json::to_string(sdk_import).expect("SDK path");
            writeln!(
                out,
                "// Generated local rule-refusal sidecar; {VERSION}. Do not edit.\nimport {{ contractFingerprint as bindingFingerprint }} from {binding};\nimport {{ ruleRefusal }} from {sdk};\nexport const ruleRefusalSidecarVersion = {VERSION:?};\nexport const contractFingerprint = {fingerprint:?};\nif (bindingFingerprint !== contractFingerprint) throw new Error(\"Rule-refusal sidecar and binding fingerprint differ\");"
            )
            .unwrap();
            let map = |m: &BTreeMap<String, String>| m.iter().map(|(k, v)| format!("{k:?}: {v:?}")).collect::<Vec<_>>().join(", ");
            let list = |m: &BTreeMap<String, Vec<String>>| {
                m.iter().map(|(k, v)| format!("{k:?}: [{}]", v.iter().map(|n| format!("{n:?}")).collect::<Vec<_>>().join(", "))).collect::<Vec<_>>().join(", ")
            };
            writeln!(out, "/** The declared text of every `error` of the definition. */\nexport const ruleErrors = {{ {} }} as const;", map(&errors)).unwrap();
            writeln!(out, "export type RuleErrorName = keyof typeof ruleErrors;").unwrap();
            writeln!(out, "/** The error names each exposed transition can refuse with, in the order of its `require` items. */\nexport const applyRefusals = {{ {} }} as const;", list(&applies)).unwrap();
            writeln!(out, "export const operationRefusals = {{ {} }} as const;", list(&operations)).unwrap();
            let all = errors.keys().cloned().collect::<Vec<_>>();
            let any = if all.is_empty() { "never".to_owned() } else { ts_union(&all) };
            writeln!(
                out,
                "export type ApplyRefusalName<K extends keyof typeof applyRefusals> = (typeof applyRefusals)[K][number];\nexport type OperationRefusalName<K extends keyof typeof operationRefusals> = (typeof operationRefusals)[K][number];\nexport type TypedRuleRefusal<C extends string = {any}> = {{ readonly code: \"WIRE.RULE_REFUSED\"; readonly appCode: C; readonly message: string; readonly requestId?: string }};"
            )
            .unwrap();
            writeln!(
                out,
                "const declared = (names: readonly string[], result: unknown) => {{\n  const refusal = ruleRefusal(result);\n  return refusal !== undefined && names.includes(refusal.appCode) && ruleErrors[refusal.appCode as RuleErrorName] === refusal.message ? refusal : undefined;\n}};\n/** The refusal of a failed `apply`/`bundle` result as one of the names the transition declares, or `undefined` for any other result. */\nexport function applyRefusal<K extends keyof typeof applyRefusals>(action: K, result: unknown): TypedRuleRefusal<ApplyRefusalName<K>> | undefined {{\n  return declared(applyRefusals[action], result) as TypedRuleRefusal<ApplyRefusalName<K>> | undefined;\n}}\n/** The refusal a thrown operation error carries, as one of the names the operation declares, or `undefined`. */\nexport function operationRefusal<K extends keyof typeof operationRefusals>(operation: K, error: unknown): TypedRuleRefusal<OperationRefusalName<K>> | undefined {{\n  const failure = error as {{ code?: unknown; appCode?: unknown; message?: unknown }} | null;\n  if (failure === null || typeof failure !== \"object\") return undefined;\n  return declared(operationRefusals[operation], {{ ok: false, code: failure.code, appCode: failure.appCode, msg: failure.message }}) as TypedRuleRefusal<OperationRefusalName<K>> | undefined;\n}}"
            )
            .unwrap();
        }
        Language::Python => {
            writeln!(
                out,
                "# Generated local rule-refusal sidecar; {VERSION}. Do not edit.\nfrom __future__ import annotations\nimport {binding_import} as _binding\nfrom typing import Any, Literal, Mapping, Optional\nfrom aip_sdk import RuleRefused, rule_refusal\nRULE_REFUSAL_SIDECAR_VERSION = {VERSION:?}\nCONTRACT_FINGERPRINT = {fingerprint:?}\nif _binding.CONTRACT_FINGERPRINT != CONTRACT_FINGERPRINT:\n    raise ValueError(\"Rule-refusal sidecar and binding fingerprint differ\")"
            )
            .unwrap();
            let literal = |names: &[String]| {
                if names.is_empty() { "Literal[()]".to_owned() } else { format!("Literal[{}]", names.iter().map(|n| format!("{n:?}")).collect::<Vec<_>>().join(", ")) }
            };
            let all = errors.keys().cloned().collect::<Vec<_>>();
            writeln!(out, "RuleErrorName = {}", literal(&all)).unwrap();
            writeln!(out, "RULE_ERRORS: Mapping[str, str] = {{{}}}", errors.iter().map(|(k, v)| format!("{k:?}: {v:?}")).collect::<Vec<_>>().join(", ")).unwrap();
            let table = |m: &BTreeMap<String, Vec<String>>| {
                m.iter().map(|(k, v)| format!("{k:?}: ({})", v.iter().map(|n| format!("{n:?},")).collect::<Vec<_>>().join(" "))).collect::<Vec<_>>().join(", ")
            };
            writeln!(out, "APPLY_REFUSALS: Mapping[str, tuple[str, ...]] = {{{}}}", table(&applies)).unwrap();
            writeln!(out, "OPERATION_REFUSALS: Mapping[str, tuple[str, ...]] = {{{}}}", table(&operations)).unwrap();
            writeln!(
                out,
                "\ndef _declared(names: tuple[str, ...], refusal: Optional[RuleRefused]) -> Optional[RuleRefused]:\n    if refusal is None or refusal.app_code not in names or RULE_ERRORS.get(refusal.app_code) != str(refusal):\n        return None\n    return refusal\n\n\ndef apply_refusal(action: str, result: Any) -> Optional[RuleRefused]:\n    \"\"\"The refusal of a failed apply/bundle result when its app_code is one the transition declares, else None.\"\"\"\n    return _declared(APPLY_REFUSALS.get(action, ()), rule_refusal(result))\n\n\ndef operation_refusal(operation: str, error: BaseException) -> Optional[RuleRefused]:\n    \"\"\"The RuleRefused an operation call raised when its app_code is one the operation declares, else None.\"\"\"\n    return _declared(OPERATION_REFUSALS.get(operation, ()), error if isinstance(error, RuleRefused) else None)"
            )
            .unwrap();
        }
    }
    Ok(out)
}
