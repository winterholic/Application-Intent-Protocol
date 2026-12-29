//! Structural upsert admission is shared by execution and offline authoring.
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v3_write::conflict::{parse_public_upsert, preflight_public_upsert};
use serde_json::{json, Value};

const SPEC: &str = include_str!("fixtures/upsert-preflight.aip");
const CASES: &str = include_str!("fixtures/upsert-preflight.json");

#[test]
fn public_upsert_structure_matches_declared_write_contract_in_all_id_modes() {
    let facts = load_str(SPEC, Form::A).expect("neutral upsert definition").execution;
    let cases: Vec<Value> = serde_json::from_str(CASES).unwrap();
    for wire in [IdWire::Legacy, IdWire::DecimalString, IdWire::SafeNumber] {
        for case in &cases {
            let mut request = case["request"].clone();
            if wire == IdWire::SafeNumber {
                request["values"]["owner"] = json!(1);
            }
            let expected = case["code"].as_str();
            let result = parse_public_upsert(&facts, &request)
                .and_then(|upsert| preflight_public_upsert(&facts, &upsert, wire));
            assert_eq!(result.err().map(|e| e.code), expected, "{wire:?}: {}", case["name"]);
        }
    }
}
