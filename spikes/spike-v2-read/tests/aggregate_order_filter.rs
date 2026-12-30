//! Numeric ordering and range predicates over explicitly exposed owner aggregates.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::plan::{plan_read, Caller};
use spike_v2_read::{connect, execute, sqlgen};

const DEF: &str = "
resource Member { fields { id: Id } }
actor Member
access byOrder = totalOfVisible(Order)
resource Order {
  fields { id: Id; owner: Member }
  rows read when owner = actor
  expose read { select id, total; filter total.gte; sort id, total; budget { rows 10; depth 1; deadline 2s; cost 100; offset 10 } }
  aggregate total: Decimal(10,2) { source Line; sourceAccess byOrder; groupKey order; callerFilter none; rowOutput none; release sum(price) }
}
resource Line {
  fields { id: Id; order: Order; seller: Member; price: Decimal(8,2) }
  rows read when seller = actor
}
";

fn load(src: &str) -> Result<Value, String> {
    load_str(src, Form::A).map(|l| l.execution).map_err(|e| format!("{e:?}"))
}

fn caller() -> Caller {
    Caller { actor_id: Some(1), now: "2026-12-06T00:00:00Z".into() }
}

#[test]
fn aggregate_order_and_filter_require_explicit_selection_and_reject_cursor_sort() {
    sqlgen::set_schema(&format!("aip_v2_agg_sort_{}", std::process::id()));
    assert!(load(&DEF.replace("select id, total", "select id")).is_err());
    assert!(load(&DEF.replace("total.gte", "total.eq")).is_err());
    assert!(load(&DEF.replace("offset 10", "cursor")).is_err());
    let f = load(DEF).unwrap();
    let req = json!({"read":"Order","select":["id","total"],"sort":[{"field":"total","dir":"desc"}],"filter":[{"field":"total","op":"gte","value":"2.00"}]});
    let plan = plan_read(&f, &req, &caller()).unwrap();
    assert!(plan.sql.contains("ORDER BY (CASE WHEN"));
    assert!(plan.cost >= 4);
    let restricted = load(&DEF.replace("cost 100", "cost 1")).unwrap();
    assert_eq!(plan_read(&restricted, &req, &caller()).err().unwrap().code, "WIRE.COST_EXCEEDED");
}

#[tokio::test]
async fn aggregate_order_is_numeric_and_filter_respects_owner_and_source_visibility() {
    sqlgen::set_schema(&format!("aip_v2_agg_sort_{}", std::process::id()));
    let f = load(DEF).unwrap();
    let mut db = connect().await;
    for stmt in sqlgen::ddl(&f).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|e| panic!("DDL {stmt}: {e}"));
    }
    let s = sqlgen::schema();
    db.batch_execute(&format!(
        "INSERT INTO {s}.member(id) VALUES (1),(2);
         INSERT INTO {s}.order(id,owner_id) VALUES (1,1),(2,1),(3,1),(4,2),(5,1);
         INSERT INTO {s}.line(id,order_id,seller_id,price) VALUES (1,1,1,2.00),(2,2,1,10.00),(3,3,1,10.00),(4,1,2,99.00),(5,4,1,100.00)"
    ))
    .await
    .unwrap();
    let req = json!({"read":"Order","select":["id","total"],"sort":[{"field":"total","dir":"desc"}],"filter":[{"field":"total","op":"gte","value":"2.00"}]});
    let rows = execute(&mut db, &plan_read(&f, &req, &caller()).unwrap()).await.unwrap();
    assert_eq!(rows, vec![json!({"id":2,"total":"10.00"}), json!({"id":3,"total":"10.00"}), json!({"id":1,"total":"2.00"})]);
    let mut page = req;
    page["limit"] = json!(1);
    page["offset"] = json!(1);
    let rows = execute(&mut db, &plan_read(&f, &page, &caller()).unwrap()).await.unwrap();
    assert_eq!(rows, vec![json!({"id":3,"total":"10.00"})]);
    db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
}
