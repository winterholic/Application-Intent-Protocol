use futures_util::FutureExt;
use serde_json::{Value, json};
use spike_v1_fixture::{Form, load_str};
use spike_v2_read::plan::{Caller, Plan, plan_read};
use std::panic::AssertUnwindSafe;
use tokio_postgres::types::{ToSql, Type};

const DB: &str = aip_test_support::test_database_url!();
const FIXTURE: &str = include_str!("aggregate_read_plan.aip");

#[test]
fn warehouse_definition_parses_with_current_v1_grammar() {
    load_str(FIXTURE, Form::A).unwrap_or_else(|errors| panic!("fixture must parse: {errors:?}"));
}

#[tokio::test]
async fn independent_inventory_aggregate_and_native_order_survive_jit_settings() {
    let schema = format!("aip_inventory_plan_{}", std::process::id());
    let facts = load_str(FIXTURE, Form::A).unwrap().execution;
    let mut db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    let result = AssertUnwindSafe(async {
        aip_migrate::init(DB, &schema, &facts).await.unwrap();
        // Out-of-order insert and timestamps deliberately disagree with numeric cursor order.
        db.batch_execute(&format!(
            "INSERT INTO {schema}.operator(id) VALUES (1);
             INSERT INTO {schema}.depot(id,label) VALUES(10,'North'),(20,'South'),(30,'Empty');
             INSERT INTO {schema}.inventory_unit(id,depot_id,barcode,recorded_at) VALUES
             (104,10,'N-104','2026-01-01T00:00:00Z'),(100,10,'N-100','2026-03-01T00:00:00Z'),
             (102,20,'S-102','2026-02-01T00:00:00Z');"
        ))
        .await
        .unwrap();
        spike_v2_read::sqlgen::set_schema(&schema);
        let caller = Caller { actor_id: Some(1), now: "2026-10-19T00:00:00Z".into() };
        let request = json!({"read":"Depot","select":["id","label","inventoryCount"],"sort":[{"field":"id","dir":"asc"}]});
        let plan = plan_read(&facts, &request, &caller).unwrap();
        let params: Vec<&(dyn ToSql + Sync)> = plan.params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
        let types = vec![Type::TEXT; params.len()];
        let available: bool = db.query_one("SELECT pg_jit_available()", &[]).await.unwrap().get(0);
        // Force the diagnostic threshold rather than depending on incidental data/model complexity.
        db.batch_execute("SET jit_above_cost=0; SET statement_timeout='30s'").await.unwrap();
        for jit in ["on", "off"] {
            db.batch_execute(&format!("SET jit={jit}")).await.unwrap();
            let statement = db.prepare_typed(&format!("EXPLAIN (ANALYZE, FORMAT JSON) {}", plan.sql), &types).await.unwrap();
            let report: Value = db.query_one(&statement, &params).await.unwrap().get(0);
            if jit == "on" && available {
                assert!(report[0]["JIT"].is_object());
            }
            if jit == "off" {
                assert!(report[0].get("JIT").is_none());
            }
            let rows = spike_v2_read::execute(&mut db, &plan).await.unwrap();
            assert_eq!(rows.iter().map(|row| row["label"].as_str()).collect::<Vec<_>>(), vec![Some("North"), Some("South"), Some("Empty")]);
            assert_eq!(rows.iter().map(|row| row["inventoryCount"].as_i64()).collect::<Vec<_>>(), vec![Some(2), Some(1), Some(0)]);
        }
        let ordered = plan_read(&facts, &json!({"read":"InventoryUnit","select":["barcode"],"sort":[{"field":"id","dir":"asc"}]}), &caller).unwrap();
        let rows = spike_v2_read::execute(&mut db, &ordered).await.unwrap();
        assert_eq!(rows.iter().map(|row| row["barcode"].as_str()).collect::<Vec<_>>(), vec![Some("N-100"), Some("S-102"), Some("N-104")]);
    })
    .catch_unwind()
    .await;
    db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await.unwrap();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
async fn short_read_jit_setting_is_local_and_keeps_deadlines_and_long_reads() {
    let mut db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    db.batch_execute("SET jit=on").await.unwrap();
    let mut plan = Plan {
        sql: "SELECT json_build_object('jit',current_setting('jit'))::text".into(),
        params: vec![],
        deadline_ms: 2000,
        output_type: json!({}),
        cost: 1,
        null_is_denied: false,
        deps: vec![],
    };
    assert_eq!(spike_v2_read::execute(&mut db, &plan).await.unwrap(), vec![json!({"jit":"off"})]);
    assert_eq!(db.query_one("SHOW jit", &[]).await.unwrap().get::<_, String>(0), "on", "a committed read must restore the connection setting");
    plan.deadline_ms = 2001;
    assert_eq!(spike_v2_read::execute(&mut db, &plan).await.unwrap(), vec![json!({"jit":"on"})], "longer reads keep the operator preference");
    plan.deadline_ms = 50;
    plan.sql = "SELECT json_build_object('delay',pg_sleep(0.15))::text".into();
    let rejected = spike_v2_read::execute(&mut db, &plan).await.unwrap_err();
    assert_eq!(rejected.code, "WIRE.DEADLINE_EXCEEDED");
    assert_eq!(db.query_one("SHOW jit", &[]).await.unwrap().get::<_, String>(0), "on", "a cancelled read must also restore the setting");
}
