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

#[test]
fn generated_python_groups_preserve_signed_stored_int_without_widening_count() {
    let source = SOURCE
        .replace("category: Text?;", "category: Int?; band: Int(-10..10);")
        .replace("id, category, occurred, amount;", "id, category, band, occurred, amount;")
        .replace("sort id;", "sort id; report category.value, band.value, occurred.month; reportSum amount;");
    let facts = load_str(&source, Form::A).unwrap().execution;
    let script = r#"
import sys
sys.path.insert(0, sys.argv[1])
from aip_sdk import AipError, validate_operation_output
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
rows = [dict(group0=v, group1=band, group2='2026-12-01',count=1,sum='2.00')
        for v,band in [(-9223372036854775808,-10),(-9007199254740992,0),
                       (0,1),(9007199254740992,2),(9223372036854775807,10),(None,0)]]
stub = Stub(rows)
assert report(stub, limit=6) == rows
assert stub.calls == [dict(read='Sale', report=True, limit=6)]
assert report(Stub([dict(rows[0], group2='0001-12-01 BC')]))[0]['group2'] == '0001-12-01 BC'
for field, values in [
    ('group0',[-9223372036854775809,9223372036854775808,False,'1',1.0]),
    ('group1',[-11,11,None,False,'1',1.0]),
    ('group2',['0001-12-31 BC','10000-01-02']),
    ('count',[None,False,0,9007199254740992,'1',1.0]),
    ('sum',[2,None,'1.001']),
]:
    for value in values:
        try: report(Stub([dict(rows[2], **{field:value})]))
        except AipError as e: assert e.code == 'CLIENT.PROTOCOL_ERROR', (field,value,e.code)
        else: raise AssertionError((field,value))
for value in [-9007199254740992,9007199254740992]:
    try: validate_operation_output({'count':value},{'count':{'type':'Int','nullable':False}},scope['ID_WIRE'])
    except AipError as e: assert e.code == 'CLIENT.PROTOCOL_ERROR'
    else: raise AssertionError('operation Int domain widened')
"#;
    for wire in [IdWire::DecimalString, IdWire::SafeNumber] {
        let generated = contract_module_python(&facts, wire);
        let mut child = Command::new("python3")
            .args(["-c", script, concat!(env!("CARGO_MANIFEST_DIR"), "/../../product/python")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(generated.as_bytes()).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success(), "{wire:?}: {}", String::from_utf8_lossy(&result.stderr));
        assert!(generated.contains(r#"storedInt"#), "{generated}");
    }
}

#[test]
fn generated_python_direct_text_report_keeps_stored_unicode_range_without_time_or_int_group() {
    let source =
        SOURCE.replace("category: Text?;", "category: Text(1..2)?;").replace("sort id;", "sort id; report category.value; reportSum amount;");
    let facts = load_str(&source, Form::A).unwrap().execution;
    let script = r#"
import sys
sys.path.insert(0, sys.argv[1])
from aip_sdk import AipError
scope = {}
exec(sys.stdin.read(), scope)
report = scope['report_sale']
class Stub:
    def __init__(self, rows): self.rows = rows
    def read(self, query): return self.rows
valid={"group0":"가😀","count":1,"sum":"2.00"}
for label in ["가😀", "😀", "가", "a", None]:
    row=dict(valid,group0=label)
    assert report(Stub([row]))==[row]
for label in ["", "가😀a", "abc", 1, False]:
    try: report(Stub([dict(valid,group0=label)]))
    except AipError as e: assert e.code=="CLIENT.PROTOCOL_ERROR",e.code
    else: raise AssertionError(("accepted",label))
for count in (0,False,9007199254740992):
    try: report(Stub([dict(valid,count=count)]))
    except AipError as e: assert e.code=="CLIENT.PROTOCOL_ERROR"
    else: raise AssertionError(("accepted",count))
"#;
    for wire in [IdWire::DecimalString, IdWire::SafeNumber] {
        let generated = contract_module_python(&facts, wire);
        let mut child = Command::new("python3")
            .args(["-c", script, concat!(env!("CARGO_MANIFEST_DIR"), "/../../product/python")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(generated.as_bytes()).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success(), "{wire:?}: {}", String::from_utf8_lossy(&result.stderr));
        assert!(!generated.contains("_validate_report_output"), "{generated}");
    }
}
