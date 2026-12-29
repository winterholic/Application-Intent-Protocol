//! Offline upsert explanation must perform the same structural checks as the write path.
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v6_transport::public_write_preflight;
use serde_json::{json, Value};

const SPEC: &str = include_str!("../../spike-v3-write/tests/fixtures/upsert-preflight.aip");
const CASES: &str = include_str!("../../spike-v3-write/tests/fixtures/upsert-preflight.json");

#[test]
fn upsert_preflight_refuses_invalid_supplied_values_without_db_or_auth_claims() {
    let facts = load_str(SPEC, Form::A).expect("neutral upsert definition").execution;
    let cases: Vec<Value> = serde_json::from_str(CASES).unwrap();
    let expected_summary = json!({
        "kind":"upsert","key":["owner","serial"],"onConflict":"revise","targetRowUpperBound":1,
        "isolation":"serializable","writeDeadlineMs":spike_v3_write::WRITE_DEADLINE_MS,
        "cacheInvalidationTags":["Calibration"],"effectsObserved":false
    });
    let mut mismatches = Vec::new();
    for wire in [IdWire::Legacy, IdWire::DecimalString, IdWire::SafeNumber] {
        for case in &cases {
            let mut request = case["request"].clone();
            if wire == IdWire::SafeNumber {
                request["values"]["owner"] = json!(1);
            }
            let expected = case["code"].as_str();
            match public_write_preflight(&facts, &request, wire) {
                Ok(summary) if expected.is_none() => assert_eq!(summary, expected_summary, "{wire:?}: {}", case["name"]),
                Err(error) if expected == Some(error.code) => {},
                Ok(_) => mismatches.push(format!("{wire:?}: {} unexpectedly accepted", case["name"])),
                Err(error) => mismatches.push(format!("{wire:?}: {}: {}", case["name"], error.code)),
            }
        }
    }
    assert!(mismatches.is_empty(), "{mismatches:?}");
}
