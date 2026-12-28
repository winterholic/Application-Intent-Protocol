//! The same declared business ranges apply to aggregate inputs as to other typed inputs.
use aip_definition::{load_str, Form};
use aip_read::id_wire::IdWire;
use aip_read::plan::{plan_read_in, Caller};
use aip_read::sqlgen::{self, Dialect};
use aip_read::{connect_with_url, execute};
use serde_json::{json, Value};
use std::sync::Once;

const DB: &str = aip_test_support::test_database_url!();
const SOURCE: &str = r#"
resource Technician { fields { id: Id } }
actor Technician
access catalogRead(who: Technician) = true
resource Lot {
  fields { id: Id; category: Text; units: Int }
  rows read when true
  aggregate countByCapacity: Int {
    input { ceiling: Int(2..8); category: Text(3..6) }
    source Lot
    sourceAccess catalogRead(actor)
    where units <= input.ceiling and category = input.category
    callerFilter none
    rowOutput none
    release count
  }
  expose aggregate countByCapacity
}
"#;
static SCHEMA: Once = Once::new();

fn facts() -> Value {
    SCHEMA.call_once(|| sqlgen::set_schema(&format!("aip_ordinary_aggregate_input_{}", std::process::id())));
    load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution
}

fn caller() -> Caller {
    Caller { actor_id: Some(1), now: "2026-12-28T00:00:00Z".into() }
}

fn request(ceiling: i64, category: &str) -> Value {
    json!({"aggregate":"Lot.countByCapacity","input":{"ceiling":ceiling,"category":category}})
}

#[test]
fn aggregate_inputs_enforce_declared_numeric_and_text_ranges_in_both_dialects() {
    let facts = facts();
    assert_eq!(
        facts["resources"]["Lot"]["aggregates"]["countByCapacity"]["input"],
        json!([["ceiling", "Int", [2, 8]], ["category", "Text", [3, 6]]])
    );
    for dialect in [Dialect::Postgres, Dialect::MySql] {
        for (ceiling, category) in [(2, "차량A"), (8, "copper"), (5, "steel")] {
            assert!(plan_read_in(dialect, &facts, &request(ceiling, category), &caller(), IdWire::Legacy).is_ok());
        }
        for (ceiling, category) in [(1, "steel"), (9, "steel"), (5, "ab"), (5, "copperx"), (5, "차량")] {
            let result = plan_read_in(dialect, &facts, &request(ceiling, category), &caller(), IdWire::Legacy);
            assert_eq!(result.err().map(|error| error.code), Some("WIRE.BAD_VALUE"), "declared range: {ceiling}, {category}, {dialect:?}");
        }
    }
}

#[tokio::test]
async fn valid_aggregate_thresholds_keep_business_results() {
    let facts = facts();
    let schema = sqlgen::schema();
    let mut db = connect_with_url(DB).await.unwrap();
    for statement in sqlgen::create_ddl_in(schema, &facts).unwrap() {
        db.batch_execute(&statement).await.unwrap_or_else(|error| panic!("{statement}: {error}"));
    }
    db.batch_execute(&format!(
        "INSERT INTO {schema}.technician(id) VALUES (1);
         INSERT INTO {schema}.lot(id,category,units) VALUES
           (1,'steel',2),(2,'steel',5),(3,'steel',8),(4,'steel',10),
           (5,'copper',4),(6,'차량A',3),(7,'차량A',7)"
    ))
    .await
    .unwrap();
    let rows = [("steel", 2), ("steel", 5), ("steel", 8), ("steel", 10), ("copper", 4), ("차량A", 3), ("차량A", 7)];
    for category in ["steel", "copper", "차량A", "glass"] {
        for ceiling in [2, 5, 8] {
            let expected = rows.iter().filter(|(name, units)| *name == category && *units <= ceiling).count();
            let plan = plan_read_in(Dialect::Postgres, &facts, &request(ceiling, category), &caller(), IdWire::Legacy).unwrap();
            assert_eq!(execute(&mut db, &plan).await.unwrap(), vec![json!(expected)]);
        }
    }
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
