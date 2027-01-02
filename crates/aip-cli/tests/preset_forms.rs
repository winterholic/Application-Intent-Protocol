//! DEFAULT-02: named `budget` presets and name-list `expose apply` are compile-time expansion only. In every authoring form
//! the named definition has the same execution facts, metadata and digest as the hand-expanded one, and the refusals
//! (unknown preset, widening override, duplicate preset, unknown or repeated transition in a list) are the same in every form.
use serde_json::{Value, json};
use spike_v1_fixture::{Form, digest, load_str};

const FORMS: [Form; 5] = [Form::A, Form::ETs, Form::EPy, Form::HTs, Form::HPy];

/// What differs between the named and the hand-expanded definition, and the seeded mistakes.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Named,
    Expanded,
    UnknownPreset,
    Widening,
    DuplicatePreset,
    UnknownTransition,
    RepeatedTransition,
}

const PRESET: &str = "rows 100; depth 1; deadline 2s; cost 1000";

fn text(mode: Mode) -> String {
    let named = mode != Mode::Expanded;
    let mut out = String::from("actor principal\n");
    if named {
        out.push_str(&format!("budget Standard {{ {PRESET} }}\n"));
    }
    if mode == Mode::DuplicatePreset {
        out.push_str("budget Standard { rows 10; depth 1; deadline 1s; cost 10 }\n");
    }
    let post_budget = match mode {
        Mode::Expanded => format!("budget {{ {PRESET} }}"),
        Mode::UnknownPreset => "budget Standrd".to_string(),
        _ => "budget Standard".to_string(),
    };
    let lot_budget = match mode {
        Mode::Expanded => "budget { rows 50; depth 1; deadline 2s; cost 400 }".to_string(),
        Mode::Widening => "budget Standard { rows 500 }".to_string(),
        _ => "budget Standard { rows 50; cost 400 }".to_string(),
    };
    let post_apply = match mode {
        Mode::Expanded => "expose apply publish { target id; bulk maxRows 1 }\n expose apply archive { target id; bulk maxRows 1 }\n expose apply restore { target id; bulk maxRows 1 }".to_string(),
        Mode::UnknownTransition => "expose apply publish, archive, restor { target id; bulk maxRows 1 }".to_string(),
        Mode::RepeatedTransition => "expose apply publish, archive, publish, restore { target id; bulk maxRows 1 }".to_string(),
        _ => "expose apply publish, archive, restore { target id; bulk maxRows 1 }".to_string(),
    };
    let lot_apply = if named {
        "expose apply ship, recall { target id; bulk maxRows 5 }".to_string()
    } else {
        "expose apply ship { target id; bulk maxRows 5 }\n expose apply recall { target id; bulk maxRows 5 }".to_string()
    };
    out.push_str(&format!(
        r#"resource Post {{
 fields {{ id: Id; published: Bool; archived: Bool }}
 rows read when true
 transition publish {{ from published = false; to published = true; allow true }}
 transition archive {{ from archived = false; to archived = true; allow true }}
 transition restore {{ from archived = true; to archived = false; allow true }}
 {post_apply}
 expose read {{ select id, published, archived; sort id; {post_budget} }}
}}
resource Lot {{
 fields {{ id: Uuid; level: Int; shipped: Bool; recalled: Bool }}
 rows read when level >= 0
 transition ship {{ from shipped = false; to shipped = true; allow true }}
 transition recall {{ from recalled = false; to recalled = true; allow true }}
 {lot_apply}
 expose read {{ select id, level; sort id; {lot_budget} }}
}}
"#
    ));
    out
}

fn host(mode: Mode) -> Value {
    let named = mode != Mode::Expanded;
    let mut host = json!({"actor": "principal", "resources": {}});
    if named {
        host["budgets"] = json!({"Standard": {"rows": 100, "depth": 1, "deadline": "2s", "cost": 1000}});
    }
    let post_budget = match mode {
        Mode::Expanded => json!({"rows": 100, "depth": 1, "deadline": "2s", "cost": 1000}),
        Mode::UnknownPreset => json!("Standrd"),
        _ => json!("Standard"),
    };
    let lot_budget = match mode {
        Mode::Expanded => json!({"rows": 50, "depth": 1, "deadline": "2s", "cost": 400}),
        Mode::Widening => json!({"use": "Standard", "rows": 500}),
        _ => json!({"use": "Standard", "rows": 50, "cost": 400}),
    };
    let mut post = json!({
        "fields": {"id": "Id", "published": "Bool", "archived": "Bool"}, "rows": "true",
        "transitions": {
            "publish": {"from": "published = false", "to": "published = true", "allow": "true"},
            "archive": {"from": "archived = false", "to": "archived = true", "allow": "true"},
            "restore": {"from": "archived = true", "to": "archived = false", "allow": "true"}
        },
        "read": {"select": ["id", "published", "archived"], "sort": ["id"], "budget": post_budget}
    });
    match mode {
        Mode::Expanded => {
            post["exposeApply"] = json!({
                "publish": {"target": ["id"], "bulkMaxRows": 1},
                "archive": {"target": ["id"], "bulkMaxRows": 1},
                "restore": {"target": ["id"], "bulkMaxRows": 1}
            })
        }
        Mode::UnknownTransition => {
            post["exposeApplyGroups"] = json!([{"transitions": ["publish", "archive", "restor"], "target": ["id"], "bulkMaxRows": 1}])
        }
        Mode::RepeatedTransition => {
            post["exposeApplyGroups"] = json!([{"transitions": ["publish", "archive", "publish", "restore"], "target": ["id"], "bulkMaxRows": 1}])
        }
        _ => post["exposeApplyGroups"] = json!([{"transitions": ["publish", "archive", "restore"], "target": ["id"], "bulkMaxRows": 1}]),
    }
    let mut lot = json!({
        "fields": {"id": "Uuid", "level": "Int", "shipped": "Bool", "recalled": "Bool"}, "rows": "level >= 0",
        "transitions": {
            "ship": {"from": "shipped = false", "to": "shipped = true", "allow": "true"},
            "recall": {"from": "recalled = false", "to": "recalled = true", "allow": "true"}
        },
        "read": {"select": ["id", "level"], "sort": ["id"], "budget": lot_budget}
    });
    if named {
        lot["exposeApplyGroups"] = json!([{"transitions": ["ship", "recall"], "target": ["id"], "bulkMaxRows": 5}]);
    } else {
        lot["exposeApply"] = json!({"ship": {"target": ["id"], "bulkMaxRows": 5}, "recall": {"target": ["id"], "bulkMaxRows": 5}});
    }
    host["resources"] = json!({"Post": post, "Lot": lot});
    host
}

fn source(form: Form, mode: Mode) -> String {
    match form {
        Form::A => text(mode),
        Form::ETs => format!("import {{ aip }} from '@aip/define';\nexport default aip`{}`;", text(mode)),
        Form::EPy => format!("from aip.define import aip\nSPEC = aip(\"\"\"{}\"\"\")", text(mode)),
        Form::HTs => format!("import {{ define }} from '@aip/define';\nexport const spec = define({});", host(mode)),
        Form::HPy => format!("from aip.define import define\nSPEC = define({})", host(mode)),
    }
}

fn is_h(form: Form) -> bool {
    matches!(form, Form::HTs | Form::HPy)
}

fn facts(form: Form, mode: Mode) -> (Value, Value) {
    let loaded = load_str(&source(form, mode), form)
        .unwrap_or_else(|d| panic!("{form:?}: {:?}", d.iter().map(|d| format!("{} {}", d.code, d.msg)).collect::<Vec<_>>()));
    (loaded.execution, loaded.metadata)
}

fn refused(form: Form, mode: Mode) -> Vec<&'static str> {
    load_str(&source(form, mode), form).err().unwrap_or_else(|| panic!("{form:?}: accepted")).iter().map(|d| d.code).collect()
}

#[test]
fn named_and_expanded_have_identical_facts_metadata_and_digest_in_all_five_forms() {
    let expected = facts(Form::A, Mode::Expanded);
    for form in FORMS {
        let expanded = facts(form, Mode::Expanded);
        let named = facts(form, Mode::Named);
        assert_eq!(expanded, expected, "expanded {form:?} equals the A form");
        assert_eq!(named, expected, "named {form:?} equals the expanded definition");
        assert_eq!(serde_json::to_string(&named.0).unwrap(), serde_json::to_string(&expected.0).unwrap(), "{form:?}: bytes");
        assert_eq!(digest(&named.0), digest(&expected.0), "{form:?}: digest");
    }
}

#[test]
fn the_preset_reaches_both_domains_with_the_override_applied() {
    let (facts, _) = facts(Form::A, Mode::Named);
    assert_eq!(facts["resources"]["Post"]["exposeRead"]["budget"]["rows"], 100);
    assert_eq!(facts["resources"]["Lot"]["exposeRead"]["budget"]["rows"], 50);
    assert_eq!(facts["resources"]["Lot"]["exposeRead"]["budget"]["cost"], 400);
    assert_eq!(facts["resources"]["Lot"]["exposeRead"]["budget"]["depth"], 1);
    assert_eq!(facts["resources"]["Post"]["exposeApply"].as_object().unwrap().len(), 3);
    assert_eq!(facts["resources"]["Lot"]["exposeApply"]["recall"]["bulkMaxRows"], 5);
}

#[test]
fn an_unknown_preset_is_refused_in_all_five_forms() {
    for form in FORMS {
        assert_eq!(refused(form, Mode::UnknownPreset), ["DEF.UNKNOWN_SYMBOL"], "{form:?}");
    }
}

#[test]
fn a_widening_override_is_refused_in_all_five_forms() {
    for form in FORMS {
        assert_eq!(refused(form, Mode::Widening), ["DEF.BUDGET_WIDENS_PRESET"], "{form:?}");
    }
}

#[test]
fn a_name_list_with_an_unknown_transition_is_refused_in_all_five_forms() {
    for form in FORMS {
        assert_eq!(refused(form, Mode::UnknownTransition), ["DEF.UNKNOWN_SYMBOL"], "{form:?}");
    }
}

#[test]
fn a_repeated_name_in_a_list_is_refused_in_all_five_forms() {
    for form in FORMS {
        assert_eq!(refused(form, Mode::RepeatedTransition), ["DEF.DUPLICATE"], "{form:?}");
    }
}

#[test]
fn a_preset_declared_twice_is_refused_in_the_text_forms() {
    for form in FORMS.into_iter().filter(|f| !is_h(*f)) {
        assert_eq!(refused(form, Mode::DuplicatePreset), ["DEF.DUPLICATE"], "{form:?}");
    }
}

#[test]
fn h_form_keys_are_closed() {
    // A misspelt key of the new shapes is an error like every other unknown H key, not a silently ignored entry.
    for (from, to) in [("\"use\":\"Standard\"", "\"usee\":\"Standard\""), ("\"transitions\":[\"", "\"transition\":[\"")] {
        let src = source(Form::HTs, Mode::Named).replace(from, to);
        assert_ne!(src, source(Form::HTs, Mode::Named), "the seed must change the source: {from}");
        let errors = load_str(&src, Form::HTs).err().expect("unknown key");
        assert!(errors.iter().any(|d| d.code == "DEF.UNKNOWN_KEY" || d.code == "DEF.MISSING_ITEM"), "{errors:?}");
    }
}
