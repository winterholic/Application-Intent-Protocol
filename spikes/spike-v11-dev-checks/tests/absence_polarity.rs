use spike_v1_fixture::{digest, Form};
use spike_v11_dev_checks::load_checked;
use serde_json::{json, Map};
use std::collections::BTreeSet;

const RULES: &[(&str, &str, &str, bool)] = &[
    (
        "presence",
        "occupied(this.station)",
        "active = false",
        false,
    ),
    ("absence", "vacant(this.station)", "active = false", true),
    (
        "invertedAbsence",
        "not vacant(this.station)",
        "active = false",
        false,
    ),
    (
        "invertedPresence",
        "not occupied(this.station)",
        "active = false",
        true,
    ),
    (
        "doublePresence",
        "not not occupied(this.station)",
        "active = false",
        false,
    ),
    (
        "doubleAbsence",
        "not not vacant(this.station)",
        "active = false",
        true,
    ),
    (
        "directDouble",
        "not not exists Ticket where active = true",
        "active = false",
        false,
    ),
    (
        "directNegative",
        "not exists Ticket where active = true",
        "active = false",
        true,
    ),
    (
        "nestedDouble",
        "exists Ticket where not not exists Note where true",
        "active = false",
        false,
    ),
    (
        "nestedNegative",
        "exists Ticket where not exists Note where true",
        "active = false",
        true,
    ),
    (
        "fromPresence",
        "true",
        "active = false and not not occupied(this.station)",
        false,
    ),
    (
        "fromAbsence",
        "true",
        "active = false and not occupied(this.station)",
        true,
    ),
];

fn sources() -> Vec<(Form, String)> {
    let mut a = String::from(
        "resource Member { fields { id: Id } }\nactor Member\n\
         resource Station { fields { id: Id } rows read when true }\n\
         predicate occupied(s: Station) = exists Ticket where station = s and active = true\n\
         predicate vacant(s: Station) = not occupied(s)\n\
         resource Ticket { fields { id: Id; station: Station; active: Bool } rows read when true\n",
    );
    let mut transitions = Map::new();
    for (name, allow, from, _) in RULES {
        a.push_str(&format!(
            "transition {name} {{ allow {allow}; from {from}; to active = true }}\n"
        ));
        transitions.insert(
            (*name).into(),
            json!({"allow":allow, "from":from, "to":"active = true"}),
        );
    }
    a.push_str(
        "expose create { allow vacant(this.station); fields station, active } }\n\
         resource Note { fields { id: Id; station: Station } rows read when true\n\
         expose create { allow not vacant(this.station); fields station } }\n",
    );
    let h = json!({
        "actor":"Member",
        "predicates":{
            "occupied":{"params":{"s":"Station"},"body":"exists Ticket where station = s and active = true"},
            "vacant":{"params":{"s":"Station"},"body":"not occupied(s)"}
        },
        "resources":{
            "Member":{"fields":{"id":"Id"}},
            "Station":{"fields":{"id":"Id"},"rows":"true"},
            "Ticket":{"fields":{"id":"Id","station":"Station","active":"Bool"},"rows":"true","transitions":transitions,
                "exposeCreate":{"allow":"vacant(this.station)","fields":["station","active"]}},
            "Note":{"fields":{"id":"Id","station":"Station"},"rows":"true",
                "exposeCreate":{"allow":"not vacant(this.station)","fields":["station"]}}
        }
    });
    vec![
        (Form::A, a.clone()),
        (
            Form::ETs,
            format!("import {{ aip }} from \"@aip/define\"\nexport default aip`{a}`"),
        ),
        (
            Form::EPy,
            format!("from aip.define import aip\nSPEC = aip(\"\"\"{a}\"\"\")"),
        ),
        (
            Form::HTs,
            format!("import {{ define }} from \"@aip/define\"\nexport const spec = define({h})"),
        ),
        (
            Form::HPy,
            format!("from aip.define import define\nSPEC = define({h})"),
        ),
    ]
}

fn advice_anchors(checked: &spike_v11_dev_checks::Checked) -> BTreeSet<String> {
    checked
        .advisories
        .iter()
        .filter(|a| a.code == "DEF.ADVISORY_ABSENCE_POLICY")
        .map(|a| {
            assert!(a.msg.contains("SERIALIZABLE"));
            a.anchor.clone()
        })
        .collect()
}

#[test]
fn optional_absence_advice_matches_authoritative_markers_across_five_forms() {
    let expected = RULES
        .iter()
        .filter(|(_, _, _, serializable)| *serializable)
        .map(|(name, _, _, _)| format!("transition:Ticket.{name}"))
        .chain(["create:Ticket".to_string()])
        .collect::<BTreeSet<_>>();
    let mut reference = None;
    for (form, source) in sources() {
        let off = load_checked(&source, form, &json!({"devChecks":false}))
            .unwrap_or_else(|e| panic!("{form:?}: {e:?}"));
        let on = load_checked(&source, form, &json!({"devChecks":true}))
            .unwrap_or_else(|e| panic!("{form:?}: {e:?}"));
        assert!(advice_anchors(&off).is_empty(), "{form:?}");
        assert_eq!(
            on.output.execution, off.output.execution,
            "{form:?} advice must not change facts"
        );
        let fingerprint = digest(&off.output.execution);
        if let Some(old) = &reference {
            assert_eq!(&fingerprint, old, "{form:?} facts parity");
        } else {
            reference = Some(fingerprint);
        }
        let facts = &on.output.execution;
        for (name, _, _, serializable) in RULES {
            assert_eq!(
                facts["resources"]["Ticket"]["transitions"][*name]["isolation"] == "serializable",
                *serializable,
                "{form:?} {name} isolation stays authoritative"
            );
        }
        assert_eq!(
            facts["resources"]["Ticket"]["exposeCreate"]["isolation"],
            "serializable"
        );
        assert!(facts["resources"]["Note"]["exposeCreate"]["isolation"].is_null());
        assert_eq!(
            advice_anchors(&on),
            expected,
            "{form:?} advice must describe the authoritative marker"
        );
    }
}
