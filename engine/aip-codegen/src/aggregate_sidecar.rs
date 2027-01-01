//! Opt-in local aggregate authoring helpers. Existing generated bindings and
//! fingerprint calculation do not consume this module.
use crate::{
    aggregate_requests::direct_filter_entries,
    canonical::{self, Base, WireType},
};
use serde_json::Value;
use spike_v1_fixture::contract_metadata::IdWire;
use std::fmt::Write;

pub const VERSION: &str = "aip-aggregate-sidecar/1";

#[derive(Clone, Copy)]
pub enum Language {
    Ts,
    Python,
}

fn scalar(facts: &Value, ty: &str) -> Result<WireType, &'static str> {
    let t = canonical::parse(facts, ty);
    // Sidecar is intentionally limited to the supported scalar standalone
    // aggregate request grammar; never turn an unknown type into Any.
    if matches!(t.base, Base::Other(_) | Base::List { .. } | Base::Record { .. } | Base::Json) || t.python(facts).is_none() {
        return Err("UNSUPPORTED_AGGREGATE_REQUEST_TYPE");
    }
    Ok(t)
}

pub(crate) fn py_type(facts: &Value, t: &WireType) -> String {
    if let Base::Id { resource, .. } = &t.base {
        let name = format!("_binding.{resource}Id");
        if t.nullable {
            format!("Optional[{name}]")
        } else {
            name
        }
    } else {
        t.python(facts).expect("checked scalar")
    }
}

pub(crate) fn import_valid(module: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except",
        "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
        "with", "yield",
    ];
    module.split('.').all(|p| {
        !KEYWORDS.contains(&p)
            && p.as_bytes().first().is_some_and(|ch| ch.is_ascii_alphabetic() || *ch == b'_')
            && p.bytes().all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
    })
}

pub(crate) fn py_union(items: &[String]) -> String {
    match items.len() {
        0 => "NoReturn".into(),
        1 => items[0].clone(),
        _ => format!("Union[{}]", items.join(", ")),
    }
}

pub fn generate(facts: &Value, wire: IdWire, binding_import: &str, lang: Language) -> Result<String, &'static str> {
    if binding_import.trim().is_empty() || (matches!(lang, Language::Python) && !import_valid(binding_import)) {
        return Err("BAD_AGGREGATE_BINDING_IMPORT");
    }
    let fingerprint = crate::contract_fingerprint_with_all_extensions(facts, wire);
    let mut body = String::new();
    let mut int_cases = Vec::new();
    let mut int_names = Vec::new();
    let mut integer_expectations = Vec::new();
    let mut decimal_cases = Vec::new();
    let mut decimal_names = Vec::new();
    let mut index = 0;
    for (resource, resource_body) in facts["resources"].as_object().into_iter().flatten() {
        for name in resource_body["exposeAggregates"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let decl = &resource_body["aggregates"][name];
            let Some(ty) = decl["ty"].as_str() else { return Err("UNSUPPORTED_AGGREGATE_REQUEST_TYPE") };
            let output = scalar(facts, ty)?;
            let (cases, names) = match &output.base {
                Base::Int => (&mut int_cases, &mut int_names),
                Base::Decimal { .. } => (&mut decimal_cases, &mut decimal_names),
                _ => return Err("UNSUPPORTED_AGGREGATE_REQUEST_TYPE"),
            };
            let full_name = format!("{resource}.{name}");
            names.push(full_name.clone());
            // Only the explicit Python helper uses these already-declared
            // standalone integer release invariants. Nullable/other release
            // kinds retain the historical generic result path.
            if matches!(&output.base, Base::Int) && !output.nullable {
                let kind = match decl["release"].as_str() {
                    Some("count" | "countDistinct") => Some("count"),
                    Some("sum") => Some("sum"),
                    _ => None,
                };
                if let Some(kind) = kind {
                    integer_expectations.push(format!("{full_name:?}: {kind:?}"));
                }
            }
            let input_name = format!("RequestInput{index}");
            let req_name = format!("Request{index}");
            let mut inputs = Vec::new();
            for pair in decl["input"].as_array().into_iter().flatten() {
                let name = pair[0].as_str().ok_or("UNSUPPORTED_AGGREGATE_REQUEST_TYPE")?;
                let ty = scalar(facts, pair[1].as_str().ok_or("UNSUPPORTED_AGGREGATE_REQUEST_TYPE")?)?;
                inputs.push((name, ty));
            }
            let entries = direct_filter_entries(facts, decl);
            let filter_allowed = entries.is_some();
            let mut conditions = Vec::new();
            for (field, op, ty) in entries.into_iter().flatten() {
                let ty = scalar(facts, ty)?.non_null();
                let filter_name = format!("Filter{index}_{}", conditions.len());
                match lang {
                    Language::Ts => {
                        let operand = match op {
                            "in" => format!("readonly ({})[]", ty.ts()),
                            "isNull" => "boolean".into(),
                            _ => ty.ts(),
                        };
                        writeln!(body, "type {filter_name} = {{ readonly field: {field:?}; readonly op: {op:?}; readonly value: {operand} }};")
                            .unwrap();
                    }
                    Language::Python => {
                        let ty = py_type(facts, &ty);
                        let operand = match op {
                            "in" => format!("list[{ty}]"),
                            "isNull" => "bool".into(),
                            _ => ty,
                        };
                        writeln!(body, "{filter_name} = TypedDict({filter_name:?}, {{\"field\": Literal[{field:?}], \"op\": Literal[{op:?}], \"value\": {operand}}})").unwrap();
                    }
                }
                conditions.push(filter_name);
            }
            let or_name = format!("FilterOr{index}");
            match lang {
                Language::Ts => {
                    if !conditions.is_empty() {
                        writeln!(body, "type {or_name} = {{ readonly or: readonly ({})[] }};", conditions.join(" | ")).unwrap();
                        conditions.push(or_name);
                    }
                    let input = if inputs.is_empty() {
                        "Readonly<Record<string, never>>".to_owned()
                    } else {
                        format!("{{ {} }}", inputs.iter().map(|(name, ty)| format!("readonly {name:?}: {}", ty.ts())).collect::<Vec<_>>().join("; "))
                    };
                    writeln!(body, "type {input_name} = {input};").unwrap();
                    let optional = if inputs.is_empty() { "?" } else { "" };
                    let filter = if !filter_allowed {
                        "never".to_owned()
                    } else if conditions.is_empty() {
                        "readonly never[]".into()
                    } else {
                        format!("readonly ({})[]", conditions.join(" | "))
                    };
                    writeln!(body, "type {req_name} = {{ readonly aggregate: {full_name:?}; readonly input{optional}: {input_name}; readonly filter?: {filter} }};").unwrap();
                }
                Language::Python => {
                    if !conditions.is_empty() {
                        writeln!(body, "{or_name} = TypedDict({or_name:?}, {{\"or\": list[{}]}})", py_union(&conditions)).unwrap();
                        conditions.push(or_name);
                    }
                    writeln!(
                        body,
                        "{input_name} = TypedDict({input_name:?}, {{{}}})",
                        inputs.iter().map(|(name, ty)| format!("{name:?}: {}", py_type(facts, ty))).collect::<Vec<_>>().join(", ")
                    )
                    .unwrap();
                    let input = if inputs.is_empty() { format!("NotRequired[{input_name}]") } else { input_name };
                    let filter = if filter_allowed { format!(", \"filter\": NotRequired[list[{}]]", py_union(&conditions)) } else { String::new() };
                    writeln!(body, "{req_name} = TypedDict({req_name:?}, {{\"aggregate\": Literal[{full_name:?}], \"input\": {input}{filter}}})")
                        .unwrap();
                }
            }
            cases.push(req_name);
            index += 1;
        }
    }
    match lang {
        Language::Ts => {
            let binding_import = serde_json::to_string(binding_import).expect("serialize module path");
            let mut out = format!(
                "// Generated local aggregate sidecar; {VERSION}. Do not edit.\nimport {{ contractFingerprint as bindingFingerprint }} from {binding_import};\n"
            );
            if body.contains("Id<") {
                writeln!(out, "import type {{ Id }} from {binding_import};").unwrap();
            }
            writeln!(out,"export const aggregateSidecarVersion = {VERSION:?};\nexport const contractFingerprint = {fingerprint:?};\nif (bindingFingerprint !== contractFingerprint) throw new Error(\"Aggregate sidecar and binding fingerprint differ\");").unwrap();
            out.push_str(&body);
            if !int_cases.is_empty() || !decimal_cases.is_empty() {
                out.push_str("function validAggregateRequest(request: unknown, names: readonly string[]): boolean {\n  try {\n    if (request === null || typeof request !== \"object\" || ![Object.prototype, null].includes(Object.getPrototypeOf(request)) || Object.getOwnPropertySymbols(request).length !== 0) return false;\n    const fields = Object.getOwnPropertyDescriptors(request);\n    const hook = fields.toJSON;\n    if (Object.hasOwn(fields, \"toJSON\") && (!(\"value\" in hook) || typeof hook.value === \"function\")) return false;\n    const keys = Object.keys(fields).filter(key => fields[key].enumerable);\n    const name = fields.aggregate;\n    return keys.every(key => [\"aggregate\", \"input\", \"filter\"].includes(key) && \"value\" in fields[key]) && !!name?.enumerable && \"value\" in name && typeof name.value === \"string\" && names.includes(name.value);\n  } catch {\n    return false;\n  }\n}\n");
            }
            for (cases, names, name, method, result) in [
                (&int_cases, &int_names, "Integer", "aggregate", "number | null"),
                (&decimal_cases, &decimal_names, "Decimal", "aggregateDecimal", "string"),
            ] {
                if cases.is_empty() {
                    continue;
                }
                let names = serde_json::to_string(names).expect("serialize aggregate names");
                writeln!(out,"export type {name}AggregateRequest = {};\nexport function aggregate{name}(client: {{ {method}(request: {{ readonly aggregate: string; readonly input?: Readonly<Record<string, unknown>>; readonly filter?: readonly unknown[] }}): Promise<{result}> }}, request: {name}AggregateRequest): Promise<{result}> {{\n  if (!validAggregateRequest(request, {names})) return Promise.reject(Object.assign(new Error(\"Invalid declared aggregate request\"), {{code: \"WIRE.BAD_VALUE\"}}));\n  return client.{method}(request);\n}}",cases.join(" | ")).unwrap();
            }
            Ok(out)
        }
        Language::Python => {
            let mut out = format!(
                "# Generated local aggregate sidecar; {VERSION}. Do not edit.\nfrom __future__ import annotations\nimport {binding_import} as _binding\n"
            );
            if !int_cases.is_empty() || !decimal_cases.is_empty() {
                let mut imports = vec!["Any", "Mapping", "Optional", "TypedDict", "Literal", "cast"];
                if body.contains("Union[") || int_cases.len() > 1 || decimal_cases.len() > 1 {
                    imports.push("Union");
                }
                if body.contains("NoReturn") {
                    imports.push("NoReturn");
                }
                if !decimal_cases.is_empty() {
                    imports.push("Callable");
                }
                if body.contains("NotRequired[") {
                    imports.push("TYPE_CHECKING");
                    out.push_str("import sys\n");
                }
                writeln!(
                    out,
                    "from typing import {}\nfrom aip_sdk import Client, AipError{}",
                    imports.join(", "),
                    if integer_expectations.is_empty() { "" } else { ", _request_id, _retry, validate_operation_output" }
                )
                .unwrap();
                if body.contains("NotRequired[") {
                    out.push_str("if sys.version_info >= (3, 11):\n    from typing import NotRequired\nelif TYPE_CHECKING:\n    from typing_extensions import NotRequired\nelse:\n    class NotRequired:\n        def __class_getitem__(cls, item):\n            return item\n");
                }
            }
            writeln!(out,"AGGREGATE_SIDECAR_VERSION = {VERSION:?}\nCONTRACT_FINGERPRINT = {fingerprint:?}\nif _binding.CONTRACT_FINGERPRINT != CONTRACT_FINGERPRINT:\n    raise ValueError(\"Aggregate sidecar and binding fingerprint differ\")").unwrap();
            out.push_str(&body);
            if !int_cases.is_empty() || !decimal_cases.is_empty() {
                out.push_str("\ndef _request_name(request: object, names: list[str]) -> str:\n    if type(request) is not dict or any(type(key) is not str or key not in (\"aggregate\", \"input\", \"filter\") for key in request) or \"aggregate\" not in request or type(request[\"aggregate\"]) is not str or request[\"aggregate\"] not in names:\n        raise AipError(\"WIRE.BAD_VALUE\", \"Invalid declared aggregate request\")\n    return cast(str, request[\"aggregate\"])\n");
            }
            if !integer_expectations.is_empty() {
                writeln!(out, "_INTEGER_EXPECTATIONS: dict[str, str] = {{{}}}", integer_expectations.join(", ")).unwrap();
                out.push_str("\ndef _declared_integer(client: Client, name: str, input: Optional[Mapping[str, Any]], filter: Optional[list[Any]]) -> Optional[int]:\n    kind = _INTEGER_EXPECTATIONS.get(name)\n    if kind is None:\n        return client.aggregate(name, input, filter)\n    # The existing SDK primitive preserves one-row cardinality, request shape and server error handling.\n    rows, response = client._aggregate_rows(name, input, filter)\n    try:\n        value = cast(int, validate_operation_output({\"value\": rows[0]}, {\"value\": {\"type\": \"Int\", \"nullable\": False}}, _binding.ID_WIRE)[\"value\"])\n        if kind == \"count\" and value < 0:\n            raise AipError(\"CLIENT.PROTOCOL_ERROR\", \"Invalid declared count response\")\n    except AipError:\n        raise AipError(\"CLIENT.PROTOCOL_ERROR\", \"Invalid declared integer aggregate response\", _request_id(response), _retry(response)) from None\n    return value\n");
            }
            for (cases, names, name, method, result) in [
                (&int_cases, &int_names, "Integer", "aggregate_integer", "Optional[int]"),
                (&decimal_cases, &decimal_names, "Decimal", "aggregate_decimal", "str"),
            ] {
                if cases.is_empty() {
                    continue;
                }
                writeln!(out, "{name}AggregateRequest = {}", py_union(cases)).unwrap();
                let delegate = if name == "Integer" {
                    if integer_expectations.is_empty() {
                        "client.aggregate(name, input, filter)".to_owned()
                    } else {
                        "_declared_integer(client, name, input, filter)".to_owned()
                    }
                } else {
                    "cast(Callable[[Client, str, Optional[Mapping[str, Any]], Optional[list[Any]]], str], _binding.aggregate_decimal)(client, name, input, filter)".into()
                };
                let names = serde_json::to_string(names).expect("serialize aggregate names");
                writeln!(out,"\ndef {method}(client: Client, request: {name}AggregateRequest) -> {result}:\n    name = _request_name(request, {names})\n    input = cast(Optional[Mapping[str, Any]], request.get(\"input\"))\n    filter = cast(Optional[list[Any]], request.get(\"filter\"))\n    return {delegate}").unwrap();
            }
            Ok(out)
        }
    }
}
