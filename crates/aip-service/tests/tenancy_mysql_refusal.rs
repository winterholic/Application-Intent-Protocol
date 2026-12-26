//! SEC-02 is PostgreSQL only. A MySQL deployment whose `service.json` has a `tenancy` section must stop at startup with
//! `TENANCY_UNSUPPORTED`; it must never serve with the section silently ignored, as if tenants were isolated.
#![cfg(feature = "mysql")]
use aip_service::Command;
use serde_json::{Value, json};

fn write(dir: &std::path::Path, name: &str, body: &Value) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body.to_string()).unwrap();
    path
}

#[tokio::test]
async fn a_mysql_deployment_with_a_tenancy_section_refuses_to_start_and_the_same_file_without_it_does_not() {
    let dir = std::env::temp_dir().join(format!("aip-tenancy-mysql-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let definition = dir.join("app.aip");
    std::fs::write(&definition, "resource Member { fields { id: Id } }\nactor Member\n").unwrap();
    let mapping = write(&dir, "mapping.json", &json!({"schema":"business","tables":{"Member":{"table":"member","columns":{"id":"id"}}}}));
    let base = json!({
        "schema": "aip_tenancy_mysql_refusal",
        "database_adapter": "mysql",
        "database_url_env": "AIP_TENANCY_MYSQL_REFUSAL_URL",
        "external_mapping": mapping,
        "rate_limit": null,
        "auth": {"issuer": "https://issuer.example", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}}
    });
    let with_tenancy = {
        let mut config = base.clone();
        config["tenancy"] = json!({"root": "Org", "membership": {"resource": "M", "actor": "a", "tenant": "t", "active": "x"}, "scoped": {}});
        write(&dir, "with-tenancy.json", &config)
    };
    let refused = aip_service::run(Command::Serve { file: definition.clone(), config: with_tenancy }).await.unwrap_err();
    assert_eq!(refused["code"], "TENANCY_UNSUPPORTED", "{refused}");
    let without = write(&dir, "without-tenancy.json", &base);
    let later = aip_service::run(Command::Serve { file: definition, config: without }).await.unwrap_err();
    assert_ne!(later["code"], "TENANCY_UNSUPPORTED", "{later}");
    let _ = std::fs::remove_dir_all(dir);
}
