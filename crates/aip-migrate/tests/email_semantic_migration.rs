//! Typed semantic narrowing must validate existing values independently of DDL shape.
//! Disposable PostgreSQL only; the old false-green behavior is exercised in its own schemas.
use aip_migrate::{apply, init_with_wire, plan, preflight};
use serde_json::{Value, json};
use spike_v1_fixture::{Form, digest, load_str};
use spike_v2_read::connect_owned_with_url;

const DB: &str = aip_test_support::test_database_url!();
const INVALID: &str = "fixture-not-an-email";
const VALID: &str = "curator@example.invalid";

struct Cleanup(String);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        if let Ok(thread) = std::thread::Builder::new().name("email-migration-cleanup".into()).spawn(move || {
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

fn facts(ty: &str) -> Value {
    load_str(&format!("actor principal resource StudioContact {{ fields {{ id: Id; email: {ty}; label: Text }} }}"), Form::A)
        .unwrap_or_else(|errors| panic!("{ty}: {errors:?}"))
        .execution
}

async fn seed(schema: &str, before: &Value, first: &str, second: Option<&str>) -> Cleanup {
    init_with_wire(DB, schema, before, "safe").await.unwrap();
    let cleanup = Cleanup(schema.to_owned());
    let db = connect_owned_with_url(DB).await.unwrap();
    db.execute(&format!("INSERT INTO {schema}.studio_contact(id,email,label) VALUES(1,$1,'first'),(2,$2,'second')"), &[&first, &second])
        .await
        .unwrap();
    cleanup
}

async fn rows(schema: &str) -> Vec<(i64, Option<String>, String)> {
    let db = connect_owned_with_url(DB).await.unwrap();
    db.query(&format!("SELECT id,email,label FROM {schema}.studio_contact ORDER BY id"), &[])
        .await
        .unwrap()
        .iter()
        .map(|row| (row.get(0), row.get(1), row.get(2)))
        .collect()
}

fn has_email_block(report: &Value) -> bool {
    report["changes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|change| change["class"] == "Blocked" && change["reason"].as_str().is_some_and(|reason| reason.contains("Email")))
}

#[tokio::test]
async fn existing_nonemail_values_are_blocked_for_same_ddl_range_removal_and_nullability_changes() {
    let mut false_green = Vec::new();
    for (at, old_ty, new_ty, second) in [
        (0, "Text?", "Email?", None),               // Existing validated same-DDL case.
        (1, "Text(1..100)?", "Email?", None),       // Old bounded CHECK removed.
        (2, "Text?", "Email", Some(VALID)),         // Simultaneous NOT NULL.
        (3, "Text(1..100)?", "Email", Some(VALID)), // Both changes together.
        (4, "Text(1..100)", "Email", Some(VALID)),  // Existing non-null rows, CHECK removed.
    ] {
        let schema = format!("aip_email_narrow_invalid_{}_{at}", std::process::id());
        let before = facts(old_ty);
        let after = facts(new_ty);
        let _cleanup = seed(&schema, &before, INVALID, second).await;
        let physical_before = rows(&schema).await;
        let report = plan(DB, &schema, &after, &None).await.unwrap();
        let approval = report["digest"].as_str().unwrap();
        if report["blocked"] == true {
            assert!(has_email_block(&report), "{old_ty}->{new_ty}: {report}");
            let rejected = apply(DB, &schema, &after, &None, approval).await.unwrap_err();
            assert_eq!(rejected["code"], "MIGRATION_BLOCKED", "{rejected}");
            assert_eq!(preflight(DB, &schema, &before).await.unwrap()["ok"], true);
        } else {
            // Actual defective baseline approval and commit, only in this
            // test-owned disposable schema. Not a simulated migration.
            let applied = apply(DB, &schema, &after, &None, approval).await.unwrap();
            assert_eq!(applied["ok"], true, "{applied}");
            assert_eq!(preflight(DB, &schema, &after).await.unwrap()["ok"], true);
            false_green.push(format!("{old_ty}->{new_ty}: approved {approval}, committed old invalid Email {INVALID}"));
        }
        assert_eq!(rows(&schema).await, physical_before, "existing rows preserved");
    }
    assert!(false_green.is_empty(), "false green Email narrowing:\n{}", false_green.join("\n"));
}

#[tokio::test]
async fn valid_email_semantic_narrowing_keeps_original_plan_approval_and_row_values() {
    for (at, old_ty, new_ty, second) in [
        (0, "Text?", "Email?", None),
        (1, "Text(1..100)?", "Email?", None),
        (2, "Text?", "Email", Some(VALID)),
        (3, "Text(1..100)?", "Email", Some(VALID)),
        (4, "Text(1..100)", "Email", Some(VALID)),
    ] {
        // Stable names in the dedicated test DB let independent baseline and
        // candidate runs compare the exact approval/report digest.
        let schema = format!("aip_email_narrow_valid_{at}");
        let before = facts(old_ty);
        let after = facts(new_ty);
        let _cleanup = seed(&schema, &before, VALID, second).await;
        let physical_before = rows(&schema).await;
        let report = plan(DB, &schema, &after, &None).await.unwrap();
        assert_eq!(report["blocked"], false, "{old_ty}->{new_ty}: {report}");
        // Preserve the existing classifier, including Safe nullable-only reports.
        let approval = report["digest"].as_str().unwrap();
        println!(
            "EMAIL_NARROW_VALID_{at} approval={approval} report={}",
            digest(&json!({"report":report,"before":digest(&before),"after":digest(&after)}))
        );
        apply(DB, &schema, &after, &None, approval).await.unwrap();
        assert_eq!(preflight(DB, &schema, &after).await.unwrap()["ok"], true);
        assert_eq!(rows(&schema).await, physical_before);
        let replay = apply(DB, &schema, &after, &None, approval).await.unwrap();
        assert_eq!(replay["alreadyApplied"], true);
    }
}

#[tokio::test]
async fn reviewed_email_conversion_rechecks_current_rows_under_apply_lock() {
    let schema = format!("aip_email_narrow_recheck_{}", std::process::id());
    let before = facts("Text(1..100)?");
    let after = facts("Email");
    let _cleanup = seed(&schema, &before, VALID, Some(VALID)).await;
    let report = plan(DB, &schema, &after, &None).await.unwrap();
    assert_eq!(report["blocked"], false);
    let approval = report["digest"].as_str().unwrap();
    let db = connect_owned_with_url(DB).await.unwrap();
    db.execute(&format!("UPDATE {schema}.studio_contact SET email=$1 WHERE id=1"), &[&INVALID]).await.unwrap();
    let physical_before = rows(&schema).await;
    let applied = apply(DB, &schema, &after, &None, approval).await;
    match applied {
        Err(error) => {
            assert_eq!(error["code"], "MIGRATION_BLOCKED", "{error}");
            assert_eq!(preflight(DB, &schema, &before).await.unwrap()["ok"], true);
            assert_eq!(rows(&schema).await, physical_before);
        }
        Ok(result) => {
            assert_eq!(result["ok"], true);
            assert_eq!(preflight(DB, &schema, &after).await.unwrap()["ok"], true);
            assert_eq!(rows(&schema).await, physical_before);
            panic!("reviewed Email migration applied after current source row no longer satisfied Email");
        }
    }
}
