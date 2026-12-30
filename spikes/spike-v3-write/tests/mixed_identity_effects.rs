use serde_json::json;
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect_with_url, plan::Caller, sqlgen};
use spike_v3_write::Knobs;

const DB: &str = aip_test_support::test_database_url!();

fn caller(actor_id: i64) -> Caller {
    Caller { actor_id: Some(actor_id), now: "2026-10-07T00:00:00Z".into() }
}

#[tokio::test]
async fn bounded_update_uses_child_identity_type_for_both_mixed_id_directions() {
    let schema = format!("aip_mixed_effect_{}", std::process::id());
    sqlgen::set_schema(&schema);
    for (parent, child, parent_id, child_id) in
        [("Id", "Uuid", "100", "aaaaaaaa-0000-4000-8000-000000000001"), ("Uuid", "Id", "bbbbbbbb-0000-4000-8000-000000000001", "200")]
    {
        let source = format!(
            r#"
resource Member {{ fields {{ id: Id }} }}
actor Member
resource Parent {{
  fields {{ id: {parent}; owner: Member; done: Bool }}
  rows read when owner = actor
  transition finish {{
    from done = false
    to done = true
    allow owner = actor
    update many Child maxRows 2 where parent = this.id {{ done = true }}
  }}
  expose apply finish {{ target id; bulk maxRows 1 }}
}}
resource Child {{
  fields {{ id: {child}; parent: Parent; done: Bool }}
  rows read when false
}}
"#
        );
        let facts = load_str(&source, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
        let mut db = connect_with_url(DB).await.unwrap();
        for statement in sqlgen::create_ddl_in(&schema, &facts).unwrap() {
            db.batch_execute(&statement).await.unwrap();
        }
        db.batch_execute(&format!(
            "INSERT INTO {schema}.member(id) VALUES (1);
             INSERT INTO {schema}.parent(id,owner_id,done) VALUES ('{parent_id}',1,false);
             INSERT INTO {schema}.child(id,parent_id,done) VALUES ('{child_id}','{parent_id}',false)"
        ))
        .await
        .unwrap();
        let tx = db.transaction().await.unwrap();
        let result = spike_v3_write::apply_in_with_wire(
            &tx,
            &facts,
            &json!({"apply":"Parent.finish","target":{"ids":[parent_id]}}),
            &caller(1),
            &Knobs::default(),
            spike_v2_read::id_wire::IdWire::DecimalString,
        )
        .await
        .unwrap();
        assert_eq!(result.changed.len(), 1);
        tx.commit().await.unwrap();
        assert!(db.query_one(&format!("SELECT done FROM {schema}.child"), &[]).await.unwrap().get::<_, bool>(0));
        db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    }
}
