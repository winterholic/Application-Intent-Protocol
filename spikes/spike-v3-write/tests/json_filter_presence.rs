//! Equality filter values are required keys, not implicit JSON nulls.
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect_with_url, execute, id_wire::{encode_rows, EntityId, IdWire}, plan::{plan_read_with_wire,Caller}, sqlgen};
use spike_v3_write::{apply_in_with_wire, checks_in, Knobs};
use serde_json::{json, Value};

const DB:&str=aip_test_support::test_database_url!();
const SOURCE:&str=r#"
resource Member { fields { id: Id } }
actor Member
resource Item {
  fields { id: Id; owner: Member; payload: Json?; marker: Json; label: Text; done: Bool }
  rows read when owner = actor
  expose read {
    select id, payload, marker, label, done
    filter payload.eq, payload.isNull, marker.eq, label.eq
    sort id
    budget { rows 10; depth 1; deadline 2s; cost 300; booleanFilter }
  }
  transition mark {
    from done = false
    to done = true
    allow owner = actor
  }
  expose apply mark { target where; bulk maxRows 5 }
}
"#;
const WIRES:[IdWire;3]=[IdWire::Legacy,IdWire::SafeNumber,IdWire::DecimalString];

fn facts()->Value { load_str(SOURCE,Form::A).unwrap_or_else(|e|panic!("{e:?}")).execution }
fn caller()->Caller { Caller{actor_id:Some(1),now:"2026-12-28T00:00:00Z".into()} }
fn schema()->String { format!("aip_json_filter_presence_{}",std::process::id()) }
fn query(filters:Value)->Value { json!({"read":"Item","select":["id"],"filter":filters}) }
fn tree(filter:Value)->Value { json!({"read":"Item","select":["id"],"filterTree":filter}) }
fn request(filter:Value)->Value { json!({"apply":"Item.mark","target":{"where":[filter]}}) }
fn eq(field:&str,value:Value)->Value { json!({"field":field,"op":"eq","value":value}) }
fn missing(field:&str)->Value { json!({"field":field,"op":"eq"}) }
fn expected(ids:&[i64],wire:IdWire)->Vec<Value> {
    ids.iter().map(|id| if wire==IdWire::DecimalString {json!({"id":id.to_string()})} else {json!({"id":id})}).collect()
}

async fn seed(db:&tokio_postgres::Client,schema:&str,f:&Value) {
    sqlgen::try_set_schema(schema).unwrap();
    for stmt in sqlgen::create_ddl_in(schema,f).unwrap() { db.batch_execute(&stmt).await.unwrap_or_else(|e|panic!("{stmt}: {e}")); }
    db.batch_execute(&format!(r#"
        INSERT INTO {schema}.member(id) VALUES (1),(2);
        INSERT INTO {schema}.item(id,owner_id,payload,marker,label,done) VALUES
        (1,1,'null'::jsonb,'null'::jsonb,'json-null',false),
        (2,1,NULL,'{{"kind":"normal"}}'::jsonb,'sql-null',false),
        (3,1,'{{"kind":"normal"}}'::jsonb,'{{"kind":"normal"}}'::jsonb,'object',false),
        (4,2,'null'::jsonb,'null'::jsonb,'hidden',false),
        (5,1,'[]'::jsonb,'null'::jsonb,'array',false);
    "#)).await.unwrap();
}

async fn state(db:&impl tokio_postgres::GenericClient,schema:&str)->Vec<i64> {
    db.query(&format!("SELECT id FROM {schema}.item WHERE done ORDER BY id"),&[]).await.unwrap().iter().map(|r|r.get(0)).collect()
}

async fn read(db:&mut tokio_postgres::Client,f:&Value,req:Value,wire:IdWire)->Result<Vec<Value>,spike_v2_read::plan::Reject> {
    let plan=plan_read_with_wire(f,&req,&caller(),wire)?;
    let rows=execute(db,&plan).await?;
    encode_rows(rows,&plan.output_type,wire)
}

#[tokio::test]
async fn pg_explicit_json_null_sql_null_and_ordinary_scalar_controls_remain_distinct() {
    let f=facts();
    let schema=schema();
    let mut db=connect_with_url(DB).await.unwrap();
    seed(&db,&schema,&f).await;
    for wire in WIRES {
        for (req,ids) in [
            (query(json!([eq("payload",Value::Null)])),vec![1]),
            (query(json!([eq("marker",Value::Null)])),vec![1,5]),
            (query(json!([{"field":"payload","op":"isNull","value":true}])),vec![2]),
            (query(json!([{"field":"payload","op":"isNull","value":false}])),vec![1,3,5]),
            (query(json!([eq("payload",json!({"kind":"normal"}))])),vec![3]),
            (query(json!([eq("payload",json!([]))])),vec![5]),
            (query(json!([{"or":[eq("payload",Value::Null),eq("label",json!("object"))]}])),vec![1,3]),
            (tree(json!({"and":[{"or":[eq("label",json!("object")),eq("label",json!("array"))]},{"not":eq("label",json!("sql-null"))}]})),vec![3,5]),
        ] {
            assert_eq!(read(&mut db,&f,req,wire).await.unwrap(),expected(&ids,wire),"{wire:?}");
        }
        for req in [
            query(json!([missing("label")])),
            query(json!([{"field":"payload","op":"isNull"}])),
            tree(json!({"and":[{"not":missing("label")}]})),
        ] { assert_eq!(plan_read_with_wire(&f,&req,&caller(),wire).err().unwrap().code,"WIRE.BAD_VALUE"); }
        // Json filterTree is deliberately unsupported, even with an explicit value.
        assert_eq!(plan_read_with_wire(&f,&tree(eq("payload",Value::Null)),&caller(),wire).err().unwrap().code,"WIRE.FILTER_NOT_ALLOWED");
        let knobs=Knobs::default();
        let who=caller();
        for (condition,ids) in [(eq("payload",Value::Null),vec![1]),(eq("marker",Value::Null),vec![1,5]),(eq("payload",json!({"kind":"normal"})),vec![3]),(eq("label",json!("sql-null")),vec![2])] {
            let tx=db.transaction().await.unwrap();
            let result=apply_in_with_wire(&tx,&f,&request(condition),&who,&knobs,wire).await.unwrap();
            assert_eq!(result.changed,ids.iter().copied().map(EntityId::Number).collect::<Vec<_>>());
            checks_in(&tx,&f,&who,&knobs).await.unwrap();
            tx.commit().await.unwrap();
            assert_eq!(state(&db,&schema).await,ids);
            db.batch_execute(&format!("UPDATE {schema}.item SET done=false")).await.unwrap();
        }
        let tx=db.transaction().await.unwrap();
        assert_eq!(apply_in_with_wire(&tx,&f,&request(missing("label")),&who,&knobs,wire).await.unwrap_err().code,"WIRE.BAD_VALUE");
        assert_eq!(apply_in_with_wire(&tx,&f,&request(json!({"field":"payload","op":"isNull","value":true})),&who,&knobs,wire).await.unwrap_err().code,"WIRE.FILTER_NOT_ALLOWED");
        assert!(state(&tx,&schema).await.is_empty());
        tx.rollback().await.unwrap();
    }
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}

#[tokio::test]
async fn pg_missing_json_equality_value_rejects_reads_and_writes_without_altered_rows() {
    let f=facts();
    let schema=schema();
    let mut db=connect_with_url(DB).await.unwrap();
    seed(&db,&schema,&f).await;
    let who=caller();
    let knobs=Knobs::default();
    let mut false_accepts=vec![];
    for wire in WIRES {
        for (field,ids) in [("payload",vec![1]),("marker",vec![1,5])] {
            for (req,expected_old) in [
                (query(json!([missing(field)])),ids.clone()),
                (query(json!([{"or":[missing(field),eq("label",json!("object"))]}])),{let mut rows=ids.clone();rows.push(3);rows.sort();rows}),
            ] {
                match read(&mut db,&f,req,wire).await {
                    Err(error)=>assert_eq!(error.code,"WIRE.BAD_VALUE","{field} {wire:?}"),
                    Ok(rows)=>{
                        assert_eq!(rows,expected(&expected_old,wire));
                        false_accepts.push(format!("read {field} {wire:?}"));
                    }
                }
            }
            // Baseline physical behavior is observed only inside a disposable
            // caller-owned transaction and rolled back, never committed.
            let tx=db.transaction().await.unwrap();
            match apply_in_with_wire(&tx,&f,&request(missing(field)),&who,&knobs,wire).await {
                Err(error)=>{
                    assert_eq!(error.code,"WIRE.BAD_VALUE","{field} {wire:?}");
                    assert!(state(&tx,&schema).await.is_empty(),"rejected incomplete filter changed rows");
                }
                Ok(applied)=>{
                    assert_eq!(applied.changed,ids.iter().copied().map(EntityId::Number).collect::<Vec<_>>());
                    assert_eq!(state(&tx,&schema).await,ids);
                    false_accepts.push(format!("write {field} {wire:?}"));
                }
            }
            tx.rollback().await.unwrap();
            assert!(state(&db,&schema).await.is_empty(),"fixture rollback");
        }
    }
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    assert!(false_accepts.is_empty(),"missing Json.eq value was interpreted as explicit JSON null: {false_accepts:?}");
}
