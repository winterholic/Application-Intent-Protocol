//! Additive aggregate contracts: value visibility, nullable grouped results, and exact decimal wire values.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::plan::{plan_read, Caller};
use spike_v2_read::{connect, execute, sqlgen};

const DEF: &str = "
resource Member { fields { id: Id } }
actor Member
access byOrder = totalOfVisible(Order)
access allowed(a: Member) = true
resource Buyer {
  fields { id: Id; owner: Member }
  rows read when owner = actor
}
resource Order {
  fields { id: Id }
  rows read when true
  expose read { select id, uniquePrice, uniqueBuyer, mean, cheapest, highest, publicCount; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
  aggregate uniquePrice: Int { source Item; sourceAccess byOrder; groupKey order; callerFilter none; rowOutput none; release countDistinct(price) }
  aggregate uniqueBuyer: Int { source Item; sourceAccess byOrder; groupKey order; callerFilter none; rowOutput none; release countDistinct(buyer) }
  aggregate mean: Decimal(6,2)? { source Item; sourceAccess byOrder; groupKey order; callerFilter none; rowOutput none; release avg(price) }
  aggregate cheapest: Decimal(5,2)? { source Item; sourceAccess byOrder; groupKey order; callerFilter none; rowOutput none; release min(price) }
  aggregate highest: Decimal(5,2)? { source Item; sourceAccess byOrder; groupKey order; callerFilter none; rowOutput none; release max(price) }
  aggregate publicCount: Int { source Item; sourceAccess byOrder; groupKey order; callerFilter none; rowOutput none; release count public }
  aggregate allDistinct: Int { source Item; sourceAccess allowed(actor); callerFilter none; rowOutput none; release countDistinct(price) }
  expose aggregate allDistinct
}
resource Item {
  fields { id: Id; order: Order; seller: Member; buyer: Buyer?; price: Decimal(5,2)?; secret: Int }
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
fn new_measures_validate_output_and_hidden_fields() {
    sqlgen::set_schema(&format!("aip_v2_extended_{}", std::process::id()));
    let cases = [
        ("countDistinct(price)", "countDistinct(secret)", "DEF.POLICY_FIELD_NOT_AGGREGATABLE"),
        ("uniquePrice: Int", "uniquePrice: Int?", "DEF.TYPE_MISMATCH"),
        ("mean: Decimal(6,2)?", "mean: Decimal(6,2)", "DEF.TYPE_MISMATCH"),
        ("mean: Decimal(6,2)?", "mean: Int?", "DEF.TYPE_MISMATCH"),
        ("cheapest: Decimal(5,2)?", "cheapest: Decimal(5,1)?", "DEF.TYPE_MISMATCH"),
        ("highest: Decimal(5,2)?", "highest: Decimal(4,2)?", "DEF.TYPE_MISMATCH"),
        ("highest: Decimal(5,2)?", "highest: Decimal(5,2)", "DEF.TYPE_MISMATCH"),
        ("allDistinct: Int", "allDistinct: Decimal(6,2)?", "DEF.TYPE_MISMATCH"),
    ];
    for (old, new, code) in cases {
        assert!(load(&DEF.replacen(old, new, 1)).unwrap_err().contains(code), "{new}");
    }
    // Standalone nullable extrema would conflate an empty population and a denied guard.
    // The existing groupKey-only contract must reject them rather than silently expose either.
    for measure in ["min", "max"] {
        let standalone = DEF.replace("allDistinct: Int", "allDistinct: Decimal(5,2)?").replace(
            "rowOutput none; release countDistinct(price) }\n  expose aggregate allDistinct",
            &format!("rowOutput none; release {measure}(price) }}\n  expose aggregate allDistinct"),
        );
        assert!(load(&standalone).is_err(), "standalone {measure} must remain unsupported");
    }
    let f = load(DEF).unwrap();
    let request = json!({"read":"Order","select":["id","mean","uniqueBuyer","uniquePrice"],"sort":[{"field":"id"}]});
    let plan = plan_read(&f, &request, &caller(Some(1))).unwrap();
    assert!(plan.sql.contains("count(DISTINCT"));
    assert!(plan.sql.contains("round(avg("));
    assert!(plan.deps.iter().any(|d| d == "Buyer"));
    let standalone = json!({"aggregate":"Order.allDistinct"});
    for dialect in [sqlgen::Dialect::Postgres, sqlgen::Dialect::MySql] {
        let plan =
            spike_v2_read::plan::plan_read_in(dialect, &f, &standalone, &caller(Some(1)), spike_v2_read::id_wire::IdWire::DecimalString).unwrap();
        assert!(plan.deps.iter().any(|d| d == "Item"), "standalone totals must invalidate on Item writes");
        for invalid in [Value::Null, json!([]), json!("{}"), json!(1)] {
            let query = json!({"aggregate":"Order.allDistinct","input":invalid});
            assert_eq!(
                spike_v2_read::plan::plan_read_in(dialect, &f, &query, &caller(Some(1)), spike_v2_read::id_wire::IdWire::DecimalString)
                    .err()
                    .unwrap()
                    .code,
                "WIRE.BAD_VALUE"
            );
        }
    }
}

#[tokio::test]
async fn extended_measures_match_postgres_and_preserve_visibility() {
    sqlgen::set_schema(&format!("aip_v2_extended_{}", std::process::id()));
    let f = load(DEF).unwrap();
    let mut db = connect().await;
    for stmt in sqlgen::ddl(&f).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|e| panic!("DDL {stmt}: {e}"));
    }
    let s = sqlgen::schema();
    db.batch_execute(&format!(
        "INSERT INTO {s}.member(id) VALUES (1),(2);
         INSERT INTO {s}.buyer(id,owner_id) VALUES (1,1),(2,2);
         INSERT INTO {s}.order(id) VALUES (1),(2);
         INSERT INTO {s}.item(id,order_id,seller_id,buyer_id,price,secret) VALUES
         (1,1,1,1,1.00,0),(2,1,1,1,1.00,0),(3,1,1,2,2.00,0),(4,1,1,NULL,NULL,0),(5,1,2,2,99.00,0)"
    ))
    .await
    .unwrap();
    let request =
        json!({"read":"Order","select":["id","uniquePrice","uniqueBuyer","mean","cheapest","highest","publicCount"],"sort":[{"field":"id"}]});
    let plan = plan_read(&f, &request, &caller(Some(1))).unwrap();
    let rows = execute(&mut db, &plan).await.unwrap();
    assert_eq!(rows[0]["uniquePrice"], json!(2));
    assert_eq!(rows[0]["uniqueBuyer"], json!(1));
    assert_eq!(rows[0]["mean"], json!("1.33"));
    assert_eq!(rows[0]["cheapest"], json!("1.00"));
    assert_eq!(rows[0]["highest"], json!("2.00"));
    assert_eq!(rows[0]["publicCount"], json!(5));
    assert_eq!(rows[1]["uniquePrice"], json!(0));
    assert_eq!(rows[1]["mean"], Value::Null);
    assert_eq!(rows[1]["cheapest"], Value::Null);
    assert_eq!(rows[1]["highest"], Value::Null);
    let anonymous = execute(&mut db, &plan_read(&f, &request, &caller(None)).unwrap()).await.unwrap();
    assert_eq!(anonymous[0]["uniquePrice"], json!(0));
    assert_eq!(anonymous[0]["uniqueBuyer"], json!(0));
    assert_eq!(anonymous[0]["mean"], Value::Null);
    assert_eq!(anonymous[0]["publicCount"], json!(5));
    let standalone = plan_read(&f, &json!({"aggregate":"Order.allDistinct","input":{}}), &caller(Some(1))).unwrap();
    assert_eq!(execute(&mut db, &standalone).await.unwrap()[0], json!(2));
    // Compare the wire result with independent PostgreSQL numeric aggregates, including
    // negative half rounding, an all-NULL population, and an empty population.
    db.batch_execute(&format!(
        "INSERT INTO {s}.order(id) VALUES (3),(4);
         INSERT INTO {s}.item(id,order_id,seller_id,buyer_id,price,secret) VALUES
         (6,3,1,NULL,-1.00,0),(7,3,1,NULL,-1.01,0),(8,3,2,NULL,99.00,0),
         (9,4,1,NULL,NULL,0),(10,4,2,NULL,99.00,0)"
    ))
    .await
    .unwrap();
    let rows = execute(&mut db, &plan).await.unwrap();
    assert_eq!(rows[2]["mean"], json!("-1.01"));
    assert_eq!(rows[3]["mean"], Value::Null);
    let oracle = db
        .query(
            &format!(
                "SELECT o.id, round(avg(i.price),2)::text, min(i.price)::text, max(i.price)::text
                 FROM {s}.order o LEFT JOIN {s}.item i ON i.order_id=o.id AND i.seller_id=1
                 GROUP BY o.id ORDER BY o.id"
            ),
            &[],
        )
        .await
        .unwrap();
    assert_eq!(rows.len(), oracle.len());
    for (row, expected) in rows.iter().zip(oracle) {
        assert_eq!(row["id"], json!(expected.get::<_, i64>(0)));
        assert_eq!(row["mean"], json!(expected.get::<_, Option<String>>(1)));
        assert_eq!(row["cheapest"], json!(expected.get::<_, Option<String>>(2)));
        assert_eq!(row["highest"], json!(expected.get::<_, Option<String>>(3)));
    }
    // Decimal extrema at the declared precision boundary retain both signs and scale.
    db.batch_execute(&format!(
        "INSERT INTO {s}.item(id,order_id,seller_id,buyer_id,price,secret) VALUES
         (11,3,1,NULL,-999.99,0),(12,3,1,NULL,999.99,0)"
    ))
    .await
    .unwrap();
    let extrema = json!({"read":"Order","select":["id","cheapest","highest"],"sort":[{"field":"id"}]});
    let rows = execute(&mut db, &plan_read(&f, &extrema, &caller(Some(1))).unwrap()).await.unwrap();
    assert_eq!(rows[2]["cheapest"], json!("-999.99"));
    assert_eq!(rows[2]["highest"], json!("999.99"));
    assert_eq!(rows[3]["cheapest"], Value::Null);
    assert_eq!(rows[3]["highest"], Value::Null);
    let tight = load(&DEF.replace("mean: Decimal(6,2)?", "mean: Decimal(2,2)?")).unwrap();
    let tight_plan = plan_read(&tight, &json!({"read":"Order","select":["id","mean"]}), &caller(Some(1))).unwrap();
    assert_eq!(execute(&mut db, &tight_plan).await.unwrap_err().code, "WIRE.OUTPUT_INVALID");
    db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
}
