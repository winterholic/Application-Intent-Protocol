use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::{contract_fingerprint_with_apply, contract_ts_with_apply};

const SOURCE: &str = "resource Member { fields { id: Id } } actor Member resource Note { fields { id: Id; owner: Member; title: Text(1..8); content: Text?; version: Int } rows read when owner = actor transition edit { from true; allow owner = actor; patch title, content; expect version; to version = version + 1 } expose apply edit { target id; bulk maxRows 1 } }";
#[test]
fn generated_patch_types_and_public_validation_change_the_contract() {
    let facts = load_str(SOURCE, Form::A).unwrap().execution;
    let ts = contract_ts_with_apply(&facts, IdWire::DecimalString);
    assert!(ts.contains("values: {"), "{ts}");
    assert!(ts.contains("content?: string | null;"), "{ts}");
    assert!(ts.contains("title?: string;"), "{ts}");
    assert!(ts.contains("expect: {"), "{ts}");
    assert!(ts.contains("version: number;"), "{ts}");
    let hash = contract_fingerprint_with_apply(&facts, IdWire::DecimalString);
    for source in [SOURCE.replace("1..8", "1..9"), SOURCE.replace("patch title, content", "patch title"), SOURCE.replace("expect version;", "")] {
        let changed = load_str(&source, Form::A).unwrap().execution;
        assert_ne!(hash, contract_fingerprint_with_apply(&changed, IdWire::DecimalString));
    }
    let changed = load_str(&SOURCE.replace("allow owner = actor", "allow false"), Form::A).unwrap().execution;
    assert_eq!(hash, contract_fingerprint_with_apply(&changed, IdWire::DecimalString));
}

#[test]
fn python_input_types_accept_definition_fields_that_are_python_keywords() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let facts = load_str(&SOURCE.replace("title", "class"), Form::A).unwrap().execution;
    let generated = spike_v5_sdk::contract_module_python(&facts, IdWire::DecimalString);
    let mut child = Command::new("python3")
        .args(["-c", "import sys; compile(sys.stdin.read(), '<binding>', 'exec')"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(generated.as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn python_codegen_generates_read_apply_and_operation_types() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    const OP_SOURCE: &str = "actor Member resource Member { fields { id: Id; name: Text } expose read { select id, name } } operation read computeLength { input { text: Text; optional: Int? } output { length: Int } allow actor != null effect none deadline 2s implementation \"compute.length\" }";
    let facts = load_str(OP_SOURCE, Form::A).unwrap().execution;
    let generated = spike_v5_sdk::contract_module_python(&facts, IdWire::DecimalString);
    assert!(generated.contains("MemberRow = TypedDict"), "{generated}");
    assert!(generated.contains("MemberReadResult = TypedDict"), "{generated}");
    assert!(generated.contains("read_member(client: Client, query: dict[str, Any]) -> list[MemberRow]:"), "{generated}");
    assert!(generated.contains("ComputeLengthOperationInput = TypedDict"), "{generated}");
    assert!(generated.contains("ComputeLengthOperationOutput = TypedDict"), "{generated}");
    assert!(
        generated.contains("def call_compute_length(client: Client, input: ComputeLengthOperationInput) -> ComputeLengthOperationOutput:"),
        "{generated}"
    );
    assert!(generated.contains("OperationInput = ComputeLengthOperationInput"), "{generated}");
    assert!(generated.contains("OperationOutput = ComputeLengthOperationOutput"), "{generated}");

    let sdk_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../product/python");
    let mut child = Command::new("python3")
        .args([
            "-c",
            "import sys; sys.path.insert(0, sys.argv[1]); code = sys.stdin.read(); scope = {}; exec(code, scope); assert 'read_member' in scope; assert 'call_compute_length' in scope",
            sdk_path,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(generated.as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn bounded_list_operation_output_has_matching_generated_sdk_contracts() {
    let source = r#"actor Member resource Member { fields { id: Id } }
operation read collect { input { text: Text } output { values: List(Text,4); flags: List(Bool,2)? }
  allow actor != null effect none deadline 2s implementation "collect" }"#;
    let facts = load_str(source, Form::A).unwrap().execution;
    let ts = spike_v5_sdk::contract_ts_with_all_extensions(&facts, IdWire::DecimalString);
    let py = spike_v5_sdk::contract_module_python(&facts, IdWire::DecimalString);
    assert!(ts.contains("values: readonly (string)[];"), "{ts}");
    assert!(ts.contains("List<Text,4>"), "{ts}");
    assert!(py.contains("list[str]"), "{py}");
    assert!(py.contains("Optional[list[bool]]"), "{py}");
    assert!(load_str(&source.replace("List(Text,4)", "List(Text,65)"), Form::A).is_err());
    assert!(load_str(&source.replace("List(Text,4)", "List(Json,4)"), Form::A).is_err());
    assert!(load_str(&source.replace("text: Text", "text: List(Text,4)"), Form::A).is_err());
    assert!(load_str(&source.replace("id: Id", "id: Id; items: List(Text,4)"), Form::A).is_err());
}

#[test]
fn record_types_generate_exact_nested_contracts_and_preserve_canonical_field_order() {
    let source = r#"actor Member resource Member { fields { id: Id } }
operation read collect { input { text: Text }
  output { result: Record(name:Text, note?:Text?, detail:Record(active:Bool, scores:List(Int,4))) }
  allow actor != null effect none deadline 2s implementation "collect" }"#;
    let facts = load_str(source, Form::A).unwrap().execution;
    let reordered = source.replace("name:Text, note?:Text?", "note?:Text?, name:Text");
    let other = load_str(&reordered, Form::A).unwrap().execution;
    assert_eq!(facts, other);
    let ts = spike_v5_sdk::contract_ts_with_all_extensions(&facts, IdWire::DecimalString);
    let py = spike_v5_sdk::contract_module_python(&facts, IdWire::DecimalString);
    assert!(ts.contains("readonly note?: string | null"), "{ts}");
    assert!(ts.contains("readonly scores: readonly (number)[]"), "{ts}");
    assert!(ts.contains(r#""type":"Record""#), "{ts}");
    assert!(py.contains("NotRequired[Optional[str]]"), "{py}");
    assert!(py.contains(r#""scores": list[int]"#), "{py}");
    for bad in [
        source.replace("note?:Text?", "name:Text"),
        source.replace("name:Text", "__proto__:Text"),
        source.replace("scores:List(Int,4)", "scores:List(Int,9)"),
        source.replace("active:Bool", "active:Record(x:Bool)"),
        source.replace("name:Text", "name:Json"),
        source.replace("text: Text", "text: Record(name:Text)"),
        source.replace("id: Id", "id: Id; data: Record(name:Text)"),
    ] {
        assert!(load_str(&bad, Form::A).is_err(), "{bad}");
    }
}

#[test]
fn worker_numeric_types_keep_int64_strings_and_approximate_float_separate() {
    let source = r#"actor Member resource Member { fields { id: Id } }
operation read measure { input { label: Text } output { exact: Int64; approx: Float? }
  allow actor != null effect none deadline 2s implementation "measure" }"#;
    let facts = load_str(source, Form::A).unwrap().execution;
    let ts = spike_v5_sdk::contract_ts_with_all_extensions(&facts, IdWire::DecimalString);
    let py = spike_v5_sdk::contract_module_python(&facts, IdWire::DecimalString);
    assert!(ts.contains("exact: string;"), "{ts}");
    assert!(ts.contains("approx: number | null;"), "{ts}");
    assert!(ts.contains(r#""type":"Int64""#), "{ts}");
    assert!(ts.contains(r#""type":"Float""#), "{ts}");
    assert!(py.contains(r#""exact": str"#), "{py}");
    assert!(py.contains("Optional[float]"), "{py}");
    for invalid in [
        source.replace("label: Text", "label: Float"),
        source.replace("id: Id", "id: Id; value: Int64"),
        source.replace("exact: Int64", "exact: Int64(0..9)"),
    ] {
        assert!(load_str(&invalid, Form::A).is_err(), "{invalid}");
    }
}

#[test]
fn structured_worker_outputs_have_identical_five_form_facts_and_bindings() {
    use serde_json::json;
    let source = r#"actor Member
resource Member { fields { id: Id } }
operation read measure {
  input { label: Text }
  output { approx: Float?; exact: Int64; items: List(Text,4); result: Record(detail:Record(active:Bool,scores:List(Int,4)),name:Text,note?:Text?) }
  allow actor != null effect none deadline 2s implementation "measure"
}"#;
    let object = json!({
        "actor":"Member",
        "resources":{"Member":{"fields":{"id":"Id"}}},
        "operations":{"measure":{
            "kind":"read","input":{"label":"Text"},
            "output":{"approx":"Float?","exact":"Int64","items":"List(Text,4)",
                      "result":"Record(detail:Record(active:Bool,scores:List(Int,4)),name:Text,note?:Text?)"},
            "allow":"actor != null","effect":"none","deadline":"2s","implementation":"measure"
        }}
    });
    let baseline = load_str(source, Form::A).unwrap().execution;
    let forms = [
        (Form::ETs, format!("import {{ aip }} from \"@aip/define\"; export default aip`{source}`;")),
        (Form::EPy, format!("from aip.define import aip\nSPEC = aip('''{source}''')")),
        (Form::HTs, format!("import {{ define }} from \"@aip/define\"; export const spec = define({object});")),
        (Form::HPy, format!("from aip.define import define\nSPEC = define({object})")),
    ];
    for (form, text) in forms {
        let actual = load_str(&text, form).unwrap_or_else(|e| panic!("{form:?}: {e:?}")).execution;
        assert_eq!(actual, baseline, "{form:?}");
        assert_eq!(spike_v1_fixture::digest(&actual), spike_v1_fixture::digest(&baseline));
        for wire in [IdWire::Legacy, IdWire::DecimalString, IdWire::SafeNumber] {
            assert_eq!(
                spike_v5_sdk::contract_ts_with_all_extensions(&actual, wire),
                spike_v5_sdk::contract_ts_with_all_extensions(&baseline, wire),
                "{form:?} {wire:?}"
            );
            assert_eq!(
                spike_v5_sdk::contract_module_python(&actual, wire),
                spike_v5_sdk::contract_module_python(&baseline, wire),
                "{form:?} {wire:?}"
            );
        }
        for (valid, invalid) in [("List(Text,4)", "List(Text,65)"), ("note?:Text?", "name:Text")] {
            let malformed = text.replace(valid, invalid);
            assert_ne!(malformed, text);
            assert!(load_str(&malformed, form).is_err(), "{form:?}: {malformed}");
        }
    }
}
