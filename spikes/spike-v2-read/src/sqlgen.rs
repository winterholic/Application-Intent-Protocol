//! V1 typed facts의 정책 식을 PostgreSQL 조건으로 옮긴다. 요청 값은 바인딩하고 DDL 상수는 안전한 SQL literal로 쓴다.
use serde_json::Value;
use std::collections::HashMap;
use std::sync::OnceLock;

pub const MAX_POLICY_DEPTH: usize = 64;
pub const MAX_POLICY_WORK: usize = 65_536;
pub const MAX_POLICY_SQL_BYTES: usize = 1 << 20;
pub const MAX_POLICY_SQL_WORK_BYTES: usize = 8 << 20;
pub const MAX_POLICY_DATA_BYTES: usize = 8 << 20;

static SCHEMA: OnceLock<String> = OnceLock::new();

/// 실험별 schema를 분리한다(V2 aip_v2_spike, V3 aip_v3_spike). 처음 쓰기 전에 한 번만 정한다.
pub fn set_schema(name: &str) {
    try_set_schema(name).expect("schema는 프로세스에서 한 번만 정한다");
}

pub fn try_set_schema(name: &str) -> Result<(), &'static str> {
    if SCHEMA.set(name.to_string()).is_ok() || SCHEMA.get().is_some_and(|current| current == name) {
        Ok(())
    } else {
        Err("프로세스당 한 schema만 사용할 수 있음")
    }
}

pub fn schema() -> &'static str {
    SCHEMA.get_or_init(|| "aip_v2_spike".to_string())
}

pub fn snake(s: &str) -> String {
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                o.push('_');
            }
            o.push(c.to_ascii_lowercase());
        } else {
            o.push(c);
        }
    }
    o
}

pub fn table(res: &str) -> String {
    format!("{}.{}", schema(), snake(res))
}

/// facts 타입 문자열에서 참조 대상 resource를 꺼낸다. `Ref<Club>?` → Club
pub fn ref_target(ty: &str) -> Option<&str> {
    let t = ty.trim_end_matches('?');
    t.strip_prefix("Ref<").or_else(|| t.strip_prefix("Id<")).and_then(|x| x.strip_suffix('>'))
}

use crate::scalar::decimal_type;

fn ddl_string_literal(value: &str) -> R<String> {
    if value.contains('\0') {
        return Err("PostgreSQL text literal에 NUL은 허용되지 않음".into());
    }
    let escaped = value.replace('\\', "\\\\").replace('\'', "''");
    Ok(format!("E'{escaped}'"))
}

/// PostgreSQL JSON constructors otherwise encode numeric values as JSON numbers, which JavaScript
/// decodes through a binary float. Keep fixed-point values as decimal strings at every projection.
pub fn json_scalar(ty: &str, sql: &str) -> String {
    if decimal_type(ty.trim_end_matches('?')).is_some() {
        format!("({sql})::text")
    } else {
        sql.to_string()
    }
}

pub fn column(facts: &Value, res: &str, field: &str) -> Option<String> {
    if field.ends_with("__bidx") {
        let base = field.strip_suffix("__bidx")?;
        let _ = facts["resources"][res]["fields"][base].get("encrypted")?;
        return Some(field.to_string());
    }
    let ty = facts["resources"][res]["fields"][field]["ty"].as_str()?;
    Some(if field != "id" && ty.starts_with("Ref<") { format!("{}_id", snake(field)) } else { snake(field) })
}

/// Words PostgreSQL 17 rejects as a bare column name (`pg_get_keywords()` categories R and T), sorted for `binary_search`.
/// Other keywords (categories U and C) are valid column names and stay unquoted, so DDL for every name that never needed quoting is
/// byte-identical to earlier releases. That matters: a deployment stores the digest of the DDL it was created with and the server
/// compares it with the current generator at every start. `ddl_namespace.rs` checks this list against a live server.
#[rustfmt::skip]
const POSTGRES_QUOTED_WORDS: [&str; 101] = [
    "all", "analyse", "analyze", "and", "any", "array", "as", "asc", "asymmetric", "authorization", "binary", "both", "case", "cast",
    "check", "collate", "collation", "column", "concurrently", "constraint", "create", "cross", "current_catalog", "current_date",
    "current_role", "current_schema", "current_time", "current_timestamp", "current_user", "default", "deferrable", "desc", "distinct",
    "do", "else", "end", "except", "false", "fetch", "for", "foreign", "freeze", "from", "full", "grant", "group", "having", "ilike", "in",
    "initially", "inner", "intersect", "into", "is", "isnull", "join", "lateral", "leading", "left", "like", "limit", "localtime",
    "localtimestamp", "natural", "not", "notnull", "null", "offset", "on", "only", "or", "order", "outer", "overlaps", "placing", "primary",
    "references", "returning", "right", "select", "session_user", "similar", "some", "symmetric", "system_user", "table", "tablesample",
    "then", "to", "trailing", "true", "union", "unique", "user", "using", "variadic", "verbose", "when", "where", "window", "with",
];

/// SQL을 만드는 대상 엔진. PostgreSQL 키워드 식별자는 큰따옴표로, MySQL 식별자는 백틱으로 감싼다.
/// MariaDB는 LATERAL을 지원하지 않아 이 방언의 대상이 아니다(어댑터가 시작 때 거부한다).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dialect {
    #[default]
    Postgres,
    MySql,
}

impl Dialect {
    pub fn is_mysql(self) -> bool {
        self == Dialect::MySql
    }

    /// 식별자 인용. PostgreSQL은 서버가 열 이름으로 거부하는 키워드만 큰따옴표로 감싸고 나머지는 기존 소문자 snake 이름을 그대로 쓴다.
    /// 기존 배포가 저장한 DDL digest가 계약이라 인용이 필요 없던 이름의 출력은 바뀌면 안 된다. MySQL은 항상 백틱으로 감싼다.
    pub fn ident(self, name: &str) -> String {
        match self {
            Dialect::Postgres if POSTGRES_QUOTED_WORDS.binary_search(&name).is_ok() => {
                format!("\"{}\"", name.replace('"', "\"\""))
            }
            Dialect::Postgres => name.to_string(),
            Dialect::MySql => format!("`{}`", name.replace('`', "``")),
        }
    }

    pub fn table(self, res: &str) -> String {
        match self {
            Dialect::Postgres => table(res),
            Dialect::MySql => format!("{}.{}", self.ident(schema()), self.ident(&snake(res))),
        }
    }

    /// `alias.column`.
    pub fn qualified(self, alias: &str, column: &str) -> String {
        format!("{alias}.{}", self.ident(column))
    }
}

/// MySQL의 `?`는 위치 바인딩이라 같은 값을 여러 번 쓰거나 SQL 조립 순서가 바뀌면 어긋난다. 조립 중에는 번호가 든 표지를 두고
/// `Params::finish`가 최종 SQL을 왼쪽부터 읽으며 `?`로 바꾸고 그 순서대로 값을 늘어놓는다.
const MARK_OPEN: char = '\u{1}';
const MARK_CLOSE: char = '\u{2}';

#[derive(Default)]
pub struct Params {
    pub values: Vec<Option<String>>,
    dialect: Dialect,
    invalid_temporal: bool,
    invalid_decimal: bool,
}

impl Params {
    pub fn new(dialect: Dialect) -> Params {
        Params { values: Vec::new(), dialect, invalid_temporal: false, invalid_decimal: false }
    }

    pub fn bind(&mut self, v: Option<String>, cast: &str) -> String {
        match self.dialect {
            Dialect::Postgres => {
                self.values.push(v);
                format!("${}::text::{cast}", self.values.len())
            }
            Dialect::MySql => {
                let decimal_scale = if cast == "numeric" { mysql_decimal_bind_scale(v.as_deref()) } else { 30 };
                if let Some(value) = v.as_deref() {
                    if matches!(cast, "date" | "timestamptz") && !mysql_temporal_exact(value, cast) {
                        self.invalid_temporal = true;
                    }
                    if cast == "numeric" && !mysql_decimal_exact(value, decimal_scale) {
                        self.invalid_decimal = true;
                    }
                }
                self.values.push(v.map(|value| mysql_value(&value, cast)));
                let n = self.values.len();
                match cast {
                    "bigint" | "boolean" => format!("CAST({MARK_OPEN}{n}{MARK_CLOSE} AS SIGNED)"),
                    "timestamptz" => format!("CAST({MARK_OPEN}{n}{MARK_CLOSE} AS DATETIME(6))"),
                    "date" => format!("CAST({MARK_OPEN}{n}{MARK_CLOSE} AS DATE)"),
                    "numeric" => format!("CAST({MARK_OPEN}{n}{MARK_CLOSE} AS DECIMAL(65,{decimal_scale}))"),
                    // 문자열 리터럴과 같은 coercibility를 유지해 열의 collation을 따른다.
                    _ => format!("{MARK_OPEN}{n}{MARK_CLOSE}"),
                }
            }
        }
    }

    /// 정수 상수. MySQL의 `LIMIT`/`OFFSET`은 바인딩 정수만 받아 문자열로 보내면 거부되므로 검증이 끝난 값을 리터럴로 쓴다.
    pub fn bind_count(&mut self, n: i64, cast: &str) -> String {
        match self.dialect {
            Dialect::Postgres => self.bind(Some(n.to_string()), cast),
            Dialect::MySql => n.to_string(),
        }
    }

    /// 조립이 끝난 SQL과 바인딩 값을 돌려준다. PostgreSQL은 그대로, MySQL은 표지를 `?`로 바꿔 값을 SQL 순서로 정렬한다.
    pub fn finish_checked(self, sql: String) -> Result<(String, Vec<Option<String>>), crate::plan::Reject> {
        if self.invalid_temporal {
            return Err(crate::plan::Reject {
                code: "WIRE.BAD_VALUE",
                msg: "MySQL temporal parameter is outside the exact supported date/time domain".into(),
            });
        }
        if self.invalid_decimal {
            return Err(crate::plan::Reject {
                code: "WIRE.BAD_VALUE",
                msg: "MySQL decimal parameter is outside the exact supported numeric domain".into(),
            });
        }
        self.finish_markers(sql)
    }

    /// Low-level SQL assembly. Execution paths use finish_checked.
    pub fn finish(self, sql: String) -> (String, Vec<Option<String>>) {
        self.finish_markers(sql).expect("valid internal binding markers")
    }

    fn finish_markers(self, sql: String) -> Result<(String, Vec<Option<String>>), crate::plan::Reject> {
        if self.dialect == Dialect::Postgres {
            return Ok((sql, self.values));
        }
        let invalid = || crate::plan::Reject { code: "WIRE.INTERNAL", msg: "invalid SQL binding marker".into() };
        let mut out = String::with_capacity(sql.len());
        let mut ordered = Vec::new();
        let mut rest = sql.as_str();
        while let Some(open) = rest.find(MARK_OPEN) {
            if rest[..open].contains(MARK_CLOSE) {
                return Err(invalid());
            }
            out.push_str(&rest[..open]);
            let after = &rest[open + MARK_OPEN.len_utf8()..];
            let close = after.find(MARK_CLOSE).ok_or_else(invalid)?;
            let digits = &after[..close];
            if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(invalid());
            }
            let n = digits.parse::<usize>().map_err(|_| invalid())?;
            let value = self.values.get(n.checked_sub(1).ok_or_else(invalid)?).ok_or_else(invalid)?;
            ordered.push(value.clone());
            out.push('?');
            rest = &after[close + MARK_CLOSE.len_utf8()..];
        }
        if rest.contains(MARK_CLOSE) {
            return Err(invalid());
        }
        out.push_str(rest);
        Ok((out, ordered))
    }
}

// A DECIMAL(65,30) has only 35 whole digits. Valid AIP decimal
// literals can have up to 38. Keep the old scale for ordinary values,
// reducing it only as needed for a large whole part. For the supported
// AIP domain (precision <= 38, MySQL physical scale <= 30), the fractional
// part still fits exactly. The SQL scale is derived from a bounded count,
// never interpolated from literal text.
fn mysql_decimal_bind_scale(value: Option<&str>) -> usize {
    let Some(value) = value else { return 30 };
    let whole = value.trim_start_matches('-').split('.').next().unwrap_or("");
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return 30;
    }
    65_usize.saturating_sub(whole.trim_start_matches('0').len()).min(30)
}

// MySQL DECIMAL(65, scale) casts may round or clamp instead of rejecting.
// Check the actual selected cast capacity before any execution path uses it.
fn mysql_decimal_exact(value: &str, scale: usize) -> bool {
    let unsigned = value.strip_prefix('-').unwrap_or(value);
    let (whole, fraction) = unsigned.split_once('.').map_or((unsigned, None), |(whole, fraction)| (whole, Some(fraction)));
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) || whole.trim_start_matches('0').len() > 65 - scale {
        return false;
    }
    fraction.is_none_or(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) && digits.bytes().skip(scale).all(|b| b == b'0'))
}

/// MySQL 바인딩 값. PostgreSQL 캐스트가 받아주던 문자열을 MySQL이 받는 모양으로 바꾼다.
fn mysql_temporal_exact(value: &str, cast: &str) -> bool {
    let date_ok = |date: &str| {
        spike_v1_fixture::sema::valid_date(date) && date.get(..4).and_then(|year| year.parse::<u32>().ok()).is_some_and(|year| year >= 1000)
    };
    if cast == "date" {
        return date_ok(value);
    }
    let Some(text) = value.strip_suffix("+00:00").or_else(|| value.strip_suffix('Z')) else { return false };
    let Some(date) = text.get(..10) else { return false };
    let b = text.as_bytes();
    if !date_ok(date) || b.len() < 19 || !matches!(b[10], b'T' | b' ') || b[13] != b':' || b[16] != b':' {
        return false;
    }
    let part = |start: usize, end: usize, max: u32| {
        b[start..end].iter().all(u8::is_ascii_digit) && text.get(start..end).and_then(|s| s.parse::<u32>().ok()).is_some_and(|n| n <= max)
    };
    if !part(11, 13, 23) || !part(14, 16, 59) || !part(17, 19, 59) {
        return false;
    }
    b.len() == 19 || (b[19] == b'.' && b.len() > 20 && b[20..].iter().all(u8::is_ascii_digit) && b[20..].iter().skip(6).all(|byte| *byte == b'0'))
}

fn mysql_value(value: &str, cast: &str) -> String {
    match cast {
        "boolean" => match value {
            "true" => "1".into(),
            "false" => "0".into(),
            other => other.into(),
        },
        // 입력은 UTC로 정규화되어 `+00:00` 꼬리를 가진다. DATETIME(6)은 꼬리를 받지 않으므로 떼고 T를 공백으로 쓴다.
        // 서기 이전(BC) 값은 DATETIME 범위 밖이라 0000-00-00으로 보내 CAST가 NULL이 되게 한다(조건은 거짓이 된다).
        "timestamptz" => {
            if value.ends_with(" BC") {
                return "0000-00-00 00:00:00".into();
            }
            let trimmed = value.strip_suffix("+00:00").or_else(|| value.strip_suffix('Z')).unwrap_or(value);
            let trimmed = if trimmed.as_bytes().get(19) == Some(&b'.')
                && trimmed.len() > 26
                && trimmed.as_bytes()[26..].iter().all(|byte| *byte == b'0')
                && trimmed.is_char_boundary(26)
            {
                &trimmed[..26]
            } else {
                trimmed
            };
            trimmed.replacen('T', " ", 1)
        }
        _ => value.to_string(),
    }
}

/// 식 안의 값이 가리키는 것. 행 별칭, 어떤 resource의 id 식, 그냥 스칼라.
#[derive(Clone, Debug)]
pub enum Handle {
    Row { alias: String, res: String },
    Id { sql: String, res: String },
    Scalar(String),
}

impl Handle {
    fn sql(&self, dialect: Dialect) -> String {
        match self {
            Handle::Row { alias, .. } => dialect.qualified(alias, "id"),
            Handle::Id { sql, .. } | Handle::Scalar(sql) => sql.clone(),
        }
    }
}

pub struct Ctx<'a> {
    pub facts: &'a Value,
    pub dialect: Dialect,
    pub params: Params,
    actor_id: Option<i64>,
    actor: Option<Handle>,
    now_val: String,
    now: Option<String>,
    pub inline: bool,
    /// 쓰기 판정용. 정책이 읽는 다른 행을 FOR SHARE로 잠가 판정 근거가 커밋 전까지 바뀌지 않게 한다(R2B-06).
    pub lock_reads: bool,
    next_alias: usize,
    depth: usize,
    work: usize,
    sql_work_bytes: usize,
    data_bytes: usize,
    predicate_body_bytes: HashMap<String, usize>,
}

#[derive(Clone, Default)]
pub struct Env {
    pub this: Option<(String, String)>,
    pub vars: HashMap<String, Handle>,
    pub input: HashMap<String, Handle>,
}

pub type R<T> = Result<T, String>;

impl<'a> Ctx<'a> {
    pub fn new(facts: &'a Value, actor_id: Option<i64>, now: &str) -> Ctx<'a> {
        // actor·now는 실제로 쓰일 때만 바인딩한다. 안 쓰인 매개변수는 PG가 타입을 추론하지 못한다(42P18).
        Ctx {
            facts,
            dialect: Dialect::Postgres,
            params: Params::default(),
            actor_id,
            actor: None,
            now_val: now.to_string(),
            now: None,
            inline: false,
            lock_reads: false,
            next_alias: 0,
            depth: 0,
            work: 0,
            sql_work_bytes: 0,
            data_bytes: 0,
            predicate_body_bytes: HashMap::new(),
        }
    }

    /// DDL(부분 인덱스 조건)용. 매개변수를 쓸 수 없으므로 facts에서 온 enum 값만 리터럴로 넣는다.
    pub fn for_ddl(facts: &'a Value) -> Ctx<'a> {
        Ctx {
            facts,
            dialect: Dialect::Postgres,
            params: Params::default(),
            actor_id: None,
            actor: Some(Handle::Scalar("NULL".into())),
            now_val: String::new(),
            now: Some("now()".into()),
            inline: true,
            lock_reads: false,
            next_alias: 0,
            depth: 0,
            work: 0,
            sql_work_bytes: 0,
            data_bytes: 0,
            predicate_body_bytes: HashMap::new(),
        }
    }

    /// 같은 정책 식을 다른 엔진 SQL로 낸다. 바인딩이 시작되기 전에 불러야 한다.
    pub fn with_dialect(mut self, dialect: Dialect) -> Self {
        assert!(self.params.values.is_empty(), "방언은 바인딩 전에 정한다");
        self.dialect = dialect;
        self.params = Params::new(dialect);
        self
    }

    pub fn table(&self, res: &str) -> String {
        self.dialect.table(res)
    }

    pub fn qualified(&self, alias: &str, column: &str) -> String {
        self.dialect.qualified(alias, column)
    }

    /// JSON 투영에서 고정소수점은 문자열로 둔다. 방언별 캐스트만 다르다.
    pub fn json_scalar(&self, ty: &str, sql: &str) -> String {
        match self.dialect {
            Dialect::Postgres => json_scalar(ty, sql),
            Dialect::MySql if decimal_type(ty.trim_end_matches('?')).is_some() => format!("CAST({sql} AS CHAR)"),
            Dialect::MySql => sql.to_string(),
        }
    }

    pub fn alias(&mut self, p: &str) -> String {
        self.next_alias += 1;
        format!("{p}{}", self.next_alias)
    }

    fn field_ty(&self, res: &str, f: &str) -> R<String> {
        self.facts["resources"][res]["fields"][f]["ty"].as_str().map(str::to_string).ok_or_else(|| format!("facts에 {res}.{f} 없음"))
    }

    fn step(&self, h: Handle, seg: &str) -> R<Handle> {
        let (res, row_sql, id_sql) = match &h {
            Handle::Row { alias, res } => (res.clone(), Some(alias.clone()), self.qualified(alias, "id")),
            Handle::Id { sql, res } => (res.clone(), None, sql.clone()),
            Handle::Scalar(_) => return Err(format!("스칼라에서 `{seg}` 접근")),
        };
        let ty = self.field_ty(&res, seg)?;
        let col = column(self.facts, &res, seg).unwrap();
        let val = match (&row_sql, seg) {
            (_, "id") => id_sql,
            (Some(a), _) => self.qualified(a, &col),
            (None, _) => {
                let lock = if self.lock_reads { " FOR SHARE OF z" } else { "" };
                format!("(SELECT {} FROM {} z WHERE {} = {id_sql}{lock})", self.qualified("z", &col), self.table(&res), self.qualified("z", "id"))
            }
        };
        Ok(match ref_target(&ty) {
            Some(t) => Handle::Id { sql: val, res: t.to_string() },
            None => Handle::Scalar(val),
        })
    }

    fn actor(&mut self) -> Handle {
        if self.actor.is_none() {
            let res = self.facts["actor"].as_str().unwrap_or("Member").to_string();
            let sql = self.params.bind(self.actor_id.map(|x| x.to_string()), "bigint");
            let sql = if crate::id_wire::id_kind(self.facts, &res) == "uuid" {
                let (d, resource_table) = (self.dialect, self.table(&res));
                format!(
                    "(SELECT {resource} FROM {identities} i JOIN {resource_table} a ON {a_id}={resource} WHERE {i_id}={sql})",
                    resource = d.qualified("i", "resource_id"),
                    identities = format_args!("{}.{}", d.ident(schema()), d.ident("aip_actor_identities")),
                    a_id = d.qualified("a", "id"),
                    i_id = d.qualified("i", "id"),
                )
            } else {
                sql
            };
            self.actor = Some(Handle::Id { sql, res });
        }
        self.actor.clone().unwrap()
    }

    pub fn path(&mut self, p: &Value, env: &Env) -> R<Handle> {
        self.charge_work(1)?;
        let segments = p["path"]["segs"].as_array().ok_or("segs 없음")?;
        if segments.len() > MAX_POLICY_DEPTH {
            return Err("정책 경로 중첩 한도 초과".into());
        }
        let root = p["path"]["root"].as_str().ok_or("path root 없음")?;
        let mut h = match root {
            "this" => {
                let (alias, res) = env.this.clone().ok_or("this 없음")?;
                Handle::Row { alias, res }
            }
            "actor" => self.actor(),
            r if r.starts_with("input.") => env.input.get(&r[6..]).cloned().ok_or(format!("입력 {r} 없음"))?,
            r if r.starts_with("var.") => env.vars.get(&r[4..]).cloned().ok_or(format!("변수 {r} 없음"))?,
            r => return Err(format!("알 수 없는 root {r}")),
        };
        for s in segments {
            self.charge_work(1)?;
            h = self.step(h, s.as_str().ok_or("경로 segment 문자열 필요")?)?;
            let bytes = match &h {
                Handle::Row { alias, .. } => alias.len(),
                Handle::Id { sql, .. } | Handle::Scalar(sql) => sql.len(),
            };
            self.charge_sql_work(bytes)?;
        }
        Ok(h)
    }

    pub fn value(&mut self, e: &Value, env: &Env) -> R<String> {
        self.charge_work(1)?;
        if let Some(latest) = e.get("latest") {
            return self.latest_value(latest, env);
        }
        if e.get("path").is_some() {
            return Ok(self.path(e, env)?.sql(self.dialect));
        }
        if let Some(en) = e.get("enum").and_then(Value::as_str) {
            let v = en.split_once('.').ok_or("enum 형식")?.1;
            if self.inline {
                if !v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    return Err("enum 값 형식".into());
                }
                return Ok(format!("'{v}'"));
            }
            self.charge_data_bytes(v.len())?;
            return Ok(self.params.bind(Some(v.to_string()), "text"));
        }
        if e.get("now").is_some() {
            if self.now.is_none() {
                self.charge_data_bytes(self.now_val.len())?;
                self.now = Some(self.params.bind(Some(self.now_val.clone()), "timestamptz"));
            }
            return Ok(self.now.clone().unwrap());
        }
        if ["cmp", "and", "or", "not", "in", "call", "exists"].iter().any(|key| e.get(key).is_some()) {
            // 조건 평가와 같이 UNKNOWN을 false로 바꿔 필수 Bool 필드의 NULL 대입을 막는다.
            return Ok(format!("({} IS TRUE)", self.cond(e, env)?));
        }
        match e.get("lit") {
            Some(Value::Number(n)) => {
                let value = n.to_string();
                self.charge_data_bytes(value.len())?;
                if self.inline {
                    Ok(value)
                } else {
                    Ok(self.params.bind(Some(value), "bigint"))
                }
            }
            Some(Value::Null) => Ok("NULL".into()),
            Some(Value::Bool(b)) if self.inline => Ok(b.to_string()),
            Some(Value::Bool(b)) => {
                let value = b.to_string();
                self.charge_data_bytes(value.len())?;
                Ok(self.params.bind(Some(value), "boolean"))
            }
            Some(Value::String(s)) => {
                self.charge_data_bytes(s.len())?;
                let ty = e.get("ty").and_then(Value::as_str);
                let cast = match ty {
                    Some("Text" | "Url" | "Email") => "text",
                    Some("Date") => "date",
                    Some(ty) if decimal_type(ty).is_some() => {
                        crate::scalar::parse(self.facts, ty, &Value::String(s.clone())).map_err(|error| error.msg)?;
                        "numeric"
                    }
                    Some(other) => return Err(format!("문자열 리터럴 타입 `{other}` 미지원")),
                    None => "text",
                };
                if self.inline {
                    if let Some(ty) = ty {
                        if matches!(ty, "Email" | "Date") || decimal_type(ty).is_some() {
                            crate::scalar::parse(self.facts, ty, &Value::String(s.clone())).map_err(|error| error.msg)?;
                        }
                    }
                    let literal = ddl_string_literal(s)?;
                    let ddl_cast = match ty {
                        Some("Date") => "::date".to_string(),
                        Some(ty) if decimal_type(ty).is_some() => {
                            let (precision, scale) = decimal_type(ty).unwrap();
                            format!("::numeric({precision},{scale})")
                        }
                        Some("Email" | "Text" | "Url") | None => "::text".to_string(),
                        Some(other) => return Err(format!("DDL 문자열 리터럴 타입 `{other}` 미지원")),
                    };
                    Ok(format!("{literal}{ddl_cast}"))
                } else {
                    Ok(self.params.bind(Some(s.clone()), cast))
                }
            }
            _ => Err(format!("값으로 쓸 수 없는 식 {e}")),
        }
    }

    fn latest_value(&mut self, latest: &Value, env: &Env) -> R<String> {
        let resource = latest["resource"].as_str().ok_or("latest resource 누락")?;
        let source_alias = latest["alias"].as_str().ok_or("latest alias 누락")?;
        let table = self.table(resource);
        let alias = self.alias("latest");
        let mut inner = env.clone();
        inner.vars.insert(source_alias.to_string(), Handle::Row { alias: alias.clone(), res: resource.to_string() });
        // Numbered PostgreSQL parameters and MySQL markers permit the presence
        // branch below to reuse this condition without changing its bindings.
        let selected = self.value(&latest["select"], &inner)?;
        let condition = self.cond(&latest["where"], &inner)?;
        let order = self.value(&latest["orderBy"], &inner)?;
        let d = self.dialect;
        let id = d.qualified(&alias, "id");
        let selection =
            format!("(SELECT {selected} FROM {table} {alias} WHERE {condition} ORDER BY ({order} IS NULL) ASC, {order} DESC, {id} DESC LIMIT 1)");
        let sql = if latest.get("otherwise").is_some_and(|value| !value.is_null()) {
            let fallback = self.value(&latest["otherwise"], env)?;
            // The selected row may exist while its projected field is NULL.
            // Check row presence independently so all projections preserve that
            // row's values. Params::finish expands repeated MySQL markers.
            format!("(CASE WHEN EXISTS (SELECT 1 FROM {table} {alias} WHERE {condition}) THEN {selection} ELSE {fallback} END)")
        } else {
            selection
        };
        self.charge_sql_work(sql.len())?;
        Ok(sql)
    }

    fn charge_work(&mut self, amount: usize) -> R<()> {
        self.work = self.work.saturating_add(amount);
        if self.work > MAX_POLICY_WORK {
            return Err("정책 식 작업량 한도 초과".into());
        }
        Ok(())
    }

    fn charge_sql_work(&mut self, bytes: usize) -> R<()> {
        self.sql_work_bytes = self.sql_work_bytes.saturating_add(bytes);
        if bytes > MAX_POLICY_SQL_BYTES || self.sql_work_bytes > MAX_POLICY_SQL_WORK_BYTES {
            return Err("정책 SQL 크기·생성 작업량 한도 초과".into());
        }
        Ok(())
    }

    fn charge_data_bytes(&mut self, bytes: usize) -> R<()> {
        self.data_bytes = self.data_bytes.saturating_add(bytes);
        if self.data_bytes > MAX_POLICY_DATA_BYTES {
            return Err("정책 데이터 복사량 한도 초과".into());
        }
        Ok(())
    }

    pub fn cond(&mut self, e: &Value, env: &Env) -> R<String> {
        self.cond_with_negation(e, env, false)
    }

    fn cond_with_negation(&mut self, e: &Value, env: &Env, negated: bool) -> R<String> {
        self.charge_work(1)?;
        if self.depth >= MAX_POLICY_DEPTH {
            return Err("정책 식 중첩 한도 초과".into());
        }
        self.depth += 1;
        let result = if negated {
            if e.get("path").is_some() && e["ty"].as_str().is_some_and(|t| t.trim_end_matches('?') == "Bool") {
                self.value(e, env).map(|sql| format!("({sql} IS FALSE)"))
            } else if let Some(name) = e.get("call").and_then(Value::as_str) {
                self.predicate_call(e, env, name, true)
            } else {
                self.cond_inner(e, env).map(|sql| format!("(NOT {sql})"))
            }
        } else {
            self.cond_inner(e, env)
        };
        self.depth -= 1;
        let sql = result?;
        self.charge_sql_work(sql.len())?;
        Ok(sql)
    }

    fn cond_inner(&mut self, e: &Value, env: &Env) -> R<String> {
        if e.get("default").and_then(Value::as_str) == Some("denyAll") {
            return Ok("FALSE".into());
        }
        for op in ["and", "or"] {
            if let Some(v) = e.get(op).and_then(Value::as_array) {
                let mut parts = Vec::new();
                let mut bytes = 2usize;
                for expression in v {
                    let sql = self.cond(expression, env)?;
                    bytes = bytes.saturating_add(sql.len()).saturating_add(op.len() + 2);
                    if bytes > MAX_POLICY_SQL_BYTES {
                        return Err("정책 SQL 크기 한도 초과".into());
                    }
                    parts.push(sql);
                }
                return Ok(format!("({})", parts.join(&format!(" {} ", op.to_uppercase()))));
            }
        }
        if let Some(x) = e.get("not") {
            // `not <Bool 경로>`를 `NOT (경로 IS TRUE)`로 쓰면 NULL이 참이 된다. 익명 actor의 `actor.suspended`가 NULL이어도
            // `allow not actor.suspended`가 열리므로, 명백히 FALSE일 때만 참으로 본다(DDL 부분 인덱스 조건은 기존 의미를 유지한다).
            if !self.inline && x.get("path").is_some() && x["ty"].as_str().is_some_and(|t| t.trim_end_matches('?') == "Bool") {
                return Ok(format!("({} IS FALSE)", self.value(x, env)?));
            }
            // Named predicates that are aliases of Boolean paths preserve the
            // same runtime negation as the direct path, including absent rows.
            if !self.inline && x.get("call").and_then(Value::as_str).is_some() {
                return self.cond_with_negation(x, env, true);
            }
            return Ok(format!("(NOT {})", self.cond(x, env)?));
        }
        // 단독 Bool 리터럴·Bool 경로도 조건이다(R2B-02). NULL은 IS TRUE로 거짓이 된다.
        if let Some(Value::Bool(b)) = e.get("lit") {
            return Ok(if *b { "TRUE".into() } else { "FALSE".into() });
        }
        if e.get("path").is_some() && e["ty"].as_str().is_some_and(|t| t.trim_end_matches('?') == "Bool") {
            return Ok(format!("({} IS TRUE)", self.value(e, env)?));
        }
        if let Some(op) = e.get("cmp").and_then(Value::as_str) {
            if !matches!(op, "=" | "!=" | "<" | "<=" | ">" | ">=") {
                return Err("허용되지 않은 정책 비교 연산자".into());
            }
            let null_r = e["r"].get("lit") == Some(&Value::Null);
            let null_l = e["l"].get("lit") == Some(&Value::Null);
            if null_r || null_l {
                let other = if null_r { &e["l"] } else { &e["r"] };
                let v = self.value(other, env)?;
                return Ok(format!("({v} {})", if op == "=" { "IS NULL" } else { "IS NOT NULL" }));
            }
            let l = self.value(&e["l"], env)?;
            let r = self.value(&e["r"], env)?;
            let sop = if op == "!=" { "<>" } else { op };
            // 두 값 중 하나가 NULL이면 SQL 3치 논리로 거짓 취급된다. 익명 actor가 학교 행에 매칭되지 않는 근거다.
            return Ok(format!("({l} {sop} {r})"));
        }
        if let Some(l) = e.get("in") {
            let lv = self.value(l, env)?;
            let items = e["items"].as_array().ok_or("in items")?.iter().map(|x| self.value(x, env)).collect::<R<Vec<_>>>()?;
            return Ok(format!("({lv} IN ({}))", items.join(", ")));
        }
        if let Some(name) = e.get("call").and_then(Value::as_str) {
            return self.predicate_call(e, env, name, false);
        }
        if let Some(r) = e.get("exists").and_then(Value::as_str) {
            let a = self.alias("x");
            let mut inner = env.clone();
            inner.this = Some((a.clone(), r.to_string()));
            let c = self.cond(&e["where"], &inner)?;
            let lock = if self.lock_reads { format!(" FOR SHARE OF {a}") } else { String::new() };
            return Ok(format!("EXISTS (SELECT 1 FROM {} {a} WHERE {c}{lock})", self.table(r)));
        }
        Err(format!("조건으로 쓸 수 없는 식 {e}"))
    }

    fn predicate_call(&mut self, e: &Value, env: &Env, name: &str, negated: bool) -> R<String> {
        let pred = &self.facts["predicates"][name];
        let params = pred["params"].as_array().ok_or(format!("predicate {name} 없음"))?;
        let args = e["args"].as_array().ok_or("args")?;
        let mut inner = Env { this: None, vars: HashMap::new(), input: HashMap::new() };
        for (p, a) in params.iter().zip(args) {
            let h = self.handle(a, env)?;
            inner.vars.insert(p[0].as_str().unwrap().to_string(), h);
        }
        let body_ref = &pred["body"];
        let body_bytes = if let Some(&bytes) = self.predicate_body_bytes.get(name) {
            bytes
        } else {
            let bytes = payload_bytes(body_ref);
            self.charge_data_bytes(name.len())?;
            self.predicate_body_bytes.insert(name.to_string(), bytes);
            bytes
        };
        self.charge_data_bytes(body_bytes)?;
        let body = body_ref.clone();
        self.cond_with_negation(&body, &inner, negated)
    }

    pub fn handle(&mut self, e: &Value, env: &Env) -> R<Handle> {
        if e.get("path").is_some() {
            return self.path(e, env);
        }
        Ok(Handle::Scalar(self.value(e, env)?))
    }
}

/// Estimates owned JSON payload bytes iteratively; a predicate body is measured once and cached.
fn payload_bytes(value: &Value) -> usize {
    let mut bytes = 0usize;
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        match value {
            Value::String(text) => bytes = bytes.saturating_add(text.len()),
            Value::Number(number) => bytes = bytes.saturating_add(number.to_string().len()),
            Value::Array(items) => stack.extend(items),
            Value::Object(fields) => {
                for (key, value) in fields {
                    bytes = bytes.saturating_add(key.len());
                    stack.push(value);
                }
            }
            Value::Null | Value::Bool(_) => {}
        }
    }
    bytes
}

pub fn ddl(facts: &Value) -> R<Vec<String>> {
    let mut out = vec![format!("DROP SCHEMA IF EXISTS {} CASCADE", schema())];
    out.extend(create_ddl(facts)?);
    Ok(out)
}

/// Fresh-schema creation only; the caller owns the enclosing transaction.
pub fn create_ddl(facts: &Value) -> R<Vec<String>> {
    create_ddl_in(schema(), facts)
}

/// Generate deployment DDL without changing the request engine's namespace.
pub fn create_ddl_in(namespace: &str, facts: &Value) -> R<Vec<String>> {
    create_ddl_in_mode(namespace, facts, false)
}

/// Exact historical managed DDL, used only to recognize and explicitly migrate older deployments.
pub fn create_ddl_before_shared_primary_key(namespace: &str, facts: &Value) -> R<Vec<String>> {
    create_ddl_in_mode(namespace, facts, true)
}

fn create_ddl_in_mode(namespace: &str, facts: &Value, legacy_shared_id: bool) -> R<Vec<String>> {
    let mut bytes = namespace.bytes();
    if namespace.len() > 63
        || !bytes.next().is_some_and(|b| b.is_ascii_lowercase() || b == b'_')
        || !bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err("잘못된 schema 식별자".into());
    }
    let table = |resource: &str| format!("{namespace}.{}", snake(resource));
    let res = facts["resources"].as_object().ok_or("resources")?;
    // Explicit managed index names share the PostgreSQL schema relation namespace.
    // Refuse truncation/collision instead of silently choosing a new migration name.
    let mut names = std::collections::BTreeSet::from(["aip_outbox".to_string()]);
    for name in res.keys() {
        let name = snake(name);
        if name.len() > 63 || !names.insert(name.clone()) {
            return Err(format!("invalid or colliding relation name: {name}"));
        }
    }
    for (name, resource) in res {
        let prefix = snake(name);
        let mut indexes = Vec::new();
        for (i, _) in resource["unique"].as_array().into_iter().flatten().enumerate() {
            indexes.push(format!("{prefix}_unique_{i}"));
        }
        for (inv, declaration) in resource["invariants"].as_object().into_iter().flatten() {
            if declaration["enforcement"]["kind"] == "partialUniqueIndex" {
                indexes.push(format!("{prefix}_{}", snake(inv)));
            }
        }
        for index in indexes {
            if index.len() > 63 || !names.insert(index.clone()) {
                return Err(format!("invalid or colliding index name: {index}"));
            }
        }
    }
    // Column names share a table namespace, including physical reference and
    // encryption lookup columns. Reject ambiguous/truncated names before DDL.
    for (name, resource) in res {
        let mut columns = std::collections::BTreeSet::new();
        let fields = resource["fields"].as_object().ok_or("fields")?;
        for (field, definition) in fields {
            let physical = column(facts, name, field).ok_or("column type")?;
            let mut generated = vec![physical.clone()];
            if definition["encrypted"]["lookup"] == "eq" {
                generated.push(format!("{physical}__bidx"));
                generated.push(format!("{physical}__bidx_next"));
            }
            for col in generated {
                if col.len() > 63 || !columns.insert(col.clone()) {
                    return Err(format!("invalid or colliding column name: {name}.{col}"));
                }
            }
        }
    }
    let mut done: Vec<String> = vec![];
    let mut out = vec![format!("CREATE SCHEMA {namespace}")];
    let mut force_next: Option<String> = None;
    let mut deferred_refs: Vec<(String, String, String, &'static str)> = vec![];
    while done.len() < res.len() {
        let before = done.len();
        let forced = force_next.take();
        for (name, r) in res {
            if done.contains(name) {
                continue;
            }
            let fields = r["fields"].as_object().unwrap();
            let deps: Vec<&str> = fields
                .values()
                .filter_map(|f| f["ty"].as_str().unwrap().trim_end_matches('?').strip_prefix("Ref<").and_then(|ty| ty.strip_suffix('>')))
                .collect();
            if deps.iter().any(|d| !res.contains_key(*d)) {
                return Err(format!("{name}: Ref 대상 resource 없음"));
            }
            let forced_this = forced.as_deref() == Some(name.as_str());
            if !forced_this && deps.iter().any(|d| *d != name && !done.iter().any(|x| x == d)) {
                continue;
            }
            let mut cols = vec![];
            for (f, fd) in fields {
                let ty = fd["ty"].as_str().unwrap();
                let nullable = ty.ends_with('?');
                let base = ty.trim_end_matches('?');
                let raw_col = column(facts, name, f).unwrap();
                let col = Dialect::Postgres.ident(&raw_col);
                let sql_ty = if f == "id" && base.starts_with("Id<") {
                    // id는 서버가 만든다. seed처럼 명시 값도 받는다.
                    if crate::id_wire::id_kind(facts, name) == "uuid" {
                        "uuid DEFAULT gen_random_uuid() PRIMARY KEY".to_string()
                    } else {
                        "bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY".to_string()
                    }
                } else if let Some(t) = base.strip_prefix("Ref<").and_then(|x| x.strip_suffix('>')) {
                    let on_delete = match fd.get("onDelete").and_then(Value::as_str) {
                        None => "",
                        Some("CASCADE") => " ON DELETE CASCADE",
                        Some("RESTRICT") => " ON DELETE RESTRICT",
                        Some("SET NULL") => " ON DELETE SET NULL",
                        Some(other) => return Err(format!("지원하지 않는 {name}.{f} onDelete 정책: {other}")),
                    };
                    if forced_this && t != name && !done.iter().any(|x| x == t) {
                        deferred_refs.push((name.clone(), f.clone(), t.to_string(), on_delete));
                        crate::id_wire::id_kind(facts, t).to_string()
                    } else {
                        format!("{} REFERENCES {}(id){on_delete}", crate::id_wire::id_kind(facts, t), table(t))
                    }
                } else if base.strip_prefix("Id<").and_then(|x| x.strip_suffix('>')).is_some() {
                    crate::id_wire::id_cast(facts, base).to_string()
                } else if let Some(e) = base.strip_prefix("Enum<").and_then(|x| x.strip_suffix('>')) {
                    let vs: Vec<String> = facts["enums"][e].as_array().unwrap().iter().map(|v| format!("'{}'", v.as_str().unwrap())).collect();
                    format!("text CHECK ({col} IN ({}))", vs.join(", "))
                } else if let Some((precision, scale)) = decimal_type(base) {
                    format!("numeric({precision},{scale})")
                } else if fd.get("encrypted").is_some() {
                    "text".into()
                } else {
                    match base {
                        "Text" | "Email" | "Url" => match fd["range"].as_array() {
                            Some(r) => format!("text CHECK (char_length({col}) BETWEEN {} AND {})", r[0], r[1]),
                            None => "text".into(),
                        },
                        "Time" => "timestamptz".into(),
                        "Date" => "date".into(),
                        // 범위는 Text/Url과 같이 DDL CHECK로 집행한다. NULL은 CHECK가 통과시키므로 nullable도 그대로 둔다.
                        // Int 범위는 DDL CHECK로 만들지 않는다. 이미 배포된 schema의 구조 지문이 바뀌어 마이그레이션 없이 막히기 때문이다.
                        // 쓰기 경로(sema의 상수 대입 검사, v3 증감 뒤 검사)에서 집행한다.
                        "Int" => "bigint".into(),
                        "Bool" => "boolean".into(),
                        "Json" => "jsonb".into(),
                        b => return Err(format!("DDL 미지원 타입 {b}")),
                    }
                };
                // A shared identity is both a foreign key and the identity of this row.
                // External mappings retain their historical marker: their physical schema is not ours to alter.
                let sql_ty = if !legacy_shared_id && facts["externalStorage"].is_null() && f == "id" && base.starts_with("Ref<") {
                    format!("{sql_ty} PRIMARY KEY")
                } else {
                    sql_ty
                };
                let nn = if nullable || sql_ty.contains("PRIMARY KEY") { "" } else { " NOT NULL" };
                cols.push(format!("{col} {sql_ty}{nn}"));
                if let Some(enc) = fd.get("encrypted") {
                    if enc.get("lookup").and_then(Value::as_str) == Some("eq") {
                        let bidx_nn = if nullable { "" } else { " NOT NULL" };
                        let bidx = Dialect::Postgres.ident(&format!("{raw_col}__bidx"));
                        let bidx_next = Dialect::Postgres.ident(&format!("{raw_col}__bidx_next"));
                        cols.push(format!("{bidx} text{bidx_nn}"));
                        cols.push(format!("{bidx_next} text"));
                    }
                }
            }
            out.push(format!("CREATE TABLE {} ({})", table(name), cols.join(", ")));
            done.push(name.clone());
        }
        if done.len() == before {
            let mut next = res.keys().find(|name| !done.contains(*name)).cloned().ok_or("참조 순환 진단 실패")?;
            let mut seen = std::collections::HashSet::new();
            loop {
                if !seen.insert(next.clone()) {
                    force_next = Some(next);
                    break;
                }
                let fields = res.get(&next).ok_or("참조 순환 진단 실패")?["fields"].as_object().ok_or("참조 순환 진단 실패")?;
                next = fields
                    .values()
                    .filter_map(|f| f["ty"].as_str()?.trim_end_matches('?').strip_prefix("Ref<")?.strip_suffix('>'))
                    .find(|target| *target != next.as_str() && !done.iter().any(|x| x == *target))
                    .ok_or("참조 순환 진단 실패")?
                    .to_string();
            }
        }
    }
    // 전이 효과의 notify는 같은 트랜잭션에 outbox 행으로 남긴다. 실제 전달은 별도 작업이다.
    let outbox_id = if facts["resources"].as_object().unwrap().values().any(|r| r["idKind"] == "uuid") { "text" } else { "bigint" };
    out.push(format!(
        "CREATE TABLE {}.aip_outbox (id bigserial PRIMARY KEY, topic text NOT NULL, recipient_id {outbox_id}, source text NOT NULL, source_id {outbox_id}, created_at timestamptz NOT NULL DEFAULT now())",
        namespace
    ));
    for (resource, field, target, on_delete) in deferred_refs {
        let id = spike_v1_fixture::digest(&serde_json::json!([resource, field]));
        let constraint = format!("aip_fk_{}", &id[..32]);
        let col = Dialect::Postgres.ident(&column(facts, &resource, &field).unwrap());
        out.push(format!(
            "ALTER TABLE {} ADD CONSTRAINT {constraint} FOREIGN KEY ({col}) REFERENCES {}(id){on_delete}",
            table(&resource),
            table(&target)
        ));
    }
    for (name, r) in res {
        for (i, cols) in r["unique"].as_array().into_iter().flatten().enumerate() {
            let cs: Vec<String> = cols
                .as_array()
                .unwrap()
                .iter()
                .map(|c| {
                    let field = c.as_str().unwrap();
                    let raw_col = column(facts, name, field).unwrap();
                    let col = Dialect::Postgres.ident(&raw_col);
                    let fd = &r["fields"][field];
                    if fd.get("encrypted").and_then(|e| e.get("lookup")).and_then(Value::as_str) == Some("eq") {
                        Dialect::Postgres.ident(&format!("{raw_col}__bidx"))
                    } else {
                        col
                    }
                })
                .collect();
            out.push(format!("CREATE UNIQUE INDEX {}_unique_{i} ON {} ({})", snake(name), table(name), cs.join(", ")));
        }
        for (inv, d) in r["invariants"].as_object().unwrap() {
            let enf = &d["enforcement"];
            if enf["kind"] == "partialUniqueIndex" {
                let mut cx = Ctx::for_ddl(facts);
                let env = Env { this: Some((snake(name), name.clone())), ..Default::default() };
                let cond = cx.cond(&enf["where"], &env)?;
                let cols: Vec<String> = enf["columns"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| Dialect::Postgres.ident(&column(facts, name, c.as_str().unwrap()).unwrap()))
                    .collect();
                // 부분 인덱스 조건은 테이블 별칭을 쓸 수 없어 `recruitment.status` 꼴을 열 이름으로 바꾼다.
                let cond = cond.replace(&format!("{}.", snake(name)), "");
                if enf["deferred"] == true {
                    // 커밋 시점 검사. 교대(1명 → 잠시 2명 → 1명) 같은 중간 상태를 허용한다.
                    let ex: Vec<String> = cols.iter().map(|c| format!("{c} WITH =")).collect();
                    out.push(format!(
                        "ALTER TABLE {} ADD CONSTRAINT {}_{} EXCLUDE USING btree ({}) WHERE ({cond}) DEFERRABLE INITIALLY DEFERRED",
                        table(name),
                        snake(name),
                        snake(inv),
                        ex.join(", ")
                    ));
                } else {
                    out.push(format!("CREATE UNIQUE INDEX {}_{} ON {} ({}) WHERE {cond}", snake(name), snake(inv), table(name), cols.join(", ")));
                }
            } else if enf["kind"] == "lockedCountCheck" {
                // N>1 집행은 AIP 쓰기 경로가 advisory lock 뒤에서 검사한다. DDL은 기존 facts처럼 유지한다.
            } else {
                return Err(format!("{inv}: {} 집행은 V3 범위", enf["kind"]));
            }
        }
    }
    if facts["operations"].as_object().is_some_and(|ops| ops.values().any(|op| op["kind"] == "job")) {
        let jobs = aip_execution::ddl(namespace).map_err(|_| "execution schema")?;
        let files = aip_execution::files::Store::new(namespace).map_err(|_| "file schema")?.ddl();
        let events = aip_execution::events::Store::new(namespace).map_err(|_| "event schema")?.ddl();
        for sql in [jobs, files, events] {
            out.extend(sql.split(';').map(str::trim).filter(|s| !s.is_empty()).map(|s| s.replace("CREATE TABLE IF NOT EXISTS ", "CREATE TABLE ")));
        }
        let has_messages = facts["operations"].as_object().is_some_and(|operations| {
            operations
                .values()
                .any(|operation| operation["access"].as_object().is_some_and(|access| access.keys().any(|name| name.starts_with("messages."))))
        });
        if has_messages {
            let messages = aip_execution::messages::ddl(namespace).map_err(|_| "message schema")?;
            out.extend(messages.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned));
        }
        let has_workflows = facts["operations"]
            .as_object()
            .is_some_and(|operations| operations.values().any(|operation| operation.get("workflow").is_some_and(|w| !w.is_null())));
        if has_workflows {
            let workflows = aip_execution::workflow::ddl(namespace).map_err(|_| "workflow schema")?;
            out.extend(workflows.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned));
        }
        out.push(format!("CREATE TABLE {namespace}.aip_effects (run_id uuid NOT NULL REFERENCES {namespace}.aip_jobs(id), effect_key text NOT NULL, request_digest text NOT NULL, state text NOT NULL CHECK(state IN ('PENDING','SUCCEEDED','UNKNOWN','FAILED')), result jsonb, PRIMARY KEY(run_id,effect_key))"));
    }
    Ok(out)
}

#[cfg(test)]
mod managed_index_name_tests {
    use super::create_ddl_in;
    use serde_json::json;

    #[test]
    fn reserved_outbox_and_generated_column_collisions_fail_before_ddl() {
        let reserved = json!({"resources":{"AipOutbox":{}}});
        assert!(create_ddl_in("aip_check", &reserved).unwrap_err().contains("colliding relation name"));
        let duplicate = json!({"resources":{"Item":{"fields":{
            "owner":{"ty":"Ref<Member>"},"ownerId":{"ty":"Int"}
        }}}});
        assert!(create_ddl_in("aip_check", &duplicate).unwrap_err().contains("colliding column name"));
        let long = "a".repeat(64);
        let mut facts = json!({"resources":{"Item":{"fields":{}}}});
        facts["resources"]["Item"]["fields"][&long] = json!({"ty":"Text"});
        assert!(create_ddl_in("aip_check", &facts).unwrap_err().contains("colliding column name"));
        let mut encrypted = json!({"resources":{"Item":{"fields":{}}}});
        encrypted["resources"]["Item"]["fields"][&"a".repeat(59)] = json!({"ty":"Text","encrypted":{"lookup":"eq"}});
        assert!(create_ddl_in("aip_check", &encrypted).unwrap_err().contains("colliding column name"));
    }

    #[test]
    fn explicit_index_names_fail_before_sql_generation_on_collision_or_truncation() {
        let collision = json!({"resources":{"Item":{"unique":[["sku"]]},"ItemUnique_0":{}}});
        assert!(create_ddl_in("aip_check", &collision).unwrap_err().contains("colliding index name"));
        let resource = "A".to_string() + &"b".repeat(54);
        let mut long = json!({"resources":{}});
        long["resources"][&resource] = json!({"unique":[["sku"]]});
        assert!(create_ddl_in("aip_check", &long).unwrap_err().contains("colliding index name"));
        let collision = json!({"resources":{"Item":{"unique":[["sku"]],"invariants":{"unique_0":{"enforcement":{"kind":"partialUniqueIndex"}}}}}});
        assert!(create_ddl_in("aip_check", &collision).unwrap_err().contains("colliding index name"));
    }
}

#[cfg(test)]
mod mysql_decimal_binding_tests {
    use super::*;

    #[test]
    fn large_decimal_parameters_keep_all_supported_whole_and_fractional_digits() {
        for (value, scale) in [
            ("0.123456789012345678901234567890", 30),
            ("99999999999999999999999999999999999", 30),
            ("999999999999999999999999999999999999", 29),
            ("-99999999999999999999999999999999999999", 27),
            ("999999999999999999999999999999999999.99", 29),
        ] {
            let mut params = Params::new(Dialect::MySql);
            let bound = params.bind(Some(value.to_string()), "numeric");
            let (sql, args) = params.finish(format!("SELECT {bound}, {bound}"));
            assert_eq!(sql, format!("SELECT CAST(? AS DECIMAL(65,{scale})), CAST(? AS DECIMAL(65,{scale}))"));
            assert_eq!(args, vec![Some(value.to_string()), Some(value.to_string())]);
        }
        assert_eq!(mysql_decimal_bind_scale(None), 30);
        let mut pg = Params::new(Dialect::Postgres);
        assert_eq!(pg.bind(Some("99999999999999999999999999999999999999".into()), "numeric"), "$1::text::numeric");
    }
}

#[cfg(test)]
mod mysql_temporal_binding_tests {
    use super::*;

    #[test]
    fn checked_temporal_binding_refuses_lossy_values_before_execution() {
        for (cast, value) in [
            ("date", "0999-12-31"),
            ("date", "0000-00-00"),
            ("date", "2026-02-29"),
            ("timestamptz", "0001-12-31T23:59:00+00:00 BC"),
            ("timestamptz", "10000-01-01T00:00:00+00:00"),
            ("timestamptz", "2026-12-12T00:00:60Z"),
            ("timestamptz", "2026-12-12T00:00:00.1234567Z"),
        ] {
            let mut params = Params::new(Dialect::MySql);
            let mark = params.bind(Some(value.to_owned()), cast);
            assert_eq!(params.finish_checked(format!("SELECT {mark}")).unwrap_err().code, "WIRE.BAD_VALUE");
        }
        for (value, expected) in [
            ("1000-01-01T00:00:00Z", "1000-01-01 00:00:00"),
            ("2026-12-12T00:00:00.123456000+00:00", "2026-12-12 00:00:00.123456"),
            ("9999-12-31T23:59:59.999999Z", "9999-12-31 23:59:59.999999"),
        ] {
            let mut params = Params::new(Dialect::MySql);
            let mark = params.bind(Some(value.to_owned()), "timestamptz");
            let (_, values) = params.finish_checked(format!("SELECT {mark}")).unwrap();
            assert_eq!(values, vec![Some(expected.to_owned())]);
        }
        let mut pg = Params::new(Dialect::Postgres);
        let mark = pg.bind(Some("0999-12-31".to_owned()), "date");
        assert!(pg.finish_checked(format!("SELECT {mark}")).is_ok());
    }
}

#[cfg(test)]
mod mysql_exact_decimal_tests {
    use super::*;

    #[test]
    fn checked_decimal_binding_refuses_rounding_and_clamping() {
        let over_scale = format!("0.{}1", "0".repeat(30));
        let over_capacity = "9".repeat(66);
        for value in [over_scale.as_str(), over_capacity.as_str(), "1e3", "1.2.3", "-", "1."] {
            let mut params = Params::new(Dialect::MySql);
            let mark = params.bind(Some(value.to_owned()), "numeric");
            assert_eq!(params.finish_checked(format!("SELECT {mark}")).unwrap_err().code, "WIRE.BAD_VALUE");
        }
        let wide = "9".repeat(38);
        let zero_tail = format!("0.{}", "0".repeat(31));
        for value in [wide.as_str(), zero_tail.as_str(), "-42.25", "0"] {
            let mut params = Params::new(Dialect::MySql);
            let mark = params.bind(Some(value.to_owned()), "numeric");
            let (_, bound) = params.finish_checked(format!("SELECT {mark}")).unwrap();
            assert_eq!(bound, vec![Some(value.to_owned())]);
        }
        let mut pg = Params::new(Dialect::Postgres);
        let mark = pg.bind(Some(over_scale), "numeric");
        assert!(pg.finish_checked(format!("SELECT {mark}")).is_ok());
    }
}

#[cfg(test)]
mod checked_binding_marker_tests {
    use super::*;

    #[test]
    fn malformed_mysql_binding_markers_are_rejected_without_panicking() {
        for marker in [
            format!("{MARK_OPEN}1"),
            format!("{MARK_OPEN}0{MARK_CLOSE}"),
            format!("{MARK_OPEN}01{MARK_CLOSE}"),
            format!("{MARK_OPEN}+1{MARK_CLOSE}"),
            format!("{MARK_OPEN}2{MARK_CLOSE}"),
            format!("{MARK_OPEN}{MARK_OPEN}1{MARK_CLOSE}"),
            format!("{MARK_CLOSE}"),
            format!("{MARK_OPEN}99999999999999999999999999999999999999{MARK_CLOSE}"),
        ] {
            let mut params = Params::new(Dialect::MySql);
            params.bind(Some("safe".into()), "text");
            assert_eq!(params.finish_checked(format!("SELECT {marker}")).unwrap_err().code, "WIRE.INTERNAL");
        }
    }

    #[test]
    fn valid_binding_markers_preserve_order_repetition_and_literal_parameter_bytes() {
        let mut params = Params::new(Dialect::MySql);
        let first = params.bind(Some(format!("literal{MARK_OPEN}9{MARK_CLOSE}")), "text");
        let second = params.bind(None, "text");
        let (sql, values) = params.finish_checked(format!("SELECT {second}, {first}, {second}")).unwrap();
        assert_eq!(sql, "SELECT ?, ?, ?");
        assert_eq!(values, vec![None, Some(format!("literal{MARK_OPEN}9{MARK_CLOSE}")), None]);
    }
}
