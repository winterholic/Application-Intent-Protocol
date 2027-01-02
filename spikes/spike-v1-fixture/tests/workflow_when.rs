//! BIZ-01 (workflow half): a workflow step may declare `when <condition>` over the workflow input and the outputs of the
//! steps it follows. The facts key exists only on a step that declares one, the contract is the same in all five authoring
//! forms, and every illegal read is refused at definition time.
use serde_json::{json, Value};
use spike_v1_fixture::{digest, load_str, Form};

const CHILDREN: &str = r#"
actor principal
operation job reserveStock {
  input { id: Int }
  output { qty: Int; note: Text? }
  allow actor != null
  effect none
  deadline 30s
  implementation "wf.reserve"
}
operation job expedite {
  input { id: Int }
  output { done: Bool }
  allow actor != null
  effect none
  deadline 30s
  implementation "wf.expedite"
}
operation job shipOrder {
  input { id: Int; express: Bool }
  output { shipped: Bool }
  allow actor != null
  effect none
  deadline 30s
  implementation "wf.ship"
}
"#;

const FLOW: &str = r#"
operation job fulfil {
  input { id: Int; express: Bool; tier: Text(1..10) }
  output { qty: Int }
  allow actor != null
  effect none
  workflow {
    step reserve { operation reserveStock; with { id: input.id } }
    step side { operation reserveStock; with { id: input.id } }
    step rush {
      after reserve
      when input.express = true and reserve.qty >= 10 and not (input.tier in ("gold", "silver")) or reserve.note = null
      operation expedite
      with { id: input.id }
    }
    step ship { after reserve, rush; operation shipOrder; with { id: input.id; express: input.express } }
    result { qty: reserve.qty }
  }
}
"#;

fn source() -> String {
    format!("{CHILDREN}{FLOW}")
}

/// Written out as text: step order is meaningful, and a `serde_json` map would sort the keys.
fn host() -> &'static str {
    r#"{"actor":"principal","resources":{},"operations":{
        "reserveStock":{"kind":"job","input":{"id":"Int"},"output":{"qty":"Int","note":"Text?"},"allow":"actor != null","effect":"none","deadline":"30s","implementation":"wf.reserve"},
        "expedite":{"kind":"job","input":{"id":"Int"},"output":{"done":"Bool"},"allow":"actor != null","effect":"none","deadline":"30s","implementation":"wf.expedite"},
        "shipOrder":{"kind":"job","input":{"id":"Int","express":"Bool"},"output":{"shipped":"Bool"},"allow":"actor != null","effect":"none","deadline":"30s","implementation":"wf.ship"},
        "fulfil":{"kind":"job","input":{"id":"Int","express":"Bool","tier":"Text(1..10)"},"output":{"qty":"Int"},"allow":"actor != null","effect":"none","workflow":{
            "steps":{
                "reserve":{"operation":"reserveStock","with":{"id":"input.id"}},
                "side":{"operation":"reserveStock","with":{"id":"input.id"}},
                "rush":{"after":["reserve"],"when":"input.express = true and reserve.qty >= 10 and not (input.tier in (\"gold\", \"silver\")) or reserve.note = null","operation":"expedite","with":{"id":"input.id"}},
                "ship":{"after":["reserve","rush"],"operation":"shipOrder","with":{"id":"input.id","express":"input.express"}}
            },
            "result":{"qty":"reserve.qty"}}}
    }}"#
}

fn wrapped(form: Form, source: &str, host: &str) -> String {
    match form {
        Form::A => source.to_owned(),
        Form::ETs => format!("import {{ aip }} from '@aip/define'; export default aip`{source}`;"),
        Form::EPy => format!("from aip.define import aip\nSPEC = aip(\"\"\"{source}\"\"\")"),
        Form::HTs => format!("import {{ define }} from '@aip/define'; export const spec = define({host});"),
        Form::HPy => format!("from aip.define import define\nSPEC = define({host})"),
    }
}

const FORMS: [Form; 5] = [Form::A, Form::ETs, Form::EPy, Form::HTs, Form::HPy];

#[test]
fn a_step_when_has_one_contract_in_all_five_forms() {
    let (source, host) = (source(), host());
    let mut canonical: Option<Value> = None;
    for form in FORMS {
        let loaded = load_str(&wrapped(form, &source, host), form).unwrap_or_else(|e| panic!("{form:?}: {e:?}"));
        let facts = loaded.execution;
        let steps = &facts["operations"]["fulfil"]["workflow"]["steps"];
        // Only the step that declared a condition carries the key.
        for index in [0, 1, 3] {
            assert!(steps[index].get("when").is_none(), "{form:?}: step {index} declared no when");
        }
        let when = &steps[2]["when"];
        assert!(when["any"].is_array(), "{form:?}: {when}");
        let and = &when["any"][0]["all"];
        assert_eq!(and[0], json!({"compare": {"op": "=", "left": {"path": ["input", "express"]}, "right": {"literal": true}}}), "{form:?}");
        assert_eq!(and[1], json!({"compare": {"op": ">=", "left": {"path": ["reserve", "qty"]}, "right": {"literal": 10}}}), "{form:?}");
        assert_eq!(
            and[2],
            json!({"negate": {"oneOf": {"left": {"path": ["input", "tier"]}, "items": [{"literal": "gold"}, {"literal": "silver"}]}}}),
            "{form:?}"
        );
        assert_eq!(when["any"][1], json!({"nullTest": {"path": ["reserve", "note"]}}), "{form:?}");
        match &canonical {
            Some(expected) => {
                assert_eq!(&facts, expected, "{form:?}");
                assert_eq!(digest(&facts), digest(expected), "{form:?}: digest");
            }
            None => canonical = Some(facts),
        }
    }
}

#[test]
fn a_definition_without_when_keeps_its_facts_and_digest() {
    let plain = source()
        .replace("      when input.express = true and reserve.qty >= 10 and not (input.tier in (\"gold\", \"silver\")) or reserve.note = null\n", "");
    assert_ne!(plain, source());
    let facts = load_str(&plain, Form::A).unwrap().execution;
    for step in facts["operations"]["fulfil"]["workflow"]["steps"].as_array().unwrap() {
        assert!(step.get("when").is_none(), "no declaration, no fact: {step}");
    }
    // Adding the declaration is the only difference between the two compiled definitions.
    let mut with_when = load_str(&source(), Form::A).unwrap().execution;
    assert_ne!(digest(&with_when), digest(&facts));
    with_when["operations"]["fulfil"]["workflow"]["steps"][2].as_object_mut().unwrap().remove("when");
    assert_eq!(with_when, facts);
}

fn refused(edit: impl Fn(&str) -> String) -> String {
    let text = edit(&source());
    assert_ne!(text, source(), "the seed must change the source");
    match load_str(&text, Form::A) {
        Ok(_) => panic!("accepted:\n{text}"),
        Err(diags) => diags.iter().map(|d| format!("{} {}", d.code, d.msg)).collect::<Vec<_>>().join("\n"),
    }
}

const WHEN: &str = "when input.express = true and reserve.qty >= 10 and not (input.tier in (\"gold\", \"silver\")) or reserve.note = null";

#[test]
fn an_illegal_read_or_an_ill_typed_condition_is_refused_with_a_reason() {
    type Edit = Box<dyn Fn(&str) -> String>;
    let cases: Vec<(&str, Edit, &str, &str)> = vec![
        (
            "a guard reads the output of a step that is not an ancestor",
            Box::new(|s| s.replace(WHEN, "when side.qty >= 10")),
            "DEF.UNKNOWN_SYMBOL",
            "side",
        ),
        (
            "a guard reads the output of a step that follows it",
            Box::new(|s| s.replace(WHEN, "when ship.shipped = true")),
            "DEF.UNKNOWN_SYMBOL",
            "ship",
        ),
        ("a guard reads an input that is not declared", Box::new(|s| s.replace(WHEN, "when input.nope = true")), "DEF.UNKNOWN_SYMBOL", "nope"),
        (
            "a guard reads an output field the step does not have",
            Box::new(|s| s.replace(WHEN, "when reserve.missing = 1")),
            "DEF.UNKNOWN_SYMBOL",
            "missing",
        ),
        (
            "a later step binds the output of a step that may be bypassed",
            Box::new(|s| s.replace("with { id: input.id; express: input.express } }", "with { id: input.id; express: rush.done } }")),
            "DEF.UNSUPPORTED",
            "rush.done",
        ),
        (
            "a later guard reads the output of a step that may be bypassed",
            Box::new(|s| {
                s.replace(
                    "    result {",
                    "    step audit { after rush; when rush.done = true; operation expedite; with { id: input.id } }\n    result {",
                )
            }),
            "DEF.UNSUPPORTED",
            "rush.done",
        ),
        (
            "the result reads the output of a step that may be bypassed",
            Box::new(|s| {
                s.replace(
                    "output { qty: Int }\n  allow actor != null\n  effect none\n  workflow",
                    "output { qty: Int; d: Bool }\n  allow actor != null\n  effect none\n  workflow",
                )
                .replace("result { qty: reserve.qty }", "result { qty: reserve.qty; d: rush.done }")
            }),
            "DEF.UNSUPPORTED",
            "rush.done",
        ),
        ("comparing different types", Box::new(|s| s.replace(WHEN, "when input.id = true")), "DEF.TYPE_MISMATCH", "Int"),
        ("a bare non-Bool value as a condition", Box::new(|s| s.replace(WHEN, "when input.id")), "DEF.TYPE_MISMATCH", "Bool"),
        ("ordering on a Bool", Box::new(|s| s.replace(WHEN, "when input.express > true")), "DEF.TYPE_MISMATCH", "Int"),
        ("ordering against null", Box::new(|s| s.replace(WHEN, "when reserve.note > null")), "DEF.TYPE_MISMATCH", "null"),
        ("arithmetic in a condition", Box::new(|s| s.replace(WHEN, "when input.id + 1 > 2")), "DEF.UNSUPPORTED", "when"),
        ("the clock in a condition", Box::new(|s| s.replace(WHEN, "when now > 1")), "DEF.UNSUPPORTED", "when"),
        ("the each variable is not a value of a condition", Box::new(|s| s.replace(WHEN, "when url = \"a\"")), "DEF.UNKNOWN_SYMBOL", "url"),
        (
            "a list in a condition",
            Box::new(|s| {
                s.replace(
                    "input { id: Int; express: Bool; tier: Text(1..10) }",
                    "input { id: Int; express: Bool; tier: Text(1..10); ids: List(Int,4) }",
                )
                .replace(WHEN, "when input.ids = 1")
            }),
            "DEF.TYPE_MISMATCH",
            "List",
        ),
        ("when twice on one step", Box::new(|s| s.replace(WHEN, &format!("{WHEN}\n      when input.express = true"))), "DEF.DUPLICATE", "when"),
    ];
    for (label, edit, code, needle) in cases {
        let reason = refused(edit);
        assert!(reason.contains(code) && reason.contains(needle), "{label}: expected {code} `{needle}` in\n{reason}");
    }
}

#[test]
fn the_same_refusals_hold_in_the_host_literal_forms() {
    for form in [Form::HTs, Form::HPy] {
        for (label, from, to, code) in [
            ("undeclared input", "input.express = true and reserve.qty", "input.nope = true and reserve.qty", "DEF.UNKNOWN_SYMBOL"),
            ("non-ancestor output", "input.express = true and reserve.qty", "side.qty >= 1 and reserve.qty", "DEF.UNKNOWN_SYMBOL"),
            ("bypassable output", "\"express\":\"input.express\"", "\"express\":\"rush.done\"", "DEF.UNSUPPORTED"),
        ] {
            let host = host().replace(from, to);
            assert_ne!(host, self::host(), "{label}: the seed must change the source");
            let errors = load_str(&wrapped(form, &source(), &host), form).err().unwrap_or_else(|| panic!("{form:?} {label}: accepted"));
            assert!(errors.iter().any(|d| d.code == code), "{form:?} {label}: {errors:?}");
        }
        // Step keys stay closed: a misspelt `when` is an unknown key, never a silently unconditional step.
        let misspelt = host().replace("\"when\":", "\"whn\":");
        let errors = load_str(&wrapped(form, &source(), &misspelt), form).err().expect("unknown key");
        assert!(errors.iter().any(|d| d.code == "DEF.UNKNOWN_KEY" || d.code == "DEF.H_SHAPE" || d.code == "DEF.PARSE_UNKNOWN_KEY"), "{errors:?}");
    }
}

#[test]
fn a_wait_step_and_an_each_step_may_carry_a_condition() {
    let text = format!(
        "{CHILDREN}
operation job review {{
  input {{ id: Int; ask: Bool; ids: List(Int,4) }}
  output {{ qty: Int }}
  allow actor != null
  effect none
  workflow {{
    step reserve {{ operation reserveStock; with {{ id: input.id }} }}
    step gate {{ after reserve; when input.ask; wait ok timeout 1 hours; payload {{ approved: Bool }}; allow actor != null }}
    step fan {{ after reserve; when reserve.qty > 0; each input.ids as item max 2; operation expedite; with {{ id: item }} }}
    result {{ qty: reserve.qty }}
  }}
}}
"
    );
    let facts = load_str(&text, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    let steps = &facts["operations"]["review"]["workflow"]["steps"];
    assert_eq!(steps[1]["when"], json!({"truth": {"path": ["input", "ask"]}}));
    assert_eq!(steps[2]["when"]["compare"]["op"], ">");
}
