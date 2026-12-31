//! V1 typed facts → TS 공개 계약. 기존 읽기 산출물과 V14 쓰기 후보를 분리하고 내부 정책 식은 내보내지 않는다.
use serde_json::Value;
use sha2::{Digest, Sha256};
use spike_v1_fixture::contract_metadata::IdWire;
use std::fmt::Write;
pub mod aggregate_requests;
pub mod aggregate_sidecar;
pub mod write_sidecar;
pub mod canonical;
pub mod compatibility;
pub mod compatibility_manifest;
pub mod public_catalog;
mod python;
pub use python::contract_module_python;

pub fn contract_ts_with_apply(facts: &Value, wire: IdWire) -> String {
    let mut s = contract_ts_with_wire(facts, wire);
    s.push_str("\nexport const applyContractVersion = \"typed-apply-v14\";\nexport interface ApplyContract {\n");
    for (res, rf) in facts["resources"].as_object().unwrap() {
        for (action, ex) in rf["exposeApply"].as_object().into_iter().flatten().filter(|(_, ex)| ex["internal"] != true) {
            writeln!(s, "  \"{res}.{action}\": {{").unwrap();
            let input = if wire == IdWire::Legacy { "string".into() } else { format!("Id<\"{res}\">") };
            writeln!(s, "    idInput: {input};\n    idOutput: Id<\"{res}\">;").unwrap();
            for (declared, key, optional) in [("patch", "values", "?"), ("expect", "expect", "")] {
                if let Some(names) = rf["transitions"][action][declared].as_array() {
                    writeln!(s, "    {key}: {{").unwrap();
                    for name in names.iter().filter_map(Value::as_str) {
                        let ty = rf["fields"][name]["ty"].as_str().unwrap();
                        writeln!(s, "      {name}{optional}: {};", ts_type(facts, ty)).unwrap();
                    }
                    s.push_str("    };\n");
                }
            }
            // 증감량으로 넘기는 값. 선언한 전이에만 나오므로 input이 없는 정의의 계약 지문은 그대로다.
            if let Some(fields) = rf["transitions"][action]["input"].as_array() {
                s.push_str("    input: {\n");
                for field in fields {
                    let (name, ty) = (field[0].as_str().unwrap(), field[1].as_str().unwrap());
                    let range = match field[2].as_array().map(|r| (r[0].as_i64(), r[1].as_i64())) {
                        Some((Some(lo), Some(hi))) => format!(" /** {lo}..{hi} */"),
                        _ => String::new(),
                    };
                    writeln!(s, "      {name}: {};{range}", ts_type(facts, ty)).unwrap();
                }
                s.push_str("    };\n");
            }
            let mut targets: Vec<_> = ex["target"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            targets.sort();
            targets.dedup();
            writeln!(s, "    targets: {};", targets.iter().map(|x| format!("\"{x}\"")).collect::<Vec<_>>().join(" | ")).unwrap();
            writeln!(s, "    maxRows: {};\n    where: {{", ex["bulkMaxRows"].as_i64().unwrap_or(1)).unwrap();
            if targets.contains(&"where") {
                let fields: std::collections::BTreeSet<_> =
                    rf["exposeRead"]["filter"].as_array().into_iter().flatten().filter_map(|x| x.as_str()?.strip_suffix(".eq")).collect();
                for field in fields {
                    let ty = rf["fields"][field]["ty"].as_str().unwrap().trim_end_matches('?');
                    let supported = spike_v1_fixture::contract_metadata::scalar_supported(ty)
                        || (wire != IdWire::Legacy && (ty.starts_with("Id<") || ty.starts_with("Ref<")));
                    let value_type = if supported { ts_type(facts, ty) } else { "never".into() };
                    writeln!(s, "      {field}: {value_type};").unwrap();
                }
            }
            s.push_str("    };\n  };\n");
        }
    }
    s.push_str("}\n");
    let inputs = apply_input_descriptors(facts);
    if inputs.as_object().is_some_and(|items| !items.is_empty()) {
        writeln!(s, "export const applyInputDescriptors = {} as const;", inputs).unwrap();
    }
    push_write_contract(&mut s, facts, wire);
    s
}

/// The generated TypeScript apply input projection, also used by offline author tools.
/// Internal actions and implementation/policy expressions are never included.
pub fn apply_input_descriptors(facts: &Value) -> Value {
    let mut inputs = serde_json::Map::new();
    for (res, rf) in facts["resources"].as_object().unwrap() {
        for (action, _) in rf["exposeApply"].as_object().into_iter().flatten().filter(|(_, ex)| ex["internal"] != true) {
            let mut descriptor = serde_json::Map::new();
            for key in ["patch", "expect"] {
                if let Some(names) = rf["transitions"][action][key].as_array() {
                    let fields: serde_json::Map<String, Value> = names
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|name| {
                            let field = &rf["fields"][name];
                            (name.into(), serde_json::json!({"ty":field["ty"],"range":field["range"]}))
                        })
                        .collect();
                    descriptor.insert(key.into(), Value::Object(fields));
                }
            }
            if let Some(fields) = rf["transitions"][action]["input"].as_array() {
                let fields: serde_json::Map<String, Value> = fields
                    .iter()
                    .map(|field| (field[0].as_str().unwrap().to_string(), serde_json::json!({"ty":field[1],"range":field[2]})))
                    .collect();
                descriptor.insert("input".into(), Value::Object(fields));
            }
            if !descriptor.is_empty() {
                inputs.insert(format!("{res}.{action}"), Value::Object(descriptor));
            }
        }
    }
    Value::Object(inputs)
}

/// 생성 binding 타입에 덧붙이는 create·compose 계약. 둘 다 없으면 빈 문자열이라 기존 모듈 글자가 그대로다.
fn write_binding(facts: &Value) -> (&'static str, String) {
    let resources = facts["resources"].as_object();
    let any = |key: &str| resources.is_some_and(|r| r.values().any(|rf| !rf[key].is_null()));
    let (creates, composes) = (any("exposeCreate"), any("exposeCompose"));
    if !creates && !composes {
        return ("", String::new());
    }
    (
        ", WriteBinding",
        format!(" & WriteBinding<{}, {}>", if creates { "CreateContract" } else { "{}" }, if composes { "ComposeContract" } else { "{}" }),
    )
}

/// 호출자 값 하나의 TS 타입. 정의 Id·참조는 wire를 따르고 create가 받지 못하는 타입(Time·Url)은 `never`다.
fn create_value_type(facts: &Value, ty: &str, wire: IdWire) -> String {
    let nullable = ty.ends_with('?');
    let base = ty.trim_end_matches('?');
    let t = if let Some(target) = base.strip_prefix("Ref<").or_else(|| base.strip_prefix("Id<")).and_then(|x| x.strip_suffix('>')) {
        if wire == IdWire::Legacy {
            "string".to_string()
        } else {
            format!("Id<\"{target}\">")
        }
    } else if matches!(base, "Time" | "Url") {
        "never".to_string()
    } else {
        ts_type(facts, base)
    };
    if nullable && t != "never" {
        format!("{t} | null")
    } else {
        t
    }
}

// Shared member selection for the generated Create/Compose types and local
// catalog. Keep declaration order because the binding bytes are fingerprinted.
fn create_fields(rf: &Value) -> Vec<String> {
    rf["exposeCreate"]["fields"].as_array().into_iter().flatten().filter_map(|value| value.as_str().map(str::to_owned)).collect()
}

fn optional_create_fields(rf: &Value, allowed: &[String]) -> Vec<String> {
    allowed.iter().filter(|field| rf["fields"][field.as_str()]["ty"].as_str().unwrap().ends_with('?')).cloned().collect()
}

fn compose_constant_fields(rf: &Value, allowed: &[String]) -> Vec<String> {
    allowed
        .iter()
        .filter(|field| {
            let ty = rf["fields"][field.as_str()]["ty"].as_str().unwrap();
            !(ty.starts_with("Ref<") || ty.starts_with("Id<"))
        })
        .cloned()
        .collect()
}

fn compose_sources(decl: &Value) -> Vec<(String, &str)> {
    decl["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|source| {
            let path = source["path"]["segs"].as_array()?.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(".");
            Some((path, source["ty"].as_str()?))
        })
        .collect()
}

fn create_id_output(rf: &Value, resource: &str) -> String {
    if rf["fields"].get("id").is_some() {
        format!("Id<\"{resource}\">")
    } else {
        "null".to_owned()
    }
}

fn write_field_descriptors(facts: &Value, rf: &Value, allowed: &[String], wire: IdWire) -> Value {
    Value::Object(
        allowed
            .iter()
            .map(|name| {
                let field = &rf["fields"][name.as_str()];
                let ty = field["ty"].as_str().unwrap();
                (name.clone(), serde_json::json!({"ty":ty,"tsType":create_value_type(facts, ty, wire)}))
            })
            .collect(),
    )
}

/// Local author projection of the generated create type, not a runtime grant.
pub fn create_contract_descriptors(facts: &Value, wire: IdWire) -> Value {
    let mut items = serde_json::Map::new();
    for (resource, rf) in facts["resources"].as_object().into_iter().flatten() {
        if rf["exposeCreate"].is_null() {
            continue;
        }
        let allowed = create_fields(rf);
        items.insert(
            resource.clone(),
            serde_json::json!({
                "idOutput":create_id_output(rf, resource),
                "fields":write_field_descriptors(facts, rf, &allowed, wire),
                "optional":optional_create_fields(rf, &allowed)
            }),
        );
    }
    Value::Object(items)
}

/// Local author projection of the generated compose type. No policy expressions.
pub fn compose_contract_descriptors(facts: &Value, wire: IdWire) -> Value {
    let mut items = serde_json::Map::new();
    let resources = &facts["resources"];
    for (resource, rf) in resources.as_object().into_iter().flatten() {
        let cp = &rf["exposeCompose"];
        if cp.is_null() {
            continue;
        }
        let mut creates = serde_json::Map::new();
        for (target, decl) in cp["creates"].as_object().into_iter().flatten() {
            let target_rf = &resources[target.as_str()];
            let allowed = create_fields(target_rf);
            let sources: serde_json::Map<String, Value> = compose_sources(decl)
                .into_iter()
                .map(|(path, ty)| (path, serde_json::json!({"ty":ty,"tsType":create_value_type(facts, ty, wire)})))
                .collect();
            creates.insert(
                target.clone(),
                serde_json::json!({
                    "idOutput":create_id_output(target_rf, target),
                    "fields":write_field_descriptors(facts, target_rf, &allowed, wire),
                    "optional":optional_create_fields(target_rf, &allowed),
                    "sources":sources,
                    "constants":compose_constant_fields(target_rf, &allowed)
                }),
            );
        }
        let input = if wire == IdWire::Legacy { "string".to_owned() } else { format!("Id<\"{resource}\">") };
        items.insert(
            resource.clone(),
            serde_json::json!({
                "idInput":input,"idOutput":format!("Id<\"{resource}\">"),
                "maxRows":cp["bulkMaxRows"].as_i64().unwrap_or(1),
                "transitions":cp["transitions"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>(),
                "self":!cp["selfRow"].is_null(),"creates":creates
            }),
        );
    }
    Value::Object(items)
}

fn union_of(items: impl IntoIterator<Item = String>) -> String {
    let items: Vec<String> = items.into_iter().map(|x| format!("\"{x}\"")).collect();
    if items.is_empty() {
        "never".into()
    } else {
        items.join(" | ")
    }
}

/// 공개 create(`expose create`)와 compose(`expose compose`)의 타입. 둘 다 없으면 아무것도 내보내지 않아 기존 계약 지문이 그대로다.
fn push_write_contract(s: &mut String, facts: &Value, wire: IdWire) {
    let resources = facts["resources"].as_object().unwrap();
    let creates: Vec<_> = resources.iter().filter(|(_, rf)| !rf["exposeCreate"].is_null()).collect();
    let composes: Vec<_> = resources.iter().filter(|(_, rf)| !rf["exposeCompose"].is_null()).collect();
    if creates.is_empty() && composes.is_empty() {
        return;
    }
    use spike_v1_fixture::contract_metadata::write_limits::{BUNDLE_MAX_OPS, BUNDLE_MAX_ROWS, COMPOSE_MAX_STEPS};
    writeln!(s, "\nexport const bundleLimits = {{ maxOps: {BUNDLE_MAX_OPS}, maxRows: {BUNDLE_MAX_ROWS}, maxSteps: {COMPOSE_MAX_STEPS} }} as const;")
        .unwrap();
    // 이 resource가 호출자에게 돌려줄 수 있는 id 타입. `id` 열이 없는 비공개 관계 테이블은 null이다.
    let id_out = |res: &str| create_id_output(&resources[res], res);
    let fields_of = |res: &str, names: &[String]| -> String {
        names
            .iter()
            .map(|f| format!("{f}: {};", create_value_type(facts, resources[res]["fields"][f.as_str()]["ty"].as_str().unwrap(), wire)))
            .collect::<Vec<_>>()
            .join(" ")
    };
    if !creates.is_empty() {
        s.push_str("export interface CreateContract {\n");
        for (res, rf) in &creates {
            let allowed = create_fields(rf);
            // 비워 둘 수 있는 것은 null을 받는 필드뿐이다. 필수 필드를 빼면 서버가 BAD_VALUE로 거절한다.
            let optional = optional_create_fields(rf, &allowed);
            // Only a resource that declares `expose upsert` carries the member, so other contracts keep their exact text.
            let upsert = rf["exposeUpsert"]["onConflict"]
                .as_str()
                .map(|transition| format!("; upsert: {{ onConflict: \"{res}.{transition}\" }}"))
                .unwrap_or_default();
            writeln!(
                s,
                "  \"{res}\": {{ idOutput: {}; fields: {{ {} }}; optional: {}{upsert} }};",
                id_out(res),
                fields_of(res, &allowed),
                union_of(optional)
            )
            .unwrap();
        }
        s.push_str("}\n");
    }
    if !composes.is_empty() {
        s.push_str("export interface ComposeContract {\n");
        for (res, rf) in &composes {
            let cp = &rf["exposeCompose"];
            let transitions = union_of(cp["transitions"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)));
            let input = if wire == IdWire::Legacy { "string".into() } else { format!("Id<\"{res}\">") };
            let mut creates_ts = vec![];
            for (target, decl) in cp["creates"].as_object().into_iter().flatten() {
                let allowed = create_fields(&resources[target.as_str()]);
                // 값 출처는 서버가 선언한 대상 행 경로뿐이다. 타입은 그 경로의 필드 타입이다.
                let sources: Vec<String> =
                    compose_sources(decl).into_iter().map(|(path, ty)| format!("\"{path}\": {};", create_value_type(facts, ty, wire))).collect();
                // 참조 필드는 상수를 받지 않는다(서버가 VALUE_SOURCE_NOT_ALLOWED로 거절한다).
                let constants = compose_constant_fields(&resources[target.as_str()], &allowed);
                let optional = optional_create_fields(&resources[target.as_str()], &allowed);
                creates_ts.push(format!(
                    "\"{target}\": {{ idOutput: {}; fields: {{ {} }}; optional: {}; sources: {{ {} }}; constants: {} }}",
                    id_out(target),
                    fields_of(target, &allowed),
                    union_of(optional),
                    sources.join(" "),
                    union_of(constants)
                ));
            }
            let self_row = !cp["selfRow"].is_null();
            writeln!(
                s,
                "  \"{res}\": {{ idInput: {input}; idOutput: Id<\"{res}\">; maxRows: {}; transitions: {transitions}; self: {self_row}; creates: {{ {} }} }};",
                cp["bulkMaxRows"].as_i64().unwrap_or(1),
                creates_ts.join("; ")
            )
            .unwrap();
        }
        s.push_str("}\n");
    }
}

pub fn contract_fingerprint_with_apply(facts: &Value, wire: IdWire) -> String {
    fingerprint_of(&contract_ts_with_apply(facts, wire))
}

// Runtime ID validation must use the same resource identity kinds as the
// generated Id<R> type, independently of the binding's extension scope.
// Keep non-UUID binding bytes and all contract fingerprints unchanged.
fn binding_identity_fields(facts: &Value) -> String {
    let resources = facts["resources"].as_object().unwrap();
    if !resources.values().any(|resource| resource["idKind"] == "uuid") {
        return String::new();
    }
    let kinds: serde_json::Map<String, Value> =
        resources.keys().map(|name| (name.clone(), serde_json::json!(spike_v1_fixture::contract_metadata::identity_kind(facts, name)))).collect();
    format!("identityKinds: {}, ", serde_json::to_string(&kinds).unwrap())
}

pub fn contract_module_with_apply(facts: &Value, binding_import: &str, wire: IdWire) -> String {
    let identity = binding_identity_fields(facts);
    let mut module = contract_ts_with_apply(facts, wire);
    let fingerprint = fingerprint_of(&module);
    let import = serde_json::to_string(binding_import).expect("문자열 직렬화는 실패하지 않음");
    let (import_more, suffix) = write_binding(facts);
    writeln!(module, "\nimport type {{ ApplyBinding{import_more} }} from {import};").unwrap();
    writeln!(module, "export const contractFingerprint = \"{fingerprint}\";").unwrap();
    writeln!(
        module,
        "export const contract: ApplyBinding<Contract, ApplyContract>{suffix} = {{ {identity}fingerprint: \"{fingerprint}\", idWire: \"{}\" }};",
        wire.label()
    )
    .unwrap();
    module
}

pub fn contract_ts_with_wire(facts: &Value, wire: IdWire) -> String {
    generate_contract(facts, wire)
}

pub fn contract_fingerprint_with_wire(facts: &Value, wire: IdWire) -> String {
    fingerprint_of(&contract_ts_with_wire(facts, wire))
}

pub fn contract_module_with_wire(facts: &Value, binding_import: &str, wire: IdWire) -> String {
    binding_module(facts, contract_ts_with_wire(facts, wire), binding_import)
}

/// TypeScript projection of a facts type. The scalar mapping lives in [`canonical::WireType`] so the TypeScript and Python generators
/// derive from one description of the wire meaning; the text is unchanged because the legacy fingerprint hashes it.
fn ts_type(facts: &Value, ty: &str) -> String {
    canonical::parse(facts, ty).ts()
}

/// select 종류가 null이 될 수 있는 출력인지. 필드 읽기 정책이 있거나, 대상 행 정책으로 가려질 수 있는 참조(`refVisible*`)다.
/// `refIds`로 선언한 참조는 `field`로 남아 선언한 nullability를 그대로 갖는다.
fn may_be_null(kind: &str) -> bool {
    matches!(kind, "fieldWithPolicy" | "refVisible" | "refVisibleWithPolicy")
}

/// 필드별 출력 타입. 정책으로 가려질 수 있는 필드(redactable)는 null을 더한다.
fn field_types(facts: &Value, res: &str) -> Vec<(String, String)> {
    let rf = &facts["resources"][res];
    let ex = &rf["exposeRead"];
    let mut out = vec![];
    for (name, kind) in ex["select"].as_object().into_iter().flatten() {
        let t = match kind.as_str().unwrap() {
            "aggregate" => {
                let a = &rf["aggregates"][name];
                let guarded = facts["accesses"][a["sourceAccess"]["ref"].as_str().unwrap_or("")]["kind"] == "guard";
                let t = ts_type(facts, a["ty"].as_str().unwrap());
                if guarded {
                    format!("{t} | null")
                } else {
                    t
                }
            }
            k => {
                let t = ts_type(facts, rf["fields"][name]["ty"].as_str().unwrap());
                if may_be_null(k) && !t.ends_with("| null") {
                    format!("{t} | null")
                } else {
                    t
                }
            }
        };
        out.push((name.clone(), t));
    }
    out
}

/// Grouped report output names and scalar types follow the read planner's server-owned dimensions.
fn report_fields(rf: &Value) -> Option<Vec<(String, String)>> {
    let report = &rf["exposeRead"]["report"];
    let mut fields = Vec::new();
    for (i, dim) in report["dimensions"].as_array()?.iter().enumerate() {
        let ty = rf["fields"][dim["field"].as_str()?]["ty"].as_str()?;
        let output = if dim["bucket"] == "value" {
            ty.to_string()
        } else if ty.ends_with('?') {
            "Date?".to_string()
        } else {
            "Date".to_string()
        };
        fields.push((format!("group{i}"), output));
    }
    fields.push(("count".into(), "Int".into()));
    if !report["sum"].is_null() {
        let ty = rf["fields"][report["sum"]["field"].as_str()?]["ty"].as_str()?.trim_end_matches('?');
        let scale = if ty == "Int" { 0 } else { spike_v1_fixture::contract_metadata::decimal_type(ty)?.1 };
        let precision = report["sum"]["precision"].as_u64()?;
        fields.push(("sum".into(), format!("Decimal<{precision},{scale}>")));
    }
    Some(fields)
}

struct WindowItem {
    name: String,
    ranking: bool,
    partition: Vec<String>,
    /// Result scalar type; sum and avg are nullable exactly when their source field is.
    ty: String,
}

/// Declared window projections (DATA-14): the plain fields a request may select, and each window's result type.
struct WindowShape {
    fields: Vec<(String, String)>,
    windows: Vec<WindowItem>,
}

fn window_shape(rf: &Value) -> Option<WindowShape> {
    let ex = &rf["exposeRead"];
    let declared = ex["windows"].as_object().filter(|w| !w.is_empty())?;
    let fields = ex["select"]
        .as_object()?
        .iter()
        .filter(|(name, kind)| *kind == "field" && rf["fields"][name.as_str()].get("encrypted").is_none())
        .filter_map(|(name, _)| Some((name.clone(), rf["fields"][name.as_str()]["ty"].as_str()?.to_string())))
        .collect();
    let mut windows = Vec::new();
    for (name, spec) in declared {
        let function = spec["fn"].as_str()?;
        let ranking = matches!(function, "rowNumber" | "rank" | "denseRank");
        let ty = if ranking {
            "Int".to_string()
        } else {
            let source = rf["fields"][spec["field"].as_str()?]["ty"].as_str()?;
            let base = source.trim_end_matches('?');
            let scale = if base == "Int" { 0 } else { spike_v1_fixture::contract_metadata::decimal_type(base)?.1 };
            let scale = if function == "avg" { scale + 4 } else { scale };
            format!("Decimal<38,{scale}>{}", if source.ends_with('?') { "?" } else { "" })
        };
        windows.push(WindowItem {
            name: name.clone(),
            ranking,
            partition: spec["partition"].as_array()?.iter().filter_map(|k| k.as_str().map(str::to_string)).collect(),
            ty,
        });
    }
    Some(WindowShape { fields, windows })
}

pub fn contract_ts(facts: &Value) -> String {
    generate_contract(facts, IdWire::Legacy)
}

// Only advertise nested paths where the root budget and both declared edges permit them.
// Existing shallow bindings and resources without a usable nested edge retain their text and fingerprint.
fn nested_traverse_depth(facts: &Value, ex: &Value) -> Option<i64> {
    let depth = ex["budget"]["depth"].as_i64()?.min(4);
    if depth < 3 {
        return None;
    }
    let has_nested = ex["traverse"].as_object()?.values().any(|relation| {
        let Some(target) = relation["target"].as_str() else { return false };
        relation["select"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(|field| !facts["resources"][target]["exposeRead"]["traverse"][field].is_null())
    });
    has_nested.then_some(depth)
}

fn generate_contract(facts: &Value, wire: IdWire) -> String {
    let mut s = String::new();
    s.push_str("// 생성 파일. V1 typed facts의 호출자 읽기 계약. 손으로 고치지 않는다.\n");
    let scalar = if wire == IdWire::DecimalString { "string" } else { "number" };
    let uuid_resources: Vec<_> =
        facts["resources"].as_object().unwrap().iter().filter(|(_, r)| r["idKind"] == "uuid").map(|(n, _)| format!("\"{n}\"")).collect();
    if uuid_resources.is_empty() {
        writeln!(s, "export type Id<R extends string> = {scalar} & {{ readonly __resource?: R }};\n").unwrap();
    } else {
        writeln!(s, "export type UuidResource = {};", uuid_resources.join(" | ")).unwrap();
        writeln!(s, "export type Id<R extends string> = (R extends UuidResource ? string : {scalar}) & {{ readonly __resource?: R }};\n").unwrap();
    }
    if wire != IdWire::Legacy {
        writeln!(s, "export const idWire = \"{}\";\n", wire.label()).unwrap();
    }
    s.push_str("export interface Contract {\n");
    for (res, rf) in facts["resources"].as_object().unwrap() {
        let ex = &rf["exposeRead"];
        if ex.is_null() {
            continue;
        }
        writeln!(s, "  {res}: {{").unwrap();
        writeln!(s, "    root: {};", ex["rootQueryable"]).unwrap();
        if let Some(depth) = nested_traverse_depth(facts, ex) {
            writeln!(s, "    traverseDepth: {depth};").unwrap();
        }
        s.push_str("    fields: {\n");
        for (n, t) in field_types(facts, res) {
            writeln!(s, "      {n}: {t};").unwrap();
        }
        s.push_str("    };\n    traverse: {\n");
        for (rel, tr) in ex["traverse"].as_object().into_iter().flatten() {
            let target = tr["target"].as_str().unwrap();
            let sel: Vec<String> = tr["select"].as_array().unwrap().iter().map(|x| format!("\"{}\"", x.as_str().unwrap())).collect();
            writeln!(s, "      {rel}: {{ target: \"{target}\"; select: {} }};", sel.join(" | ")).unwrap();
        }
        let union = |v: &Value| {
            let items: Vec<String> = v.as_array().into_iter().flatten().map(|x| format!("\"{}\"", x.as_str().unwrap())).collect();
            if items.is_empty() {
                "never".to_string()
            } else {
                items.join(" | ")
            }
        };
        // filter 입력 값 타입은 select 공개 여부와 별개로 facts 필드 타입에서 만든다(F03).
        // 요청의 Id는 숫자와 숫자 문자열을 모두 받는다(F04, 응답 Id는 숫자).
        s.push_str("    };\n");
        // 1:N traverse는 opt-in이라 선언한 resource에만 나타난다. 정렬·재적용 표식은 공개 계약에 넣지 않는다.
        if let Some(many) = ex["traverseMany"].as_object().filter(|m| !m.is_empty()) {
            s.push_str("    traverseMany: { ");
            let items: Vec<String> = many
                .iter()
                .map(|(rel, tm)| {
                    let sel: Vec<String> = tm["select"].as_array().unwrap().iter().map(|x| format!("\"{}\"", x.as_str().unwrap())).collect();
                    format!("{rel}: {{ target: \"{}\"; select: {}; maxLimit: {} }}", tm["target"].as_str().unwrap(), sel.join(" | "), tm["limit"])
                })
                .collect();
            s.push_str(&items.join("; "));
            s.push_str(" };\n");
        }
        s.push_str("    filterFields: {\n");
        let mut ff: Vec<String> =
            ex["filter"].as_array().into_iter().flatten().filter_map(|k| k.as_str()?.split('.').next().map(str::to_string)).collect();
        ff.dedup();
        for f in ff {
            let ty = rf["fields"][f.as_str()]["ty"].as_str().or_else(|| rf["aggregates"][f.as_str()]["ty"].as_str()).unwrap();
            let t = ts_type(facts, ty.trim_end_matches('?'));
            let t = if wire == IdWire::Legacy && t.starts_with("Id<") { format!("{t} | `${{number}}`") } else { t };
            writeln!(s, "      {f}: {t};").unwrap();
        }
        for (path, ty) in ex["relationFields"].as_object().into_iter().flatten() {
            if ex["relationFilter"]
                .as_array()
                .is_some_and(|v| v.iter().any(|f| f.as_str().and_then(|s| s.rsplit_once('.')).is_some_and(|(p, _)| p == path)))
            {
                let t = ts_type(facts, ty.as_str().unwrap().trim_end_matches('?'));
                writeln!(s, "      {path:?}: {t};").unwrap();
            }
        }
        writeln!(s, "    }};").unwrap();
        let read_names = |base: &str, relation: &str| {
            let mut names = ex[base].as_array().cloned().unwrap_or_default();
            names.extend(ex[relation].as_array().into_iter().flatten().cloned());
            union(&Value::Array(names))
        };
        writeln!(
            s,
            "    filter: {};\n    sort: {};\n    maxRows: {};",
            read_names("filter", "relationFilter"),
            read_names("sort", "relationSort"),
            ex["budget"]["rows"].as_i64().map(|x| x.to_string()).unwrap_or("0".into())
        )
        .unwrap();
        if let Some(fields) = report_fields(rf) {
            s.push_str("    report: {\n");
            for (name, ty) in fields {
                writeln!(s, "      {name}: {};", ts_type(facts, &ty)).unwrap();
            }
            s.push_str("    };\n");
        }
        if let Some(shape) = window_shape(rf) {
            s.push_str("    window: {\n      fields: {\n");
            for (name, ty) in &shape.fields {
                writeln!(s, "        {name}: {};", ts_type(facts, ty)).unwrap();
            }
            s.push_str("      };\n      windows: {\n");
            for w in &shape.windows {
                writeln!(s, "        {}: {};", w.name, ts_type(facts, &w.ty)).unwrap();
            }
            s.push_str("      };\n      partition: {\n");
            let mut keys: Vec<&String> = shape.windows.iter().flat_map(|w| w.partition.iter()).collect();
            keys.sort();
            keys.dedup();
            for key in keys {
                let ty = rf["fields"][key.as_str()]["ty"].as_str().unwrap_or("");
                writeln!(s, "        {key}: {};", ts_type(facts, ty)).unwrap();
            }
            let ranking: Vec<String> = shape.windows.iter().filter(|w| w.ranking).map(|w| format!("\"{}\"", w.name)).collect();
            writeln!(s, "      }};\n      ranking: {};", if ranking.is_empty() { "never".to_string() } else { ranking.join(" | ") }).unwrap();
            s.push_str("    };\n");
        }
        // offset은 opt-in이다. 선언한 resource에만 계약에 나타나 Query 타입이 offset 키를 연다.
        if let Some(max) = ex["budget"]["maxOffset"].as_i64() {
            writeln!(s, "    maxOffset: {max};").unwrap();
        }
        // cursor도 opt-in이다. 선언한 resource에만 나타나 Query 타입이 after 키를 연다.
        if ex["budget"]["cursor"] == true {
            writeln!(s, "    cursor: true;").unwrap();
        }
        if ex["budget"]["nullableCursor"] == true {
            writeln!(s, "    nullableCursor: true;").unwrap();
            if let Some(sorts) = ex["relationSort"].as_array().filter(|v| !v.is_empty()) {
                s.push_str("    relationCursorFields: {\n");
                for path in sorts.iter().filter_map(Value::as_str) {
                    let ty = ex["relationFields"][path].as_str().unwrap();
                    let t = ts_type(facts, ty.trim_end_matches('?'));
                    writeln!(s, "      {path:?}: {t} | null;").unwrap();
                }
                s.push_str("    };\n");
            }
        }
        if ex["budget"]["booleanFilter"] == true {
            writeln!(s, "    treeFilter: {};", union(&ex["treeFilter"])).unwrap();
        }
        writeln!(s, "  }};").unwrap();
    }
    s.push_str("}\n");
    s
}

/// 공개 타입 산출물만 식별한다. binding 상수나 내부 정책 변경은 해시 입력에 넣지 않는다.
pub fn contract_fingerprint(facts: &Value) -> String {
    fingerprint_of(&contract_ts(facts))
}

fn fingerprint_of(types: &str) -> String {
    Sha256::digest(types.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn contract_module(facts: &Value, binding_import: &str) -> String {
    binding_module(facts, contract_ts(facts), binding_import)
}

fn binding_module(facts: &Value, mut module: String, binding_import: &str) -> String {
    let identity = binding_identity_fields(facts);
    let fingerprint = fingerprint_of(&module);
    let import = serde_json::to_string(binding_import).expect("문자열 직렬화는 실패하지 않음");
    writeln!(module, "\nimport type {{ ContractBinding }} from {import};").unwrap();
    writeln!(module, "export const contractFingerprint = \"{}\";", fingerprint).unwrap();
    writeln!(module, "export const contract: ContractBinding<Contract> = {{ {identity}fingerprint: \"{}\" }};", fingerprint).unwrap();
    module
}

/// 공개 쓰기 동작이 바꿀 수 있는 resource. 전이 대상 + 효과(create·update) 대상. outbox는 캐시 대상이 아니라 뺀다.
pub fn write_tags(facts: &Value, name: &str) -> Vec<String> {
    let (res, tr) = name.split_once('.').unwrap();
    let mut out = vec![res.to_string()];
    for e in facts["resources"][res]["transitions"][tr]["effects"].as_array().into_iter().flatten() {
        for k in ["create", "update", "delete"] {
            if let Some(t) = e[k].as_str() {
                out.push(t.to_string());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn read_extensions(facts: &Value) -> Vec<(String, &Value)> {
    extensions_of_kind(facts, "read", "none")
}

fn extensions_of_kind<'a>(facts: &'a Value, kind: &str, effect: &str) -> Vec<(String, &'a Value)> {
    let mut items = Vec::new();
    for (res, rf) in facts["resources"].as_object().into_iter().flatten() {
        for (name, ext) in rf["extensions"].as_object().into_iter().flatten() {
            if ext["kind"] == kind && ext["effect"] == effect && ext["internal"] != true {
                items.push((format!("{res}.{name}"), ext));
            }
        }
    }
    items
}

fn scalar_descriptor(facts: &Value, ty: &str, redacted: bool) -> Value {
    let base = ty.trim_end_matches('?');
    if let Some(fields) = spike_v1_fixture::sema::record_type(base) {
        let fields: serde_json::Map<String, Value> = fields
            .iter()
            .map(|(name, optional, ty)| {
                let mut descriptor = scalar_descriptor(facts, ty, false);
                if *optional {
                    descriptor["optional"] = serde_json::json!(true);
                }
                (name.clone(), descriptor)
            })
            .collect();
        return serde_json::json!({"type":"Record","nullable":ty.ends_with('?') || redacted,"fields":fields});
    }
    let kind = if base.starts_with("Id<") {
        "Id"
    } else if base.starts_with("Ref<") {
        "Ref"
    } else if base.starts_with("Enum<") {
        "Enum"
    } else {
        base
    };
    let mut descriptor = serde_json::json!({"type":kind,"nullable":ty.ends_with('?') || redacted});
    if matches!(kind, "Id" | "Ref") && spike_v1_fixture::contract_metadata::reference_identity_kind(facts, ty) == "uuid" {
        descriptor["type"] = serde_json::json!("Uuid");
    }
    if kind == "Enum" {
        let e = base.strip_prefix("Enum<").unwrap().strip_suffix('>').unwrap();
        descriptor["values"] = facts["enums"][e].clone();
    }
    descriptor
}

// Stored Int/Text fields have an existing declared range in execution facts.
// Keep the historically hashed public descriptor unchanged; only generated
// consumer validation needs the exact range.
fn stored_read_range(field: &Value) -> Option<[i64; 2]> {
    let ty = field["ty"].as_str()?.trim_end_matches('?');
    if !matches!(ty, "Int" | "Text") {
        return None;
    }
    let range = field["range"].as_array()?;
    if range.len() != 2 {
        return None;
    }
    Some([range[0].as_i64()?, range[1].as_i64()?])
}

fn js_read_range(field: &Value) -> Option<[i64; 2]> {
    const MAX_SAFE: i64 = 9_007_199_254_740_991;
    let [lo, hi] = stored_read_range(field)?;
    let min = if field["ty"].as_str()?.trim_end_matches('?') == "Text" { 0 } else { -MAX_SAFE };
    let (lo, hi) = (lo.max(min), hi.min(MAX_SAFE));
    // No representable JS value satisfies a disjoint declared domain.
    Some(if lo <= hi { [lo, hi] } else { [1, 0] })
}

/// Shared generated read descriptors for local author tooling. Not a runtime authorization catalog.
pub fn read_descriptors(facts: &Value) -> Value {
    let mut resources = serde_json::Map::new();
    for (resource, rf) in facts["resources"].as_object().unwrap() {
        let ex = &rf["exposeRead"];
        if ex.is_null() {
            continue;
        }
        let mut fields = serde_json::Map::new();
        for (field, kind) in ex["select"].as_object().into_iter().flatten() {
            let (ty, redacted) = if kind == "aggregate" {
                let aggregate = &rf["aggregates"][field];
                (aggregate["ty"].as_str().unwrap(), facts["accesses"][aggregate["sourceAccess"]["ref"].as_str().unwrap_or("")]["kind"] == "guard")
            } else {
                (rf["fields"][field]["ty"].as_str().unwrap(), kind.as_str().is_some_and(may_be_null))
            };
            fields.insert(field.clone(), scalar_descriptor(facts, ty, redacted));
        }
        let traverse: serde_json::Map<String, Value> = ex["traverse"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, relation)| (name.clone(), serde_json::json!({"target":relation["target"],"select":relation["select"]})))
            .collect();
        let mut descriptor = serde_json::json!({"root":ex["rootQueryable"].as_bool().unwrap_or(false),"fields":fields,"traverse":traverse,"maxRows":ex["budget"]["rows"].as_i64().unwrap_or(0)});
        if let Some(depth) = nested_traverse_depth(facts, ex) {
            descriptor["traverseDepth"] = serde_json::json!(depth);
        }
        if let Some(many) = ex["traverseMany"].as_object().filter(|m| !m.is_empty()) {
            let many: serde_json::Map<String, Value> = many
                .iter()
                .map(|(name, tm)| (name.clone(), serde_json::json!({"target":tm["target"],"select":tm["select"],"maxLimit":tm["limit"]})))
                .collect();
            descriptor["traverseMany"] = Value::Object(many);
        }
        if let Some(report_fields) = report_fields(rf) {
            let fields: serde_json::Map<String, Value> =
                report_fields.iter().map(|(name, ty)| (name.clone(), scalar_descriptor(facts, ty, false))).collect();
            descriptor["report"] = serde_json::json!({
                "maxRows":ex["budget"]["rows"].as_i64().unwrap_or(0).min(100),
                "fields":fields,
                "definition":ex["report"]
            });
        }
        if let Some(shape) = window_shape(rf) {
            let fields: serde_json::Map<String, Value> =
                shape.fields.iter().map(|(name, ty)| (name.clone(), scalar_descriptor(facts, ty, false))).collect();
            let windows: serde_json::Map<String, Value> = shape
                .windows
                .iter()
                .map(|w| {
                    (w.name.clone(), serde_json::json!({"ranking":w.ranking,"partition":w.partition,"type":scalar_descriptor(facts, &w.ty, false)}))
                })
                .collect();
            descriptor["window"] = serde_json::json!({
                "maxRows":ex["budget"]["rows"].as_i64().unwrap_or(0),
                "fields":fields,
                "windows":windows,
                // Partition, order and frame change the numbers a caller receives, so they are part of the fingerprint.
                "definition":ex["windows"]
            });
        }
        resources.insert(resource.clone(), descriptor);
    }
    Value::Object(resources)
}

// The three public callable families share scalar field encoding. Only
// operations carry range metadata today; preserve that existing distinction
// because generated descriptor bytes participate in the SDK fingerprint.
fn callable_fields(facts: &Value, fields: &[Value], include_range: bool) -> Value {
    Value::Object(
        fields
            .iter()
            .map(|field| {
                let mut descriptor = scalar_descriptor(facts, field[1].as_str().unwrap(), false);
                if include_range && !field[2].is_null() {
                    descriptor["range"] = field[2].clone();
                }
                (field[0].as_str().unwrap().to_owned(), descriptor)
            })
            .collect(),
    )
}

/// The read-extension descriptor used in generated bindings and local author tools.
pub fn extension_descriptors(facts: &Value) -> Value {
    let mut items = serde_json::Map::new();
    for (name, ext) in read_extensions(facts) {
        let mut records = serde_json::Map::new();
        for side in ["input", "output"] {
            records.insert(side.into(), callable_fields(facts, ext[side].as_array().map(Vec::as_slice).unwrap_or_default(), false));
        }
        items.insert(name, Value::Object(records));
    }
    Value::Object(items)
}

// Emit this additive descriptor only when a standalone Decimal aggregate is exposed.
// Existing integer-only bindings keep their generated text and fingerprint unchanged.
fn decimal_aggregate_descriptors(facts: &Value) -> serde_json::Map<String, Value> {
    let mut items = serde_json::Map::new();
    for (resource, rf) in facts["resources"].as_object().into_iter().flatten() {
        for name in rf["exposeAggregates"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let aggregate = &rf["aggregates"][name];
            if let Some(ty) = aggregate["ty"].as_str().filter(|ty| ty.starts_with("Decimal<")) {
                items.insert(format!("{resource}.{name}"), scalar_descriptor(facts, ty, false));
            }
        }
    }
    items
}

/// Declared standalone aggregate output types for offline author tooling.
/// This is not an authorization or adapter support check.
pub fn aggregate_contract_descriptors(facts: &Value) -> Value {
    let mut items = serde_json::Map::new();
    for (resource, rf) in facts["resources"].as_object().into_iter().flatten() {
        for name in rf["exposeAggregates"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let aggregate = &rf["aggregates"][name];
            if let Some(ty) = aggregate["ty"].as_str() {
                items.insert(format!("{resource}.{name}"), serde_json::json!({"ty":ty,"output":scalar_descriptor(facts, ty, false)}));
            }
        }
    }
    Value::Object(items)
}

fn decimal_aggregate_binding_field(facts: &Value) -> &'static str {
    if decimal_aggregate_descriptors(facts).is_empty() {
        ""
    } else {
        ", decimalAggregateDescriptors: decimalAggregateDescriptors"
    }
}

pub fn contract_ts_with_extensions(facts: &Value, wire: IdWire) -> String {
    let mut s = contract_ts_with_apply(facts, wire);
    let extensions = read_extensions(facts);
    writeln!(s, "\nexport const readDescriptors = {} as const;", read_descriptors(facts)).unwrap();
    let decimals = decimal_aggregate_descriptors(facts);
    if !decimals.is_empty() {
        writeln!(s, "export const decimalAggregateDescriptors = {} as const;", Value::Object(decimals)).unwrap();
    }
    push_extension_types(&mut s, facts, wire, "ExtensionContract", &extensions);
    writeln!(s, "export const extensionDescriptors = {} as const;", extension_descriptors(facts)).unwrap();
    if let Some(operations) = facts["operations"].as_object().filter(|operations| !operations.is_empty()) {
        let declarations = operations.iter().map(|(name, operation)| (name.clone(), operation)).collect::<Vec<_>>();
        push_extension_types(&mut s, facts, wire, "OperationContract", &declarations);
        writeln!(s, "export const operationDescriptors = {} as const;", operation_descriptors(facts)).unwrap();
    }
    s
}

fn push_extension_types(s: &mut String, facts: &Value, wire: IdWire, interface: &str, extensions: &[(String, &Value)]) {
    writeln!(s, "\nexport interface {interface} {{").unwrap();
    for (name, ext) in extensions {
        writeln!(s, "  \"{name}\": {{").unwrap();
        let sides: &[&str] = if ext["kind"] == "stream" { &["input", "chunk", "output"] } else { &["input", "output"] };
        for side in sides.iter().copied() {
            writeln!(s, "    {side}: {{").unwrap();
            for field in ext[side].as_array().unwrap() {
                let ty = field[1].as_str().unwrap();
                let base = ty.trim_end_matches('?');
                let public_type = if wire == IdWire::Legacy && (base.starts_with("Id<") || base.starts_with("Ref<")) {
                    if ty.ends_with('?') {
                        "string | null".into()
                    } else {
                        "string".into()
                    }
                } else {
                    ts_type(facts, ty)
                };
                writeln!(s, "      {}: {public_type};", field[0].as_str().unwrap()).unwrap();
            }
            s.push_str("    };\n");
        }
        s.push_str("  };\n");
    }
    s.push_str("}\n");
}

pub fn contract_fingerprint_with_extensions(facts: &Value, wire: IdWire) -> String {
    fingerprint_of(&contract_ts_with_extensions(facts, wire))
}

pub fn contract_ts_with_all_extensions(facts: &Value, wire: IdWire) -> String {
    let extensions = extensions_of_kind(facts, "write", "db");
    let mut types = contract_ts_with_extensions(facts, wire);
    if extensions.is_empty() {
        return types;
    }
    push_extension_types(&mut types, facts, wire, "WriteExtensionContract", &extensions);
    writeln!(types, "export const writeExtensionDescriptors = {} as const;", write_extension_descriptors(facts)).unwrap();
    types
}

/// The write-extension descriptor used in generated bindings and local author tools.
pub fn write_extension_descriptors(facts: &Value) -> Value {
    let extensions = extensions_of_kind(facts, "write", "db");
    let mut descriptors = serde_json::Map::new();
    for (name, extension) in extensions {
        let mut descriptor = serde_json::Map::new();
        for side in ["input", "output"] {
            descriptor.insert(side.into(), callable_fields(facts, extension[side].as_array().unwrap(), false));
        }
        descriptor.insert("access".into(), serde_json::json!(extension["access"].as_object().unwrap().keys().collect::<Vec<_>>()));
        descriptors.insert(name, Value::Object(descriptor));
    }
    Value::Object(descriptors)
}

pub fn contract_fingerprint_with_all_extensions(facts: &Value, wire: IdWire) -> String {
    fingerprint_of(&contract_ts_with_all_extensions(facts, wire))
}

// A generated binding may use richer, private validation metadata without
// rewriting the exported historical readDescriptors or its fingerprint.
fn binding_read_descriptors(module: &mut String, facts: &Value) -> &'static str {
    let descriptors = read_descriptors(facts);
    let mut entries = Vec::new();
    for (resource, descriptor) in descriptors.as_object().into_iter().flatten() {
        let rf = &facts["resources"][resource];
        let ranges: Vec<_> = descriptor["fields"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(name, _)| rf["exposeRead"]["select"][*name] != "aggregate")
            .filter_map(|(name, _)| Some((name, js_read_range(&rf["fields"][name])?)))
            .collect();
        if ranges.is_empty() {
            continue;
        }
        let mut entry = format!("  [{resource:?}]: {{ ...readDescriptors[{resource:?}], fields: {{ ...readDescriptors[{resource:?}].fields,");
        for (field, range) in &ranges {
            write!(entry, " [{field:?}]: {{ ...readDescriptors[{resource:?}].fields[{field:?}], range: [{}, {}] }},", range[0], range[1]).unwrap();
        }
        entry.push_str(" }");
        let window_ranges: Vec<_> = ranges.iter().filter(|(field, _)| descriptor["window"]["fields"].get(*field).is_some()).collect();
        if !window_ranges.is_empty() {
            write!(entry, ", window: {{ ...readDescriptors[{resource:?}].window, fields: {{ ...readDescriptors[{resource:?}].window.fields,")
                .unwrap();
            for (field, range) in window_ranges {
                write!(entry, " [{field:?}]: {{ ...readDescriptors[{resource:?}].window.fields[{field:?}], range: [{}, {}] }},", range[0], range[1])
                    .unwrap();
            }
            entry.push_str(" } }");
        }
        entry.push_str(" },");
        entries.push(entry);
    }
    if entries.is_empty() {
        return "readDescriptors";
    }
    writeln!(module, "const validationReadDescriptors = {{\n  ...readDescriptors,\n{}\n}} as const;", entries.join("\n")).unwrap();
    "validationReadDescriptors"
}

pub fn contract_module_with_all_extensions(facts: &Value, binding_import: &str, wire: IdWire) -> String {
    if facts["operations"].as_object().is_some_and(|operations| !operations.is_empty()) {
        return operation_binding_module(facts, binding_import, wire, true);
    }
    if extensions_of_kind(facts, "write", "db").is_empty() {
        return contract_module_with_extensions(facts, binding_import, wire);
    }
    let identity = binding_identity_fields(facts);
    let mut module = contract_ts_with_all_extensions(facts, wire);
    let fingerprint = fingerprint_of(&module);
    let import = serde_json::to_string(binding_import).unwrap();
    let (import_more, suffix) = write_binding(facts);
    writeln!(module, "\nimport type {{ PrototypeBinding{import_more} }} from {import};").unwrap();
    writeln!(module, "export const contractFingerprint = \"{fingerprint}\";").unwrap();
    let reader = binding_read_descriptors(&mut module, facts);
    writeln!(module, "export const contract: PrototypeBinding<Contract, ApplyContract, ExtensionContract, WriteExtensionContract>{suffix} = {{ {identity}fingerprint: \"{fingerprint}\", idWire: \"{}\", extensions: extensionDescriptors, readDescriptors: {reader}, writeExtensions: writeExtensionDescriptors{} }};", wire.label(), decimal_aggregate_binding_field(facts)).unwrap();
    module
}

pub fn contract_module_with_extensions(facts: &Value, binding_import: &str, wire: IdWire) -> String {
    if facts["operations"].as_object().is_some_and(|operations| !operations.is_empty()) {
        return operation_binding_module(facts, binding_import, wire, false);
    }
    let identity = binding_identity_fields(facts);
    let mut module = contract_ts_with_extensions(facts, wire);
    let fingerprint = fingerprint_of(&module);
    let import = serde_json::to_string(binding_import).unwrap();
    let (import_more, suffix) = write_binding(facts);
    writeln!(module, "\nimport type {{ ExtensionBinding{import_more} }} from {import};").unwrap();
    writeln!(module, "export const contractFingerprint = \"{fingerprint}\";").unwrap();
    let reader = binding_read_descriptors(&mut module, facts);
    writeln!(module, "export const contract: ExtensionBinding<Contract, ApplyContract, ExtensionContract>{suffix} = {{ {identity}fingerprint: \"{fingerprint}\", idWire: \"{}\", extensions: extensionDescriptors, readDescriptors: {reader}{} }};", wire.label(), decimal_aggregate_binding_field(facts)).unwrap();
    module
}

fn operation_binding_module(facts: &Value, binding_import: &str, wire: IdWire, all: bool) -> String {
    let identity = binding_identity_fields(facts);
    let mut module = if all { contract_ts_with_all_extensions(facts, wire) } else { contract_ts_with_extensions(facts, wire) };
    let fingerprint = fingerprint_of(&module);
    let import = serde_json::to_string(binding_import).unwrap();
    let has_writes = all && !extensions_of_kind(facts, "write", "db").is_empty();
    let writes_type = if has_writes { "WriteExtensionContract" } else { "{}" };
    let writes = if has_writes { ", writeExtensions: writeExtensionDescriptors" } else { "" };
    let (import_more, suffix) = write_binding(facts);
    writeln!(module, "\nimport type {{ OperationBinding{import_more} }} from {import};").unwrap();
    writeln!(module, "export const contractFingerprint = \"{fingerprint}\";").unwrap();
    let reader = binding_read_descriptors(&mut module, facts);
    writeln!(module, "export const contract: OperationBinding<Contract, ApplyContract, ExtensionContract, {writes_type}, OperationContract>{suffix} = {{ {identity}fingerprint: \"{fingerprint}\", idWire: \"{}\", extensions: extensionDescriptors, readDescriptors: {reader}, operations: operationDescriptors{writes}{} }};", wire.label(), decimal_aggregate_binding_field(facts)).unwrap();
    module
}

pub fn operation_descriptors(facts: &Value) -> Value {
    let mut descriptors = serde_json::Map::new();
    for (name, operation) in facts["operations"].as_object().into_iter().flatten() {
        let lifetime = match operation["kind"].as_str() {
            Some("job") => "durable",
            Some("stream") => "stream",
            _ => "sync",
        };
        let mut descriptor = serde_json::json!({"lifetime":lifetime,"effect":operation["effect"],"deadlineMs":operation["deadlineMs"],"dependencies":operation["dependencies"]});
        for side in ["input", "output"] {
            descriptor[side] = callable_fields(facts, operation[side].as_array().unwrap(), true);
        }
        if lifetime == "stream" {
            descriptor["chunk"] = callable_fields(facts, operation["chunk"].as_array().unwrap(), true);
            descriptor["maxChunks"] = operation["maxChunks"].clone();
            descriptor["maxBytes"] = operation["maxBytes"].clone();
        }
        descriptors.insert(name.clone(), descriptor);
    }
    Value::Object(descriptors)
}

#[cfg(test)]
mod callable_descriptor_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn callable_families_preserve_existing_descriptor_shapes() {
        let fields = json!([["name", "Text", [1, 20]], ["count", "Int?", null], ["enabled", "Bool", null]]);
        let facts = json!({
            "resources":{"Item":{"extensions":{
                "inspect":{"kind":"read","effect":"none","input":fields,"output":[]},
                "change":{"kind":"write","effect":"db","input":fields,"output":[],"access":{"Item.mark":true}},
                "hidden":{"kind":"read","effect":"none","internal":true,"input":[],"output":[]}
            }}},
            "operations":{"collect":{"kind":"job","effect":"managed","deadlineMs":1000,"input":fields,"output":[],"dependencies":{"worker":[]}}}
        });
        let plain =
            json!({"name":{"type":"Text","nullable":false},"count":{"type":"Int","nullable":true},"enabled":{"type":"Bool","nullable":false}});
        let read = extension_descriptors(&facts);
        let write = write_extension_descriptors(&facts);
        let ops = operation_descriptors(&facts);
        assert_eq!(read, json!({"Item.inspect":{"input":plain,"output":{}}}));
        assert_eq!(write, json!({"Item.change":{"input":plain,"output":{},"access":["Item.mark"]}}));
        let mut ranged = plain;
        ranged["name"]["range"] = json!([1, 20]);
        assert_eq!(
            ops,
            json!({"collect":{"lifetime":"durable","effect":"managed","deadlineMs":1000,"dependencies":{"worker":[]},"input":ranged,"output":{}}})
        );
    }
}
