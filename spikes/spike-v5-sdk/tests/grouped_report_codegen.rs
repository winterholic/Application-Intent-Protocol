use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::{contract_fingerprint_with_all_extensions, contract_module_python, contract_ts_with_all_extensions};

const SOURCE: &str = "
resource Member { fields { id: Id } }
actor Member
resource Sale {
  fields { id: Id; category: Text?; occurred: Time; amount: Decimal(8,2) }
  rows read when true
  expose read { select id, category, occurred, amount; sort id; budget { rows 10; depth 1; deadline 2s; cost 100 } }
}
";

#[test]
fn report_codegen_is_opt_in_and_fingerprint_tracks_dimensions() {
    let old = load_str(SOURCE, Form::A).unwrap().execution;
    let source = SOURCE.replace("sort id;", "sort id; report category.value, occurred.month; reportSum amount;");
    let facts = load_str(&source, Form::A).unwrap().execution;
    let wire = IdWire::DecimalString;
    let ts = contract_ts_with_all_extensions(&facts, wire);
    assert!(ts.contains("group0: string | null;"), "{ts}");
    assert!(ts.contains("group1: string;"), "{ts}");
    assert!(ts.contains("sum: string;"), "{ts}");
    assert!(ts.contains(r#""sum":{"nullable":false,"type":"Decimal<38,2>"}"#), "{ts}");
    let py = contract_module_python(&facts, wire);
    assert!(py.contains("def report_sale("), "{py}");
    assert!(py.contains("validate_operation_output(row, fields, ID_WIRE)"), "{py}");
    assert!(!contract_ts_with_all_extensions(&old, wire).contains("    report:"));
    assert!(!contract_module_python(&old, wire).contains("def report_sale("));
    let day = load_str(&source.replace("occurred.month", "occurred.day"), Form::A).unwrap().execution;
    assert_ne!(contract_fingerprint_with_all_extensions(&facts, wire), contract_fingerprint_with_all_extensions(&day, wire));
}
