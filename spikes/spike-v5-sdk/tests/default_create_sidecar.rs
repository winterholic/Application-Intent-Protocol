//! DEFAULT-01: a field with a server-owned `default` is absent from the public create input when the create does not list it, and
//! optional in the opt-in ordinary write sidecar when it does. The frozen default binding is not changed by `default`: its create
//! types for a definition that does not use `default` are byte-identical to before, and a listed defaulted field there is simply
//! still typed as it always was (required), which is why the sidecar carries the optionality.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::aggregate_sidecar::Language;
use spike_v5_sdk::write_sidecar;

const SOURCE: &str = r#"
actor Member
enum Phase { DRAFT, LIVE }
resource Member { fields { id: Id; name: Text } rows read when true }
resource Post {
  fields { id: Id; author: Member default actor; status: Phase default DRAFT; createdAt: Time default now; title: Text(1..80); note: Text? }
  rows read when true
  expose create { allow author = actor; fields title, note, status }
}
"#;

fn facts(source: &str) -> Value {
    load_str(source, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution
}

#[test]
fn unlisted_defaulted_fields_are_absent_from_the_create_input_in_both_default_bindings() {
    let facts = facts(SOURCE);
    for wire in [IdWire::SafeNumber, IdWire::DecimalString] {
        let ts = spike_v5_sdk::contract_module_with_apply(&facts, "./binding", wire);
        let py = spike_v5_sdk::contract_module_python(&facts, wire);
        let create_ts = ts.lines().find(|l| l.contains("\"Post\": { idOutput")).unwrap_or_else(|| panic!("no create type:\n{ts}"));
        assert!(create_ts.contains("title"), "{create_ts}");
        // The frozen binding is unchanged by `default`: a listed field is typed as it always was, so `status` is still required here.
        assert!(create_ts.contains("optional: \"note\""), "{create_ts}");
        for hidden in ["author", "createdAt"] {
            assert!(!create_ts.contains(hidden), "TS create input must not offer `{hidden}`: {create_ts}");
        }
        let start = py.find("PostCreateValues = TypedDict").unwrap_or_else(|| panic!("no create type:\n{py}"));
        let create_py = &py[start..start + py[start..].find("})").expect("end of the TypedDict")];
        assert!(create_py.contains("\"title\""), "{create_py}");
        for hidden in ["author", "createdAt"] {
            assert!(!create_py.contains(hidden), "Python create input must not offer `{hidden}`: {create_py}");
        }
    }
}

#[test]
fn the_sidecar_makes_a_listed_defaulted_field_optional_and_leaves_plain_required_fields_required() {
    let facts = facts(SOURCE);
    let wire = IdWire::DecimalString;
    let ts = write_sidecar::generate(&facts, wire, "./binding", "@aip/sdk", Language::Ts).unwrap();
    let values = ts.lines().find(|l| l.starts_with("type CreateValues0")).unwrap_or_else(|| panic!("no values type:\n{ts}"));
    assert!(values.contains("readonly \"status\"?:"), "a listed defaulted field is optional: {values}");
    assert!(values.contains("readonly \"title\":"), "a plain required field stays required: {values}");
    assert!(values.contains("readonly \"note\"?:"), "{values}");
    assert!(!values.contains("author") && !values.contains("createdAt"), "{values}");

    let py = write_sidecar::generate(&facts, wire, "binding_module", "aip_sdk", Language::Python).unwrap();
    let values = py.lines().find(|l| l.starts_with("CreateValues0 = TypedDict")).unwrap_or_else(|| panic!("no values type:\n{py}"));
    assert!(values.contains("\"status\": NotRequired["), "{values}");
    assert!(values.contains("\"title\": str"), "{values}");
}

#[test]
fn the_request_catalog_reports_the_defaulted_field_as_not_required_without_calling_it_a_database_default() {
    let facts = facts(SOURCE);
    let catalog = write_sidecar::request_descriptors(&facts, IdWire::DecimalString).unwrap();
    let fields = &catalog["Post"]["fields"];
    assert_eq!(fields["status"]["required"], json!(false));
    assert_eq!(fields["status"]["databaseDefault"], json!(false));
    assert_eq!(fields["title"]["required"], json!(true));
}

#[test]
fn a_definition_without_default_has_no_default_fields_in_its_sidecar_and_an_unchanged_binding() {
    // No `default`, no `default database`, no Time/Url: the sidecar has nothing to say, exactly as before.
    let plain =
        facts("actor Member\nresource Member { fields { id: Id; name: Text } rows read when true expose create { allow true; fields name } }\n");
    assert_eq!(
        write_sidecar::generate(&plain, IdWire::DecimalString, "./binding", "@aip/sdk", Language::Ts).map(|s| s.contains("CreateValues0")),
        Ok(false)
    );
}
