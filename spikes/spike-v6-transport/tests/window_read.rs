//! DATA-14: the existing /read handler serves declared windows with the row policy applied, for both identity wires.
use serde_json::json;
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect_with_url, id_wire::IdWire, plan::Caller, sqlgen};
use spike_v6_transport::handle;

const DEF: &str = "
resource Member { fields { id: Id } }
actor Member
resource Trade {
  fields { id: Id; owner: Member; market: Text; volume: Int; amount: Decimal(8,2) }
  rows read when owner = actor
  expose read {
    select id, market, volume, amount
    sort id
    window top = rank partition market order volume desc
    window run = sum amount partition market order volume desc rows unbounded preceding
    budget { rows 10; depth 1; deadline 2s; cost 1000; windowRows 20 }
  }
}
";

#[tokio::test]
async fn declared_window_runs_through_read_handler_with_existing_policy() {
    let schema = format!("aip_window_read_{}", std::process::id());
    sqlgen::set_schema(&schema);
    let facts = load_str(DEF, Form::A).unwrap().execution;
    let mut db = connect_with_url(aip_test_support::test_database_url!()).await.unwrap();
    for stmt in sqlgen::ddl(&facts).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|e| panic!("DDL {stmt}: {e}"));
    }
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES (1),(2);
         INSERT INTO {schema}.trade(id,owner_id,market,volume,amount) VALUES
           (1,1,'A',30,1.50),(2,1,'A',10,2.00),(3,1,'B',5,4.25),(4,2,'A',99,1000.00)"
    ))
    .await
    .unwrap();
    let caller = Caller { actor_id: Some(1), now: "2026-12-26T00:00:00Z".into() };
    let anonymous = Caller { actor_id: None, now: caller.now.clone() };
    for wire in [IdWire::SafeNumber, IdWire::DecimalString] {
        let body = json!({"query":{"read":"Trade","window":["top","run"],"select":["id"]}});
        let result = handle(&mut db, &facts, "/read", &body, &caller, wire).await;
        assert_eq!(result["ok"], true, "{result}");
        let id = |n: i64| if wire == IdWire::DecimalString { json!(n.to_string()) } else { json!(n) };
        assert_eq!(
            result["rows"],
            json!([
                {"id":id(1),"top":1,"run":"1.50"},
                {"id":id(2),"top":2,"run":"3.50"},
                {"id":id(3),"top":1,"run":"4.25"}
            ]),
            "{result}"
        );
        assert_eq!(handle(&mut db, &facts, "/read", &body, &anonymous, wire).await["rows"], json!([]));
        for bad in [
            json!({"read":"Trade","window":["top"],"partition":{"volume":10}}),
            json!({"read":"Trade","window":["median"]}),
            json!({"read":"Trade","window":["top"],"orderBy":"volume"}),
            json!({"read":"Trade","window":["top"],"filter":{"owner":2}}),
        ] {
            let result = handle(&mut db, &facts, "/read", &json!({"query":bad}), &caller, wire).await;
            assert_eq!(result["ok"], false, "{result}");
            assert!(result["code"].as_str().unwrap().starts_with("WIRE."), "{result}");
        }
    }
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
