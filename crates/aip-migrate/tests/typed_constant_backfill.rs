//! Newly supplied constant backfills obey declared scalar value domains;
//! adding a range to existing historical values remains non-retroactive.
use aip_migrate::{apply, init_with_wire, plan, preflight};
use serde_json::{Value, json};
use spike_v1_fixture::{Form, digest, load_str};
use spike_v2_read::connect_owned_with_url;

const DB: &str = aip_test_support::test_database_url!();
const BEFORE: &str = r#"
actor principal
enum ReviewMode { DRAFT, READY }
resource Depot { fields { id: Id } }
resource StudioSetting { fields { id: Id; label: Text; oldLimit: Int } }
"#;
const AFTER: &str = r#"
actor principal
enum ReviewMode { DRAFT, READY }
resource Depot { fields { id: Id } }
resource StudioSetting {
  fields {
    id: Id; label: Text; oldLimit: Int(0..10);
    threshold: Int(2..8); tag: Text(3..6); mode: ReviewMode; effectiveAt: Time;
    homepage: Url; contact: Email; inspected: Date; price: Decimal(6,2); enabled: Bool; depot: Depot?
  }
}
"#;
const VALID_TIME: &str = "2026-12-29T08:15:00+09:00";

struct Cleanup(String);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        if let Ok(thread) = std::thread::Builder::new().name("typed-backfill-cleanup".into()).spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = connect_owned_with_url(DB).await {
                    let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                }
            });
        }) {
            let _ = thread.join();
        }
    }
}

fn facts(source: &str) -> Value {
    load_str(source, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution
}

fn directives() -> Value {
    let fields = [
        ("threshold", json!(5)),
        ("tag", json!("차량A")),
        ("mode", json!("READY")),
        ("effectiveAt", json!(VALID_TIME)),
        ("homepage", json!("https://example.invalid/studio")),
        ("contact", json!("fixture@example.invalid")),
        ("inspected", json!("2026-12-28")),
        ("price", json!("7.50")),
        ("enabled", json!(true)),
        ("depot", json!(7)),
    ];
    json!({"backfill":fields.into_iter().map(|(field,value)| json!({"resource":"StudioSetting","field":field,"value":value})).collect::<Vec<_>>()})
}

fn changed(field: &str, value: Value) -> Option<Value> {
    let mut input = directives();
    let directive = input["backfill"].as_array_mut().unwrap().iter_mut().find(|item| item["field"] == field).unwrap();
    directive["value"] = value;
    Some(input)
}

async fn init(schema: &str, before: &Value) -> Cleanup {
    init_with_wire(DB, schema, before, "safe").await.unwrap();
    let cleanup = Cleanup(schema.to_owned());
    let db = connect_owned_with_url(DB).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.depot(id) VALUES (7);
         INSERT INTO {schema}.studio_setting(id,label,old_limit) VALUES (1,'ceramic',-3),(2,'paper',5)"
    ))
    .await
    .unwrap();
    cleanup
}

#[tokio::test]
async fn new_backfill_values_reject_outside_declared_scalar_domains_before_approval() {
    let before = facts(BEFORE);
    let after = facts(AFTER);
    let schema = format!("aip_typed_backfill_invalid_{}", std::process::id());
    let _cleanup = init(&schema, &before).await;
    let missing = plan(DB, &schema, &after, &None).await.unwrap();
    assert_eq!(missing["blocked"], true, "required fields still need explicit reviewed values");
    let mut failures = Vec::new();
    for (field, value) in [
        ("threshold", json!(1)),
        ("threshold", json!(9)),
        ("tag", json!("ab")),
        ("tag", json!("차량")),
        ("tag", json!("copperx")),
        ("mode", json!("UNDECLARED")),
        ("effectiveAt", json!("now")),
        ("effectiveAt", json!("2026-12-29")),
        ("effectiveAt", json!("2026-02-30T00:00:00Z")),
        ("homepage", json!("fixture\0url")),
        ("contact", json!("invalid email")),
        ("inspected", json!("2026-02-30")),
        ("price", json!("7.501")),
        ("enabled", json!("true")),
        ("depot", json!("7")),
        ("tag", Value::Null),
    ] {
        match plan(DB, &schema, &after, &changed(field, value.clone())).await {
            Err(error) if error["code"] == "BAD_MIGRATION" => {}
            other => failures.push(format!("{field}/{value}: expected BAD_MIGRATION, got {other:?}")),
        }
    }

    // On the defective baseline a reviewed, green plan can actually persist
    // a new Int outside its declared range (the physical type is bigint).
    // Exercise that only in this dedicated disposable fixture if it occurs;
    // the corrected planner rejects it without producing an approval digest.
    let invalid = changed("threshold", json!(1));
    if let Ok(report) = plan(DB, &schema, &after, &invalid).await {
        if report["blocked"] == false {
            let applied = apply(DB, &schema, &after, &invalid, report["digest"].as_str().unwrap()).await;
            let db = connect_owned_with_url(DB).await.unwrap();
            let committed = db.query_opt(&format!("SELECT threshold FROM {schema}.studio_setting WHERE id=1"), &[]).await;
            failures.push(format!(
                "invalid new Int received a green approval: apply={applied:?}, stored={:?}",
                committed.map(|row| row.map(|row| row.get::<_, i64>(0)))
            ));
        }
    } else {
        let db = connect_owned_with_url(DB).await.unwrap();
        let columns: i64 = db
            .query_one(
                "SELECT count(*) FROM information_schema.columns WHERE table_schema=$1 AND table_name='studio_setting' AND column_name='threshold'",
                &[&schema],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(columns, 0, "invalid plans did not alter schema");
        preflight(DB, &schema, &before).await.unwrap();
    }
    assert!(failures.is_empty(), "invalid typed backfill domains:\n{}", failures.join("\n"));
}

#[tokio::test]
async fn valid_reviewed_typed_backfill_preserves_exact_plan_and_existing_historical_values() {
    let before = facts(BEFORE);
    let after = facts(AFTER);
    // Dedicated native test DB: a stable schema name allows the approval
    // digest itself to be compared across independent baseline/candidate runs.
    let schema = "aip_typed_backfill_valid_fixture";
    let _cleanup = init(schema, &before).await;
    let migration = Some(directives());
    let report = plan(DB, schema, &after, &migration).await.unwrap();
    assert_eq!(report["blocked"], false, "{report}");
    assert_eq!(report["requiresReview"], true, "{report}");
    let approval = report["digest"].as_str().unwrap();
    let typed_values = report["steps"].as_array().unwrap().iter().filter_map(|step| step["value"].as_str()).collect::<Vec<_>>();
    for expected in
        ["5", "차량A", "READY", VALID_TIME, "https://example.invalid/studio", "fixture@example.invalid", "2026-12-28", "7.50", "true", "7"]
    {
        assert!(typed_values.contains(&expected), "missing typed backfill value {expected}: {typed_values:?}");
    }
    println!("TYPED_BACKFILL_APPROVAL_DIGEST={approval}");
    println!(
        "TYPED_BACKFILL_PLAN_RECEIPT={}",
        digest(&json!({"report":report,"before":digest(&before),"after":digest(&after),"migration":migration}))
    );
    apply(DB, schema, &after, &migration, approval).await.unwrap();
    preflight(DB, schema, &after).await.unwrap();
    let db = connect_owned_with_url(DB).await.unwrap();
    let rows = db.query(&format!(
        "SELECT id,label,old_limit,threshold,tag,mode,to_char(effective_at AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI:SS'),homepage,contact,inspected::text,price::text,enabled,depot_id
         FROM {schema}.studio_setting ORDER BY id"
    ), &[]).await.unwrap();
    let actual: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "id":row.get::<_,i64>(0),"label":row.get::<_,String>(1),"oldLimit":row.get::<_,i64>(2),
                "threshold":row.get::<_,i64>(3),"tag":row.get::<_,String>(4),"mode":row.get::<_,String>(5),"effectiveUtc":row.get::<_,String>(6),
                "homepage":row.get::<_,String>(7),"contact":row.get::<_,String>(8),"inspected":row.get::<_,String>(9),
                "price":row.get::<_,String>(10),"enabled":row.get::<_,bool>(11),"depot":row.get::<_,Option<i64>>(12)
            })
        })
        .collect();
    let expected: Vec<Value> = [(1, "ceramic", -3), (2, "paper", 5)]
        .into_iter()
        .map(|(id, label, old_limit)| {
            json!({
                "id":id,"label":label,"oldLimit":old_limit,"threshold":5,"tag":"차량A","mode":"READY",
                "effectiveUtc":"2026-12-28 23:15:00","homepage":"https://example.invalid/studio","contact":"fixture@example.invalid",
                "inspected":"2026-12-28","price":"7.50","enabled":true,"depot":7
            })
        })
        .collect();
    assert_eq!(actual, expected, "new typed values valid; historical oldLimit -3 remains non-retroactive");
    let replay = apply(DB, schema, &after, &migration, approval).await.unwrap();
    assert_eq!(replay["alreadyApplied"], true, "{replay}");
}
