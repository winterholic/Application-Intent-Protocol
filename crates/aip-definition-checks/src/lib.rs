use aip_definition::{
    diag::{Diag, Span},
    sema::Output,
    Form,
};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Debug, PartialEq, Eq)]
pub struct Advisory {
    pub code: &'static str,
    pub anchor: String,
    pub msg: String,
    /// The position the compiler reported, when there is one. The advisories of the development checks point at a
    /// declaration (`predicate:x`) and have none.
    pub span: Option<Span>,
}

/// Compiler advisories reported even when the development checks are off. The policy advisories are here because AIP
/// has no automatic tenant isolation: a forgotten tenant condition is exposure, and `service check` without
/// `--dev-checks` is what most definitions are checked with.
const ALWAYS_ON: [&str; 9] = [
    "DEF.ADVISORY_PUBLIC_COUNT",
    "DEF.ADVISORY_COUNT_SOURCE_UNREADABLE",
    "DEF.ADVISORY_PUBLIC_COUNT_INPUT",
    "DEF.ADVISORY_HIDDEN_UNIQUE",
    "DEF.ADVISORY_CREATE_DB_DEFAULT_POLICY",
    "DEF.ADVISORY_TENANT_UNSCOPED_READ",
    "DEF.ADVISORY_TENANT_UNSCOPED_COUNT",
    "DEF.ADVISORY_WRITE_WIDER_THAN_READ",
    "DEF.ADVISORY_PUBLIC_READ_TENANT_FIELD",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CheckOptions {
    pub development_advice: bool,
}

pub struct Checked {
    pub output: Output,
    pub advisories: Vec<Advisory>,
}

fn option_error(code: &'static str, msg: &str) -> Vec<Diag> {
    vec![Diag::new(code, msg, Span::default())]
}

fn dev_checks_enabled(options: &Value) -> Result<bool, Vec<Diag>> {
    let options = options.as_object().ok_or_else(|| option_error("DEF.BAD_OPTION", "검사 옵션은 객체여야 함"))?;
    if options.keys().any(|key| key != "devChecks") {
        return Err(option_error("DEF.UNKNOWN_OPTION", "지원하는 옵션은 devChecks뿐임"));
    }
    match options.get("devChecks") {
        None => Ok(false),
        Some(Value::Bool(enabled)) => Ok(*enabled),
        _ => Err(option_error("DEF.BAD_OPTION", "devChecks는 boolean이어야 함")),
    }
}

fn direct_reference_advice(execution: &Value) -> Vec<Advisory> {
    let mut calls = BTreeSet::new();
    let mut pending = vec![execution];
    while let Some(node) = pending.pop() {
        match node {
            Value::Object(fields) => {
                if let Some(call) = fields.get("call").and_then(Value::as_str) {
                    calls.insert(call);
                }
                pending.extend(fields.values());
            }
            Value::Array(items) => pending.extend(items),
            _ => {}
        }
    }
    execution["predicates"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| !calls.contains(name.as_str()))
        .map(|(name, _)| Advisory {
            code: "DEF.ADVISORY_UNUSED_PREDICATE",
            anchor: format!("predicate:{name}"),
            msg: "실행 facts에 이 predicate의 직접 호출 참조가 없음".into(),
            span: None,
        })
        .collect()
}

/// An `expose read` without `budget` can only be read as the target of another resource's `traverse`; if no
/// resource traverses it, no caller can read it at all, and the first read fails at run time with
/// `WIRE.NOT_ROOT_QUERYABLE`. The usual cause is a forgotten `budget`, so it is said at check time.
fn unreachable_read_advice(execution: &Value) -> Vec<Advisory> {
    let Some(resources) = execution["resources"].as_object() else { return Vec::new() };
    let mut targets = BTreeSet::new();
    for resource in resources.values() {
        let read = &resource["exposeRead"];
        let one = read["traverse"].as_object().into_iter().flatten().filter_map(|(_, t)| t["target"].as_str());
        let many = read["traverseMany"].as_object().into_iter().flatten().filter_map(|(_, t)| t["target"].as_str());
        targets.extend(one.chain(many));
    }
    resources
        .iter()
        .filter(|(name, resource)| {
            let read = &resource["exposeRead"];
            read.is_object() && read["rootQueryable"] != true && !targets.contains(name.as_str())
        })
        .map(|(name, _)| Advisory {
            code: "DEF.ADVISORY_UNREACHABLE_READ",
            anchor: format!("resource:{name}"),
            msg: format!(
                "`{name}`의 expose read에 budget이 없어 루트로 읽을 수 없고 다른 resource의 traverse 대상도 아님. 루트 조회가 목적이면 budget을 추가"
            ),
            span: None,
        })
        .collect()
}

/// True when the condition says "no such row exists": a `not` over an `exists`, directly or inside a predicate it calls.
fn negates_exists(cond: &Value, predicates: &Value, seen: &mut BTreeSet<String>) -> bool {
    match cond {
        Value::Object(o) => {
            if let Some(inner) = o.get("not") {
                if contains_exists(inner, predicates, &mut BTreeSet::new()) {
                    return true;
                }
            }
            if let Some(name) = o.get("call").and_then(Value::as_str) {
                if seen.insert(name.to_string()) && negates_exists(&predicates[name]["body"], predicates, seen) {
                    return true;
                }
            }
            o.values().any(|v| negates_exists(v, predicates, seen))
        }
        Value::Array(a) => a.iter().any(|v| negates_exists(v, predicates, seen)),
        _ => false,
    }
}

fn contains_exists(cond: &Value, predicates: &Value, seen: &mut BTreeSet<String>) -> bool {
    match cond {
        Value::Object(o) => {
            if o.contains_key("exists") {
                return true;
            }
            if let Some(name) = o.get("call").and_then(Value::as_str) {
                if seen.insert(name.to_string()) && contains_exists(&predicates[name]["body"], predicates, seen) {
                    return true;
                }
            }
            o.values().any(|v| contains_exists(v, predicates, seen))
        }
        Value::Array(a) => a.iter().any(|v| contains_exists(v, predicates, seen)),
        _ => false,
    }
}

/// A transition or create whose `allow`/`from` needs some other row to be absent runs in SERIALIZABLE and is retried
/// when two requests collide (security audit O-26). When the goal is uniqueness or a capacity, a `unique` field or a
/// `limit ... atMost` with `invariant` says it directly and is enforced by the database at a lower cost.
fn absence_policy_advice(execution: &Value) -> Vec<Advisory> {
    let predicates = &execution["predicates"];
    let message = |what: &str| {
        format!(
            "{what}의 조건이 다른 행의 부재(`not exists`)에 의존해 SERIALIZABLE로 실행되고 충돌 시 재시도됨. 목적이 유일성이나 정원이면 `unique`나 `limit ... atMost`와 `invariant`가 더 싸다"
        )
    };
    let mut out = vec![];
    for (res, rf) in execution["resources"].as_object().into_iter().flatten() {
        for (tr, t) in rf["transitions"].as_object().into_iter().flatten() {
            if negates_exists(&t["allow"], predicates, &mut BTreeSet::new()) || negates_exists(&t["from"], predicates, &mut BTreeSet::new()) {
                out.push(Advisory {
                    code: "DEF.ADVISORY_ABSENCE_POLICY",
                    anchor: format!("transition:{res}.{tr}"),
                    msg: message(&format!("`{res}.{tr}`")),
                    span: None,
                });
            }
        }
        if negates_exists(&rf["exposeCreate"]["allow"], predicates, &mut BTreeSet::new()) {
            out.push(Advisory {
                code: "DEF.ADVISORY_ABSENCE_POLICY",
                anchor: format!("create:{res}"),
                msg: message(&format!("`{res}` 생성")),
                span: None,
            });
        }
    }
    out
}

/// Explicit Int ranges exceeding JS safe integers are valid PostgreSQL definitions,
/// but typed JavaScript clients cannot represent the whole declared domain.
fn wide_int_range_advice(execution: &Value) -> Vec<Advisory> {
    const MAX_SAFE: i64 = 9_007_199_254_740_991;
    let mut out = Vec::new();
    for (res, rf) in execution["resources"].as_object().into_iter().flatten() {
        for (field, fd) in rf["fields"].as_object().into_iter().flatten() {
            if !fd["ty"].as_str().is_some_and(|ty| ty.trim_end_matches('?') == "Int") {
                continue;
            }
            let (Some(lo), Some(hi)) = (fd["range"][0].as_i64(), fd["range"][1].as_i64()) else { continue };
            if lo < -MAX_SAFE || hi > MAX_SAFE {
                out.push(Advisory {
                    code: "DEF.ADVISORY_INT_JS_PRECISION",
                    anchor: format!("resource:{res}"),
                    msg: format!("{res}.{field}: Int({lo}..{hi})는 JavaScript 안전 정수 범위를 벗어남. TypeScript SDK는 큰 읽기 값을 거절하며 쓰기 값도 정확히 표현할 수 없음. 안전 정수 범위 또는 정확한 문자열 타입을 검토"),
                    span: None,
                });
            }
        }
    }
    out
}

pub fn load_checked(src: &str, form: Form, options: &Value) -> Result<Checked, Vec<Diag>> {
    let development_advice = dev_checks_enabled(options)?;
    check_definition(src, form, CheckOptions { development_advice })
}

/// Mandatory validation and optional advice are separate passes, with no runtime or database dependency.
pub fn check_definition(src: &str, form: Form, options: CheckOptions) -> Result<Checked, Vec<Diag>> {
    let output = aip_definition::load_str(src, form)?;
    let advisories = analyze_advisories(&output, options);
    Ok(Checked { output, advisories })
}

/// Applies advice to the already validated execution facts without compiling them again.
pub fn analyze_advisories(output: &Output, options: CheckOptions) -> Vec<Advisory> {
    let enabled = options.development_advice;
    let compiler_advisory = |diag: &Diag| Advisory {
        code: diag.code,
        anchor: aip_definition::diag::anchor(diag.span),
        msg: diag.msg.clone(),
        span: diag.located().then_some(diag.span),
    };
    // 공개 count와 정책 작성 경고는 계약·노출 고지라서 개발 조언을 꺼도 낸다. 나머지 컴파일러 조언은 devChecks일 때만 낸다.
    let mut advisories: Vec<Advisory> =
        output.advisories.iter().filter(|diag| enabled || ALWAYS_ON.contains(&diag.code)).map(compiler_advisory).collect();
    if enabled {
        advisories.extend(direct_reference_advice(&output.execution));
        advisories.extend(unreachable_read_advice(&output.execution));
        advisories.extend(absence_policy_advice(&output.execution));
        advisories.extend(wide_int_range_advice(&output.execution));
    }
    advisories
}

#[cfg(test)]
mod precision_advice_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn wide_explicit_int_range_is_advisory_only() {
        let source = "actor principal\nresource Item { fields { id: Id; large: Int(0..9223372036854775807); safe: Int(-9007199254740991..9007199254740991); unbounded: Int } rows read when true }";
        let off = load_checked(source, Form::A, &json!({"devChecks":false})).unwrap();
        let on = load_checked(source, Form::A, &json!({"devChecks":true})).unwrap();
        assert_eq!(off.output.execution, on.output.execution);
        assert!(!off.advisories.iter().any(|a| a.code == "DEF.ADVISORY_INT_JS_PRECISION"));
        let warnings: Vec<_> = on.advisories.iter().filter(|a| a.code == "DEF.ADVISORY_INT_JS_PRECISION").collect();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].msg.contains("Item.large"));
    }
}
