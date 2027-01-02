//! DEFAULT-02: the same compound policy written three times or more is development advice (never an error, never a fact),
//! reported only with the development checks on, and a named predicate call is not counted.

use serde_json::json;
use spike_v11_dev_checks::load_checked;
use spike_v1_fixture::{digest, Form};

const REPEATED: &str = r#"
actor Member
resource Member {
  fields { id: Id; active: Bool; banned: Bool }
  rows read when true
  transition close { from active = true and banned = false; to active = false; allow true }
  transition ban { from banned = false and active = true; to banned = true; allow true }
  transition mute { from active = true and banned = false; to active = false; allow true }
}
"#;

fn codes(src: &str, options: serde_json::Value) -> Vec<&'static str> {
    load_checked(src, Form::A, &options).expect("advice never rejects").advisories.iter().map(|a| a.code).collect()
}

#[test]
fn reported_with_dev_checks_only() {
    assert!(codes(REPEATED, json!({})).is_empty());
    assert!(codes(REPEATED, json!({"devChecks": false})).is_empty());
    let on = load_checked(REPEATED, Form::A, &json!({"devChecks": true})).expect("accepted");
    let found: Vec<_> = on.advisories.iter().filter(|a| a.code == "DEF.ADVISORY_REPEATED_POLICY").collect();
    assert_eq!(found.len(), 1, "{:?}", on.advisories);
    assert_eq!(found[0].anchor, "resource:Member");
    assert!(found[0].msg.contains("3 times") && found[0].msg.contains("predicate"), "{}", found[0].msg);
}

#[test]
fn the_advice_does_not_change_the_execution_digest() {
    let off = load_checked(REPEATED, Form::A, &json!({})).expect("accepted");
    let on = load_checked(REPEATED, Form::A, &json!({"devChecks": true})).expect("accepted");
    assert_eq!(digest(&off.output.execution), digest(&on.output.execution));
}

#[test]
fn a_predicate_is_the_fix() {
    let fixed = REPEATED
        .replace("from active = true and banned = false", "from live(active, banned)")
        .replace("from banned = false and active = true", "from live(active, banned)")
        .replace("actor Member\n", "actor Member\npredicate live(active: Bool, banned: Bool) = active = true and banned = false\n");
    assert!(codes(&fixed, json!({"devChecks": true})).is_empty(), "{:?}", codes(&fixed, json!({"devChecks": true})));
}

#[test]
fn a_real_definition_with_copied_policies_is_reported_and_unchanged() {
    // The FaceReview porting definition copies compound allow/from expressions across resources.
    let facereview = include_str!("../../../product/tests/fixtures/facereview-mysql/facereview.aip");
    let off = load_checked(facereview, Form::A, &json!({})).expect("accepted");
    let on = load_checked(facereview, Form::A, &json!({"devChecks": true})).expect("accepted");
    assert_eq!(digest(&off.output.execution), digest(&on.output.execution));
    assert!(off.advisories.iter().all(|a| a.code != "DEF.ADVISORY_REPEATED_POLICY"));
    assert!(on.advisories.iter().any(|a| a.code == "DEF.ADVISORY_REPEATED_POLICY"), "{:?}", on.advisories);
}
