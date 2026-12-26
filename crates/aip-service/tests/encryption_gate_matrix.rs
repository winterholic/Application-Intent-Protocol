//! SEC-09 support matrix on the product path. Stored field encryption is built as libraries (cell sealing, DEK store, opener,
//! journal, rekey, backup) and proven against a real PostgreSQL in their own suites, but the product listener is deliberately
//! closed: an encrypted definition cannot be initialized, migrated, served or rekeyed through `aip service`, and nothing may
//! store such a field as plaintext instead. This file pins every refusal with its stable code and proves that none of them
//! touches the database, so an unsupported combination can never half-work.
use aip_service::Command;
use serde_json::{Value, json};

const DB: &str = aip_test_support::test_database_url!();
const DB_ENV: &str = "AIP_ENCRYPTION_MATRIX_DATABASE";

struct Cleanup(String, std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        for schema in [self.0.clone(), aip_execution::infrastructure_schema(&self.0).unwrap()] {
            let _ =
                std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).output();
        }
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

async fn schemas(db: &tokio_postgres::Client, schema: &str) -> Vec<String> {
    db.query("SELECT nspname FROM pg_namespace WHERE nspname LIKE $1 ORDER BY 1", &[&format!("{schema}%")])
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.get(0))
        .collect()
}

#[tokio::test]
async fn an_encrypted_definition_is_refused_by_every_product_command_and_no_refusal_touches_the_database() {
    let schema = format!("aip_enc_matrix_{}", std::process::id());
    let dir = std::env::temp_dir().join(&schema);
    std::fs::create_dir_all(&dir).unwrap();
    let _cleanup = Cleanup(schema.clone(), dir.clone());
    // SAFETY: this test binary sets one variable no other test reads, before any thread reads it.
    unsafe { std::env::set_var(DB_ENV, DB) };
    let encrypted = dir.join("encrypted.aip");
    let plain = dir.join("plain.aip");
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/encrypted.aip"), &encrypted).unwrap();
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/plain-for-encryption.aip"), &plain).unwrap();
    let config = dir.join("service.json");
    std::fs::write(
        &config,
        json!({"schema": schema, "database_url_env": DB_ENV, "auth": {"issuer": "test", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}}})
            .to_string(),
    )
    .unwrap();
    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    // A definition refusal carries its specific code in the first diagnostic.
    let code = |reply: &Value| reply["diagnostics"][0]["code"].as_str().or(reply["code"].as_str()).unwrap_or("").to_owned();

    // The definition itself is valid and carries the encryption facts: this is a gate, not a parse failure.
    let check = aip_service::run(Command::Check { file: encrypted.clone(), dev_checks: false, for_postgres_init: false }).await;
    assert!(check.is_ok(), "{check:?}");

    // 1. A fresh deployment cannot be created with an encrypted field (it would otherwise be a plaintext column).
    let init = aip_service::run(Command::Init { file: encrypted.clone(), config: config.clone() }).await.unwrap_err();
    assert_eq!(code(&init), "BAD_FACTS", "{init}");
    assert!(schemas(&db, &schema).await.is_empty(), "a refused init must not create the schema");

    // 2. The product listener refuses before it looks for a database or a key.
    let serve = aip_service::run(Command::Serve { file: encrypted.clone(), config: config.clone() }).await.unwrap_err();
    assert_eq!(code(&serve), "DEF.ENCRYPTION_RUNTIME_UNAVAILABLE", "{serve}");

    // 3. An existing plaintext deployment cannot be migrated into encryption (plaintext to encrypted is a blocked change).
    let planted = aip_service::run(Command::Init { file: plain.clone(), config: config.clone() }).await.unwrap();
    assert_eq!(planted["ok"], true, "{planted}");
    let before = db
        .query_one(&format!("SELECT count(*) FROM information_schema.columns WHERE table_schema = '{schema}'"), &[])
        .await
        .unwrap()
        .get::<_, i64>(0);
    let plan =
        aip_service::run(Command::Migrate { file: encrypted.clone(), config: config.clone(), migration: None, apply: None }).await.unwrap_err();
    assert_eq!(code(&plan), "BAD_FACTS", "{plan}");
    let applied =
        aip_service::run(Command::Migrate { file: encrypted.clone(), config: config.clone(), migration: None, apply: Some("0".repeat(64)) })
            .await
            .unwrap_err();
    assert_eq!(code(&applied), "BAD_FACTS", "{applied}");
    let serve_plain_as_encrypted = aip_service::run(Command::Serve { file: encrypted.clone(), config: config.clone() }).await.unwrap_err();
    assert_eq!(code(&serve_plain_as_encrypted), "DEF.ENCRYPTION_RUNTIME_UNAVAILABLE");
    let after = db
        .query_one(&format!("SELECT count(*) FROM information_schema.columns WHERE table_schema = '{schema}'"), &[])
        .await
        .unwrap()
        .get::<_, i64>(0);
    assert_eq!(before, after, "no refused command may change the deployed structure");

    // 4. Operational rekey stays closed: without the inventory proof, and without any encryption configuration at all.
    let options = dir.join("rekey.json");
    std::fs::write(&options, json!({"holder": "operator-1", "targets": []}).to_string()).unwrap();
    let rekey = aip_service::run(Command::Rekey { config: config.clone(), options: options.clone() }).await.unwrap_err();
    assert!(["ENCRYPTION_CONFIG_REQUIRED", "INVALID_REKEY_OPTIONS", "BAD_REKEY_OPTIONS"].contains(&code(&rekey).as_str()), "{rekey}");
}
