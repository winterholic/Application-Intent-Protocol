//! Two-field exact numeric aggregate; no app-side arithmetic or hidden-row contributions.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::plan::{plan_read, Caller};
use spike_v2_read::{connect, execute, sqlgen};

const DEF: &str = "
resource Member { fields { id: Id } }
actor Member
access byOrder = totalOfVisible(Order)
access allowed(a: Member) = true
resource Order {
  fields { id: Id }
  rows read when true
  expose read { select id, total, wide; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
  aggregate total: Decimal(16,2) { source Line; sourceAccess byOrder; groupKey order; callerFilter none; rowOutput none; release sumProduct(qty,price) }
  aggregate wide: Decimal(38,0) { source Line; sourceAccess byOrder; groupKey order; callerFilter none; rowOutput none; release sumProduct(qty,qty) }
  aggregate allTotal: Decimal(16,2) { source Line; sourceAccess allowed(actor); callerFilter none; rowOutput none; release sumProduct(qty,price) }
  expose aggregate allTotal
}
resource Line {
  fields { id: Id; order: Order; seller: Member; qty: Int; price: Decimal(8,2)?; secret: Int }
  rows read when seller = actor
  field secret read when actor != null
}
";

fn load(src: &str) -> Result<Value, String> {
    load_str(src, Form::A).map(|l| l.execution).map_err(|e| format!("{e:?}"))
}

fn caller(actor_id: Option<i64>) -> Caller {
    Caller { actor_id, now: "2026-12-06T00:00:00Z".into() }
}

#[test]
fn product_contract_rejects_invalid_operands_and_result_types() {
    sqlgen::set_schema(&format!("aip_v2_sum_product_{}", std::process::id()));
    let cases = [
        ("sumProduct(qty,price)", "sumProduct(qty,secret)", "DEF.POLICY_FIELD_NOT_AGGREGATABLE"),
        ("sumProduct(qty,price)", "sumProduct(qty,missing)", "DEF.UNKNOWN_FIELD"),
        ("sumProduct(qty,price)", "sumProduct(qty,seller)", "DEF.TYPE_MISMATCH"),
        ("total: Decimal(16,2)", "total: Decimal(16,1)", "DEF.TYPE_MISMATCH"),
        ("total: Decimal(16,2)", "total: Decimal(16,2)?", "DEF.TYPE_MISMATCH"),
        ("total: Decimal(16,2)", "total: Int", "DEF.TYPE_MISMATCH"),
    ];
    for (old, new, code) in cases {
        assert!(load(&DEF.replacen(old, new, 1)).unwrap_err().contains(code), "{new}");
    }
    let f = load(DEF).unwrap();
    assert_eq!(f["resources"]["Order"]["aggregates"]["total"]["releaseFields"], json!(["qty", "price"]));
    let req = json!({"read":"Order","select":["id","total","wide"],"sort":[{"field":"id"}]});
    let plan = plan_read(&f, &req, &caller(Some(1))).unwrap();
    assert!(plan.sql.contains("::numeric * "));
    assert!(plan.sql.contains("FILTER (WHERE"));
}

#[tokio::test]
async fn sum_product_matches_sql_oracle_and_checks_precision() {
    sqlgen::set_schema(&format!("aip_v2_sum_product_{}", std::process::id()));
    let f = load(DEF).unwrap();
    let mut db = connect().await;
    for stmt in sqlgen::ddl(&f).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|e| panic!("DDL {stmt}: {e}"));
    }
    let s = sqlgen::schema();
    db.batch_execute(&format!(
        "INSERT INTO {s}.member(id) VALUES (1),(2);
         INSERT INTO {s}.order(id) VALUES (1),(2);
         INSERT INTO {s}.line(id,order_id,seller_id,qty,price,secret) VALUES
         (1,1,1,3,2.50,0),(2,1,1,-2,0.75,0),(3,1,1,4000000000,NULL,0),(4,1,2,1,999.99,0)"
    ))
    .await
    .unwrap();
    let req = json!({"read":"Order","select":["id","total","wide"],"sort":[{"field":"id"}]});
    let rows = execute(&mut db, &plan_read(&f, &req, &caller(Some(1))).unwrap()).await.unwrap();
    let oracle: String = db
        .query_one(&format!("SELECT SUM(qty::numeric * price)::numeric(16,2)::text FROM {s}.line WHERE order_id=1 AND seller_id=1"), &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(rows[0]["total"], json!(oracle));
    assert_eq!(rows[0]["total"], json!("6.00"));
    assert_eq!(rows[0]["wide"], json!("16000000000000000013"));
    assert_eq!(rows[1]["total"], json!("0.00"));
    let anonymous = execute(&mut db, &plan_read(&f, &req, &caller(None)).unwrap()).await.unwrap();
    assert_eq!(anonymous[0]["total"], json!("0.00"));
    let standalone = plan_read(&f, &json!({"aggregate":"Order.allTotal","input":{}}), &caller(Some(1))).unwrap();
    assert_eq!(execute(&mut db, &standalone).await.unwrap()[0], json!("6.00"));
    assert!(standalone.deps.iter().any(|d| d == "Line"));
    db.batch_execute(&format!("UPDATE {s}.line SET qty=4 WHERE id=1")).await.unwrap();
    assert_eq!(execute(&mut db, &standalone).await.unwrap()[0], json!("8.50"));
    db.batch_execute(&format!("UPDATE {s}.line SET qty=3 WHERE id=1")).await.unwrap();
    let tight = load(&DEF.replace("total: Decimal(16,2)", "total: Decimal(2,2)")).unwrap();
    let tight_plan = plan_read(&tight, &json!({"read":"Order","select":["id","total"]}), &caller(Some(1))).unwrap();
    assert_eq!(execute(&mut db, &tight_plan).await.unwrap_err().code, "WIRE.OUTPUT_INVALID");
    db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
}
