//! BIZ-03 definition syntax: `error NAME "msg"` and `require cond else NAME` in transitions and operations. One contract in all
//! five authoring forms, additive facts (a definition without the feature is untouched) and fail-closed diagnostics.
use serde_json::Value;
use spike_v1_fixture::{digest, load_str, Form};

const SOURCE: &str = r#"
actor Member
error NOT_READY "Lot is not ready to ship"
error NO_CREDIT "Not enough credit"
predicate ready(l: Int) = l >= 60
resource Member {
  fields { id: Id; level: Int; secret: Int }
  rows read when true
  field secret read when this = actor
}
resource Lot {
  fields { id: Id; level: Int; shipped: Bool }
  rows read when ready(level)
  transition ship {
    from shipped = false
    require ready(level) else NOT_READY
    require level < 1000 else NOT_READY
    to shipped = true
    allow true
  }
  expose apply ship { target id; bulk maxRows 1 }
}
operation job shipAll {
  input { n: Int }
  output { ok: Bool }
  allow actor != null
  require ready(actor.level) else NOT_READY
  require input.n > 0 else NO_CREDIT
  effect none
  deadline 30s
  implementation "ship.all"
}
"#;

fn host() -> &'static str {
    r#"{"actor":"Member","errors":{"NOT_READY":"Lot is not ready to ship","NO_CREDIT":"Not enough credit"},
    "predicates":{"ready":{"params":{"l":"Int"},"body":"l >= 60"}},
    "resources":{
      "Member":{"fields":{"id":"Id","level":"Int","secret":"Int"},"rows":"true","fieldRead":{"secret":"this = actor"}},
      "Lot":{"fields":{"id":"Id","level":"Int","shipped":"Bool"},"rows":"ready(level)",
        "transitions":{"ship":{"from":"shipped = false","require":[{"when":"ready(level)","else":"NOT_READY"},{"when":"level < 1000","else":"NOT_READY"}],
          "to":"shipped = true","allow":"true"}},
        "exposeApply":{"ship":{"target":["id"],"bulkMaxRows":1}}}},
    "operations":{"shipAll":{"kind":"job","input":{"n":"Int"},"output":{"ok":"Bool"},"allow":"actor != null",
      "require":[{"when":"ready(actor.level)","else":"NOT_READY"},{"when":"input.n > 0","else":"NO_CREDIT"}],
      "effect":"none","deadline":"30s","implementation":"ship.all"}}}"#
}

fn wrap(form: Form, text: &str) -> String {
    match form {
        Form::A => text.to_string(),
        Form::ETs => format!("import {{ aip }} from '@aip/define'; export default aip`{text}`;"),
        Form::EPy => format!("from aip.define import aip\nSPEC = aip(\"\"\"{text}\"\"\")"),
        Form::HTs => format!("import {{ define }} from '@aip/define'; export const spec = define({});", host()),
        Form::HPy => format!("from aip.define import define\nSPEC = define({})", host()),
    }
}

fn facts(text: &str) -> Value {
    load_str(text, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution
}

fn refused(text: &str, code: &str, needle: &str) {
    let Err(errors) = load_str(text, Form::A) else { panic!("accepted: {needle}") };
    assert!(errors.iter().any(|d| d.code == code && d.msg.contains(needle)), "{code} {needle}: {errors:?}");
}

#[test]
fn rule_refusal_has_one_contract_in_all_five_forms() {
    let mut canonical: Option<(Value, Value)> = None;
    for form in [Form::A, Form::ETs, Form::EPy, Form::HTs, Form::HPy] {
        let out = load_str(&wrap(form, SOURCE), form).unwrap_or_else(|e| panic!("{form:?}: {e:?}"));
        let f = &out.execution;
        assert_eq!(f["errors"]["NOT_READY"], "Lot is not ready to ship", "{form:?}");
        let requires = &f["resources"]["Lot"]["transitions"]["ship"]["requires"];
        assert_eq!(requires.as_array().map(Vec::len), Some(2), "{form:?}");
        assert_eq!(requires[0]["error"], "NOT_READY");
        assert_eq!(requires[1]["error"], "NOT_READY");
        assert_eq!(f["operations"]["shipAll"]["requires"][1]["error"], "NO_CREDIT", "{form:?}");
        // `from` is unchanged: requires are extra items, not a rewrite of the state guard.
        assert_eq!(f["resources"]["Lot"]["transitions"]["ship"]["from"]["cmp"], facts(SOURCE)["resources"]["Lot"]["transitions"]["ship"]["from"]["cmp"]);
        let pair = (out.execution.clone(), out.metadata.clone());
        match &canonical {
            Some(expected) => assert_eq!(&pair, expected, "{form:?}"),
            None => canonical = Some(pair),
        }
    }
}

#[test]
fn one_predicate_feeds_read_from_and_require_as_one_fact() {
    let f = facts(SOURCE);
    // The predicate is referenced by name from the read policy, the transition require and the operation require.
    let body = &f["predicates"]["ready"]["body"];
    assert!(body.is_object());
    let tighter = facts(&SOURCE.replace("l >= 60", "l >= 70"));
    assert_ne!(digest(&f), digest(&tighter));
    let mut edited = f.clone();
    *edited.pointer_mut("/predicates/ready/body/r/lit").expect("bound") = serde_json::json!(70);
    assert_eq!(edited, tighter, "the predicate bound is the only changed fact");
    for place in [
        "/resources/Lot/rowRead",
        "/resources/Lot/transitions/ship/requires/0/cond",
        "/operations/shipAll/requires/0/cond",
    ] {
        assert_eq!(f.pointer(place).and_then(|v| v["call"].as_str()), Some("ready"), "{place}");
    }
}

#[test]
fn a_definition_without_the_feature_keeps_its_facts_and_digest() {
    let plain = SOURCE
        .replace("error NOT_READY \"Lot is not ready to ship\"\n", "")
        .replace("error NO_CREDIT \"Not enough credit\"\n", "")
        .replace("    require ready(level) else NOT_READY\n", "")
        .replace("    require level < 1000 else NOT_READY\n", "")
        .replace("  require ready(actor.level) else NOT_READY\n", "")
        .replace("  require input.n > 0 else NO_CREDIT\n", "");
    let f = facts(&plain);
    assert!(f.get("errors").is_none());
    assert!(f["resources"]["Lot"]["transitions"]["ship"].get("requires").is_none());
    assert!(f["operations"]["shipAll"].get("requires").is_none());
    assert_ne!(digest(&f), digest(&facts(SOURCE)), "a declared refusal is part of the contract digest");
}

#[test]
fn malformed_declarations_and_requires_are_refused() {
    refused(&SOURCE.replace("else NO_CREDIT", "else NO_SUCH"), "DEF.UNKNOWN_SYMBOL", "NO_SUCH");
    refused(&SOURCE.replace("error NO_CREDIT", "error not_credit").replace("else NO_CREDIT", "else not_credit"), "DEF.BAD_VALUE", "not_credit");
    let long = format!("E{}", "A".repeat(48));
    refused(&SOURCE.replace("error NO_CREDIT", &format!("error {long}")).replace("else NO_CREDIT", &format!("else {long}")), "DEF.BAD_VALUE", &long);
    refused(&SOURCE.replace("\"Not enough credit\"", "\"\""), "DEF.BAD_VALUE", "NO_CREDIT");
    refused(&SOURCE.replace("\"Not enough credit\"", &format!("\"{}\"", "x".repeat(201))), "DEF.BAD_VALUE", "NO_CREDIT");
    refused(&SOURCE.replace("error NO_CREDIT \"Not enough credit\"", "error NOT_READY \"again\""), "DEF.DUPLICATE", "NOT_READY");
    // A condition that reads a field the caller may not see would return one bit about it through the typed error.
    refused(&SOURCE.replace("require level < 1000", "require actor.secret > 0"), "DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION", "Member.secret");
    refused(&SOURCE.replace("require ready(actor.level)", "require actor.secret > 0"), "DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION", "Member.secret");
    refused(&SOURCE.replace("operation job shipAll {", "operation job shipAll {\n  require input.n > 0 else NO_CREDIT\n  queue q\n  workflow { }\n"), "DEF.UNSUPPORTED", "require");
    let eight = "    require level < 1000 else NOT_READY\n".repeat(8);
    refused(&SOURCE.replace("    require level < 1000 else NOT_READY\n", &eight), "DEF.UNSUPPORTED", "최대 8개");
}

#[test]
fn require_is_not_allowed_on_streams_natives_and_resource_extensions() {
    let stream = SOURCE.replace("operation job shipAll {", "operation stream shipAll {\n  chunk { a: Int }\n").replace("effect none", "effect none\n  maxChunks 4");
    refused(&stream, "DEF.UNSUPPORTED", "stream");
    let ext = SOURCE.replace(
        "  expose apply ship",
        "  extension read peek { input { a: Int } output { b: Int } effect none deadline 1s implementation \"x.y\" require true else NOT_READY }\n  expose apply ship",
    );
    let Err(errors) = load_str(&ext, Form::A) else { panic!("resource extension accepted require") };
    assert!(errors.iter().any(|d| d.code == "DEF.PARSE_UNKNOWN_KEY"), "{errors:?}");
}

#[test]
fn a_repeated_require_is_allowed_but_a_repeated_allow_is_still_a_duplicate() {
    assert!(load_str(SOURCE, Form::A).is_ok());
    let dup = SOURCE.replace("    allow true\n", "    allow true\n    allow true\n");
    let Err(errors) = load_str(&dup, Form::A) else { panic!("duplicate allow accepted") };
    assert!(errors.iter().any(|d| d.code == "DEF.DUPLICATE"), "{errors:?}");
}
