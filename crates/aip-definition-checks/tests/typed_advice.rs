//! Verify the typed product API and the historical JSON adapter against one definition.
#[test]
fn typed_and_legacy_advice_are_identical() {
    use aip_definition::Form;
    use aip_definition_checks::{analyze_advisories, check_definition, load_checked, CheckOptions};
    use serde_json::json;
    let source = "actor principal\nresource Item { fields { id: Id; large: Int(0..9223372036854775807); safe: Int(-9007199254740991..9007199254740991); unbounded: Int } rows read when true }";
    let mut prev = None;
    for development_advice in [false, true] {
        let opts = CheckOptions { development_advice };
        let typed = check_definition(source, Form::A, opts).expect("typed");
        let json = load_checked(source, Form::A, &json!({"devChecks":development_advice})).expect("legacy");
        assert_eq!(typed.output.execution, json.output.execution);
        assert_eq!(typed.advisories, json.advisories);
        assert_eq!(typed.advisories, analyze_advisories(&typed.output, opts));
        let count = typed.advisories.iter().filter(|a| a.code == "DEF.ADVISORY_INT_JS_PRECISION").count();
        assert_eq!(count, if development_advice { 1 } else { 0 });
        if let Some(p) = prev {
            assert_eq!(p, typed.output.execution);
        }
        prev = Some(typed.output.execution);
    }
    assert!(check_definition("not a definition", Form::A, CheckOptions::default()).is_err());
    assert!(load_checked(source, Form::A, &json!({"unknown":true})).is_err());
}
