//! Bounded non-null Text is a direct internal create value, not a new
//! condition, arithmetic expression, public child create, or access policy.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{
    connect_with_url,
    id_wire::{EntityId, IdWire},
    plan::Caller,
    sqlgen,
};
use spike_v3_write::{apply_in_with_wire, bundle_in, checks_in, create_effect_input, ApplyInput, Knobs};
const DB: &str = aip_test_support::test_database_url!();
const SOURCE: &str = include_str!("../../../product/tests/fixtures/ordinary-review-note-input/app.aip");

fn facts() -> Value {
    load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution
}
fn rejected(source: &str, code: &str) {
    let errors = load_str(source, Form::A).err().expect("invalid definition accepted");
    assert!(errors.iter().any(|e| e.code == code), "{errors:?}");
}
#[test]
fn direct_text_has_one_bounded_eligible_scope_and_keeps_target_validation() {
    let f = facts();
    let effect = &f["resources"]["Exhibit"]["transitions"]["review"]["effects"][0]["values"]["reason"];
    assert_eq!(effect, &json!({"path":{"root":"input.reason","segs":[]},"ty":"Text"}));
    assert!(f["resources"]["ReviewNote"]["exposeCreate"].is_null());
    for (source, code) in [
        (SOURCE.replace("Text(1..80)", "Text"), "DEF.BAD_RANGE"),
        (SOURCE.replace("Text(1..80)", "Text(0..80)"), "DEF.BAD_RANGE"),
        (SOURCE.replace("Text(1..80)", "Text(1..4097)"), "DEF.BAD_RANGE"),
        (SOURCE.replace("Text(1..80)", "Text(1..80)?"), "DEF.TYPE_MISMATCH"),
        (SOURCE.replace("reason = input.reason", "reason = input.missing"), "DEF.UNKNOWN_FIELD"),
        (SOURCE.replace("reason = input.reason", "reason = \"fixed\""), "DEF.UNSUPPORTED"),
        (SOURCE.replace("reason: Text(1..40)", "reason: Int(1..40)"), "DEF.TYPE_MISMATCH"),
        (SOURCE.replace("from reviewed = false", "from reviewed = false and input.reason = \"x\""), "DEF.UNKNOWN_FIELD"),
        (SOURCE.replace("allow owner = actor", "allow owner = actor and input.reason = \"x\""), "DEF.UNKNOWN_FIELD"),
        (SOURCE.replace("to reviewed = true", "to reviewed = input.reason"), "DEF.UNSUPPORTED"),
        (
            SOURCE
                .replace("reviewed: Bool }", "reviewed: Bool; count: Int(0..10) }")
                .replace("to reviewed = true", "to count = count + input.reason"),
            "DEF.UNKNOWN_FIELD",
        ),
        (
            SOURCE
                .replace("reason = input.reason }", "reason = input.reason }\n  update ReviewNote where exhibit = this.id { reason = input.reason }"),
            "DEF.UNKNOWN_FIELD",
        ),
    ] {
        rejected(&source, code);
    }
    assert!(load_str(&SOURCE.replace("reason = input.reason", "reason = input.reason + 1"), Form::A).is_err());
    let hidden = SOURCE
        .replace("reason: Text(1..40) }", "reason: Text(1..40); privateReason: Text(1..40) }")
        .replace(
            " rows read when curator = actor\n",
            " rows read when curator = actor\n field privateReason read when false\n check sameReason when reason = privateReason\n",
        )
        .replace("reason = input.reason }", "reason = input.reason; privateReason = \"x\" }");
    rejected(&hidden, "DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION");
    let good = "😀".repeat(40);
    let input = ApplyInput { args: vec![("reason".into(), good.clone(), "text")], ..Default::default() };
    assert_eq!(create_effect_input(&f, "ReviewNote", "reason", effect, Some(&input)).unwrap(), Some((good, "text")));
    for (value, cast) in [("😀".repeat(41), "text"), ("".into(), "text"), ("x\0y".into(), "text"), ("x".into(), "bigint")] {
        let input = ApplyInput { args: vec![("reason".into(), value, cast)], ..Default::default() };
        assert!(create_effect_input(&f, "ReviewNote", "reason", effect, Some(&input)).is_err());
    }
    assert_eq!(create_effect_input(&f, "ReviewNote", "reason", effect, None).unwrap_err().code, "WIRE.BAD_VALUE");
    assert_eq!(create_effect_input(&f, "ReviewNote", "reason", &json!("literal"), None).unwrap(), None);
}
fn request(id: Value, reason: Value) -> Value {
    json!({"apply":"Exhibit.review","target":{"ids":[id]},"input":{"reason":reason}})
}
async fn state(db: &tokio_postgres::Client, schema: &str) -> Value {
    db.query_one(&format!("SELECT json_build_array((SELECT json_agg(json_build_array(id,reviewed) ORDER BY id) FROM {schema}.exhibit),(SELECT COALESCE(json_agg(json_build_array(exhibit_id,curator_id,reason) ORDER BY exhibit_id),'[]'::json) FROM {schema}.review_note),(SELECT count(*) FROM {schema}.aip_audit))"),&[]).await.unwrap().get(0)
}
struct Cleanup(String);
impl Drop for Cleanup {
    fn drop(&mut self) {
        assert!(self.0.starts_with("aip_text_input_"));
        let schema = self.0.clone();
        let _ = std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).output();
    }
}
#[tokio::test]
async fn actual_pg_text_direct_create_copies_exact_codepoints_and_rolls_back() {
    let f = facts();
    let schema = format!("aip_text_input_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let mut db = connect_with_url(DB).await.unwrap();
    let ddl = sqlgen::create_ddl_in(&schema, &f).unwrap();
    db.batch_execute(&ddl[0]).await.expect("fresh owned schema");
    let _cleanup = Cleanup(schema.clone());
    for statement in ddl.iter().skip(1) {
        db.batch_execute(statement).await.unwrap();
    }
    db.batch_execute(&format!("INSERT INTO {schema}.curator(id) VALUES(1),(2); INSERT INTO {schema}.exhibit(id,owner_id,reviewed) VALUES(10,1,false),(11,1,false),(12,1,false),(13,1,false),(20,2,false)")).await.unwrap();
    db.batch_execute(&spike_v3_write::audit_ddl(&schema)).await.unwrap();
    spike_v3_write::set_audit_table(Some(format!("{schema}.aip_audit"))).unwrap();
    let caller = Caller { actor_id: Some(1), now: "2026-12-30T00:00:00Z".into() };
    let knobs = Knobs { audit_via: Some("apply"), audit_key: Some("text-note-core".into()), ..Knobs::default() };
    for (wire, n, other) in [(IdWire::DecimalString, 10, 12), (IdWire::SafeNumber, 11, 13)] {
        let id = |m: i64| if wire == IdWire::SafeNumber { json!(m) } else { json!(m.to_string()) };
        let initial = state(&db, &schema).await;
        for (req, code) in [
            (request(id(n), json!("😀".repeat(41))), "WIRE.BAD_VALUE"),
            (request(id(n), json!("x".repeat(81))), "WIRE.BAD_VALUE"),
            (request(id(n), json!("")), "WIRE.BAD_VALUE"),
            (request(id(n), json!("x\0y")), "WIRE.BAD_VALUE"),
            (request(id(n), json!(null)), "WIRE.BAD_VALUE"),
            (request(id(n), json!(42)), "WIRE.BAD_VALUE"),
            (json!({"apply":"Exhibit.review","target":{"ids":[id(n)]},"input":{}}), "WIRE.BAD_VALUE"),
            (json!({"apply":"Exhibit.review","target":{"ids":[id(n)]},"input":{"reason":"ok","extra":"x"}}), "WIRE.FIELD_NOT_EXPOSED"),
            (request(id(20), json!("ok")), "WIRE.MISSING_TARGET"),
        ] {
            let tx = db.transaction().await.unwrap();
            let err = apply_in_with_wire(&tx, &f, &req, &caller, &knobs, wire).await.unwrap_err();
            assert_eq!(err.code, code, "{err:?}");
            tx.rollback().await.unwrap();
            assert_eq!(state(&db, &schema).await, initial);
        }
        let tx = db.transaction().await.unwrap();
        let err = bundle_in(
            &tx,
            &f,
            &json!({"atomic":[{"create":"ReviewNote","values":{"exhibit":id(n),"curator":id(1),"reason":"ok"}}]}),
            &caller,
            &knobs,
            wire,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "WIRE.NOT_EXPOSED");
        tx.rollback().await.unwrap();
        assert_eq!(state(&db, &schema).await, initial);
        let tx = db.transaction().await.unwrap();
        let err =
            bundle_in(&tx, &f, &json!({"atomic":[request(id(n),json!("first")),request(id(other),json!("x".repeat(41)))]}), &caller, &knobs, wire)
                .await
                .unwrap_err();
        assert_eq!(err.code, "WIRE.BAD_VALUE");
        tx.rollback().await.unwrap();
        assert_eq!(state(&db, &schema).await, initial);
        let exact = if n == 10 { "😀".repeat(40) } else { "기록 확인 — inspected".to_string() };
        let tx = db.transaction().await.unwrap();
        let result = apply_in_with_wire(&tx, &f, &request(id(n), json!(exact)), &caller, &knobs, wire).await.unwrap();
        assert_eq!(result.changed, vec![EntityId::Number(n)]);
        assert!(result.unchanged.is_empty());
        checks_in(&tx, &f, &caller, &knobs).await.unwrap();
        tx.commit().await.unwrap();
        let row = db.query_one(&format!("SELECT exhibit_id,curator_id,reason FROM {schema}.review_note WHERE exhibit_id=$1"), &[&n]).await.unwrap();
        assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1), row.get::<_, String>(2)), (n, 1, exact));
        assert!(db.query_one(&format!("SELECT reviewed FROM {schema}.exhibit WHERE id=$1"), &[&n]).await.unwrap().get::<_, bool>(0));
        assert_eq!(state(&db, &schema).await[2].as_i64().unwrap(), initial[2].as_i64().unwrap() + 1);
    }
    assert_eq!(db.query_one(&format!("SELECT count(*) FROM {schema}.review_note"), &[]).await.unwrap().get::<_, i64>(0), 2);
    assert_eq!(db.query_one(&format!("SELECT count(*) FROM {schema}.exhibit WHERE reviewed"), &[]).await.unwrap().get::<_, i64>(0), 2);
}
