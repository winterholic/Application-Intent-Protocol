//! FINAL-08: the migration and version-coexistence scenarios on the official CLI, a real PostgreSQL and real server processes.
//!
//! The library level (`crates/aip-migrate/tests`) already pins the plan classes, the journal, the lock and the backfill chunks. These tests
//! pin what an operator sees: the CLI plan and its refusal codes over existing rows, a change that fails halfway, a repeated approval after a
//! lost answer, an old server and an old SDK around a migration, and the backup-restore rollback. The scope they pin is written down in
//! `plan-docs/final-1.0/evidence/FINAL-08-migration.md`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command as AsyncCommand,
};

const DB: &str = aip_test_support::test_database_url!();

/// `select` carries the fields a client sees, so adding one to it changes the contract fingerprint.
fn definition(fields: &str, select: &str, extra: &str) -> String {
    format!(
        "actor principal\nresource Item {{ fields {{ {fields} }} {extra} rows read when true expose read {{ select {select}; sort id; budget {{ rows 20; depth 1; deadline 2s; cost 100 }} }} }}\n"
    )
}

struct Fixture {
    dir: tempfile::TempDir,
    schema: String,
    rsa: RsaPrivateKey,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema)]).output();
    }
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let rsa = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
        let public = rsa.to_public_key();
        std::fs::write(
            dir.path().join("jwks.json"),
            json!({"keys":[{"kty":"RSA","kid":"k","alg":"RS256","use":"sig","n":URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()),"e":URL_SAFE_NO_PAD.encode(public.e().to_bytes_be())}]}).to_string(),
        )
        .unwrap();
        let schema = format!("aip_ms_{}", uuid::Uuid::new_v4().simple());
        std::fs::write(
            dir.path().join("service.json"),
            json!({
                "schema": schema, "database_url_env": "AIP_MS_DATABASE", "listen": "127.0.0.1:0", "rate_limit": null,
                "auth": {"issuer": "https://issuer.example", "audience": "aip-api", "jwks": {"kind": "file", "path": "jwks.json"}},
            })
            .to_string(),
        )
        .unwrap();
        Self { dir, schema, rsa }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        std::fs::write(self.path(name), text).unwrap();
        self.path(name)
    }

    fn config(&self) -> PathBuf {
        self.path("service.json")
    }

    /// Runs `aip service <args> --config service.json`; the error side is the JSON on stderr.
    fn cli(&self, args: &[&str]) -> Result<Value, Value> {
        let mut command = Command::new(env!("CARGO_BIN_EXE_aip"));
        command.arg("service");
        if args.first() == Some(&"principal") {
            command.arg("principal").arg("--config").arg(self.config()).args(&args[1..]);
        } else {
            command.args(args).arg("--config").arg(self.config());
        }
        let out = command.env("AIP_MS_DATABASE", DB).current_dir(self.dir.path()).output().unwrap();
        if out.status.success() {
            Ok(serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("stdout: {}", String::from_utf8_lossy(&out.stdout))))
        } else {
            Err(serde_json::from_slice(&out.stderr).unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&out.stderr)})))
        }
    }

    /// The reviewed plan of `file`, then its apply with the digest the plan printed.
    fn plan(&self, file: &Path, migration: Option<&Path>) -> Value {
        let mut args = vec!["migrate", file.to_str().unwrap()];
        if let Some(m) = migration {
            args.extend(["--migration", m.to_str().unwrap()]);
        }
        self.cli(&args).expect("plan")
    }

    fn apply(&self, file: &Path, migration: Option<&Path>, digest: &str) -> Result<Value, Value> {
        let mut args = vec!["migrate", file.to_str().unwrap()];
        if let Some(m) = migration {
            args.extend(["--migration", m.to_str().unwrap()]);
        }
        args.extend(["--apply", digest]);
        self.cli(&args)
    }

    fn preflight(&self, file: &Path) -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_aip"))
            .args(["service", "preflight", file.to_str().unwrap(), "--live", "--config"])
            .arg(self.config())
            .env("AIP_MS_DATABASE", DB)
            .current_dir(self.dir.path())
            .output()
            .unwrap();
        serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)))
    }

    async fn sql(&self, statement: &str) {
        let db = aip_read::connect_owned_with_url(DB).await.unwrap();
        db.batch_execute(&format!("SET search_path TO {}; {statement}", self.schema)).await.unwrap();
    }

    async fn rows(&self, statement: &str) -> Vec<Vec<Option<String>>> {
        let db = aip_read::connect_owned_with_url(DB).await.unwrap();
        db.batch_execute(&format!("SET search_path TO {}", self.schema)).await.unwrap();
        let rows = db.query(statement, &[]).await.unwrap();
        rows.iter().map(|row| (0..row.len()).map(|i| row.try_get::<_, Option<String>>(i).unwrap()).collect()).collect()
    }

    async fn journal(&self) -> i64 {
        self.rows("SELECT count(*)::text FROM aip_migrate_journal").await[0][0].as_ref().unwrap().parse().unwrap()
    }

    /// The backup an operator takes before a change: a plain-SQL dump of the AIP schema.
    fn backup(&self, name: &str) -> PathBuf {
        let file = self.path(name);
        let out = Command::new("pg_dump").args(["-d", DB, "-n", &self.schema, "-f", file.to_str().unwrap()]).output().unwrap();
        assert!(out.status.success(), "pg_dump: {}", String::from_utf8_lossy(&out.stderr));
        file
    }

    /// The documented rollback: the schema is dropped and the backup is loaded into an empty database state.
    fn restore(&self, dump: &Path) {
        let drop = Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA {} CASCADE", self.schema)]).output().unwrap();
        assert!(drop.status.success(), "{}", String::from_utf8_lossy(&drop.stderr));
        let load = Command::new("psql").args(["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", DB, "-f", dump.to_str().unwrap()]).output().unwrap();
        assert!(load.status.success(), "restore: {}", String::from_utf8_lossy(&load.stderr));
    }

    fn token(&self, subject: &str) -> String {
        let mut header = Header::new(Algorithm::RS256);
        header.typ = Some("at+jwt".into());
        header.kid = Some("k".into());
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let der = self.rsa.to_pkcs1_der().unwrap();
        encode(
            &header,
            &json!({"iss":"https://issuer.example","aud":"aip-api","sub":subject,"iat":now,"nbf":now,"exp":now+300}),
            &EncodingKey::from_rsa_der(der.as_bytes()),
        )
        .unwrap()
    }

    async fn serve(&self, file: &Path) -> Result<Server, Value> {
        let mut child = AsyncCommand::new(env!("CARGO_BIN_EXE_aip"))
            .args(["service", "serve"])
            .arg(file)
            .arg("--config")
            .arg(self.config())
            .env("AIP_MS_DATABASE", DB)
            .current_dir(self.dir.path())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut line = String::new();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let count = tokio::time::timeout(Duration::from_secs(15), reader.read_line(&mut line)).await.unwrap().unwrap();
        if count == 0 {
            let out = child.wait_with_output().await.unwrap();
            let text = String::from_utf8_lossy(&out.stderr).to_string();
            return Err(serde_json::from_str(text.lines().last().unwrap_or("{}")).unwrap_or_else(|_| json!({"raw": text})));
        }
        tokio::spawn(async move { while reader.read_line(&mut String::new()).await.is_ok_and(|n| n > 0) {} });
        let listening: Value = serde_json::from_str(&line).unwrap();
        Ok(Server {
            child,
            address: listening["address"].as_str().unwrap().to_owned(),
            fingerprint: listening["fingerprint"].as_str().unwrap().to_owned(),
        })
    }
}

struct Server {
    child: tokio::process::Child,
    address: String,
    fingerprint: String,
}

impl Server {
    async fn request(&self, method: &str, path: &str, token: Option<&str>, contract: &str, body: &Value) -> (u16, Value) {
        let text = if method == "POST" { body.to_string() } else { String::new() };
        let contract_header = if contract.is_empty() { String::new() } else { format!("x-aip-contract: {contract}\r\n") };
        let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
        let length = if method == "POST" { format!("Content-Length: {}\r\n", text.len()) } else { String::new() };
        let mut socket = tokio::net::TcpStream::connect(&self.address).await.unwrap();
        socket
            .write_all(format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n{auth}{contract_header}{length}\r\n{text}").as_bytes())
            .await
            .unwrap();
        let mut response = String::new();
        tokio::time::timeout(Duration::from_secs(10), socket.read_to_string(&mut response)).await.unwrap().unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        (head.split_whitespace().nth(1).unwrap().parse().unwrap(), serde_json::from_str(body).unwrap_or(Value::Null))
    }

    async fn read(&self, token: &str, contract: &str, select: &[&str]) -> Value {
        self.request("POST", "/read", Some(token), contract, &json!({"query": {"read": "Item", "select": select}})).await.1
    }

    async fn stop(mut self) {
        let id = self.child.id().unwrap();
        Command::new("kill").args(["-TERM", &id.to_string()]).status().unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(8), self.child.wait()).await;
    }
}

fn code(value: &Value) -> &str {
    value["code"].as_str().unwrap_or("")
}

const V1_FIELDS: &str = "id: Id; name: Text(1..20); qty: Int; note: Text?";

/// Field add, field type change and field delete over rows that already exist, with the backup taken before the destructive step
/// and the documented rollback by restoring it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn field_changes_over_existing_rows_and_backup_restore_rollback() {
    let fx = Fixture::new();
    let v1 = fx.write("v1.aip", &definition(V1_FIELDS, "id, name, qty", ""));
    fx.cli(&["init", v1.to_str().unwrap()]).expect("init");
    fx.sql("INSERT INTO item(id,name,qty,note) VALUES (1,'a',5,'keep'),(2,'b',-3,NULL)").await;

    // Add an optional field: reviewed, additive, rows untouched.
    let fields2 = format!("{V1_FIELDS}; tag: Text?");
    let v2 = fx.write("v2.aip", &definition(&fields2, "id, name, qty", ""));
    let plan = fx.plan(&v2, None);
    assert_eq!(plan["blocked"], false, "{plan}");
    fx.apply(&v2, None, plan["digest"].as_str().unwrap()).expect("add optional field");
    assert_eq!(fx.rows("SELECT id::text, tag FROM item ORDER BY id").await, vec![vec![Some("1".into()), None], vec![Some("2".into()), None]]);

    // Add a required field over existing rows: the plan is blocked and so is the apply, until a reviewed backfill value says what the rows get.
    let fields3 = format!("{fields2}; owner: Text");
    let v3 = fx.write("v3.aip", &definition(&fields3, "id, name, qty", ""));
    let blocked = fx.plan(&v3, None);
    assert_eq!(blocked["blocked"], true, "{blocked}");
    let refused = fx.apply(&v3, None, blocked["digest"].as_str().unwrap()).unwrap_err();
    assert_eq!(code(&refused), "MIGRATION_BLOCKED", "{refused}");
    assert_eq!(fx.journal().await, 2, "a refused apply writes nothing");
    let backfill = fx.write("backfill.json", &json!({"backfill":[{"resource":"Item","field":"owner","value":"unassigned"}]}).to_string());
    let reviewed = fx.plan(&v3, Some(&backfill));
    assert_eq!(reviewed["blocked"], false, "{reviewed}");
    assert_eq!(reviewed["requiresReview"], true);
    fx.apply(&v3, Some(&backfill), reviewed["digest"].as_str().unwrap()).expect("required field with reviewed backfill");
    assert_eq!(fx.rows("SELECT owner FROM item ORDER BY id").await, vec![vec![Some("unassigned".into())], vec![Some("unassigned".into())]]);

    // Change a type: Int -> Text is blocked without an explicit conversion, and exact with one.
    let fields4 = fields3.replace("qty: Int", "qty: Text");
    let v4 = fx.write("v4.aip", &definition(&fields4, "id, name, qty", ""));
    let blocked = fx.plan(&v4, None);
    assert_eq!(blocked["blocked"], true, "{blocked}");
    let convert = fx.write("convert.json", &json!({"convert":[{"resource":"Item","field":"qty","to":"Text"}]}).to_string());
    let reviewed = fx.plan(&v4, Some(&convert));
    assert_eq!(reviewed["blocked"], false, "{reviewed}");
    fx.apply(&v4, Some(&convert), reviewed["digest"].as_str().unwrap()).expect("explicit type conversion");
    assert_eq!(fx.rows("SELECT qty FROM item ORDER BY id").await, vec![vec![Some("5".into())], vec![Some("-3".into())]]);

    // Delete a field: destructive, needs review, and the data is gone afterwards. The backup is the way back.
    let backup = fx.backup("before-delete.sql");
    let fields5 = fields4.replace("; note: Text?", "");
    let v5 = fx.write("v5.aip", &definition(&fields5, "id, name, qty", ""));
    let plan = fx.plan(&v5, None);
    assert_eq!(plan["requiresReview"], true, "{plan}");
    assert!(plan["changes"].to_string().contains("Destructive"), "{plan}");
    fx.apply(&v5, None, plan["digest"].as_str().unwrap()).expect("drop field");
    assert_eq!(
        fx.rows("SELECT count(*)::text FROM information_schema.columns WHERE table_schema = current_schema() AND table_name = 'item' AND column_name = 'note'").await[0][0].as_deref(),
        Some("0"),
        "the column is gone"
    );
    assert_eq!(fx.preflight(&v5)["ok"], true);
    // The server that still runs v4 is refused by the preflight, and the restore brings back both the data and the older deployment.
    let before = fx.preflight(&v4);
    assert_eq!(before["ok"], false, "{before}");
    assert_eq!(before["live"]["database"]["code"], "WIRE.SCHEMA_MISMATCH");

    fx.restore(&backup);
    assert_eq!(fx.rows("SELECT id::text, note FROM item ORDER BY id").await[0], vec![Some("1".into()), Some("keep".into())], "restored data");
    let after = fx.preflight(&v4);
    assert_eq!(after["ok"], true, "the restored schema matches the deployment that was running before the change: {after}");
    // Restoring goes back to the state before the change, so the same reviewed plan is available again.
    let again = fx.plan(&v5, None);
    assert_eq!(again["digest"], plan["digest"]);
    let server = fx.serve(&v4).await.expect("the older deployment starts on the restored schema");
    server.stop().await;
}

/// Existing rows that break a constraint the new definition adds: the apply fails, DDL and journal roll back together, and the same
/// reviewed digest applies once the data is fixed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn existing_rows_against_a_new_constraint_roll_back_and_recover() {
    let fx = Fixture::new();
    let v1 = fx.write("v1.aip", &definition("id: Id; name: Text(1..20)", "id, name", ""));
    fx.cli(&["init", v1.to_str().unwrap()]).expect("init");
    fx.sql("INSERT INTO item(id,name) VALUES (1,'short'),(2,'a-name-over-five')").await;
    let journal = fx.journal().await;

    let v2 = fx.write("v2.aip", &definition("id: Id; name: Text(1..5)", "id, name", ""));
    let plan = fx.plan(&v2, None);
    assert_eq!(plan["blocked"], false, "the plan cannot see the rows; the database decides: {plan}");
    let digest = plan["digest"].as_str().unwrap().to_owned();
    let failed = fx.apply(&v2, None, &digest).unwrap_err();
    assert_eq!(code(&failed), "MIGRATION_FAILED", "{failed}");
    assert_eq!(fx.journal().await, journal, "the failed change left no journal row");
    let still = fx.preflight(&v1);
    assert_eq!(still["ok"], true, "the deployment is exactly what it was: {still}");
    assert_eq!(fx.rows("SELECT name FROM item WHERE id=2").await[0][0].as_deref(), Some("a-name-over-five"), "no data changed");

    // Same for a unique constraint over duplicate values.
    fx.sql("UPDATE item SET name='dup'").await;
    let unique = fx.write("v3.aip", &definition("id: Id; name: Text(1..20)", "id, name", "unique name"));
    let plan = fx.plan(&unique, None);
    let digest = plan["digest"].as_str().unwrap().to_owned();
    let failed = fx.apply(&unique, None, &digest).unwrap_err();
    assert_eq!(code(&failed), "MIGRATION_FAILED", "{failed}");
    assert_eq!(fx.journal().await, journal);

    // Fix the data; the digest that was reviewed before is still the plan, and it applies.
    fx.sql("UPDATE item SET name = 'n' || id").await;
    let applied = fx.apply(&unique, None, &digest).expect("apply after the data is fixed");
    assert_ne!(applied["alreadyApplied"], true);
    assert_eq!(fx.journal().await, journal + 1);
    assert_eq!(fx.preflight(&unique)["ok"], true);
}

/// A lost answer is settled by running the same command again: the journal decides, nothing runs twice. A plan reviewed against a
/// database that has changed since is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_outcome_is_settled_by_the_same_digest_and_a_stale_plan_is_refused() {
    let fx = Fixture::new();
    let v1 = fx.write("v1.aip", &definition("id: Id; name: Text(1..20)", "id, name", ""));
    fx.cli(&["init", v1.to_str().unwrap()]).expect("init");
    let journal = fx.journal().await;
    let v2 = fx.write("v2.aip", &definition("id: Id; name: Text(1..20); note: Text?", "id, name", ""));
    let plan = fx.plan(&v2, None);
    let digest = plan["digest"].as_str().unwrap().to_owned();
    // A different change reviewed against the same starting point.
    let other = fx.write("other.aip", &definition("id: Id; name: Text(1..20); label: Text?", "id, name", ""));
    let other_plan = fx.plan(&other, None);

    fx.apply(&v2, None, &digest).expect("first apply");
    let retried = fx.apply(&v2, None, &digest).expect("the caller never saw the answer and asks again");
    assert_eq!(retried["alreadyApplied"], true, "{retried}");
    assert_eq!(fx.journal().await, journal + 1, "the second call ran nothing");
    // The other plan was reviewed for the old state; it must not apply to the new one.
    let stale = fx.apply(&other, None, other_plan["digest"].as_str().unwrap()).unwrap_err();
    assert_eq!(code(&stale), "PLAN_CHANGED", "{stale}");
    assert_eq!(fx.journal().await, journal + 1);
    assert_eq!(fx.preflight(&v2)["ok"], true);
}

/// The server that is running while a migration is applied, the old SDK that talks to the new server, and an old definition that is
/// started on the migrated schema.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn old_server_old_sdk_and_old_definition_around_a_migration() {
    let fx = Fixture::new();
    let v1 = fx.write("v1.aip", &definition(V1_FIELDS, "id, name, qty", ""));
    fx.cli(&["init", v1.to_str().unwrap()]).expect("init");
    fx.cli(&["principal", "bind", "--subject", "user-1", "--actor", "1"]).expect("bind");
    fx.sql("INSERT INTO item(id,name,qty,note) VALUES (1,'a',5,'keep')").await;
    let token = fx.token("user-1");
    let backup = fx.backup("before.sql");

    let old = fx.serve(&v1).await.expect("v1 serves");
    let old_contract = old.fingerprint.clone();
    assert_eq!(old.read(&token, &old_contract, &["id", "name"]).await["ok"], true);

    // v2 lets clients select `note`: a different contract.
    let v2 = fx.write("v2.aip", &definition(V1_FIELDS, "id, name, qty, note", ""));
    let plan = fx.plan(&v2, None);
    fx.apply(&v2, None, plan["digest"].as_str().unwrap()).expect("apply");

    // Old server, new schema: it stops serving work and leaves the load balancer; it does not answer from a schema it was not built for.
    let (status, body) = old.request("GET", "/ready", None, "", &Value::Null).await;
    assert_eq!((status, code(&body)), (503, "WIRE.DEPLOYMENT_CHANGED"), "{body}");
    let (status, _) = old.request("GET", "/health", None, "", &Value::Null).await;
    assert_eq!(status, 200, "liveness is not readiness: the process is fine, the deployment is not");
    assert_eq!(code(&old.read(&token, &old_contract, &["id", "name"]).await), "WIRE.DEPLOYMENT_CHANGED");
    old.stop().await;

    // Old definition on the migrated schema never starts.
    let refused = fx.serve(&v1).await.err().expect("an old definition must not start on the new schema");
    assert_eq!(code(&refused), "WIRE.SCHEMA_MISMATCH", "{refused}");

    // New server, old SDK: the contract the SDK was generated from is refused by name, and no data is returned.
    let new = fx.serve(&v2).await.expect("v2 serves");
    assert_ne!(new.fingerprint, old_contract, "the change is visible in the contract");
    let stale = new.read(&token, &old_contract, &["id", "name"]).await;
    assert_eq!(code(&stale), "WIRE.CONTRACT_MISMATCH", "{stale}");
    assert!(stale.get("rows").is_none());
    let fresh = new.read(&token, &new.fingerprint, &["id", "note"]).await;
    assert_eq!(fresh["ok"], true, "{fresh}");
    new.stop().await;

    // Rollback to the old deployment is the backup, not a down migration.
    fx.restore(&backup);
    let old_again = fx.serve(&v1).await.expect("the old deployment serves again after the restore");
    assert_eq!(old_again.fingerprint, old_contract, "the same definition gives the same contract, so old SDKs work again");
    assert_eq!(old_again.read(&token, &old_contract, &["id", "name"]).await["ok"], true);
    old_again.stop().await;
}

/// Limit, pinned on purpose: a numeric range added over existing rows is a contract for new writes and is not a database constraint,
/// so rows that already violate it stay and the plan does not block. Text length ranges are database checks (see the test above).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_integer_range_added_over_existing_rows_is_not_retroactive() {
    let fx = Fixture::new();
    let v1 = fx.write("v1.aip", &definition("id: Id; qty: Int", "id, qty", ""));
    fx.cli(&["init", v1.to_str().unwrap()]).expect("init");
    fx.sql("INSERT INTO item(id,qty) VALUES (1,5),(2,-3)").await;
    let v2 = fx.write("v2.aip", &definition("id: Id; qty: Int(0..10)", "id, qty", ""));
    let plan = fx.plan(&v2, None);
    assert_eq!(plan["blocked"], false, "{plan}");
    assert_eq!(plan["requiresReview"], true, "the change is still reviewed: {plan}");
    fx.apply(&v2, None, plan["digest"].as_str().unwrap()).expect("apply");
    assert_eq!(fx.rows("SELECT qty::text FROM item ORDER BY id").await, vec![vec![Some("5".into())], vec![Some("-3".into())]]);
}

/// An independent versioned preference store: a new required setting is
/// introduced by reviewed backfill, without resetting existing operator values.
/// The old approval's replay cannot overwrite a subsequent customization.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn independent_preference_upgrade_preserves_operator_values_and_replays_approval() {
    let fx = Fixture::new();
    let old = fx.write(
        "preferences-v1.aip",
        "actor principal\nresource Preference { fields { id: Id; locale: Text(1..20); compact: Bool } rows read when true expose read { select id, locale, compact; sort id; budget { rows 20; depth 1; deadline 2s; cost 100 } } }",
    );
    fx.cli(&["init", old.to_str().unwrap()]).expect("init preferences");
    fx.sql("INSERT INTO preference(id,locale,compact) VALUES (1,'ko-KR',true),(2,'en-GB',false)").await;
    let upgraded = fx.write(
        "preferences-v2.aip",
        "actor principal\nresource Preference { fields { id: Id; locale: Text(1..20); compact: Bool; digest: Text(1..20) } rows read when true expose read { select id, locale, compact, digest; sort id; budget { rows 20; depth 1; deadline 2s; cost 100 } } }",
    );
    let approved =
        fx.write("preferences-backfill.json", &json!({"backfill":[{"resource":"Preference","field":"digest","value":"weekly"}]}).to_string());
    let proposal = fx.plan(&upgraded, Some(&approved));
    assert_eq!(proposal["blocked"], false, "{proposal}");
    assert_eq!(proposal["requiresReview"], true, "{proposal}");
    let journal_before = fx.journal().await;
    let digest = proposal["digest"].as_str().unwrap();
    fx.apply(&upgraded, Some(&approved), digest).expect("upgrade");
    assert_eq!(fx.preflight(&upgraded)["ok"], true);
    assert_eq!(fx.journal().await, journal_before + 1);
    let query = "SELECT id::text,locale,compact::text,digest FROM preference ORDER BY id";
    assert_eq!(
        fx.rows(query).await,
        vec![
            vec![Some("1".into()), Some("ko-KR".into()), Some("true".into()), Some("weekly".into())],
            vec![Some("2".into()), Some("en-GB".into()), Some("false".into()), Some("weekly".into())],
        ]
    );
    fx.sql("UPDATE preference SET digest='daily' WHERE id=1").await;
    let replay = fx.apply(&upgraded, Some(&approved), digest).expect("replay the approved migration");
    assert_eq!(replay["alreadyApplied"], true, "{replay}");
    assert_eq!(fx.journal().await, journal_before + 1);
    let after = fx.rows(query).await;
    assert_eq!(
        after,
        vec![
            vec![Some("1".into()), Some("ko-KR".into()), Some("true".into()), Some("daily".into())],
            vec![Some("2".into()), Some("en-GB".into()), Some("false".into()), Some("weekly".into())],
        ]
    );
    let service = fx.serve(&upgraded).await.expect("upgraded service starts");
    service.stop().await;
    assert_eq!(fx.rows(query).await, after, "service startup does not reset upgraded preferences");
}
