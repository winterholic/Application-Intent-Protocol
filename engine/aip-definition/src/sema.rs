use crate::ast::*;
use crate::diag::{Diag, Span};
use crate::limits::{MAX_POLICY_EXPANDED_DEPTH, MAX_POLICY_EXPANDED_NODES, MAX_POLICY_PATH_SEGMENTS};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[path = "default_values.rs"]
mod default_values;

#[path = "refusal.rs"]
pub mod refusal;

#[path = "branch_step.rs"]
mod branch_step;

#[derive(Debug, Clone, PartialEq)]
pub enum Ty {
    Id(String),
    Text,
    Email,
    Url,
    Time,
    Date,
    Int,
    Decimal(u8, u8),
    Bool,
    Json,
    List(String, u8),
    Record(String),
    Int64,
    Float,
    Enum(String),
    Ref(String),
    Null,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TT {
    pub ty: Ty,
    pub nullable: bool,
}

impl TT {
    fn new(ty: Ty) -> TT {
        TT { ty, nullable: false }
    }
    pub fn show(&self) -> String {
        let s = match &self.ty {
            Ty::Id(r) => format!("Id<{r}>"),
            Ty::Text => "Text".into(),
            Ty::Email => "Email".into(),
            Ty::Url => "Url".into(),
            Ty::Time => "Time".into(),
            Ty::Date => "Date".into(),
            Ty::Int => "Int".into(),
            Ty::Decimal(precision, scale) => format!("Decimal<{precision},{scale}>"),
            Ty::Bool => "Bool".into(),
            Ty::Json => "Json".into(),
            Ty::List(element, max) => format!("List<{element},{max}>"),
            Ty::Record(descriptor) => descriptor.clone(),
            Ty::Int64 => "Int64".into(),
            Ty::Float => "Float".into(),
            Ty::Enum(e) => format!("Enum<{e}>"),
            Ty::Ref(r) => format!("Ref<{r}>"),
            Ty::Null => "Null".into(),
        };
        if self.nullable {
            format!("{s}?")
        } else {
            s
        }
    }
}

/// Canonical descriptor shared by the compiler and downstream validators.
pub fn list_type(ty: &str) -> Option<(&str, u8)> {
    let (element, max) = ty.strip_prefix("List<")?.strip_suffix('>')?.split_once(',')?;
    if !matches!(element, "Text" | "Int" | "Bool") || max.starts_with('0') || !max.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let max = max.parse::<u8>().ok()?;
    (1..=64).contains(&max).then_some((element, max))
}

pub type RecordField = (String, bool, String);

pub fn record_key(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= 64
        && bytes.next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !matches!(name, "__proto__" | "constructor" | "prototype")
}

/// Parse the canonical, bounded normalized descriptor, not arbitrary JSON schema.
pub fn record_type(ty: &str) -> Option<Vec<RecordField>> {
    fn parse(ty: &str, depth: u8) -> Option<Vec<RecordField>> {
        if depth > 2 || ty.len() > 16_384 {
            return None;
        }
        let body = ty.strip_prefix("Record<")?.strip_suffix('>')?;
        let fields: Vec<RecordField> = serde_json::from_str(body).ok()?;
        if fields.is_empty() || fields.len() > 8 || serde_json::to_string(&fields).ok()?.as_str() != body {
            return None;
        }
        if fields.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
            return None;
        }
        for (name, _, field_ty) in &fields {
            let base = field_ty.strip_suffix('?').unwrap_or(field_ty);
            if !record_key(name) {
                return None;
            }
            if matches!(base, "Text" | "Int" | "Bool") || list_type(base).is_some_and(|(_, max)| max <= 8) {
                continue;
            }
            parse(base, depth + 1)?;
        }
        Some(fields)
    }
    parse(ty, 1)
}

pub fn valid_email(s: &str) -> bool {
    if s.contains('\0') || s.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty() && !domain.is_empty() && !domain.starts_with('.') && !domain.ends_with('.') && domain.contains('.') && !domain.contains('@')
}

pub fn valid_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10
        || !b.is_ascii()
        || b[4] != b'-'
        || b[7] != b'-'
        || ![&b[..4], &b[5..7], &b[8..]].iter().all(|part| part.iter().all(u8::is_ascii_digit))
    {
        return false;
    }
    let number = |part: &[u8]| std::str::from_utf8(part).ok().and_then(|s| s.parse::<u32>().ok());
    let (Some(year), Some(month), Some(day)) = (number(&b[..4]), number(&b[5..7]), number(&b[8..])) else {
        return false;
    };
    if year == 0 || !(1..=12).contains(&month) {
        return false;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    (1..=days).contains(&day)
}

/// 형식이 맞는 Decimal 문자열이 0보다 큰지. 음수와 `0.00`은 증감 항이 될 수 없다.
fn decimal_is_positive(s: &str) -> bool {
    !s.starts_with('-') && s.bytes().any(|b| (b'1'..=b'9').contains(&b))
}

pub fn valid_decimal(s: &str, precision: u8, scale: u8) -> bool {
    if !(1..=38).contains(&precision) || scale > precision || s.len() > 41 || !s.is_ascii() {
        return false;
    }
    let unsigned = s.strip_prefix('-').unwrap_or(s);
    if unsigned.is_empty() || unsigned.starts_with('+') {
        return false;
    }
    let mut parts = unsigned.split('.');
    let integer = parts.next().unwrap_or_default();
    let fraction = parts.next();
    if parts.next().is_some() || integer.is_empty() || !integer.bytes().all(|b| b.is_ascii_digit()) || !(integer == "0" || !integer.starts_with('0'))
    {
        return false;
    }
    if let Some(fraction) = fraction {
        if scale == 0 || fraction.is_empty() || fraction.len() > usize::from(scale) || !fraction.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    let integer_digits = if integer == "0" { 0 } else { integer.len() };
    integer_digits <= usize::from(precision - scale)
}

/// A literal assignment can be rejected before SQL is generated when it cannot
/// satisfy a declared storage range. Text uses Unicode code-point length, the
/// same measurement as the runtime scalar check and managed char_length CHECK.
/// Keep encrypted text on its existing separate validation path.
fn literal_outside_range(resource: &Resource, field: &str, value: &Expr) -> Option<(i64, i64, i64, bool)> {
    let field = resource.fields.iter().find(|candidate| candidate.name == field)?;
    let (lo, hi) = field.ty.range?;
    let (measured, text) = match value {
        // Direct transition diagnostics historically check integer literals before type checking.
        Expr::Int(n, _) => (*n, false),
        Expr::Str(s, _) if field.ty.name == "Text" && field.ty.encrypted.is_none() => (i64::try_from(s.chars().count()).ok()?, true),
        _ => return None,
    };
    (measured < lo || measured > hi).then_some((lo, hi, measured, text))
}

/// 참조와 그 참조의 Id는 같은 행을 가리키므로 비교·인자 전달에서 호환으로 본다(spike 규칙).
fn same_target(a: &Ty, b: &Ty) -> bool {
    match (a, b) {
        (Ty::Id(x), Ty::Ref(y)) | (Ty::Ref(x), Ty::Id(y)) => x == y,
        _ => a == b,
    }
}

/// Assignment values share the same nullable target rule across transitions and effects.
fn assignment_compatible(value: &TT, target: &TT) -> bool {
    (same_target(&value.ty, &target.ty) && (!value.nullable || target.nullable)) || (value.ty == Ty::Null && target.nullable)
}

pub struct Output {
    pub execution: Value,
    pub metadata: Value,
    pub spans: Value,
    /// Non-blocking diagnostics for definitions that compile but have a documented privacy risk.
    pub advisories: Vec<Diag>,
}

struct Ctx<'a> {
    spec: &'a Spec,
    res: BTreeMap<&'a str, &'a Resource>,
    enums: BTreeMap<&'a str, &'a EnumDecl>,
    preds: BTreeMap<&'a str, &'a Predicate>,
    accesses: BTreeMap<&'a str, &'a Access>,
    limits: BTreeMap<&'a str, &'a Limit>,
    actor: Option<String>,
    diags: Vec<Diag>,
    advisories: Vec<Diag>,
}

#[derive(Clone, Default)]
struct Scope {
    this: Option<String>,
    in_exists: bool,
    allow_latest: bool,
    in_latest: bool,
    latest_target: Option<String>,
    vars: Vec<(String, TT)>,
    input: Vec<(String, TT)>,
    // Diagnostic context only: an effect guard still has no caller-input scope.
    conditional_effect_guard: bool,
}

const UNRESOLVED: &str = "DEF.UNRESOLVED_NAME";
/// A workflow that does not say `expire` lives one day; the most it may ask for is seven.
const DEFAULT_WORKFLOW_EXPIRE_MS: u64 = 86_400_000;
const MAX_WORKFLOW_EXPIRE_MS: u64 = 7 * 86_400_000;
const MAX_WORKFLOW_STEPS: usize = 32;
/// Upper bound of step instances one workflow can ever create (each fan-out counts its list bound).
const MAX_WORKFLOW_INSTANCES: usize = 256;
const MAX_WORKFLOW_PARALLEL: i64 = 16;
/// `expose apply`가 한 요청에서 다룰 수 있는 행 수의 상한.
const MAX_BULK_ROWS: i64 = 10_000;
/// 전이 하나가 받는 `input` 매개변수의 상한.
const MAX_TRANSITION_INPUTS: usize = 8;

/// Definition normalization can precede runtime support. Every product listener must enforce this
/// before binding or connecting; unknown encryption metadata must never become plaintext execution.
pub fn require_supported_runtime(facts: &Value) -> Result<(), Diag> {
    if facts["resources"].as_object().is_some_and(|resources| {
        resources
            .values()
            .any(|resource| resource["fields"].as_object().is_some_and(|fields| fields.values().any(|field| field.get("encrypted").is_some())))
    }) {
        return Err(Diag::new(
            "DEF.ENCRYPTION_RUNTIME_UNAVAILABLE",
            "암호화 저장·읽기·저널 경계는 아직 연결되지 않아 서비스를 실행할 수 없음",
            Span::default(),
        ));
    }
    Ok(())
}

pub fn analyze(spec: &Spec) -> Result<Output, Vec<Diag>> {
    let expanded = crate::preset::expand(spec)?;
    let spec: &Spec = &expanded;
    let mut cx = Ctx {
        spec,
        res: BTreeMap::new(),
        enums: BTreeMap::new(),
        preds: BTreeMap::new(),
        accesses: BTreeMap::new(),
        limits: BTreeMap::new(),
        actor: None,
        diags: vec![],
        advisories: vec![],
    };
    cx.collect();
    cx.diags.extend(crate::encryption::validate(spec));
    let execution = cx.build();
    if !cx.diags.is_empty() {
        return Err(cx.diags);
    }
    let (metadata, spans) = metadata_of(spec);
    for (code, msg, span) in crate::policy_advice::advise(spec, &execution) {
        cx.advisory(code, msg, span);
    }
    Ok(Output { execution, metadata, spans, advisories: cx.advisories })
}

fn metadata_of(spec: &Spec) -> (Value, Value) {
    let mut md = Map::new();
    let mut spans = Map::new();
    for r in &spec.resources {
        if let Some(d) = &r.docs {
            let anchor = format!("resource:{}", r.name);
            md.insert(anchor.clone(), json!({ "summary": d.summary, "visibility": d.visibility }));
            spans.insert(anchor, json!({ "line": d.span.line, "col": d.span.col }));
        }
    }
    (Value::Object(md), Value::Object(spans))
}

fn b_window_rows(budget: &Option<Budget>) -> Option<i64> {
    budget.as_ref().and_then(|b| b.window_rows)
}

impl<'a> Ctx<'a> {
    fn d(&mut self, code: &'static str, msg: impl Into<String>, span: Span) {
        self.diags.push(Diag::new(code, msg, span));
    }

    fn advisory(&mut self, code: &'static str, msg: impl Into<String>, span: Span) {
        self.advisories.push(Diag::new(code, msg, span));
    }

    /// JavaScript treats `__proto__` as the prototype accessor, not an own key, so a generated descriptor or SDK object
    /// would silently lose a member with that name. The definition may not use it.
    fn reserved_name(&mut self, name: &str, span: Span) {
        if name == "__proto__" {
            self.d("DEF.RESERVED_NAME", format!("이름 `{name}`은 예약되어 쓸 수 없음. 다른 이름을 쓴다"), span);
        }
    }

    fn collect(&mut self) {
        let mut names: BTreeSet<String> = BTreeSet::new();
        let spec = self.spec;
        let mut seen = |n: &str, sp: Span, diags: &mut Vec<Diag>| {
            if !names.insert(n.to_string()) {
                diags.push(Diag::new("DEF.DUPLICATE", format!("이름 `{n}` 중복 선언"), sp));
            }
        };
        for e in &spec.enums {
            seen(&e.name, e.span, &mut self.diags);
            self.reserved_name(&e.name, e.span);
            self.enums.insert(&e.name, e);
        }
        for r in &spec.resources {
            seen(&r.name, r.span, &mut self.diags);
            self.reserved_name(&r.name, r.span);
            self.res.insert(&r.name, r);
        }
        for operation in &spec.operations {
            seen(&operation.name, operation.span, &mut self.diags);
            self.reserved_name(&operation.name, operation.span);
        }
        for p in &spec.predicates {
            seen(&p.name, p.span, &mut self.diags);
            self.reserved_name(&p.name, p.span);
            self.preds.insert(&p.name, p);
        }
        for a in &spec.accesses {
            seen(&a.name, a.span, &mut self.diags);
            self.accesses.insert(&a.name, a);
        }
        for l in &spec.limits {
            seen(&l.name, l.span, &mut self.diags);
            self.limits.insert(&l.name, l);
        }
        self.diags.extend(validate_policy_expansion(spec));
        match &spec.actor {
            Some((a, _)) if a == "principal" && !self.res.contains_key("principal") => self.actor = Some(a.clone()),
            Some((a, sp)) if !self.res.contains_key(a.as_str()) => self.d("DEF.UNKNOWN_SYMBOL", format!("actor 대상 resource `{a}` 없음"), *sp),
            Some((a, _)) => self.actor = Some(a.clone()),
            None => self.d("DEF.MISSING_ITEM", "actor 선언 필요", Span::default()),
        }
    }

    fn type_of(&mut self, owner: Option<&str>, t: &TypeRef) -> Option<TT> {
        if let Some(encryption) = &t.encrypted {
            if owner.is_none() {
                self.d("DEF.ENCRYPTED_LOCATION_FORBIDDEN", "encrypted는 resource 필드에만 선언한다", encryption.span);
            }
            if t.database_default {
                self.d("DEF.ENCRYPTED_DEFAULT_DB_FORBIDDEN", "encrypted와 default database를 함께 쓸 수 없음", encryption.span);
            }
            if t.id_of || !matches!(t.name.as_str(), "Text" | "Email" | "Url" | "Decimal") {
                self.d("DEF.ENCRYPTED_TYPE_UNSUPPORTED", "암호화 선언은 Text/Email/Url/Decimal만 지원한다", encryption.span);
            }
        }
        if t.database_default && owner.is_none() {
            self.d("DEF.TYPE_MISMATCH", "default database는 resource 필드에만 선언한다", t.span);
        }
        self.default_outside_field(t, owner);
        let base = if t.id_of {
            if self.res.contains_key(t.name.as_str()) || (t.name == "principal" && self.principal_actor()) {
                Ty::Id(t.name.clone())
            } else {
                self.d("DEF.UNKNOWN_TYPE", format!("`{}.Id`의 resource 없음", t.name), t.span);
                return None;
            }
        } else {
            match t.name.as_str() {
                "Id" | "Uuid" => match owner {
                    Some(o) => Ty::Id(o.to_string()),
                    None => {
                        self.d("DEF.UNKNOWN_TYPE", "resource 밖에서 맨 `Id`는 대상이 없음. `X.Id`를 쓴다", t.span);
                        return None;
                    }
                },
                "Text" => Ty::Text,
                "Email" => Ty::Email,
                "Url" => Ty::Url,
                "Time" => Ty::Time,
                "Date" => Ty::Date,
                "Int" => Ty::Int,
                "Decimal" => match t.decimal {
                    Some((precision, scale)) => Ty::Decimal(precision, scale),
                    None => {
                        self.d("DEF.BAD_DECIMAL_TYPE", "Decimal은 precision과 scale이 필요. `Decimal(p,s)` 형식을 쓴다", t.span);
                        return None;
                    }
                },
                "Bool" => Ty::Bool,
                "Json" => Ty::Json,
                n if self.enums.contains_key(n) => Ty::Enum(n.to_string()),
                n if self.res.contains_key(n) => Ty::Ref(n.to_string()),
                n => {
                    self.d("DEF.UNKNOWN_TYPE", format!("알 수 없는 타입 `{n}`"), t.span);
                    return None;
                }
            }
        };
        if t.range.is_some() && !matches!(base, Ty::Text | Ty::Int) {
            self.d("DEF.TYPE_MISMATCH", "범위 제약은 Text/Int에만", t.span);
        }
        if let Some((lo, hi)) = t.range {
            if lo > hi || (base == Ty::Text && lo < 0) {
                self.d("DEF.BAD_RANGE", format!("만족할 수 없는 범위 {lo}..{hi}"), t.span);
            }
        }
        Some(TT { ty: base, nullable: t.nullable })
    }

    fn field_tt(&self, r: &str, f: &str) -> Option<TT> {
        if r == "principal" && f == "id" && self.principal_actor() {
            return Some(TT::new(Ty::Id("principal".into())));
        }
        let res = self.res.get(r)?;
        let fd = res.fields.iter().find(|x| x.name == f)?;
        // 여기서는 진단을 내지 않는다. 필드 타입 오류는 resource 검사에서 한 번만 낸다.
        let t = &fd.ty;
        let base = if t.id_of {
            Ty::Id(t.name.clone())
        } else {
            match t.name.as_str() {
                "Id" | "Uuid" => Ty::Id(r.to_string()),
                "Text" => Ty::Text,
                "Email" => Ty::Email,
                "Url" => Ty::Url,
                "Time" => Ty::Time,
                "Date" => Ty::Date,
                "Int" => Ty::Int,
                "Decimal" => Ty::Decimal(t.decimal?.0, t.decimal?.1),
                "Bool" => Ty::Bool,
                "Json" => Ty::Json,
                n if self.enums.contains_key(n) => Ty::Enum(n.to_string()),
                n => Ty::Ref(n.to_string()),
            }
        };
        Some(TT { ty: base, nullable: t.nullable })
    }

    fn params(&mut self, ps: &Params) -> (Vec<(String, TT)>, Value) {
        self.params_with_lists(ps, false)
    }

    fn params_with_lists(&mut self, ps: &Params, lists: bool) -> (Vec<(String, TT)>, Value) {
        let mut v = vec![];
        let mut j = vec![];
        let mut seen = BTreeSet::new();
        for (n, t) in ps {
            // 이름 바인딩이 앞 인자를 덮어쓰지 않게 매개변수·입출력 이름은 유일해야 한다(R2-02).
            if !seen.insert(n.clone()) {
                self.d("DEF.DUPLICATE", format!("매개변수·입출력 이름 `{n}` 중복"), t.span);
            }
            self.reserved_name(n, t.span);
            let typed = if lists && !t.id_of && t.range.is_none() && t.decimal.is_none() && t.encrypted.is_none() && !t.database_default {
                list_type(&t.name)
                    .map(|(element, max)| TT { ty: Ty::List(element.into(), max), nullable: t.nullable })
                    .or_else(|| record_type(&t.name).map(|_| TT { ty: Ty::Record(t.name.clone()), nullable: t.nullable }))
                    .or_else(|| {
                        // Do not reinterpret an existing resource or enum named Int64 or Float.
                        if self.res.contains_key(t.name.as_str()) || self.enums.contains_key(t.name.as_str()) {
                            return None;
                        }
                        let ty = match t.name.as_str() {
                            "Int64" => Ty::Int64,
                            "Float" => Ty::Float,
                            _ => return None,
                        };
                        Some(TT { ty, nullable: t.nullable })
                    })
            } else {
                None
            };
            if let Some(tt) = typed.or_else(|| self.type_of(None, t)) {
                // 범위 제약을 facts에 남긴다. 빠지면 다른 입출력 계약이 같은 digest가 된다(F04).
                j.push(json!([n, tt.show(), t.range.map(|(a, b)| json!([a, b]))]));
                v.push((n.clone(), tt));
            }
        }
        (v, Value::Array(j))
    }

    fn base_scope(&self) -> Scope {
        let mut s = Scope::default();
        if let Some(a) = &self.actor {
            s.vars.push(("actor".into(), TT::new(Ty::Ref(a.clone()))));
        }
        s
    }

    fn principal_actor(&self) -> bool {
        self.actor.as_deref() == Some("principal") && !self.res.contains_key("principal")
    }

    fn path(&self, segs: &[String], sp: Span, sc: &Scope) -> Result<(Value, TT), Diag> {
        let first = segs[0].as_str();
        let this_field = sc.this.as_ref().and_then(|t| self.field_tt(t, first));
        let var = sc.vars.iter().find(|(n, _)| n == first).map(|x| x.1.clone());
        let (root, mut tt, rest) = match first {
            "this" if sc.in_exists => {
                return Err(Diag::new(
                    "DEF.THIS_IN_EXISTS",
                    "exists 조건 안의 `this`는 안쪽 행으로 다시 묶여 `team = this.team`이 항상 참이 된다. 안쪽 필드는 맨 이름으로 쓰고, 바깥 행 값은 predicate 인자로 넘겨라",
                    sp,
                ));
            }
            "this" => match &sc.this {
                Some(t) => ("this".to_string(), TT::new(Ty::Ref(t.clone())), &segs[1..]),
                None => return Err(Diag::new(UNRESOLVED, "이 위치에는 `this`가 없음", sp)),
            },
            "input" => {
                let n = segs.get(1).ok_or_else(|| Diag::new("DEF.PARSE_EXPECTED", "`input.<이름>` 필요", sp))?;
                match sc.input.iter().find(|(x, _)| x == n) {
                    Some((_, t)) => (format!("input.{n}"), t.clone(), &segs[2..]),
                    None => {
                        let error = Diag::new("DEF.UNKNOWN_FIELD", format!("input에 `{n}` 없음"), sp);
                        return Err(if sc.conditional_effect_guard {
                            error.with_help("Transition input is not available inside a conditional update effect's `when` guard, even if declared. Declaring the input again does not make it available here.")
                        } else {
                            error
                        });
                    }
                }
            }
            _ => match (this_field, var) {
                (Some(_), Some(_)) => {
                    let why = if first == "actor" {
                        ". `actor`는 호출자 행을 가리키는 예약 이름이라 조건식에서 늘 변수로 풀린다. 필드는 `this.actor`로 쓰거나 필드 이름을 바꾼다"
                    } else {
                        ". 매개변수 이름을 바꾸거나 필드를 `this.`로 적는다"
                    };
                    return Err(Diag::new("DEF.AMBIGUOUS_NAME", format!("`{first}`가 필드와 변수 둘 다로 해석됨{why}"), sp));
                }
                (Some(t), None) => ("this".to_string(), t, &segs[1..]),
                (None, Some(t)) => (if first == "actor" { "actor".to_string() } else { format!("var.{first}") }, t, &segs[1..]),
                (None, None) => return Err(Diag::new(UNRESOLVED, format!("`{}`를 해석할 수 없음", segs.join(".")), sp)),
            },
        };
        let mut walked: Vec<String> = if root == "this" && first != "this" { vec![first.to_string()] } else { vec![] };
        if !walked.is_empty() {
            if let Some(owner) = &sc.this {
                self.reject_encrypted_path(owner, first, sp)?;
            }
        }
        for s in rest {
            let target = match &tt.ty {
                Ty::Ref(r) => r.clone(),
                _ => return Err(Diag::new("DEF.UNKNOWN_FIELD", format!("`{}` 타입에는 필드 `{s}`가 없음", tt.show()), sp)),
            };
            self.reject_encrypted_path(&target, s, sp)?;
            match self.field_tt(&target, s) {
                Some(f) => {
                    let nullable = tt.nullable || f.nullable;
                    tt = TT { ty: f.ty, nullable };
                }
                None => {
                    return Err(Diag::new("DEF.UNKNOWN_FIELD", format!("`{target}`에 필드 `{s}` 없음"), sp));
                }
            }
            walked.push(s.clone());
        }
        // `x.id`는 x가 가리키는 행 자체와 같다(V1-R5). 같은 의미가 다른 facts가 되지 않게 접는다(F05).
        if walked.last().map(String::as_str) == Some("id") {
            if let Ty::Id(r) = &tt.ty {
                walked.pop();
                tt = TT { ty: Ty::Ref(r.clone()), nullable: tt.nullable };
            }
        }
        Ok((json!({ "path": { "root": root, "segs": walked }, "ty": tt.show() }), tt))
    }

    fn reject_encrypted_path(&self, resource: &str, field: &str, span: Span) -> Result<(), Diag> {
        if self
            .res
            .get(resource)
            .is_some_and(|resource| resource.fields.iter().any(|candidate| candidate.name == field && candidate.ty.encrypted.is_some()))
        {
            return Err(Diag::new("DEF.ENCRYPTED_POLICY_EXPR_FORBIDDEN", "암호화 필드는 정책·표현식에서 참조할 수 없음", span));
        }
        Ok(())
    }

    fn expect(&self, e: &Expr, sc: &Scope, want: Option<&TT>) -> Result<(Value, TT), Diag> {
        if let (Expr::Str(value, _), Some(expected)) = (e, want) {
            match &expected.ty {
                Ty::Email if valid_email(value) => return Ok((json!({ "lit": value, "ty": "Email" }), TT::new(Ty::Email))),
                Ty::Date if valid_date(value) => return Ok((json!({ "lit": value, "ty": "Date" }), TT::new(Ty::Date))),
                Ty::Decimal(precision, scale) if valid_decimal(value, *precision, *scale) => {
                    let ty = format!("Decimal<{precision},{scale}>");
                    return Ok((json!({ "lit": value, "ty": ty }), TT::new(Ty::Decimal(*precision, *scale))));
                }
                Ty::Email | Ty::Date => {
                    return Err(Diag::new("DEF.BAD_VALUE", format!("`{}` 형식의 문자열 리터럴 필요", expected.show()), span_of(e)));
                }
                Ty::Decimal(_, _) => {
                    return Err(Diag::new("DEF.BAD_VALUE", format!("`{}` 형식의 문자열 리터럴 필요", expected.show()), span_of(e)));
                }
                _ => {}
            }
        }
        if let (Expr::Int(..), Some(TT { ty: Ty::Decimal(_, scale), .. })) = (e, want) {
            let sample = if *scale == 0 { "0".to_string() } else { format!("0.{}", "0".repeat(usize::from(*scale))) };
            return Err(Diag::new(
                "DEF.BAD_VALUE",
                format!("`{}` 값은 정수 리터럴이 아니라 따옴표 문자열로 씀(예: `\"{sample}\"`)", want.expect("matched").show()),
                span_of(e),
            ));
        }
        if let (Expr::Path(segs, sp), Some(TT { ty: Ty::Enum(en), .. })) = (e, want) {
            if segs.len() == 1 {
                match self.path(segs, *sp, sc) {
                    Err(d) if d.code == UNRESOLVED => {
                        let decl = self.enums[en.as_str()];
                        if decl.variants.contains(&segs[0]) {
                            return Ok((json!({ "enum": format!("{en}.{}", segs[0]) }), TT::new(Ty::Enum(en.clone()))));
                        }
                        return Err(Diag::new("DEF.UNKNOWN_SYMBOL", format!("`{en}`에 값 `{}` 없음", segs[0]), *sp));
                    }
                    other => return other,
                }
            }
        }
        self.ex(e, sc)
    }

    /// `f = f + 항`/`f = f - 항`. 잠근 행(전이 `to`) 또는 update 효과 대상 행 자신의 Int·Decimal 필드에 항 하나만 더하거나 뺀다.
    /// 항은 정수 리터럴(0 제외), Decimal 문자열 리터럴, `input.p`, 전이 대상 행의 같은 resource non-null 숫자 필드(`this.g`)뿐이다.
    /// 곱셈·나눗셈은 양의 Int 항 하나만 허용한다. Decimal 나눗셈은 정확한 결과만 허용한다. 덧셈·뺄셈은 2~4항까지, COALESCE는 허용하지 않는다.
    /// 정수 리터럴을 Int 필드에 쓰는 기존 형태는 계속 `{"increment": n}`으로 낸다(기존 정의의 facts 불변).
    #[allow(clippy::too_many_arguments)]
    fn arith(
        &self,
        target: &str,
        this_res: &str,
        f: &str,
        ft: &TT,
        op: &str,
        l: &Expr,
        r: &Expr,
        sp: Span,
        sc: &Scope,
        effect: bool,
    ) -> Result<Value, Diag> {
        let target_ok = !ft.nullable && matches!(ft.ty, Ty::Int | Ty::Decimal(_, _));
        if !target_ok {
            return Err(Diag::new("DEF.TYPE_MISMATCH", format!("증감 대입은 null이 아닌 Int·Decimal 필드만, `{f}`는 `{}`", ft.show()), sp));
        }
        // Keep existing single-term facts unchanged. Only bounded left-associated +/- chains are added.
        if matches!(l, Expr::Arith(..)) {
            if self.res.get(target).is_some_and(|t| t.field_read.iter().any(|x| x.0 == f)) {
                return Err(Diag::new("DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION", "compound arithmetic target is guarded", sp));
            }
            self.reject_encrypted_path(target, f, sp)?;
            let mut terms = vec![(op, r, sp)];
            let mut base = l;
            while let Expr::Arith(inner_op, left, right, inner_span) = base {
                terms.push((inner_op, right.as_ref(), *inner_span));
                base = left.as_ref();
                if terms.len() > 4 {
                    return Err(Diag::new("DEF.ARITH_NOT_ALLOWED", "compound arithmetic permits at most four terms", sp));
                }
            }
            let mut steps = Vec::new();
            for (operator, term, term_span) in terms.into_iter().rev() {
                if !matches!(operator, "+" | "-") || matches!(term, Expr::Arith(..)) {
                    return Err(Diag::new("DEF.ARITH_NOT_ALLOWED", "compound arithmetic permits only flat addition and subtraction", term_span));
                }
                let step = self.arith(target, this_res, f, ft, operator, base, term, term_span, sc, effect)?;
                if let Some(delta) = step["increment"].as_i64() {
                    let magnitude = delta.checked_abs().ok_or_else(|| Diag::new("DEF.BAD_RANGE", "compound increment magnitude", term_span))?;
                    if magnitude == 0 || !matches!(term, Expr::Int(n, _) if *n > 0) {
                        return Err(Diag::new("DEF.ARITH_NOT_ALLOWED", "compound terms must be positive", term_span));
                    }
                    steps.push(json!({"op": operator, "term": {"lit": magnitude}}));
                } else {
                    steps.push(step["arith"].clone());
                }
            }
            return Ok(json!({"arith": {"steps": steps}}));
        }
        let same = match l {
            Expr::Path(segs, _) if effect => segs.len() == 1 && segs[0] == f,
            Expr::Path(segs, _) => (segs.len() == 1 && segs[0] == f) || (segs.len() == 2 && segs[0] == "this" && segs[1] == f),
            _ => false,
        };
        let shape = "산술 대입은 자기 필드에서 시작하며 양의 항을 사용한다(덧셈·뺄셈 최대 4항, 곱셈·나눗셈 1항)";
        // 효과의 앞 `f`는 효과 대상 행의 필드다. 전이 행에도 같은 이름이 있으면 읽는 사람이 전이 행으로 오해하므로 받지 않는다.
        if effect && same && self.res.get(this_res).is_some_and(|t| t.fields.iter().any(|x| x.name == f)) {
            return Err(Diag::new(
                "DEF.AMBIGUOUS_NAME",
                format!(
                    "update 효과의 `{f}`는 갱신 대상 행의 필드인데 전이 행(`{this_res}`)에도 같은 이름이 있음. 항의 맨 이름과 `this.`는 전이 행에서만 풀린다. 필드 이름을 구분한다"
                ),
                sp,
            ));
        }
        if !same {
            let hint = if effect { "update 효과의 왼쪽 항은 갱신하는 필드 자신의 맨 이름이어야 함. " } else { "" };
            return Err(Diag::new("DEF.ARITH_NOT_ALLOWED", format!("{hint}{shape}"), sp));
        }
        if let (true, Expr::Int(n, _), Ty::Int, false) = (matches!(op, "+" | "-"), r, &ft.ty, effect) {
            if *n == 0 {
                return Err(Diag::new("DEF.ARITH_NOT_ALLOWED", shape, sp));
            }
            let delta = if op == "-" { n.checked_neg().ok_or_else(|| Diag::new("DEF.BAD_RANGE", "증감 값 범위", sp))? } else { *n };
            return Ok(json!({ "increment": delta }));
        }
        // 이하는 새 형태다. 가려진 필드는 결과 범위 오류로 값이 추론되므로 대상에도 항에도 쓰지 못한다.
        if self.res.get(target).is_some_and(|t| t.field_read.iter().any(|x| x.0 == f)) {
            return Err(Diag::new(
                "DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION",
                format!("`{f}`에는 field read 정책이 있어 가변 증감(`input`·필드·Decimal 항)의 대상이 될 수 없음(범위 오류로 값이 추론됨)"),
                sp,
            ));
        }
        self.reject_encrypted_path(target, f, sp)?;
        let (term, tt) = match r {
            Expr::Int(0, _) => return Err(Diag::new("DEF.ARITH_NOT_ALLOWED", shape, sp)),
            Expr::Int(n, _) if *n < 0 => {
                return Err(Diag::new("DEF.ARITH_NOT_ALLOWED", format!("항은 양수만 받는다(방향은 `+`·`-`로 정한다). {shape}"), sp));
            }
            Expr::Int(n, _) => (json!({ "lit": n }), TT::new(Ty::Int)),
            Expr::Str(value, _) if !decimal_is_positive(value) && matches!(ft.ty, Ty::Decimal(..)) => {
                return Err(Diag::new("DEF.ARITH_NOT_ALLOWED", format!("항은 양수만 받는다(방향은 `+`·`-`로 정한다). {shape}"), sp));
            }
            Expr::Str(value, _) => match &ft.ty {
                Ty::Decimal(precision, scale) if valid_decimal(value, *precision, *scale) => {
                    (json!({ "lit": value }), TT::new(Ty::Decimal(*precision, *scale)))
                }
                Ty::Decimal(..) => {
                    return Err(Diag::new("DEF.BAD_VALUE", format!("`{}` 형식의 문자열 리터럴 필요", ft.show()), span_of(r)));
                }
                _ => return Err(Diag::new("DEF.TYPE_MISMATCH", format!("`{f}`({})에 Decimal 항을 쓸 수 없음", ft.show()), span_of(r))),
            },
            Expr::Path(segs, psp) => {
                let (v, tt) = self.path(segs, *psp, sc)?;
                let root = v["path"]["root"].as_str().unwrap_or("");
                let walked = v["path"]["segs"].as_array().map_or(0, Vec::len);
                if let Some(name) = root.strip_prefix("input.").filter(|_| walked == 0) {
                    (json!({ "input": name }), tt)
                } else if root == "this" && walked == 1 {
                    let own = v["path"]["segs"][0].as_str().unwrap_or("");
                    if !effect && own == f {
                        return Err(Diag::new("DEF.ARITH_NOT_ALLOWED", format!("`{f} = {f} ± {f}`는 곱셈과 같아 받지 않음. {shape}"), sp));
                    }
                    if self.res.get(this_res).is_some_and(|t| t.field_read.iter().any(|x| x.0 == own)) {
                        return Err(Diag::new(
                            "DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION",
                            format!("증감 항 `{own}`에는 field read 정책이 있어 쓸 수 없음(결과로 가려진 값이 추론됨)"),
                            sp,
                        ));
                    }
                    // Both runtime paths reject nonpositive terms. An effect may have its own guard,
                    // so keep mixed ranges there but reject an entirely nonpositive declared range.
                    // Preserve the existing stricter rule for transition to and the unbounded Int contract.
                    let declared = self.res.get(this_res).and_then(|t| t.fields.iter().find(|x| x.name == own)).and_then(|x| x.ty.range);
                    if let Some((lo, hi)) = declared {
                        if (!effect && lo < 1) || (effect && hi < 1) {
                            return Err(Diag::new(
                                "DEF.BAD_RANGE",
                                format!(
                                    "증감 항 `{own}`의 범위 {lo}..{hi}가 양수 조건을 만족하지 않음. 항은 양수만 받는다(양의 상한과 적절한 하한을 선언한다). {shape}"
                                ),
                                sp,
                            ));
                        }
                    }
                    (json!({ "path": v["path"] }), tt)
                } else {
                    return Err(Diag::new("DEF.ARITH_NOT_ALLOWED", shape, sp));
                }
            }
            _ => return Err(Diag::new("DEF.ARITH_NOT_ALLOWED", shape, sp)),
        };
        // Decimal division must be exact at the declared scale; the writer rejects a remainder.
        if matches!(op, "*" | "/") && tt.ty != Ty::Int {
            return Err(Diag::new("DEF.TYPE_MISMATCH", "multiplication and division require an Int term", sp));
        }
        let fits = match (&ft.ty, &tt.ty) {
            (Ty::Int, Ty::Int) => true,
            (Ty::Decimal(..), Ty::Int) => true,
            (Ty::Decimal(_, scale), Ty::Decimal(_, term_scale)) => term_scale <= scale,
            _ => false,
        };
        if tt.nullable || !fits {
            let why = if tt.nullable {
                "null이 될 수 없는 항만 쓸 수 있음"
            } else {
                "Int 필드에는 Int 항, Decimal(p,s) 필드에는 Int 항 또는 소수 자릿수가 s 이하인 Decimal 항만 쓸 수 있음"
            };
            return Err(Diag::new("DEF.TYPE_MISMATCH", format!("`{f}`({}) {op} `{}`: {why}", ft.show(), tt.show()), sp));
        }
        Ok(json!({ "arith": { "op": op, "term": term } }))
    }

    fn bool_of(&self, e: &Expr, sc: &Scope) -> Result<Value, Diag> {
        let (v, t) = self.ex(e, sc)?;
        if t.ty != Ty::Bool {
            return Err(Diag::new("DEF.TYPE_MISMATCH", format!("조건식은 Bool이어야 함, `{}`", t.show()), span_of(e)));
        }
        Ok(v)
    }

    fn ex(&self, e: &Expr, sc: &Scope) -> Result<(Value, TT), Diag> {
        let b = TT::new(Ty::Bool);
        match e {
            Expr::Or(v) | Expr::And(v) => {
                let op = if matches!(e, Expr::Or(_)) { "or" } else { "and" };
                let args = v.iter().map(|x| self.bool_of(x, sc)).collect::<Result<Vec<_>, _>>()?;
                Ok((json!({ op: args }), b))
            }
            Expr::Not(x) => Ok((json!({ "not": self.bool_of(x, sc)? }), b)),
            Expr::Arith(_, _, _, sp) => Err(Diag::new(
                "DEF.ARITH_NOT_ALLOWED",
                "산술식은 transition `to`와 update 효과 값의 자기 필드 대입에서만 쓸 수 있음(덧셈·뺄셈 최대 4항, 곱셈·나눗셈 1항)",
                *sp,
            )),
            Expr::Cmp(op, l, r) => {
                let (lv, lt, rv, rt) = if matches!(l.as_ref(), Expr::Str(..)) {
                    let (rv, rt) = self.ex(r, sc)?;
                    let (lv, lt) = self.expect(l, sc, Some(&rt))?;
                    (lv, lt, rv, rt)
                } else {
                    match self.ex(l, sc) {
                        Ok((lv, lt)) => {
                            let (rv, rt) = self.expect(r, sc, Some(&lt))?;
                            (lv, lt, rv, rt)
                        }
                        Err(d) if d.code == UNRESOLVED => {
                            let (rv, rt) = self.ex(r, sc)?;
                            let (lv, lt) = self.expect(l, sc, Some(&rt))?;
                            (lv, lt, rv, rt)
                        }
                        Err(d) => return Err(d),
                    }
                };
                let sp = span_of(e);
                if lt.ty == Ty::Null || rt.ty == Ty::Null {
                    let other = if lt.ty == Ty::Null { &rt } else { &lt };
                    if !matches!(*op, "=" | "!=") {
                        return Err(Diag::new("DEF.TYPE_MISMATCH", "null은 = 또는 != 로만 비교", sp));
                    }
                    // 익명 요청에서 actor는 실제로 NULL이다. `actor != null`이 "로그인한 사용자"를 표현하는 유일한 방법이다.
                    let bare_actor = [l, r].iter().any(|x| matches!(x.as_ref(), Expr::Path(p, _) if p.len() == 1 && p[0] == "actor"));
                    if !other.nullable && !bare_actor {
                        return Err(Diag::new("DEF.NULL_COMPARE_NON_NULLABLE", format!("null이 될 수 없는 `{}`를 null과 비교", other.show()), sp));
                    }
                } else if !same_target(&lt.ty, &rt.ty) {
                    return Err(Diag::new("DEF.TYPE_MISMATCH", format!("`{}` {op} `{}`", lt.show(), rt.show()), sp));
                } else if !matches!(*op, "=" | "!=") && !matches!(lt.ty, Ty::Time | Ty::Date | Ty::Int | Ty::Decimal(_, _) | Ty::Text) {
                    // Native integer identities retain their numeric source order.
                    // UUID/shared/unknown key kinds stay fail-closed; same_target
                    // above also prevents comparing distinct identity namespaces.
                    let native_integer_identity = match &lt.ty {
                        Ty::Ref(resource) | Ty::Id(resource) => self
                            .res
                            .get(resource.as_str())
                            .and_then(|resource| resource.fields.iter().find(|field| field.name == "id"))
                            .is_some_and(|field| field.ty.name == "Id" && !field.ty.id_of),
                        _ => false,
                    };
                    if !native_integer_identity {
                        return Err(Diag::new("DEF.TYPE_MISMATCH", format!("`{}`는 크기 비교 불가", lt.show()), sp));
                    }
                }
                Ok((json!({ "cmp": op, "l": lv, "r": rv }), b))
            }
            Expr::In(l, items) => {
                let (lv, lt) = self.ex(l, sc)?;
                let mut iv = vec![];
                for it in items {
                    let (v, t) = self.expect(it, sc, Some(&lt))?;
                    if !same_target(&t.ty, &lt.ty) {
                        return Err(Diag::new("DEF.TYPE_MISMATCH", format!("in 목록 `{}` vs `{}`", lt.show(), t.show()), span_of(it)));
                    }
                    iv.push(v);
                }
                // in은 집합 소속이라 원소 순서를 정규화한다(F05).
                iv.sort_by_key(|v| v.to_string());
                iv.dedup();
                Ok((json!({ "in": lv, "items": iv }), b))
            }
            Expr::Path(segs, sp) => self.path(segs, *sp, sc),
            Expr::Null(_) => Ok((json!({ "lit": null }), TT { ty: Ty::Null, nullable: true })),
            Expr::Now(_) => Ok((json!({ "now": true }), TT::new(Ty::Time))),
            Expr::Int(n, _) => Ok((json!({ "lit": n }), TT::new(Ty::Int))),
            Expr::Bool(v, _) => Ok((json!({ "lit": v }), TT::new(Ty::Bool))),
            Expr::Str(s, _) => Ok((json!({ "lit": s }), TT::new(Ty::Text))),
            Expr::Call(n, args, sp) => {
                let p = match self.preds.get(n.as_str()) {
                    Some(p) => *p,
                    None => return Err(Diag::new("DEF.UNKNOWN_SYMBOL", format!("predicate `{n}` 없음"), *sp)),
                };
                self.args_against(n, &p.params, args, sc, *sp).map(|av| (json!({ "call": n, "args": av }), b))
            }
            Expr::Exists(r, cond, sp) => {
                if !self.res.contains_key(r.as_str()) {
                    return Err(Diag::new("DEF.UNKNOWN_SYMBOL", format!("resource `{r}` 없음"), *sp));
                }
                let mut inner = sc.clone();
                inner.this = Some(r.clone());
                inner.in_exists = true;
                let cv = self.bool_of(cond, &inner)?;
                // 정책 안 하위 조회는 서버 정의로서 대상 resource의 행 정책 없이 평가된다(spike 규칙, 명시 사실로 남김).
                Ok((json!({ "exists": r, "where": cv, "evaluatedAs": "serverPolicy" }), b))
            }
            Expr::Latest { resource, alias, where_, order_by, select, otherwise, span } => {
                if !sc.allow_latest {
                    return Err(Diag::new("DEF.UNSUPPORTED_EFFECT", "`latest`는 서버 update 효과의 값이나 대상 조건에서만 쓸 수 있음", *span));
                }
                if sc.in_latest {
                    return Err(Diag::new("DEF.UNSUPPORTED_EFFECT", "중첩 `latest` 선택은 지원하지 않음", *span));
                }
                let source =
                    self.res.get(resource.as_str()).ok_or_else(|| Diag::new("DEF.UNKNOWN_SYMBOL", format!("resource `{resource}` 없음"), *span))?;
                if sc.latest_target.as_deref() == Some(resource.as_str()) {
                    return Err(Diag::new(
                        "DEF.UNSUPPORTED_EFFECT",
                        "`latest` 조회 resource는 같은 update 효과의 갱신 대상일 수 없음(MySQL 이식성)",
                        *span,
                    ));
                }
                if alias == "this"
                    || alias == "actor"
                    || alias == "input"
                    || sc.vars.iter().any(|(name, _)| name == alias)
                    || sc.this.as_ref().is_some_and(|current| self.field_tt(current, alias).is_some())
                {
                    return Err(Diag::new("DEF.DUPLICATE", format!("`latest` 별칭 `{alias}`가 현재 이름과 충돌함"), *span));
                }
                let mut inner = sc.clone();
                inner.in_latest = true;
                inner.vars.push((alias.clone(), TT::new(Ty::Ref(resource.clone()))));
                let mut masked = Vec::new();
                for expression in [where_.as_ref(), order_by.as_ref(), select.as_ref()] {
                    self.latest_hidden_reads(expression, alias, resource, &mut masked);
                }
                masked.sort();
                masked.dedup();
                if let Some(field) = masked.first() {
                    return Err(Diag::new(
                        "DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION",
                        format!("`latest`가 field read 정책이 있는 `{field}`를 읽을 수 없음"),
                        *span,
                    ));
                }
                let condition = self.bool_of(where_, &inner)?;
                let (order, order_ty) = self.ex(order_by, &inner)?;
                if !matches!(order_ty.ty, Ty::Int | Ty::Time | Ty::Date | Ty::Decimal(_, _) | Ty::Ref(_)) {
                    return Err(Diag::new("DEF.TYPE_MISMATCH", "`latest order by`는 정렬 가능한 필드 경로여야 함", span_of(order_by)));
                }
                let (selected, selected_ty) = self.ex(select, &inner)?;
                let Expr::Path(path, _) = select.as_ref() else {
                    return Err(Diag::new("DEF.PARSE_EXPECTED", "`latest select`는 resource 필드 경로여야 함", span_of(select)));
                };
                if path.first().map(String::as_str) != Some(alias.as_str()) {
                    return Err(Diag::new("DEF.UNKNOWN_FIELD", "`latest select`는 선언한 행 별칭으로 시작해야 함", span_of(select)));
                }
                let Expr::Path(order_path, _) = order_by.as_ref() else {
                    return Err(Diag::new("DEF.PARSE_EXPECTED", "`latest order by`는 resource 필드 경로여야 함", span_of(order_by)));
                };
                if order_path.first().map(String::as_str) != Some(alias.as_str()) {
                    return Err(Diag::new("DEF.UNKNOWN_FIELD", "`latest order by`는 선언한 행 별칭으로 시작해야 함", span_of(order_by)));
                }
                let (otherwise_value, nullable) = if let Some(otherwise) = otherwise {
                    let fallback_scope = Scope { in_latest: true, ..sc.clone() };
                    let (fallback, fallback_ty) = self.ex(otherwise, &fallback_scope)?;
                    if fallback_ty.ty != Ty::Null && !same_target(&fallback_ty.ty, &selected_ty.ty) {
                        return Err(Diag::new(
                            "DEF.TYPE_MISMATCH",
                            format!("`latest otherwise` `{}`는 선택식 `{}`와 타입이 다름", fallback_ty.show(), selected_ty.show()),
                            span_of(otherwise),
                        ));
                    }
                    // `otherwise` covers row absence, not a NULL field in a selected row.
                    (Some(fallback), selected_ty.nullable || fallback_ty.nullable)
                } else {
                    (None, true)
                };
                let _ = source;
                let nullable = TT { ty: selected_ty.ty.clone(), nullable };
                Ok((
                    json!({ "latest": {
                    "resource": resource,
                    "alias": alias,
                    "where": condition,
                    "orderBy": order,
                    "select": selected,
                    "otherwise": otherwise_value,
                    "tieBreak": "idDesc"
                }, "ty": nullable.show() }),
                    nullable,
                ))
            }
        }
    }

    fn args_against(&self, n: &str, params: &Params, args: &[Expr], sc: &Scope, sp: Span) -> Result<Vec<Value>, Diag> {
        if params.len() != args.len() {
            return Err(Diag::new("DEF.ARITY_MISMATCH", format!("`{n}` 인자 {}개 필요, {}개", params.len(), args.len()), sp));
        }
        let mut av = vec![];
        for ((pn, pt), a) in params.iter().zip(args) {
            let want = self.plain_type(pt).ok_or_else(|| Diag::new("DEF.UNKNOWN_TYPE", format!("`{n}.{pn}` 타입"), sp))?;
            let (v, t) = self.expect(a, sc, Some(&want))?;
            if !same_target(&t.ty, &want.ty) || (t.nullable && !want.nullable) {
                return Err(Diag::new("DEF.TYPE_MISMATCH", format!("`{n}`의 `{pn}`는 `{}`, 받은 값 `{}`", want.show(), t.show()), span_of(a)));
            }
            av.push(v);
        }
        Ok(av)
    }

    fn plain_type(&self, t: &TypeRef) -> Option<TT> {
        let ty = if t.id_of {
            Ty::Id(t.name.clone())
        } else {
            match t.name.as_str() {
                "Text" => Ty::Text,
                "Email" => Ty::Email,
                "Url" => Ty::Url,
                "Time" => Ty::Time,
                "Date" => Ty::Date,
                "Int" => Ty::Int,
                "Decimal" => Ty::Decimal(t.decimal?.0, t.decimal?.1),
                "Bool" => Ty::Bool,
                n if self.enums.contains_key(n) => Ty::Enum(n.into()),
                n if self.res.contains_key(n) => Ty::Ref(n.into()),
                _ => return None,
            }
        };
        Some(TT { ty, nullable: t.nullable })
    }

    /// 전이의 `from`·`to` 값 식이 field read 정책 필드를 읽으면 막는다(감사 O-02). 결과(`WIRE.INVALID_STATE`, `changed`/`unchanged`,
    /// 복사된 값)로 가려진 값이 추론되기 때문이다. facts의 path를 따라 참조 이동과 exists 안쪽 resource까지 본다.
    fn reject_hidden_reads(&mut self, v: &Value, res: &str, what: &str, sp: Span) {
        let mut hits = vec![];
        self.hidden_reads(v, res, &mut hits);
        hits.sort();
        hits.dedup();
        for h in hits {
            self.d(
                "DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION",
                format!("{what}가 field read 정책이 있는 `{h}`를 읽을 수 없음(결과로 가려진 값이 추론됨). 가려지지 않은 필드로 조건을 쓴다"),
                sp,
            );
        }
    }

    /// 효과로 값을 줄이는 대상 필드에 하한 보장이 없으면 알린다. Int는 `range` 사후 검사가 하한을 지키지만 Decimal에는 범위가 없다.
    /// 하한을 지키는 쪽은 대상 resource의 `check`(커밋 전 `WIRE.CHECK_FAILED`)다. 없으면 동시 두 전이가 함께 커밋해 음수가 될 수 있다.
    fn advise_effect_lower_bound(&mut self, resource: &str, f: &str, op: &str, span: Span) {
        fn mentions(root: &Expr, f: &str) -> bool {
            let mut stack = vec![root];
            while let Some(expr) = stack.pop() {
                match expr {
                    Expr::Path(path, _) if path.last().is_some_and(|x| x == f) => return true,
                    Expr::Or(values) | Expr::And(values) | Expr::Call(_, values, _) => stack.extend(values),
                    Expr::Not(value) | Expr::Exists(_, value, _) => stack.push(value),
                    Expr::Cmp(_, l, r) | Expr::Arith(_, l, r, _) => {
                        stack.push(l);
                        stack.push(r);
                    }
                    Expr::In(l, values) => {
                        stack.push(l);
                        stack.extend(values);
                    }
                    _ => {}
                }
            }
            false
        }
        let Some(target) = self.res.get(resource).copied() else { return };
        let ranged = target.fields.iter().any(|x| x.name == f && x.ty.name == "Int" && x.ty.range.is_some());
        if op == "-" && !ranged && !target.checks.iter().any(|(_, e, _)| mentions(e, f)) {
            self.advisory(
                "DEF.ADVISORY_EFFECT_NO_LOWER_BOUND",
                format!("update 효과가 `{resource}.{f}`를 줄이지만 하한을 지키는 `check`(예: `check {f}NotNegative when {f} >= 0`)가 `{resource}`에 없음. 동시 두 전이가 함께 커밋하면 음수가 될 수 있다"),
                span,
            );
        }
    }

    /// `allow`·효과 `when`의 한 비교식(`cmp`·`in`)이 `input.*`과 field read 정책 필드를 함께 읽으면 막는다.
    /// 호출자가 고른 값을 가려진 값과 견주면 `WIRE.FORBIDDEN`(또는 거절)과 성공의 경계로 가려진 값을 이분 탐색할 수 있다.
    /// 서버가 고른 상수와의 비교(한 비트)나 서로 다른 비교식의 `and`는 기존대로 허용한다. `from`은 이미 모든 hidden read를 막는다.
    fn reject_hidden_input_compare(&mut self, v: &Value, res: &str, what: &str, sp: Span, calls_only: bool) {
        let mut hits = vec![];
        self.hidden_input_compares(v, res, calls_only, &mut hits);
        hits.sort();
        hits.dedup();
        for h in hits {
            self.d(
                "DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION",
                format!(
                    "{what}가 호출자의 `input`과 field read 정책이 있는 `{h}`를 같은 비교식(`input`을 받는 술어 호출 안 포함)에서 읽을 수 없음(성공·거절의 경계로 가려진 값이 추론됨)"
                ),
                sp,
            );
        }
    }

    /// `calls_only`는 직접 읽기를 이미 `reject_hidden_reads`가 막는 `from`용이다. 술어 호출 안쪽만 본다.
    fn hidden_input_compares(&self, v: &Value, cur: &str, calls_only: bool, out: &mut Vec<String>) {
        fn has_input(v: &Value) -> bool {
            match v {
                Value::Object(o) => {
                    o.get("path").is_some_and(|p| p["root"].as_str().is_some_and(|r| r.starts_with("input."))) || o.values().any(has_input)
                }
                Value::Array(a) => a.iter().any(has_input),
                _ => false,
            }
        }
        match v {
            Value::Object(o) => {
                if (o.contains_key("cmp") || o.contains_key("in")) && !calls_only && has_input(v) {
                    self.hidden_reads(v, cur, out);
                }
                // 술어 본문은 호출 지점에서 보이지 않는다. `input`을 인자로 받는 술어가 가려진 필드를 읽으면 같은 이분 탐색이 된다.
                if let (Some(name), Some(args)) = (o.get("call").and_then(Value::as_str), o.get("args")) {
                    if has_input(args) {
                        if !calls_only {
                            self.hidden_reads(args, cur, out);
                        }
                        self.predicate_hidden_reads(name, &mut vec![], out);
                    }
                }
                for (key, x) in o {
                    // exists 안쪽의 where는 그 resource 기준으로 읽는다.
                    match (key.as_str(), o.get("exists").and_then(Value::as_str)) {
                        ("where", Some(inner)) => self.hidden_input_compares(x, inner, calls_only, out),
                        _ => self.hidden_input_compares(x, cur, calls_only, out),
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|x| self.hidden_input_compares(x, cur, calls_only, out)),
            _ => {}
        }
    }

    /// `expose create`의 allow에서 새 행(`this`)의 값은 호출자가 정한다. `input`과 같아서, 그 값을 남이 못 읽는 필드와 같은 조건에서 견주면
    /// 성공·거절의 경계로 가려진 값이 이분 탐색된다. 새 행 자신의 필드는 호출자가 준 값이라 숨길 것이 없으므로, 참조 이동 뒤·`actor`·
    /// 술어 본문에서 읽는 가려진 필드만 본다. 호출자가 정한 값이 끼지 않은 서버 상수 비교(한 비트)는 기존대로 허용한다.
    fn reject_hidden_create_compare(&mut self, v: &Value, res: &str, sp: Span) {
        let mut hits = vec![];
        self.hidden_create_compares(v, res, &mut hits);
        hits.sort();
        hits.dedup();
        for h in hits {
            self.d(
                "DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION",
                format!(
                    "expose create의 allow가 호출자가 정한 새 행 값과 field read 정책이 있는 `{h}`를 같은 비교식(새 행 값을 받는 술어 호출 안 포함)에서 읽을 수 없음(성공·거절의 경계로 가려진 값이 추론됨)"
                ),
                sp,
            );
        }
    }

    fn hidden_create_compares(&self, v: &Value, cur: &str, out: &mut Vec<String>) {
        fn new_row_value(v: &Value) -> bool {
            match v {
                Value::Object(o) => o.get("path").is_some_and(|p| p["root"] == "this") || o.values().any(new_row_value),
                Value::Array(a) => a.iter().any(new_row_value),
                _ => false,
            }
        }
        match v {
            Value::Object(o) => {
                if (o.contains_key("cmp") || o.contains_key("in")) && new_row_value(v) {
                    self.foreign_hidden_reads(v, cur, out);
                }
                if let (Some(name), Some(args)) = (o.get("call").and_then(Value::as_str), o.get("args")) {
                    if new_row_value(args) {
                        self.foreign_hidden_reads(args, cur, out);
                        self.predicate_hidden_reads(name, &mut vec![], out);
                    }
                }
                // exists 안쪽의 `this`는 안쪽 행이라 새 행 값이 아니다. 새 행 값은 술어 인자로만 들어간다.
                if o.contains_key("exists") {
                    return;
                }
                for x in o.values() {
                    self.hidden_create_compares(x, cur, out);
                }
            }
            Value::Array(a) => a.iter().for_each(|x| self.hidden_create_compares(x, cur, out)),
            _ => {}
        }
    }

    /// `hidden_reads`와 같지만 `this`로 시작하는 경로의 첫 필드(새 행 자신의 필드)는 건너뛴다.
    fn foreign_hidden_reads(&self, v: &Value, cur: &str, out: &mut Vec<String>) {
        match v {
            Value::Object(o) => {
                if let Some(p) = o.get("path") {
                    let (start, skip) = match p["root"].as_str() {
                        Some("this") => (Some(cur.to_string()), 1),
                        Some("actor") => (self.actor.clone(), 0),
                        _ => (None, 0),
                    };
                    let mut at = start;
                    for (i, seg) in p["segs"].as_array().into_iter().flatten().filter_map(Value::as_str).enumerate() {
                        let Some(here) = at.take() else { break };
                        let Some(rs) = self.res.get(here.as_str()) else { break };
                        if i >= skip && rs.field_read.iter().any(|x| x.0 == seg) {
                            out.push(format!("{here}.{seg}"));
                            break;
                        }
                        at = match self.field_tt(&here, seg) {
                            Some(TT { ty: Ty::Ref(next), .. }) => Some(next),
                            _ => None,
                        };
                    }
                    return;
                }
                for x in o.values() {
                    self.foreign_hidden_reads(x, cur, out);
                }
            }
            Value::Array(a) => a.iter().for_each(|x| self.foreign_hidden_reads(x, cur, out)),
            _ => {}
        }
    }

    /// 호출자가 값을 정하는 필드: 전이의 `patch`, `input`을 항으로 쓰는 `to`·update 효과의 증감 대입.
    fn caller_written_fields(&self, resource: &str) -> BTreeSet<String> {
        fn mentions_input(root: &Expr) -> bool {
            let mut stack = vec![root];
            while let Some(expr) = stack.pop() {
                match expr {
                    Expr::Path(path, _) if path.first().is_some_and(|x| x == "input") => return true,
                    Expr::Arith(_, l, r, _) | Expr::Cmp(_, l, r) => stack.extend([&**l, &**r]),
                    _ => {}
                }
            }
            false
        }
        let mut out = BTreeSet::new();
        for owner in self.res.values() {
            for t in &owner.transitions {
                if owner.name == resource {
                    out.extend(t.patch.iter().map(|(f, _)| f.clone()));
                    out.extend(t.to.iter().filter(|(_, v)| mentions_input(v)).map(|(f, _)| f.clone()));
                }
                for e in &t.effects {
                    if let Effect::Update { resource: target, values, .. } = e {
                        if target == resource {
                            out.extend(values.iter().filter(|(_, v)| mentions_input(v)).map(|(f, _)| f.clone()));
                        }
                    }
                }
            }
        }
        out
    }

    // A numeric transition input may be copied into an internal create.
    // It is caller-controlled for the hidden-check guard, but does not make
    // that stored field globally caller-known on other write paths.
    fn caller_created_input_fields(&self, resource: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for owner in self.res.values() {
            for transition in &owner.transitions {
                for effect in &transition.effects {
                    if let Effect::Create { resource: target, values, .. } = effect {
                        if target == resource {
                            out.extend(values.iter().filter_map(|(field, value)| {
                                matches!(value, Expr::Path(path, _) if path.len() == 2 && path[0] == "input").then_some(field.clone())
                            }));
                        }
                    }
                }
            }
        }
        out
    }

    /// `check`는 커밋 전에 저장된 행 전체로 평가된다. 호출자가 정하는 필드와 가려진 필드를 한 check가 함께 읽으면 호출자가 값을 바꿔 가며
    /// `WIRE.CHECK_FAILED`의 경계로 가려진 값을 이분 탐색한다. 가려진 필드가 모두 호출자가 쓰는 필드이면 호출자는 값을 이미 안다.
    fn reject_hidden_check_compare(&mut self, name: &str, v: &Value, r: &Resource, sp: Span) {
        fn own_fields(v: &Value, out: &mut BTreeSet<String>, whole_row: &mut bool) {
            match v {
                Value::Object(o) => {
                    if o.contains_key("exists") {
                        // 안쪽의 `this`는 안쪽 행이다. 바깥 행 값은 술어 인자로만 들어온다.
                        return;
                    }
                    if let Some(p) = o.get("path") {
                        if p["root"] == "this" {
                            match p["segs"].as_array().and_then(|s| s.first()).and_then(Value::as_str) {
                                Some(first) => {
                                    out.insert(first.to_string());
                                }
                                None => *whole_row = true,
                            }
                        }
                        return;
                    }
                    o.values().for_each(|x| own_fields(x, out, whole_row));
                }
                Value::Array(a) => a.iter().for_each(|x| own_fields(x, out, whole_row)),
                _ => {}
            }
        }
        let mut hits = vec![];
        self.hidden_reads(v, &r.name, &mut hits);
        if hits.is_empty() {
            return;
        }
        let written = self.caller_written_fields(&r.name);
        let created_input = self.caller_created_input_fields(&r.name);
        let mut read = BTreeSet::new();
        let mut whole_row = false;
        own_fields(v, &mut read, &mut whole_row);
        let caller_value_read = if whole_row {
            !written.is_empty() || !created_input.is_empty()
        } else {
            read.iter().any(|f| written.contains(f) || created_input.contains(f))
        };
        let own_hidden_written_only = hits.iter().all(|h| h.strip_prefix(&format!("{}.", r.name)).is_some_and(|f| written.contains(f)));
        if caller_value_read && !own_hidden_written_only {
            hits.sort();
            hits.dedup();
            for h in hits {
                self.d(
                    "DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION",
                    format!(
                        "check `{name}`가 호출자가 쓰는 필드(patch·input 증감)와 field read 정책이 있는 `{h}`를 함께 읽을 수 없음(`WIRE.CHECK_FAILED`의 경계로 가려진 값이 추론됨)"
                    ),
                    sp,
                );
            }
        }
    }

    /// 술어 본문이 읽는 field read 정책 필드. 매개변수 경로(`var.d`)는 매개변수 타입의 resource에서, `exists` 안쪽은 그 resource에서 따라간다.
    /// 술어끼리 부르는 호출도 따라간다(순환은 `stack`으로 끊는다).
    fn predicate_hidden_reads(&self, name: &str, stack: &mut Vec<String>, out: &mut Vec<String>) {
        if stack.len() >= 8 || stack.iter().any(|seen| seen == name) {
            return;
        }
        let Some(p) = self.preds.get(name).copied() else { return };
        let vars: Vec<(String, TT)> = p.params.iter().filter_map(|(n, t)| Some((n.clone(), self.plain_type(t)?))).collect();
        let mut sc = self.base_scope();
        sc.vars.extend(vars.iter().cloned());
        let Ok(body) = self.bool_of(&p.body, &sc) else { return };
        stack.push(name.to_string());
        self.predicate_body_hidden_reads(&body, &vars, None, stack, out);
        stack.pop();
    }

    /// guard access 본문이 읽는 field read 정책 필드(`predicate_hidden_reads`와 같은 규칙).
    fn access_hidden_reads(&self, name: &str, out: &mut Vec<String>) {
        let Some(AccessBody::Guard(body)) = self.accesses.get(name).map(|x| &x.body) else { return };
        let params = &self.accesses[name].params;
        let vars: Vec<(String, TT)> = params.iter().filter_map(|(n, t)| Some((n.clone(), self.plain_type(t)?))).collect();
        let mut sc = self.base_scope();
        sc.vars.extend(vars.iter().cloned());
        let Ok(body) = self.bool_of(body, &sc) else { return };
        self.predicate_body_hidden_reads(&body, &vars, None, &mut vec![], out);
    }

    fn predicate_body_hidden_reads(&self, v: &Value, vars: &[(String, TT)], cur: Option<&str>, stack: &mut Vec<String>, out: &mut Vec<String>) {
        match v {
            Value::Object(o) => {
                if let Some(p) = o.get("path") {
                    let root = p["root"].as_str().unwrap_or("");
                    let start = match root.strip_prefix("var.") {
                        Some(var) => vars.iter().find(|(n, _)| n == var).and_then(|(_, tt)| match &tt.ty {
                            Ty::Ref(r) => Some(r.clone()),
                            _ => None,
                        }),
                        None if root == "this" => cur.map(str::to_string),
                        None if root == "actor" => self.actor.clone(),
                        None => None,
                    };
                    let mut at = start;
                    for seg in p["segs"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                        let Some(here) = at.take() else { break };
                        let Some(rs) = self.res.get(here.as_str()) else { break };
                        if rs.field_read.iter().any(|x| x.0 == seg) {
                            out.push(format!("{here}.{seg}"));
                            break;
                        }
                        at = match self.field_tt(&here, seg) {
                            Some(TT { ty: Ty::Ref(next), .. }) => Some(next),
                            _ => None,
                        };
                    }
                    return;
                }
                if let Some(inner) = o.get("exists").and_then(Value::as_str) {
                    if let Some(w) = o.get("where") {
                        self.predicate_body_hidden_reads(w, vars, Some(inner), stack, out);
                    }
                    return;
                }
                if let Some(name) = o.get("call").and_then(Value::as_str) {
                    if let Some(args) = o.get("args") {
                        self.predicate_body_hidden_reads(args, vars, cur, stack, out);
                    }
                    self.predicate_hidden_reads(name, stack, out);
                    return;
                }
                for x in o.values() {
                    self.predicate_body_hidden_reads(x, vars, cur, stack, out);
                }
            }
            Value::Array(a) => a.iter().for_each(|x| self.predicate_body_hidden_reads(x, vars, cur, stack, out)),
            _ => {}
        }
    }

    fn latest_hidden_reads(&self, root: &Expr, alias: &str, source: &str, out: &mut Vec<String>) {
        let mut stack = vec![root];
        while let Some(expr) = stack.pop() {
            match expr {
                Expr::Path(path, _) if path.first().map(String::as_str) == Some(alias) => {
                    let mut at = source.to_string();
                    for field in path.iter().skip(1) {
                        let Some(resource) = self.res.get(at.as_str()) else { break };
                        if resource.field_read.iter().any(|(name, _, _)| name == field) {
                            out.push(format!("{at}.{field}"));
                            break;
                        }
                        match self.field_tt(&at, field).map(|ty| ty.ty) {
                            Some(Ty::Ref(next)) => at = next,
                            _ => break,
                        }
                    }
                }
                Expr::Or(values) | Expr::And(values) | Expr::Call(_, values, _) => stack.extend(values),
                Expr::Not(value) | Expr::Exists(_, value, _) => stack.push(value),
                Expr::Cmp(_, left, right) | Expr::Arith(_, left, right, _) => {
                    stack.push(left);
                    stack.push(right);
                }
                Expr::In(left, values) => {
                    stack.push(left);
                    stack.extend(values);
                }
                Expr::Latest { where_, order_by, select, otherwise, .. } => {
                    stack.push(where_);
                    stack.push(order_by);
                    stack.push(select);
                    if let Some(otherwise) = otherwise {
                        stack.push(otherwise);
                    }
                }
                _ => {}
            }
        }
    }

    fn hidden_reads(&self, v: &Value, cur: &str, out: &mut Vec<String>) {
        match v {
            Value::Object(o) => {
                if let Some(p) = o.get("path") {
                    // `actor`도 호출자가 못 읽는 필드를 가진 행이다(예: 자기 행의 `score`). 이분 탐색은 `this`와 같다.
                    let start = match p["root"].as_str() {
                        Some("this") => Some(cur.to_string()),
                        Some("actor") => self.actor.clone(),
                        _ => None,
                    };
                    if let Some(start) = start {
                        let mut at = start;
                        for seg in p["segs"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                            let Some(rs) = self.res.get(at.as_str()) else { break };
                            if rs.field_read.iter().any(|x| x.0 == seg) {
                                out.push(format!("{at}.{seg}"));
                                break;
                            }
                            match self.field_tt(&at, seg) {
                                Some(TT { ty: Ty::Ref(next), .. }) => at = next,
                                _ => break,
                            }
                        }
                    }
                    return;
                }
                if let Some(inner) = o.get("exists").and_then(Value::as_str) {
                    if let Some(w) = o.get("where") {
                        self.hidden_reads(w, inner, out);
                    }
                    return;
                }
                // 술어 본문은 호출 지점에서 보이지 않는다. 직접 경로 검사만 하면 `from big(this)`·`to flag = big(this)`가 지나간다.
                if let Some(name) = o.get("call").and_then(Value::as_str) {
                    if let Some(args) = o.get("args") {
                        self.hidden_reads(args, cur, out);
                    }
                    self.predicate_hidden_reads(name, &mut vec![], out);
                    return;
                }
                for x in o.values() {
                    self.hidden_reads(x, cur, out);
                }
            }
            Value::Array(a) => a.iter().for_each(|x| self.hidden_reads(x, cur, out)),
            _ => {}
        }
    }

    fn run<T>(&mut self, r: Result<T, Diag>) -> Option<T> {
        match r {
            Ok(v) => Some(v),
            Err(d) => {
                self.diags.push(d);
                None
            }
        }
    }

    fn build(&mut self) -> Value {
        let spec = self.spec;
        let mut out = Map::new();
        out.insert("actor".into(), json!(self.actor));
        // 값 순서는 의미가 없다(DB는 `CHECK (col IN (...))`). 순서만 바꾼 변경이 계약 변경이 되지 않도록 정렬해
        // digest, DDL, 생성 타입이 모두 같은 순서를 본다(창시자 결정 2026-10-13, 감사 F12).
        out.insert(
            "enums".into(),
            Value::Object(
                spec.enums
                    .iter()
                    .map(|e| {
                        let mut values = e.variants.clone();
                        values.sort();
                        (e.name.clone(), json!(values))
                    })
                    .collect(),
            ),
        );

        let mut preds = Map::new();
        for p in &spec.predicates {
            let (vars, pj) = self.params(&p.params);
            let mut sc = self.base_scope();
            sc.vars.extend(vars);
            let body = self.bool_of(&p.body, &sc);
            if let Some(b) = self.run(body) {
                preds.insert(p.name.clone(), json!({ "params": pj, "body": b }));
            }
        }
        out.insert("predicates".into(), Value::Object(preds));

        let mut acc = Map::new();
        for a in &spec.accesses {
            let (vars, pj) = self.params(&a.params);
            match &a.body {
                AccessBody::TotalOfVisible(r, sp) => {
                    if !a.params.is_empty() {
                        self.d("DEF.TYPE_MISMATCH", "totalOfVisible access는 매개변수를 받지 않음", a.span);
                    }
                    if !self.res.contains_key(r.as_str()) {
                        self.d("DEF.UNKNOWN_SYMBOL", format!("resource `{r}` 없음"), *sp);
                    }
                    acc.insert(a.name.clone(), json!({ "kind": "totalOfVisible", "parent": r }));
                }
                AccessBody::Guard(e) => {
                    let mut sc = Scope::default();
                    sc.vars.extend(vars);
                    let body = self.bool_of(e, &sc);
                    if let Some(b) = self.run(body) {
                        acc.insert(a.name.clone(), json!({ "kind": "guard", "params": pj, "body": b }));
                    }
                }
            }
        }
        out.insert("accesses".into(), Value::Object(acc));

        let mut lim = Map::new();
        for l in &spec.limits {
            if !self.res.contains_key(l.on.as_str()) {
                self.d("DEF.UNKNOWN_SYMBOL", format!("limit 대상 resource `{}` 없음", l.on), l.span);
                continue;
            }
            if l.at_most < 1 {
                self.d("DEF.TYPE_MISMATCH", "atMost는 1 이상", l.span);
            }
            let sc = Scope { this: Some(l.on.clone()), ..Default::default() };
            let c = self.bool_of(&l.cond, &sc);
            if let Some(c) = self.run(c) {
                lim.insert(l.name.clone(), json!({ "on": l.on, "atMost": l.at_most, "where": c }));
            }
        }
        out.insert("limits".into(), Value::Object(lim.clone()));

        let mut rs = Map::new();
        for r in &spec.resources {
            let v = self.resource(r, &lim);
            rs.insert(r.name.clone(), v);
        }
        out.insert("resources".into(), Value::Object(rs));
        if self.principal_actor() {
            out.insert("actorMode".into(), json!("principal"));
        }
        if !spec.operations.is_empty() {
            let mut operations = Map::new();
            for operation in &spec.operations {
                if let Some(value) = self.operation(operation) {
                    operations.insert(operation.name.clone(), value);
                }
            }
            out.insert("operations".into(), Value::Object(operations));
        }
        if let Some(errors) = self.error_facts() {
            out.insert("errors".into(), errors);
        }
        let mut facts = Value::Object(out);
        crate::isolation::mark(&mut facts);
        facts
    }

    /// Resolve the physical kind through shared identities, without depending on declaration order.
    /// A rootless cycle retains the historical numeric fallback; changing its validity is a separate contract decision.
    fn identity_is_uuid(&self, resource: &str) -> bool {
        let mut current = resource;
        let mut visited = BTreeSet::new();
        while visited.insert(current) {
            let Some(id) = self.res.get(current).and_then(|r| r.fields.iter().find(|f| f.name == "id")) else {
                return false;
            };
            if id.ty.id_of {
                return false;
            }
            match id.ty.name.as_str() {
                "Uuid" => return true,
                "Id" => return false,
                target => current = target,
            }
        }
        false
    }

    fn resource(&mut self, r: &Resource, limits: &Map<String, Value>) -> Value {
        let mut o = Map::new();
        if let Some(id) = r.fields.iter().find(|f| f.name == "id") {
            if self.identity_is_uuid(&r.name) {
                o.insert("idKind".into(), json!("uuid"));
            }
            if !id.ty.id_of && self.res.contains_key(id.ty.name.as_str()) {
                // Preserve the immediate FK target; only the physical identity kind is inherited.
                o.insert("sharedPrimaryKey".into(), json!(id.ty.name));
            }
        }
        // 같은 resource 안 이름 충돌은 마지막 선언이 앞을 덮어쓰지 않게 거부한다(F09).
        let mut names: BTreeSet<String> = r.fields.iter().map(|f| f.name.clone()).collect();
        for (n, sp) in r.aggregates.iter().map(|a| (&a.name, a.span)) {
            if !names.insert(n.clone()) {
                self.d("DEF.DUPLICATE", format!("`{n}`이 필드/다른 집계와 이름 충돌"), sp);
            }
        }
        let mut seen = BTreeSet::new();
        let transition_names: BTreeSet<&String> = r.transitions.iter().map(|t| &t.name).collect();
        for (n, sp) in r.transitions.iter().map(|t| (&t.name, t.span)).chain(r.extensions.iter().map(|x| (&x.name, x.span))) {
            if !seen.insert(n.clone()) {
                let clash = if r.extensions.iter().any(|x| &x.name == n) && transition_names.contains(n) {
                    ". transition과 extension은 한 resource에서 이름 공간이 같다(`access`와 확장 목록이 둘 다 `Resource.이름`으로 부른다). 둘 중 하나의 이름을 바꾼다"
                } else {
                    ""
                };
                self.d("DEF.DUPLICATE", format!("동작 이름 `{n}` 중복{clash}"), sp);
            }
            self.reserved_name(n, sp);
        }
        let mut seen = BTreeSet::new();
        for (f, _, sp) in &r.field_read {
            if !seen.insert(f.clone()) {
                self.d("DEF.DUPLICATE", format!("필드 `{f}`의 read 정책 중복"), *sp);
            }
        }
        let mut seen = BTreeSet::new();
        for (n, _, sp) in &r.invariants {
            if !seen.insert(n.clone()) {
                self.d("DEF.DUPLICATE", format!("invariant `{n}` 중복"), *sp);
            }
        }
        let mut seen = BTreeSet::new();
        for (n, sp) in &r.expose_aggregates {
            if !seen.insert(n.clone()) {
                self.d("DEF.DUPLICATE", format!("expose aggregate `{n}` 중복"), *sp);
            }
        }
        if let Some(e) = &r.expose_read {
            let mut seen = BTreeSet::new();
            let items = e
                .select
                .iter()
                .map(|(n, sp)| (format!("select {n}"), *sp))
                .chain(e.filter.iter().map(|(f, op, sp)| (format!("filter {f}.{op}"), *sp)))
                .chain(e.sort.iter().map(|(n, sp)| (format!("sort {n}"), *sp)))
                .chain(e.traverse.iter().map(|(n, _, sp)| (format!("traverse {n}"), *sp)))
                .chain(e.traverse_many.iter().map(|m| (format!("traverse {}", m.name), m.span)));
            for (k, sp) in items {
                if !seen.insert(k.clone()) {
                    self.d("DEF.DUPLICATE", format!("expose read `{k}` 중복"), sp);
                }
            }
        }
        let mut fields = Map::new();
        let mut seen = BTreeSet::new();
        for f in &r.fields {
            if !seen.insert(&f.name) {
                self.d("DEF.DUPLICATE", format!("필드 `{}` 중복", f.name), f.span);
            }
            self.reserved_name(&f.name, f.span);
            if f.ty.name == "Uuid" && f.name != "id" {
                self.d("DEF.TYPE_MISMATCH", "Uuid는 기본키 id에만 선언한다. 참조 필드는 resource 이름으로 선언한다", f.span);
            }
            if f.ty.id_of {
                // 창시자 결정(2026-10-13): 객체 그래프 탐색이 되므로 "X에 속한다"의 철자는 참조 `X` 하나만 둔다.
                // 기본 키도 같은 원칙이다(같은 뜻에 두 표기 금지): `id: Note.Id`는 맨 `Id`와 같은 열이라 철자만 둘이 된다.
                let msg = if f.name == "id" {
                    format!("기본 키는 `id: Id` 한 가지로만 선언한다. `id: {}.Id`는 쓸 수 없음", f.ty.name)
                } else {
                    format!("필드 `{}`는 `{}.Id`로 선언할 수 없음. `{}: {}`(참조)로 쓴다", f.name, f.ty.name, f.name, f.ty.name)
                };
                self.d("DEF.ID_FIELD_NEEDS_REFERENCE", msg, f.ty.span);
                continue;
            }
            if let Some(tt) = self.type_of(Some(&r.name), &f.ty) {
                if f.on_delete.is_some() && !matches!(&tt.ty, Ty::Ref(_)) {
                    self.d("DEF.TYPE_MISMATCH", "`on delete`는 resource 참조 필드에만 적용할 수 있음", f.span);
                }
                if f.on_delete == Some(RefAction::SetNull) && !tt.nullable {
                    self.d("DEF.TYPE_MISMATCH", "`on delete set null`에는 nullable 참조 필드가 필요", f.span);
                }
                if let Ty::Ref(target) = &tt.ty {
                    if !self.res[target.as_str()].fields.iter().any(|field| field.name == "id") {
                        self.d("DEF.TYPE_MISMATCH", format!("Ref 대상 resource `{target}`에는 명시적 id가 필요"), f.ty.span);
                        continue;
                    }
                }
                fields.insert(f.name.clone(), json!({ "ty": tt.show(), "range": f.ty.range.map(|(a, b)| json!([a, b])) }));
                if let Some(action) = f.on_delete {
                    fields.get_mut(&f.name).unwrap()["onDelete"] = json!(match action {
                        RefAction::Cascade => "CASCADE",
                        RefAction::Restrict => "RESTRICT",
                        RefAction::SetNull => "SET NULL",
                    });
                }
                if f.ty.database_default {
                    fields.get_mut(&f.name).unwrap()["databaseDefault"] = json!(true);
                }
                if let Some(default) = self.field_default_facts(r, f, &tt) {
                    fields.get_mut(&f.name).unwrap()["default"] = default;
                }
                if let Some(encryption) = &f.ty.encrypted {
                    if let Some(metadata) = crate::encryption::annotation(self.spec, r, encryption) {
                        fields.get_mut(&f.name).unwrap()["encrypted"] = metadata;
                    }
                    self.advisory(
                        "DEF.ADVISORY_ENCRYPTION_RUNTIME_DISABLED",
                        "암호화 정의 facts는 정규화되지만 서비스 기동·마이그레이션은 아직 차단됨",
                        encryption.span,
                    );
                }
            }
        }
        // 비공개 관계 테이블은 id 없이도 exists의 원본이 될 수 있다.
        if let Some(id) = fields.get("id") {
            let valid_self_id = id["ty"] == format!("Id<{}>", r.name);
            let valid_shared_id = id["ty"].as_str().is_some_and(|ty| {
                !ty.ends_with('?') && ty.strip_prefix("Ref<").and_then(|inner| inner.strip_suffix('>')).is_some_and(|target| target != r.name)
            });
            if !valid_self_id && !valid_shared_id {
                self.d("DEF.TYPE_MISMATCH", format!("`{}.id`는 non-null 자기 Id 또는 공유 기본키 참조여야 함", r.name), r.span);
            }
        }
        o.insert("fields".into(), Value::Object(fields));

        let mut sc = self.base_scope();
        sc.this = Some(r.name.clone());
        let rows = match &r.row_read {
            // 행 정책이 없는 resource는 전부 거부가 기본이다. 허용을 기본으로 두면 정책 누락이 곧 노출이 된다.
            None => json!({ "default": "denyAll" }),
            Some(e) => {
                let v = self.bool_of(e, &sc);
                self.run(v).unwrap_or(Value::Null)
            }
        };
        o.insert("rowRead".into(), rows);

        let mut fr = Map::new();
        for (f, e, sp) in &r.field_read {
            if !r.fields.iter().any(|x| &x.name == f) {
                self.d("DEF.UNKNOWN_FIELD", format!("field 정책 대상 `{f}` 없음"), *sp);
                continue;
            }
            let v = self.bool_of(e, &sc);
            if let Some(v) = self.run(v) {
                fr.insert(f.clone(), v);
            }
        }
        o.insert("fieldRead".into(), Value::Object(fr));

        let mut aggs = Map::new();
        for a in &r.aggregates {
            if let Some(v) = self.aggregate(r, a) {
                aggs.insert(a.name.clone(), v);
            }
        }

        if let Some(e) = &r.expose_read {
            let v = self.expose(r, e);
            o.insert("exposeRead".into(), v);
        }
        let mut ea = vec![];
        for (n, sp) in &r.expose_aggregates {
            if !r.aggregates.iter().any(|a| &a.name == n) {
                self.d("DEF.UNKNOWN_SYMBOL", format!("노출할 aggregate `{n}` 없음"), *sp);
            }
            ea.push(n.clone());
        }
        ea.sort();
        o.insert("exposeAggregates".into(), json!(ea));
        o.insert("aggregates".into(), Value::Object(aggs));

        let mut tr = Map::new();
        for t in &r.transitions {
            // `input`은 이 전이의 from·allow와 증감 항에서만 보인다. 전이마다 따로 선언하므로 전이 범위 scope를 만든다.
            let (tinput, input_json) = self.transition_input(t);
            let tsc = Scope { input: tinput, ..sc.clone() };
            let from = self.bool_of(&t.from, &tsc);
            let from = self.run(from);
            if let Some(from) = &from {
                self.reject_hidden_reads(from, &r.name, &format!("transition `{}`의 from", t.name), t.span);
                self.reject_hidden_input_compare(from, &r.name, &format!("transition `{}`의 from", t.name), t.span, true);
            }
            let allow = self.bool_of(&t.allow, &tsc);
            let allow = self.run(allow);
            if let Some(allow) = &allow {
                self.reject_hidden_input_compare(allow, &r.name, &format!("transition `{}`의 allow", t.name), t.span, false);
            }
            let requires = self.requires_facts(&t.requires, &r.name, &tsc, &format!("transition `{}`", t.name));
            let mut to = Map::new();
            let mut counters = false;
            for (f, val) in &t.to {
                if to.contains_key(f) {
                    self.d("DEF.DUPLICATE", format!("transition `{}`의 `{f}` 대입 중복", t.name), t.span);
                    continue;
                }
                let Some(ft) = self.field_tt(&r.name, f) else {
                    self.d("DEF.UNKNOWN_FIELD", format!("transition 대상 필드 `{f}` 없음"), t.span);
                    continue;
                };
                if let Expr::Arith(op, l, rhs, sp) = val {
                    if let Some(v) = self.run(self.arith(&r.name, &r.name, f, &ft, op, l, rhs, *sp, &tsc, false)) {
                        if let Some(arith) = v.get("arith") {
                            self.reject_hidden_reads(arith, &r.name, &format!("transition `{}`의 to `{f}` 항", t.name), t.span);
                        }
                        counters = true;
                        to.insert(f.clone(), v);
                    }
                    continue;
                }
                if matches!(val, Expr::Path(segs, _) if segs.first().map(String::as_str) == Some("input")) {
                    self.d(
                        "DEF.UNSUPPORTED",
                        format!("transition `{}`: `input` 값을 `{f}`에 그대로 대입할 수 없음. 호출자 값은 `patch`로 받고 `input`은 `{f} = {f} ± input.이름`의 항으로만 씀", t.name),
                        t.span,
                    );
                    continue;
                }
                if let Some((lo, hi, n, text)) = literal_outside_range(r, f, val) {
                    let message = if text {
                        format!("transition `{}`: `{f}`의 길이 {n}은 범위 {lo}..{hi} 밖", t.name)
                    } else {
                        format!("transition `{}`: `{f}` = {n}은 범위 {lo}..{hi} 밖", t.name)
                    };
                    self.d("DEF.BAD_RANGE", message, t.span);
                    continue;
                }
                let res = self.expect(val, &sc, Some(&ft)).and_then(|(v, vt)| {
                    if assignment_compatible(&vt, &ft) {
                        Ok(v)
                    } else {
                        Err(Diag::new("DEF.TYPE_MISMATCH", format!("`{f}`에 `{}` 대입 불가", vt.show()), t.span))
                    }
                });
                if let Some(v) = self.run(res) {
                    // 값 쪽이 가려진 필드를 읽으면 그 값이 보이는 필드로 복사된다.
                    self.reject_hidden_reads(&v, &r.name, &format!("transition `{}`의 to `{f}` 값", t.name), t.span);
                    to.insert(f.clone(), v);
                }
            }
            // repeat unchanged는 "이미 목표 값"을 `unchanged`로 돌려주므로 가려진 필드에 쓰면 같음 여부가 새어 나간다.
            if t.repeat.as_ref().is_some_and(|(x, _)| x == "unchanged") {
                if let Some(f) = t.to.iter().map(|(f, _)| f).find(|f| r.field_read.iter().any(|x| &x.0 == *f)) {
                    self.d(
                        "DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION",
                        format!("transition `{}`: `{f}`에는 field read 정책이 있어 repeat unchanged와 함께 쓸 수 없음(`unchanged`가 가려진 값과 같음을 알려 줌). repeat를 빼거나 reject로 쓴다", t.name),
                        t.span,
                    );
                }
            }
            if counters && t.repeat.as_ref().is_some_and(|(r, _)| r == "unchanged") {
                // 증감은 매번 값이 달라져 "이미 목표 상태"가 없다. unchanged는 재시도를 조용히 성공시키는 것으로 오해된다.
                self.d("DEF.UNSUPPORTED", format!("transition `{}`: 증감 대입에는 repeat unchanged를 쓸 수 없음", t.name), t.span);
            }
            let repeat = match &t.repeat {
                None => "reject".to_string(),
                Some((r, _)) if r == "unchanged" || r == "reject" => r.clone(),
                Some((r, sp)) => {
                    self.d("DEF.UNSUPPORTED", format!("repeat `{r}`는 unchanged/reject만"), *sp);
                    r.clone()
                }
            };
            let mut effects = vec![];
            for e in &t.effects {
                if let Some(v) = self.effect(r, e, &sc, &tsc) {
                    effects.push(v);
                }
            }
            if to.contains_key("id") {
                self.d("DEF.UNSUPPORTED_EFFECT", "전이는 잠근 대상의 기본키 id를 바꿀 수 없음", t.span);
            }
            if t.delete {
                if !t.to.is_empty() {
                    self.d("DEF.UNSUPPORTED", format!("transition `{}`: delete 전이는 to 대입과 함께 쓸 수 없음", t.name), t.span);
                }
                if !t.patch.is_empty() {
                    self.d("DEF.UNSUPPORTED", format!("transition `{}`: delete 전이는 patch와 함께 쓸 수 없음", t.name), t.span);
                }
                if !t.expect.is_empty() {
                    self.d("DEF.UNSUPPORTED", format!("transition `{}`: delete 전이는 expect와 함께 쓸 수 없음", t.name), t.span);
                }
                if t.repeat.as_ref().is_some_and(|(r, _)| r == "unchanged") {
                    self.d("DEF.UNSUPPORTED", format!("transition `{}`: delete 전이는 repeat unchanged를 지원하지 않음", t.name), t.span);
                }
            }
            let mut declaration = json!({ "from": from, "to": to, "allow": allow, "repeat": repeat, "effects": effects });
            if t.delete {
                declaration["delete"] = json!(true);
            }
            // 새 키는 input을 선언한 전이에만 나온다(기존 정의의 facts·지문 불변).
            if !t.input.is_empty() {
                declaration["input"] = input_json;
            }
            if !requires.is_empty() {
                declaration["requires"] = Value::Array(requires);
            }
            for (key, names) in [("patch", &t.patch), ("expect", &t.expect)] {
                let mut fields = std::collections::BTreeSet::new();
                for (f, sp) in names {
                    if !fields.insert(f.clone()) {
                        self.d("DEF.DUPLICATE", format!("{key} 필드 `{f}` 중복"), *sp);
                    }
                    if self.field_tt(&r.name, f).is_none() {
                        self.d("DEF.UNKNOWN_FIELD", format!("{key} 필드 `{f}` 없음"), *sp);
                    }
                    if key == "patch" && (f == "id" || t.to.iter().any(|(fixed, _)| fixed == f)) {
                        self.d("DEF.UNSUPPORTED_EFFECT", format!("patch `{f}`는 기본키이거나 to 대입과 겹침"), *sp);
                    }
                    if key == "expect" && r.field_read.iter().any(|(hidden, _, _)| hidden == f) {
                        self.d(
                            "DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION",
                            format!("expect `{f}`에는 field read 정책이 있어 이전 값 비교를 공개할 수 없음"),
                            *sp,
                        );
                    }
                    if key == "expect" && self.field_tt(&r.name, f).is_some_and(|ft| matches!(ft.ty, Ty::Ref(_))) {
                        self.d(
                            "DEF.UNSUPPORTED",
                            "expect는 참조 필드를 비교할 수 없음. 읽기 정책에 가려진 외래 키의 추론을 막는다. version 또는 scalar 필드를 사용한다",
                            *sp,
                        );
                    }
                }
                if !fields.is_empty() {
                    declaration[key] = json!(fields);
                }
            }
            if (!t.patch.is_empty() || !t.expect.is_empty()) && repeat == "unchanged" {
                self.d("DEF.UNSUPPORTED", "patch/expect에는 repeat unchanged를 쓸 수 없음. 같은 key 재시도로 멱등 결과를 복구한다", t.span);
            }
            tr.insert(t.name.clone(), declaration);
        }
        o.insert("transitions".into(), Value::Object(tr));

        let mut ap = Map::new();
        for ea in &r.expose_apply {
            if !r.transitions.iter().any(|t| t.name == ea.transition) {
                self.d("DEF.UNKNOWN_SYMBOL", format!("공개할 전이 `{}` 없음", ea.transition), ea.span);
                continue;
            }
            if ap.contains_key(&ea.transition) {
                self.d("DEF.DUPLICATE", format!("expose apply `{}` 중복", ea.transition), ea.span);
                continue;
            }
            let mut targets = BTreeSet::new();
            for (t, sp) in &ea.targets {
                if t != "id" && t != "where" {
                    self.d("DEF.UNSUPPORTED", format!("target `{t}`는 id/where만"), *sp);
                }
                if !targets.insert(t.clone()) {
                    self.d("DEF.DUPLICATE", format!("target `{t}` 중복"), *sp);
                }
            }
            if targets.is_empty() {
                self.d("DEF.MISSING_ITEM", "expose apply에 target 필요", ea.span);
            }
            if let Some(mode) = &ea.target_access {
                let delete_transition =
                    r.transitions.iter().find(|transition| transition.name == ea.transition).is_some_and(|transition| transition.delete);
                let only_keyed_id = targets.len() == 1 && targets.contains("id");
                if mode != "allow" || !delete_transition || !only_keyed_id || ea.bulk != Some(1) {
                    self.d("DEF.BAD_TARGET_ACCESS", "targetAccess allow는 id 하나와 bulk maxRows 1인 delete 전이에만 쓸 수 있음", ea.span);
                }
            }
            // where 대상은 읽기 filter 허용 목록 안에서만 쓴다. 쓰기 조건으로 숨은 값을 추론하지 못하게.
            if targets.contains("where") && r.expose_read.as_ref().is_none_or(|e| e.filter.is_empty()) {
                self.d("DEF.MISSING_ITEM", "where 대상에는 expose read filter 허용 목록이 필요", ea.span);
            }
            match ea.bulk {
                // 상한이 없으면 id 중복 검사와 행 잠금 비용이 요청 하나에 무한히 늘고 `bulk + 1`이 i64를 넘길 수 있다.
                Some(n) if (1..=MAX_BULK_ROWS).contains(&n) => {}
                Some(_) => self.d("DEF.BAD_BUDGET", format!("bulk maxRows는 1 이상 {MAX_BULK_ROWS} 이하"), ea.span),
                None => self.d("DEF.MISSING_ITEM", "expose apply에 bulk maxRows 필요(무제한 기본값 없음)", ea.span),
            }
            let scope = match &ea.same_scope {
                None => Value::Null,
                Some(e) => {
                    let v = self.ex(e, &sc);
                    let v = self.run(v).map(|x| x.0).unwrap_or(Value::Null);
                    // 대상들이 같은 범위인지는 응답(NOT_SAME_SCOPE 여부)으로 나간다. 가려진 값이면 일치 여부로 값을 찾을 수 있다.
                    self.reject_hidden_reads(&v, &r.name, &format!("apply `{}`의 sameScope", ea.transition), ea.span);
                    v
                }
            };
            let mut descriptor = json!({ "target": targets, "bulkMaxRows": ea.bulk, "sameScope": scope, "internal": ea.internal });
            if let Some(mode) = &ea.target_access {
                descriptor["targetAccess"] = json!(mode);
            }
            ap.insert(ea.transition.clone(), descriptor);
        }
        o.insert("exposeApply".into(), Value::Object(ap));

        // 생성 공개(W0/W1): allow는 새로 만들 행(this)에 대해 평가한다. 필수 필드는 모두 호출자가 줄 수 있어야 한다.
        let ec = match &r.expose_create {
            None => Value::Null,
            Some(c) => {
                let allow = match &c.allow {
                    Some(e) => {
                        let v = self.bool_of(e, &sc);
                        let v = self.run(v).unwrap_or(Value::Null);
                        self.reject_hidden_create_compare(&v, &r.name, c.span);
                        v
                    }
                    None => {
                        self.d("DEF.MISSING_ITEM", "expose create에 allow 필요", c.span);
                        Value::Null
                    }
                };
                let mut fs = BTreeSet::new();
                for (f, sp) in &c.fields {
                    if !r.fields.iter().any(|x| &x.name == f) {
                        self.d("DEF.UNKNOWN_FIELD", format!("생성 필드 `{f}` 없음"), *sp);
                    }
                    fs.insert(f.clone());
                }
                for f in required_fields(r) {
                    if !fs.contains(&f) {
                        self.d("DEF.MISSING_ITEM", format!("필수 필드 `{f}`가 expose create fields에 없음"), c.span);
                    }
                }
                json!({ "allow": allow, "fields": fs })
            }
        };
        o.insert("exposeCreate".into(), ec);

        let cp = match &r.expose_compose {
            None => Value::Null,
            Some(c) => {
                let scope = c.same_scope.as_ref().and_then(|e| {
                    let v = self.ex(e, &sc);
                    self.run(v).map(|x| x.0)
                });
                if let Some(scope) = &scope {
                    self.reject_hidden_reads(scope, &r.name, "compose의 sameScope", c.span);
                }
                let mut trs = BTreeSet::new();
                let mut patch_transitions = Map::new();
                for (t, sp) in &c.transitions {
                    if !r.transitions.iter().any(|x| &x.name == t) {
                        self.d("DEF.UNKNOWN_SYMBOL", format!("compose 전이 `{t}` 없음"), *sp);
                    }
                    if let Some(transition) = r.transitions.iter().find(|x| &x.name == t) {
                        if !transition.patch.is_empty() || !transition.expect.is_empty() || !transition.input.is_empty() {
                            // Newly admitted steps explicitly name a patch transition in compose
                            // and already expose ordinary id-target apply. Never infer broader
                            // input/expect/effect, reference, protected-field or self authority.
                            let normalized = &o["transitions"][t];
                            let exposure = &o["exposeApply"][t];
                            let patch = &normalized["patch"];
                            let plain = patch.as_array().is_some_and(|fields| {
                                !fields.is_empty()
                                    && fields.iter().all(|name| {
                                        let Some(name) = name.as_str() else { return false };
                                        let field = &o["fields"][name];
                                        name != "id"
                                            && field["encrypted"].is_null()
                                            && !r.field_read.iter().any(|(hidden, _, _)| hidden == name)
                                            && field["ty"].as_str().is_some_and(crate::contract_metadata::compose_patch_scalar)
                                    })
                            });
                            let public_id = exposure["target"].as_array().is_some_and(|targets| targets.iter().any(|target| target == "id"))
                                && exposure["internal"] == false
                                && exposure["targetAccess"].is_null();
                            if plain
                                && public_id
                                && transition.expect.is_empty()
                                && transition.input.is_empty()
                                && transition.effects.is_empty()
                                && !transition.delete
                                && transition.to.is_empty()
                            {
                                patch_transitions.insert(t.clone(), patch.clone());
                            } else {
                                self.d(
                                    "DEF.UNSUPPORTED",
                                    "compose의 전이 단계는 patch/expect/input 입력을 제공하지 않는다. 이 전이는 bundle.apply로 묶는다",
                                    *sp,
                                );
                            }
                        }
                    }
                    if r.expose_apply.iter().any(|x| &x.transition == t && x.internal) {
                        self.d("DEF.UNSUPPORTED", "compose는 internal 전이를 부를 수 없다(compose는 공개 호출이다)", *sp);
                    }
                    trs.insert(t.clone());
                }
                let mut creates = Map::new();
                for (res, srcs, sp) in &c.creates {
                    // H object keys already reject duplicate resources. A/E
                    // may declare multiple creates, but not repeat the same
                    // resource and silently replace its source allowlist.
                    if creates.contains_key(res) {
                        self.d("DEF.DUPLICATE", format!("compose create `{res}` 중복"), *sp);
                        continue;
                    }
                    match self.res.get(res.as_str()) {
                        Some(t) if t.expose_create.is_some() => {}
                        Some(_) => self.d("DEF.MISSING_ITEM", format!("compose create `{res}`에는 그 resource의 expose create(allow)가 필요"), *sp),
                        None => self.d("DEF.UNKNOWN_SYMBOL", format!("resource `{res}` 없음"), *sp),
                    }
                    let mut sv = vec![];
                    let mut seen_sources = BTreeSet::new();
                    for e in srcs {
                        // 출처는 대상 행의 경로만 받는다. 상수·호출은 실행기가 해석하지 않는다(R3-06).
                        if !matches!(e, Expr::Path(..)) {
                            self.d("DEF.UNSUPPORTED", format!("compose create `{res}`의 출처는 대상 행 경로여야 함"), *sp);
                            continue;
                        }
                        let v = self.ex(e, &sc);
                        if let Some((v, _)) = self.run(v) {
                            // Compare canonical paths, not text spellings:
                            // field/this.field and this/this.id denote the same source.
                            if let Some(path) = v.get("path") {
                                if !seen_sources.insert(path.to_string()) {
                                    self.d("DEF.DUPLICATE", format!("compose create `{res}`의 출처 중복"), span_of(e));
                                    continue;
                                }
                            }
                            // 출처 값은 서버가 읽어 호출자가 읽는 새 행에 복사한다. 가려진 필드면 그 값이 드러난다.
                            self.reject_hidden_reads(&v, &r.name, &format!("compose create `{res}`의 출처"), *sp);
                            sv.push(v);
                        }
                    }
                    creates.insert(res.clone(), json!({ "sources": sv }));
                }
                if c.bulk.is_none_or(|b| b < 1) {
                    self.d("DEF.MISSING_ITEM", "expose compose에 bulk maxRows(1 이상) 필요", c.span);
                }
                let self_row = match &c.self_row {
                    None => Value::Null,
                    Some((a, by, sp)) => {
                        let actor_ok = matches!((self.field_tt(&r.name, a), &self.actor), (Some(TT { ty: Ty::Ref(x), .. }), Some(ac)) if &x == ac);
                        let by_ok = matches!(self.field_tt(&r.name, by), Some(TT { ty: Ty::Ref(_), .. }));
                        if !actor_ok || !by_ok {
                            self.d("DEF.TYPE_MISMATCH", "selfRow는 `<actor 참조 필드> by <참조 필드>`", *sp);
                        }
                        // 자기 행은 대상과 같은 범위에서 찾아야 하므로 sameScope는 `by` 필드 그 자체여야 한다(r6 F01).
                        match &c.same_scope {
                            Some(Expr::Path(p, _)) if p.len() == 1 && &p[0] == by => {}
                            _ => self.d("DEF.TYPE_MISMATCH", format!("selfRow `by {by}`와 sameScope가 같은 필드여야 함"), *sp),
                        }
                        json!({ "actorField": a, "by": by })
                    }
                };
                let mut compose = json!({ "bulkMaxRows": c.bulk, "sameScope": scope, "transitions": trs, "creates": creates, "selfRow": self_row });
                if !patch_transitions.is_empty() {
                    compose["patchTransitions"] = Value::Object(patch_transitions);
                }
                compose
            }
        };
        o.insert("exposeCompose".into(), cp);

        let mut uq = vec![];
        let mut unique_declarations = BTreeSet::new();
        for (cols, sp) in &r.uniques {
            let ordered: Vec<_> = cols.iter().map(|(name, _)| name.as_str()).collect();
            if !unique_declarations.insert(ordered) {
                self.d("DEF.DUPLICATE", "duplicate unique declaration", *sp);
            }
            let mut members = BTreeSet::new();
            for (c, csp) in cols {
                if !members.insert(c.as_str()) {
                    self.d("DEF.DUPLICATE", format!("unique field `{c}` occurs twice"), *csp);
                }
                if !r.fields.iter().any(|x| &x.name == c) {
                    self.d("DEF.UNKNOWN_FIELD", format!("unique 필드 `{c}` 없음"), *csp);
                }
            }
            let _ = sp;
            uq.push(json!(cols.iter().map(|x| x.0.clone()).collect::<Vec<_>>()));
        }
        o.insert("unique".into(), Value::Array(uq));

        // DATA-21: an explicit natural-key upsert. Only a fully declared, ordered unique key can arbitrate concurrent inserts, so
        // the checker refuses anything the runtime would have to guess (nullable, encrypted, hidden or unexposed key fields).
        // Absent unless declared, so the facts and digest of every existing definition stay unchanged.
        if let Some(u) = &r.expose_upsert {
            let eu = self.upsert_facts(r, u);
            o.insert("exposeUpsert".into(), eu);
        }

        // 커밋 검사: 이 트랜잭션에서 만들거나 바꾼 행이 커밋 전에 만족해야 하는 조건.
        let mut ck = Map::new();
        for (n, e, sp) in &r.checks {
            if ck.contains_key(n) {
                self.d("DEF.DUPLICATE", format!("check `{n}` 중복"), *sp);
                continue;
            }
            let v = self.bool_of(e, &sc);
            if let Some(v) = self.run(v) {
                self.reject_hidden_check_compare(n, &v, r, *sp);
                ck.insert(n.clone(), v);
            }
        }
        o.insert("checks".into(), Value::Object(ck));

        let mut inv = Map::new();
        for (n, per, sp) in &r.invariants {
            let Some(l) = limits.get(n) else {
                self.d("DEF.UNKNOWN_SYMBOL", format!("invariant `{n}` 정의 없음. 실행식 없는 불변식은 허용하지 않음"), *sp);
                continue;
            };
            if l["on"] != json!(r.name) {
                self.d("DEF.TYPE_MISMATCH", format!("`{n}`은 `{}` 대상 정의", l["on"]), *sp);
                continue;
            }
            match self.field_tt(&r.name, per) {
                Some(TT { ty: Ty::Ref(_), .. }) => {}
                _ => {
                    self.d("DEF.UNKNOWN_FIELD", format!("`per {per}`는 이 resource의 참조 필드여야 함"), *sp);
                    continue;
                }
            }
            let deferred = r.deferred_invariants.contains(n);
            // 조건은 DB가 행별로 평가할 수 있는 표현으로 제한한다. N=1은 부분 고유 인덱스,
            // 더 큰 N은 쓰기 경로의 직렬화된 집계 검사로 집행한다.
            if !index_safe(&l["where"]) {
                self.d(
                    "DEF.UNSUPPORTED_INVARIANT",
                    format!("`{n}`: 조건은 이 행의 필드와 리터럴만 사용해야 함(시간·actor·하위조회 의존은 미지원)"),
                    *sp,
                );
                continue;
            }
            let enforcement = if l["atMost"] == json!(1) {
                json!({ "kind": "partialUniqueIndex", "columns": [per], "where": l["where"], "deferred": deferred })
            } else {
                json!({ "kind": "lockedCountCheck", "columns": [per], "where": l["where"], "max": l["atMost"], "deferred": deferred })
            };
            inv.insert(n.clone(), json!({ "per": per, "enforcement": enforcement }));
        }
        o.insert("invariants".into(), Value::Object(inv));

        let mut ext = Map::new();
        for x in &r.extensions {
            if let Some(v) = self.extension(x) {
                ext.insert(x.name.clone(), v);
            }
        }
        o.insert("extensions".into(), Value::Object(ext));
        Value::Object(o)
    }

    /// 전이의 `input` 선언을 검사한다. Int·Decimal non-null만, 8개 이하다(증감량 외의 값은 `patch`로 받는다).
    fn transition_input(&mut self, t: &Transition) -> (Vec<(String, TT)>, Value) {
        if t.input.len() > MAX_TRANSITION_INPUTS {
            self.d("DEF.UNSUPPORTED", format!("transition `{}`의 input은 {MAX_TRANSITION_INPUTS}개 이하", t.name), t.span);
        }
        let (typed, json) = self.params(&t.input);
        for (n, ty) in &typed {
            if ty.nullable || !matches!(ty.ty, Ty::Int | Ty::Decimal(_, _)) {
                self.d(
                    "DEF.TYPE_MISMATCH",
                    format!("transition `{}`의 input `{n}`은 null이 아닌 Int 또는 Decimal만, `{}`", t.name, ty.show()),
                    t.span,
                );
            }
        }
        // 증감 항은 양수만 받는다. 음수나 0이 들어오면 `-`가 더하기가 되어 호출자가 잔액·재고를 늘릴 수 있다.
        // Int는 정의가 `range` 하한 1 이상을 고정하고, Decimal은 범위 문법이 없어 런타임이 `> 0`을 검사한다.
        for (n, ty) in &t.input {
            if matches!(ty.name.as_str(), "Int") && ty.range.is_none_or(|(lo, _)| lo < 1) {
                self.d(
                    "DEF.BAD_RANGE",
                    format!("transition `{}`의 Int input `{n}`은 하한 1 이상의 range가 필요(`{n}: Int(1..100)`). 증감 항은 양수만 받는다", t.name),
                    t.span,
                );
            }
        }
        (typed, json)
    }

    fn check_effect_assignment_range(&mut self, kind: &str, resource: &str, field: &str, ty: &TT, value: &Expr, span: Span) {
        // Do not replace a type mismatch with a range error in an effect, and
        // do not try to evaluate dynamic expressions or match predicates.
        if !matches!((&ty.ty, value), (Ty::Int, Expr::Int(..)) | (Ty::Text, Expr::Str(..))) {
            return;
        }
        if let Some((lo, hi, n, text)) = self.res.get(resource).and_then(|target| literal_outside_range(target, field, value)) {
            let what = if text { "길이" } else { "값" };
            self.d("DEF.BAD_RANGE", format!("{kind} `{resource}.{field}`의 {what} {n}은 범위 {lo}..{hi} 밖"), span);
        }
    }

    fn effect(&mut self, r: &Resource, e: &Effect, sc: &Scope, tsc: &Scope) -> Option<Value> {
        match e {
            Effect::Create { resource, values, span } => {
                let Some(target) = self.res.get(resource.as_str()).copied() else {
                    self.d("DEF.UNKNOWN_SYMBOL", format!("생성 대상 `{resource}` 없음"), *span);
                    return None;
                };
                let mut vals = Map::new();
                for (f, v) in values {
                    if vals.contains_key(f) {
                        self.d("DEF.DUPLICATE", format!("`{resource}.{f}` 값 중복"), *span);
                        continue;
                    }
                    let Some(ft) = self.field_tt(resource, f) else {
                        self.d("DEF.UNKNOWN_FIELD", format!("`{resource}`에 필드 `{f}` 없음"), *span);
                        continue;
                    };
                    self.check_effect_assignment_range("create", resource, f, &ft, v, *span);
                    // Only the existing validated numeric transition input as a
                    // direct create field value; no input in other expressions.
                    let value_scope = if matches!(v, Expr::Path(path, _) if path.len() == 2 && path[0] == "input") { tsc } else { sc };
                    let res = self.expect(v, value_scope, Some(&ft)).and_then(|(val, vt)| {
                        if assignment_compatible(&vt, &ft) {
                            Ok(val)
                        } else {
                            Err(Diag::new("DEF.TYPE_MISMATCH", format!("`{resource}.{f}`({})에 `{}` 불가", ft.show(), vt.show()), *span))
                        }
                    });
                    if let Some(val) = self.run(res) {
                        // 가려진 필드를 읽는 값은 호출자가 읽는 행으로 복사된다.
                        self.reject_hidden_reads(&val, &r.name, &format!("create `{resource}.{f}` 효과의 값"), *span);
                        vals.insert(f.clone(), val);
                    }
                }
                self.effect_create_defaults(target, &mut vals, sc);
                for f in required_fields(target) {
                    if !vals.contains_key(&f) {
                        self.d("DEF.MISSING_ITEM", format!("`{resource}` 생성에 필수 필드 `{f}` 값 필요"), *span);
                    }
                }
                let _ = r;
                Some(json!({ "create": resource, "values": vals }))
            }
            Effect::Update { resource, max_rows, when, matches, values, span } => {
                if !self.res.contains_key(resource.as_str()) {
                    self.d("DEF.UNKNOWN_SYMBOL", format!("갱신 대상 `{resource}` 없음"), *span);
                    return None;
                }
                let typed = |pairs: &Vec<(String, Expr)>, what: &str, value_scope: &Scope, match_value: bool, cx: &mut Self| -> Map<String, Value> {
                    let mut out = Map::new();
                    for (f, v) in pairs {
                        if out.contains_key(f) {
                            cx.d("DEF.DUPLICATE", format!("`{resource}.{f}` {what} 중복"), *span);
                            continue;
                        }
                        let Some(ft) = cx.field_tt(resource, f) else {
                            cx.d("DEF.UNKNOWN_FIELD", format!("`{resource}`에 필드 `{f}` 없음"), *span);
                            continue;
                        };
                        // `f = f ± 항`: 앞의 f는 갱신 대상 행의 현재 값이고 항의 맨 이름·`this.`는 전이 대상 행이다.
                        if let (false, Expr::Arith(op, l, rhs, sp)) = (match_value, v) {
                            if let Some(val) =
                                cx.run(cx.arith(resource, &r.name, f, &ft, op, l, rhs, *sp, &Scope { allow_latest: false, ..tsc.clone() }, true))
                            {
                                if let Some(arith) = val.get("arith") {
                                    cx.reject_hidden_reads(arith, &r.name, &format!("update `{resource}.{f}`의 항"), *span);
                                }
                                let reduces = val["arith"]["steps"].as_array().is_some_and(|steps| steps.iter().any(|s| s["op"] == "-"));
                                cx.advise_effect_lower_bound(resource, f, if reduces { "-" } else { op }, *span);
                                out.insert(f.clone(), val);
                            }
                            continue;
                        }
                        if !match_value {
                            cx.check_effect_assignment_range("update", resource, f, &ft, v, *span);
                        }
                        let res = cx.expect(v, value_scope, Some(&ft)).and_then(|(val, vt)| {
                            if (match_value && same_target(&vt.ty, &ft.ty)) || (!match_value && assignment_compatible(&vt, &ft)) {
                                Ok(val)
                            } else {
                                Err(Diag::new("DEF.TYPE_MISMATCH", format!("`{resource}.{f}`({})에 `{}` 불가", ft.show(), vt.show()), *span))
                            }
                        });
                        if let Some(val) = cx.run(res) {
                            // 값은 복사 통로이고 대상 조건은 일치 여부(전이 성공·실패)로 가려진 값을 드러낸다.
                            cx.reject_hidden_reads(&val, &r.name, &format!("update `{resource}.{f}` 효과의 {what}"), *span);
                            out.insert(f.clone(), val);
                        }
                    }
                    out
                };
                // A nullable scalar is safe in an equality match: no selected row
                // matches nothing, and the runtime keeps its exact-target refusal.
                // Assignments retain their required-field nullability check.
                let value_scope = Scope { allow_latest: true, latest_target: Some(resource.clone()), ..sc.clone() };
                let m = typed(matches, "조건", &value_scope, true, self);
                let guard_scope = Scope { conditional_effect_guard: true, ..sc.clone() };
                let when = when.as_ref().and_then(|condition| self.run(self.bool_of(condition, &guard_scope)));
                if let Some(when) = &when {
                    self.reject_hidden_input_compare(when, &r.name, &format!("update `{resource}` 효과의 when"), *span, false);
                }
                let v = typed(values, "값", &value_scope, false, self);
                // Report absent syntax, not a second misleading missing-item error when
                // an explicitly supplied assignment was already rejected by type checking.
                if matches.is_empty() || values.is_empty() {
                    self.d("DEF.MISSING_ITEM", "update 효과에는 찾을 조건과 바꿀 값이 필요", *span);
                }
                let mut effect = json!({ "update": resource, "match": m, "values": v });
                if let Some(when) = when {
                    effect["when"] = when;
                }
                if let Some(max) = max_rows {
                    if !(1..=1000).contains(max) {
                        self.d("DEF.BAD_BUDGET", "many update maxRows는 1..1000", *span);
                    }
                    let scope = m.iter().find_map(|(field, value)| {
                        let ty = self.field_tt(resource, field)?;
                        let parent = matches!(&ty.ty, Ty::Ref(target) if target == &r.name) && !ty.nullable;
                        // this.id는 기존 경로 정규화에서 this와 같은 빈 segment가 된다.
                        (parent && value["path"]["root"] == "this" && value["path"]["segs"] == json!([])).then_some(field)
                    });
                    match scope {
                        None => self.d("DEF.UNSUPPORTED_EFFECT", "many update에는 non-null 부모 참조 = this.id 조건 필요", *span),
                        Some(field) if v.contains_key(field) => {
                            self.d("DEF.UNSUPPORTED_EFFECT", "many update의 부모 범위 참조는 바꿀 수 없음", *span);
                        }
                        Some(_) => {}
                    }
                    effect["maxRows"] = json!(max);
                }
                Some(effect)
            }
            Effect::Delete { resource, max_rows, matches, span } => {
                if !self.res.contains_key(resource.as_str()) {
                    self.d("DEF.UNKNOWN_SYMBOL", format!("삭제 대상 `{resource}` 없음"), *span);
                    return None;
                }
                let typed = |pairs: &Vec<(String, Expr)>, what: &str, cx: &mut Self| -> Map<String, Value> {
                    let mut out = Map::new();
                    for (f, v) in pairs {
                        if out.contains_key(f) {
                            cx.d("DEF.DUPLICATE", format!("`{resource}.{f}` {what} 중복"), *span);
                            continue;
                        }
                        let Some(ft) = cx.field_tt(resource, f) else {
                            cx.d("DEF.UNKNOWN_FIELD", format!("`{resource}`에 필드 `{f}` 없음"), *span);
                            continue;
                        };
                        let res = cx.expect(v, sc, Some(&ft)).and_then(|(val, vt)| {
                            if same_target(&vt.ty, &ft.ty) && (!vt.nullable || ft.nullable) {
                                Ok(val)
                            } else {
                                Err(Diag::new("DEF.TYPE_MISMATCH", format!("`{resource}.{f}`({})에 `{}` 불가", ft.show(), vt.show()), *span))
                            }
                        });
                        if let Some(val) = cx.run(res) {
                            cx.reject_hidden_reads(&val, &r.name, &format!("delete `{resource}.{f}` 효과의 {what}"), *span);
                            out.insert(f.clone(), val);
                        }
                    }
                    out
                };
                let m = typed(matches, "조건", self);
                if m.is_empty() {
                    self.d("DEF.MISSING_ITEM", "delete 효과에는 찾을 조건이 필요", *span);
                }
                let mut effect = json!({ "delete": resource, "match": m });
                if let Some(max) = max_rows {
                    if !(1..=1000).contains(max) {
                        self.d("DEF.BAD_BUDGET", "many delete maxRows는 1..1000", *span);
                    }
                    let scope = m.iter().find_map(|(field, value)| {
                        let ty = self.field_tt(resource, field)?;
                        let parent = matches!(&ty.ty, Ty::Ref(target) if target == &r.name);
                        (parent && value["path"]["root"] == "this" && value["path"]["segs"] == json!([])).then_some(field)
                    });
                    if scope.is_none() {
                        self.d("DEF.UNSUPPORTED_EFFECT", "many delete에는 부모 참조 = this.id 조건 필요", *span);
                    }
                    effect["maxRows"] = json!(max);
                }
                Some(effect)
            }
            Effect::Notify { to, topic, span } => {
                let res = self.ex(to, sc).and_then(|(v, t)| match (&t.ty, &self.actor) {
                    (Ty::Ref(x), Some(a)) if x == a && !t.nullable => Ok(v),
                    _ => Err(Diag::new("DEF.TYPE_MISMATCH", format!("notify 대상은 actor 타입 참조여야 함, `{}`", t.show()), *span)),
                });
                let v = self.run(res)?;
                Some(json!({ "notify": { "to": v, "topic": topic } }))
            }
        }
    }

    fn aggregate(&mut self, r: &Resource, a: &Aggregate) -> Option<Value> {
        let tt = self.type_of(Some(&r.name), &a.ty)?;
        match a.caller_filter.as_deref() {
            None => self.d("DEF.MISSING_ITEM", format!("aggregate `{}`에 `callerFilter` 필요", a.name), a.span),
            Some("none" | "read") => {}
            Some(x) => self.d("DEF.UNSUPPORTED", format!("`callerFilter {x}`는 지원하지 않음(허용: none, read)"), a.span),
        }
        match a.row_output.as_deref() {
            None => self.d("DEF.MISSING_ITEM", format!("aggregate `{}`에 `rowOutput` 필요", a.name), a.span),
            Some("none") => {}
            Some(x) => self.d("DEF.UNSUPPORTED", format!("`rowOutput {x}`는 지원하지 않음(허용: none)"), a.span),
        }
        let source = a.source.clone().unwrap_or_else(|| r.name.clone());
        if !self.res.contains_key(source.as_str()) {
            self.d("DEF.UNKNOWN_SYMBOL", format!("집계 source `{source}` 없음"), a.span);
            return None;
        }
        let mut product_fields = None;
        let mut public_count = false;
        let (release, release_field) = match a.release.as_deref() {
            None => {
                self.d("DEF.MISSING_ITEM", format!("aggregate `{}`에 `release` 필요", a.name), a.span);
                return None;
            }
            Some("count") => ("count", None),
            Some("count public") => {
                public_count = true;
                ("count", None)
            }
            Some(x) => match x.strip_suffix(')').and_then(|x| x.split_once('(')) {
                Some(("sumProduct", fields)) => {
                    let Some((left, right)) = fields.split_once(',') else {
                        self.d("DEF.UNSUPPORTED", "sumProduct는 두 필드가 필요함", a.span);
                        return None;
                    };
                    product_fields = Some([left.trim().to_string(), right.trim().to_string()]);
                    ("sumProduct", None)
                }
                Some((f @ ("sum" | "min" | "max" | "avg" | "countDistinct"), field)) => (f, Some(field.trim().to_string())),
                _ => {
                    self.d(
                        "DEF.UNSUPPORTED",
                        format!("`release {x}`는 지원하지 않음(허용: count, count public, sum(f), min(f), max(f), avg(f), countDistinct(f), sumProduct(a,b))"),
                        a.span,
                    );
                    return None;
                }
            },
        };
        match &release_field {
            None if release == "sumProduct" => {
                let fields = product_fields.as_ref().expect("sumProduct fields");
                let mut scale = 0u16;
                for field in fields {
                    match self.field_tt(&source, field) {
                        Some(TT { ty: Ty::Int, .. }) => {}
                        Some(TT { ty: Ty::Decimal(_, s), .. }) => scale += u16::from(s),
                        Some(t) => self.d("DEF.TYPE_MISMATCH", format!("sumProduct({field})는 Int 또는 Decimal 필드만, `{}`", t.show()), a.span),
                        None => self.d("DEF.UNKNOWN_FIELD", format!("집계 대상 `{source}.{field}` 없음"), a.span),
                    }
                    if self.res.get(source.as_str()).is_some_and(|r| r.field_read.iter().any(|x| &x.0 == field)) {
                        self.d(
                            "DEF.POLICY_FIELD_NOT_AGGREGATABLE",
                            format!("`{source}.{field}`에는 field read 정책이 있어 sumProduct로 집계할 수 없음"),
                            a.span,
                        );
                    }
                    if self.res.get(source.as_str()).is_some_and(|r| r.fields.iter().any(|x| &x.name == field && x.ty.encrypted.is_some())) {
                        self.d("DEF.UNSUPPORTED", format!("암호화 필드 `{source}.{field}`는 sumProduct로 집계할 수 없음"), a.span);
                    }
                }
                if !matches!(tt.ty, Ty::Decimal(_, s) if u16::from(s) == scale) || tt.nullable {
                    self.d("DEF.TYPE_MISMATCH", format!("sumProduct 결과는 두 필드의 scale 합({scale})과 같은 non-null Decimal이어야 함"), a.span);
                }
            }
            None if tt.ty != Ty::Int => self.d("DEF.TYPE_MISMATCH", "count 집계 타입은 Int", a.span),
            None => {}
            Some(field) => {
                // countDistinct는 값 집계로 취급한다. 문자열/enum은 DB collation 계약을 정하기 전에는 제외한다.
                let mut decimal_sum = None;
                let mut decimal_extreme = None;
                match self.field_tt(&source, field) {
                    Some(TT { ty: Ty::Int, .. }) => {}
                    Some(TT { ty: Ty::Decimal(p, sc), .. }) if release == "sum" => decimal_sum = Some((p, sc)),
                    Some(TT { ty: Ty::Decimal(p, sc), .. }) if matches!(release, "min" | "max") => decimal_extreme = Some((p, sc)),
                    Some(TT { ty: Ty::Decimal(..), .. }) if release == "avg" => {}
                    Some(TT { ty: Ty::Decimal(..) | Ty::Bool | Ty::Date | Ty::Time | Ty::Id(_) | Ty::Ref(_), .. }) if release == "countDistinct" => {}
                    Some(t) if release == "countDistinct" => self.d(
                        "DEF.TYPE_MISMATCH",
                        format!("`countDistinct({field})`는 Int, Decimal, Bool, Date, Time, Id 또는 Ref 필드만, `{}`", t.show()),
                        a.span,
                    ),
                    Some(t) if release == "sum" => {
                        self.d("DEF.TYPE_MISMATCH", format!("`sum({field})`는 Int 또는 Decimal 필드만, `{}`", t.show()), a.span)
                    }
                    Some(t) => self.d("DEF.TYPE_MISMATCH", format!("`{release}({field})`는 Int 또는 Decimal 필드만, `{}`", t.show()), a.span),
                    None => self.d("DEF.UNKNOWN_FIELD", format!("집계 대상 `{source}.{field}` 없음"), a.span),
                }
                // count는 행 수만 내보내지만 sum/min/max는 값을 드러낸다. 가려진 필드의 합계로 값이 새지 않게 한다.
                if self.res.get(source.as_str()).is_some_and(|s| s.field_read.iter().any(|x| &x.0 == field)) {
                    self.d(
                        "DEF.POLICY_FIELD_NOT_AGGREGATABLE",
                        format!("`{source}.{field}`에는 field read 정책이 있어 {release}로 집계할 수 없음"),
                        a.span,
                    );
                }
                // 암호문은 더할 수 없다. 암호화는 Decimal에서만 가능하므로 Int 집계에는 해당하지 않던 검사다.
                if self.res.get(source.as_str()).is_some_and(|s| s.fields.iter().any(|x| &x.name == field && x.ty.encrypted.is_some())) {
                    self.d("DEF.UNSUPPORTED", format!("암호화 필드 `{source}.{field}`는 {release}로 집계할 수 없음"), a.span);
                }
                if release == "countDistinct" {
                    if tt.ty != Ty::Int || tt.nullable {
                        self.d("DEF.TYPE_MISMATCH", "countDistinct 집계 타입은 null이 아닌 Int", a.span);
                    }
                } else if release == "avg" {
                    if !matches!(tt.ty, Ty::Decimal(..)) || !tt.nullable {
                        self.d("DEF.TYPE_MISMATCH", "avg 집계 타입은 nullable Decimal(p,s)이어야 함", a.span);
                    }
                    if a.group_key.is_none() {
                        self.d("DEF.UNSUPPORTED", "avg 집계는 groupKey가 필요함(단독 집계 NULL은 접근 거부와 구분되지 않음)", a.span);
                    }
                } else if let Some((p, sc)) = decimal_extreme {
                    if tt.ty != Ty::Decimal(p, sc) || !tt.nullable {
                        self.d("DEF.TYPE_MISMATCH", format!("`{release}({field})`는 `Decimal({p},{sc})?` 결과 타입이 필요함"), a.span);
                    }
                    if a.group_key.is_none() {
                        self.d("DEF.UNSUPPORTED", format!("{release} 집계는 groupKey가 필요함(빈 집합은 null)"), a.span);
                    }
                } else {
                    match decimal_sum {
                        Some((p, sc)) => match tt.ty {
                            Ty::Decimal(rp, rs) if rs == sc && rp >= p && !tt.nullable => {}
                            _ => self.d(
                                "DEF.TYPE_MISMATCH",
                                format!(
                                    "`sum({field})`는 Decimal 필드(`Decimal({p},{sc})`)의 합이라 집계 타입은 null이 아닌 `Decimal(p',{sc})`(p' >= {p})여야 함, `{}`. 합이 p'의 정수부를 넘으면 `WIRE.OUTPUT_INVALID`이고 반올림은 하지 않는다",
                                    tt.show()
                                ),
                                a.span,
                            ),
                        },
                        None if tt.ty != Ty::Int => self.d("DEF.TYPE_MISMATCH", format!("{release} 집계 타입은 Int"), a.span),
                        None => {}
                    }
                    // 빈 집합의 min/max는 NULL이다. 단독 집계는 NULL을 접근 거부로 읽으므로 행별에서만 연다.
                    if release != "sum" && (a.group_key.is_none() || !tt.nullable) {
                        self.d("DEF.UNSUPPORTED", format!("{release} 집계는 groupKey가 있고 타입이 `Int?`여야 함(빈 집합은 null)"), a.span);
                    }
                }
            }
        }
        if let Some(g) = &a.group_key {
            match self.field_tt(&source, g) {
                Some(TT { ty: Ty::Ref(t), .. }) if t == r.name => {}
                _ => self.d("DEF.GROUP_KEY_MISMATCH", format!("groupKey `{g}`는 `{source}`에서 `{}`를 가리키는 필드여야 함", r.name), a.span),
            }
        }
        let (input, ij) = self.params(&a.input);
        let access = match &a.source_access {
            None => {
                self.d("DEF.MISSING_ITEM", format!("aggregate `{}`에 sourceAccess 필요. 원본 행 정책을 자동으로 물려받지 않음", a.name), a.span);
                return None;
            }
            Some(AccessRef::Name(n)) => match self.accesses.get(n.as_str()).map(|x| &x.body) {
                Some(AccessBody::TotalOfVisible(p, _)) => {
                    if p != &r.name || a.group_key.is_none() {
                        let mut why = vec![];
                        if p != &r.name {
                            why.push(format!("인자가 `{p}`이지만 집계를 선언한 `{}`여야 함", r.name));
                        }
                        if a.group_key.is_none() {
                            why.push(format!("aggregate `{}`에 groupKey가 없음", a.name));
                        }
                        self.d(
                            "DEF.ACCESS_MISMATCH",
                            format!("`{n}`은 `{}`를 참조하는 `{source}`의 groupKey 집계에서만 사용({})", r.name, why.join(", ")),
                            a.span,
                        );
                    }
                    json!({ "ref": n })
                }
                Some(AccessBody::Guard(_)) => {
                    self.d("DEF.ARITY_MISMATCH", format!("guard access `{n}`에는 인자가 필요"), a.span);
                    return None;
                }
                None => {
                    self.d("DEF.UNKNOWN_SYMBOL", format!("access `{n}` 없음"), a.span);
                    return None;
                }
            },
            Some(AccessRef::Call(n, args)) => {
                let acc = match self.accesses.get(n.as_str()) {
                    Some(x) if matches!(x.body, AccessBody::Guard(_)) => *x,
                    Some(_) => {
                        self.d("DEF.ARITY_MISMATCH", format!("`{n}`은 인자를 받지 않음"), a.span);
                        return None;
                    }
                    None => {
                        self.d("DEF.UNKNOWN_SYMBOL", format!("access `{n}` 없음"), a.span);
                        return None;
                    }
                };
                let mut sc = self.base_scope();
                sc.input = input.clone();
                let av = self.args_against(n, &acc.params, args, &sc, a.span);
                let av = self.run(av)?;
                // guard 본문은 호출 지점에서 보이지 않는다. 호출자의 `input`을 받는 guard가 가려진 필드를 읽으면 ACCESS_DENIED 경계로 값이 샌다.
                if av.iter().any(facts_mention_input) {
                    let mut hits = vec![];
                    self.access_hidden_reads(n, &mut hits);
                    hits.sort();
                    hits.dedup();
                    for h in hits {
                        self.d(
                            "DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION",
                            format!("aggregate `{}`의 sourceAccess `{n}`가 호출자의 `input`을 받으면서 field read 정책이 있는 `{h}`를 읽을 수 없음(접근 거부의 경계로 가려진 값이 추론됨)", a.name),
                            a.span,
                        );
                    }
                }
                json!({ "ref": n, "args": av })
            }
        };
        let where_ = match &a.where_ {
            None => Value::Null,
            Some(e) => {
                let mut sc = self.base_scope();
                sc.this = Some(source.clone());
                sc.input = input;
                let w = self.bool_of(e, &sc);
                self.run(w)?
            }
        };
        // 호출자가 정하는 `input`을 where에서 가려진 필드와 견주면 count·sum의 값 변화로 가려진 값을 이분 탐색한다.
        self.reject_hidden_input_compare(&where_, &source, &format!("aggregate `{}`의 where", a.name), a.span, false);
        // 호출자 filter는 원본 행 정책을 거치지 않고 WHERE에 붙는다. 정책 없이 값별 count를 받으면 숨은 행의 값을 한 값씩 확인할 수 있다.
        // 기본 count는 원본 `rows read`를 걸어 세므로 숨은 행이 호출자 filter의 값에 섞이지 않는다. 공개 count와 다른 집계만 정책 함의를 요구한다.
        if a.caller_filter.as_deref() == Some("read") && (release != "count" || public_count) {
            if let Some(policy) = self.res.get(source.as_str()).and_then(|s| s.row_read.as_ref()) {
                let mut sc = self.base_scope();
                sc.this = Some(source.clone());
                let required = self.bool_of(policy, &sc).ok();
                if required.is_some_and(|policy| !implies_policy(&where_, &policy)) {
                    self.d(
                        "DEF.CALLER_FILTER_POLICY_REQUIRED",
                        format!(
                            "aggregate `{}`: `callerFilter read`는 where가 `{source}`의 `rows read` 정책을 함의해야 함(정책 전체나 정책의 OR 가지를 AND 항으로 쓴다. 아니면 호출자가 읽을 수 없는 행의 필드 값을 필터로 확인할 수 있음)",
                            a.name
                        ),
                        a.span,
                    );
                }
            }
        }
        // 공개 count: 행 정책을 적용하지 않으므로 응답 값이 호출자가 읽을 수 있는 행 수와 다를 수 있다. 계약이며 값은 바뀌지 않는다.
        // 기본 count(공개 아님)는 원본 `rows read`를 적용한다. 원본에 정책이 없으면 전부 거부가 기본이라 값은 항상 0이다.
        if release == "count" && !public_count && self.res.get(source.as_str()).is_some_and(|s| s.row_read.is_none()) {
            self.advisory(
                "DEF.ADVISORY_COUNT_SOURCE_UNREADABLE",
                format!(
                    "aggregate `{}`의 count는 원본 `{source}`에 `rows read`가 없어(전부 거부가 기본) 호출자가 읽을 수 있는 행이 없으므로 항상 0이다. `{source}`에 `rows read`를 쓰거나, 모든 행을 세는 것이 의도면 `release count public`으로 명시한다",
                    a.name
                ),
                a.span,
            );
        }
        if release == "count" && public_count && a.where_.is_none() {
            let filter = if a.caller_filter.as_deref() == Some("read") {
                " 호출자 filter(`callerFilter read`)로 숨은 행의 필드 값을 센다."
            } else {
                ""
            };
            self.advisory(
                "DEF.ADVISORY_PUBLIC_COUNT",
                format!(
                    "aggregate `{}`는 where 없는 공개 count(`release count public`): `{source}`의 `rows read` 정책을 적용하지 않고 sourceAccess가 허용한 모든 행을 세므로 호출자가 읽을 수 없는 행도 포함하고 숨은 행이 늘면 값이 바뀐다.{filter} 의도한 공개 값이 아니면 where에 행 정책을 적는다",
                    a.name
                ),
                a.span,
            );
        }
        // 공개 count의 `input` 탐침: where가 호출자의 input을 쓰면 값을 바꿔 가며 읽을 수 없는 행의 필드 값 분포를 센다. 값은 바뀌지 않는다.
        if release == "count" && public_count && a.where_.is_some() && facts_mention_input(&where_) {
            // rows read가 없는 원본은 모든 행이 호출자에게 안 보이는 기본 거부라 센 행은 모두 숨은 행이다. 정책이 있으면 where가 그것을 함의하거나 정책이 true일 때만 숨은 행이 없다.
            let hides_rows = match self.res.get(source.as_str()).and_then(|s| s.row_read.as_ref()) {
                None => true,
                Some(policy) => {
                    let mut sc = self.base_scope();
                    sc.this = Some(source.clone());
                    self.bool_of(policy, &sc).ok().is_some_and(|p| p != json!({"lit": true}) && !implies_policy(&where_, &p))
                }
            };
            // guard가 where의 input을 모두 받으면 호출자가 고를 수 있는 값의 범위를 guard가 정한다. guard 본문이 실제로 제한하는지는 구조로 못 본다.
            let mut where_inputs = BTreeSet::new();
            collect_input_roots(&where_, &mut where_inputs);
            let mut guard_inputs = BTreeSet::new();
            collect_input_roots(&access["args"], &mut guard_inputs);
            if hides_rows && !where_inputs.is_subset(&guard_inputs) {
                self.advisory(
                    "DEF.ADVISORY_PUBLIC_COUNT_INPUT",
                    format!(
                        "aggregate `{}`의 count는 where에 호출자의 `input`을 쓰는 공개 count: `{source}`의 `rows read` 정책을 적용하지 않으므로 호출자가 input 값을 바꿔 가며 읽을 수 없는 행의 필드 값을 센다(이분 탐색으로 숨은 값을 추정할 수 있음). 의도한 공개 값이 아니면 where에 행 정책을 AND 항으로 적고, sourceAccess guard가 같은 input을 제한하게 하거나 sum 집계를 쓴다",
                        a.name
                    ),
                    a.span,
                );
            }
        }
        let mut out = json!({
            "ty": tt.show(), "tyRange": a.ty.range.map(|(x, y)| json!([x, y])), "input": ij, "source": source, "sourceAccess": access, "groupKey": a.group_key,
            "where": where_, "callerFilter": a.caller_filter, "rowOutput": a.row_output, "release": release,
        });
        // 기본 count의 facts는 그대로 둔다. 키를 늘리면 기존 배포의 실행 digest가 바뀐다. 공개 count만 `countScope`를 더한다.
        if public_count {
            out["countScope"] = json!("public");
        }
        if let Some(f) = release_field {
            out["releaseField"] = json!(f);
        }
        if let Some(fields) = product_fields {
            out["releaseFields"] = json!(fields);
        }
        Some(out)
    }

    /// One-hop read-only path. Both the relationship and terminal scalar must be explicitly visible.
    fn relation_read_type(&self, r: &Resource, e: &ExposeRead, path: &str) -> Option<TT> {
        let (rel, field) = path.split_once('.')?;
        if field.contains('.') || r.field_read.iter().any(|x| x.0 == rel) {
            return None;
        }
        let TT { ty: Ty::Ref(target), .. } = self.field_tt(&r.name, rel)? else { return None };
        if r.fields.iter().any(|f| f.name == rel && f.ty.encrypted.is_some()) {
            return None;
        }
        let related = self.res.get(target.as_str())?;
        let exposed = related.expose_read.as_ref()?;
        if !e.traverse.iter().any(|(name, select, _)| name == rel && select.iter().any(|(f, _)| f == field))
            || !exposed.select.iter().any(|(f, _)| f == field)
            || related.field_read.iter().any(|x| x.0 == field)
            || related.fields.iter().any(|f| f.name == field && f.ty.encrypted.is_some())
        {
            return None;
        }
        let tt = self.field_tt(&target, field)?;
        matches!(tt.ty, Ty::Text | Ty::Bool | Ty::Int | Ty::Decimal(..) | Ty::Date | Ty::Time).then_some(tt)
    }

    /// 선언한 window 투영의 검사와 facts. 입력 행 상한(`budget windowRows`)이 필수이며, 분할·정렬·값 필드는 모두
    /// 노출된 비보호 평문 필드여야 한다. 그래야 순위와 이동 평균이 숨은 값을 드러내지 못한다.
    fn windows(&mut self, r: &Resource, e: &ExposeRead, out: &Value) -> Value {
        const MAX_WINDOWS: usize = 8;
        const MAX_KEYS: usize = 4;
        const MAX_FRAME: i64 = 1000;
        const MAX_WINDOW_ROWS: i64 = 100_000;
        let mut facts = Map::new();
        if e.windows.is_empty() {
            self.d("DEF.BAD_BUDGET", "windowRows는 window 선언과 함께만 쓸 수 있음", e.span);
            return Value::Object(facts);
        }
        let root = !out["budget"].is_null();
        if !root {
            self.d("DEF.BAD_BUDGET", "window requires a root read budget", e.span);
        }
        if e.windows.len() > MAX_WINDOWS {
            self.d("DEF.UNSUPPORTED", format!("window는 read마다 {MAX_WINDOWS}개까지"), e.span);
        }
        match b_window_rows(&e.budget) {
            None => self.d("DEF.MISSING_ITEM", "window에는 budget windowRows(입력 행 상한)가 필요(무제한 기본값 없음)", e.span),
            Some(n) if !(1..=MAX_WINDOW_ROWS).contains(&n) => self.d("DEF.BAD_BUDGET", format!("windowRows는 1 이상 {MAX_WINDOW_ROWS} 이하"), e.span),
            Some(n) => {
                if out["budget"]["cost"].as_i64().is_some_and(|cost| n >= cost) {
                    self.d("DEF.BAD_BUDGET", "budget cost는 windowRows보다 커야 window를 호출할 수 있음", e.span);
                }
            }
        }
        let exposed_plain = |this: &Self, field: &str| -> bool {
            out["select"][field] == "field"
                && !r.fields.iter().any(|f| f.name == field && f.ty.encrypted.is_some())
                && this.field_tt(&r.name, field).is_some()
        };
        let mut seen = BTreeSet::new();
        for w in &e.windows {
            if !seen.insert(w.name.clone()) {
                self.d("DEF.DUPLICATE", format!("window `{}` 중복", w.name), w.span);
            }
            if out["select"].get(&w.name).is_some() {
                self.d("DEF.DUPLICATE", format!("window `{}`는 노출된 필드·집계 이름과 같을 수 없음", w.name), w.span);
            }
            let ranking = matches!(w.func.as_str(), "rowNumber" | "rank" | "denseRank");
            if !ranking && !matches!(w.func.as_str(), "sum" | "avg") {
                self.d("DEF.UNSUPPORTED", format!("window 함수 `{}` 없음. rowNumber, rank, denseRank, sum, avg", w.func), w.span);
            }
            let mut value = Value::Null;
            if let Some((field, sp)) = &w.field {
                let tt = self.field_tt(&r.name, field);
                let digits_ok = match tt.as_ref().map(|t| &t.ty) {
                    Some(Ty::Int) => true,
                    Some(Ty::Decimal(p, _)) => *p <= 33,
                    _ => false,
                };
                if !digits_ok || !exposed_plain(self, field) {
                    self.d(
                        "DEF.UNSUPPORTED",
                        format!("window {} 값 `{field}`는 노출된 비보호 Int 또는 Decimal(정밀도 33 이하) 필드여야 함", w.func),
                        *sp,
                    );
                }
                value = json!(field);
            }
            if w.partition.len() > MAX_KEYS || w.order.len() > MAX_KEYS {
                self.d("DEF.UNSUPPORTED", format!("window partition·order는 각각 {MAX_KEYS}개까지"), w.span);
            }
            let mut keys = BTreeSet::new();
            let mut partition = vec![];
            for (field, sp) in &w.partition {
                if !keys.insert(("p", field.clone())) {
                    self.d("DEF.DUPLICATE", format!("window partition `{field}` 중복"), *sp);
                }
                // A reference partitions by its raw foreign-key id, so it is allowed only where the read already publishes that id
                // (`refIds`; `exposed_plain` requires the unguarded kind). A guarded reference shows null when its target is hidden, and a
                // partition by the raw id would let the caller see which rows share a hidden target.
                let ty = self.field_tt(&r.name, field).map(|t| t.ty);
                let ok = matches!(ty, Some(Ty::Int | Ty::Bool | Ty::Text | Ty::Date | Ty::Enum(_) | Ty::Ref(_)));
                if !ok || !exposed_plain(self, field) {
                    let hint = if matches!(ty, Some(Ty::Ref(_))) {
                        ". 참조 필드는 `expose read`의 `refIds`로 원시 id를 공개한 경우에만 partition에 쓸 수 있음(공개하지 않은 참조는 대상 행이 안 보이면 null이라 묶음으로 숨은 대상이 드러남)"
                    } else {
                        ""
                    };
                    self.d(
                        "DEF.UNSUPPORTED",
                        format!("window partition `{field}`는 노출된 비보호 Int·Bool·Text·Date·enum 필드이거나 `refIds`로 공개한 참조여야 함{hint}"),
                        *sp,
                    );
                }
                partition.push(json!(field));
            }
            if w.order.is_empty() {
                self.d("DEF.MISSING_ITEM", format!("window `{}`에는 order가 필요(순서가 정해져야 결과가 결정적)", w.name), w.span);
            }
            let mut order = vec![];
            for (field, desc, sp) in &w.order {
                if !keys.insert(("o", field.clone())) {
                    self.d("DEF.DUPLICATE", format!("window order `{field}` 중복"), *sp);
                }
                let ok = matches!(
                    self.field_tt(&r.name, field).map(|t| t.ty),
                    Some(Ty::Int | Ty::Decimal(..) | Ty::Bool | Ty::Text | Ty::Date | Ty::Time | Ty::Enum(_))
                );
                if !ok || !exposed_plain(self, field) {
                    self.d(
                        "DEF.UNSUPPORTED",
                        format!("window order `{field}`는 노출된 비보호 Int·Decimal·Bool·Text·Date·Time·enum 필드여야 함"),
                        *sp,
                    );
                }
                order.push(json!({"field": field, "desc": desc}));
            }
            let frame = match (ranking, w.frame) {
                (true, Some(_)) => {
                    self.d("DEF.UNSUPPORTED", format!("{} window에는 frame을 쓰지 않음", w.func), w.span);
                    Value::Null
                }
                (true, None) => Value::Null,
                (false, None) => {
                    self.d(
                        "DEF.MISSING_ITEM",
                        format!("{} window에는 명시 frame(rows N preceding 또는 rows unbounded preceding)이 필요", w.func),
                        w.span,
                    );
                    Value::Null
                }
                (false, Some(None)) => json!({"kind": "rows", "preceding": null}),
                (false, Some(Some(n))) => {
                    if !(1..=MAX_FRAME).contains(&n) {
                        self.d("DEF.BAD_LIMIT", format!("window frame preceding은 1 이상 {MAX_FRAME} 이하"), w.span);
                    }
                    json!({"kind": "rows", "preceding": n})
                }
            };
            facts.insert(w.name.clone(), json!({"fn": w.func, "field": value, "partition": partition, "order": order, "frame": frame}));
        }
        Value::Object(facts)
    }

    fn expose(&mut self, r: &Resource, e: &ExposeRead) -> Value {
        let mut kinds = Map::new();
        let mut open_ids = BTreeSet::new();
        for (n, sp) in &e.ref_ids {
            if !open_ids.insert(n.as_str()) {
                self.d("DEF.DUPLICATE", format!("refIds `{n}` 중복"), *sp);
            } else if !e.select.iter().any(|(s, _)| s == n) || !r.fields.iter().any(|f| &f.name == n) {
                self.d("DEF.UNKNOWN_FIELD", format!("refIds `{n}`: `{}`의 expose select에 있는 필드여야 함", r.name), *sp);
            } else if !matches!(self.field_tt(&r.name, n), Some(TT { ty: Ty::Ref(_), .. })) {
                self.d("DEF.TYPE_MISMATCH", format!("refIds `{n}`는 참조 필드가 아님"), *sp);
            }
        }
        for (s, sp) in &e.select {
            if r.fields.iter().any(|f| &f.name == s) {
                let policy = r.field_read.iter().any(|x| &x.0 == s);
                // 창시자 결정(2026-10-13, O-01): 참조를 직접 select하면 기본은 대상 행 정책을 적용한다(안 보이면 null).
                // refIds로 선언한 참조만 원시 id를 그대로 공개한다.
                let guarded = matches!(self.field_tt(&r.name, s), Some(TT { ty: Ty::Ref(_), .. })) && !open_ids.contains(s.as_str());
                let k = match (guarded, policy) {
                    (true, true) => "refVisibleWithPolicy",
                    (true, false) => "refVisible",
                    (false, true) => "fieldWithPolicy",
                    (false, false) => "field",
                };
                kinds.insert(s.clone(), json!(k));
            } else if let Some(a) = r.aggregates.iter().find(|a| &a.name == s) {
                if a.group_key.is_none() || !a.input.is_empty() {
                    self.d("DEF.AGG_NOT_SELECTABLE", format!("`{s}`는 행별 집계가 아니어서 select 불가"), *sp);
                }
                kinds.insert(s.clone(), json!("aggregate"));
            } else {
                self.d("DEF.UNKNOWN_FIELD", format!("select `{s}`: `{}`에 필드/집계 없음", r.name), *sp);
            }
        }
        let mut filters = BTreeSet::new();
        for (f, op, sp) in &e.filter {
            let Some(tt) = self.field_tt(&r.name, f) else {
                if let Some(a) = r.aggregates.iter().find(|a| &a.name == f) {
                    // Range-only predicates do not become write-target eq filters.
                    let allowed = kinds.get(f).is_some_and(|k| k == "aggregate")
                        && a.group_key.is_some()
                        && a.input.is_empty()
                        && matches!(op.as_str(), "gte" | "lte" | "gt" | "lt")
                        && self.type_of(Some(&r.name), &a.ty).is_some_and(|t| matches!(t.ty, Ty::Int | Ty::Decimal(..)));
                    if allowed {
                        filters.insert(format!("{f}.{op}"));
                    } else {
                        self.d("DEF.OP_TYPE_MISMATCH", format!("집계 `{f}` filter는 select된 행별 숫자 집계의 gte/lte/gt/lt만 허용"), *sp);
                    }
                    continue;
                }
                self.d("DEF.UNKNOWN_FIELD", format!("filter 대상 `{f}` 없음"), *sp);
                continue;
            };
            if r.field_read.iter().any(|x| &x.0 == f) {
                self.d(
                    "DEF.POLICY_FIELD_NOT_FILTERABLE",
                    format!("`{f}`에는 field read 정책이 있어 filter에 올릴 수 없음(가려진 값이 결과 유무로 추론됨)"),
                    *sp,
                );
            }
            let ok = match op.as_str() {
                // Ref는 대상 행의 Id로 비교한다(값은 Id wire를 따른다). 같은 검사를 필드 단위로 거치므로 filter 대상 규칙은 연산자와 무관하게 적용된다.
                "eq" => true,
                // in: 값 배열. 범위 비교 대상(Time/Int)과 Bool은 제외한다. 배열 길이 상한은 호출 시점(plan.rs MAX_IN_VALUES)에서 검사한다.
                "in" => matches!(tt.ty, Ty::Text | Ty::Email | Ty::Enum(_) | Ty::Id(_) | Ty::Ref(_)),
                // isNull: bool 값. 항상 값이 있는 필드에는 의미가 없으므로 nullable 필드에만 연다.
                "isNull" => tt.nullable,
                "gte" | "lte" | "gt" | "lt" => matches!(tt.ty, Ty::Time | Ty::Date | Ty::Int | Ty::Decimal(_, _) | Ty::Id(_)),
                "prefix" => tt.ty == Ty::Text,
                // contains: 리터럴 부분일치(Text만). 대소문자 무시(icontains)는 DB collation 의존이라 보류.
                "contains" => tt.ty == Ty::Text,
                // like: SQL LIKE pattern semantics; % and _ are wildcards (Text only).
                "like" => tt.ty == Ty::Text,
                "fullText" => {
                    tt.ty == Ty::Text
                        && kinds.get(f).is_some_and(|k| k == "field")
                        && e.budget.is_some()
                        && !r.fields.iter().any(|field| &field.name == f && field.ty.encrypted.is_some())
                }
                _ => {
                    self.d("DEF.UNKNOWN_OPERATOR", format!("filter 연산 `{op}` 없음"), *sp);
                    continue;
                }
            };
            if !ok {
                self.d("DEF.OP_TYPE_MISMATCH", format!("`{f}`({})에 `{op}` 불가", tt.show()), *sp);
            }
            filters.insert(format!("{f}.{op}"));
        }
        let mut sorts = BTreeSet::new();
        for (s, sp) in &e.sort {
            if r.field_read.iter().any(|x| &x.0 == s) {
                self.d(
                    "DEF.POLICY_FIELD_NOT_FILTERABLE",
                    format!("`{s}`에는 field read 정책이 있어 sort에 올릴 수 없음(가려진 값이 정렬 순서로 추론됨)"),
                    *sp,
                );
            }
            match self.field_tt(&r.name, s) {
                Some(TT { ty: Ty::Ref(_), .. }) if s == "id" => {}
                Some(TT { ty: Ty::Ref(_) | Ty::Json, .. }) => self.d("DEF.OP_TYPE_MISMATCH", format!("`{s}`는 정렬 불가 타입"), *sp),
                Some(_) => {}
                None => {
                    if let Some(a) = r.aggregates.iter().find(|a| &a.name == s) {
                        if kinds.get(s).is_none_or(|k| k != "aggregate")
                            || a.group_key.is_none()
                            || !a.input.is_empty()
                            || !self.type_of(Some(&r.name), &a.ty).is_some_and(|t| matches!(t.ty, Ty::Int | Ty::Decimal(..)))
                        {
                            self.d("DEF.OP_TYPE_MISMATCH", format!("집계 `{s}` sort는 select된 행별 숫자 집계만 허용"), *sp);
                        }
                    } else {
                        self.d("DEF.UNKNOWN_FIELD", format!("sort 대상 `{s}` 없음"), *sp);
                    }
                }
            }
            sorts.insert(s.clone());
        }
        let mut trav = Map::new();
        for (rel, sel, sp) in &e.traverse {
            let target = match self.field_tt(&r.name, rel) {
                Some(TT { ty: Ty::Ref(t), .. }) => t,
                _ => {
                    self.d("DEF.UNKNOWN_FIELD", format!("traverse `{rel}`는 참조 필드가 아님"), *sp);
                    continue;
                }
            };
            let tres = self.res[target.as_str()];
            let Some(te) = &tres.expose_read else {
                self.d("DEF.TRAVERSE_NOT_EXPOSED", format!("`{target}`에 expose read가 없어 traverse 불가"), *sp);
                continue;
            };
            let mut ss = BTreeSet::new();
            for (s, ssp) in sel {
                if !te.select.iter().any(|x| &x.0 == s) {
                    self.d("DEF.TRAVERSE_NOT_EXPOSED", format!("`{target}.{s}`는 `{target}`의 expose select에 없음"), *ssp);
                }
                ss.insert(s.clone());
            }
            trav.insert(rel.clone(), json!({ "target": target, "select": ss, "reapply": ["rowRead", "fieldRead"] }));
        }
        let mut many = Map::new();
        for m in &e.traverse_many {
            if self.field_tt(&r.name, &m.name).is_some() || e.select.iter().any(|(n, _)| n == &m.name) {
                self.d("DEF.DUPLICATE", format!("traverse `{}`는 `{}`의 필드·select 이름과 겹침", m.name, r.name), m.span);
                continue;
            }
            let Some(cres) = self.res.get(m.child.as_str()).copied() else {
                self.d("DEF.UNKNOWN_RESOURCE", format!("traverse `{}`: resource `{}` 없음", m.name, m.child), m.span);
                continue;
            };
            match self.field_tt(&m.child, &m.via) {
                None => {
                    self.d("DEF.UNKNOWN_FIELD", format!("traverse `{}`: `{}.{}` 필드 없음", m.name, m.child, m.via), m.span);
                    continue;
                }
                Some(TT { ty: Ty::Ref(t), .. }) if t == r.name => {}
                Some(_) => {
                    self.d("DEF.TRAVERSE_VIA_NOT_REF", format!("`{}.{}`는 `{}`를 가리키는 참조 필드가 아님", m.child, m.via, r.name), m.span);
                    continue;
                }
            }
            // 자식 목록에 들어갔다는 사실 자체가 via 값(어느 부모에 속하는지)을 드러낸다.
            if cres.field_read.iter().any(|x| x.0 == m.via) {
                self.d(
                    "DEF.POLICY_FIELD_NOT_FILTERABLE",
                    format!("`{}.{}`에는 field read 정책이 있어 1:N traverse 기준으로 쓸 수 없음", m.child, m.via),
                    m.span,
                );
                continue;
            }
            let Some(te) = &cres.expose_read else {
                self.d("DEF.TRAVERSE_NOT_EXPOSED", format!("`{}`에 expose read가 없어 traverse 불가", m.child), m.span);
                continue;
            };
            if m.select.is_empty() {
                self.d("DEF.MISSING_ITEM", format!("traverse `{}`에 select 필요", m.name), m.span);
            }
            let mut ss = BTreeSet::new();
            for (f, fsp) in &m.select {
                if !te.select.iter().any(|x| &x.0 == f) {
                    self.d("DEF.TRAVERSE_NOT_EXPOSED", format!("`{}.{f}`는 `{}`의 expose select에 없음", m.child, m.child), *fsp);
                } else if cres.aggregates.iter().any(|a| &a.name == f) {
                    // 자식 행마다 집계 하위조회가 붙으면 비용이 부모 수 x 상한 x 집계로 커진다. 보류.
                    self.d("DEF.TRAVERSE_MANY_AGGREGATE", format!("1:N traverse 자식 select에는 집계 `{f}`를 쓸 수 없음(보류)"), *fsp);
                }
                ss.insert(f.clone());
            }
            let sort = match &m.sort {
                None => json!({ "field": "id", "desc": false }),
                Some((f, desc, fsp)) => {
                    if cres.field_read.iter().any(|x| &x.0 == f) {
                        self.d("DEF.POLICY_FIELD_NOT_FILTERABLE", format!("`{f}`에는 field read 정책이 있어 정렬에 쓸 수 없음"), *fsp);
                    }
                    match self.field_tt(&m.child, f) {
                        Some(TT { ty: Ty::Ref(_) | Ty::Json, .. }) => self.d("DEF.OP_TYPE_MISMATCH", format!("`{f}`는 정렬 불가 타입"), *fsp),
                        Some(_) => {}
                        None => self.d("DEF.UNKNOWN_FIELD", format!("sort 대상 `{f}` 없음"), *fsp),
                    }
                    json!({ "field": f, "desc": desc })
                }
            };
            match m.limit {
                None => self.d("DEF.MISSING_ITEM", format!("traverse `{}`에는 자식 개수 상한 limit이 필요", m.name), m.span),
                Some(n) if n < 1 => self.d("DEF.BAD_LIMIT", "traverse limit는 1 이상", m.span),
                // 부모 행 수 × 자식 상한이 비용 추정에 곱해진다. 한 응답의 자식 목록으로 의미 있는 크기만 받는다.
                Some(n) if n > 1000 => self.d("DEF.BAD_LIMIT", "traverse limit는 1000 이하", m.span),
                _ => {}
            }
            many.insert(
                m.name.clone(),
                json!({ "target": m.child, "via": m.via, "select": ss, "sort": sort, "limit": m.limit, "reapply": ["rowRead", "fieldRead"] }),
            );
        }
        // budget이 없으면 무제한 기본값을 두지 않고, 다른 resource의 traverse 대상으로만 쓴다(루트 조회 불가).
        let budget = match &e.budget {
            None => Value::Null,
            Some(b) => {
                if b.rows.is_none() || b.depth.is_none() || b.deadline_ms.is_none() || b.cost.is_none() {
                    self.d("DEF.MISSING_ITEM", "budget에는 rows/depth/deadline/cost가 모두 필요", b.span);
                }
                for (k, v) in
                    [("rows", b.rows), ("depth", b.depth), ("cost", b.cost), ("deadline", b.deadline_ms.map(|x| x as i64)), ("offset", b.offset)]
                {
                    if v.is_some_and(|x| x < 1) {
                        self.d("DEF.BAD_BUDGET", format!("budget {k}는 1 이상"), b.span);
                    }
                }
                if b.nullable_cursor && !b.cursor {
                    self.d("DEF.BAD_BUDGET", "nullableCursor requires cursor", b.span);
                }
                if b.cursor {
                    // cursor 경계로 쓰는 값은 호출자가 이미 select로 볼 수 있어야 한다. 아니면 after 비교로 숨은 값을 추론할 수 있다.
                    let selected = |n: &str| e.select.iter().any(|(s, _)| s == n) && kinds.get(n).is_some_and(|k| k == "field");
                    for (s, sp) in &e.sort {
                        if !selected(s) {
                            self.d("DEF.CURSOR_SORT_NOT_SELECTED", format!("cursor를 켜면 sort `{s}`도 정책 없는 select 필드여야 함"), *sp);
                        }
                        // NULL은 비교가 unknown이라 keyset 경계가 행을 빠뜨린다.
                        if !b.nullable_cursor && self.field_tt(&r.name, s).is_some_and(|t| t.nullable) {
                            self.d("DEF.CURSOR_NULLABLE_SORT", format!("cursor를 켜면 nullable 필드 `{s}`는 sort에 쓸 수 없음"), *sp);
                        }
                    }
                    if !selected("id") {
                        self.d("DEF.CURSOR_ID_NOT_SELECTED", "cursor를 켜면 id가 select에 있어야 함(동률 경계)", b.span);
                    }
                }
                if (!e.traverse.is_empty() || !e.traverse_many.is_empty()) && b.depth.unwrap_or(0) < 2 {
                    self.d("DEF.BUDGET_DEPTH_TOO_SMALL", "traverse가 있으면 depth는 2 이상", b.span);
                }
                let mut bj = json!({ "rows": b.rows, "depth": b.depth, "deadlineMs": b.deadline_ms, "cost": b.cost });
                // offset은 opt-in이라 선언이 있을 때만 키를 넣는다(기존 facts 호환).
                if let Some(o) = b.offset {
                    bj["maxOffset"] = json!(o);
                }
                if b.cursor {
                    bj["cursor"] = json!(true);
                }
                if b.nullable_cursor {
                    bj["nullableCursor"] = json!(true);
                }
                if b.boolean_filter {
                    bj["booleanFilter"] = json!(true);
                }
                if let Some(n) = b.window_rows {
                    bj["windowRows"] = json!(n);
                }
                bj
            }
        };
        let root = !budget.is_null();
        let mut out = json!({ "select": kinds, "filter": filters, "sort": sorts, "traverse": trav, "budget": budget, "rootQueryable": root });
        if out["budget"]["booleanFilter"] == true {
            let mut tree = BTreeSet::new();
            for (field, op, _) in &e.filter {
                let supported = self.field_tt(&r.name, field).is_some_and(|t| {
                    matches!(t.ty, Ty::Int | Ty::Decimal(..) | Ty::Text | Ty::Email | Ty::Url | Ty::Bool | Ty::Date | Ty::Time | Ty::Enum(_))
                });
                if supported
                    && op != "fullText"
                    && out["select"][field] == "field"
                    && !r.fields.iter().any(|f| &f.name == field && f.ty.encrypted.is_some())
                {
                    tree.insert(format!("{field}.{op}"));
                }
            }
            if tree.is_empty() {
                self.d("DEF.BAD_BUDGET", "booleanFilter requires at least one exposed unguarded scalar filter", e.span);
            }
            out["treeFilter"] = json!(tree);
        }
        if !e.relation_filter.is_empty() || !e.relation_sort.is_empty() {
            if !root || out["budget"]["depth"].as_i64().unwrap_or(0) < 2 {
                self.d("DEF.BAD_BUDGET", "relation query requires a root budget with depth >= 2", e.span);
            }
            if out["budget"]["cursor"] == true && out["budget"]["nullableCursor"] != true && !e.relation_sort.is_empty() {
                self.d("DEF.CURSOR_NULLABLE_SORT", "relation sort requires nullableCursor", e.span);
            }
            let mut fields = Map::new();
            let mut filters = BTreeSet::new();
            let mut sorts = BTreeSet::new();
            for (entry, sp) in &e.relation_filter {
                let Some((path, op)) = entry.rsplit_once('.') else {
                    self.d("DEF.UNSUPPORTED", "relationFilter requires relation.field.op", *sp);
                    continue;
                };
                // A declared to-many equality is an existential predicate over visible child rows.
                let (rel, field) = path.split_once('.').unwrap_or(("", ""));
                let many_path = many.contains_key(rel);
                let ty = if many_path {
                    let tm = &many[rel];
                    let target = tm["target"].as_str().unwrap_or("");
                    let via = tm["via"].as_str().unwrap_or("");
                    self.res.get(target).and_then(|child| {
                        let exposed = child.expose_read.as_ref()?;
                        if field.contains('.')
                            || !tm["select"].as_array().is_some_and(|v| v.iter().any(|f| f == field))
                            || !exposed.select.iter().any(|(f, _)| f == field)
                            || child.field_read.iter().any(|x| x.0 == field || x.0 == via)
                            || child.fields.iter().any(|f| (f.name == field || f.name == via) && f.ty.encrypted.is_some())
                        {
                            return None;
                        }
                        self.field_tt(target, field)
                            .filter(|tt| matches!(tt.ty, Ty::Text | Ty::Bool | Ty::Int | Ty::Decimal(..) | Ty::Date | Ty::Time))
                    })
                } else {
                    self.relation_read_type(r, e, path)
                };
                let Some(tt) = ty else {
                    self.d("DEF.POLICY_FIELD_NOT_FILTERABLE", format!("relation path {path} must be an exposed unguarded scalar"), *sp);
                    continue;
                };
                let allowed = matches!(op, "eq" | "isNull")
                    || (matches!(op, "contains" | "prefix") && matches!(tt.ty, Ty::Text))
                    || (matches!(op, "gte" | "lte" | "gt" | "lt") && matches!(tt.ty, Ty::Int | Ty::Decimal(..) | Ty::Date | Ty::Time));
                if !allowed || (many_path && op != "eq") {
                    self.d("DEF.OP_TYPE_MISMATCH", format!("relation filter {entry} unsupported"), *sp);
                    continue;
                }
                fields.insert(path.to_string(), json!(tt.show()));
                if !filters.insert(entry.clone()) {
                    self.d("DEF.DUPLICATE", format!("relation filter {entry} duplicated"), *sp);
                }
            }
            for (path, sp) in &e.relation_sort {
                let Some(tt) = self.relation_read_type(r, e, path) else {
                    self.d("DEF.POLICY_FIELD_NOT_FILTERABLE", format!("relation path {path} must be an exposed unguarded scalar"), *sp);
                    continue;
                };
                fields.insert(path.clone(), json!(tt.show()));
                if !sorts.insert(path.clone()) {
                    self.d("DEF.DUPLICATE", format!("relation sort {path} duplicated"), *sp);
                }
            }
            out["relationFields"] = Value::Object(fields);
            out["relationFilter"] = json!(filters);
            out["relationSort"] = json!(sorts);
        }
        if !e.report.is_empty() || e.report_sum.is_some() || !e.report_filter.is_empty() {
            if !root || !(1..=3).contains(&e.report.len()) {
                self.d("DEF.BAD_BUDGET", "report requires a root read budget and one to three dimensions", e.span);
            }
            let mut dims = Vec::new();
            let mut seen = BTreeSet::new();
            for (entry, sp) in &e.report {
                let Some((field, bucket)) = entry.split_once('.') else {
                    self.d("DEF.UNSUPPORTED", "report dimension is field.value/day/week/month", *sp);
                    continue;
                };
                if !seen.insert(field) {
                    self.d("DEF.DUPLICATE", format!("report dimension {field} repeated"), *sp);
                }
                let ty = self.field_tt(&r.name, field);
                let valid = matches!(
                    (bucket, ty.as_ref().map(|t| &t.ty)),
                    ("value", Some(Ty::Int | Ty::Bool | Ty::Text | Ty::Date)) | ("day" | "week" | "month", Some(Ty::Date | Ty::Time))
                );
                let encrypted = r.fields.iter().any(|f| f.name == field && f.ty.encrypted.is_some());
                if !valid || out["select"][field] != "field" || encrypted {
                    self.d("DEF.UNSUPPORTED", format!("report dimension {entry} must be an exposed unguarded supported field"), *sp);
                }
                dims.push(json!({"field":field,"bucket":bucket}));
            }
            let sum = if let Some((field, sp)) = &e.report_sum {
                let ty = self.field_tt(&r.name, field);
                let encrypted = r.fields.iter().any(|f| &f.name == field && f.ty.encrypted.is_some());
                if !matches!(ty.map(|t| t.ty), Some(Ty::Int | Ty::Decimal(..))) || out["select"][field] != "field" || encrypted {
                    self.d("DEF.UNSUPPORTED", format!("reportSum {field} requires an exposed unguarded numeric field"), *sp);
                }
                json!({"field":field,"precision":38})
            } else {
                Value::Null
            };
            // Additive facts only for opt-in definitions; old execution digests stay unchanged.
            out["report"] = json!({"dimensions":dims,"sum":sum});
            if !e.report_filter.is_empty() {
                let mut allowed = BTreeSet::new();
                for (entry, sp) in &e.report_filter {
                    let Some((field, op)) = entry.split_once('.') else {
                        self.d("DEF.UNSUPPORTED", "reportFilter requires an existing direct field.operator", *sp);
                        continue;
                    };
                    let ty = self.field_tt(&r.name, field);
                    let scalar = matches!(
                        ty.as_ref().map(|tt| &tt.ty),
                        Some(Ty::Int | Ty::Decimal(..) | Ty::Bool | Ty::Text | Ty::Email | Ty::Url | Ty::Date | Ty::Time | Ty::Enum(_))
                    );
                    let ordinary = out["filter"].as_array().is_some_and(|keys| keys.iter().any(|key| key == entry));
                    let encrypted = r.fields.iter().any(|f| f.name == field && f.ty.encrypted.is_some());
                    if !scalar
                        || !ordinary
                        || !matches!(op, "eq" | "in" | "contains" | "prefix" | "gte" | "lte" | "gt" | "lt" | "isNull")
                        || out["select"][field] != "field"
                        || encrypted
                    {
                        self.d("DEF.UNSUPPORTED", format!("reportFilter {entry} requires an exposed unguarded direct scalar ordinary filter"), *sp);
                        continue;
                    }
                    if !allowed.insert(entry.clone()) {
                        self.d("DEF.DUPLICATE", format!("reportFilter {entry} repeated"), *sp);
                    }
                }
                out["report"]["filter"] = json!(allowed);
            }
        }
        if !e.windows.is_empty() || b_window_rows(&e.budget).is_some() {
            let windows = self.windows(r, e, &out);
            out["windows"] = windows;
        }
        // 1:N traverse는 opt-in이라 선언이 있을 때만 키를 넣는다(기존 facts 호환).
        if !many.is_empty() {
            out["traverseMany"] = Value::Object(many);
        }
        out
    }

    fn operation(&mut self, operation: &Extension) -> Option<Value> {
        self.operation_requires_supported(operation);
        if let Some(native) = &operation.native_keyed {
            return self.native_operation(operation, native);
        }
        let job = operation.kind == "job";
        let stream = operation.kind == "stream";
        let managed = (job || stream) && operation.effect == "managed";
        if (!job && !stream && operation.kind != "read") || (!managed && (operation.effect != "none" || !operation.access.is_empty())) {
            self.d("DEF.UNSUPPORTED", "operation은 read/none, job/none·managed 또는 stream/none·managed 계약이 필요", operation.span);
            return None;
        }
        if !stream && (!operation.chunk.is_empty() || operation.max_chunks.is_some() || operation.max_bytes.is_some()) {
            self.d("DEF.UNSUPPORTED", "chunk·maxChunks·maxBytes는 operation stream에서만 쓸 수 있음", operation.span);
            return None;
        }
        if stream {
            if operation.chunk.is_empty() {
                self.d("DEF.MISSING_ITEM", "operation stream에 chunk 블록 필요(스트림 한 프레임의 타입)", operation.span);
            }
            if operation.internal {
                self.d("DEF.UNSUPPORTED", "operation stream에는 internal을 쓸 수 없음", operation.span);
            }
            if operation.max_chunks.is_some_and(|n| n == 0 || n > STREAM_MAX_CHUNKS) {
                self.d("DEF.BAD_BUDGET", format!("maxChunks는 1~{STREAM_MAX_CHUNKS}이어야 함"), operation.span);
            }
            if operation.max_bytes.is_some_and(|n| n == 0 || n > STREAM_MAX_BYTES) {
                self.d("DEF.BAD_BUDGET", format!("maxBytes는 1~{STREAM_MAX_BYTES}이어야 함"), operation.span);
            }
            for (domain, name) in &operation.access {
                if domain != "http" && domain != "model" {
                    self.d(
                        "DEF.UNSUPPORTED",
                        format!("operation stream의 access는 http.<name> 또는 model.<name>만 허용함(받은 `{domain}.{name}`)"),
                        operation.span,
                    );
                }
            }
        }
        let workflow = operation.workflow.as_ref();
        if let Some((level, at)) = &operation.priority {
            if !job || workflow.is_some() {
                self.d("DEF.UNSUPPORTED", "priority는 worker가 실행하는 operation job에만 선언한다", *at);
            } else if !matches!(level.as_str(), "low" | "normal" | "high") {
                self.d("DEF.BAD_VALUE", format!("priority `{level}`는 low, normal, high 중 하나여야 함"), *at);
            }
        }
        if let Some((queue, at)) = &operation.queue {
            if !job || workflow.is_some() {
                self.d(
                    "DEF.UNSUPPORTED",
                    "queue는 worker가 실행하는 operation job에만 선언한다(workflow의 단계가 되는 job이 자기 queue를 갖는다)",
                    *at,
                );
            } else if queue == "default" {
                self.d("DEF.BAD_VALUE", "queue `default`는 queue를 선언하지 않은 job의 queue다. 선언하지 말 것", *at);
            } else if !valid_queue_name(queue) {
                self.d("DEF.BAD_VALUE", format!("queue `{queue}`는 소문자로 시작하는 소문자·숫자·밑줄 32자 이하여야 함"), *at);
            }
        }
        if let Some(w) = workflow {
            if !job || operation.effect != "none" || !operation.access.is_empty() || !operation.implementation.is_empty() || operation.internal {
                self.d(
                    "DEF.UNSUPPORTED",
                    "workflow operation은 `operation job`에 effect none으로만 선언하며 access·implementation·internal을 가질 수 없음(각 step이 독립 job)",
                    w.span,
                );
            }
            if operation.deadline_ms.is_some() {
                self.d("DEF.UNSUPPORTED", "workflow operation의 시간 한도는 `workflow { expire ... }`로 정한다(deadline 없음)", operation.span);
            }
        }
        let max_deadline = if job {
            3_600_000
        } else if stream {
            STREAM_MAX_DEADLINE_MS
        } else {
            30_000
        };
        if workflow.is_none() && !operation.deadline_ms.is_some_and(|deadline| deadline > 0 && deadline <= max_deadline) {
            self.d("DEF.BAD_BUDGET", "operation deadline은 read 30s, stream 10m, job 1h 이내의 양수여야 함", operation.span);
        }
        for (_, ty) in operation.input.iter().chain(&operation.output).chain(&operation.chunk) {
            if ty.range.is_some_and(|(lo, hi)| lo < -9_007_199_254_740_991 || hi > 9_007_199_254_740_991) {
                self.d("DEF.BAD_RANGE", "operation 범위 경계는 JavaScript 안전 정수로 표현 가능해야 함", ty.span);
            }
        }
        // Only a job may take a list. `allow` cannot read it (a list has no row-policy meaning), so it stays out of the scope.
        let (mut input, _) = self.params_with_lists(&operation.input, job);
        input.retain(|(_, tt)| !matches!(tt.ty, Ty::List(..) | Ty::Record(_)));
        let mut scope = self.base_scope();
        scope.input = input;
        let allow = match &operation.allow {
            Some(allow) => {
                let result = self.bool_of(allow, &scope);
                let allow = self.run(result);
                // operation에는 대상 행이 없지만 `actor`와 술어·exists 안의 가려진 필드는 있다. `input`과 견주면 allow의 거절 경계로 값이 샌다.
                if let Some(allow) = &allow {
                    self.reject_hidden_input_compare(allow, "", &format!("operation `{}`의 allow", operation.name), operation.span, false);
                }
                allow
            }
            None => {
                self.d("DEF.MISSING_ITEM", "operation에 allow 정책 필요", operation.span);
                None
            }
        };
        let mut base = operation.clone();
        base.kind = "read".into();
        base.effect = "none".into();
        base.access.clear();
        if let Some(w) = workflow {
            // The shared extension contract wants a deadline and an implementation; a workflow has neither of its own.
            base.deadline_ms = Some(w.expire_ms.unwrap_or(DEFAULT_WORKFLOW_EXPIRE_MS));
            base.implementation = "workflow".into();
        }
        let mut value = self.extension(&base)?;
        value["kind"] = json!(operation.kind);
        value["effect"] = json!(operation.effect);
        if stream {
            let (_, chunk) = self.params_with_lists(&operation.chunk, true);
            value["chunk"] = chunk;
            value["maxChunks"] = json!(operation.max_chunks.unwrap_or(STREAM_DEFAULT_MAX_CHUNKS));
            value["maxBytes"] = json!(operation.max_bytes.unwrap_or(STREAM_DEFAULT_MAX_BYTES));
        }
        if let Some((level, _)) = &operation.priority {
            value["priority"] = json!(level);
        }
        if let Some((queue, _)) = &operation.queue {
            value["queue"] = json!(queue);
        }
        if let Some(w) = workflow {
            value["implementation"] = json!("");
            value["workflow"] = self.workflow_facts(operation, w, allow.as_ref())?;
        }
        if managed {
            let mut capabilities = Map::new();
            let mut data_access = false;
            for (domain, name) in &operation.access {
                if domain == "create" {
                    // 공개된 create(expose create)로 새 행을 만든다. 호출은 job 주체의 create allow 규칙을 그대로 거친다.
                    if !self.res.get(name.as_str()).is_some_and(|resource| resource.expose_create.is_some()) {
                        self.d(
                            "DEF.UNKNOWN_SYMBOL",
                            format!("job 생성 access `create.{name}`는 공개된 create(expose create)여야 함"),
                            operation.span,
                        );
                        continue;
                    }
                    data_access = true;
                    if capabilities.insert(format!("create.{name}"), json!(true)).is_some() {
                        self.d("DEF.DUPLICATE", "managed capability 중복", operation.span);
                    }
                    continue;
                }
                if domain == "mongo" || domain == "redis" {
                    // 서버가 소유한 Mongo·Redis capability. 쓰기는 effect 장부에 key로 남고 서버 설정의 쓰기 허용 목록을 따로 거친다.
                    if self.res.contains_key(domain.as_str()) {
                        self.d("DEF.AMBIGUOUS", format!("resource 이름 `{domain}`이 managed capability 영역과 겹침"), operation.span);
                        continue;
                    }
                    if let Some(grant) = self.external_grant(domain, name, operation.span) {
                        if capabilities.insert(grant, json!(true)).is_some() {
                            self.d("DEF.DUPLICATE", "managed capability 중복", operation.span);
                        }
                    }
                    continue;
                }
                // 업무 데이터 접근은 job 주체의 기존 read/apply 정책을 그대로 거친다. 선언 없이 열리지 않는다.
                if domain == "read" || self.res.contains_key(domain.as_str()) {
                    if ["http", "files", "events", "jobs", "messages", "read"].contains(&domain.as_str()) && self.res.contains_key(domain.as_str()) {
                        self.d("DEF.AMBIGUOUS", format!("resource 이름 `{domain}`이 managed capability 영역과 겹침"), operation.span);
                        continue;
                    }
                    let key = if domain == "read" {
                        if !self.res.contains_key(name.as_str()) {
                            self.d("DEF.UNKNOWN_SYMBOL", format!("read 대상 resource `{name}`이 없음"), operation.span);
                            continue;
                        }
                        format!("read.{name}")
                    } else {
                        let exposed = self.res.get(domain.as_str()).is_some_and(|r| r.expose_apply.iter().any(|e| &e.transition == name));
                        if !exposed {
                            self.d(
                                "DEF.ACCESS_TARGET_NOT_EXPOSED",
                                format!("job 쓰기 access `{domain}.{name}`는 공개된 전이(expose apply)여야 함"),
                                operation.span,
                            );
                            continue;
                        }
                        format!("apply.{domain}.{name}")
                    };
                    data_access = true;
                    if capabilities.insert(key, json!(true)).is_some() {
                        self.d("DEF.DUPLICATE", "managed capability 중복", operation.span);
                    }
                    continue;
                }
                if !["http", "files", "events", "jobs", "messages"].contains(&domain.as_str()) && !(stream && domain == "model") {
                    self.d("DEF.UNKNOWN_SYMBOL", format!("알 수 없는 managed capability `{domain}.{name}`"), operation.span);
                }
                if domain == "messages" && !valid_message_queue(name) {
                    self.d("DEF.BAD_CAPABILITY", format!("메시지 queue 이름 `{name}`은 ASCII 식별자여야 함"), operation.span);
                }
                if domain == "jobs"
                    && !self
                        .spec
                        .operations
                        .iter()
                        .any(|target| target.name == *name && matches!(target.kind.as_str(), "read" | "job") && target.workflow.is_none())
                {
                    self.d(
                        "DEF.UNKNOWN_SYMBOL",
                        format!(
                            "managed jobs 대상 operation `{name}`이 없거나 read/job이 아니거나 workflow임(workflow는 ctx.jobs.run으로 부를 수 없음)"
                        ),
                        operation.span,
                    );
                }
                if capabilities.insert(format!("{domain}.{name}"), json!(true)).is_some() {
                    self.d("DEF.DUPLICATE", "managed capability 중복", operation.span);
                }
            }
            value["access"] = Value::Object(capabilities);
            if data_access {
                value["dependencies"] = json!({"worker":["database"],"authorization":["database","principal","deployment"]});
            }
        }
        let requires = self.requires_facts(&operation.requires, "", &scope, &format!("operation `{}`", operation.name));
        if !requires.is_empty() {
            value["requires"] = Value::Array(requires);
        }
        value["allow"] = allow?;
        if value["dependencies"].is_null() {
            value["dependencies"] = json!({"worker":[],"authorization":["database","principal","deployment"]});
        }
        Some(value)
    }

    /// Output fields of a job operation, typed as its own output contract declares them. The operation is analysed in its own
    /// pass; re-deriving the types here must not report its mistakes a second time.
    fn operation_types(&mut self, name: &str, output: bool) -> Option<Vec<(String, TT)>> {
        let target = self.spec.operations.iter().find(|candidate| candidate.name == name)?;
        let params = if output { &target.output } else { &target.input };
        let mark = self.diags.len();
        let (types, _) = self.params_with_lists(params, true);
        self.diags.truncate(mark);
        Some(types)
    }

    fn workflow_facts(&mut self, operation: &Extension, w: &Workflow, allow: Option<&Value>) -> Option<Value> {
        let before = self.diags.len();
        let mark = self.diags.len();
        let (input_types, input_json) = self.params_with_lists(&operation.input, true);
        let (output_types, _) = self.params_with_lists(&operation.output, true);
        self.diags.truncate(mark);
        let _ = allow;
        let expire_ms = w.expire_ms.unwrap_or(DEFAULT_WORKFLOW_EXPIRE_MS);
        if !(1000..=MAX_WORKFLOW_EXPIRE_MS).contains(&expire_ms) {
            self.d("DEF.BAD_BUDGET", "workflow expire는 1초 이상 7 days 이하여야 함", w.span);
        }
        let failure = match &w.failure {
            None => "failFast",
            Some((value, _)) if value == "failFast" || value == "collect" => value.as_str(),
            Some((value, at)) => {
                self.d("DEF.BAD_VALUE", format!("workflow failure `{value}`는 failFast 또는 collect여야 함"), *at);
                "failFast"
            }
        };
        if w.steps.is_empty() || w.steps.len() > MAX_WORKFLOW_STEPS {
            self.d("DEF.BAD_BUDGET", format!("workflow step은 1..={MAX_WORKFLOW_STEPS}개여야 함"), w.span);
        }
        let mut infos: BTreeMap<String, WorkflowStepTypes> = BTreeMap::new();
        let mut ancestors: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut steps_json = vec![];
        let mut instances = 0usize;
        let mut signals = BTreeSet::new();
        for step in &w.steps {
            let at = step.span;
            self.reserved_name(&step.name, at);
            if step.name == "input" || step.name.len() > 64 {
                self.d("DEF.RESERVED_NAME", format!("workflow step 이름 `{}`은 쓸 수 없음(`input` 예약, 64자 이하)", step.name), at);
            }
            // Ancestors: declared earlier only, so the graph is acyclic by construction.
            let mut visible = BTreeSet::new();
            let mut after = vec![];
            for (dependency, dep_span) in &step.after {
                match infos.get(dependency) {
                    Some(_) => {
                        visible.extend(ancestors.get(dependency).into_iter().flatten().cloned());
                        visible.insert(dependency.clone());
                        if after.contains(dependency) {
                            self.d("DEF.DUPLICATE", format!("step `{}`의 after `{dependency}` 중복", step.name), *dep_span);
                        }
                        after.push(dependency.clone());
                    }
                    None => {
                        self.d("DEF.UNKNOWN_SYMBOL", format!("step `{}`의 after `{dependency}`는 앞서 선언한 step이어야 함", step.name), *dep_span)
                    }
                }
            }
            let mut fan = None;
            let mut each_var: Option<(String, TT)> = None;
            let mut step_json = json!({"name": step.name, "after": after});
            if let Some(when) = self.step_when(step, &input_types, &visible, &infos) {
                step_json["when"] = when;
            }
            if let Some(each) = &step.each {
                if step.operation.is_none() {
                    self.d("DEF.UNSUPPORTED", "each는 operation step에만 쓸 수 있음", each.span);
                }
                if !(1..=MAX_WORKFLOW_PARALLEL).contains(&each.max) {
                    self.d("DEF.BAD_BUDGET", format!("each max(동시 실행 상한)는 1..={MAX_WORKFLOW_PARALLEL}"), each.span);
                }
                let over = self.workflow_binding(&each.over, &input_types, &visible, &infos, None, &step.name);
                match over {
                    Some((fact, TT { ty: Ty::List(element, max), nullable: false })) => {
                        fan = Some(max);
                        let element_ty = match element.as_str() {
                            "Int" => Ty::Int,
                            "Bool" => Ty::Bool,
                            _ => Ty::Text,
                        };
                        if each.var == "input" || infos.contains_key(&each.var) || w.steps.iter().any(|other| other.name == each.var) {
                            self.d("DEF.DUPLICATE", format!("each 변수 `{}`가 입력·step 이름과 겹침", each.var), each.span);
                        }
                        self.reserved_name(&each.var, each.span);
                        each_var = Some((each.var.clone(), TT::new(element_ty)));
                        step_json["each"] = json!({"over": fact, "as": each.var, "max": each.max});
                    }
                    Some(_) => self.d("DEF.TYPE_MISMATCH", "each 대상은 null이 아닌 List 값이어야 함", each.span),
                    None => {}
                }
            }
            let mut outputs: Vec<(String, TT)> = vec![];
            match (&step.operation, &step.wait) {
                (Some((target_name, target_span)), None) => {
                    if !step.payload.is_empty() || step.allow.is_some() {
                        self.d("DEF.UNSUPPORTED", "payload·allow는 wait step에만 쓸 수 있음", at);
                    }
                    let target = self.spec.operations.iter().find(|candidate| &candidate.name == target_name);
                    match target {
                        Some(target) if target.kind == "job" && target.workflow.is_none() && target.name != operation.name => {}
                        Some(_) => self.d(
                            "DEF.UNSUPPORTED",
                            format!("step `{}`의 operation `{target_name}`는 workflow가 아닌 다른 job이어야 함", step.name),
                            *target_span,
                        ),
                        None => self.d("DEF.UNKNOWN_SYMBOL", format!("step `{}`의 operation `{target_name}` 없음", step.name), *target_span),
                    }
                    let child_inputs = self.operation_types(target_name, false).unwrap_or_default();
                    outputs = self.operation_types(target_name, true).unwrap_or_default();
                    let mut bound = serde_json::Map::new();
                    for (field, binding) in &step.with {
                        let Some((_, want)) = child_inputs.iter().find(|(name, _)| name == field) else {
                            self.d(
                                "DEF.UNKNOWN_SYMBOL",
                                format!("step `{}`: operation `{target_name}`에 입력 `{field}`가 없음", step.name),
                                binding.span(),
                            );
                            continue;
                        };
                        let want = want.clone();
                        if let Some((fact, got)) = self.workflow_binding(binding, &input_types, &visible, &infos, each_var.as_ref(), &step.name) {
                            if !workflow_compatible(&got, &want) {
                                self.d(
                                    "DEF.TYPE_MISMATCH",
                                    format!("step `{}`의 `{field}`: {}를 {}에 넣을 수 없음", step.name, got.show(), want.show()),
                                    binding.span(),
                                );
                            }
                            bound.insert(field.clone(), fact);
                        }
                    }
                    for (field, _) in &child_inputs {
                        if !step.with.iter().any(|(name, _)| name == field) {
                            self.d(
                                "DEF.MISSING_ITEM",
                                format!("step `{}`: operation `{target_name}`의 입력 `{field}`를 with에서 채워야 함", step.name),
                                at,
                            );
                        }
                    }
                    step_json["operation"] = json!(target_name);
                    step_json["with"] = Value::Object(bound);
                }
                (None, Some(wait)) => {
                    if step.each.is_some() || !step.with.is_empty() {
                        self.d("DEF.UNSUPPORTED", "wait step은 each·with를 가질 수 없음(payload로 신호 내용을 선언)", wait.span);
                    }
                    if wait.timeout_ms < 1000 || wait.timeout_ms > expire_ms {
                        self.d("DEF.BAD_BUDGET", "wait timeout은 1초 이상 workflow expire 이하여야 함", wait.span);
                    }
                    if !signals.insert(wait.signal.clone()) {
                        self.d("DEF.DUPLICATE", format!("signal 이름 `{}` 중복", wait.signal), wait.span);
                    }
                    self.reserved_name(&wait.signal, wait.span);
                    let mark = self.diags.len();
                    let (payload_types, payload_json) = self.params(&step.payload);
                    // Payload and workflow input are one namespace for the signer policy.
                    let mut merged_types = input_types.clone();
                    let mut merged_json = input_json.as_array().cloned().unwrap_or_default();
                    for (name, ty) in &payload_types {
                        if input_types.iter().any(|(existing, _)| existing == name) {
                            self.d("DEF.DUPLICATE", format!("signal payload `{name}`가 workflow 입력과 이름이 겹침"), wait.span);
                        }
                        merged_types.push((name.clone(), ty.clone()));
                    }
                    merged_json.extend(payload_json.as_array().cloned().unwrap_or_default());
                    let _ = mark;
                    let signer_allow = match &step.allow {
                        Some(expression) => {
                            let mut scope = self.base_scope();
                            scope.input = merged_types.iter().filter(|(_, tt)| !matches!(tt.ty, Ty::List(..) | Ty::Record(_))).cloned().collect();
                            let result = self.bool_of(expression, &scope);
                            let compiled = self.run(result);
                            if let Some(compiled) = &compiled {
                                self.reject_hidden_input_compare(compiled, "", &format!("workflow step `{}`의 signer allow", step.name), at, false);
                            }
                            compiled
                        }
                        None => {
                            self.d(
                                "DEF.MISSING_ITEM",
                                format!("wait step `{}`에 signer allow 정책 필요(없으면 누구도 신호를 보낼 수 없음)", step.name),
                                at,
                            );
                            None
                        }
                    };
                    outputs = payload_types.clone();
                    step_json["wait"] = json!({"signal": wait.signal, "timeoutMs": wait.timeout_ms});
                    step_json["payload"] = payload_json;
                    if let Some(compiled) = signer_allow {
                        step_json["signal"] = json!({"input": merged_json, "allow": compiled});
                    }
                }
                (Some(_), Some(_)) => self.d("DEF.UNSUPPORTED", format!("step `{}`은 operation과 wait 중 하나만 가진다", step.name), at),
                (None, None) => self.d("DEF.MISSING_ITEM", format!("step `{}`에 operation 또는 wait 필요", step.name), at),
            }
            instances += fan.map_or(1, usize::from);
            if let Some(max) = fan {
                step_json["each"]["bound"] = json!(max);
            }
            ancestors.insert(step.name.clone(), visible);
            infos.insert(step.name.clone(), WorkflowStepTypes { outputs, fan, conditional: step.when.is_some() });
            steps_json.push(step_json);
        }
        if instances > MAX_WORKFLOW_INSTANCES {
            self.d("DEF.BAD_BUDGET", format!("workflow의 step 인스턴스 상한 {MAX_WORKFLOW_INSTANCES}개를 넘음"), w.span);
        }
        // The result maps exactly the declared output fields.
        let all_steps: BTreeSet<String> = infos.keys().cloned().collect();
        let mut result = serde_json::Map::new();
        for (field, binding) in &w.result {
            let Some((_, want)) = output_types.iter().find(|(name, _)| name == field) else {
                self.d("DEF.UNKNOWN_SYMBOL", format!("workflow result `{field}`는 operation output에 없음"), binding.span());
                continue;
            };
            let want = want.clone();
            if let Some((fact, got)) = self.workflow_binding(binding, &input_types, &all_steps, &infos, None, "result") {
                if !workflow_compatible(&got, &want) {
                    self.d(
                        "DEF.TYPE_MISMATCH",
                        format!("workflow result `{field}`: {}를 {}에 넣을 수 없음", got.show(), want.show()),
                        binding.span(),
                    );
                }
                result.insert(field.clone(), fact);
            }
        }
        for (field, _) in &output_types {
            if !w.result.iter().any(|(name, _)| name == field) {
                self.d("DEF.MISSING_ITEM", format!("workflow result에 output `{field}`가 없음"), w.span);
            }
        }
        if self.diags.len() > before {
            return None;
        }
        Some(json!({"expireMs": expire_ms, "failure": failure, "steps": steps_json, "result": result}))
    }

    /// Resolves one value source of a workflow to its fact form and its type. `visible` is the set of steps whose outputs may be read here.
    fn workflow_binding(
        &mut self,
        binding: &Binding,
        input: &[(String, TT)],
        visible: &BTreeSet<String>,
        steps: &BTreeMap<String, WorkflowStepTypes>,
        each_var: Option<&(String, TT)>,
        owner: &str,
    ) -> Option<(Value, TT)> {
        match binding {
            Binding::Text(value, _) => Some((json!({"literal": value}), TT::new(Ty::Text))),
            Binding::Int(value, at) => {
                if value.abs() > 9_007_199_254_740_991 {
                    self.d("DEF.BAD_RANGE", "workflow 리터럴은 JavaScript 안전 정수여야 함", *at);
                    return None;
                }
                Some((json!({"literal": value}), TT::new(Ty::Int)))
            }
            Binding::Bool(value, _) => Some((json!({"literal": value}), TT::new(Ty::Bool))),
            Binding::Path(path, at) => match path.as_slice() {
                [root, field] if root == "input" => match input.iter().find(|(name, _)| name == field) {
                    Some((_, tt)) => Some((json!({"path": ["input", field]}), tt.clone())),
                    None => {
                        self.d("DEF.UNKNOWN_SYMBOL", format!("`{owner}`: workflow 입력에 `{field}`가 없음"), *at);
                        None
                    }
                },
                [name] if each_var.is_some_and(|(var, _)| var == name) => Some((json!({"path": [name]}), each_var?.1.clone())),
                [step, field] => {
                    if !visible.contains(step) {
                        self.d("DEF.UNKNOWN_SYMBOL", format!("`{owner}`: step `{step}`의 출력은 after로 이어진 앞선 step만 읽을 수 있음"), *at);
                        return None;
                    }
                    let info = steps.get(step)?;
                    if info.conditional && self.refuse_bypassable_read(step, field, owner, *at) {
                        return None;
                    }
                    if let Some(max) = info.fan {
                        if field == "failed" || field == "succeeded" {
                            return Some((json!({"path": [step, field]}), TT::new(Ty::Int)));
                        }
                        let Some((_, tt)) = info.outputs.iter().find(|(name, _)| name == field) else {
                            self.d("DEF.UNKNOWN_SYMBOL", format!("`{owner}`: step `{step}`에 출력 `{field}`가 없음"), *at);
                            return None;
                        };
                        let element = match &tt.ty {
                            Ty::Text => "Text",
                            Ty::Int => "Int",
                            Ty::Bool => "Bool",
                            _ => {
                                self.d(
                                    "DEF.TYPE_MISMATCH",
                                    format!("`{owner}`: fan-out 결과 `{step}.{field}`는 Text·Int·Bool 필드만 목록으로 모을 수 있음"),
                                    *at,
                                );
                                return None;
                            }
                        };
                        if tt.nullable {
                            self.d("DEF.TYPE_MISMATCH", format!("`{owner}`: nullable 필드 `{step}.{field}`는 목록으로 모을 수 없음"), *at);
                            return None;
                        }
                        return Some((json!({"path": [step, field]}), TT::new(Ty::List(element.into(), max))));
                    }
                    match info.outputs.iter().find(|(name, _)| name == field) {
                        Some((_, tt)) => Some((json!({"path": [step, field]}), tt.clone())),
                        None => {
                            self.d("DEF.UNKNOWN_SYMBOL", format!("`{owner}`: step `{step}`에 출력 `{field}`가 없음"), *at);
                            None
                        }
                    }
                }
                _ => {
                    self.d(
                        "DEF.UNKNOWN_SYMBOL",
                        format!("`{owner}`: 값 출처 `{}`는 input.x, step.field, each 변수 또는 리터럴이어야 함", path.join(".")),
                        *at,
                    );
                    None
                }
            },
        }
    }

    fn native_operation(&mut self, operation: &Extension, native: &NativeKeyed) -> Option<Value> {
        if operation.kind != "read"
            || operation.effect != "none"
            || !operation.access.is_empty()
            || !operation.implementation.is_empty()
            || operation.internal
        {
            self.d("DEF.UNSUPPORTED", "native keyed는 read/none operation 전용이며 worker/access/mutation과 함께 쓸 수 없음", operation.span);
        }
        if !operation.deadline_ms.is_some_and(|deadline| deadline == 2000) {
            self.d("DEF.BAD_BUDGET", "native keyed deadline은 2s로 고정", operation.span);
        }
        let Some(_source) = self.res.get(native.resource.as_str()).copied() else {
            self.d("DEF.UNKNOWN_SYMBOL", format!("native keyed resource `{}` 없음", native.resource), native.span);
            return None;
        };
        let (input, ij) = self.params(&operation.input);
        let (_, oj) = self.params(&operation.output);
        let input_ty = input.iter().find(|(name, _)| name == &native.key_input).map(|(_, ty)| ty.clone());
        if input.len() != 1
            || !matches!(input_ty, Some(TT { ty: Ty::Id(ref resource), nullable: false }) if resource == &native.resource)
            || native.key_field != "id"
        {
            self.d("DEF.UNSUPPORTED", "native keyed는 source.id를 가리키는 단일 non-null typed Id 입력만 허용", native.span);
        }
        let mut scope = self.base_scope();
        scope.input = input;
        scope.this = Some(native.resource.clone());
        if operation.allow.as_ref().is_some_and(|allow| !native_guard(allow)) {
            self.d("DEF.UNSUPPORTED", "native keyed allow는 actor/source row를 받는 서버 predicate의 and 조합만 허용", operation.span);
        }
        let allow = match &operation.allow {
            Some(allow) => self.run(self.bool_of(allow, &scope)),
            None => {
                self.d("DEF.MISSING_ITEM", "native keyed에 서버 allow 정책 필요", operation.span);
                None
            }
        }?;
        let mut declared = BTreeMap::new();
        for (name, ty) in &operation.output {
            if let Some(ty) = self.type_of(None, ty) {
                declared.insert(name.clone(), ty);
            }
        }
        let mut projections = Map::new();
        let mut predicates = BTreeSet::new();
        for projection in &native.projections {
            match projection {
                NativeProjection::Path { output, path, when, span } => {
                    let mut parts = vec!["this".to_string()];
                    parts.extend(path.iter().cloned());
                    let expr = Expr::Path(parts, *span);
                    let (value, got) = match self.ex(&expr, &scope) {
                        Ok(v) => v,
                        Err(d) => {
                            self.diags.push(d);
                            continue;
                        }
                    };
                    let Some(want) = declared.get(output) else {
                        self.d("DEF.UNKNOWN_FIELD", format!("native output `{output}` 선언 없음"), *span);
                        continue;
                    };
                    let id_path = matches!(got.ty, Ty::Id(_) | Ty::Ref(_));
                    let id_output = matches!(want.ty, Ty::Id(_) | Ty::Ref(_));
                    if !id_path
                        || !id_output
                        || !same_target(&got.ty, &want.ty)
                        || (when.is_some() && !want.nullable)
                        || (when.is_none() && got.nullable != want.nullable)
                    {
                        self.d("DEF.TYPE_MISMATCH", format!("native path `{output}`은 같은 identity의 Id/Ref projection이어야 함"), *span);
                    }
                    if let Some(when) = when {
                        if !predicates.contains(when) {
                            self.d("DEF.UNSUPPORTED", "native path when은 앞서 선언한 Bool predicate output이어야 함", *span);
                        }
                    }
                    projections.insert(output.clone(), json!({"kind":"path","value":value,"ty":want.show(),"when":when}));
                }
                NativeProjection::Predicate { output, predicate, span } => {
                    let Some(want) = declared.get(output) else {
                        self.d("DEF.UNKNOWN_FIELD", format!("native output `{output}` 선언 없음"), *span);
                        continue;
                    };
                    let expr = Expr::Call(predicate.clone(), vec![Expr::Path(vec!["this".into()], *span)], *span);
                    match self.ex(&expr, &scope) {
                        Ok((value, got)) if got.ty == Ty::Bool && !got.nullable && want.ty == Ty::Bool && !want.nullable => {
                            predicates.insert(output.clone());
                            projections.insert(output.clone(), json!({"kind":"predicate","value":value,"ty":"Bool"}));
                        }
                        Ok(_) => self.d("DEF.TYPE_MISMATCH", "native predicate output은 non-null Bool 서버 predicate여야 함", *span),
                        Err(d) => self.diags.push(d),
                    }
                }
            }
        }
        if projections.len() != declared.len() || declared.keys().any(|name| !projections.contains_key(name)) {
            self.d("DEF.MISSING_ITEM", "native keyed projections와 output 선언은 정확히 일치해야 함", native.span);
        }
        if declared.values().any(|ty| !matches!(ty.ty, Ty::Id(_) | Ty::Ref(_) | Ty::Bool)) {
            self.d("DEF.UNSUPPORTED", "native keyed output은 typed Id/Ref 또는 Bool만 허용", native.span);
        }
        let native_plan =
            json!({"kind":"keyed","resource":native.resource,"key":{"input":native.key_input,"field":native.key_field},"projections":projections});
        Some(json!({
            "kind": operation.kind,
            "input": ij,
            "output": oj,
            "access": {},
            "effect": "none",
            "deadlineMs": 2000,
            "implementation": "",
            "allow": allow,
            "dependencies": {"worker":[],"authorization":["database","principal","deployment"],"nativePlan":native_plan.clone()},
            "nativePlan": native_plan
        }))
    }

    /// `mongo.<collection>` or `redis "<key or prefix*>"` as the grant string the runtime checks (`mongo.<c>`, `redis.<key>`).
    /// A Redis pattern is an exact key or a prefix with one trailing `*`; the key characters are the ones the original's keys use.
    fn external_grant(&mut self, kind: &str, name: &str, span: Span) -> Option<String> {
        if kind == "mongo" {
            return Some(format!("mongo.{name}"));
        }
        let body = name.strip_suffix('*').unwrap_or(name);
        let valid = !body.is_empty()
            && name.len() <= 128
            && !body.contains('*')
            && body.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-' | b'.'))
            && (name == body || body.ends_with(':'));
        if !valid {
            self.d(
                "DEF.BAD_CAPABILITY",
                format!("redis grant `{name}`은 영숫자·`:_-.`로 된 키이거나 `:`로 끝나는 접두어 뒤의 `*`여야 함(128자 이하)"),
                span,
            );
            return None;
        }
        Some(format!("redis.{name}"))
    }

    fn extension(&mut self, x: &Extension) -> Option<Value> {
        if x.internal && x.kind != "write" {
            self.d("DEF.UNSUPPORTED", "internal은 write extension에만 허용됨", x.span);
            return None;
        }
        if x.kind == "write" {
            // 쓰기 확장: 서버 트랜잭션 안에서 공개 전이만 부른다. 효과는 DB 쓰기(db)로 명시한다.
            if x.effect != "db" {
                self.d("DEF.EFFECT_MISMATCH", format!("write extension의 effect는 db여야 함, `{}`", x.effect), x.span);
            }
            if x.deadline_ms.is_none() || x.implementation.is_empty() {
                self.d("DEF.MISSING_ITEM", "extension에 deadline·implementation 필요", x.span);
            }
            let (_, ij) = self.params_with_lists(&x.input, true);
            let (_, oj) = self.params_with_lists(&x.output, true);
            let mut acc = Map::new();
            for (rn, tn) in &x.access {
                if rn == "mongo" || rn == "redis" {
                    // 서버가 소유한 Mongo/Redis capability. 쓰기 확장도 선언한 grant 안에서만 쓸 수 있다(전이 access와 구분하려 빈 객체).
                    if let Some(grant) = self.external_grant(rn, tn, x.span) {
                        if acc.insert(grant.clone(), json!({})).is_some() {
                            self.d("DEF.DUPLICATE", format!("capability `{grant}` 중복 선언"), x.span);
                        }
                    }
                    continue;
                }
                if rn == "create" || rn == "read" {
                    // 같은 트랜잭션 안에서 호출자 정책으로 공개 create 한 행을 만들거나 공개 read로 행을 읽는다(ctx.data.create·read).
                    if self.res.contains_key(rn.as_str()) {
                        self.d("DEF.AMBIGUOUS", format!("resource 이름 `{rn}`이 capability 영역과 겹침"), x.span);
                        continue;
                    }
                    let known = self.res.get(tn.as_str()).is_some_and(|r| rn == "read" || r.expose_create.is_some());
                    if !known {
                        let what = if rn == "read" { "resource" } else { "공개된 create(expose create)가 있는 resource" };
                        self.d("DEF.UNKNOWN_SYMBOL", format!("쓰기 access `{rn}.{tn}`의 대상은 {what}여야 함"), x.span);
                        continue;
                    }
                    if acc.insert(format!("{rn}.{tn}"), json!(rn)).is_some() {
                        self.d("DEF.DUPLICATE", format!("capability `{rn}.{tn}` 중복 선언"), x.span);
                    }
                    continue;
                }
                let exposed = self.res.get(rn.as_str()).is_some_and(|r| r.expose_apply.iter().any(|e| &e.transition == tn));
                if !exposed {
                    self.d("DEF.ACCESS_TARGET_NOT_EXPOSED", format!("쓰기 access `{rn}.{tn}`는 공개된 전이(expose apply)여야 함"), x.span);
                    continue;
                }
                if acc.insert(format!("{rn}.{tn}"), json!("transition")).is_some() {
                    self.d("DEF.DUPLICATE", format!("capability `{rn}.{tn}` 중복 선언"), x.span);
                }
            }
            let mut contract = json!({
                "kind": "write", "input": ij, "output": oj, "access": acc, "effect": x.effect,
                "deadlineMs": x.deadline_ms, "implementation": x.implementation,
            });
            if x.internal {
                contract["internal"] = json!(true);
            }
            return Some(contract);
        }
        if x.kind != "read" {
            self.d("DEF.UNSUPPORTED", format!("extension 종류 `{}`는 지원하지 않는 종류(허용: read, write)", x.kind), x.span);
            return None;
        }
        if x.effect != "none" {
            self.d("DEF.EFFECT_MISMATCH", format!("read extension의 effect는 none이어야 함, `{}`", x.effect), x.span);
        }
        if x.deadline_ms.is_none() {
            self.d("DEF.MISSING_ITEM", "extension에 deadline 필요", x.span);
        }
        if x.implementation.is_empty() {
            self.d("DEF.MISSING_ITEM", "extension에 implementation 필요", x.span);
        }
        let (input, ij) = self.params_with_lists(&x.input, true);
        let (_, oj) = self.params_with_lists(&x.output, true);
        let mut binding = Map::new();
        // Opt-in: `access read.<Resource>` lists the resources the extension reads with `ctx.data.read`. An extension that lists none keeps
        // reading any resource with `expose read` (the caller's policies apply either way); one that lists some reads only those.
        let mut reads = BTreeSet::new();
        for (rn, an) in &x.access {
            if rn == "read" {
                if self.res.contains_key(rn.as_str()) {
                    self.d("DEF.AMBIGUOUS", format!("resource 이름 `{rn}`가 capability 영역과 겹침"), x.span);
                } else if !self.res.contains_key(an.as_str()) {
                    self.d("DEF.UNKNOWN_SYMBOL", format!("읽기 access `{rn}.{an}`의 대상 resource 없음"), x.span);
                } else if !reads.insert(an.clone()) {
                    self.d("DEF.DUPLICATE", format!("capability `{rn}.{an}` 중복 선언"), x.span);
                }
                continue;
            }
            if rn == "mongo" || rn == "redis" {
                // 서버가 소유한 MongoDB·Redis 읽기 capability. 집계 입력 binding이 없어 빈 객체가 grant 표식이다.
                if self.res.contains_key(rn.as_str()) {
                    self.d("DEF.AMBIGUOUS", format!("resource 이름 `{rn}`가 capability 영역과 겹침"), x.span);
                    continue;
                }
                if let Some(grant) = self.external_grant(rn, an, x.span) {
                    if binding.insert(grant.clone(), json!({})).is_some() {
                        self.d("DEF.DUPLICATE", format!("capability `{grant}` 중복 선언"), x.span);
                    }
                }
                continue;
            }
            let Some(agg) = self.res.get(rn.as_str()).and_then(|r| r.aggregates.iter().find(|a| &a.name == an)) else {
                self.d("DEF.UNKNOWN_SYMBOL", format!("access 대상 `{rn}.{an}` 없음"), x.span);
                continue;
            };
            let mut b = Map::new();
            for (pn, pt) in &agg.input {
                let want = self.plain_type(pt);
                match input.iter().find(|(n, _)| n == pn) {
                    Some((_, t)) if Some(t) == want.as_ref() => {
                        b.insert(pn.clone(), json!(format!("input.{pn}")));
                    }
                    _ => self.d("DEF.EXT_INPUT_UNBOUND", format!("`{rn}.{an}`의 입력 `{pn}`을 extension 입력에서 같은 타입으로 받지 않음"), x.span),
                }
            }
            if binding.insert(format!("{rn}.{an}"), Value::Object(b)).is_some() {
                self.d("DEF.DUPLICATE", format!("capability `{rn}.{an}` 중복 선언"), x.span);
            }
        }
        let mut contract = json!({
            "kind": x.kind, "input": ij, "output": oj, "access": binding, "effect": x.effect,
            "deadlineMs": x.deadline_ms, "implementation": x.implementation,
        });
        if !reads.is_empty() {
            contract["reads"] = json!(reads);
        }
        Some(contract)
    }
}

/// What the workflow binding resolver needs to know about an earlier step.
struct WorkflowStepTypes {
    outputs: Vec<(String, TT)>,
    fan: Option<u8>,
    /// The step carries a `when`, so it may be bypassed and its outputs may not be read (BIZ-01).
    conditional: bool,
}

/// A value of type `got` may fill a slot of type `want`: same type, not null into a required slot, a shorter list into a longer bound.
fn workflow_compatible(got: &TT, want: &TT) -> bool {
    if got.nullable && !want.nullable {
        return false;
    }
    match (&got.ty, &want.ty) {
        (Ty::List(a, a_max), Ty::List(b, b_max)) => a == b && a_max <= b_max,
        (a, b) => a == b,
    }
}

/// Required create values, excluding only generated identities and declared database defaults.
/// A shared primary key is a non-null foreign key, not a generated identity.
fn required_fields(r: &Resource) -> Vec<String> {
    r.fields
        .iter()
        .filter(|f| {
            let generated_id = f.name == "id" && !f.ty.id_of && matches!(f.ty.name.as_str(), "Id" | "Uuid");
            !f.ty.nullable && !f.ty.database_default && f.ty.default.is_none() && !generated_id
        })
        .map(|f| f.name.clone())
        .collect()
}

/// `operation stream` ceilings. A declaration may lower them; none may exceed them.
const STREAM_MAX_CHUNKS: u64 = 100_000;
const STREAM_MAX_BYTES: u64 = 16 * 1024 * 1024;
const STREAM_DEFAULT_MAX_CHUNKS: u64 = 1024;
const STREAM_DEFAULT_MAX_BYTES: u64 = 1024 * 1024;
const STREAM_MAX_DEADLINE_MS: u64 = 600_000;

/// A job queue name: a lowercase letter, then lowercase letters, digits and underscores, at most 32 characters. The same bound is
/// enforced again by service configuration, so a name that reaches a metric label or a SQL parameter is always this shape.
pub fn valid_queue_name(value: &str) -> bool {
    value.len() <= 32
        && value.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn valid_message_queue(value: &str) -> bool {
    let mut bytes = value.bytes();
    let Some(first) = bytes.next() else { return false };
    value.len() <= 128 && (first.is_ascii_alphabetic() || first == b'_') && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// `condition`이 참이면 `policy`도 참임을 정규화된 식의 구조만으로 보인다(보수적이라 같은 뜻의 다른 식은 거부한다).
/// `condition`의 AND 항 중에 정책 전체가 있거나, 정책이 AND이면 모든 항이, OR이면 한 가지가 같은 방식으로 충족되어야 한다.
/// facts 안에 `input.*` 경로가 있는지.
/// `input.<name>` roots that a facts tree reads.
fn collect_input_roots(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(o) => {
            if let Some(root) = o.get("path").and_then(|p| p["root"].as_str()).filter(|r| r.starts_with("input.")) {
                out.insert(root.to_string());
            }
            o.values().for_each(|x| collect_input_roots(x, out));
        }
        Value::Array(a) => a.iter().for_each(|x| collect_input_roots(x, out)),
        _ => {}
    }
}

fn facts_mention_input(v: &Value) -> bool {
    match v {
        Value::Object(o) => {
            o.get("path").is_some_and(|p| p["root"].as_str().is_some_and(|r| r.starts_with("input."))) || o.values().any(facts_mention_input)
        }
        Value::Array(a) => a.iter().any(facts_mention_input),
        _ => false,
    }
}

fn native_guard_arg(expr: &Expr) -> bool {
    matches!(expr, Expr::Path(parts, _) if matches!(parts.first().map(String::as_str), Some("actor" | "this")))
}

fn native_guard(expr: &Expr) -> bool {
    match expr {
        Expr::And(parts) => !parts.is_empty() && parts.iter().all(native_guard),
        Expr::Call(_, args, _) => !args.is_empty() && args.iter().all(native_guard_arg),
        _ => false,
    }
}

fn implies_policy(condition: &Value, policy: &Value) -> bool {
    fn flatten<'a>(e: &'a Value, out: &mut Vec<&'a Value>) {
        match e.get("and").and_then(Value::as_array) {
            Some(items) => items.iter().for_each(|x| flatten(x, out)),
            None => out.push(e),
        }
    }
    fn covered(have: &[&Value], need: &Value) -> bool {
        if have.contains(&need) {
            return true;
        }
        if let Some(terms) = need.get("and").and_then(Value::as_array) {
            return terms.iter().all(|t| covered(have, t));
        }
        need.get("or").and_then(Value::as_array).is_some_and(|branches| branches.iter().any(|b| covered(have, b)))
    }
    let mut have = vec![];
    flatten(condition, &mut have);
    covered(&have, policy)
}

/// 부분 인덱스 조건으로 쓸 수 있는 식인지: 자기 행의 직접 열과 상수 비교만.
fn index_safe(e: &Value) -> bool {
    if let Some(v) = e.get("and").or_else(|| e.get("or")).and_then(Value::as_array) {
        return v.iter().all(index_safe);
    }
    if let Some(x) = e.get("not") {
        return index_safe(x);
    }
    let atom = |x: &Value| -> bool {
        if let Some(p) = x.get("path") {
            return p["root"] == "this" && p["segs"].as_array().is_some_and(|s| s.len() == 1);
        }
        x.get("enum").is_some() || x.get("lit").is_some()
    };
    if e.get("cmp").is_some() {
        return atom(&e["l"]) && atom(&e["r"]);
    }
    if let Some(l) = e.get("in") {
        return atom(l) && e["items"].as_array().is_some_and(|v| v.iter().all(atom));
    }
    false
}

#[derive(Clone, Copy)]
struct CallSite<'a> {
    name: &'a str,
    depth: usize,
    span: Span,
}

struct ExprMetrics<'a> {
    nodes: usize,
    depth: usize,
    max_path_segments: usize,
    calls: Vec<CallSite<'a>>,
}

fn expression_metrics(root: &Expr) -> ExprMetrics<'_> {
    let mut nodes = 0usize;
    let mut depth = 0usize;
    let mut max_path_segments = 0usize;
    let mut calls = vec![];
    let mut stack = vec![(root, 0usize)];
    while let Some((expr, parent_depth)) = stack.pop() {
        nodes = nodes.saturating_add(1);
        let nested = matches!(
            expr,
            Expr::Or(_) | Expr::And(_) | Expr::Not(_) | Expr::Cmp(_, _, _) | Expr::In(_, _) | Expr::Exists(_, _, _) | Expr::Latest { .. }
        );
        let this_depth = parent_depth + usize::from(nested);
        depth = depth.max(this_depth);
        match expr {
            Expr::Or(items) | Expr::And(items) => stack.extend(items.iter().map(|item| (item, this_depth))),
            Expr::Not(inner) => stack.push((inner, this_depth)),
            Expr::Cmp(_, left, right) => {
                stack.push((left, this_depth));
                stack.push((right, this_depth));
            }
            Expr::In(left, items) => {
                stack.push((left, this_depth));
                stack.extend(items.iter().map(|item| (item, this_depth)));
            }
            Expr::Call(name, args, span) => {
                calls.push(CallSite { name, depth: parent_depth, span: *span });
                stack.extend(args.iter().map(|arg| (arg, parent_depth)));
            }
            Expr::Exists(_, condition, _) => stack.push((condition, this_depth)),
            Expr::Latest { where_, order_by, select, otherwise, .. } => {
                stack.push((where_, this_depth));
                stack.push((order_by, this_depth));
                stack.push((select, this_depth));
                if let Some(otherwise) = otherwise {
                    stack.push((otherwise, this_depth));
                }
            }
            Expr::Path(parts, _) => {
                let segments = parts.len().saturating_sub(1);
                max_path_segments = max_path_segments.max(segments);
                nodes = nodes.saturating_add(segments);
            }
            _ => {}
        }
    }
    ExprMetrics { nodes, depth, max_path_segments, calls }
}

fn add_expr_root<'a>(roots: &mut Vec<(&'a Expr, Span)>, expr: Option<&'a Expr>, owner: Span) {
    if let Some(expr) = expr {
        roots.push((expr, owner));
    }
}

/// Predicate 인라인이 V2 lowering에서 감당할 수 있는 공통 깊이와 노드 예산을 넘지 않는지 검사한다.
/// 토폴로지 순회와 각 식의 계측은 명시적 스택을 사용하므로 정의 수에 대한 반복 reachability가 없다.
fn validate_policy_expansion(spec: &Spec) -> Vec<Diag> {
    let mut diags = vec![];
    let mut names = HashMap::<&str, usize>::with_capacity(spec.predicates.len());
    let mut predicates = vec![];
    for predicate in &spec.predicates {
        if names.contains_key(predicate.name.as_str()) {
            continue;
        }
        names.insert(predicate.name.as_str(), predicates.len());
        predicates.push(predicate);
    }

    let mut metrics = Vec::with_capacity(predicates.len());
    let mut edges = Vec::<Vec<(usize, usize, Span)>>::with_capacity(predicates.len());
    for predicate in &predicates {
        let metric = expression_metrics(&predicate.body);
        if metric.max_path_segments > MAX_POLICY_PATH_SEGMENTS {
            return vec![Diag::new(
                "DEF.POLICY_EXPANSION_LIMIT",
                format!("predicate `{}`의 경로가 필드 단계 {MAX_POLICY_PATH_SEGMENTS}개 예산을 넘음", predicate.name),
                predicate.span,
            )];
        }
        let mut outgoing = vec![];
        for call in &metric.calls {
            if let Some(&target) = names.get(call.name) {
                outgoing.push((target, call.depth, call.span));
            }
        }
        metrics.push(metric);
        edges.push(outgoing);
    }

    // Iterative three-color DFS emits callee-before-caller order and finds cycles in O(V + E).
    let mut color = vec![0u8; predicates.len()];
    let mut order = Vec::with_capacity(predicates.len());
    for start in 0..predicates.len() {
        if color[start] != 0 {
            continue;
        }
        color[start] = 1;
        let mut stack = vec![(start, 0usize)];
        while let Some((node, next_edge)) = stack.last_mut() {
            if *next_edge == edges[*node].len() {
                color[*node] = 2;
                order.push(*node);
                stack.pop();
                continue;
            }
            let (target, _, edge_span) = edges[*node][*next_edge];
            *next_edge += 1;
            match color[target] {
                0 => {
                    color[target] = 1;
                    stack.push((target, 0));
                }
                1 => {
                    diags.push(Diag::new(
                        "DEF.POLICY_CYCLE",
                        format!("predicate `{}`가 호출 경로를 따라 자기 자신을 다시 부름", predicates[target].name),
                        edge_span,
                    ));
                    return diags;
                }
                _ => {}
            }
        }
    }

    let node_ceiling = MAX_POLICY_EXPANDED_NODES + 1;
    let mut expanded_nodes = vec![0usize; predicates.len()];
    let mut expanded_depth = vec![0usize; predicates.len()];
    let mut total_nodes = 0usize;
    for index in order {
        let metric = &metrics[index];
        let mut node_count = metric.nodes.min(node_ceiling);
        let mut expression_depth = metric.depth;
        for &(target, call_depth, _) in &edges[index] {
            node_count = node_count.saturating_add(expanded_nodes[target]).min(node_ceiling);
            expression_depth = expression_depth.max(call_depth.saturating_add(expanded_depth[target]));
        }
        if node_count > MAX_POLICY_EXPANDED_NODES || expression_depth > MAX_POLICY_EXPANDED_DEPTH {
            return vec![Diag::new(
                "DEF.POLICY_EXPANSION_LIMIT",
                format!("predicate `{}`의 인라인 확장이 깊이 {expression_depth}, 노드 {node_count}로 예산을 넘음", predicates[index].name),
                predicates[index].span,
            )];
        }
        expanded_nodes[index] = node_count;
        expanded_depth[index] = expression_depth;
        total_nodes = total_nodes.saturating_add(node_count).min(node_ceiling);
        if total_nodes > MAX_POLICY_EXPANDED_NODES {
            return vec![Diag::new(
                "DEF.POLICY_EXPANSION_LIMIT",
                format!("predicate 정의 전체의 인라인 노드 수가 {MAX_POLICY_EXPANDED_NODES} 예산을 넘음"),
                predicates[index].span,
            )];
        }
    }

    let mut roots = vec![];
    for access in &spec.accesses {
        if let AccessBody::Guard(expr) = &access.body {
            roots.push((expr, access.span));
        }
    }
    for limit in &spec.limits {
        roots.push((&limit.cond, limit.span));
    }
    for resource in &spec.resources {
        add_expr_root(&mut roots, resource.row_read.as_ref(), resource.span);
        for (_, expr, span) in &resource.field_read {
            roots.push((expr, *span));
        }
        for (_, expr, span) in &resource.checks {
            roots.push((expr, *span));
        }
        if let Some(create) = &resource.expose_create {
            add_expr_root(&mut roots, create.allow.as_ref(), create.span);
        }
        if let Some(compose) = &resource.expose_compose {
            add_expr_root(&mut roots, compose.same_scope.as_ref(), compose.span);
            for (_, values, span) in &compose.creates {
                roots.extend(values.iter().map(|expr| (expr, *span)));
            }
        }
        for apply in &resource.expose_apply {
            add_expr_root(&mut roots, apply.same_scope.as_ref(), apply.span);
        }
        for aggregate in &resource.aggregates {
            add_expr_root(&mut roots, aggregate.where_.as_ref(), aggregate.span);
            if let Some(AccessRef::Call(_, args)) = &aggregate.source_access {
                roots.extend(args.iter().map(|expr| (expr, aggregate.span)));
            }
        }
        for transition in &resource.transitions {
            roots.push((&transition.from, transition.span));
            roots.push((&transition.allow, transition.span));
            roots.extend(transition.to.iter().map(|(_, expr)| (expr, transition.span)));
            for effect in &transition.effects {
                match effect {
                    Effect::Create { values, span, .. } => roots.extend(values.iter().map(|(_, expr)| (expr, *span))),
                    Effect::Update { when, matches, values, span, .. } => {
                        if let Some(condition) = when {
                            roots.push((condition, *span));
                        }
                        roots.extend(matches.iter().chain(values).map(|(_, expr)| (expr, *span)));
                    }
                    Effect::Delete { matches, span, .. } => {
                        roots.extend(matches.iter().map(|(_, expr)| (expr, *span)));
                    }
                    Effect::Notify { to, span, .. } => roots.push((to, *span)),
                }
            }
        }
    }

    for operation in &spec.operations {
        add_expr_root(&mut roots, operation.allow.as_ref(), operation.span);
    }
    for (expr, owner_span) in roots {
        let metric = expression_metrics(expr);
        if metric.max_path_segments > MAX_POLICY_PATH_SEGMENTS {
            return vec![Diag::new(
                "DEF.POLICY_EXPANSION_LIMIT",
                format!("정책 경로가 필드 단계 {MAX_POLICY_PATH_SEGMENTS}개 예산을 넘음"),
                owner_span,
            )];
        }
        let mut node_count = metric.nodes.min(node_ceiling);
        let mut expression_depth = metric.depth;
        for call in metric.calls {
            if let Some(&target) = names.get(call.name) {
                node_count = node_count.saturating_add(expanded_nodes[target]).min(node_ceiling);
                expression_depth = expression_depth.max(call.depth.saturating_add(expanded_depth[target]));
            }
        }
        if node_count > MAX_POLICY_EXPANDED_NODES || expression_depth > MAX_POLICY_EXPANDED_DEPTH {
            return vec![Diag::new(
                "DEF.POLICY_EXPANSION_LIMIT",
                format!("정책 식의 인라인 확장이 깊이 {expression_depth}, 노드 {node_count}로 예산을 넘음"),
                owner_span,
            )];
        }
        total_nodes = total_nodes.saturating_add(node_count).min(node_ceiling);
        if total_nodes > MAX_POLICY_EXPANDED_NODES {
            return vec![Diag::new(
                "DEF.POLICY_EXPANSION_LIMIT",
                format!("정책 전체의 인라인 노드 수가 {MAX_POLICY_EXPANDED_NODES} 예산을 넘음"),
                owner_span,
            )];
        }
    }
    diags
}

fn span_of(e: &Expr) -> Span {
    match e {
        Expr::Path(_, s) | Expr::Call(_, _, s) | Expr::Exists(_, _, s) | Expr::Arith(_, _, _, s) => *s,
        Expr::Latest { span, .. } => *span,
        Expr::Or(v) | Expr::And(v) => v.first().map(span_of).unwrap_or_default(),
        Expr::Not(x) => span_of(x),
        Expr::Cmp(_, l, _) | Expr::In(l, _) => span_of(l),
        Expr::Null(s) | Expr::Now(s) | Expr::Int(_, s) | Expr::Bool(_, s) | Expr::Str(_, s) => *s,
    }
}

impl Ctx<'_> {
    /// Facts of `expose upsert`: `{key:[..], onConflict:"transition"}`; every refusal is a definition diagnostic.
    fn upsert_facts(&mut self, r: &Resource, u: &ExposeUpsert) -> Value {
        let mut ok = true;
        let mut refuse = |this: &mut Self, code: &'static str, msg: String, span: Span| {
            this.d(code, msg, span);
            ok = false;
        };
        let Some(create) = &r.expose_create else {
            refuse(self, "DEF.MISSING_ITEM", "expose upsert에는 같은 resource의 expose create가 필요함(삽입 경로의 allow)".into(), u.span);
            return Value::Null;
        };
        if u.key.is_empty() {
            refuse(self, "DEF.MISSING_ITEM", "expose upsert에 key 필요".into(), u.span);
        }
        let Some((transition, transition_span)) = &u.on_conflict else {
            refuse(self, "DEF.MISSING_ITEM", "expose upsert에 onConflict 전이 필요".into(), u.span);
            return Value::Null;
        };
        if !r.fields.iter().any(|f| f.name == "id") {
            refuse(self, "DEF.MISSING_ITEM", "expose upsert에는 `id` 필드가 필요함".into(), u.span);
        }
        if r.fields.iter().any(|f| f.ty.encrypted.is_some()) {
            refuse(self, "DEF.UNSUPPORTED", "암호화 필드가 있는 resource에는 expose upsert를 쓸 수 없음".into(), u.span);
        }
        let mut seen = BTreeSet::new();
        for (name, span) in &u.key {
            if !seen.insert(name.as_str()) {
                refuse(self, "DEF.DUPLICATE", format!("upsert key 필드 `{name}` 중복"), *span);
                continue;
            }
            let Some(field) = r.fields.iter().find(|f| &f.name == name) else {
                refuse(self, "DEF.UNKNOWN_FIELD", format!("upsert key 필드 `{name}` 없음"), *span);
                continue;
            };
            let tt = self.field_tt(&r.name, name);
            if field.ty.nullable || !matches!(tt.map(|t| t.ty), Some(Ty::Text | Ty::Int | Ty::Ref(_))) {
                refuse(self, "DEF.UNSUPPORTED", format!("upsert key `{name}`은 null이 아닌 Text, Int 또는 참조여야 함"), *span);
            }
            if field.ty.encrypted.is_some() || r.field_read.iter().any(|(f, _, _)| f == name) {
                refuse(self, "DEF.UNSUPPORTED", format!("upsert key `{name}`는 암호화하거나 field read 정책으로 가릴 수 없음"), *span);
            }
            if !create.fields.iter().any(|(f, _)| f == name) {
                refuse(self, "DEF.MISSING_ITEM", format!("upsert key `{name}`가 expose create fields에 없음"), *span);
            }
        }
        if r.field_read.iter().any(|(f, _, _)| f == "id") {
            refuse(self, "DEF.UNSUPPORTED", "expose upsert는 `id`를 field read 정책으로 가릴 수 없음".into(), u.span);
        }
        let ordered: Vec<&str> = u.key.iter().map(|(name, _)| name.as_str()).collect();
        if !u.key.is_empty() && !r.uniques.iter().any(|(cols, _)| cols.iter().map(|(name, _)| name.as_str()).eq(ordered.iter().copied())) {
            refuse(self, "DEF.UNSUPPORTED", "upsert key는 선언된 unique와 같은 필드를 같은 순서로 가져야 함".into(), u.span);
        }
        match r.transitions.iter().find(|t| &t.name == transition) {
            None => refuse(self, "DEF.UNKNOWN_SYMBOL", format!("onConflict 전이 `{transition}` 없음"), *transition_span),
            Some(t) => {
                match r.expose_apply.iter().find(|x| &x.transition == transition) {
                    Some(x) if !x.internal && x.targets.iter().any(|(target, _)| target == "id") => {}
                    _ => refuse(
                        self,
                        "DEF.MISSING_ITEM",
                        format!("onConflict 전이 `{transition}`는 `expose apply {transition} {{ target id }}`로 공개돼야 함(internal 불가)"),
                        *transition_span,
                    ),
                }
                if t.delete || !t.effects.is_empty() {
                    refuse(self, "DEF.UNSUPPORTED", format!("onConflict 전이 `{transition}`는 delete나 effect를 가질 수 없음"), *transition_span);
                }
                let writes_key =
                    u.key.iter().any(|(name, _)| t.to.iter().any(|(field, _)| field == name) || t.patch.iter().any(|(field, _)| field == name));
                if writes_key {
                    refuse(self, "DEF.UNSUPPORTED", format!("onConflict 전이 `{transition}`는 key 필드를 바꿀 수 없음"), *transition_span);
                }
            }
        }
        if !ok {
            return Value::Null;
        }
        json!({ "key": ordered, "onConflict": transition })
    }
}

#[cfg(test)]
mod shared_identity_kind_tests {
    use crate::{load_str, Form};

    #[test]
    fn shared_identity_kind_follows_the_root_independent_of_declaration_order() {
        let source = "actor principal\n\
            resource Leaf { fields { id: Middle } rows read when false }\n\
            resource Middle { fields { id: Root } rows read when false }\n\
            resource Root { fields { id: Uuid } rows read when false }\n\
            resource NumericLeaf { fields { id: NumericMiddle } rows read when false }\n\
            resource NumericMiddle { fields { id: NumericRoot } rows read when false }\n\
            resource NumericRoot { fields { id: Id } rows read when false }";
        let output = load_str(source, Form::A).expect("valid identity chains");
        let resources = &output.execution["resources"];
        for name in ["Leaf", "Middle", "Root"] {
            assert_eq!(resources[name]["idKind"], "uuid", "{name}");
        }
        for name in ["NumericLeaf", "NumericMiddle", "NumericRoot"] {
            assert!(resources[name].get("idKind").is_none(), "{name}");
        }
        assert_eq!(resources["Leaf"]["sharedPrimaryKey"], "Middle");
        assert_eq!(resources["Middle"]["sharedPrimaryKey"], "Root");
        assert_eq!(resources["NumericLeaf"]["sharedPrimaryKey"], "NumericMiddle");
    }
}

#[cfg(test)]
mod extension_access_duplicate_tests {
    use crate::{load_str, Form};

    // Ordinary neutral declarations retain one aggregate and one transition
    // access without depending on the historical compiler fixture.
    const SOURCE: &str = r#"actor principal
access visibleSeedlingCount = totalOfVisible(Greenhouse)
resource Greenhouse {
  fields { id: Id; name: Text(1..60) }
  rows read when true
  aggregate seedlingCount: Int {
    source Seedling
    sourceAccess visibleSeedlingCount
    groupKey greenhouse
    callerFilter none
    rowOutput none
    release count
  }
  expose read { select id, name, seedlingCount; sort id; budget { rows 12; depth 1; deadline 2s; cost 1000 } }
}
resource Seedling { fields { id: Id; greenhouse: Greenhouse } rows read when true }
resource GreenhouseLedger {
  fields { id: Id; complete: Bool }
  rows read when true
  transition confirm { from complete = false; allow actor != null; to complete = true }
  expose apply confirm { target id; bulk maxRows 1 }
  extension read seedlingSummary { input { greenhouseId: Greenhouse.Id } output { count: Int } access Greenhouse.seedlingCount effect none deadline 2s implementation "greenhouseLedger.seedlingSummary" }
  extension write confirmOnce { input { id: GreenhouseLedger.Id } output { count: Int } access GreenhouseLedger.confirm effect db deadline 2s implementation "greenhouseLedger.confirmOnce" }
}"#;

    #[test]
    fn repeated_aggregate_access_is_not_silently_normalized() {
        assert!(load_str(SOURCE, Form::A).is_ok());
        let duplicate = SOURCE.replace("access Greenhouse.seedlingCount", "access Greenhouse.seedlingCount, Greenhouse.seedlingCount");
        let errors = load_str(&duplicate, Form::A).err().expect("duplicate aggregate access");
        assert!(errors.iter().any(|error| error.code == "DEF.DUPLICATE" && error.msg.contains("Greenhouse.seedlingCount")));
    }

    #[test]
    fn repeated_transition_access_is_not_silently_normalized() {
        assert!(load_str(SOURCE, Form::A).is_ok(), "single transition access should remain valid");
        let duplicate = SOURCE.replace("access GreenhouseLedger.confirm effect", "access GreenhouseLedger.confirm, GreenhouseLedger.confirm effect");
        let errors = load_str(&duplicate, Form::A).err().expect("duplicate transition access");
        assert!(errors.iter().any(|error| error.code == "DEF.DUPLICATE" && error.msg.contains("GreenhouseLedger.confirm")));
    }
}

#[cfg(test)]
mod conditional_effect_input_diagnostic_tests {
    use crate::{load_str, Form};

    const SOURCE: &str = "
resource Reader { fields { id: Id } }
actor Reader
resource Batch {
 fields { id: Id; remaining: Int(0..20); ceiling: Int(1..5); flag: Bool }
 rows read when true
 transition issue {
  input { amount: Int(1..5) }
  from remaining >= input.amount
  allow ceiling >= input.amount
  to remaining = remaining - input.amount
  update Sample when this.flag = true where batch = this.id { score = score + input.amount }
 }
 expose apply issue { target id; bulk maxRows 1 }
}
resource Sample {
 fields { id: Id; batch: Batch; score: Int(0..20) }
 rows read when true
}
";

    #[test]
    fn declared_transition_input_remains_unavailable_in_conditional_effect_guard() {
        assert!(load_str(SOURCE, Form::A).is_ok());
        let cases = [("input.amount >= 2", 22), ("this.ceiling >= input.amount", 38), ("this.flag = true and input.amount >= 2", 43)];
        for (condition, column) in cases {
            let source = SOURCE.replace("when this.flag = true where", &format!("when {condition} where"));
            let errors = load_str(&source, Form::A).err().expect("same unsupported definition remains rejected");
            assert_eq!(errors.len(), 1);
            let error = &errors[0];
            assert_eq!(error.code, "DEF.UNKNOWN_FIELD");
            assert_eq!((error.span.line, error.span.col), (12, column));
            assert_eq!(error.scope_path(), ["resource Batch", "transition issue", "update Sample"]);
            assert!(error.msg.contains("input에 `amount` 없음"));
            let help = error.help().expect("diagnostic must explain the existing scope");
            assert!(help.contains("not available inside a conditional update effect's `when` guard"));
            assert!(help.contains("Declaring the input again does not make it available"));
        }
    }

    #[test]
    fn unrelated_missing_input_diagnostic_retains_its_existing_scope() {
        let source = SOURCE.replace("from remaining >= input.amount", "from remaining >= input.missing");
        let errors = load_str(&source, Form::A).err().expect("unknown input remains rejected");
        let error = errors.iter().find(|error| error.code == "DEF.UNKNOWN_FIELD" && error.msg.contains("missing")).unwrap();
        assert!(!error.help().unwrap_or_default().contains("conditional update effect"));
    }
}

#[cfg(test)]
mod compose_patch_definition_tests {
    use crate::{load_str, Form};

    const PATCH: &str = r#"resource ComposeClerk { fields { id: Id } }
actor ComposeClerk
resource Journal {
 fields { id: Id; title: Text(1..50); memo: Text?; closed: Bool }
 rows read when true
 transition amend { from closed = false; allow true; patch title,memo }
 transition close { from closed = false; allow true; to closed = true }
 expose apply amend { target id; bulk maxRows 4 }
 expose compose { transitions amend,close; bulk maxRows 4 }
}"#;

    #[test]
    fn explicitly_exposed_patch_steps_have_conditional_metadata() {
        let output = load_str(PATCH, Form::A).expect("ordinary explicit composition patch");
        assert_eq!(output.execution["resources"]["Journal"]["exposeCompose"]["patchTransitions"]["amend"], serde_json::json!(["memo", "title"]));
        let old = PATCH.replace("transitions amend,close", "transitions close");
        let output = load_str(&old, Form::A).expect("ordinary parameterless composition");
        assert!(output.execution["resources"]["Journal"]["exposeCompose"].get("patchTransitions").is_none());
    }

    #[test]
    fn new_patch_scope_rejects_other_transition_payloads_and_nonpublic_exposure() {
        for source in [
            PATCH.replace("expose apply amend { target id; bulk maxRows 4 }", ""),
            PATCH.replace("patch title,memo", "patch title,memo; expect closed"),
            PATCH.replace("patch title,memo", "patch title,memo; to closed = true"),
            PATCH.replace("title: Text(1..50)", "title: Json"),
            PATCH.replace("title: Text(1..50)", "title: Journal"),
            PATCH.replace("transition amend", "field title read when false\n transition amend"),
            PATCH.replace("target id; bulk maxRows 4", "target id; bulk maxRows 4; internal"),
        ] {
            let errors = load_str(&source, Form::A).err().expect("unsupported compose patch shape");
            assert!(errors.iter().any(|error| error.code == "DEF.UNSUPPORTED"));
        }
    }
}

#[cfg(test)]
mod filtered_report_definition_tests {
    use crate::{load_str, Form};
    const SOURCE: &str = r#"resource Reporter { fields { id: Id } }
actor Reporter
resource Metric {
 fields { id: Id; region: Text; happened: Time; status: Text; amount: Decimal(6,2)?; cleared: Bool }
 rows read when cleared = true
 expose read { select id,region,happened,status,amount,cleared; filter status.eq,happened.gte,happened.lt,amount.isNull,cleared.eq; report region.value,happened.month; reportSum amount; reportFilter status.eq,happened.gte,happened.lt,amount.isNull; budget { rows 12; depth 1; deadline 2s; cost 2000 } }
}"#;
    const HOST: &str = r#"{ "actor":"Reporter","resources":{"Reporter":{"fields":{"id":"Id"}},"Metric":{"fields":{"id":"Id","region":"Text","happened":"Time","status":"Text","amount":"Decimal(6,2)?","cleared":"Bool"},"rows":"cleared = true","read":{"select":["id","region","happened","status","amount","cleared"],"filter":["status.eq","happened.gte","happened.lt","amount.isNull","cleared.eq"],"report":["region.value","happened.month"],"reportSum":"amount","reportFilter":["status.eq","happened.gte","happened.lt","amount.isNull"],"budget":{"rows":12,"depth":1,"deadline":"2s","cost":2000}}}}}"#;
    #[test]
    fn report_filter_is_explicit_and_common_across_authoring_forms() {
        let normal = load_str(SOURCE, Form::A).unwrap().execution;
        for (form, source) in [
            (Form::ETs, format!("import {{ aip }} from \"@aip/define\";\nexport const app = aip`\n{SOURCE}`;")),
            (Form::EPy, format!("from aip.define import aip\ndefinition = aip(\"\"\"\n{SOURCE}\"\"\")")),
            (Form::HTs, format!("import {{ define }} from \"@aip/define\";\nexport const app = define({HOST});")),
            (Form::HPy, format!("from aip.define import define\ndefinition = define({HOST})")),
        ] {
            assert_eq!(load_str(&source, form).unwrap().execution, normal);
        }
        assert_eq!(
            normal["resources"]["Metric"]["exposeRead"]["report"]["filter"],
            serde_json::json!(["amount.isNull", "happened.gte", "happened.lt", "status.eq"])
        );
        let old = SOURCE.replace("reportFilter status.eq,happened.gte,happened.lt,amount.isNull;", "");
        let baseline = load_str(&old, Form::A).unwrap().execution;
        assert!(baseline["resources"]["Metric"]["exposeRead"]["report"].get("filter").is_none());
    }
    #[test]
    fn report_filter_requires_existing_direct_scalar_filter_and_report() {
        for source in [
            SOURCE.replace("reportFilter status.eq,happened.gte,happened.lt,amount.isNull", "reportFilter region.eq"),
            SOURCE.replace("reportFilter status.eq,happened.gte,happened.lt,amount.isNull", "reportFilter status.eq,status.eq"),
            SOURCE.replace("report region.value,happened.month; reportSum amount;", ""),
            SOURCE.replace("select id,region,happened,status,amount,cleared", "select id,region,happened,amount,cleared"),
        ] {
            assert!(load_str(&source, Form::A).is_err());
        }
    }
}
