//! A contextual type modifier must not consume a following ordinary identifier.
use aip_definition::{digest, load_str, Form};
use serde_json::Value;

const FIELDS: &str = r#"
actor principal
resource Preset {
  fields {
    id: Uuid;
    caption: Text;
    default: Bool;
    createdAt: Time default database;
  }
}
"#;
const FIELDS_HOST: &str =
    r#"{"actor":"principal","resources":{"Preset":{"fields":{"id":"Uuid","caption":"Text","default":"Bool","createdAt":"Time default database"}}}}"#;
const PARAMS: &str = r#"
actor principal
operation read preview {
  input {
    caption: Text;
    default: Bool;
  }
  output {
    label: Text;
    default: Bool;
  }
  allow actor != null
  effect none
  deadline 2s
  implementation "preset.preview"
}
"#;
const PARAMS_HOST: &str = r#"{"actor":"principal","resources":{},"operations":{"preview":{"kind":"read","input":{"caption":"Text","default":"Bool"},"output":{"label":"Text","default":"Bool"},"allow":"actor != null","effect":"none","deadline":"2s","implementation":"preset.preview"}}}"#;

fn compile(source: &str, form: Form) -> Value {
    load_str(source, form).unwrap_or_else(|diags| panic!("{form:?}: {diags:?}")).execution
}

fn compare_five(text: &str, host: &str, expected: &Value) {
    for (form, source) in [
        (Form::A, text.to_string()),
        (Form::ETs, format!("import {{ aip }} from '@aip/define'; export default aip`{text}`;")),
        (Form::EPy, format!("from aip.define import aip\nSPEC = aip(\"\"\"{text}\"\"\")")),
        (Form::HTs, format!("import {{ define }} from '@aip/define'; export const spec = define({host});")),
        (Form::HPy, format!("from aip.define import define\nSPEC = define({host})")),
    ] {
        let facts = compile(&source, form);
        assert_eq!(&facts, expected, "{form:?}");
        assert_eq!(digest(&facts), digest(expected), "{form:?}");
    }
}

#[test]
fn existing_delimited_identifier_and_database_modifier_are_valid() {
    let fields = compile(FIELDS, Form::A);
    compare_five(FIELDS, FIELDS_HOST, &fields);
    assert_eq!(fields["resources"]["Preset"]["fields"]["default"]["ty"], "Bool");
    assert!(fields["resources"]["Preset"]["fields"]["default"].get("databaseDefault").is_none());
    assert_eq!(fields["resources"]["Preset"]["fields"]["createdAt"]["databaseDefault"], true);
    assert_eq!(fields["resources"]["Preset"]["fields"]["createdAt"]["ty"], "Time");
    let params = compile(PARAMS, Form::A);
    compare_five(PARAMS, PARAMS_HOST, &params);
    let operation = &params["operations"]["preview"];
    assert_eq!(operation["input"][1], serde_json::json!(["default", "Bool", null]));
    assert_eq!(operation["output"][1], serde_json::json!(["default", "Bool", null]));
}

#[test]
fn ordinary_resource_fields_are_equivalent_without_optional_semicolons() {
    let expected = compile(FIELDS, Form::A);
    compare_five(&FIELDS.replace(';', ""), FIELDS_HOST, &expected);
}

#[test]
fn ordinary_operation_parameters_are_equivalent_without_optional_semicolons() {
    let expected = compile(PARAMS, Form::A);
    compare_five(&PARAMS.replace(';', ""), PARAMS_HOST, &expected);
}

#[test]
fn malformed_database_default_still_reports_an_error() {
    let source = FIELDS.replace("default database", "default someday");
    assert!(load_str(&source, Form::A).is_err());
}
