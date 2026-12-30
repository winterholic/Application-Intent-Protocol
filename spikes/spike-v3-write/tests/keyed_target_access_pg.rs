//! `targetAccess allow` on a keyed one-row delete: the transition's own `allow` decides who may delete a row that
//! `rows read` hides. Without the option the same row stays invisible to the write path.
use serde_json::json;
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect_with_url, plan::Caller, sqlgen};
use spike_v3_write::{apply, bundle, Knobs};
use std::time::{SystemTime, UNIX_EPOCH};

const DB: &str = aip_test_support::test_database_url!();

const SOURCE: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Note {
  fields { id: Id; owner: Member }
  rows read when false
  transition remove { allow owner = actor; from true; delete }
  expose apply remove { target id; bulk maxRows 1; targetAccess allow }
  transition purge { allow owner = actor; from true; delete }
  expose apply purge { target id; bulk maxRows 1 }
}
"#;

#[tokio::test]
async fn explicit_target_access_lets_allow_decide_and_default_keeps_the_read_gate() {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let schema = format!("aip_v3_target_access_{}_{}", std::process::id(), nonce);
    sqlgen::set_schema(&schema);
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let mut db = connect_with_url(DB).await.unwrap();
    for statement in sqlgen::create_ddl(&facts).unwrap() {
        db.batch_execute(&statement).await.unwrap();
    }
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES (1), (2); \
         INSERT INTO {schema}.note(id, owner_id) VALUES (10,1), (11,1), (12,1), (13,1)"
    ))
    .await
    .unwrap();
    let owner = Caller { actor_id: Some(1), now: "2026-11-07T00:00:00Z".into() };
    let other = Caller { actor_id: Some(2), now: "2026-11-07T00:00:00Z".into() };
    let count = |id: i64| format!("SELECT count(*) FROM {schema}.note WHERE id={id}");

    // The owner deletes a row `rows read` hides because the opted-in transition lets `allow` decide.
    let remove = |id: &str| json!({"apply":"Note.remove","target":{"ids":[id]}});
    apply(&mut db, &facts, &remove("10"), &owner, &Knobs::default()).await.unwrap_or_else(|refusal| panic!("{refusal:?}"));
    assert_eq!(db.query_one(&count(10), &[]).await.unwrap().get::<_, i64>(0), 0);

    // A caller that fails `allow` cannot use the option to delete someone else's row, and the row survives.
    let refusal = apply(&mut db, &facts, &remove("11"), &other, &Knobs::default()).await.unwrap_err();
    assert_ne!(refusal.code, "WIRE.INTERNAL", "{refusal:?}");
    assert_eq!(db.query_one(&count(11), &[]).await.unwrap().get::<_, i64>(0), 1);

    // The default transition keeps the row-read gate: the hidden row is a missing target even for its owner.
    let refusal = apply(&mut db, &facts, &json!({"apply":"Note.purge","target":{"ids":["12"]}}), &owner, &Knobs::default()).await.unwrap_err();
    assert_eq!(refusal.code, "WIRE.MISSING_TARGET", "{refusal:?}");
    assert_eq!(db.query_one(&count(12), &[]).await.unwrap().get::<_, i64>(0), 1);

    // The opt-in is for the id target only, in bundles as well.
    let refusal = apply(&mut db, &facts, &json!({"apply":"Note.remove","target":{"where":[]}}), &owner, &Knobs::default()).await.unwrap_err();
    assert_eq!(refusal.code, "WIRE.TARGET_NOT_ALLOWED", "{refusal:?}");
    bundle(&mut db, &facts, &json!({"atomic":[remove("13")]}), &owner, &Knobs::default()).await.unwrap_or_else(|refusal| panic!("{refusal:?}"));
    assert_eq!(db.query_one(&count(13), &[]).await.unwrap().get::<_, i64>(0), 0);

    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
