#![allow(clippy::unwrap_used, clippy::expect_used)]
//! SEC-11: operator maintenance writes (the backfill commands) leave `via = 'operator'` rows in the business audit, in the same
//! transaction as the write, under the operator's name and the command's trace id; a deployment whose audit table cannot take the row
//! is not touched.
use serde_json::{Value, json};
use std::process::Command;

const DB: &str = aip_test_support::test_database_url!();
const TRACE: &str = "4bf92f3577b34da6a3ce929d0e0e4a01";

struct Cleanup(Vec<String>);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let q: String = self.0.iter().map(|s| format!("DROP SCHEMA IF EXISTS {s} CASCADE;")).collect();
        let _ = Command::new("psql").args(["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", DB, "-c", &q]).output();
    }
}

fn run(args: &[&str], expect_success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_aip"))
        .arg("service")
        .args(args)
        .env("AIP_OPAUDIT_RUNTIME", DB)
        .env("AIP_OPAUDIT_MIGRATION", DB)
        .env("AIP_OPERATOR", "ops-alice")
        .env("TRACEPARENT", format!("00-{TRACE}-00f067aa0ba902b7-01"))
        .output()
        .unwrap();
    assert_eq!(output.status.success(), expect_success, "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(if expect_success { &output.stdout } else { &output.stderr }).unwrap()
}

fn psql(sql: &str) -> String {
    let out = Command::new("psql").args(["-X", "-qAt", "-v", "ON_ERROR_STOP=1", "-d", DB, "-c", sql]).output().unwrap();
    assert!(out.status.success(), "{sql}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn infra(schema: &str) -> String {
    // The same derivation as `aip_execution::infrastructure_schema`: a fixed-length hash of the deployment schema name.
    format!("aip_infra_{}", psql(&format!("SELECT substr(encode(sha256('{schema}'::bytea), 'hex'), 1, 52)")))
}

struct Fixture {
    schema: String,
    file: String,
    config: String,
    _dir: tempfile::TempDir,
}

fn fixture(tag: &str) -> Fixture {
    let schema = format!("aip_opaud_{tag}_{}", std::process::id());
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("fixture.aip");
    std::fs::write(&file, "actor Member\nresource Member { fields { id: Id; score: Int? } rows read when id = actor expose read { select id,score; budget { rows 20; depth 1; deadline 1s; cost 100 } } }").unwrap();
    let config = dir.path().join("service.json");
    std::fs::write(
        &config,
        json!({"schema":schema,"database_url_env":"AIP_OPAUDIT_RUNTIME","migrate_database_url_env":"AIP_OPAUDIT_MIGRATION","auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}}).to_string(),
    )
    .unwrap();
    let (file, config) = (file.to_str().unwrap().to_string(), config.to_str().unwrap().to_string());
    run(&["init", &file, "--config", &config], true);
    psql(&format!("INSERT INTO {schema}.member(id,score) VALUES (1,NULL),(2,NULL),(3,99)"));
    Fixture { schema, file, config, _dir: dir }
}

fn backfill_args<'a>(f: &'a Fixture, verb: &'a str, apply: Option<&'a str>) -> Vec<&'a str> {
    let mut args = vec![verb, &f.file, "--config", &f.config];
    if verb != "backfill-step" {
        args.extend(["--resource", "Member", "--field", "score", "--value", "-7", "--max-rows", "1"]);
    }
    if let Some(apply) = apply {
        args.extend(["--apply", apply]);
    }
    args
}

#[test]
fn a_backfill_leaves_operator_audit_rows_with_the_command_trace_and_commits_them_with_the_chunk() {
    let f = fixture("ok");
    let progress = std::cell::RefCell::new(None::<String>);
    let _cleanup = Cleanup(vec![f.schema.clone(), infra(&f.schema)]);
    // The audit table is installed by `provision` (a running server installs it too).
    run(&["provision", "--config", &f.config], true);
    let review = run(&backfill_args(&f, "backfill-plan", None), true);
    *progress.borrow_mut() = review["descriptor"]["progressSchema"].as_str().map(str::to_string);
    let _progress = Cleanup(progress.borrow().iter().cloned().collect());
    let provision_digest = review["digest"].as_str().unwrap().to_string();
    run(&backfill_args(&f, "backfill-start", Some(&provision_digest)), true);
    let execution = run(&backfill_args(&f, "backfill-plan", None), true);
    let digest = execution["digest"].as_str().unwrap().to_string();
    run(&backfill_args(&f, "backfill-start", Some(&digest)), true);
    // A second start of the same approved plan changes nothing and records nothing.
    assert_eq!(run(&backfill_args(&f, "backfill-start", Some(&digest)), true)["alreadyStarted"], true);
    let step = |key: &str| {
        let mut args = backfill_args(&f, "backfill-step", Some(&digest));
        args.extend(["--step-key", key]);
        run(&args, true)
    };
    let first = step("s1");
    assert_eq!(first["updatedRows"], 1);
    assert_eq!(step("s1"), first, "a replay answers from the receipt");
    step("s2");

    let audit = infra(&f.schema);
    let rows = psql(&format!(
        "SELECT string_agg(transition || '|' || resource || '|' || coalesce(request_key,'-') || '|' || via || '|' || coalesce(actor_id::text,'-') || '|' || operator || '|' || trace_id || '|' || coalesce(target_id::text,'-'), E'\\n' ORDER BY id) FROM {audit}.aip_audit"
    ));
    let expected = [
        format!("$backfill.provision|Member|{provision_digest}|operator|-|ops-alice|{TRACE}|-"),
        format!("$backfill.start|Member|{digest}|operator|-|ops-alice|{TRACE}|-"),
        format!("$backfill.step|Member|s1|operator|-|ops-alice|{TRACE}|-"),
        format!("$backfill.step|Member|s2|operator|-|ops-alice|{TRACE}|-"),
    ]
    .join("\n");
    assert_eq!(rows, expected, "provision, start and each committed step once; the replay and the repeated start add nothing");
    assert_eq!(
        psql(&format!("SELECT after->>'updatedRows' || '/' || (after->>'totalUpdatedRows') FROM {audit}.aip_audit WHERE request_key = 's2'")),
        "1/2"
    );
    assert_eq!(psql(&format!("SELECT (after->>'dbRole') IS NOT NULL FROM {audit}.aip_audit WHERE request_key = 's1'")), "t");

    // The operator listing finds them by trace id and by via, and shows no actor.
    let listed = run(&["audit", "--config", &f.config, "list", "--via", "operator", "--trace-id", TRACE], true);
    assert_eq!(listed["audit"].as_array().unwrap().len(), 4, "{listed}");
    assert_eq!(listed["audit"][0]["operator"], "ops-alice");
    assert_eq!(listed["audit"][0]["traceId"], TRACE);
    assert_eq!(listed["audit"][0]["actorId"], Value::Null);
    assert_eq!(listed["audit"][0]["targetId"], Value::Null);
    let none = run(&["audit", "--config", &f.config, "list", "--trace-id", &"b".repeat(32)], true);
    assert_eq!(none["audit"].as_array().unwrap().len(), 0);
    assert_eq!(run(&["audit", "--config", &f.config, "list", "--trace-id", "NOT-A-TRACE"], false)["code"], "BAD_AUDIT_QUERY");
    // Audit rows stay append-only for the operator's own role.
    let edit =
        Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("UPDATE {audit}.aip_audit SET operator = 'someone-else'")]).output().unwrap();
    assert!(!edit.status.success());
}

#[test]
fn an_audit_table_that_cannot_take_the_operator_row_refuses_the_backfill_and_nothing_is_started() {
    let f = fixture("old");
    let _cleanup = Cleanup(vec![f.schema.clone(), infra(&f.schema)]);
    // An audit table of an earlier release: it exists, but has neither trace_id nor operator.
    let audit = infra(&f.schema);
    psql(&format!(
        "CREATE SCHEMA {audit}; CREATE TABLE {audit}.aip_audit(id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, recorded_at timestamptz NOT NULL DEFAULT now(), \
         actor_id bigint, via text NOT NULL, request_key text, resource text NOT NULL, transition text NOT NULL, target_id bigint NOT NULL, before jsonb NOT NULL, after jsonb NOT NULL)"
    ));
    let review = run(&backfill_args(&f, "backfill-plan", None), true);
    let progress = review["descriptor"]["progressSchema"].as_str().unwrap().to_string();
    let _progress = Cleanup(vec![progress.clone()]);
    let refused = run(&backfill_args(&f, "backfill-start", Some(review["digest"].as_str().unwrap())), false);
    assert_eq!(refused["code"], "AUDIT_FAILED", "{refused}");
    // The provisioning transaction rolled back with the refused audit row: no progress schema, so no job can exist.
    assert_eq!(psql(&format!("SELECT count(*) FROM pg_namespace WHERE nspname = '{progress}'")), "0");
    assert_eq!(psql(&format!("SELECT count(*) FROM {audit}.aip_audit")), "0");
}
