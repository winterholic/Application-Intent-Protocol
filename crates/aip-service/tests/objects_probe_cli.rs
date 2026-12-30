//! `aip service objects probe` against a real S3-compatible server (MinIO over TLS). Run through
//! `scripts/test-minio-object-storage.sh` with `AIP_MINIO_ONLY=probe`.
use aip_service::{Command, ObjectsCommand};
use serde_json::json;

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("live MinIO test requires {name}"))
}

fn config(path: &std::path::Path, ca: &str, access_env: &str, secret_env: &str) {
    std::fs::write(
        path,
        json!({
            "schema":"aip_probe_cli","database_url_env":"AIP_PROBE_CLI_DB",
            "auth":{"issuer":"test","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "objects":{"kind":"s3","endpoint":var("AIP_MINIO_ENDPOINT"),"bucket":var("AIP_MINIO_BUCKET"),"region":"us-east-1",
                       "access_key_env":access_env,"secret_key_env":secret_env,"ca_file":ca}
        })
        .to_string(),
    )
    .unwrap();
}

#[tokio::test]
#[ignore = "run through scripts/test-minio-object-storage.sh with AIP_MINIO_ONLY=probe"]
async fn objects_probe_reports_every_check_and_fails_the_command_when_one_fails() {
    // SAFETY: this test binary sets these variables before it starts any thread that reads them.
    unsafe {
        std::env::set_var("AIP_PROBE_CLI_DB", "host=127.0.0.1 dbname=unused");
        std::env::set_var("AIP_PROBE_CLI_ACCESS", var("AIP_MINIO_ACCESS_KEY"));
        std::env::set_var("AIP_PROBE_CLI_SECRET", var("AIP_MINIO_SECRET_KEY"));
    }
    let path = std::env::temp_dir().join(format!("aip-probe-cli-{}.json", std::process::id()));
    config(&path, &var("AIP_MINIO_CA_PEM"), "AIP_PROBE_CLI_ACCESS", "AIP_PROBE_CLI_SECRET");
    let probe = |origins: Vec<&str>, no_expiry_check: bool| {
        aip_service::run(Command::Objects {
            config: path.clone(),
            command: ObjectsCommand::Probe {
                origin: origins.into_iter().map(str::to_owned).collect(),
                denied_origin: None,
                unprivileged_access_key_env: None,
                unprivileged_secret_key_env: None,
                no_expiry_check,
            },
        })
    };
    let report = probe(vec!["https://app.example.test"], true).await.expect("every check passes against the configured fixture");
    assert_eq!(report["ok"], true, "{report:#}");
    assert_eq!(report["provider"], "s3");
    let statuses: std::collections::BTreeMap<_, _> = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["name"].as_str().unwrap().to_owned(), c["status"].as_str().unwrap().to_owned()))
        .collect();
    for passed in ["put-get-head", "multipart-roundtrip", "multipart-interruption", "cors", "cleanup"] {
        assert_eq!(statuses[passed], "pass", "{report:#}");
    }
    assert_eq!(statuses["presigned-expiry"], "skip");
    assert!(!report.to_string().contains(&var("AIP_MINIO_SECRET_KEY")));

    // A misconfigured origin makes the command fail (non-zero in the binary) and still reports the cleanup.
    let failed = probe(vec!["https://not-configured.example.test"], true).await.unwrap_err();
    assert_eq!(failed["ok"], false);
    let cors = failed["checks"].as_array().unwrap().iter().find(|c| c["name"] == "cors").unwrap();
    assert_eq!(cors["status"], "fail");

    // Without a bucket in reach the command is refused, not run.
    config(&path, &var("AIP_MINIO_CA_PEM"), "AIP_PROBE_CLI_ACCESS", "AIP_PROBE_CLI_MISSING");
    let refused = probe(vec![], true).await.unwrap_err();
    assert_eq!(refused["ok"], false, "{refused}");
    let _ = std::fs::remove_file(&path);
}
