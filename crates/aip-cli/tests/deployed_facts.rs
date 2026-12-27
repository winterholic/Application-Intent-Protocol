//! FINAL-03: the deployment's recorded facts are read through one checked door.
//!
//! Operator commands (`principal`, `jobs`, `tenancy`, ...) used to read `aip_migrate_meta.facts` raw and index into it. A marker whose
//! facts are not what the checker produced (hand edited, restored from another tool, cut off) was not noticed: each command went on with
//! defaults (`actorMode` absent means "not a principal deployment", an unknown resource means "bigint ids", a recomputed digest
//! means "another deployment") and blamed something unrelated: a missing actor row, a job from another deployment, an
//! unconfigured section. They now say the marker is invalid, before they act on it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::{Value, json};
use std::process::Output;

const DB: &str = aip_test_support::test_database_url!();
const JWK_N: &str = "zWFbBzX6qVeTzan95UYt2uj-X1BupFf744PgdOt-BEzi8oFVaSXfGo85EIONx4NpAGT2frBevkJOo5zU9Jdt96UDIfrvJBGA3lgixkXXWVYp_CYtM6AugPGijkqe6j754azOZwf6ggVcHEKHiz9aHZ_nw4qWQzN5X1o1AsQrRg1a6luiz4FCA-GnKRCaWiE1ZtXQJxGQNbUahZXNQnkqXJqUvKFTpEoZPmfM4hjDPBDBTx8MaXcjAZrDXd8BDkDEfMqNVxQorq3v3IkETXntGRLVj66bDN2IL4o8IRo0M6Zrzz7sNavAgBzmnWiE2CJ-53ErqBA7yU9Y8g_0EeZiRw";
const DEFINITION: &str = "actor principal\nresource Item { fields { id: Id; name: Text } rows read when true }\n";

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
        std::fs::write(dir.path().join("app.aip"), DEFINITION).unwrap();
        let schema = format!("aip_df_{}", uuid::Uuid::new_v4().simple());
        std::fs::write(
            dir.path().join("service.json"),
            json!({
                "schema": schema, "database_url_env": "AIP_DF_DATABASE", "listen": "127.0.0.1:0", "rate_limit": null,
                "auth": {"issuer": "https://issuer.example", "audience": "aip-api", "jwks": {"kind": "file", "path": "jwks.json"}},
            })
            .to_string(),
        )
        .unwrap();
        Self { dir, schema }
    }

    fn aip(&self, args: &[&str]) -> Output {
        std::process::Command::new(env!("CARGO_BIN_EXE_aip")).args(args).env("AIP_DF_DATABASE", DB).current_dir(self.dir.path()).output().unwrap()
    }

    /// `aip service <command> --config service.json <action...>` and its JSON answer (stdout on success, stderr on failure).
    fn service(&self, args: &[&str]) -> (bool, Value) {
        let mut full = vec!["service", args[0], "--config", "service.json"];
        full.extend_from_slice(&args[1..]);
        let out = self.aip(&full);
        let text = if out.status.success() { &out.stdout } else { &out.stderr };
        (out.status.success(), serde_json::from_slice(text).unwrap_or_else(|_| panic!("not JSON: {}", String::from_utf8_lossy(text))))
    }

    fn init(&self) {
        let out = self.aip(&["service", "init", "app.aip", "--config", "service.json"]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    async fn marker(&self, facts: Option<&Value>) -> Value {
        let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
        let schema = &self.schema;
        if let Some(facts) = facts {
            let digest = spike_v1_fixture::digest(facts);
            db.execute(&format!("UPDATE {schema}.aip_migrate_meta SET facts=$1, facts_digest=$2"), &[facts, &digest]).await.unwrap();
        }
        db.query_one(&format!("SELECT facts FROM {schema}.aip_migrate_meta"), &[]).await.unwrap().get(0)
    }

    /// The facts keep their recorded digest but are no longer what produced it.
    async fn tamper_without_updating_the_digest(&self) {
        let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
        let schema = &self.schema;
        db.execute(&format!("UPDATE {schema}.aip_migrate_meta SET facts = facts || '{{\"actor\":\"Someone\"}}'::jsonb"), &[]).await.unwrap();
    }

    async fn drop_schema(&self) {
        let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
        db.batch_execute(&format!("DROP SCHEMA IF EXISTS {0} CASCADE; DROP SCHEMA IF EXISTS {0}_aip CASCADE", self.schema)).await.ok();
    }
}

/// Every command that reads the marker, with the answer it gave before the check existed for a marker it could not use.
fn commands() -> Vec<(&'static str, Vec<&'static str>)> {
    vec![
        ("principal bind", vec!["principal", "bind", "--subject", "sx", "--actor", "43"]),
        ("jobs list", vec!["jobs", "list"]),
        ("tenancy status", vec!["tenancy", "status"]),
    ]
}

fn invalid(answer: &Value) -> bool {
    answer["reason"] == "DEPLOYMENT_FACTS_INVALID"
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_marker_the_checker_did_not_produce_is_named_before_any_command_acts_on_it() {
    let fixture = Fixture::new();
    fixture.init();
    let healthy = fixture.marker(None).await;
    assert_eq!(healthy["actorMode"], "principal", "the fixture deploys a principal actor: {healthy}");

    // Control: a healthy marker keeps the answers every command always gave.
    let (ok, bound) = fixture.service(&["principal", "bind", "--subject", "s1", "--actor", "42"]);
    assert!(ok, "{bound}");
    assert_eq!(bound["affected"], 1);
    let (ok, jobs) = fixture.service(&["jobs", "list"]);
    assert!(!ok);
    assert_eq!(jobs["code"], "JOBS_UNAVAILABLE", "{jobs}");
    assert!(!invalid(&jobs));

    // Facts of the wrong shape with a matching digest: nothing in the marker contradicts itself, so only the shape check can tell.
    for (label, facts) in
        [("empty object", json!({})), ("null", Value::Null), ("array", json!([])), ("resources not an object", json!({"resources": []}))]
    {
        fixture.marker(Some(&facts)).await;
        for (name, args) in commands() {
            let (ok, answer) = fixture.service(&args);
            assert!(!ok, "{name} with {label}: {answer}");
            assert!(invalid(&answer), "{name} with {label} must say the marker is invalid, it said: {answer}");
        }
    }

    // Right shape, but not the facts the recorded digest belongs to.
    fixture.marker(Some(&healthy)).await;
    fixture.tamper_without_updating_the_digest().await;
    for (name, args) in commands() {
        let (ok, answer) = fixture.service(&args);
        assert!(!ok, "{name}: {answer}");
        assert!(invalid(&answer), "{name} with a digest mismatch must say the marker is invalid, it said: {answer}");
        assert!(answer["message"].as_str().unwrap().contains("digest"), "{answer}");
    }

    // Restored: the commands work again, so the check refused the marker and nothing else.
    fixture.marker(Some(&healthy)).await;
    let (ok, jobs) = fixture.service(&["jobs", "list"]);
    assert!(!ok && !invalid(&jobs), "{jobs}");
    fixture.drop_schema().await;
}
