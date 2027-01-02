//! D-8b (`workers.integrations[].retry`) is PostgreSQL only. A MySQL deployment whose `service.json` declares it must stop at startup
//! with `INTEGRATION_RETRY_UNSUPPORTED`; it must never serve with the key ignored, as if a provider 429 or 503 would be retried.
#![cfg(feature = "mysql")]
use aip_service::Command;
use serde_json::{Value, json};

fn write(dir: &std::path::Path, name: &str, body: &Value) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body.to_string()).unwrap();
    path
}

#[tokio::test]
async fn a_mysql_deployment_with_an_integration_retry_refuses_to_start_and_the_same_file_without_it_does_not() {
    let dir = std::env::temp_dir().join(format!("aip-integration-retry-mysql-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("extensions")).unwrap();
    let definition = dir.join("app.aip");
    std::fs::write(&definition, "resource Member { fields { id: Id } }\nactor Member\n").unwrap();
    let mapping = write(&dir, "mapping.json", &json!({"schema":"business","tables":{"Member":{"table":"member","columns":{"id":"id"}}}}));
    let integration = |retry: Option<Value>| {
        let mut item = json!({"name":"billing","url":"http://127.0.0.1:9/charge","method":"POST","timeout_ms":1000,
            "max_request_bytes":1024,"max_response_bytes":1024,"allow_loopback":true});
        if let Some(retry) = retry {
            item["retry"] = retry;
        }
        item
    };
    let config = |retry: Option<Value>| {
        json!({
            "schema": "aip_integration_retry_mysql_refusal",
            "database_adapter": "mysql",
            "database_url_env": "AIP_INTEGRATION_RETRY_MYSQL_REFUSAL_URL",
            "external_mapping": mapping,
            "rate_limit": null,
            "auth": {"issuer": "https://issuer.example", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}},
            "workers": {"directory": dir.join("extensions"), "language": "node", "integrations": [integration(retry)]}
        })
    };
    let with_retry = write(&dir, "with-retry.json", &config(Some(json!({"statuses":[429,503]}))));
    let refused = aip_service::run(Command::Serve { file: definition.clone(), config: with_retry }).await.unwrap_err();
    assert_eq!(refused["code"], "INTEGRATION_RETRY_UNSUPPORTED", "{refused}");

    // Nothing else about the file is the cause: without the key the start gets past this check (and then fails for lack of a
    // database, which is a different, later error).
    let without = write(&dir, "without-retry.json", &config(None));
    let later = aip_service::run(Command::Serve { file: definition, config: without }).await.unwrap_err();
    assert_ne!(later["code"], "INTEGRATION_RETRY_UNSUPPORTED", "{later}");
    let _ = std::fs::remove_dir_all(dir);
}
