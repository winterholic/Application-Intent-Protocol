//! Python caller bindings use the same public fingerprint and resource Id wire as TypeScript.
use serde_json::Value;
use spike_v1_fixture::contract_metadata::IdWire;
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

pub(super) fn snake(name: &str) -> String {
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
    // The scalar mapping is shared with the TypeScript generator through the canonical wire type.
    super::canonical::parse(facts, &format!("{clean}{}", if ty.ends_with('?') { "?" } else { "" })).python(facts)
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

/// Whether `name` occurs in `body` as a whole identifier. The header imports exactly the names the body uses, so the module is clean under
/// `mypy --strict` and `pyright` strict (no unused import) for every definition.
fn uses(body: &str, name: &str) -> bool {
    let bytes = body.as_bytes();
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    body.match_indices(name).any(|(at, _)| {
        let before = at.checked_sub(1).map(|i| bytes[i]);
        let after = bytes.get(at + name.len()).copied();
        !before.is_some_and(ident) && !after.is_some_and(ident)
    })
}

/// A Python identifier fragment from a field path such as `owner.org`.
fn py_name(raw: &str) -> String {
    raw.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect()
}

fn optional(py: String, nullable: bool) -> String {
    if nullable && !py.starts_with("Optional[") {
        format!("Optional[{py}]")
    } else {
        py
    }
}

/// The type a read returns for `name` of `res`: a plain field, a reference id or an aggregate, null-able when a policy can hide it.
fn read_field_type(facts: &Value, desc: &Value, res: &str, name: &str) -> String {
    let rf = &facts["resources"][res];
    let Some(ty) = rf["fields"][name]["ty"].as_str().or_else(|| rf["aggregates"][name]["ty"].as_str()) else {
        return "Any".to_string();
    };
    let py = try_value_type(facts, ty).unwrap_or_else(|| "Any".to_string());
    optional(py, desc[res]["fields"][name]["nullable"] == true && !ty.ends_with('?'))
}

fn literal_of(names: impl IntoIterator<Item = String>) -> String {
    let names = names.into_iter().map(|n| format!("{n:?}")).collect::<Vec<_>>();
    if names.is_empty() {
        // A relation-only root still has its named scalar alias, but no scalar choice.
        // NoReturn is the bottom type available on supported Python 3.9.
        "NoReturn".to_string()
    } else {
        format!("Literal[{}]", names.join(", "))
    }
}

/// A relation row: the fields a `traverse` lets the caller select on the target, typed like a root row. Every key is optional because the
/// caller chooses which of them to select.
fn push_relation_row(s: &mut String, facts: &Value, desc: &Value, name: &str, target: &str, select: &Value) {
    let fields = select
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|field| format!("{field:?}: {}", read_field_type(facts, desc, target, field)))
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(s, "{name} = TypedDict({name:?}, {{{fields}}}, total=False)").unwrap();
}

fn add_row_key(row: &mut Vec<(String, Vec<String>)>, key: &str, ty: String) {
    match row.iter_mut().find(|(k, _)| k == key) {
        Some((_, types)) => types.push(ty),
        None => row.push((key.to_string(), vec![ty])),
    }
}

/// The read descriptors the generated `read_<resource>` helpers validate rows against (the part of the TypeScript `readDescriptors` a
/// row check needs: scalar types, relations and limits; the report and window definitions stay out).
fn stored_read_descriptor(descriptor: &mut Value, field: &Value) {
    // Private Python output metadata: integer storage is exact signed i64,
    // unlike callable numeric results and JavaScript numbers.
    if descriptor["type"] == "Int" && field["ty"].as_str().is_some_and(|ty| ty.trim_end_matches('?') == "Int") {
        descriptor["storedInt"] = Value::Bool(true);
    }
    if let Some(range) = super::stored_read_range(field) {
        descriptor["range"] = serde_json::json!(range);
    }
}

fn push_read_descriptors(s: &mut String, desc: &Value, facts: &Value) {
    let reads: serde_json::Map<String, Value> = desc
        .as_object()
        .into_iter()
        .flatten()
        .map(|(res, d)| {
            let mut kept: serde_json::Map<String, Value> = ["root", "maxRows", "fields", "traverse", "traverseMany", "traverseDepth"]
                .iter()
                .filter_map(|k| Some((k.to_string(), d.get(*k)?.clone())))
                .collect();
            if let Some(fields) = kept.get_mut("fields").and_then(Value::as_object_mut) {
                for (name, descriptor) in fields {
                    if facts["resources"][res]["exposeRead"]["select"][name] != "aggregate" {
                        stored_read_descriptor(descriptor, &facts["resources"][res]["fields"][name]);
                    }
                }
            }
            (res.clone(), Value::Object(kept))
        })
        .collect();
    if reads.values().any(|d| d["root"] == true) {
        let encoded = serde_json::to_string(&Value::Object(reads).to_string()).unwrap();
        writeln!(s, "READ_DESCRIPTORS: dict[str, Any] = _json.loads({encoded})\n").unwrap();
    }
}

/// The typed read surface of one resource: the row (with relation rows), the query (select, filter, sort, limit, offset, cursor) and
/// `read_<resource>`. TypeScript infers the row from the literal `select`; Python cannot, so every key of the row is optional and a
/// caller narrows it (`row.get(...)`, `in`) or reads the keys it selected.
fn push_read_surface(s: &mut String, facts: &Value, desc: &Value, res: &str, rf: &Value) -> Option<String> {
    let ex = &rf["exposeRead"];
    let select = ex["select"].as_object()?;
    let rootable = ex["rootQueryable"].as_bool().unwrap_or(false);
    // Relation rows come first: the row type refers to them.
    let mut row: Vec<(String, Vec<String>)> = Vec::new();
    for name in select.keys() {
        let ty = rf["fields"][name]["ty"].as_str().or_else(|| rf["aggregates"][name]["ty"].as_str()).unwrap();
        let mut py = value_type(facts, ty);
        if desc[res]["fields"][name]["nullable"] == true && !ty.ends_with('?') {
            py = format!("Optional[{py}]");
        }
        add_row_key(&mut row, name, py);
    }
    let mut relations: Vec<(String, String, Value, bool)> = Vec::new();
    for (rel, tr) in ex["traverse"].as_object().into_iter().flatten() {
        relations.push((rel.clone(), tr["target"].as_str().unwrap_or("").to_string(), tr["select"].clone(), false));
    }
    for (rel, tm) in ex["traverseMany"].as_object().into_iter().flatten() {
        relations.push((rel.clone(), tm["target"].as_str().unwrap_or("").to_string(), tm["select"].clone(), true));
    }
    // Keep the scalar alias for callers, but don't put an impossible scalar choice into a relation-only union.
    // An empty root without any relations still has a bottom-typed select item, rather than invalid Union[].
    let mut select_items = if select.is_empty() && !relations.is_empty() { vec![] } else { vec![format!("{res}Field")] };
    let nested = super::nested_traverse_depth(facts, ex).is_some();
    let mut relation_defs = String::new();
    for (rel, target, rel_select, many) in &relations {
        let row_name = format!("{res}{}Row", capitalize_first(rel));
        push_relation_row(&mut relation_defs, facts, desc, &row_name, target, rel_select);
        // A to-one relation is null when the target row is hidden; a to-many relation is the visible children (possibly none).
        add_row_key(&mut row, rel, if *many { format!("list[{row_name}]") } else { format!("Optional[{row_name}]") });
    }
    s.push_str(&relation_defs);
    let row_fields = row
        .iter()
        .map(|(key, types)| {
            let mut unique: Vec<String> = Vec::new();
            for ty in types {
                if !unique.contains(ty) {
                    unique.push(ty.clone());
                }
            }
            // `Optional[X]` and `X` of the same key collapse to the optional form.
            format!("{key:?}: {}", union(&unique))
        })
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(s, "{res}Row = TypedDict({:?}, {{{row_fields}}}, total=False)", format!("{res}Row")).unwrap();
    writeln!(s, "{res}ReadResult = TypedDict({:?}, {{\"rows\": list[{res}Row]}})", format!("{res}ReadResult")).unwrap();
    if !rootable {
        // Reachable only through another resource's `traverse`: there is no root query to type.
        writeln!(s, "\ndef read_{}(client: Client, query: dict[str, Any]) -> list[{res}Row]:\n    return client.read(query)\n", snake(res)).unwrap();
        return Some(format!("{res}ReadResult"));
    }

    writeln!(s, "\n{res}Field = {}", literal_of(select.keys().cloned())).unwrap();
    for (rel, _, rel_select, many) in &relations {
        let names = rel_select.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string);
        // Nested relations (depth 3 or 4) are accepted by the server and only checked there; the typed items stay one level deep.
        let element = if nested { format!("Union[{}, Mapping[str, Any]]", literal_of(names)) } else { literal_of(names) };
        let inner = format!("{res}Select_{}", py_name(rel));
        writeln!(
            s,
            "{inner}Spec = TypedDict({:?}, {{\"select\": list[{element}]{}}})",
            format!("{inner}Spec"),
            if *many { ", \"limit\": NotRequired[int]" } else { "" }
        )
        .unwrap();
        writeln!(s, "{inner} = TypedDict({inner:?}, {{{rel:?}: {inner}Spec}})").unwrap();
        select_items.push(inner);
    }

    // Filters: one TypedDict per declared `field.op`, so `value` is typed by the field and the operation.
    let mut filters: Vec<String> = Vec::new();
    let mut same_child: Vec<String> = Vec::new();
    let mut used_names = std::collections::BTreeSet::new();
    let declared = ex["filter"].as_array().into_iter().flatten().chain(ex["relationFilter"].as_array().into_iter().flatten());
    for entry in declared.filter_map(Value::as_str) {
        let Some((path, op)) = entry.rsplit_once('.') else { continue };
        let ty = rf["fields"][path]["ty"]
            .as_str()
            .or_else(|| rf["aggregates"][path]["ty"].as_str())
            .or_else(|| ex["relationFields"][path].as_str())
            .and_then(|declared| try_value_type(facts, declared.trim_end_matches('?')))
            .unwrap_or_else(|| "Any".to_string());
        let value = match op {
            "in" => format!("list[{ty}]"),
            "isNull" => "bool".to_string(),
            _ => ty,
        };
        let mut class = format!("{res}Filter_{}_{op}", py_name(path));
        while !used_names.insert(class.clone()) {
            class.push('_');
        }
        writeln!(s, "{class} = TypedDict({class:?}, {{\"field\": Literal[{path:?}], \"op\": Literal[{op:?}], \"value\": {value}}})").unwrap();
        if op == "eq" && relations.iter().any(|(rel, _, _, many)| *many && path.starts_with(&format!("{rel}."))) {
            same_child.push(class.clone());
        }
        filters.push(class);
    }
    let mut filter_items = filters.clone();
    if !same_child.is_empty() {
        // `sameChild` ANDs two or more declared `eq` conditions of one to-many relation on the same child row.
        writeln!(s, "{res}SameChild = TypedDict({:?}, {{\"sameChild\": list[{}]}})", format!("{res}SameChild"), union(&same_child)).unwrap();
        filter_items.push(format!("{res}SameChild"));
    }
    if !filter_items.is_empty() {
        writeln!(s, "{res}FilterItem = {}", union(&filter_items)).unwrap();
    }

    // Sort: the declared fields, direction optional (`asc` by default).
    let sorts: Vec<String> = ex["sort"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(ex["relationSort"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    if !sorts.is_empty() {
        writeln!(
            s,
            "{res}Sort = TypedDict({:?}, {{\"field\": {}, \"dir\": NotRequired[Literal[\"asc\", \"desc\"]]}})",
            format!("{res}Sort"),
            literal_of(sorts.clone())
        )
        .unwrap();
    }

    let mut query = vec![format!("\"read\": Literal[{res:?}]"), format!("\"select\": list[{}]", union(&select_items))];
    if !filter_items.is_empty() {
        query.push(format!("\"filter\": NotRequired[list[{res}FilterItem]]"));
        if ex["budget"]["booleanFilter"] == true {
            // The boolean `filterTree` ({and|or|not}) nests declared conditions; the server validates its shape.
            query.push("\"filterTree\": NotRequired[Mapping[str, Any]]".to_string());
        }
    }
    if !sorts.is_empty() {
        query.push(format!("\"sort\": NotRequired[list[{res}Sort]]"));
    }
    query.push("\"limit\": NotRequired[int]".to_string());
    if ex["budget"]["maxOffset"].as_i64().is_some() {
        query.push("\"offset\": NotRequired[int]".to_string());
    }
    if ex["budget"]["cursor"] == true {
        // `after` is the last row's id and sort-field values; the server matches its keys with the request's `sort`.
        let mut keys = vec![format!("\"id\": {}", read_field_type(facts, desc, res, "id"))];
        for name in ex["sort"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|n| *n != "id" && select.contains_key(*n)) {
            // nullableCursor permits existing nullable field boundaries; it does not make a non-null sort field nullable.
            let ty = read_field_type(facts, desc, res, name);
            keys.push(format!("{name:?}: NotRequired[{ty}]"));
        }
        for (path, ty) in ex["relationFields"].as_object().into_iter().flatten() {
            if ex["relationSort"].as_array().is_some_and(|v| v.iter().any(|p| p.as_str() == Some(path))) {
                let py = try_value_type(facts, ty.as_str().unwrap_or("").trim_end_matches('?')).unwrap_or_else(|| "Any".to_string());
                keys.push(format!("{path:?}: NotRequired[{}]", optional(py, true)));
            }
        }
        writeln!(s, "{res}Cursor = TypedDict({:?}, {{{}}})", format!("{res}Cursor"), keys.join(", ")).unwrap();
        query.push(format!("\"after\": NotRequired[{res}Cursor]"));
    }
    writeln!(s, "{res}Query = TypedDict({:?}, {{{}}})", format!("{res}Query"), query.join(", ")).unwrap();
    writeln!(
        s,
        "\ndef read_{}(client: Client, query: {res}Query) -> list[{res}Row]:\n    \"\"\"One exposed read. Each key of a row is optional because the query chooses the selected fields; a relation key is `None` when the target row is hidden.\"\"\"\n    snapshot = _json.loads(_encode_request(query))\n    return cast(list[{res}Row], validate_read_rows(client.read(snapshot), snapshot, READ_DESCRIPTORS, ID_WIRE))\n",
        snake(res)
    )
    .unwrap();
    Some(format!("{res}ReadResult"))
}

/// Result types of the write helpers. A write answers with a result object, never an exception, unless the outcome is unsettled
/// (`WriteUnsettled`), so each helper returns `Union[<Ok>, WriteFailure]` and a caller narrows with `result["ok"]`.
fn push_envelope(s: &mut String, name: &str, fields: &str) {
    writeln!(
        s,
        "{name} = TypedDict({name:?}, {{\"ok\": Literal[True], {fields}, \"tags\": list[str], \"replayed\": NotRequired[bool], \"recovered\": NotRequired[bool]}})"
    )
    .unwrap();
}

/// Standalone Decimal aggregates already have one canonical output descriptor.
/// Emit a single Literal-name helper (not concatenated snake-case function
/// names, which can collide across resource/aggregate boundaries), with a
/// distinct signature for each declared input and direct caller-filter shape.
fn push_decimal_aggregates(s: &mut String, facts: &Value) {
    let descriptors = super::decimal_aggregate_descriptors(facts);
    if descriptors.is_empty() {
        return;
    }
    let mut signatures = Vec::new();
    for (index, name) in descriptors.keys().enumerate() {
        let (resource, aggregate) = name.split_once('.').expect("declared aggregate name");
        let decl = &facts["resources"][resource]["aggregates"][aggregate];
        let input_name = format!("_AipDecimalAggregateInput{index}");
        let inputs = decl["input"].as_array().expect("declared aggregate input");
        let fields = inputs
            .iter()
            .map(|input| {
                let name = input[0].as_str().expect("input name");
                let ty = input[1].as_str().expect("input type");
                format!("{name:?}: {}", try_value_type(facts, ty).unwrap_or_else(|| "Any".into()))
            })
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(s, "{input_name} = TypedDict({input_name:?}, {{{fields}}})").unwrap();
        let typed_input = if inputs.is_empty() { format!("Optional[{input_name}] = None") } else { input_name };
        let filter = if let Some(entries) = super::aggregate_requests::direct_filter_entries(facts, decl) {
            let mut item_types = Vec::new();
            for (field, op, ty) in entries {
                let ty = try_value_type(facts, ty).unwrap_or_else(|| "Any".into());
                let value = match op {
                    "in" => format!("list[{ty}]"),
                    "isNull" => "bool".into(),
                    _ => ty,
                };
                let item = format!("_AipDecimalAggregateFilter{index}_{}", item_types.len());
                writeln!(s, "{item} = TypedDict({item:?}, {{\"field\": Literal[{field:?}], \"op\": Literal[{op:?}], \"value\": {value}}})").unwrap();
                item_types.push(item);
            }
            if item_types.is_empty() {
                "Optional[list[NoReturn]]".into()
            } else {
                let or_name = format!("_AipDecimalAggregateOr{index}");
                writeln!(s, "{or_name} = TypedDict({or_name:?}, {{\"or\": list[{}]}})", union(&item_types)).unwrap();
                item_types.push(or_name);
                format!("Optional[list[{}]]", union(&item_types))
            }
        } else {
            "None".into()
        };
        signatures.push(format!("client: Client, aggregate: Literal[{name:?}], input: {typed_input}, filter: {filter} = None"));
    }
    writeln!(s, "_DECIMAL_AGGREGATE_DESCRIPTORS: dict[str, dict[str, Any]] = _json.loads({:?})", Value::Object(descriptors).to_string()).unwrap();
    let signature = if signatures.len() == 1 {
        signatures.remove(0)
    } else {
        for signature in signatures {
            writeln!(s, "\n@overload\ndef aggregate_decimal({signature}) -> str: ...").unwrap();
        }
        "client: Client, aggregate: str, input: Optional[Mapping[str, Any]] = None, filter: Optional[list[Any]] = None".into()
    };
    writeln!(s, "\ndef aggregate_decimal({signature}) -> str:\n    \"\"\"Return a declared standalone Decimal aggregate as an exact string, checked against its result descriptor.\"\"\"\n    from aip_sdk import AipError\n    if type(aggregate) is not str or aggregate not in _DECIMAL_AGGREGATE_DESCRIPTORS:\n        raise AipError(\"WIRE.NOT_EXPOSED\")\n    value = client.aggregate_decimal(aggregate, input, filter)\n    fields = {{\"value\": _DECIMAL_AGGREGATE_DESCRIPTORS[aggregate]}}\n    return cast(str, validate_operation_output({{\"value\": value}}, fields, ID_WIRE)[\"value\"])\n").unwrap();
}

/// Apply input TypedDicts and checked-name helpers. Input optionality is independent of nullability.
/// Helpers delegate to the installed Python SDK, preserving key/recovery and server validation.
pub fn contract_module_python(facts: &Value, wire: IdWire) -> String {
    let mut s = String::new();
    writeln!(s, "CONTRACT_FINGERPRINT = {:?}\nID_WIRE = {:?}\n", super::contract_fingerprint_with_all_extensions(facts, wire), wire.label()).unwrap();
    let scalar = match wire {
        IdWire::SafeNumber => "int",
        _ => "str",
    };
    if facts.get("actorMode").and_then(Value::as_str) == Some("principal") || facts.get("actor").and_then(Value::as_str) == Some("principal") {
        writeln!(s, "principalId = NewType(\"principalId\", {scalar})").unwrap();
    }
    for res in facts["resources"].as_object().unwrap().keys() {
        let scalar = if spike_v1_fixture::contract_metadata::identity_kind(facts, res) == "uuid" { "str" } else { scalar };
        writeln!(s, "{res}Id = NewType(\"{res}Id\", {scalar})").unwrap();
    }
    push_record_aliases(&mut s, facts);
    let mut all_read_results = Vec::new();
    let mut all_apply_inputs = Vec::new();
    let desc = super::read_descriptors(facts);
    push_read_descriptors(&mut s, &desc, facts);
    push_decimal_aggregates(&mut s, facts);
    for (res, rf) in facts["resources"].as_object().unwrap() {
        if rf["exposeRead"]["select"].is_object() {
            if let Some(result) = push_read_surface(&mut s, facts, &desc, res, rf) {
                all_read_results.push(result);
            }
        }
        if let Some(fields) = super::report_fields(rf) {
            let row_name = format!("{res}ReportRow");
            let row = fields.iter().map(|(key, ty)| format!("{key:?}: {}", value_type(facts, ty))).collect::<Vec<_>>().join(", ");
            let mut descriptors: serde_json::Map<String, Value> =
                fields.iter().map(|(key, ty)| (key.clone(), super::scalar_descriptor(facts, ty, false))).collect();
            // A direct value group inherits the stored Int/Text range.
            // Int also retains its relational signed-i64 domain. The computed
            // count remains the ordinary callable Int domain. Private metadata.
            for (index, dimension) in rf["exposeRead"]["report"]["dimensions"].as_array().into_iter().flatten().enumerate() {
                if dimension["bucket"] != "value" {
                    continue;
                }
                let Some(source) = dimension["field"].as_str() else { continue };
                if let Some(descriptor) = descriptors.get_mut(&format!("group{index}")) {
                    if descriptor["type"] == "Int" || descriptor["type"] == "Text" {
                        stored_read_descriptor(descriptor, &rf["fields"][source]);
                    }
                }
            }
            let has_stored_int = descriptors.values().any(|field| field["storedInt"] == true);
            let descriptor = Value::Object(descriptors).to_string();
            let time_buckets: serde_json::Map<String, Value> = rf["exposeRead"]["report"]["dimensions"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .filter_map(|(index, dimension)| {
                    let source = dimension["field"].as_str()?;
                    let ty = rf["fields"][source]["ty"].as_str()?.trim_end_matches('?');
                    let bucket = dimension["bucket"].as_str()?;
                    (ty == "Time" && matches!(bucket, "day" | "week" | "month")).then(|| (format!("group{index}"), Value::String(bucket.to_string())))
                })
                .collect();
            // Only persisted Time-bucket or Int value-group outputs need
            // read-specific validation. Other report, operation and input
            // contracts remain byte-identical.
            let validator = if time_buckets.is_empty() && !has_stored_int {
                "validate_operation_output(row, fields, ID_WIRE)".to_string()
            } else {
                format!("_validate_report_output(row, fields, ID_WIRE, _json.loads({:?}))", Value::Object(time_buckets).to_string())
            };
            let limit = rf["exposeRead"]["budget"]["rows"].as_i64().unwrap_or(0).min(100);
            let orders =
                if rf["exposeRead"]["report"]["sum"].is_null() { "'dimensions', 'countDesc'" } else { "'dimensions', 'countDesc', 'sumDesc'" };
            writeln!(s, "{row_name} = TypedDict({row_name:?}, {{{row}}})").unwrap();
            let allowed_report_filter = &rf["exposeRead"]["report"]["filter"];
            let (filter_parameter, filter_query) = if let Some(entries) = allowed_report_filter.as_array() {
                let classes = entries
                    .iter()
                    .filter_map(Value::as_str)
                    .filter_map(|entry| {
                        let (field, op) = entry.rsplit_once('.')?;
                        Some(format!("{res}Filter_{}_{op}", py_name(field)))
                    })
                    .collect::<Vec<_>>();
                (format!(", filter: Optional[list[{}]] = None", union(&classes)), "\n    if filter is not None:\n        query[\"filter\"] = filter")
            } else {
                (String::new(), "")
            };
            writeln!(s, "\ndef report_{}(client: Client, *, limit: Optional[int] = None, min_count: Optional[int] = None, order: Optional[Literal[{orders}]] = None{filter_parameter}) -> list[{row_name}]:\n    from aip_sdk import AipError\n    if limit is not None and (type(limit) is not int or not 1 <= limit <= {limit}):\n        raise AipError(\"WIRE.BAD_VALUE\")\n    if min_count is not None and (type(min_count) is not int or not 1 <= min_count <= 9007199254740991):\n        raise AipError(\"WIRE.BAD_VALUE\")\n    if order is not None and order not in ({orders}):\n        raise AipError(\"WIRE.BAD_VALUE\")\n    query: dict[str, Any] = {{\"read\": {res:?}, \"report\": True}}\n    if limit is not None:\n        query[\"limit\"] = limit\n    if min_count is not None:\n        query[\"minCount\"] = min_count\n    if order is not None:\n        query[\"order\"] = order{filter_query}\n    rows = client.read(query)\n    if len(rows) > (limit if limit is not None else {limit}):\n        raise AipError(\"CLIENT.PROTOCOL_ERROR\")\n    fields = _json.loads({descriptor:?})\n    checked = [cast({row_name}, {validator}) for row in rows]\n    if any(row[\"count\"] < (min_count or 1) for row in checked):\n        raise AipError(\"CLIENT.PROTOCOL_ERROR\")\n    return checked\n", snake(res)).unwrap();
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
            let fields: serde_json::Map<String, Value> = shape
                .fields
                .iter()
                .map(|(name, ty)| {
                    let mut descriptor = super::scalar_descriptor(facts, ty, false);
                    stored_read_descriptor(&mut descriptor, &rf["fields"][name]);
                    (name.clone(), descriptor)
                })
                .collect();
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
            // Only stored Int/Time and ranged fields need read-domain dispatch; computed ranks and sums retain
            // the generic operation result contract, even when projected beside those fields.
            let stored_projection = if fields.values().any(|field| field["type"] == "Time" || field["storedInt"] == true || field["range"].is_array())
            {
                "    if any(spec[\"fields\"][name][\"type\"] == \"Time\" or spec[\"fields\"][name].get(\"storedInt\") is True or \"range\" in spec[\"fields\"][name] for name in select):\n        return [cast({row_name}, _validate_window_output(row, fields, ID_WIRE, select)) for row in rows]\n".replace("{row_name}", &row_name)
            } else {
                String::new()
            };
            let spec = serde_json::json!({"maxRows":max_rows,"fields":fields,"windows":windows}).to_string();
            let constant = format!("_{}_WINDOW", snake(res).to_uppercase());
            let window_names = shape.windows.iter().map(|w| format!("{:?}", w.name)).collect::<Vec<_>>().join(", ");
            let field_names = shape.fields.iter().map(|(name, _)| format!("{name:?}")).collect::<Vec<_>>().join(", ");
            writeln!(s, "{row_name} = TypedDict({row_name:?}, {{{}}}, total=False)", row_fields.join(", ")).unwrap();
            writeln!(s, "{res}WindowName = Literal[{window_names}]\n{res}WindowField = Literal[{field_names}]\n{constant} = _json.loads({spec:?})")
                .unwrap();
            writeln!(
                s,
                "\ndef window_{snake}(client: Client, *, window: list[{res}WindowName], select: Optional[list[{res}WindowField]] = None, partition: Optional[dict[str, Any]] = None, rank_at_most: Optional[dict[str, int]] = None, limit: Optional[int] = None) -> list[{row_name}]:\n    from aip_sdk import AipError\n    spec = {constant}\n    if type(window) is not list or (select is not None and type(select) is not list):\n        raise AipError(\"WIRE.BAD_VALUE\")\n    # Freeze the declared sequence before checking it and before client I/O.\n    window = list(window)\n    select = [] if select is None else list(select)\n    if not 1 <= len(window) <= 4 or any(type(name) is not str or name not in spec[\"windows\"] for name in window) or len(set(window)) != len(window):\n        raise AipError(\"WIRE.BAD_VALUE\")\n    if any(type(name) is not str or name not in spec[\"fields\"] for name in select) or len(set(select)) != len(select):\n        raise AipError(\"WIRE.BAD_VALUE\")\n    if limit is not None and (type(limit) is not int or not 1 <= limit <= spec[\"maxRows\"]):\n        raise AipError(\"WIRE.BAD_VALUE\")\n    query: dict[str, Any] = {{\"read\": {res:?}, \"window\": window, \"select\": select}}\n    if partition is not None:\n        if type(partition) is not dict:\n            raise AipError(\"WIRE.BAD_VALUE\")\n        partition = dict(partition)\n        if any(key not in spec[\"fields\"] or any(key not in spec[\"windows\"][name][\"partition\"] for name in window) for key in partition):\n            raise AipError(\"WIRE.BAD_VALUE\")\n        query[\"partition\"] = partition\n    if rank_at_most is not None:\n        if type(rank_at_most) is not dict:\n            raise AipError(\"WIRE.BAD_VALUE\")\n        rank_at_most = dict(rank_at_most)\n        if any(key not in window or not spec[\"windows\"][key][\"ranking\"] or type(value) is not int or not 1 <= value <= 1000 for key, value in rank_at_most.items()):\n            raise AipError(\"WIRE.BAD_VALUE\")\n        query[\"rankAtMost\"] = rank_at_most\n    if limit is not None:\n        query[\"limit\"] = limit\n    fields: dict[str, Any] = {{**{{name: spec[\"fields\"][name] for name in select}}, **{{name: spec[\"windows\"][name][\"type\"] for name in window}}}}\n    rows = client.read(query)\n    if len(rows) > (limit if limit is not None else spec[\"maxRows\"]):\n        raise AipError(\"CLIENT.PROTOCOL_ERROR\")\n{stored_projection}    return [cast({row_name}, validate_operation_output(row, fields, ID_WIRE)) for row in rows]\n",
                snake = snake(res)
            )
            .unwrap();
        }
        let mut applies = rf["exposeApply"].as_object().into_iter().flatten().filter(|(_, ex)| ex["internal"] != true).peekable();
        if applies.peek().is_some() {
            push_envelope(&mut s, &format!("{res}ApplyOk"), &format!("\"changed\": list[{res}Id], \"unchanged\": list[{res}Id]"));
            writeln!(s, "{res}ApplyResult = Union[{res}ApplyOk, WriteFailure]").unwrap();
        }
        for (action, ex) in applies {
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
                        value_type(facts, rf["fields"][name]["ty"].as_str().unwrap().trim_end_matches('?'))
                    )
                    .unwrap();
                    filters.push(class);
                }
                // `Union[...]`, not `A | B`: the annotation of a class field is evaluated by `typing.get_type_hints` on Python 3.9.
                writeln!(
                    s,
                    "\nclass {prefix}Where(TypedDict):\n    where: list[{}]",
                    if filters.is_empty() { "NoReturn".into() } else { union(&filters) }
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
                    write!(body, ", {key:?}: _generated_input_object({key})").unwrap();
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
                write!(body, ", \"input\": _generated_input_object(input)").unwrap();
            }
            // BIZ-02: `report: "all"` asks a refused bulk request to list every failed target (read with `bulk_failures(result)`).
            // Only the request type knows it; the generated helper's signature is unchanged (send it through `client.apply`).
            apply_fields.push("\"report\": NotRequired[Literal[\"all\"]]".to_string());
            writeln!(s, "\n{prefix}ApplyInput = TypedDict(\"{prefix}ApplyInput\", {{\n    {}\n}})\n", apply_fields.join(",\n    ")).unwrap();
            all_apply_inputs.push(format!("{prefix}ApplyInput"));
            writeln!(
                s,
                "\ndef apply_{}_{}(client: Client, target: {}{params}, *, {input_param}key: Optional[str] = None) -> {res}ApplyResult:\n    return cast({res}ApplyResult, client.apply({{\"apply\": \"{res}.{action}\", \"target\": _generated_input_object(target){body}}}, key=key))\n",
                snake(res),
                snake(action),
                union(&target_types)
            )
            .unwrap();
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
        if all_read_results.is_empty() { "TypedDict(\"ReadResult\", {\"rows\": list[dict[str, Any]]})".into() } else { union(&all_read_results) }
    )
    .unwrap();
    writeln!(s, "ApplyInput = {}\n", if all_apply_inputs.is_empty() { "dict[str, Any]".into() } else { union(&all_apply_inputs) }).unwrap();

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
                    "\ndef stream_{}(client: Client, input: {prefix}OperationInput) -> OperationStream[{prefix}OperationChunk, {prefix}OperationOutput]:\n    return client.stream({op_name:?}, _generated_input_object(input))\n\n\ndef astream_{}(client: Client, input: {prefix}OperationInput) -> AsyncOperationStream[{prefix}OperationChunk, {prefix}OperationOutput]:\n    return client.astream({op_name:?}, _generated_input_object(input))\n",
                    snake(op_name),
                    snake(op_name)
                ).unwrap();
            } else if op_val["kind"] == "job" {
                // Durable work is submitted with an explicit stable key; it cannot be invoked through /operation.
                writeln!(
                    s,
                    "\ndef enqueue_{0}(client: Client, input: {prefix}OperationInput, *, key: str, delay_ms: int = 0) -> JobRun:\n    return client.jobs.enqueue({op_name:?}, _generated_input_object(input), key=key, delay_ms=delay_ms)\n\n\ndef job_result_{0}(client: Client, job_id: str) -> {prefix}OperationOutput:\n    \"\"\"The output of a SUCCEEDED run of `{op_name}`, checked against this operation's output contract (a job id of another operation is refused).\"\"\"\n    return cast({prefix}OperationOutput, _generated_job_result(client, job_id, {op_name:?}, OPERATION_OUTPUTS[{op_name:?}], ID_WIRE))\n",
                    snake(op_name)
                ).unwrap();
            } else {
                writeln!(
                    s,
                    "\ndef call_{}(client: Client, input: {prefix}OperationInput) -> {prefix}OperationOutput:\n    output = client.operation({op_name:?}, _generated_input_object(input))\n    return cast({prefix}OperationOutput, validate_operation_output(output, OPERATION_OUTPUTS[{op_name:?}], ID_WIRE))\n",
                    snake(op_name)
                ).unwrap();
            }
        }
        writeln!(s, "\nOperationInput = {}", if op_inputs.is_empty() { "dict[str, Any]".into() } else { union(&op_inputs) }).unwrap();
        writeln!(s, "OperationOutput = {}\n", if op_outputs.is_empty() { "dict[str, Any]".into() } else { union(&op_outputs) }).unwrap();
    }
    assemble(s)
}

/// The module header: only the imports the body uses, so the generated file is clean under strict mypy and pyright.
fn assemble(body: String) -> String {
    let mut s = String::from(super::NORMAL_PYTHON_HEADER);
    s.push_str("from __future__ import annotations\n");
    let shim = uses(&body, "NotRequired");
    if shim {
        s.push_str("import sys\n");
    }
    let mut typing: Vec<&str> = ["Any", "Literal", "Mapping", "NewType", "NoReturn", "Optional", "TypedDict", "Union", "cast"]
        .into_iter()
        .filter(|name| uses(&body, name))
        .collect();
    if body.contains("\n@overload\n") {
        typing.push("overload");
    }
    let typing = if shim { std::iter::once("TYPE_CHECKING").chain(typing).collect::<Vec<_>>() } else { typing };
    if !typing.is_empty() {
        writeln!(s, "from typing import {}", typing.join(", ")).unwrap();
    }
    // The job types live in the SDK; they are re-exported so that `binding.JobRun` keeps working.
    let mut names =
        vec!["Client".to_string(), "JobRejection as JobRejection".to_string(), "JobRun as JobRun".to_string(), "JobState as JobState".to_string()];
    for name in [
        "AsyncOperationStream",
        "OperationStream",
        "WriteFailure",
        "_encode_request",
        "_generated_input_object",
        "_generated_job_result",
        "_generated_write_extension",
        "_validate_report_output",
        "_validate_window_output",
        "validate_operation_output",
        "validate_read_rows",
    ] {
        if uses(&body, name) {
            names.push(name.to_string());
        }
    }
    names.sort_by_key(|name| name.to_lowercase());
    writeln!(s, "from aip_sdk import {}", names.join(", ")).unwrap();
    if uses(&body, "_json") {
        s.push_str("import json as _json\n");
    }
    s.push('\n');
    if shim {
        s.push_str("# `NotRequired` is in `typing` from Python 3.11. Before that, type checkers read it from `typing_extensions` and the module needs no\n# extra package at runtime: the stand-in below keeps `NotRequired[T]` evaluable, so the keys are only checked statically there.\nif sys.version_info >= (3, 11):\n    from typing import NotRequired\nelif TYPE_CHECKING:\n    from typing_extensions import NotRequired\nelse:\n    class NotRequired:\n        def __class_getitem__(cls, item):\n            return item\n\n");
    }
    s.push_str(&body);
    s
}

/// Typed `create_<resource>` and `write_<resource>_<extension>` helpers, the Python side of the TypeScript `bundle` create and
/// `writeExtension`. They use `Client.create` and the client’s shared apply path with the generated output descriptor, so the key, the
/// lost-response recovery and the server's validation are the SDK's. A type the generator does not know becomes `Any` here.
fn push_create_and_write_helpers(s: &mut String, facts: &Value) {
    let outputs: serde_json::Map<String, Value> = super::write_extension_descriptors(facts)
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, descriptor)| (name.clone(), descriptor["output"].clone()))
        .collect();
    if !outputs.is_empty() {
        let encoded = serde_json::to_string(&Value::Object(outputs).to_string()).unwrap();
        writeln!(s, "_WRITE_EXTENSION_OUTPUTS: dict[str, dict[str, Any]] = _json.loads({encoded})\n").unwrap();
    }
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
            // One create is a one-operation atomic bundle: it answers with the bundle result (`created` lists the new row).
            writeln!(s, "{res}CreatedRow = TypedDict(\"{res}CreatedRow\", {{\"resource\": Literal[{res:?}], \"id\": {res}Id}})").unwrap();
            push_envelope(s, &format!("{res}CreateOk"), &format!("\"applied\": list[dict[str, Any]], \"created\": list[{res}CreatedRow]"));
            writeln!(s, "{res}CreateResult = Union[{res}CreateOk, WriteFailure]").unwrap();
            if let Some(conflict) = rf["exposeUpsert"]["onConflict"].as_str() {
                let transition = &rf["transitions"][conflict];
                let mut update_keys = Vec::new();
                for (declared, key, suffix, optional) in [("patch", "values", "Values", true), ("expect", "expect", "Expect", false)] {
                    if let Some(fields) = transition[declared].as_array() {
                        let body = fields
                            .iter()
                            .filter_map(Value::as_str)
                            .filter_map(|name| {
                                let py = ty(rf["fields"][name]["ty"].as_str()?);
                                Some(format!("{name:?}: {}", if optional { format!("NotRequired[{py}]") } else { py }))
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        writeln!(s, "{res}Upsert{suffix} = TypedDict(\"{res}Upsert{suffix}\", {{{body}}})").unwrap();
                        update_keys.push(format!(
                            "{key:?}: {}{res}Upsert{suffix}{}",
                            if optional { "NotRequired[" } else { "" },
                            if optional { "]" } else { "" }
                        ));
                    }
                }
                if let Some(fields) = transition["input"].as_array() {
                    let body = fields
                        .iter()
                        .filter_map(|field| Some(format!("{:?}: {}", field[0].as_str()?, ty(field[1].as_str()?))))
                        .collect::<Vec<_>>()
                        .join(", ");
                    writeln!(s, "{res}UpsertInput = TypedDict(\"{res}UpsertInput\", {{{body}}})").unwrap();
                    update_keys.push(format!("\"input\": {res}UpsertInput"));
                }
                writeln!(s, "{res}UpsertUpdate = TypedDict(\"{res}UpsertUpdate\", {{{}}})", update_keys.join(", ")).unwrap();
                push_envelope(
                    s,
                    &format!("{res}UpsertCreated"),
                    &format!("\"outcome\": Literal[\"created\"], \"id\": {res}Id, \"created\": {res}Id"),
                );
                push_envelope(
                    s,
                    &format!("{res}UpsertUpdated"),
                    &format!("\"outcome\": Literal[\"updated\"], \"id\": {res}Id, \"changed\": list[{res}Id], \"unchanged\": list[{res}Id]"),
                );
                writeln!(s, "{res}UpsertResult = Union[{res}UpsertCreated, {res}UpsertUpdated, WriteFailure]").unwrap();
                writeln!(
                    s,
                    "\ndef upsert_{}(client: Client, values: {res}CreateValues, update: Optional[{res}UpsertUpdate] = None, *, key: Optional[str] = None) -> {res}UpsertResult:\n    \"\"\"Natural-key write of `{res}`: creates the row, or applies the declared conflict transition with `update` to the visible row with the same key. `result[\"outcome\"]` is `created` or `updated`.\"\"\"\n    return cast({res}UpsertResult, client.upsert({res:?}, _generated_input_object(values), None if update is None else _generated_input_object(update), key=key))\n",
                    snake(res)
                )
                .unwrap();
            }
            writeln!(
                s,
                "\ndef create_{}(client: Client, values: {res}CreateValues, *, key: Optional[str] = None) -> {res}CreateResult:\n    \"\"\"One row of the exposed create `{res}`; the new id is `result[\"created\"][0][\"id\"]` when `result[\"ok\"]`.\"\"\"\n    return cast({res}CreateResult, client.create({res:?}, _generated_input_object(values), key=key))\n",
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
            push_envelope(s, &format!("{prefix}WriteOk"), &format!("\"output\": {prefix}WriteOutput"));
            writeln!(s, "{prefix}WriteResult = Union[{prefix}WriteOk, WriteFailure]").unwrap();
            writeln!(
                s,
                "\ndef write_{}_{}(client: Client, input: {prefix}WriteInput, *, key: Optional[str] = None) -> {prefix}WriteResult:\n    \"\"\"The write extension `{res}.{name}`. A business refusal is the failure result `WIRE.EXTENSION_REJECTED` (read it with `aip_sdk.extension_rejection`); the output of a success is `{prefix}WriteOutput`.\"\"\"\n    return cast({prefix}WriteResult, _generated_write_extension(client, \"{res}.{name}\", _generated_input_object(input), key, _WRITE_EXTENSION_OUTPUTS[\"{res}.{name}\"], ID_WIRE))\n",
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
