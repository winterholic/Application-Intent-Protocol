//! BIZ-03: a `require ... else NAME` condition that needs a row to be absent makes its transition SERIALIZABLE (the marker in the
//! definition crate), and the optional dev advice names exactly the transitions the marker picked.
use serde_json::json;
use spike_v11_dev_checks::load_checked;
use spike_v1_fixture::Form;
use std::collections::BTreeSet;

const SOURCE: &str = "error FREE \"The station is taken\"\n\
    resource Member { fields { id: Id } }\nactor Member\n\
    resource Station { fields { id: Id } rows read when true }\n\
    predicate vacant(s: Station) = not exists Ticket where station = s and active = true\n\
    resource Ticket { fields { id: Id; station: Station; active: Bool } rows read when true\n\
      transition viaRequire { allow true; from active = false; require vacant(this.station) else FREE; to active = true }\n\
      transition presence { allow true; from active = false; require exists Station where true else FREE; to active = true }\n\
      transition plain { allow true; from active = false; to active = true }\n}\n";

#[test]
fn the_advice_and_the_marker_agree_for_a_require_that_reads_an_absence() {
    let checked = load_checked(SOURCE, Form::A, &json!({"devChecks":true})).unwrap_or_else(|e| panic!("{e:?}"));
    let facts = &checked.output.execution;
    assert_eq!(facts["resources"]["Ticket"]["transitions"]["viaRequire"]["isolation"], "serializable");
    assert!(facts["resources"]["Ticket"]["transitions"]["presence"]["isolation"].is_null());
    assert!(facts["resources"]["Ticket"]["transitions"]["plain"]["isolation"].is_null());
    let anchors: BTreeSet<String> = checked.advisories.iter().filter(|a| a.code == "DEF.ADVISORY_ABSENCE_POLICY").map(|a| a.anchor.clone()).collect();
    assert_eq!(anchors, BTreeSet::from(["transition:Ticket.viaRequire".to_string()]));
}
