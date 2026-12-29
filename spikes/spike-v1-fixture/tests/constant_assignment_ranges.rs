use serde_json::json;
use spike_v1_fixture::{digest, load_str, Form};

#[derive(Clone, Copy)]
struct Case<'a> {
    direct_text: &'a str,
    direct_int: &'a str,
    create_text: &'a str,
    create_int: &'a str,
    update_text: &'a str,
    update_int: &'a str,
    match_int: &'a str,
}

const BASE: Case<'static> = Case {
    direct_text: r#""한😀a""#,
    direct_int: "5",
    create_text: r#""가""#,
    create_int: "1",
    update_text: r#""é""#,
    update_int: "5",
    match_int: "1",
};

fn sources(c: Case<'_>) -> Vec<(Form, String)> {
    let assignments = format!(
        "finished = true, label = {}, quota = {}, note = null",
        c.direct_text, c.direct_int
    );
    let create = format!(
        "batch = this.id; label = {}; quota = {}",
        c.create_text, c.create_int
    );
    let updates = format!("label = {}; quota = {}", c.update_text, c.update_int);
    let text = format!(
        r#"actor principal
resource Batch {{
  fields {{ id: Id; finished: Bool; label: Text(1..3); quota: Int(1..5); sourceLabel: Text; sourceQuota: Int; note: Text(1..3)? }}
  transition finish {{
    from finished = false
    to {assignments}
    allow actor != null
    create Ledger {{ {create} }}
    update Ledger where batch = this.id and quota = {} {{ {updates} }}
  }}
  expose apply finish {{ target id; bulk maxRows 1 }}
}}
resource Ledger {{ fields {{ id: Id; batch: Batch; label: Text(1..3); quota: Int(1..5) }} }}
"#,
        c.match_int
    );
    let object = json!({
        "actor": "principal",
        "resources": {
            "Batch": {
                "fields": {
                    "id":"Id", "finished":"Bool", "label":"Text(1..3)", "quota":"Int(1..5)",
                    "sourceLabel":"Text", "sourceQuota":"Int", "note":"Text(1..3)?"
                },
                "transitions": {
                    "finish": {
                        "from":"finished = false",
                        "to":assignments,
                        "allow":"actor != null",
                        "effects":[
                            {"create":"Ledger","values":{"batch":"this.id","label":c.create_text,"quota":c.create_int}},
                            {"update":"Ledger","where":{"batch":"this.id","quota":c.match_int},
                             "values":{"label":c.update_text,"quota":c.update_int}}
                        ]
                    }
                },
                "exposeApply":{"finish":{"target":["id"],"bulkMaxRows":1}}
            },
            "Ledger":{"fields":{"id":"Id","batch":"Batch","label":"Text(1..3)","quota":"Int(1..5)"}}
        }
    });
    let block = text.replace('\\', "\\\\");
    let wrapped = vec![
        (
            Form::ETs,
            format!("import {{ aip }} from '@aip/define'; export default aip\x60{block}\x60;"),
        ),
        (
            Form::EPy,
            format!("from aip.define import aip\nSPEC = aip(\"\"\"{block}\"\"\")"),
        ),
        (
            Form::HTs,
            format!(
                "import {{ define }} from '@aip/define'; export const spec = define({object});"
            ),
        ),
        (
            Form::HPy,
            format!("from aip.define import define\nSPEC = define({object})"),
        ),
    ];
    std::iter::once((Form::A, text)).chain(wrapped).collect()
}

fn assert_facts_equal(c: Case<'_>) {
    let mut expected = None;
    for (form, source) in sources(c) {
        let facts = load_str(&source, form)
            .unwrap_or_else(|errors| panic!("{form:?}: {errors:?}"))
            .execution;
        let effect = &facts["resources"]["Batch"]["transitions"]["finish"]["effects"];
        assert_eq!(effect.as_array().unwrap().len(), 2);
        if let Some(canonical) = &expected {
            assert_eq!(&facts, canonical, "{form:?}");
            assert_eq!(digest(&facts), digest(canonical));
        } else {
            expected = Some(facts);
        }
    }
}

fn assert_range_error(c: Case<'_>, detail: &str) {
    for (form, source) in sources(c) {
        let errors = load_str(&source, form)
            .err()
            .unwrap_or_else(|| panic!("{form:?} accepted an out-of-range assignment: {detail}"));
        assert!(
            errors
                .iter()
                .any(|error| error.code == "DEF.BAD_RANGE" && error.msg.contains(detail)),
            "{form:?}: {errors:?}"
        );
    }
}

#[test]
fn valid_constant_assignments_keep_identical_facts_in_five_forms() {
    // Upper and lower bounds are inclusive. Korean, astral and combining
    // code points are counted as characters rather than UTF-8 bytes.
    assert_facts_equal(BASE);
}

#[test]
fn direct_bounded_text_constants_fail_early_like_existing_int_constants() {
    assert_range_error(
        Case {
            direct_int: "6",
            ..BASE
        },
        "\x60quota\x60 = 6은 범위 1..5 밖",
    );
    for text in [r#""""#, r#""가😀ab""#] {
        assert_range_error(
            Case {
                direct_text: text,
                ..BASE
            },
            "\x60label\x60의 길이",
        );
    }
}

#[test]
fn create_effect_constant_bounds_are_checked_without_missing_field_cascade() {
    for c in [
        Case {
            create_text: r#""""#,
            ..BASE
        },
        Case {
            create_text: r#""가😀ab""#,
            ..BASE
        },
        Case {
            create_int: "0",
            ..BASE
        },
        Case {
            create_int: "6",
            ..BASE
        },
    ] {
        for (form, source) in sources(c) {
            let errors = load_str(&source, form).err().unwrap_or_else(|| {
                panic!("{form:?} accepted an out-of-range create effect constant")
            });
            assert!(
                errors.iter().any(|error| error.code == "DEF.BAD_RANGE"
                    && error.msg.contains("create \x60Ledger.")),
                "{form:?}: {errors:?}"
            );
            assert!(
                !errors.iter().any(|error| error.code == "DEF.MISSING_ITEM"),
                "{form:?}: {errors:?}"
            );
        }
    }
}

#[test]
fn update_effect_constant_bounds_are_checked() {
    for c in [
        Case {
            update_text: r#""""#,
            ..BASE
        },
        Case {
            update_text: r#""가😀ab""#,
            ..BASE
        },
        Case {
            update_int: "0",
            ..BASE
        },
        Case {
            update_int: "6",
            ..BASE
        },
    ] {
        assert_range_error(c, "update \x60Ledger.");
    }
}

#[test]
fn dynamic_values_and_match_predicates_keep_existing_semantics() {
    assert_facts_equal(Case {
        direct_text: "sourceLabel",
        direct_int: "sourceQuota",
        create_text: "sourceLabel",
        create_int: "sourceQuota",
        update_text: "sourceLabel",
        update_int: "sourceQuota",
        match_int: "6",
    });
}

#[test]
fn effect_type_errors_are_not_relabelled_as_range_errors() {
    for (form, source) in sources(Case {
        create_text: "6",
        ..BASE
    }) {
        let errors = load_str(&source, form).err().expect("wrong literal type");
        assert!(
            errors.iter().any(|error| error.code == "DEF.TYPE_MISMATCH"),
            "{form:?}: {errors:?}"
        );
        assert!(
            !errors.iter().any(|error| error.code == "DEF.BAD_RANGE"),
            "{form:?}: {errors:?}"
        );
    }
}
