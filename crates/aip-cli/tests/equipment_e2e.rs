//! Independent positive-path workflow using the PoC runtime and a real database.
#![cfg(feature = "poc-runtime")]

mod common;

use common::{ok, sql_one};
use serde_json::json;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inventory_inspection_is_atomic_and_idempotent() {
    let engine = common::setup_app("equipment", "aip_e2e_equipment").await;
    let operator = sql_one(&engine, "INSERT INTO \"operator\" (name,email) VALUES ('Fixture Inspector','inspector@example.test') RETURNING id")
        .await
        .as_str()
        .expect("fixture operator id")
        .to_string();

    let registration = json!({"serial": "GAUGE-14", "label": "Pressure gauge"});
    let item = ok(&engine, "RegisterEquipment", Some(&operator), registration.clone(), Some("register-gauge")).await;
    assert_eq!(item["inspection"], "DUE");
    let replay = ok(&engine, "RegisterEquipment", Some(&operator), registration, Some("register-gauge")).await;
    assert_eq!(replay["id"], item["id"]);
    assert_eq!(sql_one(&engine, "SELECT count(*) FROM equipment").await, json!(1));

    let id = item["id"].as_str().expect("equipment id");
    let examination = json!({"equipment": id, "equipmentVersion": 1, "note": "Pressure verified"});
    ok(&engine, "RecordInspection", Some(&operator), examination.clone(), Some("inspect-gauge")).await;
    ok(&engine, "RecordInspection", Some(&operator), examination, Some("inspect-gauge")).await;
    let records = ok(&engine, "RecentInspections", Some(&operator), json!({"equipment": id}), None).await;
    assert_eq!(records.as_array().expect("inspection history").len(), 1);
    assert_eq!(records[0]["note"], "Pressure verified");
    let inventory = ok(&engine, "EquipmentList", Some(&operator), json!({}), None).await;
    assert_eq!(inventory.as_array().expect("inventory").len(), 1);
    assert_eq!(inventory[0]["inspection"], "PASSED");
    assert_eq!(sql_one(&engine, "SELECT count(*) FROM checkpoint").await, json!(1));
}
