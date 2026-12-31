//! DATA-14 on PostgreSQL: declared window projections match an independent oracle over policy-visible rows only,
//! and every bound fails closed. The MySQL 8 twin is `crates/aip-service/tests/mysql_window_read.rs`.
mod window_oracle;

use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v2_read::plan::{plan_read_in, plan_read_with_wire, Caller};
use spike_v2_read::sqlgen::{self, Dialect};
use spike_v2_read::{connect, execute};
use window_oracle::{expected, insert_sql, DEF};

static SCHEMA: std::sync::Once = std::sync::Once::new();

fn schema() {
    SCHEMA.call_once(|| sqlgen::set_schema(&format!("aip_v2_window_{}", std::process::id())));
}

fn caller(actor: Option<i64>) -> Caller {
    Caller { actor_id: actor, now: "2026-12-26T00:00:00Z".into() }
}

async fn run(db: &mut tokio_postgres::Client, facts: &Value, req: Value, actor: Option<i64>) -> Result<Vec<Value>, spike_v2_read::plan::Reject> {
    let plan = plan_read_with_wire(facts, &req, &caller(actor), IdWire::SafeNumber)?;
    execute(db, &plan).await
}

fn request(select: &[&str], windows: &[&str]) -> Value {
    json!({"read":"Trade","window":windows,"select":select})
}

#[tokio::test]
async fn windows_match_the_oracle_and_ignore_hidden_rows() {
    schema();
    let facts = load_str(DEF, Form::A).unwrap().execution;
    let mut db = connect().await;
    for stmt in sqlgen::ddl(&facts).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|e| panic!("DDL {stmt}: {e}"));
    }
    let schema = sqlgen::schema();
    db.batch_execute(&insert_sql(&format!("{schema}."))).await.unwrap();
    let select = ["id", "market", "symbol", "day", "volume", "price"];
    let all = ["top", "dense", "pos", "run", "avg3", "spread"];

    for actor in [1, 2] {
        for first in all {
            // The first requested window decides the output order, so rotate which one leads.
            let mut windows: Vec<&str> = all.to_vec();
            windows.retain(|w| *w != first);
            windows.insert(0, first);
            let windows = &windows[..4];
            let rows = run(&mut db, &facts, request(&select, windows), Some(actor)).await.unwrap();
            assert_eq!(rows, expected(Some(actor), &select, windows, None, None, 50), "actor {actor}, first {first}");
        }
    }
    // Anonymous and unknown actors see no rows and therefore no windows.
    assert_eq!(run(&mut db, &facts, request(&select, &["top"]), None).await.unwrap(), Vec::<Value>::new());
    assert_eq!(run(&mut db, &facts, request(&select, &["top"]), Some(99)).await.unwrap(), Vec::<Value>::new());

    // Partition equality narrows whole partitions; rankAtMost filters after the window; limit truncates the ordered result.
    let mut req = request(&select, &["top", "run"]);
    req["partition"] = json!({"market": "A"});
    // `run` partitions by symbol, so a market filter is not valid for it.
    assert_eq!(plan_read_with_wire(&facts, &req, &caller(Some(1)), IdWire::SafeNumber).err().unwrap().code, "WIRE.FILTER_NOT_ALLOWED");
    let mut req = request(&select, &["top", "dense", "pos"]);
    req["partition"] = json!({"market": "A"});
    req["rankAtMost"] = json!({"top": 2});
    let rows = run(&mut db, &facts, req.clone(), Some(1)).await.unwrap();
    assert_eq!(rows, expected(Some(1), &select, &["top", "dense", "pos"], Some(("market", "A")), Some(("top", 2)), 50));
    assert_eq!(rows.len(), 2, "the two rank-1 ties are kept and rank 3 is cut: {rows:?}");
    req["limit"] = json!(2);
    assert_eq!(run(&mut db, &facts, req, Some(1)).await.unwrap().len(), 2);
    let mut req = request(&["id"], &["run"]);
    req["partition"] = json!({"symbol": "s1"});
    assert_eq!(run(&mut db, &facts, req, Some(1)).await.unwrap(), expected(Some(1), &["id"], &["run"], Some(("symbol", "s1")), None, 50));

    // Request-shape and contract refusals.
    let reject = |req: Value| plan_read_with_wire(&facts, &req, &caller(Some(1)), IdWire::SafeNumber).err().map(|e| e.code);
    assert_eq!(reject(json!({"read":"Trade","window":["nope"],"select":["id"]})), Some("WIRE.FIELD_NOT_EXPOSED"));
    assert_eq!(reject(json!({"read":"Trade","window":[],"select":["id"]})), Some("WIRE.BAD_REQUEST"));
    assert_eq!(reject(json!({"read":"Trade","window":["top","top"],"select":["id"]})), Some("WIRE.DUPLICATE"));
    assert_eq!(reject(json!({"read":"Trade","window":["top","dense","pos","run","avg3"],"select":["id"]})), Some("WIRE.BAD_VALUE"));
    assert_eq!(reject(json!({"read":"Trade","window":["top"],"select":["secret"]})), Some("WIRE.FIELD_NOT_EXPOSED"));
    assert_eq!(reject(json!({"read":"Trade","window":["top"],"select":["owner"]})), Some("WIRE.FIELD_NOT_EXPOSED"));
    assert_eq!(reject(json!({"read":"Trade","window":["top"],"select":["id","id"]})), Some("WIRE.DUPLICATE"));
    assert_eq!(reject(json!({"read":"Trade","window":["top"],"select":["top"]})), Some("WIRE.DUPLICATE"));
    assert_eq!(reject(json!({"read":"Trade","window":["top"],"select":["id"],"limit":51})), Some("WIRE.ROWS_EXCEEDED"));
    assert_eq!(reject(json!({"read":"Trade","window":["top"],"select":["id"],"limit":0})), Some("WIRE.BAD_VALUE"));
    assert_eq!(reject(json!({"read":"Trade","window":["top"],"select":["id"],"order":"volume"})), Some("WIRE.UNKNOWN_KEY"));
    assert_eq!(reject(json!({"read":"Trade","window":["top"],"select":["id"],"filter":[]})), Some("WIRE.UNKNOWN_KEY"));
    assert_eq!(reject(json!({"read":"Trade","window":["top"],"select":["id"],"partition":{"volume":1}})), Some("WIRE.FILTER_NOT_ALLOWED"));
    assert_eq!(reject(json!({"read":"Trade","window":["top"],"select":["id"],"partition":{"market":["A"]}})), Some("WIRE.BAD_VALUE"));
    assert_eq!(reject(json!({"read":"Trade","window":["run"],"select":["id"],"rankAtMost":{"run":2}})), Some("WIRE.FILTER_NOT_ALLOWED"));
    assert_eq!(reject(json!({"read":"Trade","window":["top"],"select":["id"],"rankAtMost":{"top":0}})), Some("WIRE.BAD_VALUE"));
    assert_eq!(reject(json!({"read":"Trade","window":["top"],"select":["id"],"rankAtMost":{"top":1001}})), Some("WIRE.BAD_VALUE"));
    // The caller cannot name a partition, order, frame or expression; only declared window names exist.
    assert_eq!(reject(json!({"read":"Trade","window":[{"fn":"sum","over":"volume"}],"select":["id"]})), Some("WIRE.BAD_REQUEST"));
    assert_eq!(reject(json!({"read":"Trade","window":["top; DROP TABLE trade"],"select":["id"]})), Some("WIRE.FIELD_NOT_EXPOSED"));
    // A resource without declarations has no window.
    assert_eq!(reject(json!({"read":"Member","window":["top"],"select":["id"]})), Some("WIRE.NOT_EXPOSED"));

    // Cost: the declared input bound is part of the estimate.
    let plan = plan_read_with_wire(&facts, &request(&["id"], &["top"]), &caller(Some(1)), IdWire::SafeNumber).unwrap();
    assert_eq!(plan.cost, 50 * 3 + 12, "limit x (1 + select + windows) + windowRows");
    let four = &all[..4];
    let plan = plan_read_with_wire(&facts, &request(&select, four), &caller(Some(1)), IdWire::SafeNumber).unwrap();
    assert_eq!(plan.cost, 50 * (1 + 6 + 4) + 12);
    let tight = load_str(&DEF.replace("cost 5000", "cost 300"), Form::A).unwrap().execution;
    let over = plan_read_with_wire(&tight, &request(&select, four), &caller(Some(1)), IdWire::SafeNumber).err().unwrap();
    assert_eq!(over.code, "WIRE.COST_EXCEEDED", "{over:?}");

    // Input bound: more than `windowRows` policy-visible rows fails whole, never a truncated window.
    let extra = (100..105).map(|i| format!("({i},1,'A','s9','2026-02-01',{i},NULL,'x')")).collect::<Vec<_>>().join(",");
    db.batch_execute(&format!("INSERT INTO {schema}.trade(id,owner_id,market,symbol,day,volume,price,secret) VALUES {extra}")).await.unwrap();
    let error = run(&mut db, &facts, request(&["id"], &["top"]), Some(1)).await.err().unwrap();
    assert_eq!(error.code, "WIRE.WINDOW_INPUT_EXCEEDED", "{error:?}");
    // The probe counts only visible rows: the other owner still reads fine and owner 1 can narrow by partition key.
    assert!(run(&mut db, &facts, request(&["id"], &["top"]), Some(2)).await.is_ok());
    let mut narrowed = request(&["id"], &["run"]);
    narrowed["partition"] = json!({"symbol": "s9"});
    assert_eq!(run(&mut db, &facts, narrowed, Some(1)).await.unwrap().len(), 5);
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}

#[test]
fn postgres_and_mysql_sql_are_both_generated_without_caller_text() {
    schema();
    let facts = load_str(DEF, Form::A).unwrap().execution;
    let req = json!({"read":"Trade","window":["top","dense"],"select":["id","market"],"partition":{"market":"A'; DROP TABLE x; --"},"rankAtMost":{"top":3}});
    let pg = plan_read_in(Dialect::Postgres, &facts, &req, &caller(Some(1)), IdWire::SafeNumber).unwrap();
    assert!(pg.sql.starts_with("WITH src AS MATERIALIZED (SELECT "), "{}", pg.sql);
    assert!(pg.sql.contains("RANK() OVER (PARTITION BY") && pg.sql.contains("DENSE_RANK() OVER (PARTITION BY"), "{}", pg.sql);
    assert!(pg.sql.contains("LIMIT 13)"), "probe reads windowRows + 1: {}", pg.sql);
    assert!(!pg.sql.contains("DROP TABLE"), "caller values are bound, never spliced: {}", pg.sql);
    let my = plan_read_in(Dialect::MySql, &facts, &req, &caller(Some(1)), IdWire::SafeNumber).unwrap();
    assert!(my.sql.starts_with("WITH src AS (SELECT "), "{}", my.sql);
    assert!(my.sql.contains("RANK() OVER (PARTITION BY") && my.sql.contains("(c2 IS NULL) DESC, c2 DESC"), "{}", my.sql);
    assert!(!my.sql.contains("DROP TABLE") && my.params.iter().any(|p| p.as_deref().is_some_and(|v| v.contains("DROP TABLE"))));
    let frames = json!({"read":"Trade","window":["run","avg3"],"select":["id"]});
    for dialect in [Dialect::Postgres, Dialect::MySql] {
        let plan = plan_read_in(dialect, &facts, &frames, &caller(Some(1)), IdWire::SafeNumber).unwrap();
        assert!(
            plan.sql.contains("ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW") && plan.sql.contains("ROWS BETWEEN 2 PRECEDING AND CURRENT ROW"),
            "{}",
            plan.sql
        );
        assert_eq!(plan.output_type["rows"]["avg3"]["ty"], "Decimal<38,6>");
        assert_eq!(plan.output_type["rows"]["avg3"]["nullable"], true);
        assert_eq!(plan.output_type["rows"]["run"]["ty"], "Decimal<38,0>");
    }
    assert_eq!(pg.output_type["rows"]["top"]["ty"], "Int");
}

#[test]
fn ordinary_window_projection_defaults_and_explicit_null_are_distinct() {
    schema();
    let facts = load_str(DEF, Form::A).unwrap().execution;
    let omitted = json!({"read":"Trade","window":["top"]});
    let explicit = json!({"read":"Trade","window":["top"],"select":[],"limit":50});
    for dialect in [Dialect::Postgres, Dialect::MySql] {
        for wire in [IdWire::DecimalString, IdWire::SafeNumber] {
            let c = caller(Some(1));
            let a = plan_read_in(dialect, &facts, &omitted, &c, wire).unwrap();
            let b = plan_read_in(dialect, &facts, &explicit, &c, wire).unwrap();
            assert_eq!(
                (a.sql, a.params, a.output_type, a.cost, a.deadline_ms, a.deps),
                (b.sql, b.params, b.output_type, b.cost, b.deadline_ms, b.deps)
            );
            for (field, code) in
                [("select", "WIRE.BAD_REQUEST"), ("limit", "WIRE.BAD_VALUE"), ("partition", "WIRE.BAD_REQUEST"), ("rankAtMost", "WIRE.BAD_REQUEST")]
            {
                let mut invalid = omitted.clone();
                invalid[field] = Value::Null;
                assert_eq!(plan_read_in(dialect, &facts, &invalid, &c, wire).err().unwrap().code, code);
            }
        }
    }
}
