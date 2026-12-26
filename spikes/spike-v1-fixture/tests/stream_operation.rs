use serde_json::json;
use spike_v1_fixture::{load_str, Form};

const SOURCE: &str = r#"
actor principal
operation stream chat {
  input { prompt: Text(1..500) }
  chunk { text: Text(0..200) }
  output { tokens: Int(0..100000) }
  allow actor != null
  effect none
  deadline 30s
  maxChunks 64
  maxBytes 65536
  implementation "chat.run"
}
"#;

fn wrap(form: Form, source: &str, host: &serde_json::Value) -> String {
    match form {
        Form::A => source.to_string(),
        Form::ETs => format!("import {{ aip }} from '@aip/define'; export default aip`{source}`;"),
        Form::EPy => format!("from aip.define import aip\nSPEC = aip(\"\"\"{source}\"\"\")"),
        Form::HTs => format!("import {{ define }} from '@aip/define'; export const spec = define({host});"),
        Form::HPy => format!("from aip.define import define\nSPEC = define({host})"),
    }
}

#[test]
fn stream_operations_have_one_contract_in_all_five_forms() {
    let host = json!({"actor":"principal", "resources":{}, "operations":{
        "chat":{"kind":"stream","input":{"prompt":"Text(1..500)"},"chunk":{"text":"Text(0..200)"},"output":{"tokens":"Int(0..100000)"},
        "allow":"actor != null","effect":"none","deadline":"30s","maxChunks":64,"maxBytes":65536,"implementation":"chat.run"}
    }});
    let mut canonical = None;
    for form in [Form::A, Form::ETs, Form::EPy, Form::HTs, Form::HPy] {
        let facts = load_str(&wrap(form, SOURCE, &host), form).unwrap_or_else(|e| panic!("{form:?}: {e:?}")).execution;
        let op = &facts["operations"]["chat"];
        assert_eq!(op["kind"], "stream");
        assert_eq!(op["effect"], "none");
        assert_eq!(op["chunk"], json!([["text", "Text", [0, 200]]]));
        assert_eq!(op["output"], json!([["tokens", "Int", [0, 100000]]]));
        assert_eq!(op["maxChunks"], 64);
        assert_eq!(op["maxBytes"], 65536);
        assert_eq!(op["deadlineMs"], 30000);
        assert!(!op["allow"].is_null());
        if let Some(expected) = &canonical {
            assert_eq!(&facts, expected, "{form:?} differs");
        } else {
            canonical = Some(facts);
        }
    }
}

#[test]
fn stream_limits_default_and_apps_without_streams_are_unchanged() {
    let facts = load_str(&SOURCE.replace("  maxChunks 64\n  maxBytes 65536\n", ""), Form::A).unwrap().execution;
    assert_eq!(facts["operations"]["chat"]["maxChunks"], 1024);
    assert_eq!(facts["operations"]["chat"]["maxBytes"], 1048576);
    let read = r#"actor principal
operation read count { input { text: Text } output { length: Int } allow actor != null effect none deadline 2s implementation "compute.count" }"#;
    let facts = load_str(read, Form::A).unwrap().execution;
    assert!(facts["operations"]["count"].get("chunk").is_none(), "existing operations gain no stream facts");
    assert!(facts["operations"]["count"].get("maxChunks").is_none());
}

#[test]
fn stream_operations_fail_closed_on_bad_declarations() {
    for (why, source) in [
        ("no chunk", SOURCE.replace("  chunk { text: Text(0..200) }\n", "")),
        ("no allow", SOURCE.replace("  allow actor != null\n", "")),
        ("no deadline", SOURCE.replace("  deadline 30s\n", "")),
        ("deadline over 10m", SOURCE.replace("deadline 30s", "deadline 11m")),
        ("zero maxChunks", SOURCE.replace("maxChunks 64", "maxChunks 0")),
        ("huge maxChunks", SOURCE.replace("maxChunks 64", "maxChunks 100001")),
        ("huge maxBytes", SOURCE.replace("maxBytes 65536", "maxBytes 16777217")),
        ("db effect", SOURCE.replace("effect none", "effect db")),
        ("access with effect none", SOURCE.replace("effect none", "access http.model\n effect none")),
        ("data access", SOURCE.replace("effect none", "access read.Thing\n effect managed")),
        ("job capability", SOURCE.replace("effect none", "access files.reports\n effect managed")),
        ("internal", SOURCE.replace("effect none", "internal\n effect none")),
        ("chunk on a read operation", SOURCE.replace("operation stream", "operation read")),
        ("chunk on a job operation", SOURCE.replace("operation stream", "operation job")),
    ] {
        assert!(load_str(&source, Form::A).is_err(), "accepted ({why}): {source}");
    }
}

#[test]
fn managed_stream_operations_declare_http_and_model_capabilities_only() {
    let source = SOURCE.replace("effect none", "access http.provider, model.assistant\n  effect managed");
    let facts = load_str(&source, Form::A).unwrap().execution;
    assert_eq!(facts["operations"]["chat"]["effect"], "managed");
    assert_eq!(facts["operations"]["chat"]["access"], json!({"http.provider":true,"model.assistant":true}));
}
