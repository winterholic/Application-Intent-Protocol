//! Server-owned reporting planner and opt-in request adapter.
//! Counts only readable rows, unlike the existing explicitly public scalar count.
use super::{deps_of, estimate, internal, keys, out_ty, rej, Caller, Plan, Reject};
use crate::sqlgen::{column, Ctx, Env};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

const MAX_DIMENSIONS: usize = 3;
const MAX_GROUPS: i64 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bucket {
    Value,
    Day,
    Week,
    Month,
}

#[derive(Clone, Copy)]
pub struct Dimension<'a> {
    pub field: &'a str,
    pub bucket: Bucket,
}

#[derive(Clone, Copy)]
pub struct Sum<'a> {
    pub field: &'a str,
    pub precision: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Dimensions,
    CountDescending,
    SumDescending,
}

/// Trusted server specification, not deserialized from a caller request.
/// A public contract must separately declare the allowed dimensions, measures and budget.
pub struct Report<'a> {
    pub resource: &'a str,
    pub dimensions: &'a [Dimension<'a>],
    pub sum: Option<Sum<'a>>,
    pub min_count: Option<i64>,
    pub order: Order,
    pub limit: i64,
}

fn field_type<'a>(rf: &'a Value, field: &str) -> Result<&'a str, Reject> {
    if rf["exposeRead"]["select"][field] != "field" || !rf["fieldRead"][field].is_null() {
        return rej("WIRE.FIELD_NOT_EXPOSED", format!("report field {field} is not an unguarded exposed field"));
    }
    if rf["fields"][field].get("encrypted").is_some() {
        return rej("WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE", format!("report field {field} is encrypted"));
    }
    rf["fields"][field]["ty"].as_str().ok_or_else(|| internal("report field type missing".into()))
}

fn dimension_sql(ty: &str, column: &str, bucket: Bucket) -> Result<(String, String), Reject> {
    let base = ty.trim_end_matches('?');
    let nullable = ty.ends_with('?');
    if bucket == Bucket::Value {
        // No implicit FK disclosure, floating/JSON grouping, or collation-dependent enum/Email aliases.
        if !matches!(base, "Int" | "Bool" | "Text" | "Date") {
            return rej("WIRE.UNSUPPORTED", "report value dimension type is unsupported");
        }
        return Ok((column.to_string(), ty.to_string()));
    }
    let unit = match bucket {
        Bucket::Day => "day",
        Bucket::Week => "week",
        Bucket::Month => "month",
        Bucket::Value => unreachable!(),
    };
    let input = match base {
        "Date" => format!("{column}::timestamp"),
        "Time" => format!("({column} AT TIME ZONE 'UTC')"),
        _ => return rej("WIRE.BAD_VALUE", "date bucket requires Date or Time"),
    };
    // Explicit UTC for Time, Monday-based weeks in PostgreSQL; result is a Date, not a timestamp.
    Ok((format!("date_trunc('{unit}', {input})::date"), if nullable { "Date?" } else { "Date" }.to_string()))
}

/// Build a PostgreSQL grouped query with a bounded output, existing read budget and mandatory row policy.
/// The deadline bounds execution time; the estimate is not an actual scanned-row bound.
pub fn plan(facts: &Value, report: &Report<'_>, caller: &Caller) -> Result<Plan, Reject> {
    let res = report.resource;
    let rf = &facts["resources"][res];
    let ex = &rf["exposeRead"];
    if ex.is_null() || ex["rootQueryable"] != true {
        return rej("WIRE.NOT_EXPOSED", "report resource is not root-readable");
    }
    let budget = &ex["budget"];
    let max_rows = budget["rows"].as_i64().ok_or_else(|| internal("report row budget missing".into()))?;
    let max_cost = budget["cost"].as_i64().ok_or_else(|| internal("report cost budget missing".into()))?;
    let deadline_ms = budget["deadlineMs"].as_u64().ok_or_else(|| internal("report deadline missing".into()))?;
    if report.limit < 1 || report.limit > max_rows.min(MAX_GROUPS) {
        return rej("WIRE.ROWS_EXCEEDED", "report limit exceeds declared row budget");
    }
    if report.dimensions.is_empty() || report.dimensions.len() > MAX_DIMENSIONS {
        return rej("WIRE.BAD_VALUE", "report requires one to three dimensions");
    }
    if report.min_count.is_some_and(|n| n < 1) {
        return rej("WIRE.BAD_VALUE", "report min_count must be positive");
    }
    if report.order == Order::SumDescending && report.sum.is_none() {
        return rej("WIRE.BAD_VALUE", "report sum sort requires a sum");
    }
    let mut cx = Ctx::new(facts, caller.actor_id, &caller.now);
    let alias = cx.alias("r");
    let env = Env { this: Some((alias.clone(), res.to_string())), ..Default::default() };
    let visible = cx.cond(&rf["rowRead"], &env).map_err(internal)?;
    let mut dimensions = Vec::new();
    let mut projections = Vec::new();
    let mut group_order = Vec::new();
    let mut output = Map::new();
    let mut seen = BTreeSet::new();
    for (i, dim) in report.dimensions.iter().enumerate() {
        if !seen.insert(dim.field) {
            return rej("WIRE.DUPLICATE", "report dimension field repeated");
        }
        let ty = field_type(rf, dim.field)?;
        let col = column(facts, res, dim.field).ok_or_else(|| internal("report column missing".into()))?;
        let (expr, result_ty) = dimension_sql(ty, &cx.qualified(&alias, &col), dim.bucket)?;
        let name = format!("group{i}");
        dimensions.push(format!("{expr} AS {name}"));
        projections.push(format!("'{name}', {name}"));
        group_order.push(format!("{name} ASC NULLS LAST"));
        output.insert(name, out_ty(&result_ty, false));
    }
    let mut measures = vec!["count(*) AS row_count".to_string()];
    projections.push("'count', row_count".into());
    output.insert("count".into(), out_ty("Int", false));
    if let Some(sum) = report.sum {
        let ty = field_type(rf, sum.field)?.trim_end_matches('?');
        let (min_precision, scale) = if ty == "Int" {
            (1, 0)
        } else {
            crate::scalar::decimal_type(ty).ok_or_else(|| Reject { code: "WIRE.BAD_VALUE", msg: "report sum requires Int or Decimal".into() })?
        };
        if !(min_precision..=38).contains(&sum.precision) || scale > sum.precision {
            return rej("WIRE.BAD_VALUE", "report sum precision is invalid");
        }
        let col = column(facts, res, sum.field).ok_or_else(|| internal("report sum column missing".into()))?;
        measures.push(format!("coalesce(sum({}::numeric), 0) AS total", cx.qualified(&alias, &col)));
        let precision = sum.precision;
        let digits = precision - scale;
        // Same overflow marker as scalar decimal aggregates. Do not round or silently clamp.
        projections.push(format!(
            "'sum', (CASE WHEN abs(total) >= 10::numeric ^ {digits} THEN (total / (total - total))::numeric({precision},{scale}) ELSE total::numeric({precision},{scale}) END)::text"
        ));
        output.insert("sum".into(), out_ty(&format!("Decimal<{precision},{scale}>"), false));
    }
    let cost = estimate(report.limit, 0, 0, report.dimensions.len() + measures.len(), 0, 0).ok_or_else(|| internal("report cost overflow".into()))?;
    if cost > max_cost {
        return rej("WIRE.COST_EXCEEDED", "report estimated cost exceeds budget");
    }
    let having = if let Some(n) = report.min_count { format!(" HAVING count(*) >= {}", cx.params.bind_count(n, "bigint")) } else { String::new() };
    let mut order = match report.order {
        Order::Dimensions => vec![],
        Order::CountDescending => vec!["row_count DESC".to_string()],
        Order::SumDescending => vec!["total DESC".to_string()],
    };
    order.extend(group_order);
    let group_keys = (1..=dimensions.len()).map(|i| i.to_string()).collect::<Vec<_>>().join(", ");
    let limit = cx.params.bind_count(report.limit, "bigint");
    let sql = format!(
        "SELECT json_build_object({})::text FROM (SELECT {}, {} FROM {} {alias} WHERE {visible} GROUP BY {group_keys}{having}) grouped ORDER BY {} LIMIT {limit}",
        projections.join(", "),
        dimensions.join(", "),
        measures.join(", "),
        cx.table(res),
        order.join(", ")
    );
    let (sql, params) = cx.params.finish(sql);
    let deps = deps_of(facts, &sql);
    Ok(Plan { sql, params, deadline_ms, output_type: json!({"rows":output,"maxRows":report.limit}), cost, null_is_denied: false, deps })
}

/// Request fields cannot replace server-owned dimensions, measure or precision.
pub(super) fn plan_request(facts: &Value, query: &Map<String, Value>, caller: &Caller) -> Result<Plan, Reject> {
    keys(query, &["read", "report", "limit", "minCount", "order"], "grouped report")?;
    if query.get("report") != Some(&Value::Bool(true)) {
        return rej("WIRE.BAD_VALUE", "report must be true");
    }
    let resource = query.get("read").and_then(Value::as_str).ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "read required".into() })?;
    let ex = &facts["resources"][resource]["exposeRead"];
    let definition = &ex["report"];
    let Some(declared) = definition["dimensions"].as_array() else {
        return rej("WIRE.NOT_EXPOSED", "grouped report not declared");
    };
    let mut dimensions = Vec::new();
    for dim in declared {
        let field = dim["field"].as_str().ok_or_else(|| internal("report field missing".into()))?;
        let bucket = match dim["bucket"].as_str() {
            Some("value") => Bucket::Value,
            Some("day") => Bucket::Day,
            Some("week") => Bucket::Week,
            Some("month") => Bucket::Month,
            _ => return Err(internal("report bucket invalid".into())),
        };
        dimensions.push(Dimension { field, bucket });
    }
    let sum = if definition["sum"].is_null() {
        None
    } else {
        let field = definition["sum"]["field"].as_str().ok_or_else(|| internal("report sum field missing".into()))?;
        let precision =
            definition["sum"]["precision"].as_u64().and_then(|n| u8::try_from(n).ok()).ok_or_else(|| internal("report precision invalid".into()))?;
        Some(Sum { field, precision })
    };
    let integer = |key: &str| -> Result<Option<i64>, Reject> {
        query.get(key).map(|v| v.as_i64().ok_or_else(|| Reject { code: "WIRE.BAD_VALUE", msg: format!("{key} must be an integer") })).transpose()
    };
    let limit = integer("limit")?.unwrap_or_else(|| ex["budget"]["rows"].as_i64().unwrap_or(0).min(MAX_GROUPS));
    let min_count = integer("minCount")?;
    let order = match query.get("order") {
        None => Order::Dimensions,
        Some(v) if v == "dimensions" => Order::Dimensions,
        Some(v) if v == "countDesc" => Order::CountDescending,
        Some(v) if v == "sumDesc" => Order::SumDescending,
        _ => return rej("WIRE.BAD_VALUE", "invalid report order"),
    };
    plan(facts, &Report { resource, dimensions: &dimensions, sum, min_count, order, limit }, caller)
}
