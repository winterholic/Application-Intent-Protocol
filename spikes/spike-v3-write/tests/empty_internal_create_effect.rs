//! Empty internal create effects are compiler-valid when the target has no
//! required caller fields. Each changed parent creates one default row.
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{
    connect_with_url,
    id_wire::{EntityId, IdWire},
    plan::Caller,
    sqlgen,
};
use spike_v3_write::{apply, apply_in_with_wire, bundle, checks_in, compose, Knobs};
use serde_json::{json, Value};

const DB: &str = aip_test_support::test_database_url!();
const SOURCE: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Receipt { fields { id: Id } }
resource BlankDraft { fields { id: Uuid; note: Text? } }
resource LabelReceipt { fields { id: Id; label: Text } }
resource WorkUnit {
  fields { id: Id; label: Text; done: Bool }
  rows read when true
  transition complete {
    allow actor != null
    from done = false
    to done = true
    repeat unchanged
    create Receipt {}
    create BlankDraft {}
    create LabelReceipt { label = label }
  }
  transition labelOnly {
    allow actor != null
    from done = false
    to done = true
    create LabelReceipt { label = label }
  }
  transition verify {
    allow actor != null
    from done = false
    to done = true
  }
  expose apply complete { target id; bulk maxRows 3 }
  expose apply labelOnly { target id; bulk maxRows 1 }
  expose apply verify { target id; bulk maxRows 1 }
  expose compose { bulk maxRows 2; transitions complete }
}
"#;

fn facts() -> Value {
    load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution
}

#[test]
fn empty_effects_are_compiler_valid_across_existing_embedded_forms() {
    let expected = facts();
    for (source,form) in [
        (format!("import {{ aip }} from '@aip/define';\nexport default aip`{SOURCE}`;"),Form::ETs),
        (format!("from aip.define import aip\nSPEC = aip('''{SOURCE}''')"),Form::EPy),
    ] {
        let actual = load_str(&source,form).unwrap_or_else(|errors| panic!("{form:?}: {errors:?}")).execution;
        assert_eq!(actual,expected);
    }
    let effects = &expected["resources"]["WorkUnit"]["transitions"]["complete"]["effects"];
    assert_eq!(effects[0],json!({"create":"Receipt","values":{}}));
    assert_eq!(effects[1],json!({"create":"BlankDraft","values":{}}));
    for resource in ["Receipt","BlankDraft","LabelReceipt"] {
        assert!(expected["resources"][resource]["exposeCreate"].is_null(),"{resource}");
    }
}

fn caller() -> Caller {
    Caller { actor_id: Some(1), now: "2026-12-28T00:00:00Z".into() }
}

fn request(name: &str, ids: Value) -> Value {
    json!({"apply":format!("WorkUnit.{name}"),"target":{"ids":ids}})
}

fn ids(values: &[i64]) -> Vec<EntityId> {
    values.iter().copied().map(EntityId::Number).collect()
}

async fn assert_counts(db: &tokio_postgres::Client, schema: &str, count: i64, expected_labels: &[&str]) {
    for resource in ["receipt","blank_draft"] {
        let row = db.query_one(&format!("SELECT count(*),count(DISTINCT id),count(id) FROM {schema}.{resource}"), &[]).await.unwrap();
        assert_eq!((row.get::<_,i64>(0),row.get::<_,i64>(1),row.get::<_,i64>(2)),(count,count,count),"{resource}");
    }
    let null_count: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.blank_draft WHERE note IS NULL"), &[]).await.unwrap().get(0);
    assert_eq!(null_count, count);
    let labels: Vec<String> = db.query(&format!("SELECT label FROM {schema}.label_receipt ORDER BY label"), &[]).await.unwrap()
        .iter().map(|row| row.get(0)).collect();
    assert_eq!(labels,expected_labels.iter().map(|label| (*label).to_owned()).collect::<Vec<_>>(),"nonempty create effects");
}

#[tokio::test]
async fn pg_empty_internal_create_per_changed_parent_and_repeat_rollback() {
    let facts = facts();
    let schema = format!("aip_empty_create_effect_{}",std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let mut db = connect_with_url(DB).await.unwrap();
    for stmt in sqlgen::create_ddl_in(&schema,&facts).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|error| panic!("{stmt}: {error}"));
    }
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES (1);
         INSERT INTO {schema}.work_unit(id,label,done) VALUES
         (1,'a',false),(2,'b',false),(3,'c',false),(4,'d',false),(5,'e',false),(6,'f',false),(7,'g',false),(8,'h',false)"
    )).await.unwrap();
    let who = caller();
    let knobs = Knobs::default();

    // A normal nonempty effect is already supported and remains unchanged.
    let nonempty = apply(&mut db,&facts,&request("labelOnly",json!(["8"])),&who,&knobs).await.unwrap();
    assert_eq!(nonempty.changed,ids(&[8]));
    assert_counts(&db,&schema,0,&["h"]).await;

    let complete = request("complete",json!(["1","2"]));
    let first = match apply(&mut db,&facts,&complete,&who,&knobs).await {
        Ok(result) => result,
        Err(error) => {
            // Preserve real baseline evidence and prove its failed transition
            // did not leave either state changes or partial internal creates.
            assert_counts(&db,&schema,0,&["h"]).await;
            let changed: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.work_unit WHERE id IN (1,2) AND done"),&[]).await.unwrap().get(0);
            assert_eq!(changed,0);
            db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
            panic!("ordinary empty internal create failed: {error:?}");
        }
    };
    assert_eq!(first.changed,ids(&[1,2]));
    assert!(first.unchanged.is_empty());
    assert_counts(&db,&schema,2,&["a","b","h"]).await;

    // Existing repeat unchanged contract applies no effects to unchanged rows.
    let again = apply(&mut db,&facts,&complete,&who,&knobs).await.unwrap();
    assert!(again.changed.is_empty());
    assert_eq!(again.unchanged,ids(&[1,2]));
    assert_counts(&db,&schema,2,&["a","b","h"]).await;

    let result = bundle(&mut db,&facts,&json!({"atomic":[request("complete",json!(["3","4"]))]}),&who,&knobs).await.unwrap();
    assert_eq!(result.applied[0].changed,ids(&[3,4]));
    assert_counts(&db,&schema,4,&["a","b","c","d","h"]).await;
    let result = compose(&mut db,&facts,&json!({"compose":"WorkUnit","targets":{"ids":["5"]},"steps":[{"transition":"complete"}]}),&who,&knobs).await.unwrap();
    assert_eq!(result.applied[0].changed,ids(&[5]));
    assert_counts(&db,&schema,5,&["a","b","c","d","e","h"]).await;

    // A later invalid ordinary business step rolls back both generated
    // identities and updates in the same transaction.
    let rolled_back = bundle(&mut db,&facts,&json!({"atomic":[request("complete",json!(["6"])),request("verify",json!(["1"]))]}),&who,&knobs).await;
    assert_eq!(rolled_back.unwrap_err().code,"WIRE.INVALID_STATE");
    assert_counts(&db,&schema,5,&["a","b","c","d","e","h"]).await;
    let done: bool = db.query_one(&format!("SELECT done FROM {schema}.work_unit WHERE id=6"),&[]).await.unwrap().get(0);
    assert!(!done);

    // The shared existing transaction entry also accepts both stable ID wires.
    for (wire,target,n) in [(IdWire::SafeNumber,json!([6]),6),(IdWire::DecimalString,json!(["7"]),7)] {
        let tx = db.transaction().await.unwrap();
        let result = apply_in_with_wire(&tx,&facts,&request("complete",target),&who,&knobs,wire).await.unwrap();
        assert_eq!(result.changed,ids(&[n]));
        checks_in(&tx,&facts,&who,&knobs).await.unwrap();
        tx.commit().await.unwrap();
    }
    assert_counts(&db,&schema,7,&["a","b","c","d","e","f","g","h"]).await;
    let state: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.work_unit WHERE done"),&[]).await.unwrap().get(0);
    assert_eq!(state,8);
    let uuids: Vec<String> = db.query(&format!("SELECT id::text FROM {schema}.blank_draft"),&[]).await.unwrap().iter().map(|r| r.get(0)).collect();
    assert!(uuids.iter().all(|id| id.len() == 36));
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
