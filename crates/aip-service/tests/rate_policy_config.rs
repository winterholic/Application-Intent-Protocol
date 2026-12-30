//! SEC-12 policies are declared in `service.json` and checked before the server starts: an unusable set, a tenant policy without
//! tenant isolation stop the start with a stable code; none of them is dropped silently. MySQL counts them in its own store.
use aip_service::Command;
use serde_json::{Value, json};

fn base(schema: &str, adapter: &str) -> Value {
    json!({
        "schema": schema,
        "database_adapter": adapter,
        "database_url_env": "AIP_RATE_POLICY_CONFIG_URL",
        "auth": {"issuer": "https://issuer.example", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}}
    })
}

fn policy(name: &str, scope: &str) -> Value {
    json!({"name": name, "scope": scope, "routes": ["read"], "limit": 10, "window_ms": 1000})
}

async fn serve(dir: &std::path::Path, config: Value) -> Value {
    let definition = dir.join("app.aip");
    std::fs::write(&definition, "resource Member { fields { id: Id } }\nactor Member\n").unwrap();
    let path = dir.join("service.json");
    std::fs::write(&path, config.to_string()).unwrap();
    aip_service::run(Command::Serve { file: definition, config: path }).await.unwrap_err()
}

#[tokio::test]
async fn unusable_policy_sets_and_tenant_policies_without_tenancy_stop_the_start() {
    let dir = std::env::temp_dir().join(format!("aip-rate-policy-config-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let with = |policies: Value| {
        let mut config = base("aip_rate_policy_config", "postgres");
        config["rate_policies"] = policies;
        config
    };
    let tenant_without_tenancy = serve(&dir, with(json!([policy("t", "tenant")]))).await;
    assert_eq!(tenant_without_tenancy["code"], "BAD_CONFIG", "{tenant_without_tenancy}");
    assert!(tenant_without_tenancy["message"].to_string().contains("tenancy"), "{tenant_without_tenancy}");
    let duplicate = serve(&dir, with(json!([policy("same", "global"), policy("same", "principal")]))).await;
    assert_eq!(duplicate["code"], "BAD_CONFIG", "{duplicate}");
    let mut unknown_route = policy("u", "global");
    unknown_route["routes"] = json!(["reads"]);
    assert_eq!(serve(&dir, with(json!([unknown_route]))).await["code"], "BAD_CONFIG");
    let mut unknown_key = policy("k", "global");
    unknown_key["burst"] = json!(3);
    assert!(serve(&dir, with(json!([unknown_key]))).await["code"].is_string(), "an unknown key is a configuration error, not ignored");
    // A valid global policy is not what stops this start: whatever fails next is a later, different problem.
    let later = serve(&dir, with(json!([policy("g", "global")]))).await;
    assert!(!later["message"].to_string().contains("rate_policies"), "{later}");
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(feature = "mysql")]
#[tokio::test]
async fn a_mysql_deployment_validates_rate_policies_like_postgres_and_no_longer_refuses_them() {
    let dir = std::env::temp_dir().join(format!("aip-rate-policy-mysql-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mapping = dir.join("mapping.json");
    std::fs::write(&mapping, json!({"schema":"business","tables":{"Member":{"table":"member","columns":{"id":"id"}}}}).to_string()).unwrap();
    // A URL nothing listens on: the checks under test run before any connection is made.
    // SAFETY: only this test of the binary reads or writes this variable.
    unsafe { std::env::set_var("AIP_RATE_POLICY_MYSQL_URL", "mysql://nobody:nothing@127.0.0.1:1/none") };
    let with = |policies: Value| {
        let mut config = base("aip_rate_policy_mysql", "mysql");
        config["database_url_env"] = json!("AIP_RATE_POLICY_MYSQL_URL");
        config["external_mapping"] = json!(mapping);
        config["rate_policies"] = policies;
        config
    };
    // The same declaration checks as on PostgreSQL.
    let tenant_without_tenancy = serve(&dir, with(json!([policy("t", "tenant")]))).await;
    assert_eq!(tenant_without_tenancy["code"], "BAD_CONFIG", "{tenant_without_tenancy}");
    let duplicate = serve(&dir, with(json!([policy("same", "global"), policy("same", "principal")]))).await;
    assert_eq!(duplicate["code"], "BAD_CONFIG", "{duplicate}");
    // A valid policy is no longer what stops a MySQL start: the next failure is the database that is not there.
    let later = serve(&dir, with(json!([policy("g", "global")]))).await;
    assert_ne!(later["code"], "RATE_POLICY_UNSUPPORTED", "{later}");
    assert!(!later["message"].to_string().contains("rate_policies"), "{later}");
    let _ = std::fs::remove_dir_all(dir);
}
