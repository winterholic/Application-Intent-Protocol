//! Python caller bindings use the same public fingerprint and resource Id wire as TypeScript.
use serde_json::Value;
use spike_v2_read::id_wire::IdWire;
use std::fmt::Write;

/// A union that is evaluated when the module loads (type aliases, functional TypedDict fields). `A | B` between classes needs Python 3.10,
/// `Union[A, B]` and `Optional[A]` work on 3.9. Unions inside annotations stay `A | B`: `from __future__ import annotations` keeps those unevaluated.
fn union(members: &[String]) -> String {
    if members.len() == 1 {
        members[0].clone()
    } else {
        format!("Union[{}]", members.join(", "))
    }
}

fn snake(name: &str) -> String {
    let mut result = String::new();
    for (i, ch) in name.chars().enumerate() {
        if ch.is_uppercase() && i > 0 {
            result.push('_');
        }
        result.extend(ch.to_lowercase());
    }
    result
}

fn capitalize_first(name: &str) -> String {
    let mut chars = name.chars();
    let Some(first) = chars.next() else { return String::new() };
    first.to_uppercase().collect::<String>() + chars.as_str()
}

fn pascal(name: &str) -> String {
    let mut result = String::new();
    let mut capitalize_next = true;
    for ch in name.chars() {
        if ch == '_' || ch == '-' {
            capitalize_next = true;
        } else if capitalize_next {
            result.extend(ch.to_uppercase());
            capitalize_next = false;
        } else {
            result.push(ch);
        }
    }
    result
}

fn value_type(facts: &Value, ty: &str) -> String {
    try_value_type(facts, ty).unwrap_or_else(|| {
        let clean = ty.trim_end_matches('?');
        let clean = clean.split_once('(').map_or(clean, |(name, _)| name);
        if let Some(resource) = clean.strip_prefix("Ref<").or_else(|| clean.strip_prefix("Id<")).and_then(|s| s.strip_suffix('>')) {
            if resource == "principal" {
                panic!("unsupported reference to principal without principal actor: {ty}");
            }
            panic!("unsupported or unknown resource reference in type: {ty}");
        }
        if let Some(en) = clean.strip_prefix("Enum<").and_then(|s| s.strip_suffix('>')) {
            panic!("unknown enum: {en}");
        }
        panic!("unsupported or unknown type: {ty}")
    })
}

/// The same mapping without the panic, for the helpers that were added after the contract had shipped: a type this generator does not know
/// becomes `Any` there, so that an existing application can still generate its binding.
fn try_value_type(facts: &Value, ty: &str) -> Option<String> {
    let base = ty.trim_end_matches('?');
    let clean = if let Some((name, _)) = base.split_once('(') { name } else { base };
    let t = if spike_v1_fixture::sema::record_type(clean).is_some() {
        record_alias(clean)
    } else if let Some((element, _)) = spike_v1_fixture::sema::list_type(clean) {
        format!("list[{}]", try_value_type(facts, element)?)
    } else if let Some(resource) = clean.strip_prefix("Ref<").or_else(|| clean.strip_prefix("Id<")).and_then(|s| s.strip_suffix('>')) {
        if resource == "principal" {
            if facts.get("actorMode").and_then(Value::as_str) == Some("principal") || facts.get("actor").and_then(Value::as_str) == Some("principal")
            {
                "principalId".to_string()
            } else {
                return None;
            }
        } else if facts.get("resources").and_then(Value::as_object).is_some_and(|r| r.contains_key(resource)) {
            format!("{resource}Id")
        } else {
            return None;
        }
    } else if let Some(en) = clean.strip_prefix("Enum<").and_then(|s| s.strip_suffix('>')) {
        let variants = facts.get("enums").and_then(|e| e.get(en)).and_then(Value::as_array)?;
        format!("Literal[{}]", variants.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(", "))
    } else {
        match clean {
            "Text" | "Email" | "Url" | "Time" | "Date" => "str".to_string(),
            "Int" => "int".to_string(),
            "Int64" => "str".to_string(),
            "Float" => "float".to_string(),
            "Bool" => "bool".to_string(),
            // Json is an arbitrary JSON wire value, not necessarily a mapping.
            // Match the existing TypeScript unknown projection without changing the fingerprint.
            "Json" => "object".to_string(),
            d if d.starts_with("Decimal<") && d.ends_with('>') => "str".to_string(),
            _ => return None,
        }
    };
    Some(if ty.ends_with('?') { format!("Optional[{t}]") } else { t })
}

fn record_alias(ty: &str) -> String {
    format!("__AipRecord_{}", super::fingerprint_of(ty))
}

fn push_record_alias(s: &mut String, facts: &Value, ty: &str, seen: &mut std::collections::BTreeSet<String>) {
    let base = ty.trim_end_matches('?');
    let Some(fields) = spike_v1_fixture::sema::record_type(base) else { return };
    if !seen.insert(base.to_string()) {
        return;
    }
    // Emit nested types first so functional TypedDicts evaluate on Python 3.9.
    for (_, _, field_ty) in &fields {
        push_record_alias(s, facts, field_ty, seen);
    }
    let name = record_alias(base);
    let fields = fields
        .iter()
        .map(|(key, optional, ty)| {
            let ty = value_type(facts, ty);
            let ty = if *optional { format!("NotRequired[{ty}]") } else { ty };
            format!("{key:?}: {ty}")
        })
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(s, "{name} = TypedDict({name:?}, {{{fields}}})").unwrap();
}

fn push_record_aliases(s: &mut String, facts: &Value) {
    let mut seen = std::collections::BTreeSet::new();
    let operations = facts["operations"].as_object().into_iter().flat_map(|ops| ops.values());
    let extensions = facts["resources"]
        .as_object()
        .into_iter()
        .flat_map(|resources| resources.values())
        .flat_map(|rf| rf["extensions"].as_object().into_iter().flat_map(|extensions| extensions.values()));
    for contract in operations.chain(extensions) {
        for side in ["input", "chunk", "output"] {
            for field in contract[side].as_array().into_iter().flatten() {
                if let Some(ty) = field[1].as_str() {
                    push_record_alias(s, facts, ty, &mut seen);
                }
            }
        }
    }
}

/// Apply input TypedDicts and checked-name helpers. Input optionality is independent of nullability.
/// Helpers delegate to the installed Python SDK, preserving key/recovery and server validation.
pub fn contract_module_python(facts: &Value, wire: IdWire) -> String {
    let mut s = String::from("# Generated by aip service gen --lang python. Do not edit.\nfrom __future__ import annotations\nimport sys\nfrom typing import TYPE_CHECKING, Any, Literal, NewType, NoReturn, Optional, TypedDict, Union\nfrom aip_sdk import Client\n\n# `NotRequired` is in `typing` from Python 3.11. Before that, type checkers read it from `typing_extensions` and the module needs no\n# extra package at runtime: the stand-in below keeps `NotRequired[T]` evaluable, so the keys are only checked statically there.\nif sys.version_info >= (3, 11):\n    from typing import NotRequired\nelif TYPE_CHECKING:\n    from typing_extensions import NotRequired\nelse:\n    class NotRequired:\n        def __class_getitem__(cls, item):\n            return item\n\n");
    if facts.get("operations").and_then(Value::as_object).is_some_and(|ops| !ops.is_empty())
        || facts["resources"]
            .as_object()
            .into_iter()
            .flatten()
            .any(|(_, rf)| !rf["exposeRead"]["report"].is_null() || !rf["exposeRead"]["windows"].is_null())
    {
        s.push_str(
            "from typing import cast\nimport json as _json\nfrom aip_sdk import AsyncOperationStream, OperationStream, validate_operation_output\n\n",
        );
    }
    writeln!(s, "CONTRACT_FINGERPRINT = {:?}\nID_WIRE = {:?}\n", super::contract_fingerprint_with_all_extensions(facts, wire), wire.label()).unwrap();
    s.push_str("JobState = Literal[\"QUEUED\", \"RUNNING\", \"CANCEL_REQUESTED\", \"SUCCEEDED\", \"FAILED\", \"CANCELLED\"]\n");
    s.push_str("# The business reason of `ctx.reject(code, message)`: only on a FAILED run whose `error` is WIRE.EXTENSION_REJECTED.\n");
    s.push_str("JobRejection = TypedDict(\"JobRejection\", {\"appCode\": str, \"message\": str})\n");
    s.push_str("JobRun = TypedDict(\"JobRun\", {\"id\": str, \"operation\": str, \"state\": JobState, \"attempt\": int, \"error\": str, \"rejection\": JobRejection}, total=False)\n\n");
    let scalar = match wire {
        IdWire::SafeNumber => "int",
        _ => "str",
    };
    if facts.get("actorMode").and_then(Value::as_str) == Some("principal") || facts.get("actor").and_then(Value::as_str) == Some("principal") {
        writeln!(s, "principalId = NewType(\"principalId\", {scalar})").unwrap();
    }
    for res in facts["resources"].as_object().unwrap().keys() {
        let scalar = if spike_v2_read::id_wire::id_kind(facts, res) == "uuid" { "str" } else { scalar };
        writeln!(s, "{res}Id = NewType(\"{res}Id\", {scalar})").unwrap();
    }
    push_record_aliases(&mut s, facts);
    let mut all_read_results = Vec::new();
    let mut all_apply_inputs = Vec::new();
    let desc = super::read_descriptors(facts);
    for (res, rf) in facts["resources"].as_object().unwrap() {
        if let Some(select) = rf["exposeRead"]["select"].as_object() {
            let row = select
                .keys()
                .map(|name| {
                    let ty = rf["fields"][name]["ty"].as_str().or_else(|| rf["aggregates"][name]["ty"].as_str()).unwrap();
                    let mut py = value_type(facts, ty);
                    if desc[res]["fields"][name]["nullable"] == true && !ty.ends_with('?') {
                        py = format!("Optional[{py}]");
                    }
                    format!("{name:?}: {py}")
                })
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(s, "{res}Row = TypedDict({:?}, {{{row}}}, total=False)", format!("{res}Row")).unwrap();
            writeln!(s, "{res}ReadResult = TypedDict({:?}, {{\"rows\": list[{res}Row]}})", format!("{res}ReadResult")).unwrap();
            writeln!(s, "\ndef read_{}(client: Client, query: dict) -> list[{res}Row]:\n    return client.read(query)\n", snake(res)).unwrap();
            all_read_results.push(format!("{res}ReadResult"));
        }
        if let Some(fields) = super::report_fields(rf) {
            let row_name = format!("{res}ReportRow");
            let row = fields.iter().map(|(key, ty)| format!("{key:?}: {}", value_type(facts, ty))).collect::<Vec<_>>().join(", ");
            let descriptors: serde_json::Map<String, Value> =
                fields.iter().map(|(key, ty)| (key.clone(), super::scalar_descriptor(facts, ty, false))).collect();
            let descriptor = Value::Object(descriptors).to_string();
            let limit = rf["exposeRead"]["budget"]["rows"].as_i64().unwrap_or(0).min(100);
            let orders =
                if rf["exposeRead"]["report"]["sum"].is_null() { "'dimensions', 'countDesc'" } else { "'dimensions', 'countDesc', 'sumDesc'" };
            writeln!(s, "{row_name} = TypedDict({row_name:?}, {{{row}}})").unwrap();
            writeln!(s, "\ndef report_{}(client: Client, *, limit: Optional[int] = None, min_count: Optional[int] = None, order: Optional[Literal[{orders}]] = None) -> list[{row_name}]:\n    from aip_sdk import AipError\n    if limit is not None and (type(limit) is not int or not 1 <= limit <= {limit}):\n        raise AipError(\"WIRE.BAD_VALUE\")\n    if min_count is not None and (type(min_count) is not int or not 1 <= min_count <= 9007199254740991):\n        raise AipError(\"WIRE.BAD_VALUE\")\n    if order is not None and order not in ({orders}):\n        raise AipError(\"WIRE.BAD_VALUE\")\n    query: dict[str, Any] = {{\"read\": {res:?}, \"report\": True}}\n    if limit is not None:\n        query[\"limit\"] = limit\n    if min_count is not None:\n        query[\"minCount\"] = min_count\n    if order is not None:\n        query[\"order\"] = order\n    rows = client.read(query)\n    if len(rows) > (limit if limit is not None else {limit}):\n        raise AipError(\"CLIENT.PROTOCOL_ERROR\")\n    fields = _json.loads({descriptor:?})\n    checked = [cast({row_name}, validate_operation_output(row, fields, ID_WIRE)) for row in rows]\n    if any(row[\"count\"] < (min_count or 1) for row in checked):\n        raise AipError(\"CLIENT.PROTOCOL_ERROR\")\n    return checked\n", snake(res)).unwrap();
        }
        if let Some(shape) = super::window_shape(rf) {
            let row_name = format!("{res}WindowRow");
            let mut row_fields: Vec<String> = Vec::new();
            for (name, ty) in &shape.fields {
                row_fields.push(format!("{name:?}: {}", value_type(facts, ty)));
            }
            for w in &shape.windows {
                row_fields.push(format!("{:?}: {}", w.name, value_type(facts, &w.ty)));
            }
            let fields: serde_json::Map<String, Value> =
                shape.fields.iter().map(|(name, ty)| (name.clone(), super::scalar_descriptor(facts, ty, false))).collect();
            let windows: serde_json::Map<String, Value> = shape
                .windows
                .iter()
                .map(|w| {
                    (
                        w.name.clone(),
                        serde_json::json!({"ranking":w.ranking,"partition":w.partition,"type":super::scalar_descriptor(facts, &w.ty, false)}),
                    )
                })
                .collect();
            let max_rows = rf["exposeRead"]["budget"]["rows"].as_i64().unwrap_or(0);
            let spec = serde_json::json!({"maxRows":max_rows,"fields":fields,"windows":windows}).to_string();
            let constant = format!("_{}_WINDOW", snake(res).to_uppercase());
            let window_names = shape.windows.iter().map(|w| format!("{:?}", w.name)).collect::<Vec<_>>().join(", ");
            let field_names = shape.fields.iter().map(|(name, _)| format!("{name:?}")).collect::<Vec<_>>().join(", ");
            writeln!(s, "{row_name} = TypedDict({row_name:?}, {{{}}}, total=False)", row_fields.join(", ")).unwrap();
            writeln!(s, "{res}WindowName = Literal[{window_names}]\n{res}WindowField = Literal[{field_names}]\n{constant} = _json.loads({spec:?})")
                .unwrap();
            writeln!(
                s,
                "\ndef window_{snake}(client: Client, *, window: list[{res}WindowName], select: Optional[list[{res}WindowField]] = None, partition: Optional[dict[str, Any]] = None, rank_at_most: Optional[dict[str, int]] = None, limit: Optional[int] = None) -> list[{row_name}]:\n    from aip_sdk import AipError\n    spec = {constant}\n    if type(window) is not list or not 1 <= len(window) <= 4 or len(set(window)) != len(window) or any(type(name) is not str or name not in spec[\"windows\"] for name in window):\n        raise AipError(\"WIRE.BAD_VALUE\")\n    select = [] if select is None else select\n    if type(select) is not list or len(set(select)) != len(select) or any(type(name) is not str or name not in spec[\"fields\"] for name in select):\n        raise AipError(\"WIRE.BAD_VALUE\")\n    if limit is not None and (type(limit) is not int or not 1 <= limit <= spec[\"maxRows\"]):\n        raise AipError(\"WIRE.BAD_VALUE\")\n    query: dict[str, Any] = {{\"read\": {res:?}, \"window\": list(window), \"select\": list(select)}}\n    if partition is not None:\n        if type(partition) is not dict or any(key not in spec[\"fields\"] or any(key not in spec[\"windows\"][name][\"partition\"] for name in window) for key in partition):\n            raise AipError(\"WIRE.BAD_VALUE\")\n        query[\"partition\"] = dict(partition)\n    if rank_at_most is not None:\n        if type(rank_at_most) is not dict or any(key not in window or not spec[\"windows\"][key][\"ranking\"] or type(value) is not int or not 1 <= value <= 1000 for key, value in rank_at_most.items()):\n            raise AipError(\"WIRE.BAD_VALUE\")\n        query[\"rankAtMost\"] = dict(rank_at_most)\n    if limit is not None:\n        query[\"limit\"] = limit\n    rows = client.read(query)\n    if len(rows) > (limit if limit is not None else spec[\"maxRows\"]):\n        raise AipError(\"CLIENT.PROTOCOL_ERROR\")\n    fields = {{**{{name: spec[\"fields\"][name] for name in select}}, **{{name: spec[\"windows\"][name][\"type\"] for name in window}}}}\n    return [cast({row_name}, validate_operation_output(row, fields, ID_WIRE)) for row in rows]\n",
                snake = snake(res)
            )
            .unwrap();
        }
        for (action, ex) in rf["exposeApply"].as_object().into_iter().flatten().filter(|(_, ex)| ex["internal"] != true) {
            let prefix = format!("{res}{}", capitalize_first(action));
            let targets = ex["target"].as_array().unwrap();
            let mut target_types = vec![];
            if targets.iter().any(|v| v == "id") {
                writeln!(s, "\nclass {prefix}Ids(TypedDict):\n    ids: list[{res}Id]").unwrap();
                target_types.push(format!("{prefix}Ids"));
            }
            if targets.iter().any(|v| v == "where") {
                let mut filters = vec![];
                for name in rf["exposeRead"]["filter"].as_array().into_iter().flatten().filter_map(|v| v.as_str()?.strip_suffix(".eq")) {
                    let class = format!("{prefix}Filter_{}", snake(name));
                    writeln!(
                        s,
                        "\nclass {class}(TypedDict):\n    field: Literal[{name:?}]\n    op: Literal[\"eq\"]\n    value: {}",
                        value_type(facts, rf["fields"][name]["ty"].as_str().unwrap())
                    )
                    .unwrap();
                    filters.push(class);
                }
                writeln!(
                    s,
                    "\nclass {prefix}Where(TypedDict):\n    where: list[{}]",
                    if filters.is_empty() { "NoReturn".into() } else { filters.join(" | ") }
                )
                .unwrap();
                target_types.push(format!("{prefix}Where"));
            }
            let mut params = String::new();
            let mut body = String::new();
            let mut apply_fields = vec![format!("\"apply\": Literal[\"{res}.{action}\"]"), format!("\"target\": {}", union(&target_types))];
            for (declared, key, suffix, optional) in [("patch", "values", "Values", true), ("expect", "expect", "Expect", false)] {
                if let Some(fields) = rf["transitions"][action][declared].as_array() {
                    writeln!(s, "\n{prefix}{suffix} = TypedDict(\"{prefix}{suffix}\", {{").unwrap();
                    for name in fields.iter().filter_map(Value::as_str) {
                        let ty = value_type(facts, rf["fields"][name]["ty"].as_str().unwrap());
                        writeln!(s, "    {name:?}: {},", if optional { format!("NotRequired[{ty}]") } else { ty }).unwrap();
                    }
                    s.push_str("})\n");
                    write!(params, ", {key}: {prefix}{suffix}").unwrap();
                    write!(body, ", {key:?}: dict({key})").unwrap();
                    apply_fields.push(format!("{key:?}: NotRequired[{prefix}{suffix}]"));
                }
            }
            // 증감량 `input`은 선언한 키가 모두 필수다. 선언한 전이의 helper에만 keyword 인자로 생긴다.
            let mut input_param = String::new();
            if let Some(fields) = rf["transitions"][action]["input"].as_array() {
                writeln!(s, "\n{prefix}Input = TypedDict(\"{prefix}Input\", {{").unwrap();
                for field in fields {
                    writeln!(s, "    {:?}: {},", field[0].as_str().unwrap(), value_type(facts, field[1].as_str().unwrap())).unwrap();
                }
                s.push_str("})\n");
                apply_fields.push(format!("\"input\": {prefix}Input"));
                input_param = format!("input: {prefix}Input, ");
                write!(body, ", \"input\": dict(input)").unwrap();
            }
            writeln!(s, "\n{prefix}ApplyInput = TypedDict(\"{prefix}ApplyInput\", {{\n    {}\n}})\n", apply_fields.join(",\n    ")).unwrap();
            all_apply_inputs.push(format!("{prefix}ApplyInput"));
            writeln!(s,"\ndef apply_{}_{}(client: Client, target: {}{params}, *, {input_param}key: str | None = None) -> dict:\n    return client.apply({{\"apply\": \"{res}.{action}\", \"target\": dict(target){body}}}, key=key)\n",snake(res),snake(action),target_types.join(" | ")).unwrap();
        }
    }
    push_create_and_write_helpers(&mut s, facts);
    if let Some(views) = facts.get("views").and_then(Value::as_object) {
        for (view_name, vf) in views {
            if let Some(fields) = vf.get("fields").and_then(Value::as_object) {
                let row = fields
                    .iter()
                    .map(|(name, fdef)| {
                        let ty = fdef["ty"].as_str().unwrap_or("str");
                        let py = value_type(facts, ty);
                        format!("{name:?}: {py}")
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                writeln!(s, "{view_name}Row = TypedDict({:?}, {{{row}}}, total=False)", format!("{view_name}Row")).unwrap();
                writeln!(s, "{view_name}ReadResult = TypedDict({:?}, {{\"rows\": list[{view_name}Row]}})", format!("{view_name}ReadResult")).unwrap();
                all_read_results.push(format!("{view_name}ReadResult"));
            }
        }
    }
    writeln!(
        s,
        "\nReadResult = {}",
        if all_read_results.is_empty() { "TypedDict(\"ReadResult\", {\"rows\": list[dict]})".into() } else { union(&all_read_results) }
    )
    .unwrap();
    writeln!(s, "ApplyInput = {}\n", if all_apply_inputs.is_empty() { "dict".into() } else { union(&all_apply_inputs) }).unwrap();

    if let Some(operations) = facts.get("operations").and_then(Value::as_object).filter(|ops| !ops.is_empty()) {
        let outputs: Value = Value::Object(
            super::operation_descriptors(facts)
                .as_object()
                .unwrap()
                .iter()
                .map(|(name, descriptor)| (name.clone(), descriptor["output"].clone()))
                .collect(),
        );
        let encoded = serde_json::to_string(&outputs.to_string()).unwrap();
        writeln!(s, "OPERATION_OUTPUTS: dict[str, dict[str, dict[str, Any]]] = _json.loads({encoded})\n").unwrap();
        let mut op_inputs = Vec::new();
        let mut op_outputs = Vec::new();
        for (op_name, op_val) in operations {
            let prefix = pascal(op_name);
            writeln!(s, "{prefix}OperationInput = TypedDict(\"{prefix}OperationInput\", {{").unwrap();
            if let Some(inputs) = op_val["input"].as_array() {
                for field in inputs {
                    let fname = field[0].as_str().unwrap();
                    let fty = field[1].as_str().unwrap();
                    let py_ty = value_type(facts, fty);
                    // Operation records require every declared key, even when its value is nullable.
                    writeln!(s, "    {fname:?}: {py_ty},").unwrap();
                }
            }
            s.push_str("})\n");
            op_inputs.push(format!("{prefix}OperationInput"));

            if op_val["kind"] == "stream" {
                writeln!(s, "\n{prefix}OperationChunk = TypedDict(\"{prefix}OperationChunk\", {{").unwrap();
                for field in op_val["chunk"].as_array().into_iter().flatten() {
                    let fname = field[0].as_str().unwrap();
                    let py_ty = value_type(facts, field[1].as_str().unwrap());
                    writeln!(s, "    {fname:?}: {py_ty},").unwrap();
                }
                s.push_str("})\n");
            }

            writeln!(s, "\n{prefix}OperationOutput = TypedDict(\"{prefix}OperationOutput\", {{").unwrap();
            if let Some(outputs) = op_val["output"].as_array() {
                for field in outputs {
                    let fname = field[0].as_str().unwrap();
                    let fty = field[1].as_str().unwrap();
                    let py_ty = value_type(facts, fty);
                    writeln!(s, "    {fname:?}: {py_ty},").unwrap();
                }
            }
            s.push_str("})\n");
            op_outputs.push(format!("{prefix}OperationOutput"));

            if op_val["kind"] == "stream" {
                // A stream has no single reply: iterate the typed chunks, then read the typed `result`. Chunks and the output are
                // validated against the discovered descriptor by the SDK before they reach the caller.
                writeln!(
                    s,
                    "\ndef stream_{}(client: Client, input: {prefix}OperationInput) -> OperationStream[{prefix}OperationChunk, {prefix}OperationOutput]:\n    return client.stream({op_name:?}, dict(input))\n\n\ndef astream_{}(client: Client, input: {prefix}OperationInput) -> AsyncOperationStream[{prefix}OperationChunk, {prefix}OperationOutput]:\n    return client.astream({op_name:?}, dict(input))\n",
                    snake(op_name),
                    snake(op_name)
                ).unwrap();
            } else if op_val["kind"] == "job" {
                // Durable work is submitted with an explicit stable key; it cannot be invoked through /operation.
                writeln!(
                    s,
                    "\ndef enqueue_{}(client: Client, input: {prefix}OperationInput, *, key: str, delay_ms: int = 0) -> JobRun:\n    return cast(JobRun, client.jobs.enqueue({op_name:?}, dict(input), key=key, delay_ms=delay_ms))\n",
                    snake(op_name)
                ).unwrap();
            } else {
                writeln!(
                    s,
                    "\ndef call_{}(client: Client, input: {prefix}OperationInput) -> {prefix}OperationOutput:\n    output = client.operation({op_name:?}, dict(input))\n    return cast({prefix}OperationOutput, validate_operation_output(output, OPERATION_OUTPUTS[{op_name:?}], ID_WIRE))\n",
                    snake(op_name)
                ).unwrap();
            }
        }
        writeln!(s, "\nOperationInput = {}", if op_inputs.is_empty() { "dict".into() } else { union(&op_inputs) }).unwrap();
        writeln!(s, "OperationOutput = {}\n", if op_outputs.is_empty() { "dict".into() } else { union(&op_outputs) }).unwrap();
    }
    s
}

/// Typed `create_<resource>` and `write_<resource>_<extension>` helpers, the Python side of the TypeScript `bundle` create and
/// `writeExtension`. They delegate to `Client.create` and `Client.write_extension`, so the key, the lost-response recovery and the
/// server's validation are the SDK's. A type the generator does not know becomes `Any` here instead of stopping the generation.
fn push_create_and_write_helpers(s: &mut String, facts: &Value) {
    let ty = |declared: &str| try_value_type(facts, declared).unwrap_or_else(|| "Any".to_string());
    for (res, rf) in facts["resources"].as_object().unwrap() {
        if let Some(allowed) = rf["exposeCreate"]["fields"].as_array() {
            let fields = allowed
                .iter()
                .filter_map(Value::as_str)
                .filter_map(|name| {
                    let declared = rf["fields"][name]["ty"].as_str()?;
                    // The create contract leaves out only fields that take null; every other field is required.
                    let py = ty(declared);
                    Some(format!("    {name:?}: {},", if declared.ends_with('?') { format!("NotRequired[{py}]") } else { py }))
                })
                .collect::<Vec<_>>()
                .join("\n");
            writeln!(s, "\n{res}CreateValues = TypedDict(\"{res}CreateValues\", {{\n{fields}\n}})").unwrap();
            if rf["exposeUpsert"]["onConflict"].is_string() {
                writeln!(
                    s,
                    "\ndef upsert_{}(client: Client, values: {res}CreateValues, update: dict | None = None, *, key: str | None = None) -> dict:\n    \"\"\"Natural-key write of `{res}`: creates the row, or applies the declared conflict transition with `update` to the visible row with the same key. `result[\"outcome\"]` is `created` or `updated`.\"\"\"\n    return client.upsert({res:?}, dict(values), None if update is None else dict(update), key=key)\n",
                    snake(res)
                )
                .unwrap();
            }
            writeln!(
                s,
                "\ndef create_{}(client: Client, values: {res}CreateValues, *, key: str | None = None) -> dict:\n    \"\"\"One row of the exposed create `{res}`; the new id is `result[\"created\"][0][\"id\"]`.\"\"\"\n    return client.create({res:?}, dict(values), key=key)\n",
                snake(res)
            )
            .unwrap();
        }
        for (name, ex) in rf["extensions"].as_object().into_iter().flatten().filter(|(_, ex)| ex["kind"] == "write" && ex["internal"] != true) {
            let prefix = format!("{res}{}", capitalize_first(name));
            for (key, suffix) in [("input", "WriteInput"), ("output", "WriteOutput")] {
                let fields = ex[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|field| {
                        let (fname, declared) = (field[0].as_str()?, field[1].as_str()?);
                        let py = ty(declared);
                        Some(format!("    {fname:?}: {py},"))
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                writeln!(s, "\n{prefix}{suffix} = TypedDict(\"{prefix}{suffix}\", {{\n{fields}\n}})").unwrap();
            }
            writeln!(
                s,
                "\ndef write_{}_{}(client: Client, input: {prefix}WriteInput, *, key: str | None = None) -> dict:\n    \"\"\"The write extension `{res}.{name}`. A business refusal is the failure result `WIRE.EXTENSION_REJECTED` (read it with `aip_sdk.extension_rejection`); the output of a success is `{prefix}WriteOutput`.\"\"\"\n    return client.write_extension(\"{res}.{name}\", dict(input), key=key)\n",
                snake(res),
                snake(name)
            )
            .unwrap();
        }
    }
}

#[cfg(test)]
mod name_tests {
    use super::capitalize_first;

    #[test]
    fn prefix_generation_keeps_ascii_names_and_utf8_boundaries() {
        assert_eq!(capitalize_first("closeOnce"), "CloseOnce");
        assert_eq!(capitalize_first("éclair"), "Éclair");
        assert_eq!(capitalize_first("닫기"), "닫기");
    }
}
