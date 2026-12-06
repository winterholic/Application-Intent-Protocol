//! Exercises the existing /read handler, including output encoding for both identity wires.
use serde_json::json;
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect_with_url, id_wire::IdWire, plan::Caller, sqlgen};
use spike_v6_transport::handle;

const DEF: &str = "
resource Member { fields { id: Id } }
actor Member
resource Sale {
  fields { id: Id; owner: Member; category: Text?; amount: Decimal(8,2) }
  rows read when owner = actor
  expose read { select id, category, amount; sort id; report category.value; reportSum amount; budget { rows 10; depth 1; deadline 2s; cost 100 } }
}
";

#[tokio::test]
async fn declared_report_runs_through_read_handler_with_existing_policy() {
    let schema = format!("aip_report_read_{}", std::process::id());
    sqlgen::set_schema(&schema);
    let facts = load_str(DEF, Form::A).unwrap().execution;
    let mut db = connect_with_url(aip_test_support::test_database_url!()).await.unwrap();
    for stmt in sqlgen::ddl(&facts).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|e| panic!("DDL {stmt}: {e}"));
    }
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES (1),(2);
         INSERT INTO {schema}.sale(id,owner_id,category,amount) VALUES (1,1,'books',2.00),(2,1,'books',10.00),(3,2,'hidden',999.00)"
    ))
    .await
    .unwrap();
    let caller = Caller { actor_id: Some(1), now: "2026-12-06T00:00:00Z".into() };
    let anonymous = Caller { actor_id: None, now: caller.now.clone() };
    for wire in [IdWire::SafeNumber, IdWire::DecimalString] {
        let body = json!({"query":{"read":"Sale","report":true,"order":"sumDesc"}});
        let result = handle(&mut db, &facts, "/read", &body, &caller, wire).await;
        assert_eq!(result["ok"], true, "{result}");
        assert_eq!(result["rows"], json!([{"group0":"books","count":2,"sum":"12.00"}]));
        let result = handle(&mut db, &facts, "/read", &body, &anonymous, wire).await;
        assert_eq!(result["rows"], json!([]), "{result}");
        let bad = json!({"query":{"read":"Sale","report":true,"dimensions":["owner"]}});
        assert_eq!(handle(&mut db, &facts, "/read", &bad, &caller, wire).await["code"], "WIRE.UNKNOWN_KEY");
    }
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
