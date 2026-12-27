//! `aip service rollout` is the only writer of rollout generations (OPS-11). It runs with the migration role, validates the document
//! against the deployed definition, refuses a stale operator view and keeps history append-only.
use aip_service::{Command, Rollout};
use serde_json::{Value, json};

const DB: &str = aip_test_support::test_database_url!();
const DB_ENV: &str = "AIP_ROLLOUT_CLI_TEST_DATABASE";

struct Cleanup(Vec<String>, Vec<std::path::PathBuf>);
impl Drop for Cleanup {
    fn drop(&mut self) {
        for schema in &self.0 {
            let _ =
                std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).output();
        }
        for file in &self.1 {
            let _ = std::fs::remove_file(file);
        }
    }
}

#[tokio::test]
async fn operator_applies_validates_rolls_back_and_reads_history() {
    let schema = format!("aip_rollout_cli_{}", std::process::id());
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let dir = std::env::temp_dir();
    let config = dir.join(format!("{schema}.json"));
    let document = dir.join(format!("{schema}-doc.json"));
    let _cleanup = Cleanup(vec![schema.clone(), infra.clone()], vec![config.clone(), document.clone()]);
    // SAFETY: this test binary sets one variable no other test reads, before any thread reads it.
    unsafe { std::env::set_var(DB_ENV, DB) };
    std::fs::write(
        &config,
        json!({"schema":schema,"database_url_env":DB_ENV,"auth":{"issuer":"test","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}})
            .to_string(),
    )
    .unwrap();
    let run = |command: Rollout| aip_service::run(Command::Rollout { config: config.clone(), command });
    let apply = |text: &str, expect: Option<i64>| {
        std::fs::write(&document, text).unwrap();
        run(Rollout::Apply { file: document.clone(), expect_generation: expect, actor: "ops".into(), note: "n".into() })
    };

    let early = run(Rollout::Status { within_secs: 60 }).await.unwrap_err();
    assert_eq!(early["code"], "ROLLOUT_UNAVAILABLE", "nothing is readable or writable before `enable`: {early}");
    assert_eq!(run(Rollout::Enable).await.unwrap()["ok"], true);
    assert_eq!(run(Rollout::Enable).await.unwrap()["ok"], true, "enable is idempotent");

    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    // Without a deployed definition there is nothing to check a gate against: fail closed.
    let no_facts = apply(r#"{"version":"aip-rollout/1"}"#, None).await.unwrap_err();
    assert_eq!(no_facts["code"], "ROLLOUT_FAILED", "{no_facts}");
    // The marker has the columns of the real one: the commands read the digest with the facts and refuse a pair that does not match.
    let deployed =
        json!({"actor":"Member","operations":{"export":{}},"resources":{"Member":{"fields":{"id":{"ty":"Id"}},"extensions":{"score":{}}}}});
    db.batch_execute(&format!(
        "CREATE SCHEMA {schema}; CREATE TABLE {schema}.aip_migrate_meta(singleton boolean PRIMARY KEY DEFAULT true, facts jsonb NOT NULL, facts_digest text NOT NULL); \
         INSERT INTO {schema}.aip_migrate_meta(facts, facts_digest) VALUES('{deployed}', '{}')",
        spike_v1_fixture::digest(&deployed)
    ))
    .await
    .unwrap();

    let good = r#"{"version":"aip-rollout/1","flags":{"beta":{"enabled":true,"percent":10,"allow":[5]}},"gates":{"operation:export":"beta","extension:Member.score":"beta"}}"#;
    let applied = apply(good, Some(0)).await.unwrap();
    assert_eq!(applied["generation"], 1, "{applied}");
    let digest = applied["digest"].as_str().unwrap().to_owned();
    assert_eq!(digest.len(), 64);

    // Every refusal names BAD_ROLLOUT and appends nothing.
    for (case, text) in [
        ("undeclared operation", r#"{"version":"aip-rollout/1","flags":{"f":{"enabled":true}},"gates":{"operation:nope":"f"}}"#),
        ("undeclared extension", r#"{"version":"aip-rollout/1","flags":{"f":{"enabled":true}},"gates":{"extension:Member.nope":"f"}}"#),
        ("dangling flag", r#"{"version":"aip-rollout/1","gates":{"operation:export":"f"}}"#),
        ("unknown member", r#"{"version":"aip-rollout/1","skipAuth":true}"#),
        ("percent range", r#"{"version":"aip-rollout/1","flags":{"f":{"enabled":true,"percent":300}}}"#),
        ("route as target", r#"{"version":"aip-rollout/1","flags":{"f":{"enabled":true}},"gates":{"route:/read":"f"}}"#),
        ("not json", "enabled"),
    ] {
        let refused = apply(text, None).await.unwrap_err();
        assert_eq!(refused["code"], "BAD_ROLLOUT", "{case}: {refused}");
    }
    let oversized = format!(r#"{{"version":"aip-rollout/1","pad":"{}"}}"#, "x".repeat(70_000));
    assert_eq!(apply(&oversized, None).await.unwrap_err()["code"], "BAD_ROLLOUT");
    let stale = apply(r#"{"version":"aip-rollout/1"}"#, Some(0)).await.unwrap_err();
    assert!(stale["msg"].as_str().unwrap_or_default().contains("newest is 1") || stale.to_string().contains("newest is 1"), "{stale}");
    let n: i64 = db.query_one(&format!("SELECT count(*) FROM {infra}.aip_rollout_generation"), &[]).await.unwrap().get(0);
    assert_eq!(n, 1, "refused documents leave no generation");

    assert_eq!(apply(r#"{"version":"aip-rollout/1"}"#, Some(1)).await.unwrap()["generation"], 2);
    let rolled = run(Rollout::Rollback { to: 1, expect_generation: Some(2), actor: "ops".into(), note: String::new() }).await.unwrap();
    assert_eq!(
        (rolled["generation"].clone(), rolled["restoredFrom"].clone(), rolled["digest"].clone()),
        (json!(3), json!(1), json!(digest)),
        "{rolled}"
    );
    let missing = run(Rollout::Rollback { to: 99, expect_generation: None, actor: "ops".into(), note: String::new() }).await.unwrap_err();
    assert_eq!(missing["code"], "BAD_ROLLOUT", "{missing}");

    let shown = run(Rollout::Show { generation: None }).await.unwrap();
    assert_eq!((shown["generation"].clone(), shown["digest"].clone()), (json!(3), json!(digest)), "{shown}");
    assert_eq!(shown["document"]["gates"]["operation:export"], "beta");
    assert_eq!(run(Rollout::Show { generation: Some(2) }).await.unwrap()["document"]["gates"], json!({}));
    let history = run(Rollout::History { limit: 10 }).await.unwrap();
    let rows: Vec<&Value> = history["generations"].as_array().unwrap().iter().collect();
    assert_eq!(rows.iter().map(|r| r["generation"].as_i64().unwrap()).collect::<Vec<_>>(), vec![3, 2, 1]);
    assert_eq!((rows[0]["actor"].clone(), rows[0]["parent"].clone(), rows[0]["note"].clone()), (json!("ops"), json!(1), json!("rollback to 1")));
    let status = run(Rollout::Status { within_secs: 60 }).await.unwrap();
    assert_eq!((status["newestGeneration"].clone(), status["converged"].clone()), (json!(3), json!(false)), "no instance has reported: {status}");
}
