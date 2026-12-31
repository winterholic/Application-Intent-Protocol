//! Opt-in local typed ordinary create helpers for existing server value support
//! that the frozen default binding cannot yet represent. No wire or policy change.
use crate::{
    aggregate_sidecar::{import_valid, py_type, py_union, Language},
    canonical::{self, Base},
    create_fields,
};
use serde_json::Value;
use spike_v1_fixture::contract_metadata::IdWire;
use std::fmt::Write;

pub const VERSION: &str = "aip-ordinary-write-sidecar/1";

pub fn generate(facts: &Value, wire: IdWire, binding_import: &str, sdk_import: &str, lang: Language) -> Result<String, &'static str> {
    if binding_import.trim().is_empty() || sdk_import.trim().is_empty() || (matches!(lang, Language::Python) && !import_valid(binding_import)) {
        return Err("BAD_WRITE_BINDING_IMPORT");
    }
    let fingerprint = crate::contract_fingerprint_with_all_extensions(facts, wire);
    let mut body = String::new();
    let mut cases = Vec::new();
    let mut results = Vec::new();
    // Restrict the helper to the ordinary exposed create contracts with a
    // known frozen representation gap. Unaffected creates keep normal SDK use.
    for (resource, rf) in facts["resources"].as_object().into_iter().flatten() {
        if rf["exposeCreate"].is_null() {
            continue;
        }
        let allowed = create_fields(rf);
        if !allowed.iter().any(|field| {
            let fd = &rf["fields"][field];
            let ty = fd["ty"].as_str().unwrap_or("");
            matches!(ty.trim_end_matches('?'), "Time" | "Url") || (fd["databaseDefault"] == true && !ty.ends_with('?'))
        }) {
            continue;
        }
        let mut fields = Vec::new();
        for field in allowed {
            let fd = &rf["fields"][&field];
            let ty = canonical::parse(facts, fd["ty"].as_str().ok_or("UNSUPPORTED_ORDINARY_WRITE_TYPE")?);
            // Use the shared canonical scalar type, not a second grammar.
            if matches!(ty.base, Base::Other(_) | Base::List { .. } | Base::Record { .. } | Base::Float | Base::Int64) || ty.python(facts).is_none() {
                return Err("UNSUPPORTED_ORDINARY_WRITE_TYPE");
            }
            let optional = ty.nullable || fd["databaseDefault"] == true;
            fields.push((field, ty, optional));
        }
        let index = cases.len();
        let values = format!("CreateValues{index}");
        let request = format!("CreateRequest{index}");
        match lang {
            Language::Ts => {
                writeln!(
                    body,
                    "type {values} = {{ {} }};",
                    fields
                        .iter()
                        .map(|(name, ty, optional)| format!("readonly {name:?}{}: {}", if *optional { "?" } else { "" }, ty.ts()))
                        .collect::<Vec<_>>()
                        .join("; ")
                )
                .unwrap();
                writeln!(body, "type {request} = {{ readonly create: {resource:?}; readonly values: {values} }};").unwrap();
            }
            Language::Python => {
                writeln!(
                    body,
                    "{values} = TypedDict({values:?}, {{{}}})",
                    fields
                        .iter()
                        .map(|(name, ty, optional)| {
                            let ty = py_type(facts, ty);
                            format!("{name:?}: {}", if *optional { format!("NotRequired[{ty}]") } else { ty })
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                )
                .unwrap();
                writeln!(body, "{request} = TypedDict({request:?}, {{\"create\": Literal[{resource:?}], \"values\": {values}}})").unwrap();
            }
        }
        cases.push(request);
        results.push(format!("_binding.{resource}CreateResult"));
    }
    match lang {
        Language::Ts => {
            let binding_import = serde_json::to_string(binding_import).expect("serialize module path");
            let sdk_import = serde_json::to_string(sdk_import).expect("serialize SDK path");
            let mut out = format!("// Generated local ordinary write sidecar; {VERSION}. Do not edit.\nimport {{ contractFingerprint as bindingFingerprint }} from {binding_import};\n");
            writeln!(out, "export const writeSidecarVersion = {VERSION:?};\nexport const contractFingerprint = {fingerprint:?};\nif (bindingFingerprint !== contractFingerprint) throw new Error(\"Write sidecar and binding fingerprint differ\");").unwrap();
            if !cases.is_empty() {
                let has_compose = facts["resources"].as_object().is_some_and(|resources| resources.values().any(|rf| !rf["exposeCompose"].is_null()));
                let mut types = vec!["ApplyContract", "CreateContract"];
                if has_compose {
                    types.push("ComposeContract");
                }
                if body.contains("Id<") {
                    types.push("Id");
                }
                writeln!(
                    out,
                    "import type {{ {} }} from {binding_import};\nimport type {{ BundleRequest, BundleResult }} from {sdk_import};",
                    types.join(", ")
                )
                .unwrap();
                out.push_str(&body);
                let compose = if has_compose { "ComposeContract" } else { "{}" };
                writeln!(out, "type NormalBundle = BundleRequest<ApplyContract, CreateContract, {compose}>;\ntype NormalResult = BundleResult<ApplyContract, CreateContract, {compose}>;\nexport type OrdinaryCreateRequest = {};\nexport function createOrdinary(client: {{ bundle(request: NormalBundle, options?: {{ key?: string; retries?: number }}): Promise<NormalResult> }}, request: OrdinaryCreateRequest, options?: {{ key?: string; retries?: number }}): Promise<NormalResult> {{\n  // Adapt only the frozen request type. Existing SDK transport and server validate the unchanged atomic create.\n  return client.bundle({{ atomic: [request] }} as unknown as NormalBundle, options);\n}}", cases.join(" | ")).unwrap();
            }
            Ok(out)
        }
        Language::Python => {
            let mut out = format!("# Generated local ordinary write sidecar; {VERSION}. Do not edit.\nfrom __future__ import annotations\nimport {binding_import} as _binding\n");
            if !cases.is_empty() {
                let mut imports = vec!["Any", "Mapping", "Optional", "TypedDict", "Literal", "cast"];
                if cases.len() > 1 {
                    imports.push("Union");
                }
                if body.contains("NotRequired[") {
                    imports.push("TYPE_CHECKING");
                    out.push_str("import sys\n");
                }
                writeln!(out, "from typing import {}\nfrom aip_sdk import Client, _generated_input_object", imports.join(", ")).unwrap();
                if body.contains("NotRequired[") {
                    out.push_str("if sys.version_info >= (3, 11):\n    from typing import NotRequired\nelif TYPE_CHECKING:\n    from typing_extensions import NotRequired\nelse:\n    class NotRequired:\n        def __class_getitem__(cls, item):\n            return item\n");
                }
            }
            writeln!(out, "WRITE_SIDECAR_VERSION = {VERSION:?}\nCONTRACT_FINGERPRINT = {fingerprint:?}\nif _binding.CONTRACT_FINGERPRINT != CONTRACT_FINGERPRINT:\n    raise ValueError(\"Write sidecar and binding fingerprint differ\")").unwrap();
            out.push_str(&body);
            if !cases.is_empty() {
                writeln!(out, "OrdinaryCreateRequest = {}\nOrdinaryCreateResult = {}\n\ndef create_ordinary(client: Client, request: OrdinaryCreateRequest, *, key: Optional[str] = None) -> OrdinaryCreateResult:\n    values = _generated_input_object(cast(Mapping[str, Any], request[\"values\"]))\n    return cast(OrdinaryCreateResult, client.create(request[\"create\"], values, key=key))", py_union(&cases), py_union(&results)).unwrap();
            }
            Ok(out)
        }
    }
}
