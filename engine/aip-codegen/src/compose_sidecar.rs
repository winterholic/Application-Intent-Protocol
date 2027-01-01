//! Local opt-in typed compose requests. Existing canonical and public binding
//! bytes stay frozen; only declared request source/constant alternatives are
//! projected here. The existing SDK sends the same atomic operation.
use crate::{
    aggregate_sidecar::{Language, import_valid, py_type, py_union},
    canonical::{self, Base, WireType},
    compose_constant_fields, compose_sources, create_fields, optional_create_fields,
};
use serde_json::Value;
use spike_v1_fixture::contract_metadata::{IdWire, compose_source_assignable};
use std::fmt::Write;

pub const VERSION: &str = "aip-compose-request-sidecar/1";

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
    let resources = facts["resources"].as_object().ok_or("UNSUPPORTED_COMPOSE_REQUEST_TYPE")?;
    for (resource, rf) in resources {
        let cp = &rf["exposeCompose"];
        if !cp.is_object() {
            continue;
        }
        let index = roots.len();
        let mut steps = Vec::new();
        let transitions = cp["transitions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|transition| cp["patchTransitions"].get(*transition).is_none())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if !transitions.is_empty() {
            let name = format!("ComposeTransition{index}");
            let on = if cp["selfRow"].is_null() { vec!["targets".into()] } else { vec!["targets".into(), "self".into()] };
            match lang {
                Language::Ts => writeln!(
                    body,
                    "type {name} = {{ readonly transition: {}; readonly on?: {} }};",
                    literals(&transitions, lang),
                    literals(&on, lang)
                )
                .unwrap(),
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
        for (patch_index, (transition, declared)) in cp["patchTransitions"].as_object().into_iter().flatten().enumerate() {
            let fields = declared
                .as_array()
                .ok_or("UNSUPPORTED_COMPOSE_REQUEST_TYPE")?
                .iter()
                .map(|name| {
                    let name = name.as_str().ok_or("UNSUPPORTED_COMPOSE_REQUEST_TYPE")?;
                    let ty = rf["fields"][name]["ty"].as_str().ok_or("UNSUPPORTED_COMPOSE_REQUEST_TYPE")?;
                    if !spike_v1_fixture::contract_metadata::compose_patch_scalar(ty) {
                        return Err("UNSUPPORTED_COMPOSE_REQUEST_TYPE");
                    }
                    Ok((name, supported_constant(facts, ty)?))
                })
                .collect::<Result<Vec<_>, &'static str>>()?;
            if fields.is_empty() {
                return Err("UNSUPPORTED_COMPOSE_REQUEST_TYPE");
            }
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
                                if field_index == required_index { format!("{field:?}: {t}") } else { format!("{field:?}: NotRequired[{t}]") }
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
        for (target_index, (target, decl)) in cp["creates"].as_object().into_iter().flatten().enumerate() {
            let target_facts = resources.get(target).ok_or("UNSUPPORTED_COMPOSE_REQUEST_TYPE")?;
            let allowed = create_fields(target_facts);
            let sources = compose_sources(decl);
            // This explicitly requested local helper may omit declared database defaults.
            // The frozen normal binding uses optional_create_fields unchanged; no default
            // value is inferred locally and explicit null still follows the declared type.
            let mut optional = optional_create_fields(target_facts, &allowed);
            for field in &allowed {
                if target_facts["fields"][field]["databaseDefault"] == true && !optional.contains(field) {
                    optional.push(field.clone());
                }
            }
            let constants = compose_constant_fields(target_facts, &allowed);
            let mut fields = Vec::new();
            for (field_index, field) in allowed.iter().enumerate() {
                let ty = target_facts["fields"][field]["ty"].as_str().ok_or("UNSUPPORTED_COMPOSE_REQUEST_TYPE")?;
                let mut alternatives = Vec::new();
                // Exact same normalized-facts assignment as the ordinary
                // runtime. Do not infer compatibility from a language type.
                let compatible =
                    sources.iter().filter(|(_, source)| compose_source_assignable(source, ty)).map(|(path, _)| path.clone()).collect::<Vec<_>>();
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
                if constants.contains(field) {
                    let scalar = supported_constant(facts, ty)?;
                    let name = format!("ComposeConst{index}_{target_index}_{field_index}");
                    match lang {
                        Language::Ts => alternatives.push(format!("{{ readonly const: {} }}", scalar.ts())),
                        Language::Python => {
                            writeln!(body, "{name} = TypedDict({name:?}, {{\"const\": {}}})", py_type(facts, &scalar)).unwrap();
                            alternatives.push(name);
                        }
                    }
                }
                let optional = optional.contains(field);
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
