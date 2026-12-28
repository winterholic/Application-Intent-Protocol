//! Ordinary compose item copying keeps the target's declared quantity and label ranges.
use aip_definition::{load_str, Form};
use aip_read::{connect_with_url, id_wire::IdWire, plan::Caller, sqlgen};
use aip_write::{compose, compose_plan, Knobs};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

const DB: &str = aip_test_support::test_database_url!();
const SOURCE: &str = r#"
resource Packer { fields { id: Id } }
actor Packer
resource StockBatch {
  fields { id: Id; label: Text; quantity: Int; staged: Bool }
  rows read when true
  transition stage { allow actor != null; from staged = false; to staged = true }
  expose apply stage { target id; bulk maxRows 2 }
  expose compose { bulk maxRows 2; transitions stage; create PackingLabel from label, quantity }
}
resource PackingLabel {
  fields { id: Id; label: Text(3..6); quantity: Int(1..10) }
  rows read when true
  expose create { allow actor != null; fields label, quantity }
}
"#;

fn caller() -> Caller {
    Caller { actor_id: Some(1), now: "2026-12-28T00:00:00Z".into() }
}

fn request(ids: &[&str]) -> Value {
    json!({"compose":"StockBatch","targets":{"ids":ids},"steps":[
         {"transition":"stage"},
         {"create":"PackingLabel","values":{"label":{"item":"label"},"quantity":{"item":"quantity"}}}
    ]})
}

#[tokio::test]
async fn copied_stock_values_use_the_destination_range_and_rollback_atomically() {
    let schema = format!("aip_ordinary_compose_ranges_{}_{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos());
    sqlgen::set_schema(&schema);
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let mut db = connect_with_url(DB).await.unwrap();
    for statement in sqlgen::create_ddl_in(&schema, &facts).unwrap() {
        db.batch_execute(&statement).await.unwrap_or_else(|error| panic!("{statement}: {error}"));
    }
    db.batch_execute(&format!(
        "INSERT INTO {schema}.packer(id) VALUES (1);
         INSERT INTO {schema}.stock_batch(id,label,quantity,staged) VALUES
          (1,'차량A',1,false),(2,'copper',10,false),(3,'steel',11,false),
          (4,'ab',5,false),(5,'glass',5,false),(6,'copperx',5,false)"
    ))
    .await
    .unwrap();
    let caller = caller();
    let knobs = Knobs::default();

    // Same declared ranges already constrain ordinary constant values in the composer.
    let mut constant = request(&["1"]);
    constant["steps"][1]["values"]["quantity"] = json!({"const":11});
    assert_eq!(compose_plan(&facts, &constant, IdWire::Legacy).err().map(|error| error.code), Some("WIRE.BAD_VALUE"));
    constant["steps"][1]["values"]["quantity"] = json!({"const":10});
    assert!(compose_plan(&facts, &constant, IdWire::Legacy).is_ok());

    // Exact endpoints, including Unicode character counting, are accepted.
    let result = compose(&mut db, &facts, &request(&["1", "2"]), &caller, &knobs).await.unwrap();
    assert_eq!(result.created, 2);
    let actual = db
        .query(&format!("SELECT label,quantity FROM {schema}.packing_label ORDER BY label"), &[])
        .await
        .unwrap()
        .iter()
        .map(|r| (r.get::<_, String>(0), r.get::<_, i64>(1)))
        .collect::<Vec<_>>();
    let mut expected = vec![("copper".to_string(), 10), ("차량A".to_string(), 1)];
    expected.sort();
    let mut actual = actual;
    actual.sort();
    assert_eq!(actual, expected);

    // A broad source field may hold an ordinary value outside the new label contract.
    // Failed item copying must leave no labels or staged source state from that transaction.
    // Include one otherwise valid item in a rejected multi-item batch.
    for ids in [&["3"][..], &["4"][..], &["6"][..], &["5", "6"][..]] {
        let err = compose(&mut db, &facts, &request(ids), &caller, &knobs).await.expect_err("target range must be enforced");
        assert_eq!(err.code, "WIRE.BAD_VALUE");
        let n: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.packing_label"), &[]).await.unwrap().get(0);
        assert_eq!(n, 2);
        let stages: Vec<_> = db
            .query(&format!("SELECT staged FROM {schema}.stock_batch ORDER BY id"), &[])
            .await
            .unwrap()
            .iter()
            .map(|r| r.get::<_, bool>(0))
            .collect();
        assert_eq!(stages, [true, true, false, false, false, false]);
    }
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
