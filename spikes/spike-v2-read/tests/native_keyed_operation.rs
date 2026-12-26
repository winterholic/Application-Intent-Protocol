use serde_json::json;
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::plan::{plan_native_keyed_operation, Caller};

const SPEC: &str = r#"
actor principal
predicate canDeletePost(target: Post) = target.active
predicate isDeleteFirstPost(target: Post) = target.active
resource Forum { fields { id: Id } }
resource Topic { fields { id: Id; forum: Forum } }
resource Post { fields { id: Id; topic: Topic; active: Bool } }
operation read deletePostTarget {
  input { postId: Post.Id }
  output { topicId: Topic.Id; firstPost: Bool; forumId: Forum.Id? }
  allow canDeletePost(this) and isDeleteFirstPost(this)
  effect none
  deadline 2s
  native keyed Post {
    key postId = id
    path topicId = topic.id
    predicate firstPost = isDeleteFirstPost
    path forumId = topic.forum.id when firstPost
  }
}
"#;

fn facts() -> serde_json::Value {
    load_str(SPEC, Form::A).unwrap().execution
}

#[test]
fn planner_emits_one_keyed_sql_with_server_allow_and_typed_outputs() {
    let facts = facts();
    let caller = Caller { actor_id: Some(7), now: "2026-11-07T00:00:00Z".into() };
    let plan = plan_native_keyed_operation(&facts, "deletePostTarget", &json!({"postId": "41"}), &caller, Default::default()).unwrap();
    assert_eq!(plan.params, vec![Some("41".to_string())]);
    assert!(plan.sql.contains("WHERE m1.id = $1::text::bigint"), "{}", plan.sql);
    assert!(plan.sql.contains("AND COALESCE(("), "server allow must fail closed: {}", plan.sql);
    assert!(plan.sql.contains("COALESCE(("), "{}", plan.sql);
    assert!(plan.sql.contains("CASE WHEN COALESCE(("), "reply forum output must be null");
    assert!(plan.sql.contains("json_build_object"));
    assert_eq!(plan.output_type["rows"]["topicId"]["ty"], "Id<Topic>");
    assert_eq!(plan.output_type["rows"]["topicId"]["nullable"], false);
    assert_eq!(plan.output_type["rows"]["firstPost"]["ty"], "Bool");
    assert_eq!(plan.output_type["rows"]["firstPost"]["nullable"], false);
    assert_eq!(plan.output_type["rows"]["forumId"]["ty"], "Id<Forum>");
    assert_eq!(plan.output_type["rows"]["forumId"]["nullable"], true);
}

#[test]
fn denied_keyed_operation_keeps_key_binding_and_nulls_conditional_output() {
    let denied_spec = SPEC.replace("predicate isDeleteFirstPost(target: Post) = target.active", "predicate isDeleteFirstPost(target: Post) = false");
    let facts = load_str(&denied_spec, Form::A).unwrap().execution;
    let caller = Caller { actor_id: Some(7), now: "2026-11-07T00:00:00Z".into() };
    let plan = plan_native_keyed_operation(&facts, "deletePostTarget", &json!({"postId": "41"}), &caller, Default::default()).unwrap();

    assert_eq!(plan.params, vec![Some("41".to_string())]);
    assert!(plan.sql.contains("WHERE m1.id = $1::text::bigint"), "{}", plan.sql);
    assert!(plan.sql.contains("AND COALESCE((("), "denied allow must fail closed: {}", plan.sql);
    assert!(plan.sql.contains("AND FALSE)), false)"), "denied allow must contain the false predicate: {}", plan.sql);
    assert!(plan.sql.contains("CASE WHEN COALESCE((FALSE), false) THEN"), "denied nullable projection must become NULL: {}", plan.sql);
    assert_eq!(plan.output_type["rows"]["forumId"]["nullable"], true);
}

#[test]
fn planner_rejects_malformed_native_key_before_sql_generation() {
    let facts = facts();
    let caller = Caller { actor_id: Some(7), now: "2026-11-07T00:00:00Z".into() };
    let code = match plan_native_keyed_operation(&facts, "deletePostTarget", &json!({"postId": "41 OR 1=1"}), &caller, Default::default()) {
        Ok(_) => "OK",
        Err(error) => error.code,
    };
    assert_eq!(code, "WIRE.BAD_VALUE");
}

#[test]
fn planner_rejects_extra_native_inputs_before_sql_generation() {
    let facts = facts();
    let caller = Caller { actor_id: Some(7), now: "2026-11-07T00:00:00Z".into() };
    let code = match plan_native_keyed_operation(&facts, "deletePostTarget", &json!({"postId":"41","body":"secret"}), &caller, Default::default()) {
        Ok(_) => "OK",
        Err(error) => error.code,
    };
    assert_eq!(code, "WIRE.BAD_VALUE");
}
