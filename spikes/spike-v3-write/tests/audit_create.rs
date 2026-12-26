//! A created row leaves a business audit row in the same statement as the insert, like an update or a delete does.
//! A create that is refused, or rolled back with its bundle, leaves neither the row nor an audit row.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect_with_url, id_wire::IdWire, plan::Caller, sqlgen};
use spike_v3_write::{
    audit_ddl, bundle, compose,
    conflict::{upsert_in_with_knobs, UpsertOutcome, UpsertSpec},
    set_audit_table, Knobs, AUDIT_CREATE_TRANSITION,
};

const SOURCE: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Note {
  fields { id: Id; owner: Member; title: Text(1..20); pinned: Bool? }
  rows read when owner = actor
  expose create { allow owner = actor and title != "denied"; fields owner, title, pinned }
}
resource Draft {
  fields { id: Id; owner: Member; title: Text(1..20) }
  rows read when owner = actor
  expose compose { bulk maxRows 1; create Note from owner, title }
}
resource Slot {
  fields { id: Id; owner: Member; code: Text(1..20); label: Text(1..20) }
  rows read when owner = actor
  unique owner, code
  expose create { allow owner = actor; fields owner, code, label }
  transition revise { from true; allow owner = actor; to label = "updated" }
  expose apply revise { target id; bulk maxRows 1 }
}
"#;

type Row = (Option<i64>, String, Option<String>, String, String, i64, Value, Value);

async fn audit(db: &tokio_postgres::Client, schema: &str) -> Vec<Row> {
    db.query(&format!("SELECT actor_id,via,request_key,resource,transition,target_id,before,after FROM {schema}.aip_audit ORDER BY id"), &[])
        .await
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4), r.get(5), r.get(6), r.get(7)))
        .collect()
}

#[tokio::test]
async fn created_rows_are_audited_and_refused_or_rolled_back_creates_are_not() {
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let schema = format!("aip_audit_create_{}", std::process::id());
    sqlgen::set_schema(&schema);
    let mut db = connect_with_url(aip_test_support::test_database_url!()).await.unwrap();
    for statement in sqlgen::create_ddl_in(&schema, &facts).unwrap() {
        db.batch_execute(&statement).await.unwrap();
    }
    db.batch_execute(&audit_ddl(&schema)).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1),(2); INSERT INTO {schema}.draft(id,owner_id,title) VALUES(10,1,'composed')"
    ))
    .await
    .unwrap();
    set_audit_table(Some(format!("{schema}.aip_audit"))).unwrap();
    let caller = Caller { actor_id: Some(1), now: "2026-12-26T00:00:00Z".into() };
    let knobs = Knobs { audit_via: Some("apply"), audit_key: Some("k-create".into()), ..Knobs::default() };

    // A direct create records who made which row, through which path and key, with the stored values.
    let made =
        bundle(&mut db, &facts, &json!({"atomic":[{"create":"Note","values":{"owner":"1","title":"first","pinned":true}}]}), &caller, &knobs).await;
    // A refused create (allow is false) and a bundle whose second operation fails leave nothing at all.
    let denied = bundle(&mut db, &facts, &json!({"atomic":[{"create":"Note","values":{"owner":"1","title":"denied"}}]}), &caller, &knobs).await;
    let foreign = bundle(&mut db, &facts, &json!({"atomic":[{"create":"Note","values":{"owner":"2","title":"foreign"}}]}), &caller, &knobs).await;
    let rolled_back = bundle(
        &mut db,
        &facts,
        &json!({"atomic":[{"create":"Note","values":{"owner":"1","title":"rolled back"}},{"create":"Note","values":{"owner":"1","title":"denied"}}]}),
        &caller,
        &knobs,
    )
    .await;
    // A composed create is audited too.
    let composed = compose(
        &mut db,
        &facts,
        &json!({"compose":"Draft","targets":{"ids":["10"]},"steps":[{"create":"Note","values":{"owner":{"item":"owner"},"title":{"item":"title"}}}]}),
        &caller,
        &knobs,
    )
    .await;
    // The conflict-arbitrated create used by internal upserts audits only when the row is really inserted.
    let spec = UpsertSpec { resource: "Slot", key: &["owner", "code"], transition: "revise" };
    let upsert_candidate = json!({"owner":"1","code":"a","label":"fresh"});
    let mut results = vec![];
    for _ in 0..2 {
        let tx = db.build_transaction().isolation_level(tokio_postgres::IsolationLevel::Serializable).start().await.unwrap();
        let outcome = upsert_in_with_knobs(
            &tx,
            &facts,
            &spec,
            upsert_candidate.as_object().unwrap(),
            &serde_json::Map::new(),
            &caller,
            IdWire::DecimalString,
            &knobs,
        )
        .await;
        results.push(outcome.map(|o| matches!(o, UpsertOutcome::Created(_))));
        tx.commit().await.unwrap();
    }
    let rows = audit(&db, &schema).await;
    set_audit_table(None).unwrap();

    assert_eq!(made.unwrap().created, 1);
    assert_eq!(denied.unwrap_err().code, "WIRE.FORBIDDEN");
    // A row owned by someone else is refused before insert (the reference is not readable, or allow is false).
    let foreign = foreign.unwrap_err().code;
    assert!(["WIRE.FORBIDDEN", "WIRE.MISSING_TARGET"].contains(&foreign), "{foreign}");
    assert_eq!(rolled_back.unwrap_err().code, "WIRE.FORBIDDEN");
    assert_eq!(composed.unwrap().created, 1);
    assert_eq!(results.iter().map(|r| r.as_ref().ok().copied()).collect::<Vec<_>>(), vec![Some(true), Some(false)], "{results:?}");

    let notes: Vec<(i64, String)> =
        db.query(&format!("SELECT id,title FROM {schema}.note ORDER BY id"), &[]).await.unwrap().iter().map(|r| (r.get(0), r.get(1))).collect();
    assert_eq!(notes.iter().map(|n| n.1.as_str()).collect::<Vec<_>>(), vec!["first", "composed"], "refused and rolled-back creates left no rows");
    let slots: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.slot"), &[]).await.unwrap().get(0);
    assert_eq!(slots, 1);
    let slot_id: i64 = db.query_one(&format!("SELECT id FROM {schema}.slot"), &[]).await.unwrap().get(0);

    let expected: Vec<Row> = vec![
        (
            Some(1),
            "apply".into(),
            Some("k-create".into()),
            "Note".into(),
            AUDIT_CREATE_TRANSITION.into(),
            notes[0].0,
            Value::Null,
            json!({"id":notes[0].0,"owner":1,"title":"first","pinned":true}),
        ),
        (
            Some(1),
            "apply".into(),
            Some("k-create".into()),
            "Note".into(),
            AUDIT_CREATE_TRANSITION.into(),
            notes[1].0,
            Value::Null,
            json!({"id":notes[1].0,"owner":1,"title":"composed","pinned":null}),
        ),
        (
            Some(1),
            "apply".into(),
            Some("k-create".into()),
            "Slot".into(),
            AUDIT_CREATE_TRANSITION.into(),
            slot_id,
            Value::Null,
            json!({"id":slot_id,"owner":1,"code":"a","label":"fresh"}),
        ),
        // The second upsert hits the existing key, so it is a transition: audited as an update, not as a second create.
        (
            Some(1),
            "apply".into(),
            Some("k-create".into()),
            "Slot".into(),
            "revise".into(),
            slot_id,
            json!({"label":"fresh"}),
            json!({"label":"updated"}),
        ),
    ];
    assert_eq!(rows, expected, "one audit row per row actually created, none for refused or rolled-back creates; a key conflict audits the update");
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
