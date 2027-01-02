//! Server-owned reporting planner and opt-in request adapter.
//! Counts only readable rows, unlike the existing explicitly public scalar count.
use super::{compile_filters, deps_of, estimate, internal, keys, out_ty, rej, Caller, Dialect, FilterContext, Plan, Reject};
use crate::id_wire::IdWire;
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
    plan_with_filter(facts, report, caller, None, IdWire::Legacy)
}

/// The explicit report capability admits a flat set of already declared,
/// exposed direct scalar predicates. Reuse the ordinary typed filter compiler.
fn plan_with_filter(facts: &Value, report: &Report<'_>, caller: &Caller, filter: Option<&Value>, wire: IdWire) -> Result<Plan, Reject> {
    let res = report.resource;
    let rf = &facts["resources"][res];
    let ex = &rf["exposeRead"];
    if ex.is_null() || ex["rootQueryable"] != true {
        return rej("WIRE.NOT_EXPOSED", "report resource is not root-readable");
    }
    let budget = &ex["budget"];
    let limits = super::ReadBudget::from_facts(budget)?;
    let max_rows = limits.rows;
    let max_cost = limits.cost;
    let deadline_ms = limits.deadline_ms;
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
    let mut visible = cx.cond(&rf["rowRead"], &env).map_err(internal)?;
    let mut filter_count = 0usize;
    if let Some(filter) = filter {
        let permitted =
            ex["report"]["filter"].as_array().ok_or_else(|| Reject { code: "WIRE.UNKNOWN_KEY", msg: "report filter is not declared".into() })?;
        let entries = filter.as_array().ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "report filter must be an array".into() })?;
        if entries.len() > super::MAX_FILTER_CONDITIONS {
            return rej("WIRE.OR_LIST_EXCEEDED", "report filter condition limit exceeded");
        }
        // Do not accept relation, OR/sameChild/trees, guarded or encrypted
        // fields even from hand-built facts. The ordinary scalar compiler
        // validates values, operators, duplicates, in-list and total limits.
        for item in entries {
            let item = item.as_object().ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "report filter item must be an object".into() })?;
            keys(item, &["field", "op", "value"], "report filter")?;
            let field = item.get("field").and_then(Value::as_str).unwrap_or("");
            let op = item.get("op").and_then(Value::as_str).unwrap_or("");
            let ty = field_type(rf, field)?.trim_end_matches('?');
            let scalar = matches!(ty, "Int" | "Bool" | "Text" | "Email" | "Url" | "Date" | "Time")
                || crate::scalar::decimal_type(ty).is_some()
                || ty.starts_with("Enum<");
            let key = format!("{field}.{op}");
            if field.contains('.')
                || !scalar
                || !matches!(op, "eq" | "in" | "contains" | "prefix" | "gte" | "lte" | "gt" | "lt" | "isNull")
                || !permitted.iter().any(|entry| entry == &key)
            {
                return rej("WIRE.FILTER_NOT_ALLOWED", "report filter requires declared direct scalar field.operator");
            }
        }
        let mut context = FilterContext {
            dialect: Dialect::Postgres,
            facts,
            res,
            rf,
            ex,
            cx: &mut cx,
            alias: &alias,
            wire,
            allow_aggregate_filters: false,
            aggregate_filters: 0,
        };
        let clauses = compile_filters(&mut context, filter)?;
        filter_count = clauses.len();
        if !clauses.is_empty() {
            visible = format!("({visible}) AND ({})", clauses.join(" AND "));
        }
    }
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
    let cost = estimate(report.limit, 0, 0, report.dimensions.len() + measures.len() + filter_count, 0, 0)
        .ok_or_else(|| internal("report cost overflow".into()))?;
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
pub(super) fn plan_request(facts: &Value, query: &Map<String, Value>, caller: &Caller, wire: IdWire) -> Result<Plan, Reject> {
    let resource = query.get("read").and_then(Value::as_str).unwrap_or("");
    let filter_on = facts["resources"][resource]["exposeRead"]["report"]["filter"].is_array();
    let mut allowed = vec!["read", "report", "limit", "minCount", "order"];
    if filter_on {
        allowed.push("filter");
    }
    keys(query, &allowed, "grouped report")?;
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
    plan_with_filter(facts, &Report { resource, dimensions: &dimensions, sum, min_count, order, limit }, caller, query.get("filter"), wire)
}

#[cfg(test)]
mod report_filter_tests {
    use super::*;
    use crate::plan::plan_read_in;
    const SOURCE: &str = r#"resource Reporter { fields { id: Id } }
actor Reporter
resource Metric {
 fields { id: Id; region: Text; happened: Time; status: Text; amount: Decimal(6,2)?; cleared: Bool }
 rows read when cleared = true
 expose read {
  select id,region,happened,status,amount,cleared
  filter status.eq,happened.gte,happened.lt,amount.isNull,cleared.eq
  report region.value,happened.month
  reportSum amount
  reportFilter status.eq,happened.gte,happened.lt,amount.isNull
  budget { rows 12; depth 1; deadline 2s; cost 2000 }
 }
}
"#;
    #[test]
    fn explicit_filtered_report_binds_typed_parameters_before_grouping() {
        let full = spike_v1_fixture::load_str(SOURCE, spike_v1_fixture::Form::A).unwrap().execution;
        let caller = Caller { actor_id: None, now: "2026-01-01T00:00:00Z".into() };
        let query = json!({"read":"Metric","report":true,"filter":[{"field":"status","op":"eq","value":"ready"},{"field":"happened","op":"gte","value":"2026-01-01T00:00:00Z"}]});
        for wire in [IdWire::DecimalString, IdWire::SafeNumber] {
            let p = plan_read_in(Dialect::Postgres, &full, &query, &caller, wire).unwrap();
            assert!(p.sql.contains("GROUP BY"));
            assert!(p.sql.contains("status") && p.sql.contains("happened") && p.sql.contains("cleared"));
            assert!(!p.sql.contains("'ready'"));
            assert!(p.params.iter().flatten().any(|param| param == "ready"));
            assert_eq!(plan_read_in(Dialect::MySql, &full, &query, &caller, wire).err().unwrap().code, "WIRE.UNSUPPORTED");
            let mut old = full.clone();
            old["resources"]["Metric"]["exposeRead"]["report"].as_object_mut().unwrap().remove("filter");
            assert_eq!(plan_read_in(Dialect::Postgres, &old, &query, &caller, wire).err().unwrap().code, "WIRE.UNKNOWN_KEY");
            let mut unfiltered = query.clone();
            unfiltered.as_object_mut().unwrap().remove("filter");
            let previous = plan_read_in(Dialect::Postgres, &old, &unfiltered, &caller, wire).unwrap();
            let opted = plan_read_in(Dialect::Postgres, &full, &unfiltered, &caller, wire).unwrap();
            assert_eq!(previous.sql, opted.sql);
            assert_eq!(previous.params, opted.params);
            let mut invalid = query.clone();
            invalid["filter"] = json!([{"field":"cleared","op":"eq","value":true}]);
            assert_eq!(plan_read_in(Dialect::Postgres, &full, &invalid, &caller, wire).err().unwrap().code, "WIRE.FILTER_NOT_ALLOWED");
        }
    }
    #[test]
    fn filtered_report_rejects_nonpublic_fact_mutations_before_scalar_compilation() {
        let full = spike_v1_fixture::load_str(SOURCE, spike_v1_fixture::Form::A).unwrap().execution;
        let caller = Caller { actor_id: None, now: "2026-01-01T00:00:00Z".into() };
        let query = json!({"read":"Metric","report":true,"filter":[{"field":"status","op":"eq","value":"ready"}]});
        let mut hidden = full.clone();
        hidden["resources"]["Metric"]["exposeRead"]["select"].as_object_mut().unwrap().remove("status");
        let mut guarded = full.clone();
        let guard = full["resources"]["Metric"]["rowRead"].clone();
        assert!(!guard.is_null());
        guarded["resources"]["Metric"]["fieldRead"]["status"] = guard;
        let mut encrypted = full.clone();
        encrypted["resources"]["Metric"]["fields"]["status"]["encrypted"] = json!({"lookup":"eq"});
        for wire in [IdWire::DecimalString, IdWire::SafeNumber] {
            assert!(plan_read_in(Dialect::Postgres, &full, &query, &caller, wire).is_ok());
            for (facts, expected) in
                [(&hidden, "WIRE.FIELD_NOT_EXPOSED"), (&guarded, "WIRE.FIELD_NOT_EXPOSED"), (&encrypted, "WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE")]
            {
                assert_eq!(
                    facts["resources"]["Metric"]["exposeRead"]["report"]["filter"],
                    full["resources"]["Metric"]["exposeRead"]["report"]["filter"]
                );
                assert_eq!(facts["resources"]["Metric"]["exposeRead"]["filter"], full["resources"]["Metric"]["exposeRead"]["filter"]);
                assert_eq!(plan_read_in(Dialect::Postgres, facts, &query, &caller, wire).err().unwrap().code, expected);
            }
        }
    }
}
