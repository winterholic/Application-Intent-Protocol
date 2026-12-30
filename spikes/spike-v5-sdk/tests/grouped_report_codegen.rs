use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::{contract_fingerprint_with_all_extensions, contract_module_python, contract_ts_with_all_extensions};
use std::io::Write;
use std::process::{Command, Stdio};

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
    assert!(py.contains(r#"_validate_report_output(row, fields, ID_WIRE, _json.loads("{\"group1\":\"month\"}"))"#), "{py}");
    let date = load_str(&source.replace("occurred: Time;", "occurred: Date;"), Form::A).unwrap().execution;
    let date_py = contract_module_python(&date, wire);
    assert!(date_py.contains("validate_operation_output(row, fields, ID_WIRE)"), "{date_py}");
    assert!(!date_py.contains("_validate_report_output"), "{date_py}");
    assert!(!contract_ts_with_all_extensions(&old, wire).contains("    report:"));
    assert!(!contract_module_python(&old, wire).contains("def report_sale("));
    let day = load_str(&source.replace("occurred.month", "occurred.day"), Form::A).unwrap().execution;
    assert_ne!(contract_fingerprint_with_all_extensions(&facts, wire), contract_fingerprint_with_all_extensions(&day, wire));
}

#[test]
fn generated_python_report_rejects_invalid_rows_and_options() {
    let source = SOURCE.replace("sort id;", "sort id; report category.value, occurred.month; reportSum amount;");
    let facts = load_str(&source, Form::A).unwrap().execution;
    let generated = contract_module_python(&facts, IdWire::DecimalString);
    let script = r#"
import sys
sys.path.insert(0, sys.argv[1])
from aip_sdk import AipError
scope = {}
exec(sys.stdin.read(), scope)
report = scope['report_sale']
class Stub:
    def __init__(self, rows):
        self.rows = rows
        self.calls = []
    def read(self, query):
        self.calls.append(query)
        return self.rows
valid = dict(group0=None, group1='2026-12-01', count=2, sum='9007199254740993.10')
stub = Stub([valid])
assert report(stub, limit=1, min_count=2, order='sumDesc') == [valid]
assert stub.calls == [dict(read='Sale', report=True, limit=1, minCount=2, order='sumDesc')]
assert report(Stub([])) == []
for value in ['10000-01-01', '0001-12-01 BC']:
    assert report(Stub([dict(valid, group1=value)])) == [dict(valid, group1=value)]
for bad in [[dict(valid, sum=1)], [dict(valid, count=True)], [dict(valid, count=1)],
            [dict(valid, group1='2026-02-30')], [dict(valid, group1='0001-12-25 BC')],
            [dict(valid, group1='0001-12-31 BC')], [dict(valid, group1='10000-01-02')],
            [dict(valid, group1='10001-01-01')], [dict(valid, extra=0)], [valid, valid],
            [{k:v for k,v in valid.items() if k != 'sum'}]]:
    try:
        report(Stub(bad), limit=1, min_count=2)
    except AipError as error:
        assert error.code == 'CLIENT.PROTOCOL_ERROR', error.code
    else:
        raise AssertionError('invalid report row accepted')
for options in [dict(limit=True), dict(limit=11), dict(min_count=0), dict(order='rawSql')]:
    stub = Stub([])
    try:
        report(stub, **options)
    except AipError as error:
        assert error.code == 'WIRE.BAD_VALUE', error.code
        assert stub.calls == []
    else:
        raise AssertionError('invalid report options accepted')
"#;
    let mut child = Command::new("python3")
        .args(["-c", script, concat!(env!("CARGO_MANIFEST_DIR"), "/../../product/python")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(generated.as_bytes()).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}
