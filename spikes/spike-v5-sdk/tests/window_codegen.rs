//! DATA-14: generated TypeScript and Python bindings carry the declared window shapes, and only for definitions that declare them.
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::{contract_fingerprint_with_all_extensions, contract_module_python, contract_ts_with_all_extensions};
use std::io::Write;
use std::process::{Command, Stdio};

const SOURCE: &str = "
resource Member { fields { id: Id } }
actor Member
resource Trade {
  fields { id: Id; market: Text; symbol: Text; day: Date; volume: Int; price: Decimal(10,2)? }
  rows read when true
  expose read {
    select id, market, symbol, day, volume, price
    sort id
    window top = rank partition market order volume desc
    window run = sum volume partition symbol order day rows unbounded preceding
    window avg3 = avg price partition symbol order day rows 2 preceding
    budget { rows 10; depth 1; deadline 2s; cost 1000; windowRows 100 }
  }
}
resource Plain { fields { id: Id; n: Int } rows read when true expose read { select id, n; sort id; budget { rows 10; depth 1; deadline 2s; cost 100 } } }
";

fn plain() -> String {
    SOURCE.lines().filter(|l| !l.trim_start().starts_with("window ")).collect::<Vec<_>>().join("\n").replace("; windowRows 100", "")
}

#[test]
fn window_codegen_is_opt_in_and_fingerprint_tracks_declarations() {
    let old = load_str(&plain(), Form::A).unwrap().execution;
    let facts = load_str(SOURCE, Form::A).unwrap().execution;
    let wire = IdWire::DecimalString;
    let ts = contract_ts_with_all_extensions(&facts, wire);
    assert!(ts.contains("    window: {\n      fields: {"), "{ts}");
    assert!(ts.contains("        top: number;") && ts.contains("        run: string;") && ts.contains("        avg3: string | null;"), "{ts}");
    assert!(ts.contains("        market: string;") && ts.contains("        symbol: string;"), "{ts}");
    assert!(ts.contains("ranking: \"top\";"), "{ts}");
    assert!(ts.contains(r#""avg3":{"partition":["symbol"],"ranking":false,"type":{"nullable":true,"type":"Decimal<38,6>"}}"#), "{ts}");
    assert!(ts.contains(r#""run":{"partition":["symbol"],"ranking":false,"type":{"nullable":false,"type":"Decimal<38,0>"}}"#), "{ts}");
    assert!(!contract_ts_with_all_extensions(&old, wire).contains("    window:"));
    let py = contract_module_python(&facts, wire);
    assert!(py.contains("def window_trade(") && py.contains("TradeWindowRow = TypedDict("), "{py}");
    assert!(py.contains("_validate_window_output(row, fields, ID_WIRE, select)"));
    assert!(!contract_module_python(&old, wire).contains("def window_"));
    let changed = load_str(&SOURCE.replace("rows 2 preceding", "rows 3 preceding"), Form::A).unwrap().execution;
    // The frame is server-owned but changes the numbers a caller receives, so the fingerprint tracks it.
    assert_ne!(contract_fingerprint_with_all_extensions(&facts, wire), contract_fingerprint_with_all_extensions(&changed, wire));
    let renamed = load_str(&SOURCE.replace("avg3", "avg9"), Form::A).unwrap().execution;
    assert_ne!(contract_fingerprint_with_all_extensions(&facts, wire), contract_fingerprint_with_all_extensions(&renamed, wire));
    assert_ne!(contract_fingerprint_with_all_extensions(&old, wire), contract_fingerprint_with_all_extensions(&facts, wire));
}

#[test]
fn generated_python_window_helper_validates_options_and_rows() {
    let facts = load_str(SOURCE, Form::A).unwrap().execution;
    let generated = contract_module_python(&facts, IdWire::DecimalString);
    let script = r#"
import sys
sys.path.insert(0, sys.argv[1])
from aip_sdk import AipError
scope = {}
exec(sys.stdin.read(), scope)
window = scope['window_trade']
class Stub:
    def __init__(self, rows):
        self.rows = rows
        self.calls = []
    def read(self, query):
        self.calls.append(query)
        return self.rows
valid = dict(id='1', market='A', top=1, run='400', avg3=None)
stub = Stub([valid])
assert window(stub, window=['top', 'run', 'avg3'], select=['id', 'market'], rank_at_most={'top': 2}, limit=3) == [valid]
assert stub.calls == [dict(read='Trade', window=['top', 'run', 'avg3'], select=['id', 'market'], rankAtMost={'top': 2}, limit=3)]
stub = Stub([])
assert window(stub, window=['run'], partition={'symbol': 's1'}) == []
assert stub.calls == [dict(read='Trade', window=['run'], select=[], partition={'symbol': 's1'})]
for bad in [[dict(valid, run=400)], [dict(valid, top='1')], [dict(valid, extra=1)], [{k: v for k, v in valid.items() if k != 'top'}],
            [dict(valid, avg3='1,5')], [valid, valid, valid, valid]]:
    try:
        window(Stub(bad), window=['top', 'run', 'avg3'], select=['id', 'market'], limit=3)
    except AipError as error:
        assert error.code == 'CLIENT.PROTOCOL_ERROR', error.code
    else:
        raise AssertionError('invalid window row accepted')
for options in [dict(window=[]), dict(window=['nope']), dict(window=['top', 'top']), dict(window='top'),
                dict(window=['top'], select=['secret']), dict(window=['top'], select=['id', 'id']),
                dict(window=['top'], limit=0), dict(window=['top'], limit=11), dict(window=['top'], limit=True),
                dict(window=['top'], partition={'symbol': 's1'}), dict(window=['top'], partition={'volume': 1}),
                dict(window=['top', 'run'], partition={'market': 'A'}),
                dict(window=['run'], rank_at_most={'run': 1}), dict(window=['top'], rank_at_most={'top': 0}),
                dict(window=['top'], rank_at_most={'top': 1001}), dict(window=['top'], rank_at_most={'run': 1}),
                dict(window=['top', 'run', 'avg3', 'top'])]:
    stub = Stub([])
    try:
        window(stub, **options)
    except AipError as error:
        assert error.code == 'WIRE.BAD_VALUE', (options, error.code)
        assert stub.calls == []
    else:
        raise AssertionError(('invalid window options accepted', options))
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

fn tsc_path() -> String {
    let local = concat!(env!("CARGO_MANIFEST_DIR"), "/../spike-0-ts/node_modules/.bin/tsc");
    if std::path::Path::new(local).exists() {
        return local.to_string();
    }
    std::env::var("AIP_TSC").unwrap_or_else(|_| panic!("tsc is missing: run npm ci in spikes/spike-0-ts or set AIP_TSC"))
}

fn tsc(dir: &std::path::Path, file: &str) -> (bool, String) {
    let out = Command::new(tsc_path())
        .current_dir(dir)
        .args([
            "--noEmit",
            "--strict",
            "--target",
            "esnext",
            "--module",
            "nodenext",
            "--moduleResolution",
            "nodenext",
            "--allowImportingTsExtensions",
            "--skipLibCheck",
            file,
        ])
        .output()
        .expect("run tsc");
    (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string())
}

#[test]
fn generated_typescript_contract_types_window_requests_and_rows() {
    let generic = concat!(env!("CARGO_MANIFEST_DIR"), "/sdk/generic.ts");
    let facts = load_str(SOURCE, Form::A).unwrap().execution;
    let dir = std::env::temp_dir().join(format!("aip-window-codegen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("contract.ts"), spike_v5_sdk::contract_module_with_wire(&facts, generic, IdWire::DecimalString)).unwrap();
    let header = format!(
        "import type {{ WindowOptions, WindowRow, WindowRoot, WindowName, WindowField }} from {generic:?};\nimport type {{ Contract }} from \"./contract.ts\";\nexport type Roots = WindowRoot<Contract>;\ntype O<W extends \"top\" | \"run\" | \"avg3\", S extends \"id\" | \"market\" | \"symbol\" | \"day\" | \"volume\" | \"price\" = never> = WindowOptions<Contract, \"Trade\", W, S>;\n"
    );
    std::fs::write(
        dir.join("ok.ts"),
        format!(
            "{header}
const a: O<\"top\" | \"run\", \"id\"> = {{ window: [\"top\", \"run\"], select: [\"id\"], partition: {{}}, rankAtMost: {{ top: 2 }}, limit: 3 }};
const b: O<\"run\"> = {{ window: [\"run\"], partition: {{ symbol: \"s1\" }} }};
type Row = WindowRow<Contract, \"Trade\", \"top\" | \"avg3\", \"id\">;
const row: Row = {{ id: \"1\" as any, top: 1, avg3: null }};
const roots: Roots = \"Trade\";
export {{ a, b, row, roots }};
"
        ),
    )
    .unwrap();
    let (ok, out) = tsc(&dir, "ok.ts");
    assert!(ok, "valid window usage does not compile:\n{out}");
    for (name, body) in [
        ("unknown-window", "const bad: WindowName<Contract, \"Trade\"> = \"median\";"),
        ("unknown-field", "const bad: WindowField<Contract, \"Trade\"> = \"secret\";"),
        ("rank-on-sum", "const bad: O<\"run\"> = { window: [\"run\"], rankAtMost: { run: 1 } };"),
        ("raw-order", "const bad: O<\"top\"> = { window: [\"top\"], orderBy: \"volume\" };"),
        ("row-type", "type R = WindowRow<Contract, \"Trade\", \"run\", never>; const bad: R = { run: 5 };"),
        ("not-a-window-root", "const bad: Roots = \"Plain\";"),
    ] {
        std::fs::write(dir.join(format!("{name}.ts")), format!("{header}{body}\nexport {{ bad }};\n")).unwrap();
        let (ok, out) = tsc(&dir, &format!("{name}.ts"));
        assert!(!ok, "{name}: invalid usage compiled");
        assert!(out.contains("error TS"), "{name}: {out}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn generated_window_time_projection_uses_read_domain_not_operation_domain() {
    let source = SOURCE
        .replace("day: Date; volume", "day: Date; observed: Time?; checked: Time; volume")
        .replace("select id, market, symbol, day, volume", "select id, market, symbol, day, observed, checked, volume");
    let facts = load_str(&source, Form::A).unwrap().execution;
    for wire in [IdWire::DecimalString, IdWire::SafeNumber] {
        let generated = contract_module_python(&facts, wire);
        let fingerprint = contract_fingerprint_with_all_extensions(&facts, wire);
        assert!(generated.contains(&format!("CONTRACT_FINGERPRINT = {fingerprint:?}")));
        assert!(generated.contains("_validate_window_output(row, fields, ID_WIRE, select)"));
        let script = r#"
import sys
sys.path.insert(0, sys.argv[1])
from aip_sdk import AipError, validate_operation_output
scope = {}
exec(sys.stdin.read(), scope)
window = scope['window_trade']
class Stub:
    def __init__(self, rows):
        self.rows = rows
    def read(self, query):
        return self.rows
values = ['10000-01-01T13:59:59+00:00', '0001-12-31T10:00:00+00:00 BC',
          '2026-12-28T01:15:02.345678+00:00']
rows = [dict(top=i+1, observed=value, checked=value) for i, value in enumerate(values)]
rows.append(dict(top=4, observed=None, checked=values[2]))
assert window(Stub(rows), window=['top'], select=['observed', 'checked']) == rows
for row in [dict(top=1, observed='10000-02-30T00:00:00+00:00', checked=values[0]),
            dict(top=1, observed='0001-12-31T25:00:00+00:00 BC', checked=values[0]),
            dict(top=1, observed=values[0], checked=None),
            dict(top='1', observed=values[0], checked=values[1]),
            dict(top=9007199254740992, observed=values[0], checked=values[1]),
            dict(top=1, observed=values[0]),
            dict(top=1, observed=values[0], checked=values[1], extra='ordinary')]:
    try:
        window(Stub([row]), window=['top'], select=['observed', 'checked'])
    except AipError as error:
        assert error.code == 'CLIENT.PROTOCOL_ERROR'
    else:
        raise AssertionError('invalid ordinary window row accepted')
for value in values[:2]:
    try:
        validate_operation_output({'at':value}, {'at':{'type':'Time','nullable':False}}, scope['ID_WIRE'])
    except AipError as error:
        assert error.code == 'CLIENT.PROTOCOL_ERROR'
    else:
        raise AssertionError('operation Time domain widened')
"#;
        let sdk = concat!(env!("CARGO_MANIFEST_DIR"), "/../../product/python");
        let mut child = Command::new("python3")
            .args(["-c", script, sdk])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("python3 available");
        child.stdin.take().unwrap().write_all(generated.as_bytes()).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }
}

#[test]
fn generated_python_stored_signed_int_output_keeps_bounds_and_computed_fields() {
    let source = SOURCE.replace("volume: Int;", "volume: Int(-9223372036854775807..9223372036854775807);");
    let facts = load_str(&source, Form::A).unwrap().execution;
    for wire in [IdWire::DecimalString, IdWire::SafeNumber] {
        let generated = contract_module_python(&facts, wire);
        let fingerprint = contract_fingerprint_with_all_extensions(&facts, wire);
        assert!(generated.contains(&format!("CONTRACT_FINGERPRINT = {fingerprint:?}")));
        let script = r#"
import sys
sys.path.insert(0, sys.argv[1])
from aip_sdk import AipError, validate_operation_output
scope = {}
exec(sys.stdin.read(), scope)
assert scope["READ_DESCRIPTORS"]["Trade"]["fields"]["volume"]["range"] == [-9223372036854775807, 9223372036854775807]
class Stub:
    def __init__(self, rows): self.rows = rows
    def read(self, query): return self.rows
def refused(fn):
    try: fn()
    except AipError as e: assert e.code == "CLIENT.PROTOCOL_ERROR"
    else: raise AssertionError("invalid output accepted")
for n in [-9223372036854775807, -9007199254740992, -9007199254740991, 0, 9007199254740991, 9007199254740992, 9223372036854775807]:
    row = {"volume": n}
    assert scope["read_trade"](Stub([row]), {"read":"Trade","select":["volume"]}) == [row]
    assert scope["window_trade"](Stub([{**row,"top":1,"run":"9223372036854775808"}]), window=["top","run"], select=["volume"])[0]["volume"] == n
for bad in [-9223372036854775809, -9223372036854775808, 9223372036854775808, True, 1.5, "1", None]:
    refused(lambda: scope["read_trade"](Stub([{"volume":bad}]), {"read":"Trade","select":["volume"]}))
    refused(lambda: scope["window_trade"](Stub([{"volume":bad,"top":1}]), window=["top"], select=["volume"]))
refused(lambda: scope["window_trade"](Stub([{"volume":9223372036854775807,"top":9007199254740992}]), window=["top"], select=["volume"]))
refused(lambda: scope["window_trade"](Stub([{"volume":9223372036854775807,"run":9223372036854775808}]), window=["run"], select=["volume"]))
refused(lambda: validate_operation_output({"count":9007199254740992},{"count":{"type":"Int","nullable":False}},scope["ID_WIRE"]))
"#;
        let sdk = concat!(env!("CARGO_MANIFEST_DIR"), "/../../product/python");
        let mut child = Command::new("python3")
            .args(["-c", script, sdk])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("python3 available");
        child.stdin.take().unwrap().write_all(generated.as_bytes()).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }
}

#[test]
fn generated_python_window_snapshot_survives_real_http_caller_mutation() {
    let temporal = SOURCE
        .replace("day: Date; volume", "day: Date; observed: Time?; checked: Time; volume")
        .replace("select id, market, symbol, day, volume", "select id, market, symbol, day, observed, checked, volume");
    let mut bindings = Vec::new();
    for (source, is_temporal) in [(SOURCE, false), (temporal.as_str(), true)] {
        let facts = load_str(source, Form::A).unwrap().execution;
        for wire in [IdWire::DecimalString, IdWire::SafeNumber] {
            bindings.push(serde_json::json!({"source":contract_module_python(&facts,wire),"temporal":is_temporal}));
        }
    }
    let root = concat!(env!("CARGO_MANIFEST_DIR"),"/../..");
    let mut child = Command::new("python3")
        .arg(format!("{root}/product/tests/python_sdk_generated_window_snapshot_test.py"))
        .env("PYTHONDONTWRITEBYTECODE","1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("python3 available");
    child.stdin.take().unwrap().write_all(serde_json::to_string(&bindings).unwrap().as_bytes()).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}
