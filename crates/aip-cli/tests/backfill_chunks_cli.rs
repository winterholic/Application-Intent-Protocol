#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Actual product CLI selects the migration URL, not the application runtime URL.
use serde_json::{Value, json};
use std::process::Command;

const DB: &str = aip_test_support::test_database_url!();
struct Cleanup {
    schema: String,
    progress: Option<String>,
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        let mut q = format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema);
        if let Some(s) = &self.progress {
            q += &format!("; DROP SCHEMA IF EXISTS {s} CASCADE");
        }
        let _ = Command::new("psql").args(["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", DB, "-c", &q]).output();
    }
}
fn cli(args: &[&str], expect_success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_aip"))
        .arg("service")
        .args(args)
        .env_remove("AIP_CHUNK_CLI_UNUSED_RUNTIME")
        .env("AIP_CHUNK_CLI_MIGRATION", DB)
        .output()
        .unwrap();
    assert_eq!(output.status.success(), expect_success, "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(if expect_success { &output.stdout } else { &output.stderr }).unwrap()
}
#[test]
fn reviewed_backfill_cli_uses_migration_credentials_and_same_step_receipt() {
    let schema = format!("aip_chunk_cli_{}", std::process::id());
    let mut cleanup = Cleanup { schema: schema.clone(), progress: None };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("fixture.aip");
    std::fs::write(&file,"actor Member\nresource Member { fields { id: Id; score: Int? } rows read when id = actor expose read { select id,score; budget { rows 20; depth 1; deadline 1s; cost 100 } } }").unwrap();
    let config = dir.path().join("service.json");
    std::fs::write(&config,json!({"schema":schema,"database_url_env":"AIP_CHUNK_CLI_UNUSED_RUNTIME","migrate_database_url_env":"AIP_CHUNK_CLI_MIGRATION","auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}}).to_string()).unwrap();
    let file = file.to_str().unwrap();
    let config = config.to_str().unwrap();
    cli(&["init", file, "--config", config], true);
    let sql = Command::new("psql")
        .args(["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", DB, "-c", &format!("INSERT INTO {schema}.member(id,score) VALUES (1,NULL),(2,99)")])
        .output()
        .unwrap();
    assert!(sql.status.success(), "{}", String::from_utf8_lossy(&sql.stderr));
    let review =
        cli(&["backfill-plan", file, "--config", config, "--resource", "Member", "--field", "score", "--value", "-7", "--max-rows", "1"], true);
    assert_eq!(review["phase"], "provision");
    let digest = review["digest"].as_str().unwrap();
    let progress = review["descriptor"]["progressSchema"].as_str().unwrap().to_owned();
    assert!(progress.starts_with("aip_backfill_") && progress.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
    cleanup.progress = Some(progress);
    assert_eq!(
        cli(
            &[
                "backfill-start",
                file,
                "--config",
                config,
                "--resource",
                "Member",
                "--field",
                "score",
                "--value",
                "-7",
                "--max-rows",
                "1",
                "--apply",
                &"0".repeat(64)
            ],
            false
        )["code"],
        "PLAN_CHANGED"
    );
    cli(
        &[
            "backfill-start",
            file,
            "--config",
            config,
            "--resource",
            "Member",
            "--field",
            "score",
            "--value",
            "-7",
            "--max-rows",
            "1",
            "--apply",
            digest,
        ],
        true,
    );
    let execution =
        cli(&["backfill-plan", file, "--config", config, "--resource", "Member", "--field", "score", "--value", "-7", "--max-rows", "1"], true);
    assert_eq!(execution["phase"], "execution");
    assert_ne!(execution["digest"], digest);
    let digest = execution["digest"].as_str().unwrap();
    cli(
        &[
            "backfill-start",
            file,
            "--config",
            config,
            "--resource",
            "Member",
            "--field",
            "score",
            "--value",
            "-7",
            "--max-rows",
            "1",
            "--apply",
            digest,
        ],
        true,
    );
    let result = cli(&["backfill-step", file, "--config", config, "--apply", digest, "--step-key", "s1"], true);
    assert_eq!(result["updatedRows"], 1);
    assert_eq!(cli(&["backfill-step", file, "--config", config, "--apply", digest, "--step-key", "s1"], true), result);
    assert_eq!(cli(&["backfill-status", file, "--config", config, "--apply", digest, "--step-key", "s1"], true)["receipt"], result);
    let sql = Command::new("psql")
        .args(["-X", "-qAt", "-v", "ON_ERROR_STOP=1", "-d", DB, "-c", &format!("SELECT id,score FROM {schema}.member ORDER BY id")])
        .output()
        .unwrap();
    assert!(sql.status.success());
    assert_eq!(String::from_utf8_lossy(&sql.stdout), "1|-7\n2|99\n");
}
