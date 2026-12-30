use spike_v1_fixture::{load_str, Form};

const BASE: &str = r#"
actor principal
predicate canDeletePost(target: Post) = target.active
predicate isDeleteFirstPost(target: Post) = target.active
resource Forum { fields { id: Id } }
resource Topic { fields { id: Id; forum: Forum } }
resource Post { fields { id: Id; topic: Topic; active: Bool } }
operation read deletePostTarget {
  input { postId: Post.Id }
  output { topicId: Topic.Id; firstPost: Bool; forumId: Forum.Id? }
  allow canDeletePost(this)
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
const HOST: &str = r#"
import { define } from "@aip/define"
export const spec = define({
  actor: "principal",
  predicates: {
    canDeletePost: { params: { target: "Post" }, body: "target.active" },
    isDeleteFirstPost: { params: { target: "Post" }, body: "target.active" },
  },
  resources: {
    Forum: { fields: { id: "Id" } },
    Topic: { fields: { id: "Id", forum: "Forum" } },
    Post: { fields: { id: "Id", topic: "Topic", active: "Bool" } },
  },
  operations: {
    deletePostTarget: {
      kind: "read",
      input: { postId: "Post.Id" },
      output: { topicId: "Topic.Id", firstPost: "Bool", forumId: "Forum.Id?" },
      allow: "canDeletePost(this)",
      effect: "none",
      deadline: "2s",
      native: {
        kind: "keyed", resource: "Post", keyInput: "postId", keyField: "id",
        projections: {
          topicId: { path: ["topic", "id"] },
          firstPost: { predicate: "isDeleteFirstPost" },
          forumId: { path: ["topic", "forum", "id"], when: "firstPost" },
        },
      },
    },
  },
})
"#;

#[test]
fn native_keyed_operation_compiles_to_one_typed_server_plan() {
    let facts = load_str(BASE, Form::A).expect("valid keyed native operation").execution;
    let op = &facts["operations"]["deletePostTarget"];
    assert_eq!(op["nativePlan"]["kind"], "keyed");
    assert_eq!(op["nativePlan"]["resource"], "Post");
    assert_eq!(op["nativePlan"]["key"]["input"], "postId");
    assert_eq!(op["nativePlan"]["projections"]["firstPost"]["kind"], "predicate");
    assert_eq!(op["nativePlan"]["projections"]["forumId"]["when"], "firstPost");
    let host = load_str(HOST, Form::HTs).expect("valid H keyed native operation").execution;
    assert_eq!(host["operations"]["deletePostTarget"]["nativePlan"], op["nativePlan"]);
}

#[test]
fn native_keyed_operation_rejects_extra_input_and_non_projection_outputs() {
    let extra_input = BASE.replace("postId: Post.Id", "postId: Post.Id; body: Text");
    assert!(load_str(&extra_input, Form::A).is_err());

    let raw_output = BASE.replace("predicate firstPost = isDeleteFirstPost", "path firstPost = active");
    assert!(load_str(&raw_output, Form::A).is_err());

    let worker_mix = BASE.replace("native keyed Post", "implementation \"worker.run\"\n  native keyed Post");
    assert!(load_str(&worker_mix, Form::A).is_err());
}
