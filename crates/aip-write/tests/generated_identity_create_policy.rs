//! Native existing create-policy/identity boundary regression (disposable DB only).
use aip_definition::{digest, load_str, Form};
use aip_read::{connect_with_url, id_wire::IdWire, plan::{Caller, Reject}, sqlgen};
use aip_write::{bundle_in, checks_in, BundleResult, Knobs};
use serde_json::{json, Value};

const DB: &str = aip_test_support::test_database_url!();
const SOURCE: &str = r#"
actor principal
resource Folder {
  fields { id: Id; parent: Folder?; title: Text }
  rows read when true
  expose create { fields id, parent, title; allow actor != null and (parent = null or this.id != parent) }
}
resource UuidFolder {
  fields { id: Uuid; parent: UuidFolder?; title: Text }
  rows read when true
  expose create { fields id, parent, title; allow actor != null and (parent = null or this.id != parent) }
}
"#;
const ROOT_UUID: &str = "00000000-0000-4000-8000-000000000100";
const FIRST_UUID: &str = "00000000-0000-4000-8000-000000000101";
const SECOND_UUID: &str = "00000000-0000-4000-8000-000000000102";

fn facts() -> Value {
    let resource = |identity: &str, parent: &str| json!({
        "fields":{"id":identity,"parent":format!("{parent}?"),"title":"Text"},
        "rows":"true",
        "exposeCreate":{"fields":["id","parent","title"],"allow":"actor != null and (parent = null or this.id != parent)"}
    });
    let h = json!({"actor":"principal","resources":{
        "Folder":resource("Id","Folder"),"UuidFolder":resource("Uuid","UuidFolder")
    }});
    let forms = [
        (Form::A,SOURCE.to_owned()),
        (Form::ETs,format!("import {{ aip }} from '@aip/define'; export default aip\x60{SOURCE}\x60;")),
        (Form::EPy,format!("from aip.define import aip\nSPEC = aip(\"\"\"{SOURCE}\"\"\")")),
        (Form::HTs,format!("import {{ define }} from '@aip/define'; export const spec = define({h});")),
        (Form::HPy,format!("from aip.define import define\nSPEC = define({h})")),
    ];
    let mut canonical = None;
    for (form, source) in forms {
        let f = load_str(&source,form).unwrap_or_else(|e|panic!("{form:?}: {e:?}")).execution;
        if let Some(expected) = &canonical {
            assert_eq!(&f,expected,"{form:?}");
            assert_eq!(digest(&f),digest(expected),"{form:?}");
        } else { canonical = Some(f); }
    }
    canonical.unwrap()
}

#[test]
fn new_row_identity_predicate_compiles_on_all_five_authoring_surfaces() {
    let f = facts();
    for resource in ["Folder","UuidFolder"] {
        let policy = &f["resources"][resource]["exposeCreate"]["allow"];
        let rendered = policy.to_string();
        assert!(rendered.contains(r#""root":"this","segs":[]"#),"{policy}");
    }
}

async fn create(db: &mut tokio_postgres::Client, f: &Value, resource: &str, values: Value, wire: IdWire, actor_id: Option<i64>) -> Result<BundleResult, Reject> {
    let tx = db.transaction().await.unwrap();
    let caller = Caller { actor_id, now: "2026-12-28T00:00:00Z".into() };
    let knobs = Knobs::default();
    let result = bundle_in(&tx,f,&json!({"atomic":[{"create":resource,"values":values}]}),&caller,&knobs,wire).await;
    match result {
        Ok(out) => {
            checks_in(&tx,f,&caller,&knobs).await.unwrap();
            tx.commit().await.unwrap();
            Ok(out)
        }
        Err(error) => {
            tx.rollback().await.unwrap();
            Err(error)
        }
    }
}

#[tokio::test]
async fn pg_generated_identity_is_present_in_the_same_candidate_row_checked_by_create_allow() {
    let f = facts();
    let schema = format!("aip_generated_identity_allow_{}",std::process::id());
    let mut db = connect_with_url(DB).await.unwrap();
    sqlgen::try_set_schema(&schema).unwrap();
    for stmt in sqlgen::create_ddl_in(&schema,&f).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|e|panic!("{stmt}: {e}"));
    }
    db.batch_execute(&format!("INSERT INTO {schema}.folder(id,parent_id,title) VALUES (100,NULL,'root'); INSERT INTO {schema}.uuid_folder(id,parent_id,title) VALUES ('{ROOT_UUID}',NULL,'root');")).await.unwrap();

    let mut invalid = Vec::new();
    for (wire,numeric_parent,explicit_numeric,explicit_uuid) in [
        (IdWire::SafeNumber,json!(100),json!(101),FIRST_UUID),
        (IdWire::DecimalString,json!("100"),json!("102"),SECOND_UUID),
    ] {
        for (resource,table,parent,explicit) in [
            ("Folder","folder",numeric_parent,explicit_numeric),
            ("UuidFolder","uuid_folder",json!(ROOT_UUID),json!(explicit_uuid)),
        ] {
            let explicit_title = format!("explicit-{wire:?}");
            let generated_title = format!("generated-{wire:?}");
            let denied_title = format!("denied-{wire:?}");
            let supplied = create(&mut db,&f,resource,json!({"id":explicit,"parent":parent,"title":explicit_title}),wire,Some(1)).await.unwrap();
            assert_eq!(supplied.created,1);
            let expected_id = explicit.as_str().map(str::to_owned).unwrap_or_else(||explicit.to_string());
            assert_eq!(supplied.created_rows[0].1.unwrap().to_string(),expected_id);

            // Existing explicit-ID policy controls reject self-parent and anonymous
            // creates before insertion; no alternate authority or changed data.
            let refusal = create(&mut db,&f,resource,json!({"id":parent,"parent":parent,"title":"self-parent-refused"}),wire,Some(1)).await.unwrap_err();
            assert_eq!(refusal.code,"WIRE.FORBIDDEN");
            let refusal = create(&mut db,&f,resource,json!({"id":explicit,"parent":parent,"title":"anonymous-explicit"}),wire,None).await.unwrap_err();
            assert_eq!(refusal.code,"WIRE.FORBIDDEN");

            let generated = create(&mut db,&f,resource,json!({"parent":parent,"title":generated_title}),wire,Some(1)).await;
            match generated {
                Ok(out) => {
                    assert_eq!(out.created,1);
                    let id = out.created_rows[0].1.unwrap().to_string();
                    assert_ne!(id,expected_id);
                    let row = db.query_one(&format!("SELECT id::text,parent_id::text,title FROM {schema}.{table} WHERE title=$1"),&[&generated_title]).await.unwrap();
                    assert_eq!(row.get::<_,String>(0),id);
                    assert_eq!(row.get::<_,String>(1),parent.as_str().map(str::to_owned).unwrap_or_else(||parent.to_string()));
                    assert_eq!(row.get::<_,String>(2),generated_title);
                }
                Err(error) => {
                    assert_eq!(error.code,"WIRE.INTERNAL","{resource}/{wire:?}: {error:?}");
                    assert!(error.msg.contains("42703"),"{resource}/{wire:?}: {error:?}");
                    invalid.push(format!("{resource}/{wire:?}: {error:?}"));
                }
            }
            let denied = create(&mut db,&f,resource,json!({"parent":parent,"title":denied_title}),wire,None).await.unwrap_err();
            match denied.code {
                "WIRE.FORBIDDEN" => {}
                "WIRE.INTERNAL" => {
                    assert!(denied.msg.contains("42703"),"{denied:?}");
                    invalid.push(format!("denied {resource}/{wire:?}: {denied:?}"));
                }
                _ => panic!("unexpected denied create: {denied:?}"),
            }
            let count: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.{table} WHERE title IN ('self-parent-refused','anonymous-explicit',$1)"),&[&denied_title]).await.unwrap().get(0);
            assert_eq!(count,0,"no refused rows persisted");
        }
    }
    for table in ["folder","uuid_folder"] {
        let count:i64=db.query_one(&format!("SELECT count(*) FROM {schema}.{table} WHERE title LIKE 'explicit-%'"),&[]).await.unwrap().get(0);
        assert_eq!(count,2);
        let count:i64=db.query_one(&format!("SELECT count(*) FROM {schema}.{table} WHERE title LIKE 'generated-%'"),&[]).await.unwrap().get(0);
        let failures=invalid.iter().filter(|s|!s.starts_with("denied ") && s.starts_with(if table=="folder"{"Folder/"}else{"UuidFolder/"})).count() as i64;
        assert_eq!(count,2-failures,"every successful result persisted");
    }
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    assert!(invalid.is_empty(),"existing documented new-row identity predicate failed closed: {invalid:?}");
}
