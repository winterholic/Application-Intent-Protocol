//! `aip service privacy` is the operator path for SEC-13 / SEC-14 state: it installs the tables, moves accounts between states
//! (suspending ends the principal's sessions) and refuses what the account lifecycle forbids.
use aip_service::{Command, PrivacyCommand};
use serde_json::json;

const DB: &str = aip_test_support::test_database_url!();
const DB_ENV: &str = "AIP_PRIVACY_CLI_TEST_DATABASE";

struct Cleanup(Vec<String>, std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        for schema in &self.0 {
            let _ =
                std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).output();
        }
        let _ = std::fs::remove_file(&self.1);
    }
}

#[tokio::test]
async fn operator_installs_privacy_and_manages_account_states() {
    let schema = format!("aip_priv_cli_{}", std::process::id());
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let config = std::env::temp_dir().join(format!("{schema}.json"));
    let _cleanup = Cleanup(vec![schema.clone(), infra.clone()], config.clone());
    // SAFETY: this test binary sets one variable no other test reads, before any thread reads it.
    unsafe { std::env::set_var(DB_ENV, DB) };
    std::fs::write(
        &config,
        json!({"schema":schema,"database_url_env":DB_ENV,"auth":{"issuer":"test","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}})
            .to_string(),
    )
    .unwrap();
    let run = |command: PrivacyCommand| aip_service::run(Command::Privacy { config: config.clone(), command });

    let early = run(PrivacyCommand::Enable).await.unwrap_err();
    assert_eq!(early["code"], "PRIVACY_UNAVAILABLE", "{early}");

    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    db.batch_execute(&format!(
        "CREATE SCHEMA {schema}; CREATE TABLE {schema}.aip_principals(issuer text, subject text, actor_id bigint NOT NULL, enabled boolean NOT NULL DEFAULT true, min_iat bigint NOT NULL DEFAULT 0); \
         INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','a',7); CREATE SCHEMA {infra}; {}",
        spike_v3_write::audit_ddl(&infra)
    ))
    .await
    .unwrap();
    let before = run(PrivacyCommand::Purge).await.unwrap_err();
    assert_eq!(before["code"], "PRIVACY_UNAVAILABLE", "state commands are refused until privacy is enabled: {before}");
    assert_eq!(run(PrivacyCommand::Enable).await.unwrap()["ok"], true);
    assert_eq!(run(PrivacyCommand::Enable).await.unwrap()["ok"], true, "enable is idempotent");
    assert_eq!(run(PrivacyCommand::Purge).await.unwrap()["ok"], true);
    assert_eq!(run(PrivacyCommand::Deliveries { limit: 5 }).await.unwrap()["deliveries"], json!([]));

    for bad in ["BANNED", "", "active"] {
        let refused = run(PrivacyCommand::AccountState { actor: 7, state: bad.into(), reason: "r".into() }).await.unwrap_err();
        assert_eq!(refused["code"], "BAD_ACCOUNT_STATE", "{refused}");
    }
    let sql = format!("SELECT enabled, min_iat FROM {schema}.aip_principals WHERE actor_id=7");
    let enabled = || async {
        let row = db.query_one(&sql, &[]).await.unwrap();
        (row.get::<_, bool>(0), row.get::<_, i64>(1))
    };
    run(PrivacyCommand::AccountState { actor: 7, state: "SUSPENDED".into(), reason: "abuse report".into() }).await.unwrap();
    let (on, min_iat) = enabled().await;
    assert!(!on && min_iat > 0, "suspending disables the principal and ends live sessions");
    run(PrivacyCommand::AccountState { actor: 7, state: "ACTIVE".into(), reason: "reviewed".into() }).await.unwrap();
    assert!(enabled().await.0);
    run(PrivacyCommand::AccountState { actor: 7, state: "CLOSED".into(), reason: "user request".into() }).await.unwrap();
    assert!(!enabled().await.0);
    let reopen = run(PrivacyCommand::AccountState { actor: 7, state: "ACTIVE".into(), reason: "oops".into() }).await.unwrap_err();
    assert_eq!(reopen["code"], "BAD_ACCOUNT_STATE", "a closed account is not reopened: {reopen}");
    assert!(!enabled().await.0);
    let events: i64 = db.query_one(&format!("SELECT count(*) FROM {infra}.aip_account_events WHERE actor_id=7"), &[]).await.unwrap().get(0);
    assert_eq!(events, 3, "every accepted transition is recorded with its reason");
    let unknown = run(PrivacyCommand::EraseStatus { request: 999 }).await.unwrap_err();
    assert_eq!(unknown["code"], "ERASE_STATUS_FAILED", "{unknown}");
}
