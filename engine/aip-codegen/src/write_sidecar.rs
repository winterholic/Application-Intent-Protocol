//! Opt-in local typed ordinary create helpers for existing server value support
//! that the frozen default binding cannot yet represent. No wire or policy change.
use crate::{
    aggregate_sidecar::{import_valid, py_type, py_union, Language},
    canonical::{self, Base, WireType},
    create_fields,
};
use serde_json::{json, Map, Value};
use spike_v1_fixture::contract_metadata::IdWire;
use std::fmt::Write;

pub const VERSION: &str = "aip-ordinary-write-sidecar/1";

/// Independent version of the explicitly selected local request catalog.
pub const REQUEST_CATALOG_VERSION: &str = "aip-ordinary-write-requests/1";

struct CreateField {
    name: String,
    ty: WireType,
    database_default: bool,
    /// A server-owned `default` (DEFAULT-01): the server fills the field when the request omits it.
    server_default: bool,
    range: Value,
}
impl CreateField {
    fn optional(&self) -> bool {
        self.ty.nullable || self.database_default || self.server_default
    }
}
struct CreateRequest {
    resource: String,
    fields: Vec<CreateField>,
    has_id: bool,
}

// One pure extraction drives both the opt-in binding helper and local
// authoring discovery. Keep existing eligible resources, declaration order,
// omission behavior and unsupported-type refusal; do not widen the helper.
fn requests(facts: &Value) -> Result<Vec<CreateRequest>, &'static str> {
    let mut requests = Vec::new();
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
            matches!(ty.trim_end_matches('?'), "Time" | "Url")
                || ((fd["databaseDefault"] == true || fd.get("default").is_some()) && !ty.ends_with('?'))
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
            fields.push(CreateField {
                name: field,
                ty,
                database_default: fd["databaseDefault"] == true,
                server_default: fd.get("default").is_some(),
                range: fd["range"].clone(),
            });
        }
        requests.push(CreateRequest { resource: resource.to_owned(), fields, has_id: rf["fields"].get("id").is_some() });
    }
    Ok(requests)
}

/// Local-only typed ordinary write request discovery. Exposes only the exact
/// affected create members supported by the existing opt-in sidecar, not the
/// frozen binding, private policy fields or runtime availability. The declared
/// DB default is metadata only: no default value or adapter proof is inferred.
pub fn request_descriptors(facts: &Value, wire: IdWire) -> Result<Value, &'static str> {
    let creates: Map<String, Value> = requests(facts)?
        .into_iter()
        .map(|request| {
            let fields: Map<String, Value> = request
                .fields
                .iter()
                .map(|field| {
                    let mut value = canonical::typed_with_range(&field.ty, wire, Some(&field.range));
                    value["required"] = json!(!field.optional());
                    value["databaseDefault"] = json!(field.database_default);
                    (field.name.clone(), value)
                })
                .collect();
            let id_output = if request.has_id { canonical::parse(facts, &format!("Id<{}>", request.resource)).json(wire) } else { Value::Null };
            (request.resource, json!({"fields":fields,"idOutput":id_output}))
        })
        .collect();
    Ok(Value::Object(creates))
}

pub fn generate(facts: &Value, wire: IdWire, binding_import: &str, sdk_import: &str, lang: Language) -> Result<String, &'static str> {
    if binding_import.trim().is_empty() || sdk_import.trim().is_empty() || (matches!(lang, Language::Python) && !import_valid(binding_import)) {
        return Err("BAD_WRITE_BINDING_IMPORT");
    }
    let fingerprint = crate::contract_fingerprint_with_all_extensions(facts, wire);
    let mut body = String::new();
    let mut cases = Vec::new();
    let mut results = Vec::new();
    let mut identities = Vec::new();
    let mut has_idless = false;
    for request in requests(facts)? {
        let resource = &request.resource;
        let fields = &request.fields;
        let index = cases.len();
        let values = format!("CreateValues{index}");
        let request_type = format!("CreateRequest{index}");
        match lang {
            Language::Ts => {
                writeln!(
                    body,
                    "type {values} = {{ {} }};",
                    fields
                        .iter()
                        .map(|field| format!("readonly {:?}{}: {}", field.name, if field.optional() { "?" } else { "" }, field.ty.ts()))
                        .collect::<Vec<_>>()
                        .join("; ")
                )
                .unwrap();
                writeln!(body, "type {request_type} = {{ readonly create: {resource:?}; readonly values: {values} }};").unwrap();
            }
            Language::Python => {
                writeln!(
                    body,
                    "{values} = TypedDict({values:?}, {{{}}})",
                    fields
                        .iter()
                        .map(|field| {
                            let ty = py_type(facts, &field.ty);
                            format!("{:?}: {}", field.name, if field.optional() { format!("NotRequired[{ty}]") } else { ty })
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                )
                .unwrap();
                writeln!(body, "{request_type} = TypedDict({request_type:?}, {{\"create\": Literal[{resource:?}], \"values\": {values}}})").unwrap();
            }
        }
        cases.push(request_type);
        if matches!(lang, Language::Python) {
            let identity = if !request.has_id {
                "None"
            } else if matches!(canonical::parse(facts, &format!("Id<{resource}>")).base, Base::Id { uuid: true, .. }) {
                "Uuid"
            } else {
                "Id"
            };
            identities.push(format!("{resource:?}: {identity:?}"));
            if !request.has_id {
                has_idless = true;
                let row = format!("CreateReceiptRow{index}");
                let ok = format!("CreateReceiptOk{index}");
                writeln!(body, "{row} = TypedDict({row:?}, {{\"resource\": Literal[{resource:?}], \"id\": None}})\n{ok} = TypedDict({ok:?}, {{\"ok\": Literal[True], \"applied\": list[dict[str, Any]], \"created\": list[{row}], \"tags\": list[str], \"replayed\": NotRequired[bool], \"recovered\": NotRequired[bool]}})").unwrap();
                results.push(format!("Union[{ok}, WriteFailure]"));
                continue;
            }
        }
        results.push(format!("_binding.{resource}CreateResult"));
    }
    match lang {
        Language::Ts => {
            let binding_import = serde_json::to_string(binding_import).expect("serialize module path");
            let sdk_import = serde_json::to_string(sdk_import).expect("serialize SDK path");
            let mut out = format!(
                "// Generated local ordinary write sidecar; {VERSION}. Do not edit.\nimport {{ contractFingerprint as bindingFingerprint }} from {binding_import};\n"
            );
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
            let mut out = format!(
                "# Generated local ordinary write sidecar; {VERSION}. Do not edit.\nfrom __future__ import annotations\nimport {binding_import} as _binding\n"
            );
            if !cases.is_empty() {
                let mut imports = vec!["Any", "Mapping", "Optional", "TypedDict", "Literal", "cast"];
                if cases.len() > 1 || has_idless {
                    imports.push("Union");
                }
                if body.contains("NotRequired[") {
                    imports.push("TYPE_CHECKING");
                    out.push_str("import sys\n");
                }
                writeln!(
                    out,
                    "from typing import {}\nfrom aip_sdk import AipError, Client, _generated_create{}",
                    imports.join(", "),
                    if has_idless { ", WriteFailure" } else { "" }
                )
                .unwrap();
                if body.contains("NotRequired[") {
                    out.push_str("if sys.version_info >= (3, 11):\n    from typing import NotRequired\nelif TYPE_CHECKING:\n    from typing_extensions import NotRequired\nelse:\n    class NotRequired:\n        def __class_getitem__(cls, item):\n            return item\n");
                }
            }
            writeln!(out, "WRITE_SIDECAR_VERSION = {VERSION:?}\nCONTRACT_FINGERPRINT = {fingerprint:?}\nif _binding.CONTRACT_FINGERPRINT != CONTRACT_FINGERPRINT:\n    raise ValueError(\"Write sidecar and binding fingerprint differ\")").unwrap();
            out.push_str(&body);
            if !cases.is_empty() {
                writeln!(out, "OrdinaryCreateRequest = {}\nOrdinaryCreateResult = {}\n_CREATE_IDENTITIES: dict[str, Literal[\"Id\", \"Uuid\", \"None\"]] = {{{}}}\n\ndef create_ordinary(client: Client, request: OrdinaryCreateRequest, *, key: Optional[str] = None) -> OrdinaryCreateResult:\n    resource = request[\"create\"]\n    identity = _CREATE_IDENTITIES.get(resource)\n    if identity is None:\n        raise AipError(\"WIRE.BAD_REQUEST\", \"Unsupported ordinary create helper resource\")\n    return cast(OrdinaryCreateResult, _generated_create(client, resource, cast(Mapping[str, Any], request[\"values\"]), key, identity, _binding.ID_WIRE))", py_union(&cases), py_union(&results), identities.join(", ")).unwrap();
            }
            // Reuse the frozen normal upsert request/result types. Only an
            // explicit Python write sidecar opts into a declared receipt; the
            // create-only catalog and existing create helper are unchanged.
            let mut upserts = String::new();
            for (resource, rf) in facts["resources"].as_object().into_iter().flatten() {
                if rf["exposeCreate"]["fields"].as_array().is_none() || rf["exposeUpsert"]["onConflict"].as_str().is_none() {
                    continue;
                }
                let identity = match canonical::parse(facts, &format!("Id<{resource}>")).base {
                    Base::Id { uuid: true, .. } => "Uuid",
                    Base::Id { uuid: false, .. } => "Id",
                    _ => return Err("UNSUPPORTED_ORDINARY_UPSERT_ID"),
                };
                // The compiler already requires an identity-bearing resource.
                if rf["fields"].get("id").is_none() {
                    return Err("UNSUPPORTED_ORDINARY_UPSERT_ID");
                }
                let helper = super::python::snake(resource);
                writeln!(upserts, "\ndef upsert_{helper}(client: Client, values: _binding.{resource}CreateValues, update: Optional[_binding.{resource}UpsertUpdate] = None, *, key: Optional[str] = None) -> _binding.{resource}UpsertResult:\n    return cast(_binding.{resource}UpsertResult, _generated_upsert(client, {resource:?}, values, update, key, {identity:?}, _binding.ID_WIRE))").unwrap();
            }
            if !upserts.is_empty() {
                if cases.is_empty() {
                    out.push_str("from typing import Optional, cast\nfrom aip_sdk import Client\n");
                }
                out.push_str("from aip_sdk import _generated_upsert\n");
                out.push_str(&upserts);
            }
            Ok(out)
        }
    }
}
