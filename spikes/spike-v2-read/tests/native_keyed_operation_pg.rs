//! Runs the keyed native operation SQL against PostgreSQL. It lives in its own test binary because the SQL schema name
//! is fixed once per process and the planner-only tests in `native_keyed_operation.rs` use the default schema.
use serde_json::json;
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::plan::{plan_native_keyed_operation, Caller};

const DB: &str = aip_test_support::test_database_url!();

async fn fetch_json(db: &tokio_postgres::Client, facts: &serde_json::Value, caller: &Caller, id: &str) -> Vec<serde_json::Value> {
    let plan = plan_native_keyed_operation(facts, "postTarget", &json!({ "postId": id }), caller, Default::default()).unwrap();
    let params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = plan.params.iter().map(|value| value as _).collect();
    db.query(&plan.sql, &params).await.unwrap().into_iter().map(|row| row.get::<_, serde_json::Value>(0)).collect()
}

#[tokio::test]
async fn keyed_sql_executes_on_postgres_and_a_denied_or_missing_key_returns_no_row() {
    let source = r#"
resource Member { fields { id: Id } }
actor Member
predicate visibleTo(viewer: Member, target: Post) = target.active and target.author = viewer
predicate isFirst(target: Post) = target.first
resource Forum { fields { id: Id } }
resource Topic { fields { id: Id; forum: Forum } }
resource Post { fields { id: Id; topic: Topic; author: Member; active: Bool; first: Bool } }
operation read postTarget {
  input { postId: Post.Id }
  output { topicId: Topic.Id; firstPost: Bool; forumId: Forum.Id? }
  allow visibleTo(actor, this)
  effect none
  deadline 2s
  native keyed Post {
    key postId = id
    path topicId = topic.id
    predicate firstPost = isFirst
    path forumId = topic.forum.id when firstPost
  }
}
"#;
    let facts = load_str(source, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let schema =
        format!("aip_native_keyed_{}_{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    spike_v2_read::sqlgen::set_schema(&schema);
    let db = spike_v2_read::connect_with_url(DB).await.unwrap();
    for statement in spike_v2_read::sqlgen::create_ddl_in(&schema, &facts).unwrap() {
        db.batch_execute(&statement).await.unwrap_or_else(|error| panic!("{statement}: {error}"));
    }
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES (7), (8); INSERT INTO {schema}.forum(id) VALUES (3); \
         INSERT INTO {schema}.topic(id, forum_id) VALUES (5, 3); \
         INSERT INTO {schema}.post(id, topic_id, author_id, active, first) VALUES (41, 5, 7, true, true), (42, 5, 7, true, false), (43, 5, 7, false, true), (44, 5, 8, true, true)"
    ))
    .await
    .unwrap();
    let caller = Caller { actor_id: Some(7), now: "2026-11-07T00:00:00Z".into() };
    // The operation route reads one json column; execute() decodes text, so mirror what the transport does.
    let fetch = |id: &'static str| fetch_json(&db, &facts, &caller, id);
    assert_eq!(fetch("41").await, [json!({"topicId":5,"firstPost":true,"forumId":3})]);
    assert_eq!(fetch("42").await, [json!({"topicId":5,"firstPost":false,"forumId":null})]);
    for denied_or_missing in ["43", "44", "999"] {
        assert!(fetch(denied_or_missing).await.is_empty(), "{denied_or_missing} must be indistinguishable from a miss");
    }
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
