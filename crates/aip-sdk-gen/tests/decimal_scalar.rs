use serde_json::json;
use aip_definition::{load_str, Form};
use aip_read::id_wire::IdWire;
use aip_sdk_gen::contract_ts_with_wire;

const SOURCE: &str = include_str!("../../aip-definition/fixture/recruitment.aip");

#[test]
fn generated_sdk_uses_decimal_strings_in_fields_filters_and_both_id_wires() {
    let mut facts = load_str(SOURCE, Form::A).unwrap().execution;
    let resource = &mut facts["resources"]["Recruitment"];
    resource["fields"]["periodEnd"]["ty"] = json!("Decimal<5,2>");
    for wire in [IdWire::SafeNumber, IdWire::DecimalString] {
        let ts = contract_ts_with_wire(&facts, wire);
        assert!(ts.contains("periodEnd: string;"), "{ts}");
        assert!(ts.contains("filterFields: {\n      periodEnd: string;"), "typed filters should use decimal strings: {ts}");
        assert!(!ts.contains("unknown /* Decimal<5,2> */"));
        assert!(ts.contains(if wire == IdWire::SafeNumber { "Id<R extends string> = number" } else { "Id<R extends string> = string" }));
    }
}
