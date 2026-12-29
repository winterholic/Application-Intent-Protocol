//! Nullable values follow the existing assignment rule in both direct and internal writes.
use spike_v1_fixture::{digest, load_str, Form};
use spike_v2_read::{connect_with_url, id_wire::{EntityId, IdWire}, plan::Caller, sqlgen};
use spike_v3_write::{apply, apply_in_with_wire, bundle, checks_in, compose, Knobs};
use serde_json::{json, Value};

const DB: &str = aip_test_support::test_database_url!();
const NAMES: [&str; 3] = ["note", "units", "custodian"];
const DYNAMIC: [&str; 3] = ["sourceNote", "sourceUnits", "sourceCustodian"];
const NULL: [&str; 3] = ["null", "null", "null"];

fn sources(create: Option<[&str; 3]>, update: [&str; 3], required: Option<&str>) -> Vec<(Form,String)> {
    let types = |name: &str, ty: &str| if required == Some(name) { ty.to_owned() } else { format!("{ty}?") };
    let note = types("note","Text(1..4)");
    let units = types("units","Int(1..5)");
    let custodian = types("custodian","Member");
    let fields = format!("id: Id; parent: WorkUnit; note: {note}; units: {units}; custodian: {custodian}");
    let create_assignments = create.map(|v| format!("; note = {}; units = {}; custodian = {}",v[0],v[1],v[2])).unwrap_or_default();
    let update_assignments = format!("note = {}; units = {}; custodian = {}",update[0],update[1],update[2]);
    let text = format!(r#"
resource Member {{ fields {{ id: Id }} }}
actor Member
resource WorkUnit {{
  fields {{ id: Id; done: Bool; note: Text(1..4)?; units: Int(1..5)?; custodian: Member?; sourceNote: Text(1..4)?; sourceUnits: Int(1..5)?; sourceCustodian: Member? }}
  rows read when true
  transition finish {{
    allow actor != null
    from done = false
    to done = true, note = null, units = null, custodian = null
    repeat unchanged
    create Receipt {{ parent = this.id{create_assignments} }}
    update Snapshot where parent = this.id {{ {update_assignments} }}
  }}
  expose apply finish {{ target id; bulk maxRows 2 }}
  expose compose {{ bulk maxRows 2; transitions finish }}
}}
resource Receipt {{ fields {{ {fields} }} }}
resource Snapshot {{ fields {{ {fields} }} }}
"#);
    let child = json!({"fields":{"id":"Id","parent":"WorkUnit","note":note,"units":units,"custodian":custodian}});
    let mut create_fields = json!({"parent":"this.id"});
    if let Some(values) = create {
        for (name,value) in NAMES.into_iter().zip(values) { create_fields[name] = json!(value); }
    }
    let update_values = NAMES.into_iter().zip(update).map(|(name,value)| (name.to_owned(),json!(value))).collect::<serde_json::Map<String,Value>>();
    let h = json!({"actor":"Member","resources":{
        "Member":{"fields":{"id":"Id"}},
        "WorkUnit":{"fields":{"id":"Id","done":"Bool","note":"Text(1..4)?","units":"Int(1..5)?","custodian":"Member?","sourceNote":"Text(1..4)?","sourceUnits":"Int(1..5)?","sourceCustodian":"Member?"},
          "rows":"true","transitions":{"finish":{"allow":"actor != null","from":"done = false","to":"done = true, note = null, units = null, custodian = null","repeat":"unchanged","effects":[
            {"create":"Receipt","values":create_fields},
            {"update":"Snapshot","where":{"parent":"this.id"},"values":update_values}
          ]}},"exposeApply":{"finish":{"target":["id"],"bulkMaxRows":2}},"exposeCompose":{"bulkMaxRows":2,"transitions":["finish"]}},
        "Receipt":child,"Snapshot":child
    }});
    vec![
        (Form::A,text.clone()),
        (Form::ETs,format!("import {{ aip }} from '@aip/define'; export default aip\x60{text}\x60;")),
        (Form::EPy,format!("from aip.define import aip\nSPEC = aip(\"\"\"{text}\"\"\")")),
        (Form::HTs,format!("import {{ define }} from '@aip/define'; export const spec = define({h});")),
        (Form::HPy,format!("from aip.define import define\nSPEC = define({h})")),
    ]
}

fn facts(create: Option<[&str;3]>, update: [&str;3]) -> Value {
    let mut expected = None;
    for (form,source) in sources(create,update,None) {
        let execution = load_str(&source,form).unwrap_or_else(|e| panic!("{form:?}: {e:?}")).execution;
        if let Some(canonical) = &expected {
            assert_eq!(&execution,canonical,"{form:?}");
            assert_eq!(digest(&execution),digest(canonical));
        } else { expected = Some(execution); }
    }
    expected.unwrap()
}

#[test]
fn existing_direct_dynamic_and_omitted_assignments_are_unchanged() {
    for create in [Some(DYNAMIC),None] {
        let f = facts(create,DYNAMIC);
        let tr = &f["resources"]["WorkUnit"]["transitions"]["finish"];
        for name in NAMES { assert_eq!(tr["to"][name],json!({"lit":null})); }
        let effects = &tr["effects"];
        for (name,source) in NAMES.into_iter().zip(DYNAMIC) {
            let path = json!({"root":"this","segs":[source]});
            assert_eq!(effects[1]["values"][name]["path"],path);
            if create.is_some() { assert_eq!(effects[0]["values"][name]["path"],path); }
            else { assert!(effects[0]["values"].get(name).is_none()); }
        }
    }
}

#[test]
fn null_literals_are_typed_only_in_nullable_assignment_positions() {
    let f = facts(Some(NULL),NULL);
    let tr = &f["resources"]["WorkUnit"]["transitions"]["finish"];
    for name in NAMES {
        assert_eq!(tr["to"][name],json!({"lit":null}));
        for effect in tr["effects"].as_array().unwrap() {
            assert_eq!(effect["values"][name],json!({"lit":null}),"{name}");
        }
    }
    for name in NAMES {
        for (form,source) in sources(Some(NULL),NULL,Some(name)) {
            let errors = load_str(&source,form).err().expect("required target cannot accept null");
            assert!(errors.iter().any(|e| e.code=="DEF.TYPE_MISMATCH" && e.msg.contains(name)),"{form:?} {name}: {errors:?}");
        }
    }
}

fn request(ids: Value) -> Value { json!({"apply":"WorkUnit.finish","target":{"ids":ids}}) }
fn ids(values: &[i64]) -> Vec<EntityId> { values.iter().copied().map(EntityId::Number).collect() }
type Fields = (Option<String>,Option<i64>,Option<i64>);

async fn values(db:&tokio_postgres::Client,schema:&str,table:&str,parent:i64) -> Vec<Fields> {
    db.query(&format!("SELECT note,units,custodian_id FROM {schema}.{table} WHERE parent_id={parent} ORDER BY id"),&[]).await.unwrap().iter()
      .map(|r|(r.get(0),r.get(1),r.get(2))).collect()
}

#[tokio::test]
async fn pg_literal_dynamic_and_omitted_nulls_keep_ordinary_atomic_effect_semantics() {
    let schema = format!("aip_nullable_effect_{}",std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let mut db = connect_with_url(DB).await.unwrap();
    let caller = Caller { actor_id: Some(1), now: "2026-12-28T00:00:00Z".into() };
    let knobs = Knobs::default();
    // Baseline can execute the two existing ways first. The explicit-null variant
    // reaches the same engine only after the compiler accepts its assignment.
    for (create,update) in [(Some(DYNAMIC),DYNAMIC),(None,DYNAMIC),(Some(NULL),NULL)] {
        let f = facts(create,update);
        for stmt in sqlgen::create_ddl_in(&schema,&f).unwrap() { db.batch_execute(&stmt).await.unwrap_or_else(|e|panic!("{stmt}: {e}")); }
        db.batch_execute(&format!(
            "INSERT INTO {schema}.member(id) VALUES (1);
             INSERT INTO {schema}.work_unit(id,done,note,units,custodian_id,source_note,source_units,source_custodian_id) VALUES
             (1,false,'old',2,1,NULL,NULL,NULL),(2,false,'old',2,1,NULL,NULL,NULL),(3,false,'old',2,1,NULL,NULL,NULL),
             (4,false,'old',2,1,NULL,NULL,NULL),(5,false,'old',2,1,NULL,NULL,NULL),(6,false,'old',2,1,NULL,NULL,NULL),
             (7,false,'old',2,1,NULL,NULL,NULL),(8,false,'old',2,1,'new',5,1);
             INSERT INTO {schema}.snapshot(parent_id,note,units,custodian_id) SELECT id,'old',2,1 FROM {schema}.work_unit WHERE id<>7;"
        )).await.unwrap();
        assert_eq!(apply(&mut db,&f,&request(json!(["1","2"])),&caller,&knobs).await.unwrap().changed,ids(&[1,2]));
        let repeated = apply(&mut db,&f,&request(json!(["1","2"])),&caller,&knobs).await.unwrap();
        assert!(repeated.changed.is_empty());
        assert_eq!(repeated.unchanged,ids(&[1,2]));
        assert_eq!(bundle(&mut db,&f,&json!({"atomic":[request(json!(["3"]))]}),&caller,&knobs).await.unwrap().applied[0].changed,ids(&[3]));
        assert_eq!(compose(&mut db,&f,&json!({"compose":"WorkUnit","targets":{"ids":["4"]},"steps":[{"transition":"finish"}]}),&caller,&knobs).await.unwrap().applied[0].changed,ids(&[4]));
        for (wire,target,id) in [(IdWire::SafeNumber,json!([5]),5),(IdWire::DecimalString,json!(["6"]),6)] {
            let tx = db.transaction().await.unwrap();
            assert_eq!(apply_in_with_wire(&tx,&f,&request(target),&caller,&knobs,wire).await.unwrap().changed,ids(&[id]));
            checks_in(&tx,&f,&caller,&knobs).await.unwrap(); tx.commit().await.unwrap();
        }
        // A missing exact update target after the create rolls everything back.
        assert_eq!(apply(&mut db,&f,&request(json!(["7"])),&caller,&knobs).await.unwrap_err().code,"WIRE.EFFECT_TARGET_MISSING");
        assert!(values(&db,&schema,"receipt",7).await.is_empty());
        let original = db.query_one(&format!("SELECT done,note,units,custodian_id FROM {schema}.work_unit WHERE id=7"),&[]).await.unwrap();
        assert_eq!((original.get::<_,bool>(0),original.get::<_,String>(1),original.get::<_,i64>(2),original.get::<_,i64>(3)),(false,"old".into(),2,1));
        for id in 1..=6 {
            for table in ["receipt","snapshot"] { assert_eq!(values(&db,&schema,table,id).await,vec![(None,None,None)],"{table} {id}"); }
            let parent = db.query_one(&format!("SELECT done,note,units,custodian_id FROM {schema}.work_unit WHERE id={id}"),&[]).await.unwrap();
            assert!(parent.get::<_,bool>(0));
            assert_eq!((parent.get::<_,Option<String>>(1),parent.get::<_,Option<i64>>(2),parent.get::<_,Option<i64>>(3)),(None,None,None));
        }
        // A non-null typed path still copies its value, whereas explicit null
        // intentionally clears it and omitted nullable create still defaults.
        assert_eq!(apply(&mut db,&f,&request(json!(["8"])),&caller,&knobs).await.unwrap().changed,ids(&[8]));
        let nonnull = (Some("new".to_owned()),Some(5),Some(1));
        let empty = (None,None,None);
        assert_eq!(values(&db,&schema,"receipt",8).await,vec![if create==Some(DYNAMIC){nonnull.clone()}else{empty.clone()}]);
        assert_eq!(values(&db,&schema,"snapshot",8).await,vec![if update==DYNAMIC{nonnull}else{empty}]);
        db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    }
}
