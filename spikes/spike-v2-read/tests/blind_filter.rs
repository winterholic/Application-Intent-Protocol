//! Equality filters on an encrypted `lookup: eq` field are planned over the blind index: the plaintext never reaches the
//! statement, a value is checked against the field's type first, and every other operator on an encrypted field is refused.
use aip_crypto::fingerprint::Keys;
use aip_execution::blind_index::{BlindIndexer, BlindTagger};
use serde_json::json;
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::plan::{plan_read, Caller};
use std::sync::Arc;

const SOURCE: &str = r#"
resource Member { fields { id: Id } rows read when true }
actor Member
resource Secret {
  fields { id: Id; title: Text(1..20); token: Text(1..40) encrypted(scope: service, lookup: eq); body: Text(1..40) encrypted(scope: service) }
  rows read when true
  expose read { select id, title, token, body; filter token.eq, token.in, title.eq; sort id; budget { rows 10; depth 1; deadline 2s; cost 100 } }
}
"#;

fn caller() -> Caller {
    Caller { actor_id: Some(1), now: "2026-12-27T00:00:00Z".into() }
}

#[test]
fn encrypted_equality_filters_use_tags_and_other_operators_are_refused() {
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let keys = Keys::new("i1", vec![("i1", [1u8; 32]), ("i2", [2u8; 32])]).unwrap();
    let tagger = BlindIndexer::new("aip_blindf", keys, Some("i2".into())).unwrap();
    spike_v2_read::blind::install(Some(tagger.clone() as Arc<dyn BlindTagger>));

    let plan =
        plan_read(&facts, &json!({"read":"Secret","select":["id"],"filter":[{"field":"token","op":"eq","value":"find-me"}]}), &caller()).unwrap();
    assert!(plan.sql.contains("token__bidx") && plan.sql.contains("token__bidx_next"), "a rotating index searches both columns: {}", plan.sql);
    assert!(plan.params.iter().flatten().all(|p| !p.contains("find-me")), "the value is not a parameter: {:?}", plan.params);
    let tags = tagger.tags("Secret", "token", "Text", "find-me").unwrap();
    assert!(tags.all.iter().all(|tag| plan.params.iter().flatten().any(|p| p == tag)), "{:?}", plan.params);

    // `in` carries one tag set per value; a value of the wrong type is refused like any filter value.
    let many =
        plan_read(&facts, &json!({"read":"Secret","select":["id"],"filter":[{"field":"token","op":"in","value":["a","b"]}]}), &caller()).unwrap();
    assert!(many.params.iter().flatten().filter(|p| p.starts_with("bidx_v1:")).count() >= 4);
    let wrong_type = plan_read(&facts, &json!({"read":"Secret","select":["id"],"filter":[{"field":"token","op":"eq","value":5}]}), &caller());
    assert_eq!(wrong_type.err().map(|reject| reject.code), Some("WIRE.BAD_VALUE"));

    // The rest of the operators cannot run on ciphertext or an index.
    for op in ["like", "gt", "gte", "lt", "contains", "prefix"] {
        let refused = plan_read(&facts, &json!({"read":"Secret","select":["id"],"filter":[{"field":"token","op":op,"value":"a"}]}), &caller());
        assert!(refused.is_err(), "{op}");
    }
    // A field without `lookup: eq` has no index at all.
    let body = plan_read(&facts, &json!({"read":"Secret","select":["id"],"filter":[{"field":"body","op":"eq","value":"a"}]}), &caller());
    assert!(body.is_err());
    spike_v2_read::blind::install(None);
}
