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
  expose create { fields id, parent, title; allow actor != null and distinctUuid(this) }
}
predicate distinctUuid(p: UuidFolder) = p.parent = null or p.id != p.parent
resource PlainFolder {
  fields { id: Id; identity: Text }
  rows read when true
  expose create { fields id, identity; allow actor != null and validPlain(this) }
}
predicate validPlain(p: PlainFolder) = p.identity = "\"AIP create candidate identity probe\".id"
resource SimpleFolder {
  fields { id: Id; title: Text }
  rows read when true
  expose create { fields id, title; allow actor != null }
}
"#;
const ROOT_UUID: &str = "00000000-0000-4000-8000-000000000100";
const FIRST_UUID: &str = "00000000-0000-4000-8000-000000000101";
const SECOND_UUID: &str = "00000000-0000-4000-8000-000000000102";

fn facts() -> Value {
    let resource = |identity: &str, parent: &str, allow: &str| json!({
        "fields":{"id":identity,"parent":format!("{parent}?"),"title":"Text"},
        "rows":"true",
        "exposeCreate":{"fields":["id","parent","title"],"allow":allow}
    });
    let h = json!({"actor":"principal","predicates":{
        "distinctUuid":{"params":{"p":"UuidFolder"},"body":"p.parent = null or p.id != p.parent"},
        "validPlain":{"params":{"p":"PlainFolder"},"body":r#"p.identity = "\"AIP create candidate identity probe\".id""#}
    },"resources":{
        "Folder":resource("Id","Folder","actor != null and (parent = null or this.id != parent)"),
        "UuidFolder":resource("Uuid","UuidFolder","actor != null and distinctUuid(this)"),
        "PlainFolder":{"fields":{"id":"Id","identity":"Text"},"rows":"true","exposeCreate":{"fields":["id","identity"],"allow":"actor != null and validPlain(this)"}},
        "SimpleFolder":{"fields":{"id":"Id","title":"Text"},"rows":"true","exposeCreate":{"fields":["id","title"],"allow":"actor != null"}}
    }});
    let embedded = SOURCE.replace('\\',"\\\\");
    let forms = [
        (Form::A,SOURCE.to_owned()),
        (Form::ETs,format!("import {{ aip }} from '@aip/define'; export default aip\x60{embedded}\x60;")),
        (Form::EPy,format!("from aip.define import aip\nSPEC = aip(\"\"\"{embedded}\"\"\")")),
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
    let sequence = db.query_one(&format!("SELECT last_value,is_called FROM {schema}.folder_id_seq"),&[]).await.unwrap();
    if invalid.is_empty() {
        // Two authorized generated creates and two denied generated-id
        // policies each reserve one id; the denied requests commit no row.
        assert_eq!((sequence.get::<_,i64>(0),sequence.get::<_,bool>(1)),(4,true));
    }
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    assert!(invalid.is_empty(),"existing documented new-row identity predicate failed closed: {invalid:?}");
}


#[tokio::test]
async fn pg_nonidentity_policy_and_explicit_paths_preserve_normal_sequence_allocation() {
    let f = facts();
    let schema = format!("aip_nondependent_identity_allow_{}",std::process::id());
    let mut db = connect_with_url(DB).await.unwrap();
    sqlgen::try_set_schema(&schema).unwrap();
    for stmt in sqlgen::create_ddl_in(&schema,&f).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|e|panic!("{stmt}: {e}"));
    }
    async fn sequence(db:&tokio_postgres::Client,schema:&str,table:&str)->(i64,bool) {
        let row = db.query_one(&format!("SELECT last_value,is_called FROM {schema}.{table}_id_seq"),&[]).await.unwrap();
        (row.get(0),row.get(1))
    }
    for (resource,table,field,valid) in [
        ("PlainFolder","plain_folder","identity",r#""AIP create candidate identity probe".id"#),
        ("SimpleFolder","simple_folder","title","ordinary"),
    ] {
        let before = sequence(&db,&schema,table).await;
        assert_eq!(before,(1,false));
        let mut values = json!({});
        values[field] = json!(valid);
        let denied = create(&mut db,&f,resource,values.clone(),IdWire::SafeNumber,None).await.unwrap_err();
        assert_eq!(denied.code,"WIRE.FORBIDDEN");
        assert_eq!(sequence(&db,&schema,table).await,before,"denied policy must not reserve an unused identity");
        if resource=="PlainFolder" {
            // The policy literal has the exact probe spelling, but is a bound
            // value. The field name identity also starts with id. Neither is
            // an identity dependency.
            let denied = create(&mut db,&f,resource,json!({"identity":"not-matching"}),IdWire::SafeNumber,Some(1)).await.unwrap_err();
            assert_eq!(denied.code,"WIRE.FORBIDDEN");
            assert_eq!(sequence(&db,&schema,table).await,before);
        }
        let mut explicit = values.clone();
        explicit["id"] = json!(100);
        let supplied = create(&mut db,&f,resource,explicit,IdWire::SafeNumber,Some(1)).await.unwrap();
        assert_eq!(supplied.created_rows[0].1.unwrap().to_string(),"100");
        assert_eq!(sequence(&db,&schema,table).await,before);
        let created = create(&mut db,&f,resource,values,IdWire::SafeNumber,Some(1)).await.unwrap();
        assert_eq!(created.created_rows[0].1.unwrap().to_string(),"1");
        assert_eq!(sequence(&db,&schema,table).await,(1,true));
        let count:i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.{table}"),&[]).await.unwrap().get(0);
        assert_eq!(count,2);
    }
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
