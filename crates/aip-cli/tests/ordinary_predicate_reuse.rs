//! Two ordinary resources reuse one named scalar predicate; all authoring forms agree.
use serde_json::{Value, json};
use spike_v1_fixture::{Form, digest, load_str};

const FORMS: [Form; 5] = [Form::A, Form::ETs, Form::EPy, Form::HTs, Form::HPy];

fn source(form: Form, maximum: i32, invalid: bool) -> String {
    let body = format!("n >= 0 and n <= {maximum}");
    let mut text = format!("actor principal\npredicate calibratedLevel(n: Int) = {body}\n");
    let mut host = json!({"actor":"principal", "predicates":{"calibratedLevel":{"params":{"n":"Int"},"body":body}}, "resources":{}});
    for (name, id_kind, value, flag, check, transition) in [
        (
            "GaugeReading",
            "Id",
            "level",
            "recorded",
            "validLevel",
            "record",
        ),
        (
            "ValveSetting",
            "Uuid",
            "opening",
            "inspected",
            "validOpening",
            "inspect",
        ),
    ] {
        let field = if invalid && name == "ValveSetting" {
            "unknownLevel"
        } else {
            value
        };
        let call = format!("calibratedLevel({field})");
        let from = format!("{flag} = false and calibratedLevel({value})");
        let to = format!("{flag} = true");
        text.push_str(&format!(r#"resource {name} {{
 fields {{ id: {id_kind}; {value}: Int; {flag}: Bool }}
 rows read when true
 check {check} when {call}
 transition {transition} {{ from {from}; to {to}; allow true }}
 expose apply {transition} {{ target id; bulk maxRows 1 }}
 expose read {{ select id,{value},{flag}; sort id; budget {{ rows 10; depth 1; cost 100; deadline 1s }} }}
}}
"#));
        host["resources"][name] = json!({
            "fields":{"id":id_kind,(value):"Int",(flag):"Bool"}, "rows":"true",
            "checks":{(check):call}, "transitions":{(transition):{"from":from,"to":to,"allow":"true"}},
            "exposeApply":{(transition):{"target":["id"],"bulkMaxRows":1}},
            "read":{"select":["id",value,flag],"sort":["id"],"budget":{"rows":10,"depth":1,"cost":100,"deadline":"1s"}}
        });
    }
    match form {
        Form::A => text,
        Form::ETs => format!("import {{ aip }} from '@aip/define';\nexport default aip`{text}`;"),
        Form::EPy => format!("from aip.define import aip\nSPEC = aip(\"\"\"{text}\"\"\")"),
        Form::HTs => {
            format!("import {{ define }} from '@aip/define';\nexport const spec = define({host});")
        }
        Form::HPy => format!("from aip.define import define\nSPEC = define({host})"),
    }
}

fn facts(maximum: i32, form: Form) -> (Value, Value) {
    let result = load_str(&source(form, maximum, false), form)
        .unwrap_or_else(|diagnostics| panic!("{form:?}: {diagnostics:?}"));
    (result.execution, result.metadata)
}

#[test]
fn reuse_has_identical_execution_facts_and_metadata_in_all_five_forms() {
    for maximum in [100, 80] {
        let expected = facts(maximum, Form::A);
        for form in FORMS {
            assert_eq!(facts(maximum, form), expected, "{maximum}: {form:?}");
        }
    }
}

#[test]
fn one_shared_predicate_edit_changes_only_one_canonical_fact() {
    let (original, meta) = facts(100, Form::A);
    let (tighter, tighter_meta) = facts(80, Form::A);
    assert_eq!(meta, tighter_meta);
    assert_ne!(digest(&original), digest(&tighter));
    let mut expected = original;
    let path = "/predicates/calibratedLevel/body/and/1/r/lit";
    assert_eq!(expected.pointer(path), Some(&json!(100)));
    *expected.pointer_mut(path).expect("shared bound") = json!(80);
    assert_eq!(expected, tighter);
}

#[test]
fn unknown_field_in_reused_predicate_call_is_refused_in_all_five_forms() {
    for form in FORMS {
        let errors = load_str(&source(form, 100, true), form)
            .err()
            .expect("unresolved operand must fail");
        assert!(
            errors.iter().any(|d| d.code == "DEF.UNRESOLVED_NAME"),
            "{form:?}: {errors:?}"
        );
    }
}
