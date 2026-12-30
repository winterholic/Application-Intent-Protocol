//! SEC-09 is PostgreSQL only. A MySQL/MariaDB deployment whose definition declares an encrypted field must stop at startup with
//! `ENCRYPTION_ADAPTER_UNSUPPORTED`, before any connection; it must never serve the field as plaintext. The same service with a
//! definition without encrypted fields does not meet this refusal.
#![cfg(feature = "mysql")]
use aip_service::Command;
use serde_json::{Value, json};

fn write(dir: &std::path::Path, name: &str, body: &Value) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body.to_string()).unwrap();
    path
}

#[tokio::test]
async fn a_mysql_deployment_with_an_encrypted_field_refuses_to_start_and_the_same_service_without_one_does_not() {
    let dir = std::env::temp_dir().join(format!("aip-encryption-mysql-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let encrypted = dir.join("encrypted.aip");
    std::fs::write(&encrypted, "resource Member { fields { id: Id; secret: Text encrypted(scope: service) } }\nactor Member\n").unwrap();
    let plain = dir.join("plain.aip");
    std::fs::write(&plain, "resource Member { fields { id: Id } }\nactor Member\n").unwrap();
    let mapping = write(&dir, "mapping.json", &json!({"schema":"business","tables":{"Member":{"table":"member","columns":{"id":"id"}}}}));
    let config = write(
        &dir,
        "service.json",
        &json!({
            "schema": "aip_encryption_mysql_refusal",
            "database_adapter": "mysql",
            "database_url_env": "AIP_ENCRYPTION_MYSQL_REFUSAL_URL",
            "external_mapping": mapping,
            "rate_limit": null,
            "encryption": {"kind": "spec", "spec": "k1:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=", "active": "k1"},
            "auth": {"issuer": "https://issuer.example", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}}
        }),
    );
    let refused = aip_service::run(Command::Serve { file: encrypted, config: config.clone() }).await.unwrap_err();
    assert_eq!(refused["code"], "ENCRYPTION_ADAPTER_UNSUPPORTED", "{refused}");
    let later = aip_service::run(Command::Serve { file: plain, config }).await.unwrap_err();
    assert_ne!(later["code"], "ENCRYPTION_ADAPTER_UNSUPPORTED", "{later}");
    let _ = std::fs::remove_dir_all(dir);
}
