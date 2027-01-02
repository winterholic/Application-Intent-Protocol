//! FINAL-01: the language-independent canonical public contract model (`aip-canonical-contract/1`).
//!
//! The public fingerprint (`contract_fingerprint*`) is the SHA-256 of a generated TypeScript module. That ties the identity of a
//! contract to one code-generation representation: a different union order, a renamed helper type or a reordered declaration changes
//! the pin although no caller-visible meaning changed, and two meanings that render to the same TypeScript text (`Text` and `Email`,
//! `Int64` and `Decimal`, a create field range) share one pin. This module separates the two:
//!
//! 1. [`WireType`] parses a facts type once. The TypeScript and Python generators render their scalar mapping from it (`ts`,
//!    `python`), so both derive from one description of the wire meaning instead of two parallel `match` tables.
//! 2. [`model`] builds the canonical model: normalized JSON that says what a caller may send and what it receives. Object keys are
//!    sorted, every set-like list (filter, sort, create fields, enum values ...) is sorted, declarations are keyed by name, and every
//!    type is a structured wire type (`json` kind, encoding, nullability, range), not a language type.
//! 3. [`fingerprint`] hashes the model. It runs next to the legacy fingerprint and replaces nothing: the public value that deployed
//!    clients pin is unchanged (design decision pending, see `plan-docs/final-1.0/evidence/FINAL-01-canonical-contract.md`).
//!
//! Policy never enters the model. Row and field read policies, transition `allow`/`from`/effects, tenancy, worker access grants,
//! implementation names, queue and priority are deployment facts (the execution digest and the deployment fence), not contract.
use super::{
    compose_constant_fields, compose_sources, create_fields, create_id_output, extensions_of_kind, may_be_null, nested_traverse_depth,
    optional_create_fields, report_fields, window_shape,
};
use crate::compatibility::Scope;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use spike_v1_fixture::contract_metadata::IdWire;
use spike_v1_fixture::sema::{list_type, record_type};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: &str = "aip-canonical-contract/1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordField {
    pub name: String,
    pub optional: bool,
    pub ty: WireType,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Base {
    Text,
    Email,
    Url,
    Time,
    Date,
    Int,
    Int64,
    Float,
    Bool,
    Json,
    Decimal {
        precision: u8,
        scale: u8,
    },
    /// `Id<R>` and `Ref<R>`: both are the identity of resource `R` on the wire.
    Id {
        resource: String,
        uuid: bool,
    },
    /// `values` is `None` when the enum is not declared in the facts (invalid facts, never produced by the compiler).
    Enum {
        name: String,
        values: Option<Vec<String>>,
    },
    List {
        element: Box<WireType>,
        max: u8,
    },
    /// `descriptor` is the normalized `Record<...>` text of the facts, the identity the Python generator derives its alias from.
    Record {
        descriptor: String,
        fields: Vec<RecordField>,
    },
    /// A type string this model does not know. Rendered like the legacy generators render it, never an error.
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireType {
    pub base: Base,
    pub nullable: bool,
}

/// Parse a facts type string (`Text?`, `Decimal<10,2>`, `Id<Item>`, `List<Int,8>`, `Record<[...]>`, `Enum<Status>`).
pub fn parse(facts: &Value, ty: &str) -> WireType {
    let nullable = ty.ends_with('?');
    let base = ty.trim_end_matches('?');
    let b = if let Some(fields) = record_type(base) {
        Base::Record {
            descriptor: base.to_owned(),
            fields: fields.into_iter().map(|(name, optional, ty)| RecordField { name, optional, ty: parse(facts, &ty) }).collect(),
        }
    } else if let Some((element, max)) = list_type(base) {
        Base::List { element: Box::new(parse(facts, element)), max }
    } else if let Some(resource) = base.strip_prefix("Id<").or_else(|| base.strip_prefix("Ref<")).and_then(|x| x.strip_suffix('>')) {
        Base::Id { resource: resource.to_owned(), uuid: facts["resources"][resource]["idKind"] == "uuid" }
    } else if let Some(name) = base.strip_prefix("Enum<").and_then(|x| x.strip_suffix('>')) {
        let values = facts["enums"][name].as_array().map(|values| values.iter().filter_map(Value::as_str).map(str::to_owned).collect());
        Base::Enum { name: name.to_owned(), values }
    } else {
        match base {
            "Text" => Base::Text,
            "Email" => Base::Email,
            "Url" => Base::Url,
            "Time" => Base::Time,
            "Date" => Base::Date,
            "Int" => Base::Int,
            "Int64" => Base::Int64,
            "Float" => Base::Float,
            "Bool" => Base::Bool,
            "Json" => Base::Json,
            decimal if decimal.starts_with("Decimal<") && decimal.ends_with('>') => {
                match spike_v1_fixture::contract_metadata::decimal_type(decimal) {
                    Some((precision, scale)) => Base::Decimal { precision, scale },
                    None => Base::Other(decimal.to_owned()),
                }
            }
            other => Base::Other(other.to_owned()),
        }
    };
    WireType { base: b, nullable }
}

impl WireType {
    pub fn non_null(mut self) -> Self {
        self.nullable = false;
        self
    }

    /// The JSON value kind a caller sees or sends: the one fact both language generators must agree on.
    /// Ids depend on the resource identity and the id wire.
    pub fn json_kind(&self, wire: IdWire) -> &'static str {
        match &self.base {
            Base::Text | Base::Email | Base::Url | Base::Time | Base::Date | Base::Int64 | Base::Decimal { .. } | Base::Enum { .. } => "string",
            Base::Int => "integer",
            Base::Float => "number",
            Base::Bool => "boolean",
            Base::Json | Base::Other(_) => "any",
            Base::Id { uuid: true, .. } => "string",
            Base::Id { .. } => {
                if wire == IdWire::DecimalString {
                    "string"
                } else {
                    "integer"
                }
            }
            Base::List { .. } => "array",
            Base::Record { .. } => "object",
        }
    }

    /// Canonical wire description. Structural: nothing here is a language type.
    pub fn json(&self, wire: IdWire) -> Value {
        let mut m = Map::new();
        let mut put = |key: &str, value: Value| {
            m.insert(key.to_owned(), value);
        };
        let kind = match &self.base {
            Base::Text => "Text",
            Base::Email => "Email",
            Base::Url => "Url",
            Base::Time => "Time",
            Base::Date => "Date",
            Base::Int => "Int",
            Base::Int64 => "Int64",
            Base::Float => "Float",
            Base::Bool => "Bool",
            Base::Json => "Json",
            Base::Decimal { .. } => "Decimal",
            Base::Id { .. } => "Id",
            Base::Enum { .. } => "Enum",
            Base::List { .. } => "List",
            Base::Record { .. } => "Record",
            Base::Other(_) => "Other",
        };
        put("kind", json!(kind));
        put("json", json!(self.json_kind(wire)));
        put("nullable", json!(self.nullable));
        match &self.base {
            Base::Time => put("format", json!("rfc3339")),
            Base::Date => put("format", json!("iso-date")),
            Base::Email => put("format", json!("email")),
            Base::Url => put("format", json!("url")),
            Base::Int64 => put("encoding", json!("int64-decimal-string")),
            Base::Float => put("encoding", json!("binary64-finite")),
            Base::Decimal { precision, scale } => {
                put("encoding", json!("decimal-string"));
                put("precision", json!(precision));
                put("scale", json!(scale));
            }
            Base::Id { resource, uuid } => {
                put("resource", json!(resource));
                put("identity", json!(if *uuid { "uuid" } else { "integer" }));
                if !uuid && self.json_kind(wire) == "string" {
                    put("encoding", json!("integer-decimal-string"));
                }
            }
            Base::Enum { values, .. } => {
                let mut values = values.clone().unwrap_or_default();
                values.sort();
                put("values", json!(values));
            }
            Base::List { element, max } => {
                put("element", element.json(wire));
                put("maxItems", json!(max));
            }
            Base::Record { fields, .. } => {
                let fields: Map<String, Value> = fields
                    .iter()
                    .map(|field| {
                        let mut value = field.ty.json(wire);
                        value["optional"] = json!(field.optional);
                        (field.name.clone(), value)
                    })
                    .collect();
                put("fields", Value::Object(fields));
            }
            Base::Other(name) => put("name", json!(name)),
            _ => {}
        }
        Value::Object(m)
    }

    /// TypeScript projection. Byte-identical to the legacy `ts_type`: the public fingerprint is the hash of text built from this.
    pub fn ts(&self) -> String {
        let t = match &self.base {
            Base::Record { fields, .. } => {
                let fields = fields
                    .iter()
                    .map(|field| format!("readonly {}{}: {}", field.name, if field.optional { "?" } else { "" }, field.ty.ts()))
                    .collect::<Vec<_>>()
                    .join("; ");
                format!("{{ {fields} }}")
            }
            Base::List { element, .. } => format!("readonly ({})[]", element.ts()),
            Base::Id { resource, .. } => format!("Id<\"{resource}\">"),
            Base::Enum { values, .. } => match values {
                Some(values) => values.iter().map(|v| format!("\"{v}\"")).collect::<Vec<_>>().join(" | "),
                None => "never".into(),
            },
            Base::Text | Base::Email | Base::Url | Base::Time | Base::Date | Base::Int64 | Base::Decimal { .. } => "string".into(),
            Base::Int | Base::Float => "number".into(),
            Base::Bool => "boolean".into(),
            Base::Json => "unknown /* Json */".into(),
            Base::Other(name) => format!("unknown /* {name} */"),
        };
        if self.nullable {
            format!("{t} | null")
        } else {
            t
        }
    }

    /// Python projection, or `None` for a type this generator cannot name (unknown resource, undeclared enum, `principal` without a
    /// principal actor). Byte-identical to the legacy `try_value_type`.
    pub fn python(&self, facts: &Value) -> Option<String> {
        let t = match &self.base {
            Base::Record { descriptor, .. } => format!("__AipRecord_{}", super::fingerprint_of(descriptor)),
            Base::List { element, .. } => format!("list[{}]", element.python(facts)?),
            Base::Id { resource, .. } => {
                if resource == "principal" {
                    let principal = facts.get("actorMode").and_then(Value::as_str) == Some("principal")
                        || facts.get("actor").and_then(Value::as_str) == Some("principal");
                    if !principal {
                        return None;
                    }
                    "principalId".to_string()
                } else if facts.get("resources").and_then(Value::as_object).is_some_and(|r| r.contains_key(resource.as_str())) {
                    format!("{resource}Id")
                } else {
                    return None;
                }
            }
            Base::Enum { values, .. } => {
                format!("Literal[{}]", values.as_ref()?.iter().map(|v| Value::String(v.clone()).to_string()).collect::<Vec<_>>().join(", "))
            }
            Base::Text | Base::Email | Base::Url | Base::Time | Base::Date | Base::Int64 | Base::Decimal { .. } => "str".into(),
            Base::Int => "int".into(),
            Base::Float => "float".into(),
            Base::Bool => "bool".into(),
            // Json is an arbitrary JSON wire value, not necessarily a mapping.
            Base::Json => "object".into(),
            Base::Other(_) => return None,
        };
        Some(if self.nullable { format!("Optional[{t}]") } else { t })
    }
}

pub(crate) fn typed_with_range(ty: &WireType, wire: IdWire, range: Option<&Value>) -> Value {
    let mut value = ty.json(wire);
    if let Some([low, high]) = range.and_then(Value::as_array).map(Vec::as_slice) {
        value["range"] = json!([low, high]);
    }
    value
}

fn typed(facts: &Value, ty: &str, wire: IdWire, range: Option<&Value>) -> Value {
    typed_with_range(&parse(facts, ty), wire, range)
}

fn sorted_strings<'a>(items: impl IntoIterator<Item = &'a Value>) -> Vec<String> {
    items.into_iter().filter_map(Value::as_str).map(str::to_owned).collect::<BTreeSet<_>>().into_iter().collect()
}

fn id_type(facts: &Value, resource: &str, wire: IdWire) -> Value {
    parse(facts, &format!("Id<{resource}>")).json(wire)
}

/// `[name, type, range]` triples of an operation or extension side, keyed by name (the wire is a JSON object, key order is meaningless).
pub(crate) fn side(facts: &Value, fields: &Value, wire: IdWire) -> Value {
    Value::Object(
        fields
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|field| Some((field[0].as_str()?.to_owned(), typed(facts, field[1].as_str()?, wire, Some(&field[2])))))
            .collect(),
    )
}

fn field_set(facts: &Value, rf: &Value, names: &Value, wire: IdWire) -> Value {
    Value::Object(
        names
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|name| {
                let field = &rf["fields"][name];
                (name.to_owned(), typed(facts, field["ty"].as_str().unwrap_or("Other"), wire, Some(&field["range"])))
            })
            .collect(),
    )
}

fn read_section(facts: &Value, rf: &Value, wire: IdWire, definitions: bool) -> Option<Value> {
    let ex = &rf["exposeRead"];
    if !ex.is_object() {
        return None;
    }
    let mut fields = Map::new();
    for (name, kind) in ex["select"].as_object().into_iter().flatten() {
        let (ty, redacted) = if kind == "aggregate" {
            let aggregate = &rf["aggregates"][name.as_str()];
            (
                aggregate["ty"].as_str().unwrap_or("Other"),
                facts["accesses"][aggregate["sourceAccess"]["ref"].as_str().unwrap_or("")]["kind"] == "guard",
            )
        } else {
            (rf["fields"][name.as_str()]["ty"].as_str().unwrap_or("Other"), kind.as_str().is_some_and(may_be_null))
        };
        let mut wire_type = parse(facts, ty);
        wire_type.nullable |= redacted;
        fields.insert(name.clone(), wire_type.json(wire));
    }
    let filter = sorted_strings(ex["filter"].as_array().into_iter().flatten().chain(ex["relationFilter"].as_array().into_iter().flatten()));
    let sort = sorted_strings(ex["sort"].as_array().into_iter().flatten().chain(ex["relationSort"].as_array().into_iter().flatten()));
    // The value type a filter accepts comes from the field (or aggregate) type, regardless of whether the field is selectable.
    let mut filter_values = Map::new();
    for key in ex["filter"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if let Some(name) = key.split('.').next() {
            let ty = rf["fields"][name]["ty"].as_str().or_else(|| rf["aggregates"][name]["ty"].as_str());
            if let Some(ty) = ty {
                filter_values.insert(name.to_owned(), parse(facts, ty).non_null().json(wire));
            }
        }
    }
    for (path, ty) in ex["relationFields"].as_object().into_iter().flatten() {
        let filtered = ex["relationFilter"]
            .as_array()
            .is_some_and(|v| v.iter().any(|f| f.as_str().and_then(|s| s.rsplit_once('.')).is_some_and(|(prefix, _)| prefix == path)));
        if let (true, Some(ty)) = (filtered, ty.as_str()) {
            filter_values.insert(path.clone(), parse(facts, ty).non_null().json(wire));
        }
    }
    let relation = |key: &str| -> Value {
        Value::Object(
            ex[key]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, edge)| {
                    let mut entry = json!({"target":edge["target"],"select":sorted_strings(edge["select"].as_array().into_iter().flatten())});
                    if key == "traverseMany" {
                        entry["maxLimit"] = edge["limit"].clone();
                    }
                    (name.clone(), entry)
                })
                .collect(),
        )
    };
    let mut entry = json!({
        "root": ex["rootQueryable"].as_bool().unwrap_or(false),
        "fields": fields,
        "filter": filter,
        "filterValues": filter_values,
        "sort": sort,
        "maxRows": ex["budget"]["rows"].as_i64().unwrap_or(0),
        "traverse": relation("traverse"),
    });
    if ex["traverseMany"].as_object().is_some_and(|m| !m.is_empty()) {
        entry["traverseMany"] = relation("traverseMany");
    }
    if let Some(depth) = nested_traverse_depth(facts, ex) {
        entry["traverseDepth"] = json!(depth);
    }
    if let Some(max) = ex["budget"]["maxOffset"].as_i64() {
        entry["maxOffset"] = json!(max);
    }
    if ex["budget"]["cursor"] == true {
        entry["cursor"] = json!(true);
    }
    if ex["budget"]["nullableCursor"] == true {
        entry["nullableCursor"] = json!(true);
        if let Some(sorts) = ex["relationSort"].as_array().filter(|v| !v.is_empty()) {
            let cursor: Map<String, Value> = sorts
                .iter()
                .filter_map(Value::as_str)
                .filter_map(|path| Some((path.to_owned(), parse(facts, ex["relationFields"][path].as_str()?).non_null().json(wire))))
                .collect();
            entry["relationCursorFields"] = Value::Object(cursor);
        }
    }
    if ex["budget"]["booleanFilter"] == true {
        entry["treeFilter"] = json!(sorted_strings(ex["treeFilter"].as_array().into_iter().flatten()));
    }
    if let Some(report) = report_fields(rf) {
        let mut value = json!({"fields": report.iter().map(|(name, ty)| (name.clone(), parse(facts, ty).json(wire))).collect::<Map<_, _>>()});
        if definitions {
            // How a report is computed decides the numbers a caller receives, so it is part of the contract identity (not of the
            // privacy-projected public catalog).
            value["definition"] = ex["report"].clone();
        }
        if ex["report"]["filter"].is_array() {
            value["filter"] = ex["report"]["filter"].clone();
        }
        entry["report"] = value;
    }
    if let Some(shape) = window_shape(rf) {
        let windows: Map<String, Value> = shape
            .windows
            .iter()
            .map(|w| {
                let mut partition = w.partition.clone();
                partition.sort();
                (w.name.clone(), json!({"ranking":w.ranking,"partition":partition,"type":parse(facts, &w.ty).json(wire)}))
            })
            .collect();
        let plain: Map<String, Value> = shape.fields.iter().map(|(name, ty)| (name.clone(), parse(facts, ty).json(wire))).collect();
        let mut value = json!({"fields":plain,"windows":windows});
        if definitions {
            value["definition"] = ex["windows"].clone();
        }
        entry["window"] = value;
    }
    Some(entry)
}

fn apply_section(facts: &Value, rf: &Value, resource: &str, wire: IdWire) -> Option<Value> {
    let mut applies = Map::new();
    for (action, ex) in rf["exposeApply"].as_object().into_iter().flatten().filter(|(_, ex)| ex["internal"] != true) {
        let transition = &rf["transitions"][action.as_str()];
        let targets = sorted_strings(ex["target"].as_array().into_iter().flatten());
        let mut entry = json!({
            "idInput": id_type(facts, resource, wire),
            "idOutput": id_type(facts, resource, wire),
            "targets": targets,
            "maxRows": ex["bulkMaxRows"].as_i64().unwrap_or(1),
        });
        for key in ["patch", "expect"] {
            if transition[key].is_array() {
                entry[key] = field_set(facts, rf, &transition[key], wire);
            }
        }
        if let Some(fields) = transition["input"].as_array() {
            entry["input"] = side(facts, &Value::Array(fields.clone()), wire);
        }
        if targets.iter().any(|t| t == "where") {
            let names: BTreeSet<&str> =
                rf["exposeRead"]["filter"].as_array().into_iter().flatten().filter_map(|x| x.as_str()?.strip_suffix(".eq")).collect();
            let mut values = Map::new();
            for name in names {
                let ty = rf["fields"][name]["ty"].as_str().unwrap_or("Other").trim_end_matches('?');
                let supported = spike_v1_fixture::contract_metadata::scalar_supported(ty)
                    || (wire != IdWire::Legacy && (ty.starts_with("Id<") || ty.starts_with("Ref<")));
                let mut value = parse(facts, ty).json(wire);
                value["filterable"] = json!(supported);
                values.insert(name.to_owned(), value);
            }
            entry["whereFields"] = Value::Object(values);
        }
        if let Some(errors) = crate::refusal_sidecar::contract_errors(facts, &transition["requires"]) {
            entry["errors"] = errors;
        }
        applies.insert(action.clone(), entry);
    }
    (!applies.is_empty()).then_some(Value::Object(applies))
}

fn create_fields_json(facts: &Value, rf: &Value, allowed: &[String], wire: IdWire) -> Value {
    let optional: BTreeSet<String> = optional_create_fields(rf, allowed).into_iter().collect();
    Value::Object(
        allowed
            .iter()
            .map(|name| {
                let field = &rf["fields"][name.as_str()];
                let ty = field["ty"].as_str().unwrap_or("Other");
                let mut value = typed(facts, ty, wire, Some(&field["range"]));
                value["optional"] = json!(optional.contains(name));
                // Frozen default binding represents Time/Url as `never`. The existing opt-in local write sidecar
                // uses the broader already-supported ordinary runtime values without changing this canonical model.
                value["acceptsValue"] = json!(!matches!(parse(facts, ty).base, Base::Time | Base::Url));
                (name.clone(), value)
            })
            .collect(),
    )
}

fn create_section(facts: &Value, resource: &str, rf: &Value, wire: IdWire) -> Option<Value> {
    if !rf["exposeCreate"].is_object() {
        return None;
    }
    let allowed = create_fields(rf);
    Some(json!({
        "idOutput": if create_id_output(rf, resource) == "null" { Value::Null } else { id_type(facts, resource, wire) },
        "fields": create_fields_json(facts, rf, &allowed, wire),
    }))
}

fn compose_section(facts: &Value, resource: &str, rf: &Value, wire: IdWire) -> Option<Value> {
    let cp = &rf["exposeCompose"];
    if !cp.is_object() {
        return None;
    }
    let mut creates = Map::new();
    for (target, decl) in cp["creates"].as_object().into_iter().flatten() {
        let target_rf = &facts["resources"][target.as_str()];
        let allowed = create_fields(target_rf);
        let sources: Map<String, Value> = compose_sources(decl).into_iter().map(|(path, ty)| (path, parse(facts, ty).json(wire))).collect();
        let mut constants = compose_constant_fields(target_rf, &allowed);
        constants.sort();
        creates.insert(
            target.clone(),
            json!({
                "idOutput": if create_id_output(target_rf, target) == "null" { Value::Null } else { id_type(facts, target, wire) },
                "fields": create_fields_json(facts, target_rf, &allowed, wire),
                "sources": sources,
                "constants": constants,
            }),
        );
    }
    let mut section = json!({
        "idInput": id_type(facts, resource, wire),
        "idOutput": id_type(facts, resource, wire),
        "maxRows": cp["bulkMaxRows"].as_i64().unwrap_or(1),
        "transitions": sorted_strings(cp["transitions"].as_array().into_iter().flatten()),
        "self": !cp["selfRow"].is_null(),
        "creates": creates,
    });
    if cp["patchTransitions"].is_object() {
        section["patchTransitions"] = super::compose_patch_descriptors(facts, rf, wire);
    }
    Some(section)
}

fn extension_section(facts: &Value, wire: IdWire, kind: &str, effect: &str) -> BTreeMap<String, Map<String, Value>> {
    let mut by_resource: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    for (full, extension) in extensions_of_kind(facts, kind, effect) {
        let Some((resource, name)) = full.split_once('.') else { continue };
        by_resource
            .entry(resource.to_owned())
            .or_default()
            .insert(name.to_owned(), json!({"input":side(facts, &extension["input"], wire),"output":side(facts, &extension["output"], wire)}));
    }
    by_resource
}

fn operations_section(facts: &Value, wire: IdWire) -> Value {
    let mut operations = Map::new();
    for (name, operation) in facts["operations"].as_object().into_iter().flatten() {
        let lifetime = match operation["kind"].as_str() {
            Some("job") => "durable",
            Some("stream") => "stream",
            _ => "sync",
        };
        let mut entry = json!({
            "lifetime": lifetime,
            "effect": operation["effect"],
            "deadlineMs": operation["deadlineMs"],
            "input": side(facts, &operation["input"], wire),
            "output": side(facts, &operation["output"], wire),
        });
        if lifetime == "stream" {
            entry["chunk"] = side(facts, &operation["chunk"], wire);
            entry["maxChunks"] = operation["maxChunks"].clone();
            entry["maxBytes"] = operation["maxBytes"].clone();
        }
        // The caller sends signals to a durable workflow, so their names and payload types are contract. The step graph is not.
        let signals: Map<String, Value> = operation["workflow"]["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|step| Some((step["wait"]["signal"].as_str()?.to_owned(), json!({"payload":side(facts, &step["payload"], wire)}))))
            .collect();
        if !signals.is_empty() {
            entry["signals"] = Value::Object(signals);
        }
        if let Some(errors) = crate::refusal_sidecar::contract_errors(facts, &operation["requires"]) {
            entry["errors"] = errors;
        }
        operations.insert(name.clone(), entry);
    }
    Value::Object(operations)
}

/// The canonical contract model of a definition for one deployment scope and id wire.
pub fn model(facts: &Value, wire: IdWire, scope: Scope) -> Value {
    let definitions = scope != Scope::Apply;
    let read_extensions = if scope == Scope::Apply { BTreeMap::new() } else { extension_section(facts, wire, "read", "none") };
    let write_extensions = if scope == Scope::AllExtensions { extension_section(facts, wire, "write", "db") } else { BTreeMap::new() };
    let mut resources = Map::new();
    for (resource, rf) in facts["resources"].as_object().into_iter().flatten() {
        let mut entry = Map::new();
        if let Some(read) = read_section(facts, rf, wire, definitions) {
            entry.insert("read".into(), read);
        }
        if let Some(apply) = apply_section(facts, rf, resource, wire) {
            entry.insert("apply".into(), apply);
        }
        if let Some(create) = create_section(facts, resource, rf, wire) {
            entry.insert("create".into(), create);
        }
        if let Some(compose) = compose_section(facts, resource, rf, wire) {
            entry.insert("compose".into(), compose);
        }
        if let Some(on_conflict) = rf["exposeUpsert"]["onConflict"].as_str() {
            entry.insert(
                "upsert".into(),
                json!({"key":sorted_strings(rf["exposeUpsert"]["key"].as_array().into_iter().flatten()),"onConflict":on_conflict}),
            );
        }
        if scope != Scope::Apply {
            let aggregates: Map<String, Value> = rf["exposeAggregates"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter_map(|name| Some((name.to_owned(), json!({"type":parse(facts, rf["aggregates"][name]["ty"].as_str()?).json(wire)}))))
                .collect();
            if !aggregates.is_empty() {
                entry.insert("aggregates".into(), Value::Object(aggregates));
            }
        }
        if let Some(items) = read_extensions.get(resource) {
            entry.insert("readExtensions".into(), Value::Object(items.clone()));
        }
        if let Some(items) = write_extensions.get(resource) {
            entry.insert("writeExtensions".into(), Value::Object(items.clone()));
        }
        if !entry.is_empty() {
            resources.insert(resource.clone(), Value::Object(entry));
        }
    }
    let mut model = json!({"version":VERSION,"scope":scope.label(),"idWire":wire.label(),"resources":resources});
    if scope != Scope::Apply {
        let operations = operations_section(facts, wire);
        if operations.as_object().is_some_and(|o| !o.is_empty()) {
            model["operations"] = operations;
        }
    }
    canonicalize(&model)
}

/// Recursively rebuild every object with sorted keys. Arrays keep their order: a list that is a set was sorted where it was built.
pub fn canonicalize(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            Value::Object(keys.into_iter().map(|key| (key.clone(), canonicalize(&map[key]))).collect())
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize).collect()),
        other => other.clone(),
    }
}

/// Compact JSON with sorted keys and no insignificant whitespace.
pub fn canonical_string(value: &Value) -> String {
    serde_json::to_string(&canonicalize(value)).expect("a JSON value always serializes")
}

/// SHA-256 of the domain tag, a newline and the canonical JSON text. Lowercase hex, the same shape as the legacy fingerprint.
pub fn fingerprint_of_model(model: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(VERSION.as_bytes());
    hasher.update(b"\n");
    hasher.update(canonical_string(model).as_bytes());
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn fingerprint(facts: &Value, wire: IdWire, scope: Scope) -> String {
    fingerprint_of_model(&model(facts, wire, scope))
}

const MAX_CHANGES: usize = 200;

fn walk_changes(path: &str, before: &Value, after: &Value, out: &mut Vec<Value>) {
    if out.len() >= MAX_CHANGES || before == after {
        return;
    }
    match (before, after) {
        (Value::Object(b), Value::Object(a)) => {
            let keys: BTreeSet<&String> = b.keys().chain(a.keys()).collect();
            for key in keys {
                let child = if path.is_empty() { key.to_string() } else { format!("{path}.{key}") };
                match (b.get(key), a.get(key)) {
                    (Some(x), Some(y)) => walk_changes(&child, x, y, out),
                    (Some(_), None) => out.push(json!({"path":child,"change":"removed"})),
                    (None, Some(_)) => out.push(json!({"path":child,"change":"added"})),
                    (None, None) => {}
                }
            }
        }
        _ => out.push(json!({"path":path,"change":"changed"})),
    }
}

/// Where two canonical models differ, as dotted paths (at most 200). An empty list means the same contract meaning.
pub fn changes(before: &Value, after: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    walk_changes("", before, after, &mut out);
    out
}

/// Compare the legacy and canonical identity of two definitions. `agreement` says whether the two pins agree on "same or different":
/// - `identical`: neither changed.
/// - `both-changed`: the meaning changed and the legacy pin noticed.
/// - `legacy-only`: the legacy pin changed with no change of canonical meaning (a code-generation or implementation detail moved).
/// - `canonical-only`: the canonical meaning changed but the legacy pin stayed the same (a blind spot of the TypeScript-text pin).
pub fn compare(before: &Value, after: &Value, wire: IdWire, scope: Scope) -> Value {
    let (legacy_before, legacy_after) = (scope.fingerprint(before, wire), scope.fingerprint(after, wire));
    let (model_before, model_after) = (model(before, wire, scope), model(after, wire, scope));
    let (canonical_before, canonical_after) = (fingerprint_of_model(&model_before), fingerprint_of_model(&model_after));
    let (legacy_changed, canonical_changed) = (legacy_before != legacy_after, canonical_before != canonical_after);
    let agreement = match (legacy_changed, canonical_changed) {
        (false, false) => "identical",
        (true, true) => "both-changed",
        (true, false) => "legacy-only",
        (false, true) => "canonical-only",
    };
    json!({
        "version": VERSION,
        "scope": scope.label(),
        "idWire": wire.label(),
        "legacy": {"before":legacy_before,"after":legacy_after,"changed":legacy_changed},
        "canonical": {"before":canonical_before,"after":canonical_after,"changed":canonical_changed},
        "agreement": agreement,
        "changes": changes(&model_before, &model_after),
    })
}

/// The canonical fingerprint of the same scope as a served legacy fingerprint (`/capabilities.contractFingerprint`).
/// A server pins one of three scopes depending on how it was started; the legacy value tells which. `None` when the value
/// matches no scope (a malformed or foreign pin), in which case nothing is reported.
pub fn fingerprint_of_served(facts: &Value, wire: IdWire, served_legacy: &str) -> Option<String> {
    [Scope::Apply, Scope::Extensions, Scope::AllExtensions]
        .into_iter()
        .find(|scope| scope.fingerprint(facts, wire) == served_legacy)
        .map(|scope| fingerprint(facts, wire, scope))
}
