//! Common checked query limits, literal search and nullable keyset ordering.
//! Keep SQL dialect capabilities and existing collation semantics explicit.
use super::{internal, rej, Reject, MAX_CONTAINS_CHARS};
use crate::sqlgen::Dialect;
use serde_json::Value;

pub(super) struct ReadBudget {
    pub rows: i64,
    pub cost: i64,
    pub deadline_ms: u64,
}

impl ReadBudget {
    pub fn from_facts(budget: &Value) -> Result<Self, Reject> {
        let positive = |name: &str| budget[name].as_i64().filter(|n| *n > 0).ok_or_else(|| internal(format!("invalid read budget {name}")));
        Ok(Self {
            rows: positive("rows")?,
            cost: positive("cost")?,
            deadline_ms: budget["deadlineMs"].as_u64().filter(|n| *n > 0).ok_or_else(|| internal("invalid read deadline".into()))?,
        })
    }

    pub fn limit(&self, raw: Option<&Value>) -> Result<i64, Reject> {
        let value = match raw {
            None => self.rows,
            Some(value) => {
                value.as_i64().filter(|n| *n > 0).ok_or_else(|| Reject { code: "WIRE.BAD_VALUE", msg: "limit must be a positive integer".into() })?
            }
        };
        if value > self.rows {
            return rej("WIRE.ROWS_EXCEEDED", format!("limit {value} > budget rows {}", self.rows));
        }
        Ok(value)
    }
}

pub(super) fn offset(raw: Option<&Value>, max: Option<i64>) -> Result<Option<i64>, Reject> {
    let Some(raw) = raw else { return Ok(None) };
    let value =
        raw.as_i64().filter(|n| *n >= 0).ok_or_else(|| Reject { code: "WIRE.BAD_VALUE", msg: "offset must be a non-negative integer".into() })?;
    let Some(max) = max else { return rej("WIRE.BAD_VALUE", "offset not declared") };
    if max < 0 {
        return Err(internal("invalid read offset budget".into()));
    }
    if value > max {
        return rej("WIRE.OFFSET_EXCEEDED", format!("offset {value} > budget offset {max}"));
    }
    Ok(Some(value))
}

pub(super) fn sort_desc(value: Option<&Value>) -> Result<bool, Reject> {
    match value {
        None => Ok(false),
        Some(value) if value == "asc" => Ok(false),
        Some(value) if value == "desc" => Ok(true),
        _ => rej("WIRE.BAD_REQUEST", "sort direction must be asc or desc"),
    }
}

/// Canonical order: NULLS LAST ascending, NULLS FIRST descending. The
/// MySQL NULL key changes placement, not the underlying scalar collation.
pub(super) fn order_term(dialect: Dialect, column: &str, desc: bool) -> String {
    let dir = if desc { "DESC" } else { "ASC" };
    match dialect {
        Dialect::Postgres => format!("{column} {dir}"),
        Dialect::MySql => format!("({column} IS NULL) {dir}, {column} {dir}"),
    }
}

pub(super) fn cursor_boundary(column: &str, parameter: Option<&str>, nullable: bool, desc: bool) -> (String, String) {
    match parameter {
        None => (format!("{column} IS NULL"), if desc { format!("{column} IS NOT NULL") } else { "FALSE".into() }),
        Some(p) => {
            let cmp = format!("{column} {} {p}", if desc { "<" } else { ">" });
            let later = if nullable && !desc { format!("({cmp} OR {column} IS NULL)") } else { cmp };
            (format!("{column} = {p}"), later)
        }
    }
}

pub(super) fn lexicographic_after(bounds: &[(String, String)]) -> String {
    let ors: Vec<_> = (0..bounds.len())
        .map(|i| {
            let mut terms: Vec<_> = bounds[..i].iter().map(|(equal, _)| equal.clone()).collect();
            terms.push(bounds[i].1.clone());
            format!("({})", terms.join(" AND "))
        })
        .collect();
    format!("({})", ors.join(" OR "))
}

/// The compiler admits Text search only. Validate the runtime descriptor too,
/// including when a caller reached the planner with stale facts. Length is
/// measured before LIKE wrapping and is in Unicode scalar values, not bytes.
pub(super) fn validate_text_search(op: &str, ty: &str, value: &str) -> Result<String, Reject> {
    if ty.trim_end_matches('?') != "Text" {
        return rej("WIRE.FILTER_NOT_ALLOWED", "text search requires Text");
    }
    if (op == "contains" && value.is_empty()) || (op == "fullText" && value.trim().is_empty()) {
        return rej("WIRE.BAD_VALUE", "search query cannot be empty");
    }
    let n = value.chars().count();
    if n > MAX_CONTAINS_CHARS {
        return rej("WIRE.VALUE_TOO_LONG", format!("{op} query {n} characters > {MAX_CONTAINS_CHARS}"));
    }
    Ok(if op == "like" { format!("%{value}%") } else { value.to_owned() })
}

pub(super) fn text_predicate(dialect: Dialect, op: &str, column: &str, p: &str) -> Result<String, Reject> {
    let expr = match (dialect, op) {
        (Dialect::Postgres, "contains") => format!("strpos({column}, {p}) > 0"),
        (Dialect::MySql, "contains") => format!("LOCATE({p}, {column}) > 0"),
        (Dialect::Postgres, "prefix") => format!("left({column}, char_length({p})) = {p}"),
        (Dialect::MySql, "prefix") => format!("LEFT({column}, CHAR_LENGTH({p})) = {p}"),
        (Dialect::Postgres, "like") => format!("{column} ILIKE {p}"),
        (Dialect::MySql, "like") => format!("{column} LIKE {p}"),
        (Dialect::Postgres, "fullText") => format!("to_tsvector('pg_catalog.simple', {column}) @@ plainto_tsquery('pg_catalog.simple', {p})"),
        _ => return rej("WIRE.UNSUPPORTED", "search operator not supported by adapter"),
    };
    Ok(format!("({expr})"))
}

#[cfg(test)]
mod tests;
