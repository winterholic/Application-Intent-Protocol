//! JOB-12 definition syntax: `queue name` on `operation job`, one contract in all five authoring forms, additive facts and
//! fail-closed diagnostics.
use spike_v1_fixture::{load_str, Form};

const SOURCE: &str = r#"
actor principal
operation job charge {
  input { order: Int }
  output { ok: Bool }
  allow actor != null
  effect none
  deadline 30s
  implementation "pay.charge"
  priority high
  queue payments
}
operation job report {
  input { month: Int }
  output { rows: Int }
  allow actor != null
  effect none
  deadline 30s
  implementation "rep.build"
}
"#;

fn host() -> &'static str {
    r#"{"actor":"principal","resources":{},"operations":{
        "charge":{"kind":"job","input":{"order":"Int"},"output":{"ok":"Bool"},"allow":"actor != null","effect":"none","deadline":"30s",
            "implementation":"pay.charge","priority":"high","queue":"payments"},
        "report":{"kind":"job","input":{"month":"Int"},"output":{"rows":"Int"},"allow":"actor != null","effect":"none","deadline":"30s",
            "implementation":"rep.build"}
    }}"#
}

#[test]
fn queue_has_one_contract_in_all_five_forms() {
    let mut canonical = None;
    for (form, wrapped) in [
        (Form::A, SOURCE.to_string()),
        (Form::ETs, format!("import {{ aip }} from '@aip/define'; export default aip`{SOURCE}`;")),
        (Form::EPy, format!("from aip.define import aip\nSPEC = aip(\"\"\"{SOURCE}\"\"\")")),
        (Form::HTs, format!("import {{ define }} from '@aip/define'; export const spec = define({});", host())),
        (Form::HPy, format!("from aip.define import define\nSPEC = define({})", host())),
    ] {
        let facts = load_str(&wrapped, form).unwrap_or_else(|e| panic!("{form:?}: {e:?}")).execution;
        assert_eq!(facts["operations"]["charge"]["queue"], "payments", "{form:?}");
        assert_eq!(facts["operations"]["charge"]["priority"], "high", "{form:?}");
        assert!(facts["operations"]["report"].get("queue").is_none(), "no declaration, no fact: existing digests stay ({form:?})");
        if let Some(expected) = &canonical {
            assert_eq!(&facts, expected, "{form:?}");
        } else {
            canonical = Some(facts);
        }
    }
}

#[test]
fn a_definition_without_queue_keeps_its_facts_and_digest() {
    let without = load_str(&SOURCE.replace("  queue payments\n", ""), Form::A).unwrap().execution;
    assert!(without["operations"]["charge"].get("queue").is_none());
    let with = load_str(SOURCE, Form::A).unwrap().execution;
    assert_ne!(spike_v1_fixture::digest(&with), spike_v1_fixture::digest(&without), "a declared queue is part of the contract digest");
}

#[test]
fn malformed_queue_declarations_are_refused() {
    for (what, edit, needle) in [
        ("default is implicit", SOURCE.replace("queue payments", "queue default"), "default"),
        ("uppercase", SOURCE.replace("queue payments", "queue Payments"), "payments"),
        ("too long", SOURCE.replace("queue payments", &format!("queue q{}", "a".repeat(32))), "queue"),
        ("on a read", "actor principal\noperation read r { input { a: Text } output { b: Int } allow actor != null effect none deadline 2s implementation \"x.y\" queue q }".to_string(), "queue"),
    ] {
        let Err(error) = load_str(&edit, Form::A) else { panic!("{what}: accepted") };
        assert!(format!("{error:?}").to_lowercase().contains(&needle.to_lowercase()) || format!("{error:?}").contains("queue"), "{what}: {error:?}");
    }
    let twice = SOURCE.replace("  queue payments\n", "  queue payments\n  queue billing\n");
    assert!(load_str(&twice, Form::A).is_err(), "one queue per job");
}
