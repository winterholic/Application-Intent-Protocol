//! SEC-13 / SEC-14 are PostgreSQL only. A MySQL deployment whose `service.json` has a `privacy` section must stop at startup with
//! `PRIVACY_UNSUPPORTED`; it must never serve with the section silently ignored, as if consent and erase were running.
#![cfg(feature = "mysql")]
use aip_service::Command;
use serde_json::{Value, json};

fn write(dir: &std::path::Path, name: &str, body: &Value) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body.to_string()).unwrap();
    path
}

#[tokio::test]
async fn a_mysql_deployment_with_a_privacy_section_refuses_to_start_and_the_same_file_without_it_does_not() {
    let dir = std::env::temp_dir().join(format!("aip-privacy-mysql-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let definition = dir.join("app.aip");
    std::fs::write(&definition, "resource Member { fields { id: Id } }\nactor Member\n").unwrap();
    let mapping = write(&dir, "mapping.json", &json!({"schema":"business","tables":{"Member":{"table":"member","columns":{"id":"id"}}}}));
    let base = json!({
        "schema": "aip_privacy_mysql_refusal",
        "database_adapter": "mysql",
        "database_url_env": "AIP_PRIVACY_MYSQL_REFUSAL_URL",
        "external_mapping": mapping,
        "rate_limit": null,
        "auth": {"issuer": "https://issuer.example", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}}
    });
    let with_privacy = {
        let mut config = base.clone();
        config["privacy"] = json!({"consent": {"purposes": {"marketing": {"versions": ["v1"]}}}});
        write(&dir, "with-privacy.json", &config)
    };
    let refused = aip_service::run(Command::Serve { file: definition.clone(), config: with_privacy }).await.unwrap_err();
    assert_eq!(refused["code"], "PRIVACY_UNSUPPORTED", "{refused}");

    // Nothing else about the file is the cause: without the section the start gets past this check (and then fails for lack of a
    // database, which is a different, later error).
    let without = write(&dir, "without-privacy.json", &base);
    let later = aip_service::run(Command::Serve { file: definition, config: without }).await.unwrap_err();
    assert_ne!(later["code"], "PRIVACY_UNSUPPORTED", "{later}");
    let _ = std::fs::remove_dir_all(dir);
}
