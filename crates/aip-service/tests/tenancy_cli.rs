//! `aip service tenancy` is the operator path of SEC-02: it validates the declaration against the deployed definition, installs the
//! row-level-security fence, reports whether a role is bound by it and removes it again.
use aip_service::{Command, TenancyCommand};
use serde_json::{Value, json};

const DB: &str = aip_test_support::test_database_url!();
const DB_ENV: &str = "AIP_TENANCY_CLI_TEST_DATABASE";

struct Cleanup(Vec<String>, std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        for schema in &self.0 {
            let _ =
                std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).output();
        }
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

fn config(schema: &str, tenancy: Value) -> Value {
    json!({
        "schema": schema,
        "database_url_env": DB_ENV,
        "auth": {"issuer": "test", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}},
        "tenancy": tenancy
    })
}

fn declaration() -> Value {
    json!({
        "root": "Org",
        "membership": {"resource": "Membership", "actor": "user", "tenant": "org", "active": "active"},
        "scoped": {"Note": "org", "Tag": "org"},
        "global": []
    })
}

#[tokio::test]
async fn the_operator_validates_installs_checks_and_removes_the_tenant_fence() {
    let schema = format!("aip_tenancy_cli_{}", std::process::id());
    let dir = std::env::temp_dir().join(&schema);
    std::fs::create_dir_all(&dir).unwrap();
    let _cleanup = Cleanup(vec![schema.clone(), aip_execution::infrastructure_schema(&schema).unwrap()], dir.clone());
    // SAFETY: this test binary sets one variable no other test reads, before any thread reads it.
    unsafe { std::env::set_var(DB_ENV, DB) };
    let definition = dir.join("tenancy.aip");
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tenancy.aip"), &definition).unwrap();
    let write = |name: &str, tenancy: Value| {
        let path = dir.join(name);
        std::fs::write(&path, config(&schema, tenancy).to_string()).unwrap();
        path
    };
    let good = write("good.json", declaration());
    aip_service::run(Command::Init { file: definition.clone(), config: good.clone() }).await.unwrap();
    let run = |config: &std::path::PathBuf, command: TenancyCommand| aip_service::run(Command::Tenancy { config: config.clone(), command });

    // Before `enable` the fence is absent, and a plain status says so.
    let before = run(&good, TenancyCommand::Status).await.unwrap();
    assert_eq!(before["installed"], false, "{before}");

    // Declarations the compiled definition cannot honour are refused before anything is installed.
    let mut unclassified = declaration();
    unclassified["scoped"] = json!({"Note": "org"});
    let mut wrong_owner = declaration();
    wrong_owner["scoped"] = json!({"Note": "owner", "Tag": "org"});
    let mut no_root = declaration();
    no_root["root"] = json!("Ghost");
    for (name, bad) in [("unclassified", unclassified), ("wrong-owner", wrong_owner), ("no-root", no_root)] {
        let refused = run(&write(&format!("{name}.json"), bad), TenancyCommand::Enable).await.unwrap_err();
        assert_eq!(refused["code"], "BAD_TENANCY", "{name}: {refused}");
    }
    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    let rls = |table: &str| {
        let sql = format!("SELECT relrowsecurity, relforcerowsecurity FROM pg_class WHERE oid = to_regclass('{schema}.{table}')");
        let db = &db;
        async move {
            let row = db.query_one(&sql, &[]).await.unwrap();
            (row.get::<_, bool>(0), row.get::<_, bool>(1))
        }
    };
    assert_eq!(rls("note").await, (false, false), "a refused declaration installs nothing");

    let enabled = run(&good, TenancyCommand::Enable).await.unwrap();
    assert_eq!(enabled["ok"], true, "{enabled}");
    assert_eq!(enabled["scoped"], json!(["Note", "Tag"]));
    assert_eq!(rls("note").await, (true, true));
    assert_eq!(rls("tag").await, (true, true));
    assert_eq!(rls("org").await, (false, false), "a global resource is not fenced");
    assert_eq!(run(&good, TenancyCommand::Enable).await.unwrap()["digest"], enabled["digest"], "enable is idempotent");
    // The test connection is a superuser, which row-level security never binds: status reports what such a role would get.
    let status = run(&good, TenancyCommand::Status).await.unwrap();
    assert_eq!(status["installed"], false, "{status}");
    assert!(status["detail"].as_str().unwrap().contains("BYPASSRLS"), "{status}");

    let disabled = run(&good, TenancyCommand::Disable).await.unwrap();
    assert_eq!(disabled["ok"], true);
    assert_eq!(rls("note").await, (false, false));

    // A deployment without a `tenancy` section has nothing to enable.
    let none = dir.join("none.json");
    let mut plain = config(&schema, Value::Null);
    plain.as_object_mut().unwrap().remove("tenancy");
    std::fs::write(&none, plain.to_string()).unwrap();
    let unavailable = run(&none, TenancyCommand::Enable).await.unwrap_err();
    assert_eq!(unavailable["code"], "TENANCY_UNAVAILABLE", "{unavailable}");
}
