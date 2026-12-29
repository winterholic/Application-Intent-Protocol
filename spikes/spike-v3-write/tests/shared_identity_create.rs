//! A shared primary key is a required foreign key on create, unlike a generated identity.
use spike_v1_fixture::{digest, load_str, Form};
use spike_v2_read::{connect_with_url, id_wire::{EntityId, IdWire}, plan::Caller, sqlgen};
use spike_v3_write::{apply, apply_in_with_wire, bundle, bundle_in, checks_in, Knobs};
use serde_json::{json, Value};

const DB: &str = aip_test_support::test_database_url!();
const UUIDS: [&str;4] = [
    "00000000-0000-4000-8000-000000000001","00000000-0000-4000-8000-000000000002",
    "00000000-0000-4000-8000-000000000003","00000000-0000-4000-8000-000000000004",
];

fn forms(missing_effect: Option<&str>, missing_exposure: Option<&str>) -> Vec<(Form,String)> {
    let member_id = if missing_effect==Some("MemberProfile") { "" } else { "id = member;" };
    let device_id = if missing_effect==Some("DeviceProfile") { "" } else { "id = device;" };
    let member_fields = if missing_exposure==Some("MemberProfile") { "label" } else { "id, label" };
    let device_fields = if missing_exposure==Some("DeviceProfile") { "label" } else { "id, label" };
    let text = format!(r#"
resource Member {{ fields {{ id: Id }} rows read when true }}
actor Member
resource Device {{ fields {{ id: Uuid }} rows read when true }}
resource MemberProfile {{
  fields {{ id: Member; label: Text }}
  rows read when true
  expose create {{ allow true; fields {member_fields} }}
}}
resource DeviceProfile {{
  fields {{ id: Device; label: Text }}
  rows read when true
  expose create {{ allow true; fields {device_fields} }}
}}
resource NumberReceipt {{ fields {{ id: Id; label: Text }} }}
resource UuidReceipt {{ fields {{ id: Uuid; label: Text }} }}
resource WorkUnit {{
  fields {{ id: Id; member: Member; device: Device; label: Text; done: Bool }}
  rows read when true
  transition finish {{
    from done = false
    to done = true
    allow actor != null
    create NumberReceipt {{ label = label }}
    create UuidReceipt {{ label = label }}
    create MemberProfile {{ {member_id} label = label }}
    create DeviceProfile {{ {device_id} label = label }}
  }}
  expose apply finish {{ target id; bulk maxRows 2 }}
}}
"#);
    let mut member_create = json!({"label":"label"});
    let mut device_create = json!({"label":"label"});
    if !member_id.is_empty() { member_create["id"] = json!("member"); }
    if !device_id.is_empty() { device_create["id"] = json!("device"); }
    let exposed = |fields:&str| fields.split(',').map(|field|field.trim().to_owned()).collect::<Vec<_>>();
    let h = json!({"actor":"Member","resources":{
        "Member":{"fields":{"id":"Id"},"rows":"true"},
        "Device":{"fields":{"id":"Uuid"},"rows":"true"},
        "MemberProfile":{"fields":{"id":"Member","label":"Text"},"rows":"true","exposeCreate":{"allow":"true","fields":exposed(member_fields)}},
        "DeviceProfile":{"fields":{"id":"Device","label":"Text"},"rows":"true","exposeCreate":{"allow":"true","fields":exposed(device_fields)}},
        "NumberReceipt":{"fields":{"id":"Id","label":"Text"}},
        "UuidReceipt":{"fields":{"id":"Uuid","label":"Text"}},
        "WorkUnit":{"fields":{"id":"Id","member":"Member","device":"Device","label":"Text","done":"Bool"},"rows":"true",
          "transitions":{"finish":{"from":"done = false","to":"done = true","allow":"actor != null","effects":[
            {"create":"NumberReceipt","values":{"label":"label"}},
            {"create":"UuidReceipt","values":{"label":"label"}},
            {"create":"MemberProfile","values":member_create},
            {"create":"DeviceProfile","values":device_create}
          ]}},"exposeApply":{"finish":{"target":["id"],"bulkMaxRows":2}}}
    }});
    vec![
        (Form::A,text.clone()),
        (Form::ETs,format!("import {{ aip }} from '@aip/define'; export default aip\x60{text}\x60;")),
        (Form::EPy,format!("from aip.define import aip\nSPEC = aip(\"\"\"{text}\"\"\")")),
        (Form::HTs,format!("import {{ define }} from '@aip/define'; export const spec = define({h});")),
        (Form::HPy,format!("from aip.define import define\nSPEC = define({h})")),
    ]
}

#[test]
fn omitted_shared_identity_is_rejected_in_both_create_declarations() {
    for resource in ["MemberProfile","DeviceProfile"] {
        for (effect,exposure) in [(Some(resource),None),(None,Some(resource))] {
            for (form,source) in forms(effect,exposure) {
                let errors = load_str(&source,form).err().unwrap_or_else(|| panic!("{form:?} accepted a missing shared identity: {resource}, effect={effect:?}"));
                assert!(errors.iter().any(|e|e.code=="DEF.MISSING_ITEM" && e.msg.contains("필수 필드 `id`")),"{form:?}: {errors:?}");
            }
        }
    }
}

fn valid_facts() -> Value {
    let mut expected = None;
    for (form,source) in forms(None,None) {
        let f = load_str(&source,form).unwrap_or_else(|e|panic!("{form:?}: {e:?}")).execution;
        assert_eq!(f["resources"]["MemberProfile"]["sharedPrimaryKey"],"Member");
        assert_eq!(f["resources"]["DeviceProfile"]["sharedPrimaryKey"],"Device");
        assert_eq!(f["resources"]["DeviceProfile"]["idKind"],"uuid");
        let effects = &f["resources"]["WorkUnit"]["transitions"]["finish"]["effects"];
        for i in 0..2 { assert!(effects[i]["values"].get("id").is_none()); }
        for i in 2..4 { assert!(effects[i]["values"].get("id").is_some()); }
        if let Some(canonical) = &expected { assert_eq!(&f,canonical,"{form:?}"); assert_eq!(digest(&f),digest(canonical)); }
        else { expected = Some(f); }
    }
    expected.unwrap()
}

#[test]
fn generated_identity_and_explicit_shared_identity_keep_five_form_facts() {
    let _ = valid_facts();
    // Existing external database default declarations remain an explicit omission permission.
    let declared_default = "actor principal resource Owner { fields { id: Id } } resource Profile { fields { id: Owner default database; label: Text } expose create { allow true; fields label } }";
    let f = load_str(declared_default,Form::A).unwrap_or_else(|e|panic!("{e:?}")).execution;
    assert_eq!(f["resources"]["Profile"]["fields"]["id"]["databaseDefault"],true);
}

fn caller() -> Caller { Caller { actor_id: Some(1), now: "2026-12-28T00:00:00Z".into() } }
fn schema() -> String { format!("aip_shared_create_{}",std::process::id()) }
fn request(ids:Value) -> Value { json!({"apply":"WorkUnit.finish","target":{"ids":ids}}) }

async fn seed(db:&tokio_postgres::Client,schema:&str,f:&Value) {
    sqlgen::try_set_schema(schema).unwrap();
    for stmt in sqlgen::create_ddl_in(schema,f).unwrap() { db.batch_execute(&stmt).await.unwrap_or_else(|e|panic!("{stmt}: {e}")); }
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES (1),(2),(3),(4);
         INSERT INTO {schema}.device(id) VALUES ('{}'),('{}'),('{}'),('{}');
         INSERT INTO {schema}.work_unit(id,member_id,device_id,label,done) VALUES
         (1,1,'{}','one',false),(2,2,'{}','two',false);",UUIDS[0],UUIDS[1],UUIDS[2],UUIDS[3],UUIDS[0],UUIDS[1]
    )).await.unwrap();
}

#[tokio::test]
async fn old_false_green_shared_omission_cannot_execute_in_native_storage() {
    // Preserve actual baseline proof of an invalid accepted declaration, not merely
    // a compile-only inference. Candidate rejects before any schema is deployed.
    let source = forms(Some("MemberProfile"),Some("MemberProfile")).remove(0).1;
    let facts = match load_str(&source,Form::A) {
        Err(errors) => {
            assert!(errors.iter().filter(|e|e.code=="DEF.MISSING_ITEM" && e.msg.contains("필수 필드 `id`")).count()>=2,"{errors:?}");
            return;
        }
        Ok(compiled) => compiled.execution,
    };
    let schema = schema();
    let mut db = connect_with_url(DB).await.unwrap();
    seed(&db,&schema,&facts).await;
    let knobs = Knobs::default();
    let caller = caller();
    let raw = db.execute(&format!("INSERT INTO {schema}.member_profile(label) VALUES ('probe')"),&[]).await.unwrap_err();
    assert_eq!(raw.as_db_error().unwrap().code().code(),"23502");
    let failure = apply(&mut db,&facts,&request(json!(["1"])),&caller,&knobs).await.unwrap_err();
    assert_eq!(failure.code,"WIRE.BAD_VALUE");
    assert!(failure.msg.contains("id"),"{failure:?}");
    let direct = bundle(&mut db,&facts,&json!({"atomic":[{"create":"MemberProfile","values":{"label":"direct"}}]}),&caller,&knobs).await.unwrap_err();
    assert_eq!(direct.code,"WIRE.BAD_VALUE");
    assert!(direct.msg.contains("id"),"{direct:?}");
    let changed:i64=db.query_one(&format!("SELECT count(*) FROM {schema}.work_unit WHERE done"),&[]).await.unwrap().get(0);
    assert_eq!(changed,0);
    for table in ["member_profile","device_profile","number_receipt","uuid_receipt"] {
        let n:i64=db.query_one(&format!("SELECT count(*) FROM {schema}.{table}"),&[]).await.unwrap().get(0);
        assert_eq!(n,0,"rollback {table}");
    }
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    panic!("compiler accepted missing shared identity; real PostgreSQL 23502 and atomic rollback reproduced");
}

#[tokio::test]
async fn pg_explicit_numeric_and_uuid_shared_keys_and_generated_identities() {
    let f = valid_facts();
    let schema = schema();
    let mut db = connect_with_url(DB).await.unwrap();
    seed(&db,&schema,&f).await;
    let caller = caller();
    let knobs = Knobs::default();
    for (wire,id,n,member) in [(IdWire::SafeNumber,json!([1]),1,json!(3)),(IdWire::DecimalString,json!(["2"]),2,json!("4"))] {
        let tx = db.transaction().await.unwrap();
        let applied = apply_in_with_wire(&tx,&f,&request(id),&caller,&knobs,wire).await.unwrap();
        assert_eq!(applied.changed,vec![EntityId::Number(n)]);
        let created = bundle_in(&tx,&f,&json!({"atomic":[
            {"create":"MemberProfile","values":{"id":member,"label":"direct"}},
            {"create":"DeviceProfile","values":{"id":UUIDS[(n+1) as usize],"label":"direct"}}
        ]}),&caller,&knobs,wire).await.unwrap();
        assert_eq!(created.created,2);
        assert_eq!(created.created_rows[0].1.unwrap().to_string(),(n+2).to_string());
        assert_eq!(created.created_rows[1].1.unwrap().to_string(),UUIDS[(n+1) as usize]);
        checks_in(&tx,&f,&caller,&knobs).await.unwrap();
        tx.commit().await.unwrap();
    }
    for table in ["member_profile","device_profile"] {
        let rows=db.query(&format!("SELECT id::text,label FROM {schema}.{table} ORDER BY id"),&[]).await.unwrap();
        let actual:Vec<(String,String)>=rows.iter().map(|r|(r.get(0),r.get(1))).collect();
        let expected:Vec<_>=(0..4).map(|i|(if table=="member_profile"{(i+1).to_string()}else{UUIDS[i].to_owned()},["one","two","direct","direct"][i].to_owned())).collect();
        assert_eq!(actual,expected,"{table}");
    }
    for table in ["number_receipt","uuid_receipt"] {
        let row=db.query_one(&format!("SELECT count(*),count(DISTINCT id),count(id) FROM {schema}.{table}"),&[]).await.unwrap();
        assert_eq!((row.get::<_,i64>(0),row.get::<_,i64>(1),row.get::<_,i64>(2)),(2,2,2));
    }
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
