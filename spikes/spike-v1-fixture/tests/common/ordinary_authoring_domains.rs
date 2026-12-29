//! Shared, independent ordinary authoring fixtures used by compiler and runtime proofs.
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

pub(crate) struct Domain {
    pub(crate) text: &'static str,
    pub(crate) resource: &'static str,
    pub(crate) edit: &'static str,
    pub(crate) terminal: &'static str,
    pub(crate) edit_body: &'static str,
    pub(crate) host: Value,
}
pub(crate) fn domains() -> [Domain; 2] {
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
pub(crate) fn surfaces(text: &str, host: &Value) -> [(Form, String); 5] {
    let json = host.to_string();
    [
        (Form::A, text.to_string()),
        (Form::ETs, format!("import {{ aip }} from '@aip/define';\nexport default aip`{text}`;")),
        (Form::EPy, format!("from aip.define import aip\nSPEC = aip('''{text}''')")),
        (Form::HTs, format!("import {{ define }} from '@aip/define';\nexport const spec = define({json});")),
        (Form::HPy, format!("from aip.define import define\nSPEC = define({})", json.replace(":true", ":True").replace(":false", ":False"))),
    ]
}
pub(crate) fn canonical(domain: &Domain, text: &str, host: &Value) -> Value {
    let all = surfaces(text, host);
    let expected = load_str(&all[0].1, Form::A).unwrap_or_else(|e| panic!("{}: {e:?}", domain.resource)).execution;
    for (form, src) in all {
        let found = load_str(&src, form).unwrap_or_else(|e| panic!("{} {form:?}: {e:?}", domain.resource)).execution;
        assert_eq!(found, expected, "{} {form:?}", domain.resource);
        assert_eq!(digest(&found), digest(&expected));
    }
    expected
}
