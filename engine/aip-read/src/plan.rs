//! 호출자 정형 읽기 요청을 facts의 허용 범위로 검증하고 매개변수 SQL 하나로 만든다.
use crate::sqlgen::{self, column, Ctx, Dialect, Env, Handle};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

pub mod grouped_report;
mod window;

#[derive(Debug, Clone, PartialEq)]
pub struct Reject {
    pub code: &'static str,
    pub msg: String,
}

impl Reject {
    /// Names the field a refused value belonged to. A caller that sends several values cannot otherwise tell which one failed.
    /// Only the field name (the caller sent it) is added, never the value; a message that already names a field is kept.
    pub fn in_field(mut self, field: &str) -> Reject {
        if !self.msg.starts_with("필드 `") {
            self.msg = format!("필드 `{field}`: {}", self.msg);
        }
        self
    }
}

fn rej<T>(code: &'static str, msg: impl Into<String>) -> Result<T, Reject> {
    Err(Reject { code, msg: msg.into() })
}

fn internal(e: String) -> Reject {
    Reject { code: "WIRE.INTERNAL", msg: e }
}

pub struct Plan {
    pub sql: String,
    pub params: Vec<Option<String>>,
    pub deadline_ms: u64,
    pub output_type: Value,
    pub cost: i64,
    /// 단독 집계에서 NULL 결과는 guard 거부다. 실행기가 ACCESS_DENIED로 바꾼다(R2B-01).
    pub null_is_denied: bool,
    /// 이 읽기가 실제로 읽는 resource. 생성 SQL이 참조하는 테이블에서 뽑는다(정책 하위조회 포함). 캐시 무효화 태그 후보.
    pub deps: Vec<String>,
}

/// SQL이 참조하는 schema 테이블을 resource 이름으로 되돌린다.
pub fn deps_of(facts: &Value, sql: &str) -> Vec<String> {
    deps_of_in(Dialect::Postgres, facts, sql)
}

pub fn deps_of_in(dialect: Dialect, facts: &Value, sql: &str) -> Vec<String> {
    let mut out: Vec<String> = facts["resources"]
        .as_object()
        .unwrap()
        .keys()
        .filter(|r| {
            let t = dialect.table(r);
            sql.match_indices(&t).any(|(i, _)| !sql[i + t.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'))
        })
        .cloned()
        .collect();
    out.sort();
    out
}

/// spike 출력 상한. budget에 출력 크기 위치가 아직 없어 고정값을 쓴다(R2B-03).
pub const MAX_OUTPUT_BYTES: usize = 1 << 20;

/// `in` 필터의 배열 길이 상한. 중복 제거 전 길이로 센다. 값마다 매개변수 하나를 쓰므로 요청 크기와 SQL 크기를 함께 막는다.
pub const MAX_IN_VALUES: usize = 50;

/// `contains` 값의 최대 문자 수(바이트 아님). 기존 filter 값에 길이 관례가 없어 새로 정했다. 요청·SQL 매개변수 크기를 막는다.
pub const MAX_CONTAINS_CHARS: usize = 200;

pub struct Caller {
    pub actor_id: Option<i64>,
    pub now: String,
}

fn keys(o: &Map<String, Value>, allowed: &[&str], what: &str) -> Result<(), Reject> {
    for k in o.keys() {
        if !allowed.contains(&k.as_str()) {
            return rej("WIRE.UNKNOWN_KEY", format!("{what}에 알 수 없는 키 `{k}`. 허용: {}", allowed.join(", ")));
        }
    }
    Ok(())
}

/// 거부 메시지에 붙이는 허용 목록. 계약(facts)에서 계산한 이름만 받으므로 이미 공개된 이름이다. 목록이 길어져도 메시지가 커지지 않게 자른다.
fn allowed_names<'a>(names: impl Iterator<Item = &'a str>) -> String {
    const SHOWN: usize = 40;
    let all: Vec<&str> = names.collect();
    if all.is_empty() {
        return "없음".into();
    }
    let mut text = all.iter().take(SHOWN).copied().collect::<Vec<_>>().join(", ");
    if all.len() > SHOWN {
        text.push_str(&format!(" 외 {}개", all.len() - SHOWN));
    }
    text
}

/// 비용 추정은 자리표시 휴리스틱이다: 행 상한 × (1 + 관계 + 집계 + 필드 정책 수). 실제 DB 비용과 같지 않다.
/// offset은 건너뛰는 행을 읽는 비용이라 행 수만큼 더한다(관계·집계 가중은 반환 행에만 곱한다).
fn estimate(limit: i64, offset: i64, traverse: usize, aggs: usize, field_policies: usize, many_cost: i64) -> Option<i64> {
    let weight = 1i64
        .checked_add(i64::try_from(traverse).ok()?)?
        .checked_add(i64::try_from(aggs).ok()?)?
        .checked_add(i64::try_from(field_policies).ok()?)?
        .checked_add(many_cost)?;
    limit.checked_mul(weight)?.checked_add(offset)
}

/// select 종류가 대상 행 정책으로 가려지는 참조인지(sema의 `refVisible*`). `refIds`로 선언한 참조는 해당하지 않는다.
fn ref_guarded(kind: Option<&str>) -> bool {
    matches!(kind, Some("refVisible" | "refVisibleWithPolicy"))
}

/// 참조 select의 가시성 가드(창시자 결정 2026-10-13, 보안 감사 O-01). 호출자가 대상 행을 읽을 수 없으면 원시 FK id 대신 null이다.
/// traverse·Ref filter가 안 보이는 대상을 null로 취급하는 것과 같은 규칙이라, select로 숨은 대상의 id를 확인할 수 없다.
fn guard_ref(facts: &Value, cx: &mut Ctx<'_>, ty: &str, col: &str, value: &str) -> Result<String, Reject> {
    let target = sqlgen::ref_target(ty).ok_or_else(|| internal(format!("참조 가드 대상 아님 `{ty}`")))?;
    let ta = cx.alias("v");
    let tenv = Env { this: Some((ta.clone(), target.to_string())), ..Default::default() };
    let row = cx.cond(&facts["resources"][target]["rowRead"], &tenv).map_err(internal)?;
    Ok(format!("CASE WHEN EXISTS (SELECT 1 FROM {} {ta} WHERE {} = {col} AND {row}) THEN {value} END", cx.table(target), cx.qualified(&ta, "id")))
}

fn out_ty(ty: &str, redactable: bool) -> Value {
    let t = ty.trim_end_matches('?');
    let nullable = ty.ends_with('?') || redactable;
    json!({ "ty": t, "nullable": nullable, "redactable": redactable })
}

/// count는 행 수, sum/countDistinct는 빈 집합이 0, avg/min/max는 빈 집합이 NULL이다.
/// 모든 집계는 원본 행 정책을 건다. 정의가 `release count public`으로 명시한 공개 count(`countScope: "public"`)만
/// sourceAccess와 where가 고른 모든 행을 정책 없이 센다(숨은 행 포함, fail-closed 기본).
fn measure(facts: &Value, cx: &mut Ctx<'_>, aggregate: &Value, alias: &str) -> Result<String, Reject> {
    let source = aggregate["source"].as_str().filter(|source| facts["resources"][*source].is_object()).ok_or_else(|| internal("aggregate source missing".into()))?;
    let field = aggregate["releaseField"].as_str();
    let col = |f: &str| column(facts, source, f).ok_or_else(|| internal(format!("집계 필드 `{f}` 없음")));
    let release = aggregate["release"].as_str();
    if matches!(release, Some("count") | None) && field.is_none() {
        if aggregate["countScope"] == "public" {
            return Ok("count(*)".into());
        }
        let env = Env { this: Some((alias.to_string(), source.to_string())), ..Default::default() };
        let visible = cx.cond(&facts["resources"][source]["rowRead"], &env).map_err(internal)?;
        return Ok(if cx.dialect.is_mysql() {
            format!("COUNT(CASE WHEN {visible} THEN 1 END)")
        } else {
            format!("count(*) FILTER (WHERE {visible})")
        });
    }
    if let Some(f) = field {
        if facts["resources"][source]["fields"][f].get("encrypted").is_some() {
            return rej("WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE", format!("암호화 필드 `{source}.{f}`는 집계에 쓸 수 없음"));
        }
    }
    let env = Env { this: Some((alias.to_string(), source.to_string())), ..Default::default() };
    let visible = cx.cond(&facts["resources"][source]["rowRead"], &env).map_err(internal)?;
    if release == Some("sumProduct") {
        if cx.dialect.is_mysql() {
            return rej("WIRE.UNSUPPORTED", "MySQL에서는 sumProduct를 아직 지원하지 않음");
        }
        let fields = aggregate["releaseFields"].as_array().filter(|v| v.len() == 2).ok_or_else(|| internal("sumProduct 집계 필드 없음".into()))?;
        let mut terms = Vec::with_capacity(2);
        for field in fields {
            let f = field.as_str().ok_or_else(|| internal("sumProduct 집계 필드 타입 오류".into()))?;
            let info = &facts["resources"][source]["fields"][f];
            if info.get("encrypted").is_some() {
                return rej("WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE", format!("암호화 필드 `{source}.{f}`는 집계에 쓸 수 없음"));
            }
            let ty = info["ty"].as_str().ok_or_else(|| internal("sumProduct 집계 필드 타입 없음".into()))?.trim_end_matches('?');
            if ty != "Int" && crate::scalar::decimal_type(ty).is_none() {
                return Err(internal("sumProduct 집계 숫자 필드 필요".into()));
            }
            terms.push(format!("{}::numeric", cx.qualified(alias, &col(f)?)));
        }
        if decimal_sum_type(facts, aggregate).is_none() {
            return Err(internal("sumProduct 집계 Decimal 타입 없음".into()));
        }
        // Cast operands before multiplication, so a bigint intermediate cannot overflow.
        return Ok(format!("coalesce(sum({} * {}) FILTER (WHERE {visible}), 0)", terms[0], terms[1]));
    }
    match (release, field) {
        (Some("countDistinct"), Some(f)) => {
            let value = cx.qualified(alias, &col(f)?);
            let ty = facts["resources"][source]["fields"][f]["ty"].as_str().ok_or_else(|| internal("집계 필드 타입 없음".into()))?;
            // FK 값이 보이는 원본 행에 있어도 대상 행이 비공개라면 distinct 개수로 존재를 누출하지 않는다.
            let value = if ty.starts_with("Ref<") { guard_ref(facts, cx, ty, &value, &value)? } else { value };
            if cx.dialect.is_mysql() {
                Ok(format!("COUNT(DISTINCT CASE WHEN {visible} THEN {value} END)"))
            } else {
                Ok(format!("count(DISTINCT {value}) FILTER (WHERE {visible})"))
            }
        }
        (Some("avg"), Some(_)) if cx.dialect.is_mysql() => rej("WIRE.UNSUPPORTED", "MySQL에서는 avg를 아직 지원하지 않음"),
        (Some("avg"), Some(f)) => {
            let (_, scale) = decimal_avg_type(aggregate).ok_or_else(|| internal("avg 집계 결과 Decimal 타입 없음".into()))?;
            Ok(format!("round(avg({alias}.{}) FILTER (WHERE {visible}), {scale})", col(f)?))
        }
        // bigint 합은 numeric이 된다. 범위를 넘으면 캐스트가 실패해 잘린 값 대신 오류가 난다.
        (Some("sum"), Some(_)) if cx.dialect.is_mysql() && decimal_sum_type(facts, aggregate).is_some() => {
            rej("WIRE.UNSUPPORTED", "MySQL에서는 Decimal sum을 아직 지원하지 않음")
        }
        (Some("sum"), Some(f)) if cx.dialect.is_mysql() => {
            // MySQL은 FILTER가 없고 DECIMAL을 SIGNED로 줄일 때 범위 밖 값을 조용히 자른다. 합은 DECIMAL 그대로 내보내 정규화 단계가 i64를 확인한다.
            Ok(format!("COALESCE(SUM(CASE WHEN {visible} THEN {} END), 0)", cx.qualified(alias, &col(f)?)))
        }
        (Some(op @ ("min" | "max")), Some(f)) if cx.dialect.is_mysql() => {
            Ok(format!("{op}(CASE WHEN {visible} THEN {} END)", cx.qualified(alias, &col(f)?)))
        }
        (Some("sum"), Some(f)) if decimal_sum_type(facts, aggregate).is_some() => {
            Ok(format!("coalesce(sum({alias}.{}) FILTER (WHERE {visible}), 0)", col(f)?))
        }
        (Some("sum"), Some(f)) => Ok(format!("coalesce(sum({alias}.{}) FILTER (WHERE {visible}), 0)::bigint", col(f)?)),
        (Some(op @ ("min" | "max")), Some(f)) => Ok(format!("{op}({alias}.{}) FILTER (WHERE {visible})", col(f)?)),
        (r, f) => Err(internal(format!("집계 release {r:?}({f:?}) 미지원"))),
    }
}

/// 집계 하나를 값으로 계산하는 부질의 `(SELECT … FROM table alias WHERE …)`.
/// Decimal sum 및 avg는 결과가 선언한 Decimal 정밀도에 들어가는지 먼저 본다.
/// 안 들어가면 22012를 내고 rows_of가 WIRE.OUTPUT_INVALID로 변환한다.
/// avg의 반올림은 measure에서 먼저 수행하며 NULL은 그대로 보존한다.
fn measured_subquery(facts: &Value, cx: &mut Ctx<'_>, aggregate: &Value, alias: &str, table: &str, filter: &str) -> Result<String, Reject> {
    let measured = measure(facts, cx, aggregate, alias)?;
    let Some((p, s)) = decimal_sum_type(facts, aggregate).or_else(|| decimal_avg_type(aggregate)) else {
        return Ok(format!("(SELECT {measured} FROM {table} {alias} WHERE {filter})"));
    };
    let v = cx.alias("v");
    let inner = cx.alias("m");
    let int_digits = p - s;
    Ok(format!(
        "(SELECT CASE WHEN abs({inner}.{v}) >= 10::numeric ^ {int_digits} THEN ({inner}.{v} / ({inner}.{v} - {inner}.{v}))::numeric({p},{s}) ELSE {inner}.{v}::numeric({p},{s}) END \
         FROM (SELECT {measured} AS {v} FROM {table} {alias} WHERE {filter}) {inner})"
    ))
}

/// 합이 Decimal인 집계의 선언 타입 `(p', s)`.
fn decimal_sum_type(facts: &Value, aggregate: &Value) -> Option<(u8, u8)> {
    if aggregate["release"] == "sumProduct" {
        return crate::scalar::decimal_type(aggregate["ty"].as_str()?);
    }
    if aggregate["release"] != "sum" {
        return None;
    }
    let source = aggregate["source"].as_str()?;
    let field_ty = facts["resources"][source]["fields"][aggregate["releaseField"].as_str()?]["ty"].as_str()?;
    if !field_ty.trim_end_matches('?').starts_with("Decimal<") {
        return None;
    }
    let inner = aggregate["ty"].as_str()?.strip_prefix("Decimal<")?.strip_suffix('>')?;
    let (p, s) = inner.split_once(',')?;
    Some((p.parse().ok()?, s.parse().ok()?))
}

fn decimal_avg_type(aggregate: &Value) -> Option<(u8, u8)> {
    if aggregate["release"] != "avg" {
        return None;
    }
    crate::scalar::decimal_type(aggregate["ty"].as_str()?.strip_suffix('?')?)
}

/// Bind a compiler-owned guard without silently discarding unmatched or duplicate arguments.
fn aggregate_guard(cx: &mut Ctx<'_>, access: &Value, invocation: &Value, outer: &Env) -> Result<String, Reject> {
    let params = access["params"].as_array().ok_or_else(|| internal("aggregate guard parameters missing".into()))?;
    let args = invocation["args"].as_array().ok_or_else(|| internal("aggregate guard arguments missing".into()))?;
    if params.len() != args.len() {
        return Err(internal("aggregate guard argument count mismatch".into()));
    }
    let mut env = Env::default();
    for (parameter, arg) in params.iter().zip(args) {
        let name = parameter[0].as_str().filter(|name| !name.is_empty()).ok_or_else(|| internal("aggregate guard parameter missing".into()))?;
        let handle = cx.handle(arg, outer).map_err(internal)?;
        if env.vars.insert(name.to_string(), handle).is_some() {
            return Err(internal("duplicate aggregate guard parameter".into()));
        }
    }
    cx.cond(&access["body"], &env).map_err(internal)
}

fn aggregate_value_expr(
    facts: &Value,
    cx: &mut Ctx<'_>,
    aggregate: &Value,
    owner: &str,
    owner_alias: &str,
    owner_env: &Env,
) -> Result<(String, Value), Reject> {
    let source = aggregate["source"].as_str().filter(|source| facts["resources"][*source].is_object()).ok_or_else(|| internal("aggregate source missing".into()))?;
    let group_key = aggregate["groupKey"].as_str().ok_or_else(|| internal("aggregate group key missing".into()))?;
    let key_ty = facts["resources"][source]["fields"][group_key]["ty"].as_str().ok_or_else(|| internal("aggregate group key type missing".into()))?;
    if sqlgen::ref_target(key_ty) != Some(owner) {
        return Err(internal("aggregate group key target mismatch".into()));
    }
    let source_group_key = column(facts, source, group_key).ok_or_else(|| internal("aggregate group key column missing".into()))?;
    let owner_id = column(facts, owner, "id").ok_or_else(|| internal("aggregate owner identity missing".into()))?;
    let source_alias = cx.alias("g");
    let mut where_sql = format!("{} = {}", cx.qualified(&source_alias, &source_group_key), cx.qualified(owner_alias, &owner_id));
    if !aggregate["where"].is_null() {
        let source_env = Env { this: Some((source_alias.clone(), source.to_string())), ..Default::default() };
        where_sql = format!("{where_sql} AND {}", cx.cond(&aggregate["where"], &source_env).map_err(internal)?);
    }
    // 집계 원본은 원본 행 정책을 자동 상속하지 않고 sourceAccess로만 읽는다.
    let table = cx.table(source);
    let count = measured_subquery(facts, cx, aggregate, &source_alias, &table, &where_sql)?;
    let access_ref = aggregate["sourceAccess"]["ref"].as_str().unwrap_or("");
    let access = &facts["accesses"][access_ref];
    let (expression, guarded) = match access["kind"].as_str() {
        Some("totalOfVisible") => (count, false),
        Some("guard") => {
            let guard = aggregate_guard(cx, access, &aggregate["sourceAccess"], owner_env)?;
            (format!("CASE WHEN {guard} THEN {count} END"), true)
        }
        kind => return Err(internal(format!("집계 sourceAccess 종류 {kind:?} 미지원"))),
    };
    let ty = aggregate["ty"].as_str().filter(|ty| !ty.is_empty()).ok_or_else(|| internal("aggregate result type missing".into()))?;
    let output_type = out_ty(ty, guarded);
    Ok((expression, output_type))
}

fn aggregate_select_expr(
    facts: &Value,
    cx: &mut Ctx<'_>,
    aggregate: &Value,
    owner: &str,
    owner_alias: &str,
    owner_env: &Env,
) -> Result<(String, Value), Reject> {
    let (expression, output_type) = aggregate_value_expr(facts, cx, aggregate, owner, owner_alias, owner_env)?;
    let ty = aggregate["ty"].as_str().unwrap();
    // Decimal wire values remain strings, but numeric sort/filter uses the original SQL value.
    Ok((cx.json_scalar(ty, &expression), output_type))
}

fn aggregate_query_expr(facts: &Value, cx: &mut Ctx<'_>, res: &str, alias: &str, field: &str) -> Result<String, Reject> {
    if cx.dialect.is_mysql() {
        return rej("WIRE.UNSUPPORTED", "MySQL에서는 집계 filter/sort를 아직 지원하지 않음");
    }
    let rf = &facts["resources"][res];
    let a = &rf["aggregates"][field];
    let ty = a["ty"].as_str().unwrap_or("").trim_end_matches('?');
    if rf["exposeRead"]["select"][field] != "aggregate"
        || a["groupKey"].as_str().is_none()
        || !a["input"].as_array().is_some_and(|i| i.is_empty())
        || (ty != "Int" && crate::scalar::decimal_type(ty).is_none())
    {
        return rej("WIRE.FIELD_NOT_EXPOSED", format!("집계 `{field}`는 select된 행별 숫자 집계가 아님"));
    }
    let env = Env { this: Some((alias.to_string(), res.to_string())), ..Default::default() };
    let row = cx.cond(&rf["rowRead"], &env).map_err(internal)?;
    let (value, _) = aggregate_value_expr(facts, cx, a, res, alias, &env)?;
    // The optimizer may evaluate a filter before another WHERE condition. Do not
    // evaluate the aggregate for a hidden owner (including its overflow errors).
    Ok(format!("(CASE WHEN {row} THEN {value} END)"))
}

/// `check_value` for a value that belongs to a named field or input, so a refusal says which one.
fn check_field_value(facts: &Value, field: &str, ty: &str, v: &Value, wire: crate::id_wire::IdWire) -> Result<(String, &'static str), Reject> {
    check_value(facts, ty, v, wire).map_err(|error| if error.code == "WIRE.BAD_VALUE" { error.in_field(field) } else { error })
}

fn check_value(facts: &Value, ty: &str, v: &Value, wire: crate::id_wire::IdWire) -> Result<(String, &'static str), Reject> {
    let base = ty.trim_end_matches('?');
    if (wire != crate::id_wire::IdWire::Legacy || crate::id_wire::id_cast(facts, base) == "uuid")
        && (base.starts_with("Id<") || base.starts_with("Ref<"))
    {
        return crate::id_wire::parse_typed_id(facts, base, v, wire);
    }
    match (base, v) {
        // 응답 Id는 숫자라 요청도 숫자를 받는다. 숫자 문자열도 받는다(r4b F04).
        (b, Value::Number(n)) if (b.starts_with("Id<") || b.starts_with("Ref<")) && n.as_i64().is_some_and(|x| x >= 0) => {
            Ok((n.to_string(), "bigint"))
        }
        (b, Value::String(s))
            if (b.starts_with("Id<") || b.starts_with("Ref<")) && !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) && s.len() <= 18 =>
        {
            Ok((s.clone(), "bigint"))
        }
        _ => crate::scalar::parse(facts, base, v),
    }
}

/// Bind a declared scalar input using the common explicit-null contract.
/// A checked compiler-owned input descriptor. The runtime must not treat a
/// missing/malformed descriptor as an optional argument or silently overwrite
/// an earlier binding. The caller retains its ingress-specific error codes.
fn input_descriptors(declared: &[Value]) -> Result<Vec<(&str, &str, &Value)>, Reject> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(declared.len());
    for field in declared {
        let entry = field.as_array().filter(|entry| entry.len() == 3).ok_or_else(|| internal("invalid input descriptor".into()))?;
        let name = entry[0].as_str().filter(|name| !name.is_empty()).ok_or_else(|| internal("invalid input name".into()))?;
        let ty = entry[1].as_str().filter(|ty| !ty.is_empty()).ok_or_else(|| internal("invalid input type".into()))?;
        if !seen.insert(name) {
            return Err(internal("duplicate input descriptor".into()));
        }
        out.push((name, ty, field));
    }
    Ok(out)
}

/// The caller still owns required-key, unknown-key and range validation.
/// A nullable scalar null is a SQL NULL handle, not a missing input.
fn bind_scalar_input(
    cx: &mut Ctx<'_>, facts: &Value, name: &str, ty: &str, value: &Value, wire: crate::id_wire::IdWire,
) -> Result<Handle, Reject> {
    let bound = if value.is_null() && ty.ends_with('?') {
        "NULL".to_string()
    } else {
        let (value, cast) = check_field_value(facts, name, ty, value, wire)?;
        cx.params.bind(Some(value), cast)
    };
    Ok(match sqlgen::ref_target(ty) {
        Some(target) => Handle::Id { sql: bound, res: target.to_string() },
        None => Handle::Scalar(bound),
    })
}

/// Build a JSON object from distinct projection keys and their SQL expressions.
/// PostgreSQL accepts at most 100 arguments per function call (50 key/value
/// pairs). Preserve the existing JSON constructor and exact text encoding for
/// each chunk; unlike JSONB concatenation this retains nested JSON spelling
/// and projection order. Remove exactly the two outer braces, not repeated
/// braces or any bytes inside a value, and evaluate each expression only once.
fn json_object(dialect: Dialect, pairs: &[String]) -> String {
    const POSTGRES_PAIRS_PER_OBJECT: usize = 50;
    match dialect {
        Dialect::Postgres if pairs.len() > POSTGRES_PAIRS_PER_OBJECT => {
            let fragments: Vec<String> = pairs
                .chunks(POSTGRES_PAIRS_PER_OBJECT)
                .map(|chunk| format!("right(left(json_build_object({})::text, -1), -1)", chunk.join(", ")))
                .collect();
            format!("('{{' || {} || '}}')::json", fragments.join(" || ', ' || "))
        }
        Dialect::Postgres => format!("json_build_object({})", pairs.join(", ")),
        Dialect::MySql => format!("JSON_OBJECT({})", pairs.join(", ")),
    }
}

/// PostgreSQL은 ASC에서 NULL이 마지막, DESC에서 처음이다. MySQL은 반대라 같은 순서가 되도록 NULL 여부를 앞 정렬 키로 둔다.
fn order_term(dialect: Dialect, column_sql: &str, desc: bool) -> String {
    let dir = if desc { "DESC" } else { "ASC" };
    match dialect {
        Dialect::Postgres => format!("{column_sql} {dir}"),
        Dialect::MySql => format!("({column_sql} IS NULL) {dir}, {column_sql} {dir}"),
    }
}

pub fn plan_operation_authorization(facts: &Value, name: &str, input: &Value, caller: &Caller, wire: crate::id_wire::IdWire) -> Result<Plan, Reject> {
    plan_operation_authorization_in(Dialect::Postgres, facts, name, input, caller, wire)
}

pub fn plan_operation_authorization_in(
    dialect: Dialect,
    facts: &Value,
    name: &str,
    input: &Value,
    caller: &Caller,
    wire: crate::id_wire::IdWire,
) -> Result<Plan, Reject> {
    plan_operation_authorization_for(dialect, facts, &facts["operations"][name], input, caller, wire)
}

/// Same plan for an operation-shaped object that is not a registered operation. A workflow's signal contract (`signal.input`
/// plus `signal.allow`) has this shape: its input is the workflow input merged with the signal payload.
pub fn plan_operation_authorization_for(
    dialect: Dialect,
    facts: &Value,
    operation: &Value,
    input: &Value,
    caller: &Caller,
    wire: crate::id_wire::IdWire,
) -> Result<Plan, Reject> {
    let declared = operation["input"].as_array().ok_or(Reject { code: "WIRE.NOT_EXPOSED", msg: "operation 계약 없음".into() })?;
    let descriptors = input_descriptors(declared)?;
    let given = input.as_object().ok_or(Reject { code: "WIRE.BAD_VALUE", msg: "operation 입력은 객체".into() })?;
    let mut cx = Ctx::new(facts, caller.actor_id, &caller.now).with_dialect(dialect);
    let mut env = Env::default();
    for key in given.keys() {
        if !declared.iter().any(|field| field[0] == *key) {
            return rej("WIRE.BAD_VALUE", "operation에 선언되지 않은 입력");
        }
    }
    for (name, ty, field) in descriptors {
        let value = given.get(name).ok_or(Reject { code: "WIRE.BAD_VALUE", msg: "operation 입력 누락".into() })?;
        // A list is validated by the job's own input check. `allow` cannot read it (the compiler keeps it out of scope), so it
        // never becomes a SQL parameter.
        if ty.starts_with("List<") || ty.starts_with("Record<") {
            continue;
        }
        crate::scalar::validate_range(field, value, "WIRE.BAD_VALUE")?;
        let handle = bind_scalar_input(&mut cx, facts, name, ty, value, wire)?;
        env.input.insert(name.to_string(), handle);
    }
    let allow = cx.cond(&operation["allow"], &env).map_err(internal)?;
    // Even unused inputs need a text parameter type in PostgreSQL's parse phase. MySQL types a `?` by its use, so it needs no such row.
    let bindings = if dialect.is_mysql() {
        String::new()
    } else {
        (1..=cx.params.values.len()).map(|n| format!("${n}::text AS p{n}")).collect::<Vec<_>>().join(",")
    };
    let source = if bindings.is_empty() { String::new() } else { format!(" FROM (SELECT {bindings}) _aip_input") };
    let sql = format!("SELECT COALESCE(({allow}),false){source}");
    let (sql, params) = cx.params.finish_checked(sql)?;
    Ok(Plan { deps: deps_of_in(dialect, facts, &sql), sql, params, deadline_ms: 2000, output_type: json!({}), cost: 1, null_is_denied: false })
}

/// Build one server-owned SQL projection for a compiler-checked keyed native operation.
/// No caller-supplied selection, filter, predicate, SQL, or mutation is accepted here.
pub fn plan_native_keyed_operation(facts: &Value, name: &str, input: &Value, caller: &Caller, wire: crate::id_wire::IdWire) -> Result<Plan, Reject> {
    let operation = &facts["operations"][name];
    let native = &operation["nativePlan"];
    if native["kind"] != "keyed" {
        return rej("WIRE.NOT_EXPOSED", "checked native keyed plan 없음");
    }
    let source = native["resource"].as_str().ok_or(Reject { code: "WIRE.INTERNAL", msg: "native source 누락".into() })?;
    let key = &native["key"];
    let key_name = key["input"].as_str().ok_or(Reject { code: "WIRE.INTERNAL", msg: "native key 입력 누락".into() })?;
    let key_field =
        key["field"].as_str().filter(|field| *field == "id").ok_or(Reject { code: "WIRE.INTERNAL", msg: "native key는 id여야 함".into() })?;
    let declared = operation["input"].as_array().ok_or(Reject { code: "WIRE.NOT_EXPOSED", msg: "operation 입력 계약 없음".into() })?;
    let input_object = input.as_object().ok_or(Reject { code: "WIRE.BAD_VALUE", msg: "operation 입력은 객체".into() })?;
    if declared.len() != 1 || declared[0][0] != key_name || input_object.len() != 1 || !input_object.contains_key(key_name) {
        return rej("WIRE.BAD_VALUE", "native keyed 입력은 선언한 단일 key만 허용");
    }
    let ty = declared[0][1].as_str().ok_or(Reject { code: "WIRE.INTERNAL", msg: "native key 타입 누락".into() })?;
    if sqlgen::ref_target(ty) != Some(source) || ty.ends_with('?') {
        return rej("WIRE.INTERNAL", "native key 타입과 source 불일치");
    }
    let (bound, cast) = check_field_value(facts, key_name, ty, &input_object[key_name], wire)?;
    let mut cx = Ctx::new(facts, caller.actor_id, &caller.now);
    let key_param = cx.params.bind(Some(bound), cast);
    let alias = cx.alias("m");
    let env = Env { this: Some((alias.clone(), source.to_string())), ..Default::default() };
    let allow = cx.cond(&operation["allow"], &env).map_err(internal)?;
    let projections = native["projections"].as_object().ok_or(Reject { code: "WIRE.INTERNAL", msg: "native projections 누락".into() })?;
    let outputs = operation["output"].as_array().ok_or(Reject { code: "WIRE.INTERNAL", msg: "operation 출력 계약 없음".into() })?;
    if projections.len() != outputs.len() || outputs.is_empty() {
        return rej("WIRE.INTERNAL", "native projection 출력 계약 불일치");
    }
    let mut pairs = Vec::with_capacity(outputs.len() * 2);
    let mut output_fields = Map::new();
    for field in outputs {
        let output = field[0].as_str().ok_or(Reject { code: "WIRE.INTERNAL", msg: "native 출력 이름 누락".into() })?;
        let ty = field[1].as_str().ok_or(Reject { code: "WIRE.INTERNAL", msg: "native 출력 타입 누락".into() })?;
        let projection = projections.get(output).ok_or(Reject { code: "WIRE.INTERNAL", msg: "native 출력 projection 누락".into() })?;
        let mut value = match projection["kind"].as_str() {
            Some("path") => cx.value(&projection["value"], &env).map_err(internal)?,
            Some("predicate") => cx.cond(&projection["value"], &env).map_err(internal)?,
            _ => return rej("WIRE.INTERNAL", "native projection 종류 불일치"),
        };
        if let Some(when) = projection["when"].as_str() {
            let guard = projections
                .get(when)
                .filter(|p| p["kind"] == "predicate")
                .ok_or(Reject { code: "WIRE.INTERNAL", msg: "native when Bool predicate 누락".into() })?;
            let condition = cx.cond(&guard["value"], &env).map_err(internal)?;
            value = format!("CASE WHEN COALESCE(({condition}), false) THEN ({value}) ELSE NULL END");
        }
        pairs.push(format!("'{}', {}", output.replace('\'', "''"), cx.json_scalar(ty, &value)));
        let base = ty.trim_end_matches('?');
        output_fields.insert(output.to_string(), json!({"ty":base,"nullable":ty.ends_with('?'),"redactable":false}));
    }
    let sql = format!(
        "SELECT {} FROM {} {alias} WHERE {} = {key_param} AND COALESCE(({allow}), false)",
        json_object(cx.dialect, &pairs),
        cx.table(source),
        cx.qualified(&alias, key_field)
    );
    let (sql, params) = cx.params.finish(sql);
    Ok(Plan {
        deps: deps_of_in(Dialect::Postgres, facts, &sql),
        sql,
        params,
        deadline_ms: operation["deadlineMs"].as_u64().unwrap_or(2000).min(2000),
        output_type: json!({"rows":output_fields}),
        cost: 1,
        null_is_denied: true,
    })
}

pub fn plan_read(facts: &Value, req: &Value, caller: &Caller) -> Result<Plan, Reject> {
    plan_read_with_wire(facts, req, caller, crate::id_wire::IdWire::Legacy)
}

pub fn plan_read_with_wire(facts: &Value, req: &Value, caller: &Caller, wire: crate::id_wire::IdWire) -> Result<Plan, Reject> {
    plan_read_in(Dialect::Postgres, facts, req, caller, wire)
}

pub fn plan_read_in(dialect: Dialect, facts: &Value, req: &Value, caller: &Caller, wire: crate::id_wire::IdWire) -> Result<Plan, Reject> {
    let mut p = plan_read_inner(dialect, facts, req, caller, wire)?;
    p.deps = deps_of_in(dialect, facts, &p.sql);
    Ok(p)
}

const MAX_OR_CONDITIONS: usize = 10;
const MAX_OR_GROUPS: usize = 1;
const MAX_FILTER_CONDITIONS: usize = 32;

struct FilterContext<'a, 'b> {
    dialect: Dialect,
    facts: &'b Value,
    res: &'b str,
    rf: &'b Value,
    ex: &'b Value,
    cx: &'b mut Ctx<'a>,
    alias: &'b str,
    wire: crate::id_wire::IdWire,
    allow_aggregate_filters: bool,
    aggregate_filters: usize,
}

/// Scalar relationship expression. A missing or unreadable target is indistinguishable from NULL.
fn relation_query_expr(facts: &Value, cx: &mut Ctx<'_>, res: &str, alias: &str, path: &str) -> Result<(String, String), Reject> {
    let rf = &facts["resources"][res];
    let ex = &rf["exposeRead"];
    let (rel, field) = path.split_once('.').ok_or_else(|| internal("relation path missing".into()))?;
    let tr = &ex["traverse"][rel];
    let target = tr["target"].as_str().ok_or_else(|| internal("relation target missing".into()))?;
    let tf = &facts["resources"][target];
    let fty = tf["fields"][field]["ty"].as_str().ok_or_else(|| internal("relation field type missing".into()))?;
    let ref_ty = rf["fields"][rel]["ty"].as_str().unwrap_or("").trim_end_matches('?');
    if ref_ty != format!("Ref<{target}>")
        || !tr["select"].as_array().is_some_and(|v| v.iter().any(|f| f == field))
        || tf["exposeRead"]["select"][field] != "field"
        || !rf["fieldRead"][rel].is_null()
        || !tf["fieldRead"][field].is_null()
        || rf["fields"][rel].get("encrypted").is_some()
        || tf["fields"][field].get("encrypted").is_some()
        || ex["relationFields"][path] != fty
    {
        return rej("WIRE.POLICY_FIELD_NOT_FILTERABLE", "relation field is not an exposed unguarded scalar");
    }
    let base = fty.trim_end_matches('?');
    if !matches!(base, "Int" | "Bool" | "Text" | "Date" | "Time") && crate::scalar::decimal_type(base).is_none() {
        return rej("WIRE.UNSUPPORTED", "unsupported relation field type");
    }
    let fk = column(facts, res, rel).ok_or_else(|| internal("relation column missing".into()))?;
    let col = column(facts, target, field).ok_or_else(|| internal("relation target column missing".into()))?;
    let ta = cx.alias("rel");
    let env = Env { this: Some((ta.clone(), target.to_string())), ..Default::default() };
    let visible = cx.cond(&tf["rowRead"], &env).map_err(internal)?;
    let sql = format!(
        "(SELECT {} FROM {} {ta} WHERE {} = {} AND {visible})",
        cx.qualified(&ta, &col),
        cx.table(target),
        cx.qualified(&ta, "id"),
        cx.qualified(alias, &fk)
    );
    Ok((sql, fty.to_string()))
}

/// All equality predicates must match the same visible child, independent of projection order or limit.
fn relation_many_eq(
    facts: &Value,
    cx: &mut Ctx<'_>,
    res: &str,
    alias: &str,
    rel: &str,
    predicates: &[(&str, &Value)],
    wire: crate::id_wire::IdWire,
) -> Result<String, Reject> {
    let ex = &facts["resources"][res]["exposeRead"];
    let tm = &ex["traverseMany"][rel];
    let target = tm["target"].as_str().ok_or_else(|| internal("relation target missing".into()))?;
    let via = tm["via"].as_str().ok_or_else(|| internal("relation via missing".into()))?;
    let tf = &facts["resources"][target];
    let via_ty = tf["fields"][via]["ty"].as_str().unwrap_or("").trim_end_matches('?');
    if via_ty != format!("Ref<{res}>") || !tf["fieldRead"][via].is_null() || tf["fields"][via].get("encrypted").is_some() {
        return rej("WIRE.POLICY_FIELD_NOT_FILTERABLE", "relation via is not an unguarded reference");
    }
    let fk = column(facts, target, via).ok_or_else(|| internal("relation via column missing".into()))?;
    let ta = cx.alias("rel");
    let env = Env { this: Some((ta.clone(), target.to_string())), ..Default::default() };
    let visible = cx.cond(&tf["rowRead"], &env).map_err(internal)?;
    let mut terms = vec![format!("{} = {}", cx.qualified(&ta, &fk), cx.qualified(alias, "id")), visible];
    for (path, value) in predicates {
        let (relation, field) = path.split_once('.').ok_or_else(|| internal("relation path missing".into()))?;
        if relation != rel || !ex["relationFilter"].as_array().is_some_and(|v| v.iter().any(|x| x == &format!("{path}.eq"))) {
            return rej("WIRE.FILTER_NOT_ALLOWED", "sameChild requires declared equality paths of one to-many relation");
        }
        let ty = tf["fields"][field]["ty"].as_str().ok_or_else(|| internal("relation field type missing".into()))?;
        if !tm["select"].as_array().is_some_and(|v| v.iter().any(|f| f == field))
            || tf["exposeRead"]["select"][field] != "field"
            || !tf["fieldRead"][field].is_null()
            || tf["fields"][field].get("encrypted").is_some()
            || ex["relationFields"][*path] != ty
        {
            return rej("WIRE.POLICY_FIELD_NOT_FILTERABLE", "relation field is not an exposed unguarded scalar");
        }
        let base = ty.trim_end_matches('?');
        if !matches!(base, "Int" | "Bool" | "Text" | "Date" | "Time") && crate::scalar::decimal_type(base).is_none() {
            return rej("WIRE.UNSUPPORTED", "unsupported relation field type");
        }
        let col = column(facts, target, field).ok_or_else(|| internal("relation target column missing".into()))?;
        let (value, cast) = check_field_value(facts, field, ty, value, wire)?;
        let param = cx.params.bind(Some(value), cast);
        terms.push(format!("{} = {param}", cx.qualified(&ta, &col)));
    }
    Ok(format!("EXISTS (SELECT 1 FROM {} {ta} WHERE {})", cx.table(target), terms.join(" AND ")))
}

fn compile_filter_item(context: &mut FilterContext<'_, '_>, fo: &Map<String, Value>) -> Result<(String, String), Reject> {
    let FilterContext { dialect, facts, res, rf, ex, cx, alias: t, wire, allow_aggregate_filters, aggregate_filters } = context;
    keys(fo, &["field", "op", "value"], "filter")?;
    let (field, op) = (fo.get("field").and_then(Value::as_str).unwrap_or(""), fo.get("op").and_then(Value::as_str).unwrap_or(""));
    let key = format!("{field}.{op}");
    if field.contains('.') {
        if !*allow_aggregate_filters || dialect.is_mysql() {
            return rej("WIRE.FILTER_NOT_ALLOWED", "relation filter is supported only on PostgreSQL root reads");
        }
        if !ex["relationFilter"].as_array().is_some_and(|v| v.iter().any(|x| x == &key)) {
            return rej("WIRE.FILTER_NOT_ALLOWED", "relation filter is not declared");
        }
        if field.split_once('.').is_some_and(|(rel, _)| !ex["traverseMany"][rel].is_null()) {
            if op != "eq" {
                return rej("WIRE.FILTER_NOT_ALLOWED", "to-many relation filter supports eq only");
            }
            let rel = field.split_once('.').unwrap().0;
            let predicates = [(field, fo.get("value").unwrap_or(&Value::Null))];
            let pred = relation_many_eq(facts, cx, res, t, rel, &predicates, *wire)?;
            *aggregate_filters += 1;
            return Ok((key, pred));
        }
        let (expr, ty) = relation_query_expr(facts, cx, res, t, field)?;
        // The scalar subquery collapses missing, unreadable and visible NULL targets.
        // Never inspect the raw foreign key for this predicate.
        if op == "isNull" {
            let Some(value) = fo.get("value").and_then(Value::as_bool) else {
                return rej("WIRE.BAD_VALUE", "relation isNull requires a boolean");
            };
            let param = cx.params.bind(Some(value.to_string()), "boolean");
            *aggregate_filters += 1;
            return Ok((key, format!("(({expr} IS NULL) = {param})")));
        }
        let base = ty.trim_end_matches('?');
        if matches!(op, "contains" | "prefix") {
            if base != "Text" {
                return rej("WIRE.FILTER_NOT_ALLOWED", "relation text search requires Text");
            }
            let raw = fo.get("value").unwrap_or(&Value::Null);
            let (value, cast) = check_field_value(facts, field, &ty, raw, *wire)?;
            if op == "contains" && value.is_empty() {
                return rej("WIRE.BAD_VALUE", "contains 값은 비울 수 없음");
            }
            if value.chars().count() > MAX_CONTAINS_CHARS {
                return rej("WIRE.VALUE_TOO_LONG", "relation text search exceeds 200 characters");
            }
            let param = cx.params.bind(Some(value), cast);
            *aggregate_filters += 1;
            // Literal comparisons on the policy-aware scalar, never on the hidden row.
            let pred =
                if op == "contains" { format!("strpos({expr}, {param}) > 0") } else { format!("left({expr}, char_length({param})) = {param}") };
            return Ok((key, format!("({pred})")));
        }
        let sop = match op {
            "eq" => "=",
            "gte" | "lte" | "gt" | "lt" if matches!(base, "Int" | "Date" | "Time") || crate::scalar::decimal_type(base).is_some() => match op {
                "gte" => ">=",
                "lte" => "<=",
                "gt" => ">",
                _ => "<",
            },
            _ => return rej("WIRE.FILTER_NOT_ALLOWED", "unsupported relation filter operator"),
        };
        let (value, cast) = check_field_value(facts, field, &ty, fo.get("value").unwrap_or(&Value::Null), *wire)?;
        let param = cx.params.bind(Some(value), cast);
        *aggregate_filters += 1;
        return Ok((key, format!("({expr} {sop} {param})")));
    }
    if let Some(enc) = rf["fields"][field].get("encrypted") {
        if enc["lookup"] != "eq" || !matches!(op, "eq" | "in" | "isNull") {
            return rej(
                "WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE",
                format!("암호화 필드 `{field}`는 lookup: eq 선언과 eq·in·isNull 검색 외에는 질의할 수 없음"),
            );
        }
        if dialect.is_mysql() {
            return rej("WIRE.ADAPTER_UNSUPPORTED", "암호화 필드 검색은 PostgreSQL에서만 지원함");
        }
    }
    // 같은 조건을 반복하면 요청 크기만 커진다. 허용 목록 항목당 한 번만 받는다(R2B-03).
    let allowed_filters = ex["filter"].as_array().ok_or_else(|| internal("invalid exposed filter descriptors".into()))?;
    if !allowed_filters.iter().any(|x| x == &json!(key)) {
        let allowed = allowed_names(allowed_filters.iter().filter_map(Value::as_str));
        return rej("WIRE.FILTER_NOT_ALLOWED", format!("`{key}` 필터는 계약에 없음(선택 가능 여부와 별개). 허용: {allowed}"));
    }
    // facts가 sema를 거치지 않고 들어와도, 정책으로 가려지는 값이 filter 결과 유무로 새지 않게 막는다.
    if !rf["fieldRead"][field].is_null() {
        return rej("WIRE.POLICY_FIELD_NOT_FILTERABLE", format!("`{field}`에는 field read 정책이 있어 filter에 쓸 수 없음"));
    }
    if rf["fields"][field].is_null() && !rf["aggregates"][field].is_null() {
        if !*allow_aggregate_filters {
            return rej("WIRE.FILTER_NOT_ALLOWED", "집계 filter는 루트 read에서만 지원");
        }
        let sop = match op {
            "gte" => ">=",
            "lte" => "<=",
            "gt" => ">",
            "lt" => "<",
            _ => return rej("WIRE.FILTER_NOT_ALLOWED", "집계 filter는 gte/lte/gt/lt만 허용"),
        };
        let expr = aggregate_query_expr(facts, cx, res, t, field)?;
        let ty = rf["aggregates"][field]["ty"].as_str().unwrap_or("");
        let (value, cast) = check_field_value(facts, field, ty, fo.get("value").unwrap_or(&Value::Null), *wire)?;
        let param = cx.params.bind(Some(value), cast);
        *aggregate_filters += 1;
        return Ok((key, format!("({expr} {sop} {param})")));
    }
    let fty = rf["fields"][field]["ty"].as_str().ok_or_else(|| internal("filter field type missing".into()))?;
    let base_col = column(facts, res, field).ok_or_else(|| internal("filter column missing".into()))?;
    let col = if rf["fields"][field].get("encrypted").is_some() { format!("{base_col}__bidx") } else { base_col };
    let tcol = cx.qualified(t, &col);
    let raw = fo.get("value");
    if op == "eq" {
        crate::scalar::require_equality_filter_value(field, fty, raw.is_some())?;
    }
    let raw = raw.unwrap_or(&Value::Null);
    // Ref는 traverse와 같게 대상 행 정책을 통과한 경우에만 값이 있는 것으로 본다.
    // 아니면 traverse에서 null로 가린 대상 id를 eq/in으로 확인할 수 있다.
    let visible = match fty.trim_end_matches('?').strip_prefix("Ref<").and_then(|x| x.strip_suffix('>')) {
        Some(target) => {
            let ta = cx.alias("v");
            let tenv = Env { this: Some((ta.clone(), target.to_string())), ..Default::default() };
            let row = cx.cond(&facts["resources"][target]["rowRead"], &tenv).map_err(internal)?;
            Some(format!("EXISTS (SELECT 1 FROM {} {ta} WHERE {} = {tcol} AND {row})", cx.table(target), cx.qualified(&ta, "id")))
        }
        None => None,
    };
    let and_visible = |cond: String| match &visible {
        Some(v) => format!("({cond} AND {v})"),
        None => cond,
    };
    if op == "isNull" {
        // 값은 bool 하나. 조건 문자열(IS NULL)은 고정이고 true/false만 매개변수로 비교한다.
        let Value::Bool(b) = raw else { return rej("WIRE.BAD_VALUE", "isNull 값은 bool") };
        let p = cx.params.bind(Some(b.to_string()), "boolean");
        let is_null = match &visible {
            Some(v) => format!("({tcol} IS NULL OR NOT {v})"),
            None => format!("({tcol} IS NULL)"),
        };
        return Ok((key, format!("({is_null} = {p})")));
    }
    if op == "in" {
        let items = raw.as_array().ok_or(Reject { code: "WIRE.BAD_VALUE", msg: "in 값은 배열".into() })?;
        if items.is_empty() {
            return rej("WIRE.BAD_VALUE", "in 배열이 비었음. 조건이 없으면 필터를 빼야 함");
        }
        if items.len() > MAX_IN_VALUES {
            return rej("WIRE.IN_LIST_EXCEEDED", format!("in 배열 {}개 > 상한 {MAX_IN_VALUES}", items.len()));
        }
        // 같은 값은 한 번만 바인딩한다. 비교는 검사를 거친 정규 문자열 기준이라 `10`과 `"10"`은 같은 값이다.
        let mut seen = std::collections::HashSet::new();
        let mut marks = vec![];
        let encrypted = rf["fields"][field].get("encrypted").is_some();
        let mut tags = vec![];
        for item in items {
            let (v, cast) = check_field_value(facts, field, fty, item, *wire)?;
            if encrypted {
                if let Some(index) = encrypted_tags(res, field, fty, &v)? {
                    tags.extend(index);
                    continue;
                }
            }
            if seen.insert(v.clone()) {
                marks.push(cx.params.bind(Some(v), cast));
            }
        }
        if !tags.is_empty() {
            tags.sort();
            tags.dedup();
            let marks: Vec<String> = tags.into_iter().map(|tag| cx.params.bind(Some(tag), "text")).collect();
            return Ok((key, tag_match(cx, t, &base_col_of(facts, res, field), &marks)));
        }
        return Ok((key, and_visible(format!("({tcol} IN ({}))", marks.join(", ")))));
    }
    let (v, cast) = check_field_value(facts, field, fty, raw, *wire)?;
    if op == "eq" && rf["fields"][field].get("encrypted").is_some() {
        if let Some(tags) = encrypted_tags(res, field, fty, &v)? {
            let marks: Vec<String> = tags.into_iter().map(|tag| cx.params.bind(Some(tag), "text")).collect();
            return Ok((key, tag_match(cx, t, &base_col_of(facts, res, field), &marks)));
        }
    }
    if op == "fullText" {
        if !*allow_aggregate_filters || dialect.is_mysql() {
            return rej("WIRE.UNSUPPORTED", "fullText is supported only on PostgreSQL root reads");
        }
        if fty.trim_end_matches('?') != "Text" || ex["select"][field] != "field" {
            return rej("WIRE.FILTER_NOT_ALLOWED", "fullText requires an exposed unguarded Text field");
        }
        if v.trim().is_empty() {
            return rej("WIRE.BAD_VALUE", "fullText query cannot be blank");
        }
        if v.chars().count() > MAX_CONTAINS_CHARS {
            return rej("WIRE.VALUE_TOO_LONG", "fullText query exceeds 200 characters");
        }
        let p = cx.params.bind(Some(v), cast);
        // Server-fixed configuration and plain query parser; caller cannot supply tsquery syntax.
        *aggregate_filters += 1;
        return Ok((key, format!("(to_tsvector('pg_catalog.simple', {tcol}) @@ plainto_tsquery('pg_catalog.simple', {p}))")));
    }
    if op == "contains" {
        let Value::String(text) = raw else { return rej("WIRE.BAD_VALUE", "contains 값은 문자열") };
        if text.is_empty() {
            return rej("WIRE.BAD_VALUE", "contains 값은 비울 수 없음");
        }
        let n = text.chars().count();
        if n > MAX_CONTAINS_CHARS {
            return rej("WIRE.VALUE_TOO_LONG", format!("contains 값 {n}자 > 상한 {MAX_CONTAINS_CHARS}자"));
        }
        let p = cx.params.bind(Some(v), cast);
        // Preserve the original contract: wildcards and backslashes are literal. PostgreSQL strpos
        // is case-sensitive; MySQL LOCATE follows the column's collation, as it did before WBS 7.2.3.
        let cond = if dialect.is_mysql() { format!("(LOCATE({p}, {tcol}) > 0)") } else { format!("(strpos({tcol}, {p}) > 0)") };
        return Ok((key, and_visible(cond)));
    }
    if op == "like" {
        let Value::String(text) = raw else { return rej("WIRE.BAD_VALUE", "like 값은 문자열") };
        let n = text.chars().count();
        if n > MAX_CONTAINS_CHARS {
            return rej("WIRE.VALUE_TOO_LONG", format!("like 값 {n}자 > 상한 {MAX_CONTAINS_CHARS}자"));
        }
        // This is the source application's LIKE '%keyword%' contract: %, _ and backslash retain
        // native SQL LIKE behavior. PostgreSQL ILIKE ignores case using the database locale; it
        // does not reproduce MySQL accent- or width-insensitive collations.
        let p = cx.params.bind(Some(format!("%{v}%")), cast);
        let cond = if dialect.is_mysql() { format!("({tcol} LIKE {p})") } else { format!("({tcol} ILIKE {p})") };
        return Ok((key, and_visible(cond)));
    }
    if op == "prefix" {
        // contains와 같은 상한. 긴 값은 검색어가 아니라 비용만 키운다.
        let n = v.chars().count();
        if n > MAX_CONTAINS_CHARS {
            return rej("WIRE.VALUE_TOO_LONG", format!("prefix 값 {n}자 > 상한 {MAX_CONTAINS_CHARS}자"));
        }
        let p = cx.params.bind(Some(v), cast);
        // A prefix is a literal string; SQL wildcard and escape characters keep their meaning as text.
        let cond =
            if dialect.is_mysql() { format!("(LEFT({tcol}, CHAR_LENGTH({p})) = {p})") } else { format!("(left({tcol}, char_length({p})) = {p})") };
        return Ok((key, and_visible(cond)));
    }
    let sop = match op {
        "eq" => "=",
        "gte" => ">=",
        "lte" => "<=",
        "gt" => ">",
        "lt" => "<",
        _ => return rej("WIRE.FILTER_NOT_ALLOWED", format!("연산 `{op}` 미지원")),
    };
    let p = cx.params.bind(Some(v), cast);
    Ok((key, and_visible(format!("({tcol} {sop} {p})"))))
}

/// Blind-index tags of a validated filter value for an encrypted `lookup: eq` field, under every configured index key.
/// `None` when no tagger is installed (the earlier behaviour, unreachable by a product listener).
fn encrypted_tags(res: &str, field: &str, fty: &str, value: &str) -> Result<Option<Vec<String>>, Reject> {
    let Some(tagger) = crate::blind::installed() else { return Ok(None) };
    let base = fty.trim_end_matches('?');
    match tagger.tags(res, field, base, value) {
        Ok(tags) => Ok(Some(tags.all)),
        Err(aip_execution::blind_index::BlindError::Unsupported) => {
            rej("WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE", format!("`{res}.{field}`({base})는 동등 검색 색인을 지원하지 않음"))
        }
        Err(aip_execution::blind_index::BlindError::Unavailable) => rej("WIRE.ENCRYPTION_UNAVAILABLE", "색인 키를 사용할 수 없음"),
    }
}

fn base_col_of(facts: &Value, res: &str, field: &str) -> String {
    column(facts, res, field).unwrap_or_default()
}

/// Equality on tags. While an index key rotation is staged the same tags are also searched in the staging column.
fn tag_match(cx: &mut Ctx, t: &str, base_col: &str, marks: &[String]) -> String {
    let list = marks.join(", ");
    let primary = cx.qualified(t, &format!("{base_col}__bidx"));
    if crate::blind::installed().is_some_and(|tagger| tagger.rotating()) {
        let staged = cx.qualified(t, &format!("{base_col}__bidx_next"));
        format!("({primary} IN ({list}) OR {staged} IN ({list}))")
    } else {
        format!("({primary} IN ({list}))")
    }
}

fn compile_same_child(context: &mut FilterContext<'_, '_>, fo: &Map<String, Value>) -> Result<String, Reject> {
    keys(fo, &["sameChild"], "sameChild group")?;
    if !context.allow_aggregate_filters || context.dialect.is_mysql() {
        return rej("WIRE.FILTER_NOT_ALLOWED", "sameChild requires PostgreSQL root read");
    }
    let items = fo["sameChild"].as_array().ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "sameChild must be an array".into() })?;
    if !(2..=MAX_OR_CONDITIONS).contains(&items.len()) {
        return rej("WIRE.OR_LIST_EXCEEDED", "sameChild requires 2 to 10 predicates");
    }
    let mut predicates = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut relation = None;
    for item in items {
        let o = item.as_object().ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "sameChild item must be an object".into() })?;
        keys(o, &["field", "op", "value"], "sameChild item")?;
        let path = o.get("field").and_then(Value::as_str).unwrap_or("");
        let rel = path.split_once('.').map(|(r, _)| r).unwrap_or("");
        if o.get("op").and_then(Value::as_str) != Some("eq") || context.ex["traverseMany"][rel].is_null() || relation.is_some_and(|r| r != rel) {
            return rej("WIRE.FILTER_NOT_ALLOWED", "sameChild requires equality on one declared to-many relation");
        }
        if !seen.insert(path) {
            return rej("WIRE.DUPLICATE", "sameChild field repeated");
        }
        relation = Some(rel);
        predicates.push((path, o.get("value").unwrap_or(&Value::Null)));
    }
    context.aggregate_filters += predicates.len();
    relation_many_eq(context.facts, context.cx, context.res, context.alias, relation.unwrap_or(""), &predicates, context.wire)
}

fn compile_filters(context: &mut FilterContext<'_, '_>, fl: &Value) -> Result<Vec<String>, Reject> {
    let mut wh = vec![];
    let mut seen_filter = std::collections::HashSet::new();
    let filters = fl.as_array().ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "filter 배열".into() })?;
    let mut or_groups = 0usize;
    let mut conditions = 0usize;
    for f in filters {
        let fo = f.as_object().ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "filter 항목은 객체".into() })?;
        if fo.contains_key("or") {
            or_groups += 1;
            let items = fo["or"].as_array().ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "or 값은 배열".into() })?;
            conditions = conditions.saturating_add(items.len());
        } else if let Some(group) = fo.get("sameChild") {
            let items = group.as_array().ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "sameChild must be an array".into() })?;
            conditions = conditions.saturating_add(items.len());
        } else {
            conditions = conditions.saturating_add(1);
        }
    }
    if or_groups > MAX_OR_GROUPS {
        return rej("WIRE.OR_LIST_EXCEEDED", format!("요청의 OR 그룹 수 {or_groups}개 > 상한 {MAX_OR_GROUPS}"));
    }
    if conditions > MAX_FILTER_CONDITIONS {
        return rej("WIRE.OR_LIST_EXCEEDED", format!("요청의 전체 filter 조건 수 {conditions}개 > 상한 {MAX_FILTER_CONDITIONS}"));
    }
    for f in filters {
        let fo = f.as_object().ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "filter 항목은 객체".into() })?;
        if fo.contains_key("or") {
            keys(fo, &["or"], "filter OR 조건")?;
            let or_items = fo["or"].as_array().ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "or 값은 배열".into() })?;
            if or_items.is_empty() {
                return rej("WIRE.BAD_VALUE", "or 배열이 비었음. 조건이 없으면 필터를 빼야 함");
            }
            if or_items.len() > MAX_OR_CONDITIONS {
                return rej("WIRE.OR_LIST_EXCEEDED", format!("or 조건 수 {}개 > 상한 {MAX_OR_CONDITIONS}", or_items.len()));
            }
            let mut or_parts = vec![];
            let mut or_seen = std::collections::HashSet::new();
            for item in or_items {
                let item_obj = item.as_object().ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "or 항목은 객체".into() })?;
                if item_obj.contains_key("or") {
                    return rej("WIRE.BAD_REQUEST", "중첩된 or 조건은 미지원");
                }
                let (k, cond) = compile_filter_item(context, item_obj)?;
                let item_sig = serde_json::to_string(item_obj).unwrap_or_default();
                if !or_seen.insert(item_sig) {
                    return rej("WIRE.DUPLICATE", format!("or 항목 중복: {k}"));
                }
                or_parts.push(cond);
            }
            wh.push(format!("({})", or_parts.join(" OR ")));
        } else if fo.contains_key("sameChild") {
            wh.push(compile_same_child(context, fo)?);
        } else {
            let (key, cond) = compile_filter_item(context, fo)?;
            if !seen_filter.insert(key.clone()) {
                return rej("WIRE.DUPLICATE", format!("filter `{key}` 중복"));
            }
            wh.push(cond);
        }
    }
    Ok(wh)
}

/// Bounded AND/OR/NOT tree. SQL three-valued logic is intentional; NOT NULL is unknown, not true.
fn compile_filter_tree(context: &mut FilterContext<'_, '_>, node: &Value, depth: usize, counts: &mut (usize, usize)) -> Result<String, Reject> {
    counts.0 += 1;
    if depth > 4 || counts.0 > 64 {
        return rej("WIRE.OR_LIST_EXCEEDED", "filterTree depth or node limit exceeded");
    }
    let o = node.as_object().ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "filterTree node must be an object".into() })?;
    for key in ["and", "or", "not"] {
        if let Some(children) = o.get(key) {
            keys(o, &[key], "filterTree group")?;
            if key == "not" {
                let sql = compile_filter_tree(context, children, depth + 1, counts)?;
                return Ok(format!("(NOT {sql})"));
            }
            let items = children.as_array().ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "filterTree group must be an array".into() })?;
            if items.is_empty() || items.len() > MAX_OR_CONDITIONS {
                return rej("WIRE.OR_LIST_EXCEEDED", "filterTree group must contain 1 to 10 children");
            }
            let mut parts = Vec::new();
            for child in items {
                parts.push(compile_filter_tree(context, child, depth + 1, counts)?);
            }
            return Ok(format!("({})", parts.join(if key == "and" { " AND " } else { " OR " })));
        }
    }
    counts.1 += 1;
    if counts.1 > MAX_FILTER_CONDITIONS {
        return rej("WIRE.OR_LIST_EXCEEDED", "filterTree leaf limit exceeded");
    }
    let field = o.get("field").and_then(Value::as_str).unwrap_or("");
    let op = o.get("op").and_then(Value::as_str).unwrap_or("");
    let key = format!("{field}.{op}");
    let ty = context.rf["fields"][field]["ty"].as_str().unwrap_or("").trim_end_matches('?');
    // NOT must not invert visibility checks on references or expose blind indexes.
    if !context.ex["treeFilter"].as_array().is_some_and(|v| v.iter().any(|x| x == &key))
        || context.ex["select"][field] != "field"
        || !context.rf["fieldRead"][field].is_null()
        || context.rf["fields"][field].get("encrypted").is_some()
        || !(matches!(ty, "Int" | "Text" | "Email" | "Url" | "Bool" | "Date" | "Time")
            || crate::scalar::decimal_type(ty).is_some()
            || ty.starts_with("Enum<"))
    {
        return rej("WIRE.FILTER_NOT_ALLOWED", "filterTree requires a declared exposed unguarded scalar filter");
    }
    compile_filter_item(context, o).map(|(_, sql)| sql)
}

fn plan_read_inner(dialect: Dialect, facts: &Value, req: &Value, caller: &Caller, wire: crate::id_wire::IdWire) -> Result<Plan, Reject> {
    let o = req.as_object().ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "요청은 객체".into() })?;
    if o.contains_key("aggregate") {
        return plan_aggregate(dialect, facts, o, caller, wire);
    }
    if o.contains_key("report") {
        if dialect.is_mysql() {
            return rej("WIRE.UNSUPPORTED", "grouped reports require PostgreSQL");
        }
        return grouped_report::plan_request(facts, o, caller);
    }
    if o.contains_key("window") {
        return window::plan_request(dialect, facts, o, caller, wire);
    }
    // offset 키는 정의 budget이 opt-in(maxOffset)했을 때만 허용한다. 선언이 없으면 알 수 없는 키다.
    let max_offset = facts["resources"][o.get("read").and_then(Value::as_str).unwrap_or("")]["exposeRead"]["budget"]["maxOffset"].as_i64();
    // after(keyset cursor)도 같은 방식으로 budget `cursor` 선언이 있을 때만 키를 연다.
    let cursor_on = facts["resources"][o.get("read").and_then(Value::as_str).unwrap_or("")]["exposeRead"]["budget"]["cursor"] == true;
    let mut allowed: Vec<&str> = vec!["read", "select", "filter", "sort", "limit"];
    let tree_on = facts["resources"][o.get("read").and_then(Value::as_str).unwrap_or("")]["exposeRead"]["budget"]["booleanFilter"] == true;
    if tree_on {
        allowed.push("filterTree");
    }
    if o.contains_key("filterTree") && o.contains_key("filter") {
        return rej("WIRE.BAD_REQUEST", "filter and filterTree are mutually exclusive");
    }
    if max_offset.is_some() {
        allowed.push("offset");
    }
    if cursor_on {
        allowed.push("after");
    }
    keys(o, &allowed, "read 요청")?;
    let res = o.get("read").and_then(Value::as_str).ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "read 필요".into() })?;
    let rf = &facts["resources"][res];
    if rf.is_null() {
        return rej("WIRE.UNKNOWN_RESOURCE", format!("`{res}` 없음"));
    }
    let ex = &rf["exposeRead"];
    if ex.is_null() {
        return rej("WIRE.NOT_EXPOSED", format!("`{res}`는 읽기 노출이 없음"));
    }
    if ex["rootQueryable"] != true {
        return rej("WIRE.NOT_ROOT_QUERYABLE", format!("`{res}`는 관계 대상 전용(budget 없음)"));
    }
    let budget = &ex["budget"];
    let mut cx = Ctx::new(facts, caller.actor_id, &caller.now).with_dialect(dialect);
    let t = "t".to_string();
    let env = Env { this: Some((t.clone(), res.to_string())), ..Default::default() };

    let sel = o.get("select").and_then(Value::as_array).ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "select 배열 필요".into() })?;
    if sel.is_empty() {
        return rej("WIRE.BAD_REQUEST", "select가 비었음");
    }
    let (mut cols, mut joins, mut out) = (vec![], vec![], Map::new());
    let (mut n_trav, mut n_agg, mut n_fp) = (0usize, 0usize, 0usize);
    // 1:N traverse가 부모 행 하나당 더하는 비용 합(자식 상한 x (1 + 자식 필드 정책 수)). 부모 limit를 곱해 estimate에 더한다.
    let mut many_cost = 0i64;
    let mut seen_sel = std::collections::HashSet::new();
    for s in sel {
        let key = match s {
            Value::String(f) => f.clone(),
            Value::Object(m) => m.keys().next().cloned().unwrap_or_default(),
            _ => String::new(),
        };
        if !seen_sel.insert(key.clone()) {
            return rej("WIRE.DUPLICATE", format!("select `{key}` 중복"));
        }
        match s {
            Value::String(f) => {
                let kind = ex["select"][f].as_str();
                match kind {
                    None => return rej("WIRE.FIELD_NOT_EXPOSED", format!("`{res}.{f}`는 계약에 열려 있지 않음. 서버 정의의 expose 변경이 필요")),
                    Some("aggregate") => {
                        let a = &rf["aggregates"][f];
                        let (expr, output_type) = aggregate_select_expr(facts, &mut cx, a, res, &t, &env)?;
                        cols.push((f.clone(), expr));
                        out.insert(f.clone(), output_type);
                        n_agg += 1;
                    }
                    Some(k) => {
                        let col = cx.qualified(&t, &column(facts, res, f).unwrap());
                        let fty = rf["fields"][f]["ty"].as_str().unwrap();
                        let guarded = ref_guarded(Some(k));
                        let policy = matches!(k, "fieldWithPolicy" | "refVisibleWithPolicy");
                        let mut expr = col.clone();
                        if guarded {
                            n_fp += 1;
                            expr = guard_ref(facts, &mut cx, fty, &col, &expr)?;
                        }
                        if policy {
                            n_fp += 1;
                            let c = cx.cond(&rf["fieldRead"][f], &env).map_err(internal)?;
                            expr = format!("CASE WHEN {c} THEN {expr} END");
                        }
                        cols.push((f.clone(), cx.json_scalar(fty, &expr)));
                        let mut meta = out_ty(fty, policy || guarded);
                        if cx.dialect.is_mysql() {
                            meta = crate::mysql_rows::scalar_output_type(facts, fty, meta);
                        }
                        if let Some(enc) = rf["fields"][f].get("encrypted") {
                            meta["encrypted"] = enc.clone();
                            meta["resource"] = json!(res);
                        }
                        out.insert(f.clone(), meta);
                    }
                }
            }
            Value::Object(m) if m.len() == 1 => {
                let (rel, sub) = m.iter().next().unwrap();
                let tr = &ex["traverse"][rel];
                if tr.is_null() && !ex["traverseMany"][rel].is_null() {
                    let (join, col_expr, ty, per_parent) = plan_traverse_many(facts, &mut cx, res, rel, sub, &t, budget)?;
                    joins.push(join);
                    cols.push((rel.clone(), col_expr));
                    out.insert(rel.clone(), ty);
                    many_cost += per_parent;
                    continue;
                }
                let mut counts =
                    TraverseCounts { max_depth: budget["depth"].as_i64().unwrap_or(1), traversals: n_trav, aggregates: n_agg, policies: n_fp };
                let (join, expr, ty) = plan_traverse_one(&mut cx, res, rel, sub, &t, 2, &mut counts)?;
                joins.push(join);
                cols.push((rel.clone(), expr));
                out.insert(rel.clone(), ty);
                n_trav = counts.traversals;
                n_agg = counts.aggregates;
                n_fp = counts.policies;
            }
            _ => return rej("WIRE.BAD_REQUEST", format!("select 항목 형식 오류 {s}")),
        }
    }
    if out.values().any(|v| v.get("encrypted").is_some()) {
        let id_col = cx.qualified(&t, &column(facts, res, "id").unwrap_or_else(|| "id".to_string()));
        cols.push(("__aip_id".to_string(), cx.json_scalar("String", &id_col)));
        out.insert("__aip_id".to_string(), json!({ "ty": "String", "nullable": true, "hidden": true }));
        for (_, m) in out.clone().iter() {
            if let Some(enc) = m.get("encrypted") {
                if enc["scope"]["kind"] == "ref" {
                    if let Some(ref_f) = enc["scope"]["field"].as_str() {
                        if !out.contains_key("__aip_scope") {
                            let ref_c = cx.qualified(&t, &column(facts, res, ref_f).unwrap_or_else(|| ref_f.to_string()));
                            cols.push(("__aip_scope".to_string(), cx.json_scalar("String", &ref_c)));
                            out.insert("__aip_scope".to_string(), json!({ "ty": "String", "nullable": true, "hidden": true }));
                        }
                    }
                }
            }
        }
    }
    let mut wh = vec![cx.cond(&rf["rowRead"], &env).map_err(internal)?];
    if let Some(fl) = o.get("filter") {
        let mut filter_context =
            FilterContext { dialect, facts, res, rf, ex, cx: &mut cx, alias: &t, wire, allow_aggregate_filters: true, aggregate_filters: 0 };
        let f_wh = compile_filters(&mut filter_context, fl)?;
        n_agg += filter_context.aggregate_filters;
        wh.extend(f_wh);
    }

    if let Some(tree) = o.get("filterTree") {
        let mut context =
            FilterContext { dialect, facts, res, rf, ex, cx: &mut cx, alias: &t, wire, allow_aggregate_filters: false, aggregate_filters: 0 };
        let mut counts = (0, 0);
        wh.push(compile_filter_tree(&mut context, tree, 1, &mut counts)?);
        // Count each tree leaf in the existing per-row estimated cost; never claim this bounds actual scans.
        n_fp += counts.1;
    }

    let mut order = vec![];
    // keyset 경계 계산용: (필드, 내림차순 여부). 마지막에 id 타이브레이커가 없으면 붙인다.
    let mut sort_keys: Vec<(String, bool)> = vec![];
    let mut relation_boundaries = std::collections::HashMap::new();
    let mut seen_sort = std::collections::HashSet::new();
    if let Some(sl) = o.get("sort") {
        for s in sl.as_array().ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "sort 배열".into() })? {
            let so = s.as_object().ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "sort 항목은 객체".into() })?;
            keys(so, &["field", "dir"], "sort")?;
            let f = so.get("field").and_then(Value::as_str).unwrap_or("");
            if !seen_sort.insert(f.to_string()) {
                return rej("WIRE.DUPLICATE", format!("sort `{f}` 중복"));
            }
            if rf["fields"][f].get("encrypted").is_some() {
                return rej("WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE", format!("암호화 필드 `{f}`는 sort에 쓸 수 없음"));
            }
            let relation_sort = ex["relationSort"].as_array().is_some_and(|v| v.iter().any(|x| x == f));
            if !relation_sort && !ex["sort"].as_array().unwrap().iter().any(|x| x == f) {
                let allowed = allowed_names(ex["sort"].as_array().unwrap().iter().filter_map(Value::as_str));
                return rej("WIRE.SORT_NOT_ALLOWED", format!("`{f}` 정렬은 계약에 없음(선택 가능 여부와 별개). 허용: {allowed}"));
            }
            if !rf["fieldRead"][f].is_null() {
                return rej("WIRE.POLICY_FIELD_NOT_FILTERABLE", format!("`{f}`에는 field read 정책이 있어 sort에 쓸 수 없음"));
            }
            let dir = match so.get("dir").and_then(Value::as_str).unwrap_or("asc") {
                "asc" => "ASC",
                "desc" => "DESC",
                d => return rej("WIRE.BAD_REQUEST", format!("정렬 방향 `{d}`")),
            };
            let sort_value = if relation_sort {
                if dialect.is_mysql() || (cursor_on && budget["nullableCursor"] != true) {
                    return rej("WIRE.CURSOR_FIELD_NOT_ALLOWED", "relation cursor requires PostgreSQL and nullableCursor");
                }
                n_trav += 1;
                let (expr, ty) = relation_query_expr(facts, &mut cx, res, &t, f)?;
                if cursor_on {
                    relation_boundaries.insert(f.to_string(), (expr.clone(), ty));
                }
                expr
            } else if rf["fields"][f].is_null() && !rf["aggregates"][f].is_null() {
                if cursor_on {
                    return rej("WIRE.CURSOR_FIELD_NOT_ALLOWED", "집계 sort는 cursor와 함께 쓸 수 없음");
                }
                n_agg += 1;
                aggregate_query_expr(facts, &mut cx, res, &t, f)?
            } else {
                cx.qualified(&t, &column(facts, res, f).ok_or_else(|| internal("sort 필드 없음".into()))?)
            };
            order.push(order_term(dialect, &sort_value, dir == "DESC"));
            sort_keys.push((f.to_string(), dir == "DESC"));
        }
    }
    // 같은 값이 많을 때 페이지가 흔들리지 않게 항상 id를 마지막 정렬 키로 둔다.
    order.push(format!("{} ASC", cx.qualified(&t, "id")));
    if !sort_keys.iter().any(|(f, _)| f == "id") {
        sort_keys.push(("id".to_string(), false));
    }

    if let Some(after) = o.get("after") {
        if o.contains_key("offset") {
            return rej("WIRE.CURSOR_WITH_OFFSET", "after와 offset은 함께 쓸 수 없음");
        }
        let am = after.as_object().ok_or(Reject { code: "WIRE.BAD_CURSOR", msg: "after는 객체".into() })?;
        // 키 집합은 이 요청의 sort 필드 + id와 정확히 같아야 한다. 호출자가 다른 필드로 경계를 짜 맞출 수 없다.
        let want: std::collections::BTreeSet<&str> = sort_keys.iter().map(|(f, _)| f.as_str()).collect();
        let have: std::collections::BTreeSet<&str> = am.keys().map(String::as_str).collect();
        if want != have {
            return rej("WIRE.BAD_CURSOR", format!("after 키는 sort 필드와 id여야 함: 기대 {want:?}, 받음 {have:?}"));
        }
        // Preserve the legacy non-null cursor contract. NULL boundaries require explicit opt-in.
        // Each key contributes its equality and strict-after predicate in the actual ORDER BY semantics.
        let nullable_cursor = budget["nullableCursor"] == true;
        let mut bounds: Vec<(String, String)> = vec![];
        for (f, desc) in &sort_keys {
            let (col, fty, nullable) = if let Some((expr, ty)) = relation_boundaries.get(f) {
                // A non-null target scalar still becomes NULL when the relation is absent or hidden.
                // Reuse the exact ORDER BY expression and its PostgreSQL parameter bindings.
                n_trav += 1;
                (expr.clone(), ty.as_str(), true)
            } else {
                let fty = rf["fields"][f.as_str()]["ty"].as_str().unwrap_or("");
                let nullable = fty.ends_with('?');
                if ex["select"][f.as_str()] != "field" || (nullable && !nullable_cursor) {
                    return rej("WIRE.CURSOR_FIELD_NOT_ALLOWED", format!("`{f}`는 cursor 경계로 쓸 수 없음(select에 없거나 nullable)"));
                }
                if !rf["fieldRead"][f.as_str()].is_null() {
                    return rej("WIRE.POLICY_FIELD_NOT_FILTERABLE", format!("`{f}`에는 field read 정책이 있어 cursor에 쓸 수 없음"));
                }
                if rf["fields"][f.as_str()].get("encrypted").is_some() {
                    return rej("WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE", format!("암호화 필드 `{f}`는 cursor 경계로 쓸 수 없음"));
                }
                let col = cx.qualified(&t, &column(facts, res, f).ok_or_else(|| internal("cursor column missing".into()))?);
                (col, fty, nullable)
            };
            let raw = &am[f.as_str()];
            let (equal, later) = if raw.is_null() && nullable {
                // ASC NULLS LAST: nothing strictly follows NULL on this key.
                // DESC NULLS FIRST: every non-null value follows NULL.
                (format!("{col} IS NULL"), if *desc { format!("{col} IS NOT NULL") } else { "FALSE".into() })
            } else {
                let (v, cast) = check_field_value(facts, f, fty, raw, wire)?;
                let p = cx.params.bind(Some(v), cast);
                let cmp = format!("{col} {} {p}", if *desc { "<" } else { ">" });
                let later = if nullable && !*desc { format!("({cmp} OR {col} IS NULL)") } else { cmp };
                (format!("{col} = {p}"), later)
            };
            bounds.push((equal, later));
        }
        // Lexicographic strict-after with NULL-aware prefix equality; id uniquely breaks ties.
        let mut ors = vec![];
        for i in 0..bounds.len() {
            let mut terms: Vec<String> = bounds[..i].iter().map(|(equal, _)| equal.clone()).collect();
            terms.push(bounds[i].1.clone());
            ors.push(format!("({})", terms.join(" AND ")));
        }
        wh.push(format!("({})", ors.join(" OR ")));
    }

    let max_rows = budget["rows"].as_i64().unwrap();
    let limit = match o.get("limit") {
        None => max_rows,
        Some(Value::Number(n)) if n.as_i64().is_some_and(|x| x >= 1) => n.as_i64().unwrap(),
        Some(v) => return rej("WIRE.BAD_VALUE", format!("limit {v}")),
    };
    if limit > max_rows {
        return rej("WIRE.ROWS_EXCEEDED", format!("limit {limit} > budget rows {max_rows}"));
    }
    let offset = match (o.get("offset"), max_offset) {
        (None, _) => None,
        (Some(Value::Number(n)), Some(max)) if n.as_i64().is_some_and(|x| x >= 0) => {
            let x = n.as_i64().unwrap();
            if x > max {
                return rej("WIRE.OFFSET_EXCEEDED", format!("offset {x} > budget offset {max}"));
            }
            Some(x)
        }
        (Some(v), _) => return rej("WIRE.BAD_VALUE", format!("offset {v}")),
    };
    let cost = estimate(limit, offset.unwrap_or(0), n_trav, n_agg, n_fp, many_cost)
        .ok_or_else(|| Reject { code: "WIRE.COST_EXCEEDED", msg: "추정 비용이 정수 범위를 초과함".into() })?;
    let max_cost = budget["cost"].as_i64().unwrap();
    if cost > max_cost {
        return rej("WIRE.COST_EXCEEDED", format!("추정 비용 {cost} > budget cost {max_cost}"));
    }
    let lp = cx.params.bind_count(limit, "bigint");
    let offset_sql = match offset {
        Some(x) => format!(" OFFSET {}", cx.params.bind_count(x, "bigint")),
        None => String::new(),
    };
    let obj: Vec<String> = cols.iter().map(|(k, v)| format!("'{k}', {v}")).collect();
    let projection = match dialect {
        Dialect::Postgres => format!("{}::text", json_object(dialect, &obj)),
        Dialect::MySql => format!("CAST({} AS CHAR CHARACTER SET utf8mb4)", json_object(dialect, &obj)),
    };
    let sql = format!(
        "SELECT {projection} FROM {} {t} {} WHERE {} ORDER BY {} LIMIT {lp}{offset_sql}",
        cx.table(res),
        joins.join(" "),
        wh.join(" AND "),
        order.join(", ")
    );
    let (sql, params) = cx.params.finish_checked(sql)?;
    Ok(Plan {
        sql,
        params,
        deadline_ms: budget["deadlineMs"].as_u64().unwrap(),
        output_type: json!({ "rows": out, "maxRows": limit }),
        cost,
        null_is_denied: false,
        deps: vec![],
    })
}

struct TraverseCounts {
    max_depth: i64,
    traversals: usize,
    aggregates: usize,
    policies: usize,
}

/// A to-one path reuses the same projection and visibility rules at every hop.
/// Nested edges require both the enclosing select allowlist and the target's own traverse declaration.
fn plan_traverse_one(
    cx: &mut Ctx<'_>,
    res: &str,
    rel: &str,
    sub: &Value,
    t: &str,
    depth: i64,
    counts: &mut TraverseCounts,
) -> Result<(String, String, Value), Reject> {
    let facts = cx.facts;
    let dialect = cx.dialect;
    let rf = &facts["resources"][res];
    let tr = &rf["exposeRead"]["traverse"][rel];
    if tr.is_null() {
        return rej("WIRE.TRAVERSE_NOT_ALLOWED", format!("`{res}.{rel}` 관계 탐색이 계약에 없음"));
    }
    let so = sub.as_object().ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "traverse 값은 객체".into() })?;
    keys(so, &["select"], "traverse")?;
    let tsel = so.get("select").and_then(Value::as_array).ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "traverse select 필요".into() })?;
    if depth > counts.max_depth || depth > 4 {
        return rej("WIRE.DEPTH_EXCEEDED", format!("관계 깊이 {depth} exceeds declared or hard limit"));
    }
    if depth > 2 && dialect.is_mysql() {
        return rej("WIRE.UNSUPPORTED", "nested to-one traversal requires PostgreSQL");
    }
    // Count every to-one edge, not only recursive calls: otherwise a root sibling
    // appended after 64 nested edges bypasses the hard request fan-out ceiling.
    if counts.traversals >= 64 {
        return rej("WIRE.COST_EXCEEDED", "to-one traversal count exceeds 64");
    }
    counts.traversals += 1;
    let target = tr["target"].as_str().filter(|target| facts["resources"][*target].is_object()).ok_or_else(|| internal("traverse target missing".into()))?;
    let selected = tr["select"].as_array().ok_or_else(|| internal("traverse selection descriptor missing".into()))?;
    let fk_ty = rf["fields"][rel]["ty"].as_str().ok_or_else(|| internal("traverse source reference missing".into()))?;
    if sqlgen::ref_target(fk_ty) != Some(target) {
        return Err(internal("traverse target does not match source reference".into()));
    }
    let tf = &facts["resources"][target];
    let ta = cx.alias("r");
    let tenv = Env { this: Some((ta.clone(), target.to_string())), ..Default::default() };
    let mut pairs = vec![];
    let mut nested_joins = vec![];
    let mut tout = Map::new();
    let mut seen_target = std::collections::HashSet::new();
    for x in tsel {
        if let Some(nested) = x.as_object() {
            if depth >= counts.max_depth || depth >= 4 {
                return rej("WIRE.DEPTH_EXCEEDED", "nested traversal exceeds the root depth budget");
            }
            if nested.len() != 1 {
                return rej("WIRE.BAD_REQUEST", "nested traverse requires exactly one relation");
            }
            let (name, selection) = nested.iter().next().unwrap();
            if !seen_target.insert(name.as_str()) {
                return rej("WIRE.DUPLICATE", format!("select `{name}` 중복"));
            }
            if !selected.iter().any(|f| f.as_str() == Some(name.as_str())) || tf["exposeRead"]["traverse"][name].is_null() {
                return rej("WIRE.TRAVERSE_NOT_ALLOWED", "nested relation must be allowed by both declared traversals");
            }
            let (join, expr, ty) = plan_traverse_one(cx, target, name, selection, &ta, depth + 1, counts)?;
            nested_joins.push(join);
            pairs.push(format!("'{name}', {expr}"));
            tout.insert(name.clone(), ty);
            continue;
        }
        let f = x.as_str().ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "traverse select는 문자열".into() })?;
        // 같은 필드를 반복하면 정책 없는 필드는 비용에 안 잡힌 채 SQL만 부풀고 json_build_object 인수 한도에 걸린다.
        if !seen_target.insert(f) {
            return rej("WIRE.DUPLICATE", format!("select `{f}` 중복"));
        }
        if !selected.iter().any(|y| y == f) {
            return rej("WIRE.FIELD_NOT_EXPOSED", format!("`{target}.{f}`는 `{res}.{rel}` 경로에 열려 있지 않음. 서버 정의 변경 필요"));
        }
        if tf["exposeRead"]["select"][f] == "aggregate" {
            let aggregate = &tf["aggregates"][f];
            let (expression, output_type) = aggregate_select_expr(facts, cx, aggregate, target, &ta, &tenv)?;
            pairs.push(format!("'{f}', {expression}"));
            tout.insert(f.to_string(), output_type);
            counts.aggregates += 1;
            continue;
        }
        let col = cx.qualified(&ta, &column(facts, target, f).ok_or_else(|| internal("traverse column missing".into()))?);
        let fty = tf["fields"][f]["ty"].as_str().ok_or_else(|| internal("traverse field type missing".into()))?;
        let redact = !tf["fieldRead"][f].is_null();
        let guarded = ref_guarded(tf["exposeRead"]["select"][f].as_str());
        let mut e = col.clone();
        if guarded {
            counts.policies += 1;
            e = guard_ref(facts, cx, fty, &col, &e)?;
        }
        if redact {
            counts.policies += 1;
            e = format!("CASE WHEN {} THEN {e} END", cx.cond(&tf["fieldRead"][f], &tenv).map_err(internal)?);
        }
        pairs.push(format!("'{f}', {}", cx.json_scalar(fty, &e)));
        let mut meta = out_ty(fty, redact || guarded);
        if cx.dialect.is_mysql() {
            meta = crate::mysql_rows::scalar_output_type(facts, fty, meta);
        }
        if let Some(enc) = tf["fields"][f].get("encrypted") {
            meta["encrypted"] = enc.clone();
            meta["resource"] = json!(target);
        }
        tout.insert(f.to_string(), meta);
    }
    if tout.values().any(|v| v.get("encrypted").is_some()) {
        let id_col = cx.qualified(&ta, &column(facts, target, "id").unwrap_or_else(|| "id".to_string()));
        pairs.push(format!("'__aip_id', {}", cx.json_scalar("String", &id_col)));
        tout.insert("__aip_id".to_string(), json!({ "ty": "String", "nullable": true, "hidden": true }));
        for (_, m) in tout.clone().iter() {
            if let Some(enc) = m.get("encrypted") {
                if enc["scope"]["kind"] == "ref" {
                    if let Some(ref_f) = enc["scope"]["field"].as_str() {
                        if !tout.contains_key("__aip_scope") {
                            let ref_c = cx.qualified(&ta, &column(facts, target, ref_f).unwrap_or_else(|| ref_f.to_string()));
                            pairs.push(format!("'__aip_scope', {}", cx.json_scalar("String", &ref_c)));
                            tout.insert("__aip_scope".to_string(), json!({ "ty": "String", "nullable": true, "hidden": true }));
                        }
                    }
                }
            }
        }
    }
    // 대상 resource의 행 정책을 다시 적용한다. 안 보이는 관계는 null이 된다.
    let row = cx.cond(&tf["rowRead"], &tenv).map_err(internal)?;
    // Traversal must not reveal a relation whose source reference
    // field is redacted, even when the target row itself is public.
    let origin = if rf["fieldRead"][rel].is_null() {
        "TRUE".to_string()
    } else {
        counts.policies += 1;
        let env = Env { this: Some((t.to_string(), res.to_string())), ..Default::default() };
        cx.cond(&rf["fieldRead"][rel], &env).map_err(internal)?
    };
    let fk = column(facts, res, rel).ok_or_else(|| internal("traverse source column missing".into()))?;
    let jv = cx.alias("j");
    let nested_from = if nested_joins.is_empty() { String::new() } else { format!(" {}", nested_joins.join(" ")) };
    let join = format!(
        "LEFT JOIN LATERAL (SELECT {} AS v FROM {} {ta}{nested_from} WHERE {} = {} AND ({origin}) AND ({row})) {jv} ON TRUE",
        json_object(dialect, &pairs),
        cx.table(target),
        cx.qualified(&ta, "id"),
        cx.qualified(t, &fk)
    );
    Ok((join, format!("{jv}.v"), json!({ "object": tout, "nullable": true, "reason": "대상 행 정책" })))
}

/// 1:N traverse 하나를 LEFT JOIN LATERAL로 만든다. (join SQL, select 열 식, 출력 타입, 부모 행당 비용)을 돌려준다.
/// 자식 행은 대상 resource의 rowRead로 먼저 거르고(안쪽), 상한은 그 뒤에 적용한다. 그래서 안 보이는 행이 상한을 차지하지 않는다.
/// fieldRead는 바깥 alias에서 CASE로 가린다. 정렬은 정의가 고정하고 id가 마지막 키라 결정적이다.
fn plan_traverse_many(
    facts: &Value,
    cx: &mut Ctx<'_>,
    res: &str,
    rel: &str,
    sub: &Value,
    t: &str,
    budget: &Value,
) -> Result<(String, String, Value, i64), Reject> {
    let tm = &facts["resources"][res]["exposeRead"]["traverseMany"][rel];
    let so = sub.as_object().ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "traverse 값은 객체".into() })?;
    // 정렬·필터·offset은 정의가 고정한다. 호출자가 고를 수 있는 것은 select와 더 작은 limit뿐이다.
    keys(so, &["select", "limit"], "traverse")?;
    let tsel = so.get("select").and_then(Value::as_array).ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "traverse select 필요".into() })?;
    if tsel.is_empty() {
        return rej("WIRE.BAD_REQUEST", "traverse select가 비었음");
    }
    // 자식의 자식은 이번 범위 밖이다. 중첩 select 항목은 모양과 무관하게 명시적으로 거부한다.
    if tsel.iter().any(|x| x.is_object()) {
        return rej("WIRE.NESTED_TRAVERSE_NOT_ALLOWED", format!("`{res}.{rel}` 안에서 관계를 다시 탐색할 수 없음(1:N traverse 중첩 금지)"));
    }
    let depth = budget["depth"].as_i64().unwrap_or(1);
    if depth < 2 {
        return rej("WIRE.DEPTH_EXCEEDED", format!("budget depth {depth}에서는 관계 탐색 불가"));
    }
    let def_limit = tm["limit"].as_i64().ok_or_else(|| internal("traverseMany limit 없음".into()))?;
    let limit = match so.get("limit") {
        None => def_limit,
        Some(Value::Number(n)) if n.as_i64().is_some_and(|x| x >= 1) => n.as_i64().unwrap(),
        Some(v) => return rej("WIRE.BAD_VALUE", format!("limit {v}")),
    };
    if limit > def_limit {
        return rej("WIRE.ROWS_EXCEEDED", format!("`{res}.{rel}` limit {limit} > 정의 상한 {def_limit}"));
    }
    let target = tm["target"].as_str().filter(|target| facts["resources"][*target].is_object()).ok_or_else(|| internal("traverseMany target missing".into()))?;
    let selected = tm["select"].as_array().ok_or_else(|| internal("traverseMany selection descriptor missing".into()))?;
    let tf = &facts["resources"][target];
    let (ta, ob) = (cx.alias("r"), cx.alias("o"));
    let inner_env = Env { this: Some((ta.clone(), target.to_string())), ..Default::default() };
    let outer_env = Env { this: Some((ob.clone(), target.to_string())), ..Default::default() };
    let (mut pairs, mut tout, mut n_fp) = (vec![], Map::new(), 0i64);
    let mut seen = std::collections::HashSet::new();
    for x in tsel {
        let f = x.as_str().ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "traverse select는 문자열".into() })?;
        if !seen.insert(f) {
            return rej("WIRE.DUPLICATE", format!("select `{f}` 중복"));
        }
        if !selected.iter().any(|y| y == f) {
            return rej("WIRE.FIELD_NOT_EXPOSED", format!("`{target}.{f}`는 `{res}.{rel}` 경로에 열려 있지 않음. 서버 정의 변경 필요"));
        }
        if tf["exposeRead"]["select"][f] == "aggregate" {
            return rej("WIRE.FIELD_NOT_EXPOSED", format!("`{target}.{f}`는 집계라 1:N traverse에서 쓸 수 없음"));
        }
        let col = cx.qualified(&ob, &column(facts, target, f).ok_or_else(|| internal("traverseMany column missing".into()))?);
        let fty = tf["fields"][f]["ty"].as_str().ok_or_else(|| internal("traverseMany field type missing".into()))?;
        let redact = !tf["fieldRead"][f].is_null();
        let guarded = ref_guarded(tf["exposeRead"]["select"][f].as_str());
        let mut e = col.clone();
        if guarded {
            n_fp += 1;
            e = guard_ref(facts, cx, fty, &col, &e)?;
        }
        if redact {
            n_fp += 1;
            e = format!("CASE WHEN {} THEN {e} END", cx.cond(&tf["fieldRead"][f], &outer_env).map_err(internal)?);
        }
        pairs.push(format!("'{f}', {}", cx.json_scalar(fty, &e)));
        let mut meta = out_ty(fty, redact || guarded);
        if cx.dialect.is_mysql() {
            meta = crate::mysql_rows::scalar_output_type(facts, fty, meta);
        }
        if let Some(enc) = tf["fields"][f].get("encrypted") {
            meta["encrypted"] = enc.clone();
            meta["resource"] = json!(target);
        }
        tout.insert(f.to_string(), meta);
    }
    if tout.values().any(|v| v.get("encrypted").is_some()) {
        let id_col = cx.qualified(&ob, &column(facts, target, "id").unwrap_or_else(|| "id".to_string()));
        pairs.push(format!("'__aip_id', {}", cx.json_scalar("String", &id_col)));
        tout.insert("__aip_id".to_string(), json!({ "ty": "String", "nullable": true, "hidden": true }));
        for (_, m) in tout.clone().iter() {
            if let Some(enc) = m.get("encrypted") {
                if enc["scope"]["kind"] == "ref" {
                    if let Some(ref_f) = enc["scope"]["field"].as_str() {
                        if !tout.contains_key("__aip_scope") {
                            let ref_c = cx.qualified(&ob, &column(facts, target, ref_f).unwrap_or_else(|| ref_f.to_string()));
                            pairs.push(format!("'__aip_scope', {}", cx.json_scalar("String", &ref_c)));
                            tout.insert("__aip_scope".to_string(), json!({ "ty": "String", "nullable": true, "hidden": true }));
                        }
                    }
                }
            }
        }
    }
    let row = cx.cond(&tf["rowRead"], &inner_env).map_err(internal)?;
    let via = tm["via"].as_str().ok_or_else(|| internal("traverseMany via missing".into()))?;
    let via_ty = tf["fields"][via]["ty"].as_str().ok_or_else(|| internal("traverseMany via type missing".into()))?;
    if sqlgen::ref_target(via_ty) != Some(res) {
        return Err(internal("traverseMany via target mismatch".into()));
    }
    let fk = column(facts, target, via).ok_or_else(|| internal("traverseMany via column missing".into()))?;
    let sort_col = column(facts, target, tm["sort"]["field"].as_str().unwrap_or("id")).ok_or_else(|| internal("traverseMany sort column missing".into()))?;
    let desc = tm["sort"]["desc"] == true;
    let dialect = cx.dialect;
    let lp = cx.params.bind_count(limit, "bigint");
    let jv = cx.alias("j");
    let inner_order = format!("{}, {}", order_term(dialect, &cx.qualified(&ta, &sort_col), desc), cx.qualified(&ta, "id"));
    let from = format!(
        "FROM (SELECT {ta}.* FROM {tbl} {ta} WHERE {} = {} AND {row} ORDER BY {inner_order} ASC LIMIT {lp}) {ob}",
        cx.qualified(&ta, &fk),
        cx.qualified(t, "id"),
        tbl = cx.table(target),
    );
    let join = match dialect {
        Dialect::Postgres => {
            let dir = if desc { "DESC" } else { "ASC" };
            let outer_sort = cx.qualified(&ob, &sort_col);
            let outer_id = cx.qualified(&ob, "id");
            format!(
                "LEFT JOIN LATERAL (SELECT coalesce(json_agg({projection} ORDER BY {outer_sort} {dir}, {outer_id} ASC), '[]'::json) AS v \
                 {from}) {jv} ON TRUE",
                projection = json_object(dialect, &pairs),
            )
        }
        // JSON_ARRAYAGG에는 ORDER BY가 없다. LIMIT가 붙은 파생 테이블은 병합되지 않고 정렬된 채 물질화되어 그 순서로 모인다.
        Dialect::MySql => {
            format!("LEFT JOIN LATERAL (SELECT COALESCE(JSON_ARRAYAGG({}), JSON_ARRAY()) AS v {from}) {jv} ON TRUE", json_object(dialect, &pairs))
        }
    };
    let ty = json!({ "array": tout, "nullable": false, "maxItems": limit, "reason": "대상 행 정책으로 줄어든 목록. 없으면 빈 배열" });
    Ok((join, format!("{jv}.v"), ty, limit.saturating_mul(1 + n_fp)))
}

fn plan_aggregate(dialect: Dialect, facts: &Value, o: &Map<String, Value>, caller: &Caller, wire: crate::id_wire::IdWire) -> Result<Plan, Reject> {
    let name = o.get("aggregate").and_then(Value::as_str).unwrap_or("");
    let (res, an) = name.split_once('.').ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "aggregate는 `Resource.name`".into() })?;
    let rf = &facts["resources"][res];
    if !rf["exposeAggregates"].as_array().is_some_and(|v| v.iter().any(|x| x == an)) {
        return rej("WIRE.NOT_EXPOSED", format!("`{name}`는 노출된 집계가 아님"));
    }
    let a = &rf["aggregates"][an];
    let caller_filter_allowed = match a["callerFilter"].as_str() {
        Some("none") => false,
        Some("read") => true,
        _ => return Err(internal("invalid aggregate callerFilter descriptor".into())),
    };
    if o.contains_key("filter") && !caller_filter_allowed {
        return rej("WIRE.FILTER_NOT_ALLOWED", "이 집계는 callerFilter를 허용하지 않음");
    }
    keys(o, if caller_filter_allowed { &["aggregate", "input", "filter"] } else { &["aggregate", "input"] }, "aggregate 요청")?;
    let mut cx = Ctx::new(facts, caller.actor_id, &caller.now).with_dialect(dialect);
    let empty = Map::new();
    let given = match o.get("input") {
        None => &empty,
        Some(Value::Object(input)) => input,
        Some(_) => return rej("WIRE.BAD_VALUE", "집계 input은 객체여야 함"),
    };
    let mut input = HashMap::new();
    let declared = a["input"].as_array().ok_or_else(|| internal("aggregate input descriptor missing".into()))?;
    let descriptors = input_descriptors(declared)?;
    for k in given.keys() {
        if !declared.iter().any(|d| d[0] == json!(k)) {
            let allowed = allowed_names(declared.iter().filter_map(|d| d[0].as_str()));
            return rej("WIRE.UNKNOWN_KEY", format!("집계 입력 `{k}` 없음. 허용: {allowed}"));
        }
    }
    for (n, ty, d) in descriptors {
        let v = given.get(n).ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: format!("입력 `{n}` 필요") })?;
        crate::scalar::validate_range(d, v, "WIRE.BAD_VALUE")?;
        let h = bind_scalar_input(&mut cx, facts, n, ty, v, wire)?;
        input.insert(n.to_string(), h);
    }
    let sa = &a["sourceAccess"];
    let access_name = sa["ref"].as_str().filter(|name| !name.is_empty()).ok_or_else(|| internal("aggregate access descriptor missing".into()))?;
    let acc = &facts["accesses"][access_name];
    if acc["kind"] != "guard" {
        return rej("WIRE.NOT_EXPOSED", "단독 집계는 guard access만 지원");
    }
    let outer = Env { this: None, vars: HashMap::new(), input: input.clone() };
    let guard = aggregate_guard(&mut cx, acc, sa, &outer)?;
    let src = a["source"].as_str().filter(|name| !name.is_empty()).ok_or_else(|| internal("aggregate source missing".into()))?;
    let rf_src = &facts["resources"][src];
    if !rf_src.is_object() {
        return Err(internal("aggregate source resource missing".into()));
    }
    let result_ty = a["ty"].as_str().filter(|ty| !ty.is_empty()).ok_or_else(|| internal("aggregate result type missing".into()))?;
    let al = cx.alias("s");
    let wenv = Env { this: Some((al.clone(), src.to_string())), vars: HashMap::new(), input };
    let mut wh_parts = vec![];
    if !a["where"].is_null() {
        let w_decl = cx.cond(&a["where"], &wenv).map_err(internal)?;
        wh_parts.push(w_decl);
    }
    if let Some(fl) = o.get("filter") {
        let ex = &rf_src["exposeRead"];
        if ex.is_null() {
            return rej("WIRE.FILTER_NOT_ALLOWED", format!("`{src}`에 exposeRead가 없어 filter를 적용할 수 없음"));
        }
        let mut filter_context = FilterContext {
            dialect,
            facts,
            res: src,
            rf: rf_src,
            ex,
            cx: &mut cx,
            alias: &al,
            wire,
            allow_aggregate_filters: false,
            aggregate_filters: 0,
        };
        let filter_wh = compile_filters(&mut filter_context, fl)?;
        wh_parts.extend(filter_wh);
    }
    let w = if wh_parts.is_empty() { "TRUE".to_string() } else { wh_parts.join(" AND ") };
    // guard가 거짓이면 NULL을 돌려 ACCESS_DENIED로 바꾼다. 없는 동아리와 남의 동아리를 같은 결과로 만든다.
    let table = cx.table(src);
    let measured = measured_subquery(facts, &mut cx, a, &al, &table, &w)?;
    let value = format!("(CASE WHEN {guard} THEN {measured} END)");
    // 단독 값은 JSON 문서 한 개로 읽는다. Decimal 합계가 `50.70` 그대로 나가면 숫자 50.7로 파싱되어 자릿수와 정밀도를 잃으므로 문자열로 만든다.
    let decimal = decimal_sum_type(facts, a).is_some();
    let sql = match dialect {
        Dialect::Postgres if decimal => format!("SELECT to_json({value}::text)::text"),
        Dialect::Postgres => format!("SELECT {value}::text"),
        Dialect::MySql => format!("SELECT CAST({value} AS CHAR CHARACTER SET utf8mb4)"),
    };
    let (sql, params) = cx.params.finish_checked(sql)?;
    // The public plan_read_in wrapper derives dependencies from final SQL
    // for every request kind, including standalone aggregates.
    Ok(Plan {
        sql,
        params,
        // C의 단독 집계 노출에는 budget이 없다. spike는 고정 2s를 쓰고 이 공백을 결과 문서에 남긴다.
        deadline_ms: 2000,
        output_type: json!({ "value": out_ty(result_ty, false) }),
        cost: 1,
        null_is_denied: true,
        deps: vec![],
    })
}

#[cfg(test)]
mod cost_tests {
    use super::estimate;

    #[test]
    fn cost_overflow_cannot_wrap_or_saturate_into_an_allowed_budget() {
        assert_eq!(estimate(5, 2, 1, 1, 1, 3), Some(37));
        assert_eq!(estimate(i64::MAX, 0, 0, 0, 0, 0), Some(i64::MAX));
        assert_eq!(estimate(i64::MAX, 1, 0, 0, 0, 0), None);
        assert_eq!(estimate(i64::MAX, 0, 1, 0, 0, 0), None);
        assert_eq!(estimate(i64::MAX, 0, 0, 0, 0, 1), None);
    }
}

#[cfg(test)]
mod operation_descriptor_tests {
    use super::*;
    use crate::id_wire::IdWire;

    #[test]
    fn malformed_or_duplicate_operation_input_descriptors_fail_closed() {
        let caller = Caller { actor_id: None, now: "2026-12-23T00:00:00Z".into() };
        for dialect in [Dialect::Postgres, Dialect::MySql] {
            for declared in [
                json!([null]),
                json!([["x"]]),
                json!([["x", 12, null]]),
                json!([["", "Int", null]]),
                json!([["x", "", null]]),
                json!([["x", "Int", null], ["x", "Int", null]]),
            ] {
                let facts = json!({"resources":{},"operations":{"test":{"input":declared,"allow":{"lit":true}}}});
                let input = if declared[0][0] == "x" { json!({"x":1}) } else { json!({}) };
                let error = plan_operation_authorization_in(dialect, &facts, "test", &input, &caller, IdWire::Legacy)
                    .err()
                    .expect("malformed descriptor must not authorize");
                assert_eq!(error.code, "WIRE.INTERNAL");
            }
            let facts = json!({"resources":{},"operations":{"test":{"input":[["x","Int",null]],"allow":{"lit":true}}}});
            assert!(plan_operation_authorization_in(dialect, &facts, "test", &json!({"x":1}), &caller, IdWire::Legacy).is_ok());
        }
    }
}

#[cfg(test)]
mod filter_descriptor_tests {
    use super::*;
    use crate::id_wire::IdWire;

    #[test]
    fn malformed_filter_metadata_returns_internal_without_bypassing_policy() {
        for dialect in [Dialect::Postgres, Dialect::MySql] {
            for (filter, fields, field_read, expected) in [
                (json!(null), json!({"x":{"ty":"Int"}}), json!({}), Some("WIRE.INTERNAL")),
                (json!(["x.eq"]), json!({}), json!({}), Some("WIRE.INTERNAL")),
                (json!(["x.eq"]), json!({"x":{"ty":"Int"}}), json!({"x":{"lit":false}}), Some("WIRE.POLICY_FIELD_NOT_FILTERABLE")),
                (json!([]), json!({"x":{"ty":"Int"}}), json!({}), Some("WIRE.FILTER_NOT_ALLOWED")),
                (json!(["x.eq"]), json!({"x":{"ty":"Int"}}), json!({}), None),
            ] {
                let facts = json!({"resources":{"R":{"fields":fields,"fieldRead":field_read,"exposeRead":{"filter":filter}}}});
                let rf = &facts["resources"]["R"];
                let mut cx = Ctx::new(&facts, None, "2026-12-23T00:00:00Z").with_dialect(dialect);
                let mut context = FilterContext {
                    dialect,
                    facts: &facts,
                    res: "R",
                    rf,
                    ex: &rf["exposeRead"],
                    cx: &mut cx,
                    alias: "t",
                    wire: IdWire::Legacy,
                    allow_aggregate_filters: true,
                    aggregate_filters: 0,
                };
                let request = json!({"field":"x","op":"eq","value":1});
                let result = compile_filter_item(&mut context, request.as_object().unwrap());
                assert_eq!(result.as_ref().err().map(|error| error.code), expected);
                if let Ok((key, _)) = result {
                    assert_eq!(key, "x.eq");
                    assert_eq!(cx.params.values, vec![Some("1".into())]);
                }
            }
        }
    }
}

#[cfg(test)]
mod data_descriptor_tests {
    use super::*;
    use crate::id_wire::IdWire;

    fn aggregate_facts() -> Value {
        json!({
            "resources":{
                "Report":{"exposeAggregates":["total"],"aggregates":{"total":{
                    "ty":"Int","input":[],"source":"Entry","callerFilter":"none","sourceAccess":{"ref":"allowed","args":[]},"release":"count","where":null
                }}},
                "Entry":{"rowRead":{"lit":true},"fields":{"id":{"ty":"Id<Entry>"}}}
            },
            "accesses":{"allowed":{"kind":"guard","params":[],"body":{"lit":true}}}
        })
    }

    #[test]
    fn standalone_aggregate_descriptor_failures_are_errors_not_panics() {
        let caller = Caller { actor_id: None, now: "2026-12-30T00:00:00Z".into() };
        let request = json!({"aggregate":"Report.total"});
        let edits: [fn(&mut Value); 9] = [
            |f| f["resources"]["Report"]["aggregates"]["total"]["input"] = Value::Null,
            |f| f["resources"]["Report"]["aggregates"]["total"]["input"] = json!([["x"]]),
            |f| f["resources"]["Report"]["aggregates"]["total"]["input"] = json!([["x","Int",null],["x","Int",null]]),
            |f| f["resources"]["Report"]["aggregates"]["total"]["callerFilter"] = json!("unknown"),
            |f| f["resources"]["Report"]["aggregates"]["total"]["source"] = json!("Missing"),
            |f| f["resources"]["Report"]["aggregates"]["total"]["sourceAccess"]["ref"] = Value::Null,
            |f| f["resources"]["Report"]["aggregates"]["total"]["sourceAccess"]["args"] = Value::Null,
            |f| f["accesses"]["allowed"]["params"] = json!([["x","Int"]]),
            |f| f["resources"]["Report"]["aggregates"]["total"]["ty"] = Value::Null,
        ];
        for dialect in [Dialect::Postgres, Dialect::MySql] {
            assert!(plan_read_in(dialect, &aggregate_facts(), &request, &caller, IdWire::Legacy).is_ok());
            for edit in edits {
                let mut facts = aggregate_facts();
                edit(&mut facts);
                assert_eq!(plan_read_in(dialect, &facts, &request, &caller, IdWire::Legacy).err().unwrap().code, "WIRE.INTERNAL");
            }
        }
    }

    #[test]
    fn malformed_traversal_descriptors_are_refused_without_changing_empty_projection() {
        let facts = json!({
            "resources":{
                "Parent":{"fields":{"child":{"ty":"Ref<Child>"}},"exposeRead":{"traverse":{"child":{"target":"Child","select":["id"]}}}},
                "Child":{"fields":{"id":{"ty":"Id<Child>"}},"exposeRead":{"select":{"id":"field"}},"rowRead":{"lit":true}}
            }
        });
        for dialect in [Dialect::Postgres, Dialect::MySql] {
            let mut cx = Ctx::new(&facts, None, "2026-12-30T00:00:00Z").with_dialect(dialect);
            let mut counts = TraverseCounts { max_depth: 2, traversals: 0, aggregates: 0, policies: 0 };
            assert!(plan_traverse_one(&mut cx, "Parent", "child", &json!({"select":[]}), "t", 1, &mut counts).is_ok());
            let mut corrupted = facts.clone();
            corrupted["resources"]["Parent"]["exposeRead"]["traverse"]["child"]["target"] = json!("Missing");
            let mut cx = Ctx::new(&corrupted, None, "2026-12-30T00:00:00Z").with_dialect(dialect);
            assert_eq!(plan_traverse_one(&mut cx, "Parent", "child", &json!({"select":["id"]}), "t", 1, &mut counts).err().unwrap().code, "WIRE.INTERNAL");
        }
    }
    #[test]
    fn grouped_aggregate_validates_group_key_and_guard_binding() {
        let facts = json!({
            "resources":{
                "Report":{"fields":{"id":{"ty":"Id<Report>"}}},
                "Entry":{"fields":{"report":{"ty":"Ref<Report>"}},"rowRead":{"lit":true}}
            },
            "accesses":{"allowed":{"kind":"guard","params":[],"body":{"lit":true}}}
        });
        let aggregate = json!({"source":"Entry","groupKey":"report","ty":"Int","release":"count","sourceAccess":{"ref":"allowed","args":[]}});
        for dialect in [Dialect::Postgres, Dialect::MySql] {
            let mut cx = Ctx::new(&facts, None, "2026-12-30T00:00:00Z").with_dialect(dialect);
            assert!(aggregate_value_expr(&facts, &mut cx, &aggregate, "Report", "t", &Env::default()).is_ok());
            for key in ["source", "groupKey", "ty"] {
                let mut invalid = aggregate.clone();
                invalid[key] = Value::Null;
                let mut cx = Ctx::new(&facts, None, "2026-12-30T00:00:00Z").with_dialect(dialect);
                assert_eq!(aggregate_value_expr(&facts, &mut cx, &invalid, "Report", "t", &Env::default()).err().unwrap().code, "WIRE.INTERNAL");
            }
            let mut invalid = aggregate.clone();
            invalid["sourceAccess"]["args"] = json!([{"lit":true}]);
            let mut cx = Ctx::new(&facts, None, "2026-12-30T00:00:00Z").with_dialect(dialect);
            assert_eq!(aggregate_value_expr(&facts, &mut cx, &invalid, "Report", "t", &Env::default()).err().unwrap().code, "WIRE.INTERNAL");
        }
    }

}
