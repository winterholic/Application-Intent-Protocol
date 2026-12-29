//! LANG/DEFAULT/AI: two ordinary partial-change/compose domains across all
//! five current authoring surfaces. No runtime/DB/worker execution claim.
use serde_json::{json, Value};
use spike_v1_fixture::{digest, load_str, Form};

const LOAN: &str = r#"
actor Keeper
resource Keeper { fields { id: Id } }
resource EquipmentLoan {
  fields { id: Id; owner: Keeper; toolCode: Text(1..32); conditionNote: Text(1..80)?; revision: Int; closed: Bool }
  rows read when owner = actor
  expose read { select id, toolCode, conditionNote, revision, closed; sort id; budget { rows 10; depth 1; deadline 1s; cost 200 } }
  transition revise { from true; allow owner = actor; patch conditionNote; expect revision; to revision = revision + 1 }
  expose apply revise { target id; bulk maxRows 1 }
  transition closeLoan { from closed = false; allow owner = actor; to closed = true }
  expose apply closeLoan { target id; bulk maxRows 1 }
  expose compose { bulk maxRows 1; sameScope owner; transitions closeLoan; create InspectionReceipt from this.owner, this.toolCode }
}
resource InspectionReceipt {
  fields { id: Id; owner: Keeper; toolCode: Text(1..32) }
  rows read when owner = actor
  expose create { allow owner = actor; fields owner, toolCode }
}
"#;
const VISIT: &str = r#"
enum AppointmentState { PENDING, CONFIRMED }
actor Reader
resource Reader { fields { id: Id } }
resource ReadingAppointment {
  fields { id: Id; owner: Reader; visitDate: Date; message: Text?; status: AppointmentState }
  rows read when owner = actor
  expose read { select id, visitDate, message, status; sort id; budget { rows 8; depth 1; deadline 1s; cost 150 } }
  transition reschedule { from status = PENDING; allow owner = actor; patch visitDate, message }
  expose apply reschedule { target id; bulk maxRows 1 }
  transition confirm { from status = PENDING; allow owner = actor; to status = CONFIRMED }
  expose apply confirm { target id; bulk maxRows 1 }
  expose compose { bulk maxRows 1; sameScope owner; transitions confirm; create AppointmentReceipt from this.owner, this.visitDate }
}
resource AppointmentReceipt {
  fields { id: Id; owner: Reader; visitDate: Date }
  rows read when owner = actor
  expose create { allow owner = actor; fields owner, visitDate }
}
"#;

struct Domain {
    text: &'static str,
    resource: &'static str,
    edit: &'static str,
    terminal: &'static str,
    edit_body: &'static str,
    host: Value,
}
fn domains() -> [Domain; 2] {
    [
        Domain {
            text: LOAN,
            resource: "EquipmentLoan",
            edit: "revise",
            terminal: "closeLoan",
            edit_body: "from true; allow owner = actor; patch conditionNote; expect revision; to revision = revision + 1",
            host: json!({
              "actor":"Keeper","resources":{
                "Keeper":{"fields":{"id":"Id"}},
                "EquipmentLoan":{
                  "fields":{"id":"Id","owner":"Keeper","toolCode":"Text(1..32)","conditionNote":"Text(1..80)?","revision":"Int","closed":"Bool"},
                  "rows":"owner = actor","read":{"select":["id","toolCode","conditionNote","revision","closed"],"sort":["id"],"budget":{"rows":10,"depth":1,"deadline":"1s","cost":200}},
                  "transitions":{
                    "revise":{"from":"true","allow":"owner = actor","patch":["conditionNote"],"expect":["revision"],"to":"revision = revision + 1"},
                    "closeLoan":{"from":"closed = false","allow":"owner = actor","to":"closed = true"}},
                  "exposeApply":{"revise":{"target":["id"],"bulkMaxRows":1},"closeLoan":{"target":["id"],"bulkMaxRows":1}},
                  "exposeCompose":{"bulkMaxRows":1,"sameScope":"owner","transitions":["closeLoan"],"creates":{"InspectionReceipt":["this.owner","this.toolCode"]}}
                },
                "InspectionReceipt":{"fields":{"id":"Id","owner":"Keeper","toolCode":"Text(1..32)"},"rows":"owner = actor","exposeCreate":{"allow":"owner = actor","fields":["owner","toolCode"]}}
              }
            }),
        },
        Domain {
            text: VISIT,
            resource: "ReadingAppointment",
            edit: "reschedule",
            terminal: "confirm",
            edit_body: "from status = PENDING; allow owner = actor; patch visitDate, message",
            host: json!({
              "enums":{"AppointmentState":["PENDING","CONFIRMED"]},"actor":"Reader","resources":{
                "Reader":{"fields":{"id":"Id"}},
                "ReadingAppointment":{
                  "fields":{"id":"Id","owner":"Reader","visitDate":"Date","message":"Text?","status":"AppointmentState"},
                  "rows":"owner = actor","read":{"select":["id","visitDate","message","status"],"sort":["id"],"budget":{"rows":8,"depth":1,"deadline":"1s","cost":150}},
                  "transitions":{
                    "reschedule":{"from":"status = PENDING","allow":"owner = actor","patch":["visitDate","message"]},
                    "confirm":{"from":"status = PENDING","allow":"owner = actor","to":"status = CONFIRMED"}},
                  "exposeApply":{"reschedule":{"target":["id"],"bulkMaxRows":1},"confirm":{"target":["id"],"bulkMaxRows":1}},
                  "exposeCompose":{"bulkMaxRows":1,"sameScope":"owner","transitions":["confirm"],"creates":{"AppointmentReceipt":["this.owner","this.visitDate"]}}
                },
                "AppointmentReceipt":{"fields":{"id":"Id","owner":"Reader","visitDate":"Date"},"rows":"owner = actor","exposeCreate":{"allow":"owner = actor","fields":["owner","visitDate"]}}
              }
            }),
        },
    ]
}
fn surfaces(text: &str, host: &Value) -> [(Form, String); 5] {
    let json = host.to_string();
    [
        (Form::A, text.to_string()),
        (Form::ETs, format!("import {{ aip }} from '@aip/define';\nexport default aip`{text}`;")),
        (Form::EPy, format!("from aip.define import aip\nSPEC = aip('''{text}''')")),
        (Form::HTs, format!("import {{ define }} from '@aip/define';\nexport const spec = define({json});")),
        (Form::HPy, format!("from aip.define import define\nSPEC = define({})", json.replace(":true", ":True").replace(":false", ":False"))),
    ]
}
fn canonical(domain: &Domain, text: &str, host: &Value) -> Value {
    let all = surfaces(text, host);
    let expected = load_str(&all[0].1, Form::A).unwrap_or_else(|e| panic!("{}: {e:?}", domain.resource)).execution;
    for (form, src) in all {
        let found = load_str(&src, form).unwrap_or_else(|e| panic!("{} {form:?}: {e:?}", domain.resource)).execution;
        assert_eq!(found, expected, "{} {form:?}", domain.resource);
        assert_eq!(digest(&found), digest(&expected));
    }
    expected
}
fn is_host(form: Form) -> bool {
    matches!(form, Form::HTs | Form::HPy)
}

#[test]
fn ordinary_partial_changes_and_compose_facts_match_with_explicit_h_defaults() {
    for domain in domains() {
        let original = canonical(&domain, domain.text, &domain.host);
        let mut explicit = domain.host.clone();
        let r = &mut explicit["resources"][domain.resource];
        r["exposeApply"][domain.edit]["internal"] = json!(false);
        r["exposeApply"][domain.terminal]["internal"] = json!(false);
        r["transitions"][domain.terminal]["input"] = json!({});
        r["transitions"][domain.terminal]["expect"] = json!([]);
        r["transitions"][domain.terminal]["patch"] = json!([]);
        r["transitions"][domain.terminal]["delete"] = json!(false);
        assert_eq!(canonical(&domain, domain.text, &explicit), original, "{}", domain.resource);
        let facts = &original["resources"][domain.resource];
        assert!(facts["transitions"][domain.edit].is_object());
        assert!(facts["exposeCompose"].is_object());
    }
}

#[test]
fn missing_guards_and_action_are_repaired_in_one_diagnostic_across_five_surfaces() {
    for domain in domains() {
        let original = canonical(&domain, domain.text, &domain.host);
        for (missing, replacement, remove) in
            [("all", "", vec!["from", "allow", "patch", "expect", "to"]), ("allow", "allow owner = actor; ", vec!["allow"])]
        {
            let edited = if missing == "all" {
                domain.text.replacen(domain.edit_body, replacement, 1)
            } else {
                let body = domain.edit_body.replacen(replacement, "", 1);
                domain.text.replacen(domain.edit_body, &body, 1)
            };
            assert_ne!(edited, domain.text);
            let mut host = domain.host.clone();
            let transition = host["resources"][domain.resource]["transitions"][domain.edit].as_object_mut().unwrap();
            for key in remove {
                transition.remove(key);
            }
            let mut expected = None;
            for (form, src) in surfaces(&edited, &host) {
                let errors = load_str(&src, form).err().expect("required transition items are never defaulted");
                assert_eq!(errors.len(), 1, "{} {form:?}: {errors:?}", domain.resource);
                let d = &errors[0];
                assert_eq!(d.code, "DEF.MISSING_ITEM");
                assert!(d.msg.contains(&format!("`{}`", domain.edit)), "{}", d.msg);
                assert!(d.msg.contains("`allow`(필수)"), "{}", d.msg);
                if missing == "all" {
                    assert!(d.msg.contains("`from`(필수") && d.msg.contains("`to`, `patch`, `delete` 중 하나"), "{}", d.msg);
                } else {
                    assert!(!d.msg.contains("`from`(필수") && !d.msg.contains("`to`, `patch`, `delete` 중 하나"), "{}", d.msg);
                }
                if is_host(form) {
                    assert!(d.help().unwrap_or("").contains("from: \"true\""), "{d:?}");
                }
                if let Some(message) = &expected {
                    assert_eq!(&d.msg, message, "{form:?}");
                } else {
                    expected = Some(d.msg.clone());
                }
            }
            assert_eq!(canonical(&domain, domain.text, &domain.host), original);
        }
    }
}

#[test]
fn partial_change_and_compose_typos_name_the_actual_accepted_surface_keys() {
    for domain in domains() {
        let original = canonical(&domain, domain.text, &domain.host);
        for (good, bad, compose) in [("patch", "pacth", false), ("transitions", "transitons", true)] {
            let edited = domain.text.replacen(&format!("{good} "), &format!("{bad} "), 1);
            let mut host = domain.host.clone();
            let r = &mut host["resources"][domain.resource];
            let block = if compose { &mut r["exposeCompose"] } else { &mut r["transitions"][domain.edit] };
            let object = block.as_object_mut().unwrap();
            let value = object.remove(good).expect("actual declared key");
            object.insert(bad.to_string(), value);
            for (form, src) in surfaces(&edited, &host) {
                let errors = load_str(&src, form).err().expect("typos do not add new syntax");
                assert_eq!(errors.len(), 1, "{form:?}: {errors:?}");
                let d = &errors[0];
                assert_eq!(d.code, if is_host(form) { "DEF.UNKNOWN_KEY" } else { "DEF.PARSE_UNKNOWN_KEY" });
                let block = if compose && is_host(form) {
                    "exposeCompose"
                } else if compose {
                    "expose compose"
                } else {
                    "transition"
                };
                let help = d.help().unwrap_or("");
                assert!(help.contains(&format!("`{block}` accepts:")) && help.contains(good), "{form:?}: {help}");
            }
            assert_eq!(canonical(&domain, domain.text, &domain.host), original);
        }
    }
}
