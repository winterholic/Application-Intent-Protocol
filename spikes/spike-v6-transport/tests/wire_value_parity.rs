//! FINAL-02: one value table judged by the server (`validate_record` / `validate_output_record`), the generated TypeScript client
//! (`validScalar`) and the generated Python client (`_operation_scalar`). The descriptor each client gets comes from the same
//! `operation_descriptors` the generator writes into the binding, so a disagreement is a real DSL -> facts -> descriptor -> SDK mismatch.
//!
//! Each case carries the JSON text (not a parsed value), so every language parses the same bytes with its own parser.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use std::process::Command;

struct Case {
    label: &'static str,
    ty: &'static str,
    json: &'static str,
    wire: IdWire,
    // What the contract says. `JsNumberForm` marks the one place JavaScript cannot tell two JSON spellings apart.
    expect: Verdict,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Verdict {
    Valid,
    Invalid,
    // `5.0` is the same number to JSON.parse as `5`, so the TypeScript client accepts it where the server and Python refuse. The server
    // only ever sends `5`, and `JSON.stringify` never writes `5.0`, so no real exchange reaches this spelling.
    JsNumberForm,
}
use Verdict::*;

const D: IdWire = IdWire::DecimalString;
const S: IdWire = IdWire::SafeNumber;

fn c(label: &'static str, ty: &'static str, json: &'static str, expect: Verdict) -> Case {
    Case { label, ty, json, wire: D, expect }
}
fn w(label: &'static str, ty: &'static str, json: &'static str, wire: IdWire, expect: Verdict) -> Case {
    Case { label, ty, json, wire, expect }
}

fn cases() -> Vec<Case> {
    vec![
        // Bool
        c("bool true", "Bool", "true", Valid),
        c("bool string", "Bool", "\"true\"", Invalid),
        c("bool 1", "Bool", "1", Invalid),
        c("bool null", "Bool", "null", Invalid),
        c("bool? null", "Bool?", "null", Valid),
        // Int
        c("int 0", "Int", "0", Valid),
        c("int -1", "Int", "-1", Valid),
        c("int 2^53-1", "Int", "9007199254740991", Valid),
        c("int -(2^53-1)", "Int", "-9007199254740991", Valid),
        c("int 2^53", "Int", "9007199254740992", Invalid),
        c("int 2^53+1", "Int", "9007199254740993", Invalid),
        c("int i64 max", "Int", "9223372036854775807", Invalid),
        c("int beyond i64", "Int", "9223372036854775808", Invalid),
        c("int string", "Int", "\"1\"", Invalid),
        c("int 1.5", "Int", "1.5", Invalid),
        c("int true", "Int", "true", Invalid),
        c("int null", "Int", "null", Invalid),
        c("int? null", "Int?", "null", Valid),
        c("int range ok", "Int(0..9)", "9", Valid),
        c("int range high", "Int(0..9)", "10", Invalid),
        c("int range low", "Int(0..9)", "-1", Invalid),
        // Int64 is a decimal string
        c("int64 0", "Int64", "\"0\"", Valid),
        c("int64 max", "Int64", "\"9223372036854775807\"", Valid),
        c("int64 min", "Int64", "\"-9223372036854775808\"", Valid),
        c("int64 above max", "Int64", "\"9223372036854775808\"", Invalid),
        c("int64 below min", "Int64", "\"-9223372036854775809\"", Invalid),
        c("int64 number", "Int64", "5", Invalid),
        c("int64 big number", "Int64", "9007199254740993", Invalid),
        c("int64 leading zero", "Int64", "\"007\"", Invalid),
        c("int64 minus zero", "Int64", "\"-0\"", Invalid),
        c("int64 plus", "Int64", "\"+1\"", Invalid),
        c("int64 space", "Int64", "\" 1\"", Invalid),
        c("int64 empty", "Int64", "\"\"", Invalid),
        c("int64 fraction", "Int64", "\"1.0\"", Invalid),
        c("int64 null", "Int64?", "null", Valid),
        // Float is a finite binary64 JSON number
        c("float 1", "Float", "1", Valid),
        c("float 1.5", "Float", "1.5", Valid),
        c("float -0", "Float", "-0", Valid),
        c("float 1e308", "Float", "1e308", Valid),
        c("float 5e-324", "Float", "5e-324", Valid),
        c("float 1e400 (not finite)", "Float", "1e400", Invalid),
        c("float NaN literal", "Float", "NaN", Invalid),
        c("float Infinity literal", "Float", "Infinity", Invalid),
        c("float string", "Float", "\"1.5\"", Invalid),
        c("float null", "Float", "null", Invalid),
        // Decimal is a canonical decimal string
        c("decimal 1.50", "Decimal(12,2)", "\"1.50\"", Valid),
        c("decimal 1.5", "Decimal(12,2)", "\"1.5\"", Valid),
        c("decimal 0", "Decimal(12,2)", "\"0\"", Valid),
        c("decimal -0.00", "Decimal(12,2)", "\"-0.00\"", Valid),
        c("decimal max", "Decimal(12,2)", "\"9999999999.99\"", Valid),
        c("decimal overflow int digits", "Decimal(12,2)", "\"10000000000.00\"", Invalid),
        c("decimal too many fraction digits", "Decimal(12,2)", "\"1.500\"", Invalid),
        c("decimal exponent", "Decimal(12,2)", "\"1e2\"", Invalid),
        c("decimal leading dot", "Decimal(12,2)", "\".5\"", Invalid),
        c("decimal trailing dot", "Decimal(12,2)", "\"1.\"", Invalid),
        c("decimal plus", "Decimal(12,2)", "\"+1\"", Invalid),
        c("decimal leading zero", "Decimal(12,2)", "\"01.00\"", Invalid),
        c("decimal space", "Decimal(12,2)", "\" 1.00\"", Invalid),
        c("decimal number", "Decimal(12,2)", "1.5", Invalid),
        c("decimal integer number", "Decimal(12,2)", "1", Invalid),
        c("decimal null", "Decimal(12,2)", "null", Invalid),
        c("decimal? null", "Decimal(12,2)?", "null", Valid),
        c("decimal scale 4", "Decimal(6,4)", "\"99.9999\"", Valid),
        c("decimal scale 4 overflow", "Decimal(6,4)", "\"100.0000\"", Invalid),
        c("decimal scale 0", "Decimal(5,0)", "\"12345\"", Valid),
        c("decimal scale 0 fraction", "Decimal(5,0)", "\"1.0\"", Invalid),
        c("decimal 38 digits", "Decimal(38,0)", "\"99999999999999999999999999999999999999\"", Valid),
        // Text
        c("text plain", "Text", "\"abc\"", Valid),
        c("text empty", "Text", "\"\"", Valid),
        c("text NUL", "Text", "\"a\\u0000b\"", Invalid),
        c("text lone surrogate", "Text", "\"\\ud800\"", Invalid),
        c("text number", "Text", "1", Invalid),
        c("text null", "Text", "null", Invalid),
        c("text? null", "Text?", "null", Valid),
        c("text range by scalar values ok", "Text(1..3)", "\"가나다\"", Valid),
        c("text range astral is one scalar", "Text(1..1)", "\"\u{1F600}\"", Valid),
        c("text range combining marks count separately", "Text(1..1)", "\"e\\u0301\"", Invalid),
        c("text range too long", "Text(1..3)", "\"abcd\"", Invalid),
        c("text range empty", "Text(1..3)", "\"\"", Invalid),
        // Url / Email / Date / Time
        c("url plain", "Url", "\"https://example.test/a?b=c\"", Valid),
        c("url NUL", "Url", "\"a\\u0000\"", Invalid),
        c("email ok", "Email", "\"a@b.c\"", Valid),
        c("email no dot", "Email", "\"a@b\"", Invalid),
        c("email two at", "Email", "\"a@@b.c\"", Invalid),
        c("email no local", "Email", "\"@b.c\"", Invalid),
        c("email space", "Email", "\"a b@c.d\"", Invalid),
        c("email nbsp", "Email", "\"a\\u00a0@b.c\"", Invalid),
        c("email ideographic space", "Email", "\"a@b.c\\u3000\"", Invalid),
        c("email newline", "Email", "\"a@b.c\\n\"", Invalid),
        c("email dot domain start", "Email", "\"a@.b.c\"", Invalid),
        c("email dot domain end", "Email", "\"a@b.c.\"", Invalid),
        c("date ok", "Date", "\"2024-02-29\"", Valid),
        c("date not leap", "Date", "\"2023-02-29\"", Invalid),
        c("date year 0", "Date", "\"0000-01-01\"", Invalid),
        c("date short month", "Date", "\"2024-2-29\"", Invalid),
        c("date compact", "Date", "\"20240229\"", Invalid),
        c("date trailing space", "Date", "\"2024-02-29 \"", Invalid),
        c("date with time", "Date", "\"2024-02-29T00:00:00Z\"", Invalid),
        c("date month 13", "Date", "\"2024-13-01\"", Invalid),
        c("time Z", "Time", "\"2024-02-29T12:34:56Z\"", Valid),
        c("time offset and fraction", "Time", "\"2024-02-29T12:34:56.123456+05:30\"", Valid),
        c("time lowercase", "Time", "\"2024-02-29t12:34:56z\"", Valid),
        c("time leap second", "Time", "\"2016-12-31T23:59:60Z\"", Valid),
        c("time no zone", "Time", "\"2024-02-29T12:34:56\"", Invalid),
        c("time not leap", "Time", "\"2023-02-29T12:34:56Z\"", Invalid),
        c("time hour 24", "Time", "\"2024-02-29T24:00:00Z\"", Invalid),
        c("time offset 25h", "Time", "\"2024-02-29T12:34:56+25:00\"", Invalid),
        c("time space separator", "Time", "\"2024-02-29 12:34:56Z\"", Invalid),
        c("time empty fraction", "Time", "\"2024-02-29T12:34:56.Z\"", Invalid),
        // Uuid
        c("uuid ok", "Ticket.Id", "\"aaaaaaaa-0000-4000-8000-000000000001\"", Valid),
        c("uuid upper", "Ticket.Id", "\"AAAAAAAA-0000-4000-8000-000000000001\"", Invalid),
        c("uuid compact", "Ticket.Id", "\"aaaaaaaa000040008000000000000001\"", Invalid),
        c("uuid braces", "Ticket.Id", "\"{aaaaaaaa-0000-4000-8000-000000000001}\"", Invalid),
        c("uuid short", "Ticket.Id", "\"aaaaaaaa-0000-4000-8000-00000000000\"", Invalid),
        c("uuid number", "Ticket.Id", "1", Invalid),
        // Id on both wires
        w("id safe 5", "Member.Id", "5", S, Valid),
        w("id safe 0", "Member.Id", "0", S, Valid),
        w("id safe string", "Member.Id", "\"5\"", S, Invalid),
        w("id safe negative", "Member.Id", "-1", S, Invalid),
        w("id safe 2^53-1", "Member.Id", "9007199254740991", S, Valid),
        w("id safe 2^53", "Member.Id", "9007199254740992", S, Invalid),
        w("id safe float spelling", "Member.Id", "5.0", S, JsNumberForm),
        w("id decimal 5", "Member.Id", "\"5\"", D, Valid),
        w("id decimal 0", "Member.Id", "\"0\"", D, Valid),
        w("id decimal number", "Member.Id", "5", D, Invalid),
        w("id decimal leading zero", "Member.Id", "\"05\"", D, Invalid),
        w("id decimal i64 max", "Member.Id", "\"9223372036854775807\"", D, Valid),
        w("id decimal above i64", "Member.Id", "\"9223372036854775808\"", D, Invalid),
        w("id decimal negative", "Member.Id", "\"-1\"", D, Invalid),
        w("id decimal empty", "Member.Id", "\"\"", D, Invalid),
        w("id decimal arabic-indic digit", "Member.Id", "\"\u{0665}\"", D, Invalid),
        w("id decimal fullwidth digit", "Member.Id", "\"\u{FF15}\"", D, Invalid),
        // Enum
        c("enum member", "Level", "\"LOW\"", Valid),
        c("enum other case", "Level", "\"low\"", Invalid),
        c("enum unknown", "Level", "\"MAX\"", Invalid),
        c("enum number", "Level", "0", Invalid),
        c("enum? null", "Level?", "null", Valid),
        // Json
        c("json object", "Json", "{\"a\":[1,2,{\"b\":null}]}", Valid),
        c("json null", "Json", "null", Valid),
        c("json string", "Json", "\"x\"", Valid),
        c("json big integer", "Json", "12345678901234567890", Valid),
        c("json 1e400", "Json", "1e400", Invalid),
        c("json NaN literal", "Json", "NaN", Invalid),
        // List
        c("list text ok", "List(Text,4)", "[\"a\",\"b\"]", Valid),
        c("list text empty", "List(Text,4)", "[]", Valid),
        c("list text full", "List(Text,4)", "[\"a\",\"b\",\"c\",\"d\"]", Valid),
        c("list text overfull", "List(Text,4)", "[\"a\",\"b\",\"c\",\"d\",\"e\"]", Invalid),
        c("list text null item", "List(Text,4)", "[null]", Invalid),
        c("list text number item", "List(Text,4)", "[1]", Invalid),
        c("list text NUL item", "List(Text,4)", "[\"a\\u0000\"]", Invalid),
        c("list not array", "List(Text,4)", "{\"0\":\"a\"}", Invalid),
        c("list null", "List(Text,4)", "null", Invalid),
        c("list? null", "List(Text,4)?", "null", Valid),
        c("list int ok", "List(Int,8)", "[1,-2,9007199254740991]", Valid),
        c("list int unsafe item", "List(Int,8)", "[9007199254740992]", Invalid),
        c("list int fraction", "List(Int,8)", "[1.5]", Invalid),
        c("list bool ok", "List(Bool,2)", "[true,false]", Valid),
        c("list bool number", "List(Bool,2)", "[1]", Invalid),
        // Record
        c("record full", "Record(active:Bool,name:Text,note?:Text?)", "{\"active\":true,\"name\":\"n\",\"note\":\"x\"}", Valid),
        c("record optional omitted", "Record(active:Bool,name:Text,note?:Text?)", "{\"active\":true,\"name\":\"n\"}", Valid),
        c("record optional null", "Record(active:Bool,name:Text,note?:Text?)", "{\"active\":true,\"name\":\"n\",\"note\":null}", Valid),
        c("record required omitted", "Record(active:Bool,name:Text,note?:Text?)", "{\"active\":true}", Invalid),
        c("record extra key", "Record(active:Bool,name:Text,note?:Text?)", "{\"active\":true,\"name\":\"n\",\"z\":1}", Invalid),
        c("record null member", "Record(active:Bool,name:Text,note?:Text?)", "{\"active\":null,\"name\":\"n\"}", Invalid),
        c("record wrong member type", "Record(active:Bool,name:Text,note?:Text?)", "{\"active\":1,\"name\":\"n\"}", Invalid),
        c("record null", "Record(active:Bool,name:Text,note?:Text?)", "null", Invalid),
        c("record? null", "Record(active:Bool,name:Text,note?:Text?)?", "null", Valid),
        c("record array", "Record(active:Bool,name:Text,note?:Text?)", "[]", Invalid),
        c("record empty", "Record(active:Bool,name:Text,note?:Text?)", "{}", Invalid),
    ]
}

const FIXTURE_HEAD: &str = "enum Level { LOW, MID, HIGH }\nactor Member\nresource Member { fields { id: Id } rows read when true }\nresource Ticket { fields { id: Uuid } rows read when true }\n";

/// Int64 and Float exist only as output types; everything else is checked in both directions.
fn probe_facts(ty: &str) -> (Value, bool) {
    let both = format!(
        "{FIXTURE_HEAD}operation read probe {{\n  input {{ v: {ty} }}\n  output {{ v: {ty} }}\n  allow actor != null\n  effect none\n  deadline 3s\n  implementation \"probe\"\n}}\n"
    );
    if let Ok(loaded) = load_str(&both, Form::A) {
        return (loaded.execution, true);
    }
    let output_only = both.replace(&format!("input {{ v: {ty} }}"), "input { n: Int }");
    let loaded = load_str(&output_only, Form::A).unwrap_or_else(|e| panic!("probe definition for `{ty}` does not load: {e:?}"));
    (loaded.execution, false)
}

fn wire_name(wire: IdWire) -> &'static str {
    match wire {
        IdWire::SafeNumber => "safe-number-v13",
        IdWire::DecimalString => "decimal-string-v13",
        IdWire::Legacy => "legacy",
    }
}

fn server_verdict(facts: &Value, has_input: bool, json_text: &str, wire: IdWire) -> (bool, bool) {
    let Ok(value) = serde_json::from_str::<Value>(json_text) else {
        return (false, false);
    };
    let record = json!({"v": value});
    let operation = &facts["operations"]["probe"];
    let output = spike_v4_worker::validate_output_record(facts, &operation["output"], &record, wire).is_ok();
    // An output-only type has no input to judge; mirror the output verdict so the table needs one expectation.
    let input = if has_input { spike_v4_worker::validate_record(facts, &operation["input"], &record, wire).is_ok() } else { output };
    (input, output)
}

fn run(program: &str, args: &[&str]) -> Vec<bool> {
    let out = Command::new(program).args(args).output().unwrap_or_else(|e| panic!("{program}: {e}"));
    assert!(out.status.success(), "{program} failed: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{program} output: {e}: {}", String::from_utf8_lossy(&out.stdout)))
}

#[test]
fn server_typescript_and_python_agree_on_every_wire_value() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let table = cases();
    let mut file_cases = Vec::new();
    let mut server = Vec::new();
    for case in &table {
        let (facts, has_input) = probe_facts(case.ty);
        let descriptors = spike_v5_sdk::operation_descriptors(&facts);
        let descriptor = descriptors["probe"]["output"]["v"].clone();
        if has_input {
            assert_eq!(descriptors["probe"]["input"]["v"], descriptor, "{}: input and output descriptors differ", case.label);
        }
        server.push(server_verdict(&facts, has_input, case.json, case.wire));
        file_cases.push(json!({"label": case.label, "json": case.json, "wire": wire_name(case.wire), "descriptor": descriptor}));
    }
    let dir = std::env::temp_dir().join(format!("aip-wire-value-parity-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("cases.json");
    std::fs::write(&path, serde_json::to_vec(&file_cases).unwrap()).unwrap();
    let path_text = path.to_str().unwrap();
    let driver = root.join("product/tests/fixtures/wire-value-parity");
    let ts = run("node", &[driver.join("ts-driver.mjs").to_str().unwrap(), path_text]);
    let py = run("python3", &["-I", driver.join("py_driver.py").to_str().unwrap(), path_text, root.join("product/python").to_str().unwrap()]);
    std::fs::remove_dir_all(&dir).ok();

    let mut problems = Vec::new();
    for (i, case) in table.iter().enumerate() {
        let (sin, sout) = server[i];
        let (want_server, want_sdk) = match case.expect {
            Valid => (true, true),
            Invalid | JsNumberForm => (false, false),
        };
        let (want_ts, want_py) = if case.expect == JsNumberForm { (true, false) } else { (want_sdk, want_sdk) };
        if sin != want_server || sout != want_server || ts[i] != want_ts || py[i] != want_py {
            problems.push(format!(
                "{:<46} {:<48} {:<28} want {:?}; server in/out {sin}/{sout}, ts {}, py {}",
                case.label, case.ty, case.json, case.expect, ts[i], py[i]
            ));
        }
    }
    assert!(problems.is_empty(), "{} of {} cases disagree\n{}", problems.len(), table.len(), problems.join("\n"));
}
