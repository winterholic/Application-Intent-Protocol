//! SEC-09 support matrix on the product path. Encrypted fields are served on PostgreSQL once the operator supplies a key source
//! (`encryption`) and, for `lookup: eq` fields, an index key (`encryption_index`). Everything the served path does not support
//! stays refused with a stable code, and no refusal touches the database, so an unsupported combination can never half-work.
//! Serving itself is proven end to end by `product/tests/encryption-served.test.mjs`.
use aip_service::Command;
use serde_json::{Value, json};

const DB: &str = aip_test_support::test_database_url!();
const DB_ENV: &str = "AIP_ENCRYPTION_MATRIX_DATABASE";
const KEK_ENV: &str = "AIP_ENCRYPTION_MATRIX_KEK";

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

fn config(dir: &std::path::Path, name: &str, schema: &str, extra: Value) -> std::path::PathBuf {
    let mut config = json!({"schema": schema, "database_url_env": DB_ENV, "auth": {"issuer": "test", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}}});
    for (key, value) in extra.as_object().cloned().unwrap_or_default() {
        config[key] = value;
    }
    let path = dir.join(name);
    std::fs::write(&path, config.to_string()).unwrap();
    path
}

#[tokio::test]
async fn encrypted_definitions_need_their_key_configuration_and_unsupported_combinations_stay_refused_without_touching_the_database() {
    let schema = format!("aip_enc_matrix_{}", std::process::id());
    let dir = std::env::temp_dir().join(&schema);
    std::fs::create_dir_all(&dir).unwrap();
    let _cleanup = Cleanup(schema.clone(), dir.clone());
    // SAFETY: this test binary sets these variables once, before any thread reads them, and no other test reads them.
    unsafe {
        std::env::set_var(DB_ENV, DB);
        std::env::set_var(KEK_ENV, "k1:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=,k2:CAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAg=");
    }
    let encrypted = dir.join("encrypted.aip");
    let plain = dir.join("plain.aip");
    let owner_scoped = dir.join("owner.aip");
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/encrypted.aip"), &encrypted).unwrap();
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/plain-for-encryption.aip"), &plain).unwrap();
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/encrypted-owner-scope.aip"), &owner_scoped).unwrap();
    let bare = config(&dir, "bare.json", &schema, json!({}));
    let no_index = config(&dir, "no-index.json", &schema, json!({"encryption": {"kind": "env", "name": KEK_ENV, "active": "k1"}}));
    let unknown_index = config(
        &dir,
        "unknown-index.json",
        &schema,
        json!({"encryption": {"kind": "env", "name": KEK_ENV, "active": "k1"}, "encryption_index": {"key": "absent"}}),
    );
    let missing_key = config(
        &dir,
        "missing-key.json",
        &schema,
        json!({"encryption": {"kind": "env", "name": "AIP_ENCRYPTION_MATRIX_ABSENT", "active": "k1"}, "encryption_index": {"key": "k1"}}),
    );
    let full = config(
        &dir,
        "full.json",
        &schema,
        json!({"encryption": {"kind": "env", "name": KEK_ENV, "active": "k1"}, "encryption_index": {"key": "k1"}}),
    );
    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    let code = |reply: &Value| reply["diagnostics"][0]["code"].as_str().or(reply["code"].as_str()).unwrap_or("").to_owned();

    // The definition is valid and carries the encryption facts.
    let check = aip_service::run(Command::Check { file: encrypted.clone(), dev_checks: false, for_postgres_init: false }).await;
    assert!(check.is_ok(), "{check:?}");

    // 1. Without a key source nothing is created and nothing serves: init and serve say what is missing.
    for (cfg, expected) in [
        (&bare, "ENCRYPTION_CONFIG_REQUIRED"),
        (&no_index, "ENCRYPTION_INDEX_KEY_REQUIRED"),
        (&unknown_index, "ENCRYPTION_INDEX_KEY_UNKNOWN"),
        (&missing_key, "ENCRYPTION_KEY_UNAVAILABLE"),
    ] {
        let init = aip_service::run(Command::Init { file: encrypted.clone(), config: cfg.clone() }).await.unwrap_err();
        assert_eq!(code(&init), expected, "init: {init}");
        let serve = aip_service::run(Command::Serve { file: encrypted.clone(), config: cfg.clone() }).await.unwrap_err();
        assert_eq!(code(&serve), expected, "serve: {serve}");
        assert!(schemas(&db, &schema).await.is_empty(), "a refused command must not create the schema");
    }

    // 2. The owner scope is not supported on the served path, whatever the configuration.
    let owner = aip_service::run(Command::Serve { file: owner_scoped.clone(), config: full.clone() }).await.unwrap_err();
    assert_eq!(code(&owner), "ENCRYPTION_OWNER_SCOPE_UNSUPPORTED", "{owner}");
    let owner_init = aip_service::run(Command::Init { file: owner_scoped.clone(), config: full.clone() }).await.unwrap_err();
    assert_eq!(code(&owner_init), "ENCRYPTION_OWNER_SCOPE_UNSUPPORTED", "{owner_init}");
    assert!(schemas(&db, &schema).await.is_empty());

    // 3. A plaintext deployment cannot be turned into an encrypted one by migration (plaintext to encrypted is a blocked change),
    //    and the refusal changes nothing.
    let planted = aip_service::run(Command::Init { file: plain.clone(), config: bare.clone() }).await.unwrap();
    assert_eq!(planted["ok"], true, "{planted}");
    let columns_query = format!("SELECT count(*) FROM information_schema.columns WHERE table_schema = '{schema}'");
    let before = db.query_one(&columns_query, &[]).await.unwrap().get::<_, i64>(0);
    let plan = aip_service::run(Command::Migrate { file: encrypted.clone(), config: full.clone(), migration: None, apply: None }).await;
    assert!(plan.is_err() || plan.as_ref().is_ok_and(|plan| plan["ok"] != false), "{plan:?}");
    if let Ok(plan) = &plan {
        // The plan, if produced, must flag the plaintext-to-encrypted change as blocked instead of offering an apply.
        assert!(plan.to_string().contains("blocked") || plan.to_string().contains("BLOCKED") || plan["blocked"].is_array(), "{plan}");
    }
    assert_eq!(before, db.query_one(&columns_query, &[]).await.unwrap().get::<_, i64>(0), "no refused command may change the deployed structure");
    db.batch_execute(&format!(
        "DROP SCHEMA {schema} CASCADE; DROP SCHEMA IF EXISTS {} CASCADE",
        aip_execution::infrastructure_schema(&schema).unwrap()
    ))
    .await
    .unwrap();

    // 4. With the key source and index key configured, init is accepted: the encryption metadata exists and the key source is
    //    proven by creating the service-scope data key.
    let initialized = aip_service::run(Command::Init { file: encrypted.clone(), config: full.clone() }).await.unwrap();
    assert_eq!(initialized["ok"], true, "{initialized}");
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let service_keys: i64 = db
        .query_one(&format!("SELECT count(*) FROM {infra}.aip_encryption_deks WHERE scope_kind='service' AND state='ACTIVE' AND kek_id='k1'"), &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(service_keys, 1);
    let ciphertext_columns: i64 = db
        .query_one(
            &format!("SELECT count(*) FROM information_schema.columns WHERE table_schema = '{schema}' AND column_name IN ('secret_tag__bidx', 'secret_tag__bidx_next')"),
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(ciphertext_columns, 2, "the lookup field has its blind-index columns");

    // 5. Rekey needs the key source, accepts the declared inventory and refuses a caller inventory that differs from it.
    let options = dir.join("rekey.json");
    let target = json!({"table": "secret_item", "column": "secret_body", "id_column": "id", "resource": "SecretItem", "field": "secret_body"});
    let tag_target = json!({"table": "secret_item", "column": "secret_tag", "id_column": "id", "resource": "SecretItem", "field": "secret_tag"});
    std::fs::write(
        &options,
        json!({"action": "sweep", "scope_kind": "service", "scope_id": "global", "holder_id": "operator-1", "targets": [target, tag_target]})
            .to_string(),
    )
    .unwrap();
    let no_key = aip_service::run(Command::Rekey { config: bare.clone(), options: options.clone() }).await.unwrap_err();
    assert_eq!(code(&no_key), "ENCRYPTION_CONFIG_REQUIRED", "{no_key}");
    let swept = aip_service::run(Command::Rekey { config: full.clone(), options: options.clone() }).await.unwrap();
    assert_eq!(swept["outcome"]["action"], "sweep", "{swept}");
    assert_eq!(swept["outcome"]["reports"], json!([]), "a fresh deployment has no readable key generation to sweep");
    let incomplete = dir.join("rekey-incomplete.json");
    std::fs::write(
        &incomplete,
        json!({"action": "sweep", "scope_kind": "service", "scope_id": "global", "holder_id": "operator-1", "targets": [target]}).to_string(),
    )
    .unwrap();
    let refused = aip_service::run(Command::Rekey { config: full.clone(), options: incomplete }).await.unwrap_err();
    assert_eq!(code(&refused), "REKEY_FAILED", "{refused}");
}
