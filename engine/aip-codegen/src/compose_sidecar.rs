//! Local opt-in typed compose requests. Existing canonical and public binding
//! bytes stay frozen; only declared request source/constant alternatives are
//! projected here. The existing SDK sends the same atomic operation.
use crate::{
    aggregate_sidecar::{import_valid, py_type, py_union, Language},
    canonical::{self, Base, WireType},
    compose_constant_fields, compose_sources, create_fields, optional_create_fields,
};
use serde_json::{json, Map, Value};
use spike_v1_fixture::contract_metadata::{compose_source_assignable, IdWire};
use std::fmt::Write;

pub const VERSION: &str = "aip-compose-request-sidecar/1";
pub const REQUEST_CATALOG_VERSION: &str = "aip-compose-requests/1";

fn supported_constant(facts: &Value, ty: &str) -> Result<WireType, &'static str> {
    let wire = canonical::parse(facts, ty);
    // Existing structured-domain behavior is not expanded by this local
    // request projection. Unsupported forms refuse explicit generation.
    if matches!(wire.base, Base::Other(_) | Base::List { .. } | Base::Record { .. } | Base::Json | Base::Float | Base::Int64 | Base::Id { .. })
        || wire.python(facts).is_none()
    {
        return Err("UNSUPPORTED_COMPOSE_REQUEST_TYPE");
    }
    Ok(wire)
}

struct ComposeField {
    name: String,
    ty: WireType,
    range: Value,
    database_default: bool,
    optional: bool,
    item_sources: Vec<(String, WireType)>,
    constant: Option<WireType>,
}

struct ComposeCreate {
    target: String,
    fields: Vec<ComposeField>,
}

struct ComposeRequest {
    resource: String,
    max_rows: i64,
    transitions: Vec<String>,
    on: Vec<String>,
    patches: Vec<(String, Vec<(String, WireType, Value)>)>,
    bundle_created: bool,
    creates: Vec<ComposeCreate>,
}

// One exact projection drives both the local generator and the local catalog.
// In particular, a source declared for one create is not necessarily assignable
// to every field, and an omitted field is not the same as an explicit null.
fn requests(facts: &Value) -> Result<Vec<ComposeRequest>, &'static str> {
    let resources = facts["resources"].as_object().ok_or("UNSUPPORTED_COMPOSE_REQUEST_TYPE")?;
    let mut requests = Vec::new();
    for (resource, rf) in resources {
        let cp = &rf["exposeCompose"];
        if !cp.is_object() {
            continue;
        }
        let transitions = cp["transitions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|name| cp["patchTransitions"].get(*name).is_none())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let on = if cp["selfRow"].is_null() { vec!["targets".into()] } else { vec!["targets".into(), "self".into()] };
        let mut patches = Vec::new();
        for (transition, declared) in cp["patchTransitions"].as_object().into_iter().flatten() {
            let fields = declared
                .as_array()
                .ok_or("UNSUPPORTED_COMPOSE_REQUEST_TYPE")?
                .iter()
                .map(|name| {
                    let name = name.as_str().ok_or("UNSUPPORTED_COMPOSE_REQUEST_TYPE")?;
                    let fd = &rf["fields"][name];
                    let ty = fd["ty"].as_str().ok_or("UNSUPPORTED_COMPOSE_REQUEST_TYPE")?;
                    if !spike_v1_fixture::contract_metadata::compose_patch_scalar(ty) {
                        return Err("UNSUPPORTED_COMPOSE_REQUEST_TYPE");
                    }
                    Ok((name.to_owned(), supported_constant(facts, ty)?, fd["range"].clone()))
                })
                .collect::<Result<Vec<_>, &'static str>>()?;
            if fields.is_empty() {
                return Err("UNSUPPORTED_COMPOSE_REQUEST_TYPE");
            }
            patches.push((transition.clone(), fields));
        }
        let mut creates = Vec::new();
        for (target, decl) in cp["creates"].as_object().into_iter().flatten() {
            let target_facts = resources.get(target).ok_or("UNSUPPORTED_COMPOSE_REQUEST_TYPE")?;
            let allowed = create_fields(target_facts);
            let sources = compose_sources(decl);
            let mut optional = optional_create_fields(target_facts, &allowed);
            for field in &allowed {
                if target_facts["fields"][field]["databaseDefault"] == true && !optional.contains(field) {
                    optional.push(field.clone());
                }
            }
            let constants = compose_constant_fields(target_facts, &allowed);
            let mut fields = Vec::new();
            for field in allowed {
                let fd = &target_facts["fields"][&field];
                let ty = fd["ty"].as_str().ok_or("UNSUPPORTED_COMPOSE_REQUEST_TYPE")?;
                let item_sources = sources
                    .iter()
                    .filter(|(_, source)| compose_source_assignable(source, ty))
                    .map(|(path, source)| (path.clone(), canonical::parse(facts, source)))
                    .collect();
                let constant = if constants.contains(&field) { Some(supported_constant(facts, ty)?) } else { None };
                fields.push(ComposeField {
                    ty: canonical::parse(facts, ty),
                    range: fd["range"].clone(),
                    database_default: fd["databaseDefault"] == true,
                    optional: optional.contains(&field),
                    item_sources,
                    constant,
                    name: field,
                });
            }
            creates.push(ComposeCreate { target: target.clone(), fields });
        }
        if !transitions.is_empty() || !patches.is_empty() || !creates.is_empty() {
            requests.push(ComposeRequest {
                resource: resource.clone(),
                max_rows: cp["bulkMaxRows"].as_i64().unwrap_or(1),
                transitions,
                on,
                patches,
                bundle_created: !rf["exposeCreate"].is_null() && rf["fields"].get("id").is_some(),
                creates,
            });
        }
    }
    Ok(requests)
}

/// Local request authoring only; neither policy evaluation nor execution.
/// Required/optional follows the existing opt-in helper, including declared
/// database-default omission. No actual database default is read. Explicit null follows the wire
/// type and is distinct from the absence of the assignment.
pub fn request_descriptors(facts: &Value, wire: IdWire) -> Result<Value, &'static str> {
    let roots: Map<String, Value> = requests(facts)?
        .into_iter()
        .map(|request| {
            let mut transitions: Map<String, Value> = request.transitions.iter()
                .map(|name| (name.clone(), json!({"on":request.on,"defaultOn":"targets"})))
                .collect();
            for (name, fields) in &request.patches {
                let values: Map<String, Value> = fields.iter().map(|(field, ty, range)| {
                    (field.clone(), canonical::typed_with_range(ty, wire, Some(range)))
                }).collect();
                transitions.insert(name.clone(), json!({"on":["targets"],"defaultOn":"targets","patchValues":{"minFields":1,"fields":values}}));
            }
            let creates: Map<String, Value> = request.creates.iter()
                .map(|create| {
                    let fields: Map<String, Value> = create.fields.iter().map(|field| {
                        let sources: Map<String, Value> = field.item_sources.iter()
                            .map(|(path, ty)| (path.clone(), ty.json(wire)))
                            .collect();
                        let mut desc = canonical::typed_with_range(&field.ty, wire, Some(&field.range));
                        desc["required"] = json!(!field.optional);
                        desc["databaseDefault"] = json!(field.database_default);
                        desc["itemSources"] = Value::Object(sources);
                        desc["constantAllowed"] = json!(field.constant.is_some());
                        (field.name.clone(), desc)
                    }).collect();
                    (create.target.clone(), json!({"fields":fields}))
                }).collect();
            let id = canonical::parse(facts, &format!("Id<{}>", request.resource)).json(wire);
            (request.resource, json!({"targetId":id,"maxRows":request.max_rows,"targetForms":{"standalone":["ids"],"atomicCreated":request.bundle_created},"transitions":transitions,"creates":creates}))
        }).collect();
    Ok(Value::Object(roots))
}

fn literals(names: &[String], lang: Language) -> String {
    if names.is_empty() {
        return if matches!(lang, Language::Ts) { "never" } else { "NoReturn" }.into();
    }
    let items = names.iter().map(|name| format!("{name:?}")).collect::<Vec<_>>();
    match lang {
        Language::Ts => items.join(" | "),
        Language::Python => format!("Literal[{}]", items.join(", ")),
    }
}

pub fn generate(facts: &Value, wire: IdWire, binding_import: &str, sdk_import: &str, lang: Language) -> Result<String, &'static str> {
    if binding_import.trim().is_empty() || sdk_import.trim().is_empty() || (matches!(lang, Language::Python) && !import_valid(binding_import)) {
        return Err("BAD_COMPOSE_BINDING_IMPORT");
    }
    let fingerprint = crate::contract_fingerprint_with_all_extensions(facts, wire);
    let mut body = String::new();
    let mut roots = Vec::new();
    for request in requests(facts)? {
        let resource = &request.resource;
        let index = roots.len();
        let mut steps = Vec::new();
        let transitions = &request.transitions;
        if !transitions.is_empty() {
            let name = format!("ComposeTransition{index}");
            let on = &request.on;
            match lang {
                Language::Ts => {
                    writeln!(body, "type {name} = {{ readonly transition: {}; readonly on?: {} }};", literals(transitions, lang), literals(on, lang))
                        .unwrap()
                }
                Language::Python => writeln!(
                    body,
                    "{name} = TypedDict({name:?}, {{\"transition\": {}, \"on\": NotRequired[{}]}})",
                    literals(&transitions, lang),
                    literals(&on, lang)
                )
                .unwrap(),
            }
            steps.push(name);
        }
        // Newly declared patch steps accept the same nonempty partial scalar
        // values as ordinary apply. Older compose helpers emit identical bytes.
        for (patch_index, (transition, declared)) in request.patches.iter().enumerate() {
            let fields = declared.iter().map(|(name, ty, _)| (name, ty)).collect::<Vec<_>>();
            let step = format!("ComposePatch{index}_{patch_index}");
            let values = format!("ComposePatchValues{index}_{patch_index}");
            match lang {
                Language::Ts => {
                    let optional = fields.iter().map(|(field, ty)| format!("readonly {field:?}?: {}", ty.ts())).collect::<Vec<_>>().join("; ");
                    let required = fields.iter().map(|(field, ty)| format!("{{ readonly {field:?}: {} }}", ty.ts())).collect::<Vec<_>>().join(" | ");
                    writeln!(body, "type {values} = {{ {optional} }} & ({required});\ntype {step} = {{ readonly transition: {transition:?}; readonly on?: \"targets\"; readonly values: {values} }};").unwrap();
                }
                Language::Python => {
                    let mut alternatives = Vec::new();
                    for (required_index, _) in fields.iter().enumerate() {
                        let variant = format!("{values}_{required_index}");
                        let members = fields
                            .iter()
                            .enumerate()
                            .map(|(field_index, (field, ty))| {
                                let t = py_type(facts, ty);
                                if field_index == required_index {
                                    format!("{field:?}: {t}")
                                } else {
                                    format!("{field:?}: NotRequired[{t}]")
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        writeln!(body, "{variant} = TypedDict({variant:?}, {{{members}}})").unwrap();
                        alternatives.push(variant);
                    }
                    writeln!(body, "{values} = {}\n{step} = TypedDict({step:?}, {{\"transition\": Literal[{transition:?}], \"on\": NotRequired[Literal[\"targets\"]], \"values\": {values}}})", py_union(&alternatives)).unwrap();
                }
            }
            steps.push(step);
        }
        for (target_index, create) in request.creates.iter().enumerate() {
            let target = &create.target;
            let mut fields = Vec::new();
            for (field_index, field) in create.fields.iter().enumerate() {
                let mut alternatives = Vec::new();
                let compatible = field.item_sources.iter().map(|(path, _)| path.clone()).collect::<Vec<_>>();
                if !compatible.is_empty() {
                    let name = format!("ComposeItem{index}_{target_index}_{field_index}");
                    match lang {
                        Language::Ts => alternatives.push(format!("{{ readonly item: {} }}", literals(&compatible, lang))),
                        Language::Python => {
                            writeln!(body, "{name} = TypedDict({name:?}, {{\"item\": {}}})", literals(&compatible, lang)).unwrap();
                            alternatives.push(name);
                        }
                    }
                }
                if let Some(scalar) = &field.constant {
                    let name = format!("ComposeConst{index}_{target_index}_{field_index}");
                    match lang {
                        Language::Ts => alternatives.push(format!("{{ readonly const: {} }}", scalar.ts())),
                        Language::Python => {
                            writeln!(body, "{name} = TypedDict({name:?}, {{\"const\": {}}})", py_type(facts, scalar)).unwrap();
                            alternatives.push(name);
                        }
                    }
                }
                let optional = field.optional;
                let field = &field.name;
                match lang {
                    Language::Ts => fields.push(format!(
                        "readonly {field:?}{}: {}",
                        if optional { "?" } else { "" },
                        if alternatives.is_empty() { "never".into() } else { alternatives.join(" | ") }
                    )),
                    Language::Python => {
                        let value = py_union(&alternatives);
                        fields.push(format!("{field:?}: {}", if optional { format!("NotRequired[{value}]") } else { value }));
                    }
                }
            }
            let values = format!("ComposeValues{index}_{target_index}");
            let step = format!("ComposeCreate{index}_{target_index}");
            match lang {
                Language::Ts => {
                    writeln!(
                        body,
                        "type {values} = {{ {} }};\ntype {step} = {{ readonly create: {target:?}; readonly values: {values} }};",
                        fields.join("; ")
                    )
                    .unwrap();
                }
                Language::Python => {
                    writeln!(body, "{values} = TypedDict({values:?}, {{{}}})\n{step} = TypedDict({step:?}, {{\"create\": Literal[{target:?}], \"values\": {values}}})", fields.join(", ")).unwrap();
                }
            }
            steps.push(step);
        }
        if steps.is_empty() {
            // No declared usable step means no nonempty request to type.
            continue;
        }
        let request = format!("ComposeLocalRequest{index}");
        let step = format!("ComposeLocalStep{index}");
        match lang {
            Language::Ts => {
                writeln!(body, "type {step} = {};\ntype {request} = {{ readonly compose: {resource:?}; readonly targets: {{ readonly ids: readonly Id<{resource:?}>[] }}; readonly steps: readonly [{step}, ...{step}[]] }};", steps.join(" | ")).unwrap();
            }
            Language::Python => {
                let targets = format!("ComposeTargets{index}");
                let id = py_type(facts, &canonical::parse(facts, &format!("Id<{resource}>")));
                writeln!(body, "{step} = {}\n{targets} = TypedDict({targets:?}, {{\"ids\": list[{id}]}})\n{request} = TypedDict({request:?}, {{\"compose\": Literal[{resource:?}], \"targets\": {targets}, \"steps\": list[{step}]}})", py_union(&steps)).unwrap();
            }
        }
        roots.push(request);
    }
    match lang {
        Language::Ts => {
            let binding = serde_json::to_string(binding_import).expect("module path");
            let sdk = serde_json::to_string(sdk_import).expect("SDK path");
            let mut out = format!(
                "// Generated local compose request sidecar; {VERSION}. Do not edit.\nimport {{ contractFingerprint as bindingFingerprint }} from {binding};\nexport const composeSidecarVersion = {VERSION:?};\nexport const contractFingerprint = {fingerprint:?};\nif (bindingFingerprint !== contractFingerprint) throw new Error(\"Compose sidecar and binding fingerprint differ\");\n"
            );
            if !roots.is_empty() {
                writeln!(out, "import type {{ ComposeContract, Id }} from {binding};\nimport type {{ ComposeRequest, ComposeResult }} from {sdk};")
                    .unwrap();
                out.push_str(&body);
                writeln!(out, "type NormalComposeRequest = ComposeRequest<ComposeContract>;\ntype NormalComposeResult = ComposeResult<ComposeContract>;\nexport type DeclaredComposeRequest = {};\nexport function composeDeclared(client: {{ compose(request: NormalComposeRequest, options?: {{ key?: string; retries?: number }}): Promise<NormalComposeResult> }}, request: DeclaredComposeRequest, options?: {{ key?: string; retries?: number }}): Promise<NormalComposeResult> {{\n  return client.compose(request as unknown as NormalComposeRequest, options);\n}}", roots.join(" | ")).unwrap();
            }
            Ok(out)
        }
        Language::Python => {
            let mut out = format!(
                "# Generated local compose request sidecar; {VERSION}. Do not edit.\nfrom __future__ import annotations\nimport {binding_import} as _binding\n"
            );
            if !roots.is_empty() {
                let mut imports = vec!["Any", "Literal", "Optional", "TypedDict", "cast"];
                if body.contains("Union[") || roots.len() > 1 {
                    imports.push("Union");
                }
                if body.contains("NoReturn") {
                    imports.push("NoReturn");
                }
                if body.contains("NotRequired[") {
                    imports.push("TYPE_CHECKING");
                    out.push_str("import sys\n");
                }
                writeln!(out, "from typing import {}\nfrom aip_sdk import AipError, Client", imports.join(", ")).unwrap();
                if body.contains("NotRequired[") {
                    out.push_str("if sys.version_info >= (3, 11):\n    from typing import NotRequired\nelif TYPE_CHECKING:\n    from typing_extensions import NotRequired\nelse:\n    class NotRequired:\n        def __class_getitem__(cls, item):\n            return item\n");
                }
            }
            writeln!(out, "COMPOSE_SIDECAR_VERSION = {VERSION:?}\nCONTRACT_FINGERPRINT = {fingerprint:?}\nif _binding.CONTRACT_FINGERPRINT != CONTRACT_FINGERPRINT:\n    raise ValueError(\"Compose sidecar and binding fingerprint differ\")").unwrap();
            out.push_str(&body);
            if !roots.is_empty() {
                writeln!(out, "DeclaredComposeRequest = {}\n\ndef compose_declared(client: Client, request: DeclaredComposeRequest, *, key: Optional[str] = None, retries: int = 2) -> dict[str, Any]:\n    # Refuse unknown root/target keys before extracting the exact compose request.\n    if type(request) is not dict or any(type(name) is not str for name in request) or request.keys() != {{\"compose\", \"targets\", \"steps\"}}:\n        raise AipError(\"WIRE.BAD_REQUEST\", \"Invalid compose request\")\n    targets = request[\"targets\"]\n    if type(targets) is not dict or any(type(name) is not str for name in targets) or targets.keys() != {{\"ids\"}}:\n        raise AipError(\"WIRE.BAD_REQUEST\", \"Invalid compose targets\")\n    # Existing dynamic receipt semantics; the sidecar types only the request.\n    return client.compose(request[\"compose\"], cast(list[Any], targets[\"ids\"]), cast(list[Any], request[\"steps\"]), key=key, retries=retries)", py_union(&roots)).unwrap();
            }
            Ok(out)
        }
    }
}
