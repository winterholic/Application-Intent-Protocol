//! Declared, bounded window projections (DATA-14).
//!
//! The caller names windows the definition declared; it never sends a partition, order, frame or expression.
//! Rows are policy-filtered first, so a hidden row cannot change a rank, running sum or moving average.
//! The input is bounded by the declared `windowRows`: the source CTE reads at most that many rows plus one,
//! and a probe row beyond the bound fails the whole read instead of returning a partial window.
use super::{check_field_value, deps_of_in, estimate, internal, json_object, keys, order_term, out_ty, rej, Caller, Plan, Reject};
use crate::sqlgen::{column, Ctx, Dialect, Env};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

const MAX_REQUEST_WINDOWS: usize = 4;
const MAX_RANK_AT_MOST: i64 = 1000;

struct Columns {
    names: Vec<String>,
}

impl Columns {
    fn alias(&mut self, field: &str) -> String {
        let at = self.names.iter().position(|n| n == field).unwrap_or_else(|| {
            self.names.push(field.to_string());
            self.names.len() - 1
        });
        format!("c{at}")
    }
}

fn is_ranking(function: &str) -> bool {
    matches!(function, "rowNumber" | "rank" | "denseRank")
}

fn plain_field<'a>(rf: &'a Value, ex: &Value, field: &str) -> Result<&'a str, Reject> {
    if ex["select"][field] != "field" || !rf["fieldRead"][field].is_null() {
        return rej("WIRE.FIELD_NOT_EXPOSED", format!("window field `{field}` is not an unguarded exposed field"));
    }
    if rf["fields"][field].get("encrypted").is_some() {
        return rej("WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE", format!("window field `{field}` is encrypted"));
    }
    rf["fields"][field]["ty"].as_str().ok_or_else(|| internal(format!("window field `{field}` type missing")))
}

/// Result scale of `avg`: the source scale plus four digits, rounded half away from zero in both dialects.
const AVG_EXTRA_SCALE: u8 = 4;

pub(super) fn plan_request(
    dialect: Dialect,
    facts: &Value,
    o: &Map<String, Value>,
    caller: &Caller,
    wire: crate::id_wire::IdWire,
) -> Result<Plan, Reject> {
    keys(o, &["read", "window", "select", "partition", "rankAtMost", "limit"], "window read")?;
    let res = o.get("read").and_then(Value::as_str).ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "read required".into() })?;
    let rf = &facts["resources"][res];
    if rf.is_null() {
        return rej("WIRE.UNKNOWN_RESOURCE", format!("`{res}` not found"));
    }
    let ex = &rf["exposeRead"];
    if ex.is_null() || ex["rootQueryable"] != true {
        return rej("WIRE.NOT_EXPOSED", "window resource is not root-readable");
    }
    let Some(declared) = ex["windows"].as_object() else {
        return rej("WIRE.NOT_EXPOSED", "window projection not declared");
    };
    let budget = &ex["budget"];
    let max_rows = budget["rows"].as_i64().ok_or_else(|| internal("window row budget missing".into()))?;
    let max_cost = budget["cost"].as_i64().ok_or_else(|| internal("window cost budget missing".into()))?;
    let deadline_ms = budget["deadlineMs"].as_u64().ok_or_else(|| internal("window deadline missing".into()))?;
    let input_rows = budget["windowRows"].as_i64().filter(|n| *n >= 1).ok_or_else(|| internal("windowRows missing".into()))?;

    let requested = o
        .get("window")
        .and_then(Value::as_array)
        .filter(|names| !names.is_empty())
        .ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "window must be a non-empty array of declared names".into() })?;
    if requested.len() > MAX_REQUEST_WINDOWS {
        return rej("WIRE.BAD_VALUE", format!("at most {MAX_REQUEST_WINDOWS} windows per request"));
    }
    let mut windows: Vec<(&str, &Value)> = Vec::new();
    for name in requested {
        let name = name.as_str().ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "window names are strings".into() })?;
        let Some(spec) = declared.get(name) else {
            return rej("WIRE.FIELD_NOT_EXPOSED", format!("window `{name}` is not declared"));
        };
        if windows.iter().any(|(n, _)| *n == name) {
            return rej("WIRE.DUPLICATE", format!("window `{name}` repeated"));
        }
        windows.push((name, spec));
    }
    let selected: Vec<&str> = match o.get("select") {
        None => vec![],
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| v.as_str().ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "select entries are field names".into() }))
            .collect::<Result<_, _>>()?,
        Some(_) => return rej("WIRE.BAD_REQUEST", "select must be an array"),
    };
    let mut seen = BTreeSet::new();
    for field in &selected {
        if !seen.insert(*field) {
            return rej("WIRE.DUPLICATE", format!("select `{field}` repeated"));
        }
        if declared.contains_key(*field) {
            return rej("WIRE.DUPLICATE", format!("select `{field}` collides with a window name"));
        }
        plain_field(rf, ex, field)?;
    }

    let limit = match o.get("limit") {
        None => max_rows,
        Some(v) => v.as_i64().filter(|n| *n >= 1).ok_or_else(|| Reject { code: "WIRE.BAD_VALUE", msg: "limit must be a positive integer".into() })?,
    };
    if limit > max_rows {
        return rej("WIRE.ROWS_EXCEEDED", format!("limit {limit} > budget rows {max_rows}"));
    }
    let cost = estimate(limit, 0, 0, selected.len() + windows.len(), 0, 0)
        .and_then(|c| c.checked_add(input_rows))
        .ok_or_else(|| Reject { code: "WIRE.COST_EXCEEDED", msg: "window cost overflow".into() })?;
    if cost > max_cost {
        return rej("WIRE.COST_EXCEEDED", format!("estimated window cost {cost} > budget cost {max_cost}"));
    }

    let mut cx = Ctx::new(facts, caller.actor_id, &caller.now).with_dialect(dialect);
    let t = "t".to_string();
    let env = Env { this: Some((t.clone(), res.to_string())), ..Default::default() };
    let mut columns = Columns { names: vec![] };
    let id_alias = columns.alias("id");
    for field in &selected {
        columns.alias(field);
    }
    for (_, spec) in &windows {
        for key in spec["partition"].as_array().into_iter().flatten() {
            columns.alias(key.as_str().unwrap_or(""));
        }
        for key in spec["order"].as_array().into_iter().flatten() {
            columns.alias(key["field"].as_str().unwrap_or(""));
        }
        if let Some(field) = spec["field"].as_str() {
            columns.alias(field);
        }
    }

    // Partition equality can only narrow whole partitions, so it cannot change any window value.
    let mut source_where = vec![cx.cond(&rf["rowRead"], &env).map_err(internal)?];
    if let Some(partition) = o.get("partition") {
        let partition = partition.as_object().ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "partition must be an object".into() })?;
        for (field, value) in partition {
            let in_every_window =
                windows.iter().all(|(_, spec)| spec["partition"].as_array().is_some_and(|keys| keys.iter().any(|k| k == field.as_str())));
            if !in_every_window {
                return rej("WIRE.FILTER_NOT_ALLOWED", format!("`{field}` is not a partition key of every requested window"));
            }
            let ty = plain_field(rf, ex, field)?;
            let col = cx.qualified(&t, &column(facts, res, field).ok_or_else(|| internal("window partition column missing".into()))?);
            if value.is_null() {
                if !ty.ends_with('?') {
                    return rej("WIRE.BAD_VALUE", format!("`{field}` is not nullable"));
                }
                source_where.push(format!("{col} IS NULL"));
            } else {
                let (text, cast) = check_field_value(facts, field, ty, value, wire)?;
                source_where.push(format!("{col} = {}", cx.params.bind(Some(text), cast)));
            }
        }
    }
    let source_columns = columns
        .names
        .iter()
        .enumerate()
        .map(|(i, field)| {
            let col = column(facts, res, field).ok_or_else(|| internal(format!("window column `{field}` missing")))?;
            Ok(format!("{} AS c{i}", cx.qualified(&t, &col)))
        })
        .collect::<Result<Vec<_>, Reject>>()?;
    let probe = input_rows.checked_add(1).ok_or_else(|| internal("windowRows overflow".into()))?;

    let mut window_selects = Vec::new();
    let mut post_filters = Vec::new();
    let mut pairs = Vec::new();
    let mut out = Map::new();
    for field in &selected {
        let ty = rf["fields"][*field]["ty"].as_str().unwrap_or("");
        let alias = columns.alias(field);
        pairs.push(format!("'{field}', {}", cx.json_scalar(ty, &format!("w.{alias}"))));
        let mut meta = out_ty(ty, false);
        if dialect.is_mysql() {
            meta = crate::mysql_rows::scalar_output_type(facts, ty, meta);
        }
        out.insert((*field).to_string(), meta);
    }
    let rank_at_most = match o.get("rankAtMost") {
        None => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(_) => return rej("WIRE.BAD_REQUEST", "rankAtMost must be an object"),
    };
    for name in rank_at_most.keys() {
        if !windows.iter().any(|(n, spec)| n == name && is_ranking(spec["fn"].as_str().unwrap_or(""))) {
            return rej("WIRE.FILTER_NOT_ALLOWED", format!("rankAtMost `{name}` must name a requested ranking window"));
        }
    }
    for (i, (name, spec)) in windows.iter().enumerate() {
        let function = spec["fn"].as_str().unwrap_or("");
        let mut over = Vec::new();
        let partition: Vec<String> = spec["partition"].as_array().into_iter().flatten().map(|k| columns.alias(k.as_str().unwrap_or(""))).collect();
        if !partition.is_empty() {
            over.push(format!("PARTITION BY {}", partition.join(", ")));
        }
        let mut order: Vec<String> = spec["order"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|k| order_term(dialect, &columns.alias(k["field"].as_str().unwrap_or("")), k["desc"] == true))
            .collect();
        // Rank and denseRank keep ties as ties. Everything else gets a deterministic physical tie-break.
        if !matches!(function, "rank" | "denseRank") {
            order.push(format!("{id_alias} ASC"));
        }
        over.push(format!("ORDER BY {}", order.join(", ")));
        let value_alias = spec["field"].as_str().map(|f| columns.alias(f));
        let source_field = spec["field"].as_str();
        let (source_ty, nullable) = source_field.map_or(("", false), |f| {
            let ty = rf["fields"][f]["ty"].as_str().unwrap_or("");
            (ty, ty.ends_with('?'))
        });
        let scale = if source_ty.trim_end_matches('?') == "Int" {
            0
        } else {
            crate::scalar::decimal_type(source_ty.trim_end_matches('?')).map_or(0, |(_, s)| s)
        };
        if !is_ranking(function) {
            let frame = match spec["frame"]["preceding"].as_i64() {
                Some(n) => format!("ROWS BETWEEN {n} PRECEDING AND CURRENT ROW"),
                None => "ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW".to_string(),
            };
            over.push(frame);
        }
        let over = over.join(" ");
        let alias = format!("w{i}");
        let my = dialect.is_mysql();
        let value = value_alias.as_deref().unwrap_or("");
        let (expr, projection, ty) = match function {
            "rowNumber" => (format!("ROW_NUMBER() OVER ({over})"), format!("w.{alias}"), "Int".to_string()),
            "rank" => (format!("RANK() OVER ({over})"), format!("w.{alias}"), "Int".to_string()),
            "denseRank" => (format!("DENSE_RANK() OVER ({over})"), format!("w.{alias}"), "Int".to_string()),
            "sum" => {
                let expr = if my { format!("SUM({value}) OVER ({over})") } else { format!("sum({value}::numeric) OVER ({over})") };
                let shown = if my { format!("CAST(w.{alias} AS DECIMAL(38,{scale}))") } else { format!("w.{alias}::numeric(38,{scale})") };
                let ty = format!("Decimal<38,{scale}>");
                (expr, cx.json_scalar(&ty, &shown), ty)
            }
            "avg" => {
                let result_scale = scale + AVG_EXTRA_SCALE;
                let expr =
                    if my { format!("AVG({value}) OVER ({over})") } else { format!("round(avg({value}::numeric) OVER ({over}), {result_scale})") };
                let shown = if my {
                    format!("CAST(ROUND(w.{alias}, {result_scale}) AS DECIMAL(38,{result_scale}))")
                } else {
                    format!("w.{alias}::numeric(38,{result_scale})")
                };
                let ty = format!("Decimal<38,{result_scale}>");
                (expr, cx.json_scalar(&ty, &shown), ty)
            }
            _ => return Err(internal(format!("window function `{function}` unsupported"))),
        };
        window_selects.push(format!("{expr} AS {alias}"));
        pairs.push(format!("'{name}', {projection}"));
        let mut meta = out_ty(&if !is_ranking(function) && nullable { format!("{ty}?") } else { ty.clone() }, false);
        if dialect.is_mysql() {
            meta = crate::mysql_rows::scalar_output_type(facts, &ty, meta);
        }
        out.insert((*name).to_string(), meta);
        if let Some(limit) = rank_at_most.get(*name) {
            let n = limit
                .as_i64()
                .filter(|n| (1..=MAX_RANK_AT_MOST).contains(n))
                .ok_or_else(|| Reject { code: "WIRE.BAD_VALUE", msg: format!("rankAtMost must be an integer from 1 to {MAX_RANK_AT_MOST}") })?;
            post_filters.push(format!("w.{alias} <= {}", cx.params.bind_count(n, "bigint")));
        }
    }

    // Output order: the first requested window's partition, order and id.
    let (_, first) = windows[0];
    let mut final_order: Vec<String> = first["partition"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|k| order_term(dialect, &format!("w.{}", columns.alias(k.as_str().unwrap_or(""))), false))
        .collect();
    final_order.extend(
        first["order"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|k| order_term(dialect, &format!("w.{}", columns.alias(k["field"].as_str().unwrap_or(""))), k["desc"] == true)),
    );
    final_order.push(format!("w.{id_alias} ASC"));

    // The bound probe: more than `windowRows` policy-visible rows is an error, never a truncated window.
    let guard = match dialect {
        Dialect::Postgres => {
            format!("(SELECT CASE WHEN count(*) > {input_rows} THEN ln((count(*) - count(*))::numeric) ELSE 1 END FROM src) IS NOT NULL")
        }
        Dialect::MySql => {
            format!("(SELECT CASE WHEN COUNT(*) > {input_rows} THEN CAST(CONCAT('x', COUNT(*)) AS JSON) ELSE 1 END FROM src) IS NOT NULL")
        }
    };
    let mut conditions = vec![guard];
    conditions.extend(post_filters);
    let materialized = if dialect.is_mysql() { "" } else { "MATERIALIZED " };
    let json = json_object(dialect, &pairs);
    let projection = match dialect {
        Dialect::Postgres => format!("{json}::text"),
        Dialect::MySql => format!("CAST({json} AS CHAR CHARACTER SET utf8mb4)"),
    };
    let limit_sql = cx.params.bind_count(limit, "bigint");
    let sql = format!(
        "WITH src AS {materialized}(SELECT {} FROM {} {t} WHERE {} LIMIT {probe}), w AS (SELECT src.*, {} FROM src) SELECT {projection} FROM w WHERE {} ORDER BY {} LIMIT {limit_sql}",
        source_columns.join(", "),
        cx.table(res),
        source_where.join(" AND "),
        window_selects.join(", "),
        conditions.join(" AND "),
        final_order.join(", "),
    );
    let (sql, params) = cx.params.finish_checked(sql)?;
    let deps = deps_of_in(dialect, facts, &sql);
    Ok(Plan { sql, params, deadline_ms, output_type: json!({"rows": out, "maxRows": limit}), cost, null_is_denied: false, deps })
}
