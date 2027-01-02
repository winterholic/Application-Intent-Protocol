//! FINAL-04: `aip service preflight`. The report must say before the server starts what `serve` or the first request would say later,
//! with the same codes, and it must leave `aip service check` exactly as it was.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::{Value, json};
use std::{path::Path, process::Output, time::Duration};
use tokio::io::{AsyncBufReadExt, BufReader};

const DB: &str = aip_test_support::test_database_url!();
/// A throwaway public key: the preflight and the start check read the JWKS file, nothing here signs a token.
const JWK_N: &str = "zWFbBzX6qVeTzan95UYt2uj-X1BupFf744PgdOt-BEzi8oFVaSXfGo85EIONx4NpAGT2frBevkJOo5zU9Jdt96UDIfrvJBGA3lgixkXXWVYp_CYtM6AugPGijkqe6j754azOZwf6ggVcHEKHiz9aHZ_nw4qWQzN5X1o1AsQrRg1a6luiz4FCA-GnKRCaWiE1ZtXQJxGQNbUahZXNQnkqXJqUvKFTpEoZPmfM4hjDPBDBTx8MaXcjAZrDXd8BDkDEfMqNVxQorq3v3IkETXntGRLVj66bDN2IL4o8IRo0M6Zrzz7sNavAgBzmnWiE2CJ-53ErqBA7yU9Y8g_0EeZiRw";

const PLAIN: &str = "actor principal\nresource Item { fields { id: Id; name: Text } rows read when true expose read { select id, name; sort id; budget { rows 10; depth 1; deadline 1s; cost 100 } } }\n";
const JOB: &str = r#"actor principal
resource Item { fields { id: Id } rows read when true }
operation job notify {
  input { text: Text(1..100) }
  output { length: Int(1..100) }
  allow actor != null
  effect none
  deadline 10s
  implementation "notify.run"
}
"#;
const HTTP_JOB: &str = r#"actor principal
resource Item { fields { id: Id } rows read when true }
operation job charge {
  input { text: Text(1..100) }
  output { length: Int(1..100) }
  allow actor != null
  effect managed
  access http.billing
  deadline 10s
  implementation "billing.charge"
}
"#;
const STREAM: &str = r#"actor principal
resource Item { fields { id: Id } rows read when true }
operation stream answer {
  input { prompt: Text(1..2000) }
  chunk { type: Text(1..10); text: Text(0..2000) }
  output { chars: Int(0..1000000) }
  allow actor != null
  effect none
  deadline 20s
  implementation "streams.answer"
}
"#;
const ENCRYPTED: &str = "actor principal\nresource Member { fields { id: Id; secret: Text encrypted(scope: service) } rows read when true }\n";

struct Fixture {
    dir: tempfile::TempDir,
    schema: String,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("jwks.json"),
            json!({"keys":[{"kty":"RSA","kid":"k","alg":"RS256","use":"sig","n":JWK_N,"e":"AQAB"}]}).to_string(),
        )
        .unwrap();
        std::fs::create_dir(dir.path().join("extensions")).unwrap();
        Self { dir, schema: format!("aip_pf_{}", uuid::Uuid::new_v4().simple()) }
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join(name)
    }

    fn definition(&self, name: &str, text: &str) -> std::path::PathBuf {
        std::fs::write(self.path(name), text).unwrap();
        self.path(name)
    }

    /// A configuration; `extra` keys replace or add to the base.
    fn config(&self, name: &str, extra: Value) -> std::path::PathBuf {
        let mut config = json!({
            "schema": self.schema,
            "database_url_env": "AIP_PF_DATABASE",
            "listen": "127.0.0.1:0",
            "rate_limit": null,
            "auth": {"issuer": "https://issuer.example", "audience": "aip-api", "jwks": {"kind": "file", "path": "jwks.json"}},
        });
        for (key, value) in extra.as_object().unwrap() {
            config[key] = value.clone();
        }
        std::fs::write(self.path(name), config.to_string()).unwrap();
        self.path(name)
    }

    fn aip(&self, args: &[&str]) -> Output {
        std::process::Command::new(env!("CARGO_BIN_EXE_aip"))
            .args(args)
            .env("AIP_PF_DATABASE", DB)
            .env("AIP_PF_MYSQL", "mysql://u:p@127.0.0.1:1/x")
            .current_dir(self.dir.path())
            .output()
            .unwrap()
    }

    fn preflight(&self, definition: &Path, rest: &[&str]) -> (i32, Value) {
        let mut args = vec!["service", "preflight", definition.to_str().unwrap()];
        args.extend_from_slice(rest);
        let out = self.aip(&args);
        let report: Value =
            serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("stdout is not a report: {}", String::from_utf8_lossy(&out.stderr)));
        assert_eq!(report["schema"], "aip-preflight/1", "{report}");
        assert_eq!(report["ok"] == true, out.status.success(), "exit code and ok agree: {report}");
        assert_eq!(report["ok"] == true, report["blocking"].as_array().unwrap().is_empty(), "{report}");
        (out.status.code().unwrap(), report)
    }

    /// The `startup_warning` lines a started server wrote to stderr (the server is stopped afterwards).
    async fn startup_warnings(&self, definition: &Path, config: &Path) -> Vec<Value> {
        let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_aip"))
            .args(["service", "serve", definition.to_str().unwrap(), "--config", config.to_str().unwrap()])
            .env("AIP_PF_DATABASE", DB)
            .current_dir(self.dir.path())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap()).lines();
        let first = tokio::time::timeout(Duration::from_secs(60), stdout.next_line()).await.expect("serve did not start").unwrap();
        assert!(first.is_some_and(|line| line.contains("\"listening\"")), "the first stdout line stays the listening event");
        let _ = child.kill().await;
        let mut text = String::new();
        let _ = tokio::io::AsyncReadExt::read_to_string(&mut child.stderr.take().unwrap(), &mut text).await;
        text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|v| v["event"] == "startup_warning").collect()
    }

    /// What `serve` answers for this definition and configuration when it refuses to start, `None` when it starts. A started server is stopped.
    async fn serve_refusal(&self, definition: &Path, config: &Path) -> Option<Value> {
        let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_aip"))
            .args(["service", "serve", definition.to_str().unwrap(), "--config", config.to_str().unwrap()])
            .env("AIP_PF_DATABASE", DB)
            .env("AIP_PF_MYSQL", "mysql://u:p@127.0.0.1:1/x")
            .current_dir(self.dir.path())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut stderr = child.stderr.take().unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(60), async {
            // A line on stdout is the `listening` event. EOF without one means the process stopped, and stderr says why.
            let started = matches!(stdout.next_line().await, Ok(Some(line)) if line.contains("\"listening\""));
            if started {
                return None;
            }
            let _ = child.wait().await;
            let mut text = String::new();
            let _ = tokio::io::AsyncReadExt::read_to_string(&mut stderr, &mut text).await;
            Some(text.lines().rev().find_map(|l| serde_json::from_str::<Value>(l).ok()).unwrap_or(Value::Null))
        })
        .await
        .expect("serve neither started nor stopped");
        let _ = child.kill().await;
        outcome
    }
}

fn codes(report: &Value) -> Vec<String> {
    report["blocking"].as_array().unwrap().iter().map(|p| p["code"].as_str().unwrap().to_owned()).collect()
}

fn feature<'a>(report: &'a Value, id: &str) -> &'a Value {
    report["features"].as_array().unwrap().iter().find(|f| f["id"] == id).unwrap_or_else(|| panic!("no feature {id} in {report}"))
}

#[test]
fn service_check_keeps_its_output_and_preflight_is_a_separate_report() {
    let fx = Fixture::new();
    let definition = fx.definition("app.aip", PLAIN);
    let check = fx.aip(&["service", "check", definition.to_str().unwrap()]);
    assert!(check.status.success());
    let checked: Value = serde_json::from_slice(&check.stdout).unwrap();
    let mut keys: Vec<&str> = checked.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["advisories", "executionDigest", "ok", "workers"], "check gained or lost a key: {checked}");
    let (code, report) = fx.preflight(&definition, &[]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["definition"]["executionDigest"], checked["executionDigest"], "both read the same definition");
    assert_eq!(report["target"]["adapter"], "postgres");
    assert_eq!(report["target"]["configChecked"], false);
    assert_eq!(report["adapters"]["postgres"]["servable"], true);
    assert_eq!(report["adapters"]["mariadb"]["servable"], false);
    assert_eq!(report["sdk"]["typescript"]["ok"], true);
    assert_eq!(report["sdk"]["python"]["ok"], true);
    // The classification is SUPPORT.md's, row 4 (declarative read) is "supported".
    let read = feature(&report, "expose.read");
    assert_eq!((read["support"]["row"].as_u64(), read["support"]["level"].as_str()), (Some(4), Some("supported")));
    // No configuration: the adapter and the build are judged, the configuration is not, and the report does not say `ready`.
    assert_eq!(feature(&report, "expose.read")["status"], "ready");
    let job = fx.definition("job.aip", JOB);
    let (_, report) = fx.preflight(&job, &[]);
    assert_eq!(feature(&report, "operation.job")["status"], "declared", "{report}");
    assert!(feature(&report, "operation.job")["activatable"].is_null());
}

#[test]
fn a_definition_the_check_accepts_but_the_adapter_cannot_serve_is_found_at_authoring_time() {
    let fx = Fixture::new();
    let stream = fx.definition("stream.aip", STREAM);
    assert!(fx.aip(&["service", "check", stream.to_str().unwrap()]).status.success(), "the definition itself is valid");
    let (code, report) = fx.preflight(&stream, &["--adapter", "mysql"]);
    assert_eq!(code, 1);
    assert!(codes(&report).contains(&"FEATURE_ADAPTER_UNSUPPORTED".to_owned()), "{report}");
    let operation = feature(&report, "operation.stream");
    assert_eq!(operation["status"], "blocked");
    assert_eq!(operation["adapterSupported"], false);
    assert_eq!(operation["adapters"], json!(["postgres"]), "the adapter list is the public feature registry's");
    // The same definition is fine on PostgreSQL, and the matrix says so without an option.
    let (code, report) = fx.preflight(&stream, &[]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["adapters"]["mysql"]["definitionSupported"], false);
    assert_eq!(report["adapters"]["postgres"]["definitionSupported"], true);

    let encrypted = fx.definition("enc.aip", ENCRYPTED);
    let (_, report) = fx.preflight(&encrypted, &["--adapter", "mysql"]);
    assert!(codes(&report).contains(&"ENCRYPTION_ADAPTER_UNSUPPORTED".to_owned()), "{report}");
    assert!(report["adapters"]["mysql"]["unsupported"].as_array().unwrap().iter().any(|u| u["id"] == "field.encryption"), "{report}");
}

#[test]
fn a_binary_without_the_mysql_feature_says_so_with_the_start_code_and_the_fix() {
    let fx = Fixture::new();
    let definition = fx.definition("app.aip", PLAIN);
    let (code, report) = fx.preflight(&definition, &["--adapter", "mysql"]);
    assert_eq!(code, if cfg!(feature = "mysql") { 0 } else { 1 }, "{report}");
    assert_eq!(report["binary"]["features"]["mysql"], cfg!(feature = "mysql"));
    if !cfg!(feature = "mysql") {
        let problem = report["blocking"].as_array().unwrap().iter().find(|p| p["code"] == "DB_ADAPTER_FEATURE_DISABLED").expect("build problem");
        assert!(problem["fix"].as_str().unwrap().contains("--features mysql"), "{problem}");
        assert_eq!(report["adapters"]["mysql"]["servable"], false);
    }
    let (code, report) = fx.preflight(&definition, &["--adapter", "mariadb"]);
    assert_eq!(code, 1);
    assert!(codes(&report).contains(&"DB_ADAPTER_UNSUPPORTED".to_owned()), "{report}");
}

#[tokio::test]
async fn the_operator_sections_an_adapter_lacks_are_reported_with_the_codes_serve_uses() {
    let fx = Fixture::new();
    let definition = fx.definition("app.aip", PLAIN);
    let mapping = fx.path("mapping.json");
    std::fs::write(&mapping, json!({"schema":"business","tables":{"Item":{"table":"item","columns":{"id":"id","name":"name"}}}}).to_string())
        .unwrap();
    std::fs::create_dir_all(fx.path("public")).unwrap();
    let config = fx.config(
        "mysql.json",
        json!({
            "database_adapter": "mysql",
            "database_url_env": "AIP_PF_MYSQL",
            "external_mapping": "mapping.json",
            "privacy": {"consent": {"purposes": {"marketing": {"versions": ["v1"]}}}},
            "objects": {"kind": "local", "directory": "objects", "max_bytes": 1048576, "max_total_bytes": 10485760, "max_objects": 100},
            "static_mounts": [{"prefix": "/assets", "directory": "public", "access": "public"}],
        }),
    );
    let (code, report) = fx.preflight(&definition, &["--config", config.to_str().unwrap()]);
    assert_eq!(code, 1);
    let found = codes(&report);
    assert!(found.contains(&"PRIVACY_UNSUPPORTED".to_owned()), "{found:?}");
    assert!(found.iter().filter(|c| *c == "DB_ADAPTER_UNSUPPORTED").count() >= 2, "objects and static_mounts: {found:?}");
    assert_eq!(feature(&report, "config.privacy")["status"], "blocked");
    assert_eq!(feature(&report, "config.privacy")["adapterSupported"], false);
    // Every problem names what to do.
    for problem in report["blocking"].as_array().unwrap() {
        assert!(!problem["fix"].as_str().unwrap().is_empty(), "{problem}");
    }
    // `serve` stops with one of these codes: the pre-flight and the start use one table.
    let refusal = fx.serve_refusal(&definition, &config).await.expect("serve refuses this configuration");
    let code = refusal["code"].as_str().unwrap();
    assert!(found.iter().any(|c| c == code), "serve said {code}, the pre-flight said {found:?}");
    if cfg!(feature = "mysql") {
        assert_eq!(code, "PRIVACY_UNSUPPORTED");
    } else {
        assert_eq!(code, "DB_ADAPTER_FEATURE_DISABLED");
    }
    // The same configuration on PostgreSQL has no credentials section to refuse, and privacy is a PostgreSQL feature.
    let pg = fx.config("pg.json", json!({"privacy": {"consent": {"purposes": {"marketing": {"versions": ["v1"]}}}}, "credentials": {"signing_key_file": "k.pem", "issuer": "x", "audience": "y"}}));
    let (_, report) = fx.preflight(&definition, &["--config", pg.to_str().unwrap()]);
    assert!(!codes(&report).contains(&"PRIVACY_UNSUPPORTED".to_owned()), "{report}");
}

/// The built-in account provider is a PostgreSQL feature. A MySQL-shaped deployment keeps its own `credentials` section, and the new key is
/// refused there with its own code instead of being read as that section.
#[tokio::test]
async fn the_built_in_account_provider_is_refused_on_mysql_and_accepted_on_postgres() {
    let fx = Fixture::new();
    let definition = fx.definition("app.aip", PLAIN);
    std::fs::write(
        fx.path("mapping.json"),
        json!({"schema":"business","tables":{"Item":{"table":"item","columns":{"id":"id","name":"name"}}}}).to_string(),
    )
    .unwrap();
    let accounts = json!({"actor": "Item", "signing_key_file": "k.pem", "kid": "k1"});
    let mysql = fx.config(
        "mysql-accounts.json",
        json!({"database_adapter": "mysql", "database_url_env": "AIP_PF_MYSQL", "external_mapping": "mapping.json", "accounts": accounts}),
    );
    let (code, report) = fx.preflight(&definition, &["--config", mysql.to_str().unwrap()]);
    assert_eq!(code, 1);
    assert!(codes(&report).contains(&"ACCOUNTS_UNSUPPORTED".to_owned()), "{report}");
    assert_eq!(feature(&report, "config.accounts")["adapterSupported"], false);
    let pg = fx.config("pg-accounts.json", json!({"accounts": accounts}));
    let (_, report) = fx.preflight(&definition, &["--config", pg.to_str().unwrap()]);
    assert!(!codes(&report).contains(&"ACCOUNTS_UNSUPPORTED".to_owned()), "{report}");
    assert_eq!(feature(&report, "config.accounts")["adapterSupported"], true, "{report}");
    // The effective-config projection names the new section's defaults and never a path or a key.
    assert_eq!(report["effectiveConfig"]["fields"]["accounts.signup"]["value"], "closed", "{report}");
}

/// D-8b: `workers.integrations[].retry` is a PostgreSQL feature. MySQL refuses it with its own code instead of starting with the key
/// silently ignored, and a status outside the documented set is refused by the preflight and by `serve` with the same code.
#[tokio::test]
async fn integration_status_retry_is_refused_on_mysql_and_bad_statuses_by_preflight_and_serve_alike() {
    let fx = Fixture::new();
    let definition = fx.definition("http.aip", HTTP_JOB);
    std::fs::write(fx.path("mapping.json"), json!({"schema":"business","tables":{"Item":{"table":"item","columns":{"id":"id"}}}}).to_string())
        .unwrap();
    let workers = |retry: Value| {
        let mut integration = json!({"name":"billing","url":"http://127.0.0.1:9/charge","method":"POST","timeout_ms":1000,
            "max_request_bytes":1024,"max_response_bytes":1024,"allow_loopback":true});
        if !retry.is_null() {
            integration["retry"] = retry;
        }
        json!({"directory":"extensions","language":"node","integrations":[integration]})
    };
    let retry = json!({"statuses":[429,503],"honor_retry_after":true});

    let mysql = fx.config(
        "mysql-retry.json",
        json!({"database_adapter":"mysql","database_url_env":"AIP_PF_MYSQL","external_mapping":"mapping.json","workers":workers(retry.clone())}),
    );
    let (code, report) = fx.preflight(&definition, &["--config", mysql.to_str().unwrap()]);
    assert_eq!(code, 1, "{report}");
    assert!(codes(&report).contains(&"INTEGRATION_RETRY_UNSUPPORTED".to_owned()), "{report}");
    assert_eq!(feature(&report, "config.integration_retry")["adapterSupported"], false, "{report}");
    // The same file without `retry` is not refused for it: nothing else about the file is the cause.
    let plain = fx.config(
        "mysql-plain.json",
        json!({"database_adapter":"mysql","database_url_env":"AIP_PF_MYSQL","external_mapping":"mapping.json","workers":workers(Value::Null)}),
    );
    let (_, report) = fx.preflight(&definition, &["--config", plain.to_str().unwrap()]);
    assert!(!codes(&report).contains(&"INTEGRATION_RETRY_UNSUPPORTED".to_owned()), "{report}");

    let pg = fx.config("pg-retry.json", json!({"workers":workers(retry)}));
    let (_, report) = fx.preflight(&definition, &["--config", pg.to_str().unwrap()]);
    assert!(!codes(&report).contains(&"INTEGRATION_RETRY_UNSUPPORTED".to_owned()), "{report}");
    assert!(!codes(&report).contains(&"INTEGRATION_CONFIG".to_owned()), "{report}");
    assert_eq!(feature(&report, "config.integration_retry")["adapterSupported"], true, "{report}");

    for bad in [
        json!({"statuses":[200]}),
        json!({"statuses":[429,429]}),
        json!({"statuses":[]}),
        json!({"statuses":[404]}),
        json!({"statuses":[408]}),
        json!({"statuses":[500]}),
        json!({"statuses":[502]}),
        json!({"statuses":[504]}),
    ] {
        let config = fx.config("pg-bad-retry.json", json!({"workers":workers(bad.clone())}));
        let (code, report) = fx.preflight(&definition, &["--config", config.to_str().unwrap()]);
        assert_eq!(code, 1, "{bad}: {report}");
        assert!(codes(&report).contains(&"INTEGRATION_CONFIG".to_owned()), "{bad}: {report}");
        let refusal = fx.serve_refusal(&definition, &config).await.expect("serve refuses the same file");
        assert_eq!(refusal["code"], "INTEGRATION_CONFIG", "{bad}: {refusal}");
        assert!(refusal["message"].as_str().unwrap().contains("retry.statuses"), "{bad}: {refusal}");
    }
}

/// The public CLI and both built adapters must use the same auth admission before opening a DB or JWKS.
#[tokio::test]
async fn auth_shape_preflight_matches_serve_without_provider_or_database_io() {
    let fx = Fixture::new();
    let definition = fx.definition("auth-shape.aip", PLAIN);
    std::fs::write(
        fx.path("mapping.json"),
        json!({"schema":"business","tables":{"Item":{"table":"item","columns":{"id":"id","name":"name"}}}}).to_string(),
    )
    .unwrap();
    let missing_db_env = format!("AIP_PF_MISSING_{}", uuid::Uuid::new_v4().simple());
    assert!(std::env::var_os(&missing_db_env).is_none());
    let valid_auth = json!({"issuer":"https://issuer.example", "audience":"aip-api", "jwks":{"kind":"file","path":"missing.json"}});
    let mut invalid = Vec::new();
    for (field, value) in [
        ("issuer", json!("http://redaction-marker.example")),
        ("audience", json!("")),
        ("jwks", json!({"kind":"file","path":""})),
        ("jwks", json!({"kind":"https","url":"http://redaction-marker.example/keys"})),
        ("provisioning", json!({"enabled":true,"actor_resource":"invalid actor"})),
    ] {
        let mut auth = valid_auth.clone();
        auth[field] = value;
        invalid.push(auth);
    }
    let adapters = if cfg!(feature = "mysql") { &["postgres", "mysql"][..] } else { &["postgres"][..] };
    for adapter in adapters {
        let base = |auth: Value| {
            let mut extra = json!({"database_adapter":adapter,"database_url_env":missing_db_env,"auth":auth});
            if *adapter == "mysql" {
                extra["external_mapping"] = json!("mapping.json");
            }
            extra
        };
        for auth in &invalid {
            let config = fx.config("auth-invalid.json", base(auth.clone()));
            let (code, report) = fx.preflight(&definition, &["--config", config.to_str().unwrap()]);
            assert_eq!(code, 1, "{report}");
            let problems = report["blocking"].as_array().unwrap();
            let matching: Vec<_> = problems.iter().filter(|p| p["code"] == "AUTH_CONFIG").collect();
            assert_eq!(matching.len(), 1, "{report}");
            let refusal = fx.serve_refusal(&definition, &config).await.expect("serve must reject an invalid auth shape");
            assert_eq!(refusal["code"], "AUTH_CONFIG", "{refusal}");
            assert_eq!(refusal["message"], matching[0]["message"], "preflight and serve share the diagnostic");
            assert!(!report.to_string().contains("redaction-marker"));
            assert!(!refusal.to_string().contains("redaction-marker"));
        }
        // A valid shape with an absent key file and DB may still be operationally blocked, but is not an auth shape error.
        let config = fx.config("auth-valid.json", base(valid_auth.clone()));
        let (_, report) = fx.preflight(&definition, &["--config", config.to_str().unwrap()]);
        assert!(!codes(&report).contains(&"AUTH_CONFIG".to_owned()), "{report}");
        let refusal = fx.serve_refusal(&definition, &config).await.expect("the DB is not configured");
        assert_ne!(refusal["code"], "AUTH_CONFIG", "{refusal}");
    }
}

/// AUTH-05: the settings of several issuers and route policies fail the same way, before any key file or database is touched.
#[tokio::test]
async fn idp_and_route_policy_settings_are_refused_by_preflight_and_serve_alike() {
    let fx = Fixture::new();
    let definition = fx.definition("idp-shape.aip", PLAIN);
    let missing_db_env = format!("AIP_PF_MISSING_{}", uuid::Uuid::new_v4().simple());
    let entry = |name: &str, issuer: &str| json!({"name": name, "issuer": issuer, "audience": "aip-staff", "jwks": {"kind": "file", "path": format!("{name}-keys.json")}});
    let auth = |extra: Value| {
        let mut auth = json!({"issuer": "https://issuer.example", "audience": "aip-api", "jwks": {"kind": "file", "path": "missing.json"}});
        for (key, value) in extra.as_object().unwrap() {
            auth[key] = value.clone();
        }
        auth
    };
    let invalid = [
        auth(json!({"issuers": [entry("staff", "https://issuer.example")]})),
        auth(json!({"issuers": [entry("staff", "https://a.example"), entry("staff", "https://b.example")]})),
        auth(json!({"issuers": [entry("default", "https://a.example")]})),
        auth(json!({"issuers": [entry("api_key", "https://a.example")]})),
        auth(json!({"issuers": [entry("Staff Realm", "https://a.example")]})),
        auth(json!({"issuers": [entry("staff", "http://redaction-marker.example")]})),
        auth(json!({"issuers": [{"name": "s", "issuer": "https://a.example", "audience": [], "jwks": {"kind": "file", "path": "x.json"}}]})),
        auth(
            json!({"issuers": [{"name": "s", "issuer": "https://a.example", "audience": "a", "jwks": {"kind": "file", "path": "x.json"}, "clock_skew_secs": 301}]}),
        ),
        auth(json!({"route_policies": [{"name": "p", "routes": ["nowhere"]}]})),
        auth(json!({"route_policies": [{"name": "p", "routes": ["read"], "credentials": ["unknown-issuer"]}]})),
        auth(json!({"route_policies": [{"name": "p", "routes": ["read"], "credentials": ["api_key"]}]})),
        auth(json!({"route_policies": [{"name": "p", "routes": ["read"], "anonymous": true}]})),
        auth(json!({"route_policies": [{"name": "p", "routes": ["read"]}, {"name": "p", "routes": ["write"]}]})),
        // Two issuers may not read one key set, and `actions` must name something the definition declares on a route that carries actions.
        auth(json!({"issuers": [{"name": "s", "issuer": "https://a.example", "audience": "a", "jwks": {"kind": "file", "path": "missing.json"}}]})),
        auth(
            json!({"issuers": [entry("one", "https://a.example"), {"name": "two", "issuer": "https://b.example", "audience": "a", "jwks": {"kind": "file", "path": "one-keys.json"}}]}),
        ),
        auth(json!({"route_policies": [{"name": "p", "routes": ["session"], "actions": ["Item"]}]})),
        auth(json!({"route_policies": [{"name": "p", "routes": ["read", "realtime"], "actions": ["Item"]}]})),
        auth(json!({"route_policies": [{"name": "p", "routes": ["read"], "actions": ["Itme"]}]})),
        auth(json!({"route_policies": [{"name": "p", "routes": ["write"], "actions": ["Item.archive"]}]})),
    ];
    for auth in &invalid {
        let config = fx.config("idp-invalid.json", json!({"database_url_env": missing_db_env, "auth": auth}));
        let (code, report) = fx.preflight(&definition, &["--config", config.to_str().unwrap()]);
        assert_eq!(code, 1, "{report}");
        let matching: Vec<_> = report["blocking"].as_array().unwrap().iter().filter(|p| p["code"] == "AUTH_CONFIG").collect();
        assert_eq!(matching.len(), 1, "{auth}: {report}");
        let refusal = fx.serve_refusal(&definition, &config).await.expect("serve must reject it");
        assert_eq!(refusal["code"], "AUTH_CONFIG", "{refusal}");
        assert_eq!(refusal["message"], matching[0]["message"], "preflight and serve share the diagnostic");
        assert!(!report.to_string().contains("redaction-marker") && !refusal.to_string().contains("redaction-marker"));
    }
    // A valid shape is not an auth shape error, and the effective configuration counts the new entries without copying their values.
    let valid = auth(json!({
        "issuers": [entry("staff", "https://staff.example")],
        "route_policies": [
            {"name": "ops", "routes": ["operation"], "credentials": ["default", "staff"]},
            {"name": "items", "routes": ["read"], "actions": ["Item"], "credentials": ["staff"]}
        ]
    }));
    let config = fx.config("idp-valid.json", json!({"database_url_env": missing_db_env, "auth": valid}));
    let (_, report) = fx.preflight(&definition, &["--config", config.to_str().unwrap()]);
    assert!(!codes(&report).contains(&"AUTH_CONFIG".to_owned()), "{report}");
    let fields = report["effectiveConfig"]["fields"].to_string();
    assert!(fields.contains("auth.issuers.count") && fields.contains("auth.route_policies.count"), "{fields}");
    assert!(!report.to_string().contains("https://staff.example"), "no issuer value is copied into the report");
}

#[tokio::test]
async fn what_the_server_only_notices_at_start_or_at_the_first_request_is_blocked_by_the_preflight() {
    let fx = Fixture::new();
    let job = fx.definition("job.aip", JOB);
    // 1. A durable job with no `workers`: the server starts and `/jobs/*` answers WIRE.NOT_AVAILABLE for the life of the process.
    let no_workers = fx.config("no-workers.json", json!({}));
    let init = fx.aip(&["service", "init", job.to_str().unwrap(), "--config", no_workers.to_str().unwrap()]);
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    let (code, report) = fx.preflight(&job, &["--config", no_workers.to_str().unwrap()]);
    assert_eq!(code, 1);
    assert!(codes(&report).contains(&"WORKERS_REQUIRED".to_owned()), "{report}");
    assert_eq!(feature(&report, "operation.job")["status"], "blocked");
    assert_eq!(feature(&report, "operation.job")["support"]["level"], "conditional");
    assert_eq!(feature(&report, "operation.job")["support"]["row"], 17);
    assert!(fx.aip(&["service", "check", job.to_str().unwrap()]).status.success(), "`check` cannot see this: it has no configuration");
    assert!(fx.serve_refusal(&job, &no_workers).await.is_none(), "the server starts although the job route can never work");
    // It starts, but says so once with the preflight's own code; a configuration that is fine says nothing.
    let warnings = fx.startup_warnings(&job, &no_workers).await;
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!((warnings[0]["code"].as_str(), warnings[0]["level"].as_str()), (Some("WORKERS_REQUIRED"), Some("warn")));
    assert!(warnings[0]["fix"].as_str().unwrap().contains("workers"), "{warnings:?}");

    // 2. The directory is there and the same definition passes the offline checks.
    let workers = fx.config("workers.json", json!({"workers": {"directory": "extensions", "language": "node"}}));
    let (code, report) = fx.preflight(&job, &["--config", workers.to_str().unwrap()]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(feature(&report, "operation.job")["status"], "ready");
    assert_eq!(feature(&report, "config.workers")["configured"], true);

    // 3. A missing worker directory and an unusable runtime are environment problems, found by the preflight.
    let missing = fx.config("missing.json", json!({"workers": {"directory": "nope", "language": "node"}}));
    let (_, report) = fx.preflight(&job, &["--config", missing.to_str().unwrap()]);
    assert!(codes(&report).contains(&"WORKERS_DIRECTORY_MISSING".to_owned()), "{report}");
    let no_runtime = fx.config(
        "no-runtime.json",
        json!({"workers": {"directory": "extensions", "language": "node", "runtime_executable": "/nonexistent/aip-node"}}),
    );
    let (code, report) = fx.preflight(&job, &["--config", no_runtime.to_str().unwrap(), "--live"]);
    assert_eq!(code, 1);
    assert!(codes(&report).contains(&"WORKER_LAUNCHER_UNAVAILABLE".to_owned()), "{report}");
    assert_eq!(report["live"]["workerLauncher"]["ok"], false);

    // 4. An HTTP grant with no integration of that name: the preflight names the grant before any request is made.
    let http = fx.definition("http.aip", HTTP_JOB);
    let (code, report) = fx.preflight(&http, &["--config", workers.to_str().unwrap()]);
    assert_eq!(code, 1);
    assert!(codes(&report).contains(&"INTEGRATION_NOT_CONFIGURED".to_owned()), "{report}");
    let message = report["blocking"][0]["message"].as_str().unwrap();
    assert!(message.contains("http.billing"), "{message}");

    // 5. A schedule for an operation that is not a job: `SERVER_CONFIG` at start and in the pre-flight.
    let bad_schedule = fx.config(
        "schedule.json",
        json!({"workers": {"directory": "extensions", "language": "node"}, "schedules": [{"name": "nightly", "operation": "missing", "cron": "0 3 * * *", "timezone": "UTC", "input": {}, "principal": "svc"}]}),
    );
    let (code, report) = fx.preflight(&job, &["--config", bad_schedule.to_str().unwrap()]);
    assert_eq!(code, 1, "{report}");
    assert!(codes(&report).contains(&"SERVER_CONFIG".to_owned()), "{report}");
    let refusal = fx.serve_refusal(&job, &bad_schedule).await.expect("serve refuses an unknown schedule operation");
    assert_eq!(refusal["code"], "SERVER_CONFIG", "{refusal}");

    // 6. FINAL-03: the server and the pre-flight ask one function, so the same typo gets the same words from both.
    let typo = fx.config(
        "file-policy.json",
        json!({"workers": {"directory": "extensions", "language": "node"},
               "file_policies": [{"bucket": "nobody-declares-this", "types": [{"media_type": "image/png", "extensions": ["png"]}]}]}),
    );
    let (code, report) = fx.preflight(&job, &["--config", typo.to_str().unwrap()]);
    assert_eq!(code, 1, "{report}");
    let reported = report["blocking"].as_array().unwrap().iter().find(|p| p["code"] == "SERVER_CONFIG").expect("SERVER_CONFIG is reported");
    std::fs::write(fx.path("extensions/notify.mjs"), "export function notify() { return {}; }\n").unwrap();
    let refusal = fx.serve_refusal(&job, &typo).await.expect("serve refuses a file policy for an undeclared bucket");
    assert_eq!(refusal["code"], "SERVER_CONFIG", "{refusal}");
    let said = reported["message"].as_str().unwrap().trim_start_matches("서버 시작 설정 검증 실패: ");
    assert!(said.contains("file policy bucket must be a declared `files` bucket"), "{reported}");
    assert!(refusal["message"].as_str().unwrap().contains(said), "serve: {refusal} preflight: {reported}");
}

/// A runtime that only answers `--version`, as `python3 --version` does. The worker would run `python3 -P`, which Python before 3.11 rejects.
/// It lives at `<name>/bin/python3` like a venv: Linux isolation mounts the runtime's root (two levels up), which must not be a broad
/// directory such as the temp dir itself.
#[cfg(unix)]
fn fake_python(fx: &Fixture, name: &str, banner: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(fx.path(&format!("{name}/bin"))).unwrap();
    let path = fx.path(&format!("{name}/bin/python3"));
    std::fs::write(&path, format!("#!/bin/sh\nprintf '{banner}\\n'\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// FINAL-18 decision 1: the Python worker needs python3 3.11 or newer (`python3 -P`). Both the pre-flight and the start must say that
/// and which version they found, instead of the first extension call failing with `Unknown option: -P`.
#[cfg(unix)]
#[tokio::test]
async fn a_python_worker_on_a_python_older_than_3_11_is_refused_with_its_cause_by_preflight_and_serve() {
    let fx = Fixture::new();
    let job = fx.definition("job.aip", JOB);
    std::fs::write(fx.path("extensions/notify.py"), "def run(ctx, input):\n    return {'length': 1}\n").unwrap();
    let old = fake_python(&fx, "python-3.9", "Python 3.9.6");
    let current = fake_python(&fx, "python-3.11", "Python 3.11.9");
    let config = |name: &str, runtime: &Path| {
        fx.config(name, json!({"workers": {"directory": "extensions", "language": "python", "runtime_executable": runtime.to_str().unwrap()}}))
    };
    let old_config = config("old.json", &old);
    let current_config = config("current.json", &current);
    let init = fx.aip(&["service", "init", job.to_str().unwrap(), "--config", old_config.to_str().unwrap()]);
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));

    // The pre-flight: a blocking environment problem with the usual launcher code, the cause in the message and the way out in `fix`.
    let (code, report) = fx.preflight(&job, &["--config", old_config.to_str().unwrap(), "--live"]);
    assert_eq!(code, 1, "{report}");
    let problem =
        report["blocking"].as_array().unwrap().iter().find(|p| p["code"] == "WORKER_LAUNCHER_UNAVAILABLE").expect("the launcher problem is reported");
    let message = problem["message"].as_str().unwrap();
    assert!(message.contains("Python 3.11") && message.contains("Python 3.9.6") && message.contains("python3 -P"), "{problem}");
    assert!(problem["fix"].as_str().unwrap().contains("3.11"), "the fix must name the version, not only 'install python3': {problem}");
    assert_eq!(report["live"]["workerLauncher"]["ok"], false, "{report}");

    // The server refuses to start for the same reason before it listens.
    let refusal = fx.serve_refusal(&job, &old_config).await.expect("serve refuses a Python worker runtime older than 3.11");
    assert_eq!(refusal["code"], "SERVER_CONFIG", "{refusal}");
    let said = refusal["message"].as_str().unwrap();
    assert!(said.contains("Python 3.11") && said.contains("Python 3.9.6"), "{refusal}");

    // Control: the same configuration with a 3.11 runtime passes the launcher probe in both.
    let (_, report) = fx.preflight(&job, &["--config", current_config.to_str().unwrap(), "--live"]);
    assert_eq!(report["live"]["workerLauncher"]["ok"], true, "{report}");
    assert!(!codes(&report).contains(&"WORKER_LAUNCHER_UNAVAILABLE".to_owned()), "{report}");
}

#[test]
fn a_configuration_that_does_not_load_is_a_problem_not_a_crash_and_never_echoes_a_value() {
    let fx = Fixture::new();
    let definition = fx.definition("app.aip", PLAIN);
    let config = fx.path("bad.json");
    std::fs::write(&config, json!({"schema": fx.schema, "auth": {"issuer": "i", "audience": "a", "jwks": {"kind": "file", "path": "jwks.json"}}, "unknown_key": "super-secret-value-123"}).to_string()).unwrap();
    let (code, report) = fx.preflight(&definition, &["--config", config.to_str().unwrap()]);
    assert_eq!(code, 1);
    assert!(codes(&report).contains(&"BAD_CONFIG".to_owned()), "{report}");
    assert!(!report.to_string().contains("super-secret-value-123"));
    // A broken definition is reported together with the rest instead of stopping at the first error.
    let broken = fx.definition("broken.aip", "resource {");
    let (code, report) = fx.preflight(&broken, &["--config", config.to_str().unwrap()]);
    assert_eq!(code, 1);
    let found = codes(&report);
    assert!(found.contains(&"DEF.INVALID_DEFINITION".to_owned()) && found.contains(&"BAD_CONFIG".to_owned()), "{found:?}");
    assert_eq!(report["definition"]["ok"], false);
    assert!(report["definition"]["error"]["diagnostics"].is_array());
}

#[tokio::test]
async fn live_checks_the_deployed_marker_and_shows_the_read_only_migration_plan() {
    let fx = Fixture::new();
    let v1 = fx.definition("v1.aip", PLAIN);
    let config = fx.config("service.json", json!({}));
    let cfg = config.to_str().unwrap();

    // Nothing deployed yet: the pre-flight says to run `init`, and the server would not start.
    let (code, report) = fx.preflight(&v1, &["--config", cfg, "--live"]);
    assert_eq!(code, 1, "{report}");
    let state = report["blocking"].as_array().unwrap().iter().find(|p| p["id"] == "migration.state").unwrap_or_else(|| panic!("{report}"));
    assert!(state["fix"].as_str().unwrap().contains("service init"), "{state}");
    assert!(fx.serve_refusal(&v1, &config).await.is_some());
    // Without --live nothing touched the database, so the offline report passes.
    let (code, _) = fx.preflight(&v1, &["--config", cfg]);
    assert_eq!(code, 0);

    let init = fx.aip(&["service", "init", v1.to_str().unwrap(), "--config", cfg]);
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    let (code, report) = fx.preflight(&v1, &["--config", cfg, "--live"]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["live"]["database"]["deployment"], "matches");
    assert!(fx.serve_refusal(&v1, &config).await.is_none(), "preflight said ok and the server starts");
    assert!(fx.startup_warnings(&v1, &config).await.is_empty(), "a configuration the preflight accepts starts without a warning");

    // A changed definition: the server would refuse with WIRE.SCHEMA_MISMATCH, the pre-flight shows the plan to apply.
    let v2 = fx.definition("v2.aip", "actor principal\nresource Item { fields { id: Id; name: Text; note: Text? } rows read when true }\n");
    let (code, report) = fx.preflight(&v2, &["--config", cfg, "--live"]);
    assert_eq!(code, 1, "{report}");
    assert_eq!(report["live"]["database"]["code"], "WIRE.SCHEMA_MISMATCH");
    let plan = &report["live"]["migrationPlan"];
    assert!(plan["steps"].as_u64().unwrap() >= 1 && plan["blocked"] == false, "{plan}");
    let refusal = fx.serve_refusal(&v2, &config).await.expect("the server refuses the changed definition");
    assert_eq!(refusal["code"], "WIRE.SCHEMA_MISMATCH", "the pre-flight reports the code serve uses: {refusal}");
    // The plan the pre-flight shows is the plan `migrate` prints, and applying it makes the pre-flight pass. The pre-flight changed nothing.
    let printed = fx.aip(&["service", "migrate", v2.to_str().unwrap(), "--config", cfg]);
    let printed: Value = serde_json::from_slice(&printed.stdout).unwrap();
    assert_eq!(printed["digest"], plan["digest"]);
    let applied = fx.aip(&["service", "migrate", v2.to_str().unwrap(), "--config", cfg, "--apply", plan["digest"].as_str().unwrap()]);
    assert!(applied.status.success(), "{}", String::from_utf8_lossy(&applied.stderr));
    let (code, report) = fx.preflight(&v2, &["--config", cfg, "--live"]);
    assert_eq!(code, 0, "{report}");

    // A change the migration library refuses (a new required field over existing rows) is `blocked` in the pre-flight, with its fix.
    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    db.batch_execute(&format!("INSERT INTO {}.item(id,name) VALUES (1,'a')", fx.schema)).await.unwrap();
    let v3 =
        fx.definition("v3.aip", "actor principal\nresource Item { fields { id: Id; name: Text; note: Text?; owner: Text } rows read when true }\n");
    let (code, report) = fx.preflight(&v3, &["--config", cfg, "--live"]);
    assert_eq!(code, 1, "{report}");
    assert_eq!(report["live"]["migrationPlan"]["blocked"], true, "{report}");
    let state = report["blocking"].as_array().unwrap().iter().find(|p| p["id"] == "migration.state").unwrap();
    assert!(state["fix"].as_str().unwrap().contains("steps"), "{state}");
    db.batch_execute(&format!("DROP SCHEMA {} CASCADE", fx.schema)).await.unwrap();
}

#[test]
fn the_report_never_contains_a_connection_string() {
    let fx = Fixture::new();
    let definition = fx.definition("app.aip", PLAIN);
    let config = fx.config("service.json", json!({}));
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_aip"))
        .args(["service", "preflight", definition.to_str().unwrap(), "--config", config.to_str().unwrap(), "--live"])
        .env("AIP_PF_DATABASE", "postgres://u:pw-secret-77@127.0.0.1:1/none")
        .current_dir(fx.dir.path())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("pw-secret-77") && !text.contains("127.0.0.1:1"), "{text}");
    assert_eq!(out.status.code(), Some(1));
}

/// FINAL-11: `default database` belongs to external adoption (MySQL here). The PostgreSQL managed `init` refuses it, and the pre-flight says
/// so for the definition alone, before any database exists, with the code `init` would give.
#[test]
fn a_database_default_is_refused_early_for_the_managed_postgres_path_only() {
    let fx = Fixture::new();
    let definition =
        fx.definition("default.aip", "actor principal\nresource Item { fields { id: Id; hits: Int(0..5) default database } rows read when true }\n");
    let (code, report) = fx.preflight(&definition, &["--adapter", "postgres"]);
    assert_eq!(code, 1, "{report}");
    assert!(codes(&report).contains(&"EXTERNAL_DEFAULT_REQUIRED".to_owned()), "{report}");
    let init = fx.aip(&["service", "init", definition.to_str().unwrap(), "--config", fx.config("service.json", json!({})).to_str().unwrap()]);
    let refusal: Value = serde_json::from_slice(&init.stderr).unwrap();
    assert_eq!(refusal["code"], "EXTERNAL_DEFAULT_REQUIRED", "init gives the code the pre-flight reported: {refusal}");
    let (_, report) = fx.preflight(&definition, &["--adapter", "mysql"]);
    assert!(!codes(&report).contains(&"EXTERNAL_DEFAULT_REQUIRED".to_owned()), "the MySQL adoption path accepts it: {report}");
}

/// FINAL-08: an integer range added over existing rows is not checked by `migrate`; `--live` counts the rows outside it (read only) and warns.
#[tokio::test]
async fn live_warns_about_existing_rows_outside_a_new_integer_range() {
    let fx = Fixture::new();
    let v1 = fx.definition("v1.aip", "actor principal\nresource Item { fields { id: Id; qty: Int } rows read when true }\n");
    let config = fx.config("service.json", json!({}));
    let cfg = config.to_str().unwrap();
    assert!(fx.aip(&["service", "init", v1.to_str().unwrap(), "--config", cfg]).status.success());
    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    db.batch_execute(&format!("INSERT INTO {}.item(id,qty) VALUES (1,5),(2,-3),(3,40)", fx.schema)).await.unwrap();
    let v2 = fx.definition("v2.aip", "actor principal\nresource Item { fields { id: Id; qty: Int(0..10) } rows read when true }\n");
    let (code, report) = fx.preflight(&v2, &["--config", cfg, "--live"]);
    // The pending migration is the normal state before a deployment, so it blocks; the range finding is a warning next to it.
    assert_eq!(code, 1, "{report}");
    let range = &report["live"]["rangeCheck"];
    assert_eq!(range, &json!([{"resource": "Item", "field": "qty", "range": [0, 10], "outOfRange": 2}]), "{report}");
    let warning = report["warnings"].as_array().unwrap().iter().find(|w| w["code"] == "RANGE_EXISTING_ROWS").unwrap_or_else(|| panic!("{report}"));
    assert!(warning["message"].as_str().unwrap().contains("2"), "{warning}");
    // Without a changed range there is nothing to count.
    let (_, same) = fx.preflight(&v1, &["--config", cfg, "--live"]);
    assert!(same["live"].get("rangeCheck").is_none(), "{same}");
    db.batch_execute(&format!("DROP SCHEMA {} CASCADE", fx.schema)).await.unwrap();
}

const EXTENSION_DEF: &str = r#"actor principal
resource Item {
  fields { id: Id; name: Text }
  rows read when true
  expose read { select id, name; sort id; budget { rows 10; depth 1; deadline 1s; cost 100 } }
  extension read peek {
    input { id: Item.Id }
    output { ok: Bool }
    access read.Item
    effect none
    deadline 3s
    implementation "peek.run"
  }
}
"#;

/// FINAL-16: an extension whose source calls `ctx.data.read` for a resource its `access` does not list is found before the first request.
#[test]
fn a_literal_ctx_call_that_access_does_not_allow_is_a_preflight_warning_and_nothing_else_is() {
    let fx = Fixture::new();
    let definition = fx.definition("ext.aip", EXTENSION_DEF);
    let config = fx.config("workers.json", json!({"workers": {"directory": "extensions", "language": "node"}}));
    let module = fx.path("extensions/peek.mjs");
    let warning_codes = |report: &Value| -> Vec<String> {
        report["warnings"].as_array().unwrap().iter().filter_map(|w| w["code"].as_str().map(str::to_owned)).collect()
    };

    // Declared read, a dynamic name and a call in a comment: nothing to say.
    std::fs::write(
        &module,
        "// ctx.data.read({ read: 'Elsewhere' })\nexport async function run(input, ctx) {\n  const name = input.name;\n  await ctx.data.read({ read: name });\n  await ctx.data.read({ read: 'Item', select: ['id'] });\n  return { ok: true };\n}\n",
    )
    .unwrap();
    let (code, report) = fx.preflight(&definition, &["--config", config.to_str().unwrap()]);
    assert_eq!(code, 0, "{report}");
    assert!(!warning_codes(&report).contains(&"EXTENSION_ACCESS_UNDECLARED".to_owned()), "{report}");

    // An undeclared literal read is a warning (advice), not a blocking problem.
    std::fs::write(
        &module,
        "export async function run(input, ctx) {\n  await ctx.data.read({ read: 'Clock', select: ['id'] });\n  return { ok: true };\n}\n",
    )
    .unwrap();
    let (code, report) = fx.preflight(&definition, &["--config", config.to_str().unwrap()]);
    assert_eq!(code, 0, "advice does not block: {report}");
    let warning =
        report["warnings"].as_array().unwrap().iter().find(|w| w["code"] == "EXTENSION_ACCESS_UNDECLARED").unwrap_or_else(|| panic!("{report}"));
    assert!(warning["message"].as_str().unwrap().contains("read.Clock"), "{warning}");
    assert_eq!(warning["anchor"], "extension:Item.peek");
}

/// FLOW-02: a definition that writes `compensate` is a PostgreSQL feature. The catalog refuses it on MySQL before anything starts,
/// and a definition that does not write it is not affected (a workflow itself runs on both adapters).
#[test]
fn a_definition_that_declares_compensation_is_refused_for_mysql_by_the_feature_registry() {
    let fx = Fixture::new();
    let base = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../spikes/spike-v6-transport/tests/fixtures/workflow-saga-base.aip"));
    let with = "with { orderId: input.orderId }";
    let saga = base.replace(
        &format!("step reserve {{ operation reserveStock; {with} }}"),
        &format!("step reserve {{ operation reserveStock; {with}; compensate releaseStock {with} }}"),
    );
    assert_ne!(saga, base);
    let plain = fx.definition("plain.aip", base);
    let saga = fx.definition("saga.aip", &saga);

    let (code, report) = fx.preflight(&saga, &["--adapter", "mysql"]);
    assert_eq!(code, 1, "{report}");
    assert!(codes(&report).contains(&"FEATURE_ADAPTER_UNSUPPORTED".to_owned()), "{report}");
    let entry = feature(&report, "operation.workflow.compensate");
    assert_eq!((entry["status"].as_str(), entry["adapterSupported"].as_bool()), (Some("blocked"), Some(false)), "{entry}");
    assert_eq!(entry["adapters"], json!(["postgres"]), "the adapter list is the public feature registry's");
    assert_eq!(report["adapters"]["mysql"]["definitionSupported"], false);

    let (code, report) = fx.preflight(&saga, &[]);
    assert_eq!(code, 0, "the same definition is fine on PostgreSQL: {report}");
    assert_eq!(report["adapters"]["postgres"]["definitionSupported"], true);
    assert_eq!(feature(&report, "operation.workflow.compensate")["support"]["row"], 17);

    // Without the declaration the feature is not in use and the workflow is judged as before.
    let (_, report) = fx.preflight(&plain, &["--adapter", "mysql"]);
    assert!(report["features"].as_array().unwrap().iter().all(|f| f["id"] != "operation.workflow.compensate"), "{report}");
    assert!(!codes(&report).contains(&"FEATURE_ADAPTER_UNSUPPORTED".to_owned()), "{report}");
}
