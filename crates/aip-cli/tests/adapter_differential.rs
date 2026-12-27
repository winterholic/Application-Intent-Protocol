#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! FINAL-11: the same definition and the same requests on PostgreSQL (managed deployment) and MySQL 8.4 (external adoption), through the
//! official `aip service` binary, with the answers compared.
//!
//! What must be equal is the product's answer: HTTP status, `ok`, the error `code`, the rows, the changed ids, the replay marker. What may
//! differ is written down in `ALLOWED_DIFFERENCES` with the reason, and the test fails on any other difference as well as on an allowed
//! difference that no longer happens (so the list cannot rot).
//!
//! Live: needs `AIP_TEST_DATABASE_URL` (PostgreSQL, compile time like the other tests) and `AIP_TEST_MYSQL_URL` (a run-owned MySQL 8.4
//! container, see `scripts/mysql-live-fixture.sh`). Run with `-- --ignored`.
use aip_migrate::mysql_driver::{MysqlDriver, mysql_async::prelude::Queryable};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use serde_json::{Value, json};
use spike_v2_read::sqlgen;
use std::{
    path::Path,
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
};

const PG: &str = aip_test_support::test_database_url!();
const META: &str = "aip_t_diff_meta";
const SOURCE: &str = "aip_t_diff_src";
const ISSUER: &str = "https://issuer.example";

/// No `default database` field: that is an external-adoption feature and `init` refuses it (see the adapter limits). Writes with a patch and an expectation, a transition with repeat-unchanged, a bounded increment, a create with a declared owner rule, a
/// per-owner limit, a commit-time check, effects, and a bounded read with a filter and a sort.
const DEFINITION: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Log { fields { id: Id; title: Text } }
limit maxOpen on Note = atMost 2 where done = false
resource Note {
  fields { id: Id; owner: Member; title: Text(1..8); content: Text?; amount: Decimal(8,2)?; version: Int(0..100); done: Bool; hits: Int(0..5) }
  rows read when true
  transition edit { from true; allow owner = actor; patch title, content, amount; expect version; to version = version + 1; create Log { title = title }; notify owner "note.edited" }
  transition finish { from done = false; allow owner = actor; to done = true; repeat unchanged }
  transition reopen { from done = true; allow owner = actor; to done = false }
  transition hit { from true; allow actor != null; to hits = hits + 1 }
  expose apply edit { target id; bulk maxRows 1 }
  expose apply finish { target id; bulk maxRows 5 }
  expose apply reopen { target id; bulk maxRows 5 }
  expose apply hit { target id; bulk maxRows 5 }
  expose create { allow owner = actor; fields owner, title, content, version, done, hits }
  expose read { select id, title, content, amount, version, done, hits; filter done.eq; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
  invariant maxOpen per owner
  check notBlocked when title != "blocked"
}
"#;

/// `(step name, why the two adapters answer differently)`. Empty when the adapters agree on every step; a step listed here must differ.
const ALLOWED_DIFFERENCES: &[(&str, &str)] = &[(
    "read with the generated SDK contract",
    "MySQL serve without a `workers` section announces the legacy apply-only fingerprint (`contract_fingerprint_with_apply`, crates/aip-service/src/mysql_service.rs), \
     which no generator output carries, so an SDK from `aip service gen` is refused with WIRE.CONTRACT_MISMATCH. PostgreSQL always announces the \
     all-extensions fingerprint that `gen` writes. Reported as a decision (the contract fingerprint is not changed by this track); recommended fix: use \
     `contract_fingerprint_with_extensions` in that branch.",
)];

/// Fields that are not part of the answer's meaning and are dropped before the comparison:
/// `requestId` differs per request; `msg` is human-readable text whose wording is adapter specific (the `code` is the contract);
/// `ops` is a per-operation index map that only the MySQL apply path adds to a bundle answer; `contractFingerprint` is compared on its own
/// (the generated-SDK step above and the fingerprint line in the output).
const IGNORED_FIELDS: &[&str] = &["requestId", "msg", "ops", "contractFingerprint"];

/// id, title, content, amount, version, done, hits, owner.
type NoteRow = (i64, String, Option<String>, Option<String>, i64, i64, i64, i64);

fn ddl_for(facts: &Value) -> Vec<String> {
    let mut statements = vec![];
    for (resource, definition) in facts["resources"].as_object().unwrap() {
        let mut columns = vec![];
        let mut constraints = vec![];
        for (field, fd) in definition["fields"].as_object().unwrap() {
            let ty = fd["ty"].as_str().unwrap();
            let base = ty.trim_end_matches('?');
            let column = sqlgen::column(facts, resource, field).unwrap();
            let sql_ty = if field == "id" {
                "BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY".to_string()
            } else {
                let physical = if let Some(target) = base.strip_prefix("Ref<").and_then(|rest| rest.strip_suffix('>')) {
                    constraints.push(format!(
                        "CONSTRAINT `fk_{}_{column}` FOREIGN KEY (`{column}`) REFERENCES `{}` (`id`)",
                        sqlgen::snake(resource),
                        sqlgen::snake(target)
                    ));
                    "BIGINT".to_string()
                } else if let Some(inner) = base.strip_prefix("Decimal<").and_then(|rest| rest.strip_suffix('>')) {
                    format!("DECIMAL({inner})")
                } else {
                    match base {
                        "Text" | "Email" | "Url" => "VARCHAR(255)".to_string(),
                        "Int" => "BIGINT".to_string(),
                        "Bool" => "TINYINT(1)".to_string(),
                        other => panic!("test DDL has no type for {other}"),
                    }
                };
                format!("{physical}{}", if ty.ends_with('?') { " NULL" } else { " NOT NULL" })
            };
            columns.push(format!("`{column}` {sql_ty}"));
        }
        columns.extend(constraints);
        statements.push(format!("CREATE TABLE `{SOURCE}`.`{}` ({}) ENGINE=InnoDB", sqlgen::snake(resource), columns.join(", ")));
    }
    // Referenced tables first.
    let mut done: Vec<String> = vec![];
    let mut ordered = vec![];
    while !statements.is_empty() {
        let before = statements.len();
        statements.retain(|statement| {
            let mine = statement.split('`').nth(3).unwrap().to_string();
            let parents: Vec<&str> = statement.split("REFERENCES `").skip(1).map(|rest| rest.split('`').next().unwrap()).collect();
            if parents.iter().all(|parent| *parent == mine || done.iter().any(|d| d == parent)) {
                done.push(mine);
                ordered.push(statement.clone());
                false
            } else {
                true
            }
        });
        assert!(statements.len() < before, "reference cycle in test DDL");
    }
    ordered
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn token(private: &RsaPrivateKey, subject: &str) -> String {
    let key = private.to_pkcs1_der().unwrap();
    let mut header = Header::new(Algorithm::RS256);
    header.typ = Some("at+jwt".into());
    header.kid = Some("current".into());
    let issued = now();
    encode(
        &header,
        &json!({"iss": ISSUER, "aud": "aip-api", "sub": subject, "iat": issued, "nbf": issued, "exp": issued + 600}),
        &EncodingKey::from_rsa_der(key.as_bytes()),
    )
    .unwrap()
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Side {
    Postgres,
    Mysql,
}

/// One adapter's deployment, configuration and running server.
struct Deployment {
    _child: Child,
    address: String,
    fingerprint: String,
}

fn aip(side: Side, args: &[&str], dir: &Path, config: &Path, mysql_adopt: &str, mysql_runtime: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_aip"));
    command.arg("service");
    if args.first() == Some(&"principal") {
        command.arg("principal").arg("--config").arg(config).args(&args[1..]);
    } else {
        command.args(args).arg("--config").arg(config);
    }
    command.current_dir(dir).env("AIP_DIFF_PG", PG).env("AIP_DIFF_MYSQL_ADOPT", mysql_adopt).env("AIP_DIFF_MYSQL_RUNTIME", mysql_runtime);
    let _ = side;
    command
}

async fn run(side: Side, args: &[&str], dir: &Path, config: &Path, adopt: &str, runtime: &str) -> Result<Value, Value> {
    let output = aip(side, args, dir, config, adopt, runtime).output().await.expect("run aip");
    if output.status.success() {
        Ok(serde_json::from_slice(&output.stdout).expect("stdout JSON"))
    } else {
        Err(serde_json::from_slice(&output.stderr).unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&output.stderr)})))
    }
}

async fn http(address: &str, method: &str, path: &str, token: Option<&str>, fingerprint: Option<&str>, body: &Value) -> (u16, Value) {
    let text = if method == "POST" { body.to_string() } else { String::new() };
    let auth = token.map(|token| format!("Authorization: Bearer {token}\r\n")).unwrap_or_default();
    let contract = fingerprint.map(|f| format!("x-aip-contract: {f}\r\n")).unwrap_or_default();
    let length = if method == "POST" { format!("Content-Length: {}\r\n", text.len()) } else { String::new() };
    let mut socket = tokio::net::TcpStream::connect(address).await.expect("connect");
    socket.write_all(format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n{auth}{contract}{length}\r\n{text}").as_bytes()).await.unwrap();
    let mut response = String::new();
    tokio::time::timeout(Duration::from_secs(10), socket.read_to_string(&mut response)).await.expect("response deadline").expect("read response");
    let (head, body) = response.split_once("\r\n\r\n").expect("HTTP response");
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

async fn start(side: Side, dir: &Path, file: &Path, config: &Path, adopt: &str, runtime: &str) -> Deployment {
    let mut child = aip(side, &["serve", file.to_str().unwrap()], dir, config, adopt, runtime)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("start aip serve");
    let mut line = String::new();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let count = tokio::time::timeout(Duration::from_secs(20), reader.read_line(&mut line)).await.expect("startup deadline").expect("read startup");
    if count == 0 {
        let output = child.wait_with_output().await.unwrap();
        panic!("{side:?} server did not start: {}", String::from_utf8_lossy(&output.stderr));
    }
    tokio::spawn(async move { while reader.read_line(&mut String::new()).await.is_ok_and(|count| count > 0) {} });
    let listening: Value = serde_json::from_str(&line).expect("listening event");
    Deployment {
        _child: child,
        address: listening["address"].as_str().unwrap().to_owned(),
        fingerprint: listening["fingerprint"].as_str().unwrap().to_owned(),
    }
}

/// Drops `IGNORED_FIELDS`.
fn normalize(mut value: Value) -> Value {
    if let Some(object) = value.as_object_mut() {
        for field in IGNORED_FIELDS {
            object.remove(*field);
        }
    }
    value
}

struct Step {
    name: String,
    method: &'static str,
    path: &'static str,
    /// `None` is an anonymous call.
    subject: Option<&'static str>,
    /// `Some(fingerprint)` overrides the deployment's own contract fingerprint (`Some("")` sends none).
    contract: Option<String>,
    body: Value,
}

fn step(name: &str, path: &'static str, subject: Option<&'static str>, body: Value) -> Step {
    Step { name: name.into(), method: "POST", path, subject, contract: None, body }
}

fn apply(name: &str, subject: &'static str, key: &str, request: Value) -> Step {
    step(name, "/apply", Some(subject), json!({"key": key, "request": request}))
}

fn read(name: &str, subject: Option<&'static str>, query: Value) -> Step {
    step(name, "/read", subject, json!({"query": query}))
}

fn script(sdk_fingerprint: &str) -> Vec<Step> {
    let note = |owner: &str, title: &str| json!({"atomic": [{"create": "Note", "values": {"owner": owner, "title": title, "content": "c", "version": 0, "done": false, "hits": 0}}]});
    let mut steps = vec![
        read(
            "read empty",
            Some("user-1"),
            json!({"read": "Note", "select": ["id", "title", "done", "hits"], "sort": [{"field": "id", "dir": "asc"}]}),
        ),
        apply("create 1", "user-1", "c1", note("1", "one")),
        apply("create 2", "user-1", "c2", note("1", "two")),
        apply("create 3 over the per-owner limit", "user-1", "c3", note("1", "three")),
        apply("create for another owner", "user-1", "c4", note("2", "forged")),
        apply("create with a title over the range", "user-1", "c5", note("1", "123456789")),
        apply("create as the other member", "user-2", "c6", note("2", "theirs")),
        apply("create replay", "user-1", "c1", note("1", "one")),
        apply("create key reused for another request", "user-1", "c1", note("1", "other")),
        apply("create anonymous", "user-1", "c7", json!({"atomic": []})),
        read(
            "read all",
            Some("user-2"),
            json!({"read": "Note", "select": ["id", "title", "content", "amount", "version", "done", "hits"], "sort": [{"field": "id", "dir": "asc"}]}),
        ),
        read(
            "read filtered",
            Some("user-2"),
            json!({"read": "Note", "select": ["id", "done"], "filter": {"done": {"eq": false}}, "sort": [{"field": "id", "dir": "desc"}]}),
        ),
        read("read anonymous", None, json!({"read": "Note", "select": ["id"]})),
        read("read unknown field", Some("user-1"), json!({"read": "Note", "select": ["id", "nope"]})),
        read("read unknown resource", Some("user-1"), json!({"read": "Nothing", "select": ["id"]})),
        read("read unexposed filter", Some("user-1"), json!({"read": "Note", "select": ["id"], "filter": {"title": {"eq": "one"}}})),
        apply(
            "edit",
            "user-1",
            "e1",
            json!({"apply": "Note.edit", "target": {"ids": ["1"]}, "values": {"title": "uno", "amount": "123.45"}, "expect": {"version": 0}}),
        ),
        apply(
            "edit replay",
            "user-1",
            "e1",
            json!({"apply": "Note.edit", "target": {"ids": ["1"]}, "values": {"title": "uno", "amount": "123.45"}, "expect": {"version": 0}}),
        ),
        apply(
            "edit stale expectation",
            "user-1",
            "e2",
            json!({"apply": "Note.edit", "target": {"ids": ["1"]}, "values": {"title": "stale"}, "expect": {"version": 0}}),
        ),
        apply(
            "edit not the owner",
            "user-2",
            "e3",
            json!({"apply": "Note.edit", "target": {"ids": ["1"]}, "values": {"title": "x"}, "expect": {"version": 1}}),
        ),
        apply(
            "edit bad value",
            "user-1",
            "e4",
            json!({"apply": "Note.edit", "target": {"ids": ["1"]}, "values": {"title": "123456789"}, "expect": {"version": 1}}),
        ),
        apply(
            "edit null value",
            "user-1",
            "e5",
            json!({"apply": "Note.edit", "target": {"ids": ["1"]}, "values": {"title": null}, "expect": {"version": 1}}),
        ),
        apply("edit empty patch", "user-1", "e6", json!({"apply": "Note.edit", "target": {"ids": ["1"]}, "values": {}, "expect": {"version": 1}})),
        apply(
            "edit missing target",
            "user-1",
            "e7",
            json!({"apply": "Note.edit", "target": {"ids": ["999"]}, "values": {"title": "x"}, "expect": {"version": 0}}),
        ),
        apply(
            "edit commit-time check",
            "user-1",
            "e8",
            json!({"apply": "Note.edit", "target": {"ids": ["1"]}, "values": {"title": "blocked"}, "expect": {"version": 1}}),
        ),
        apply("finish both", "user-1", "f1", json!({"apply": "Note.finish", "target": {"ids": ["1", "2"]}})),
        apply("finish again is unchanged", "user-1", "f2", json!({"apply": "Note.finish", "target": {"ids": ["1", "2"]}})),
        apply("finish over the bulk limit", "user-1", "f3", json!({"apply": "Note.finish", "target": {"ids": ["1", "2", "3", "4", "5", "6"]}})),
        apply("reopen", "user-1", "r1", json!({"apply": "Note.reopen", "target": {"ids": ["1"]}})),
        apply("unknown transition", "user-1", "u1", json!({"apply": "Note.nothing", "target": {"ids": ["1"]}})),
        apply("unexposed compose", "user-1", "u2", json!({"compose": "Note", "steps": []})),
    ];
    for n in 1..=5 {
        steps.push(apply(&format!("hit {n}"), "user-2", &format!("h{n}"), json!({"apply": "Note.hit", "target": {"ids": ["3"]}})));
    }
    steps.push(apply("hit over the range", "user-2", "h6", json!({"apply": "Note.hit", "target": {"ids": ["3"]}})));
    steps.push(apply(
        "bundle create then act",
        "user-1",
        "b1",
        json!({"atomic": [{"create": "Note", "values": {"owner": "1", "title": "made", "content": "c", "version": 0, "done": false, "hits": 0}}, {"apply": "Note.hit", "target": {"created": 0}}]}),
    ));
    steps.push(apply(
        "bundle refused as a whole",
        "user-1",
        "b2",
        json!({"atomic": [{"apply": "Note.hit", "target": {"ids": ["1"]}}, {"create": "Note", "values": {"owner": "2", "title": "denied", "version": 0, "done": false, "hits": 0}}]}),
    ));
    steps.push(step("status of a key", "/status", Some("user-1"), json!({"key": "e1", "request": {"apply": "Note.edit", "target": {"ids": ["1"]}, "values": {"title": "uno", "amount": "123.45"}, "expect": {"version": 0}}})));
    steps.push(step("status of an unknown key", "/status", Some("user-1"), json!({"key": "never", "request": {}})));
    steps.push(read(
        "read at the end",
        Some("user-2"),
        json!({"read": "Note", "select": ["id", "title", "content", "amount", "version", "done", "hits"], "sort": [{"field": "id", "dir": "asc"}]}),
    ));
    // The contract a client gets from `aip service gen`. A server must accept it for the definition it serves.
    let mut generated = read("read with the generated SDK contract", Some("user-1"), json!({"read": "Note", "select": ["id"]}));
    generated.contract = Some(sdk_fingerprint.to_owned());
    steps.push(generated);
    let mut wrong_contract = read("wrong contract", Some("user-1"), json!({"read": "Note", "select": ["id"]}));
    wrong_contract.contract = Some("0".repeat(64));
    steps.push(wrong_contract);
    let mut no_contract = read("no contract", Some("user-1"), json!({"read": "Note", "select": ["id"]}));
    no_contract.contract = Some(String::new());
    steps.push(no_contract);
    steps.push(Step {
        name: "malformed json body".into(),
        method: "POST",
        path: "/read",
        subject: Some("user-1"),
        contract: None,
        body: json!("not an object"),
    });
    steps
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs PostgreSQL and a run-owned MySQL 8.4 container (AIP_TEST_MYSQL_URL); run with -- --ignored"]
async fn the_same_definition_and_requests_get_the_same_answers_on_both_adapters() {
    let admin_url = std::env::var("AIP_TEST_MYSQL_URL").expect("set AIP_TEST_MYSQL_URL to a run-owned MySQL 8.4 container");
    aip_test_support::validate_mysql_admin_url(&admin_url).unwrap_or_else(|reason| panic!("AIP_TEST_MYSQL_URL is unsafe: {reason}"));
    assert!(admin_url.starts_with("mysql://"), "this test targets MySQL 8.4");
    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path();
    let file = dir.join("app.aip");
    std::fs::write(&file, DEFINITION).unwrap();
    let facts = aip_service::load(&file, false).expect("definition loads").output.execution;

    let private = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
    let public = private.to_public_key();
    std::fs::write(
        dir.join("jwks.json"),
        json!({"keys": [{"kty": "RSA", "kid": "current", "alg": "RS256", "use": "sig",
            "n": URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()), "e": URL_SAFE_NO_PAD.encode(public.e().to_bytes_be())}]})
        .to_string(),
    )
    .unwrap();
    let auth = json!({"issuer": ISSUER, "audience": "aip-api", "jwks": {"kind": "file", "path": "jwks.json"}});

    // PostgreSQL: the managed deployment.
    let pg_schema = format!("aip_diff_{}", uuid::Uuid::new_v4().simple());
    let pg_config = dir.join("pg.json");
    std::fs::write(
        &pg_config,
        json!({"schema": pg_schema, "database_url_env": "AIP_DIFF_PG", "listen": "127.0.0.1:0", "wire": "decimal", "rate_limit": null, "auth": auth})
            .to_string(),
    )
    .unwrap();
    // MySQL: an existing business database adopted in place; the tables are created the way a team would have them.
    let admin = MysqlDriver::connect(&admin_url).await.expect("admin connection");
    let mut setup = admin.pool().get_conn().await.unwrap();
    for schema in [META, SOURCE] {
        setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
    }
    setup.query_drop(format!("CREATE DATABASE `{SOURCE}`")).await.unwrap();
    for statement in ddl_for(&facts) {
        setup.query_drop(&statement).await.unwrap_or_else(|e| panic!("{statement}: {e}"));
    }
    setup.query_drop("DROP USER IF EXISTS 'aip_t_diff_rt'@'%'").await.unwrap();
    setup.query_drop("CREATE USER 'aip_t_diff_rt'@'%' IDENTIFIED BY 'runtime_test_only'").await.unwrap();
    setup.query_drop(format!("GRANT SELECT, INSERT, UPDATE, DELETE, CREATE TEMPORARY TABLES ON `{SOURCE}`.* TO 'aip_t_diff_rt'@'%'")).await.unwrap();
    setup.query_drop(format!("GRANT SELECT, INSERT, UPDATE, DELETE ON `{META}`.* TO 'aip_t_diff_rt'@'%'")).await.unwrap();
    let host = admin_url.split_once('@').unwrap().1.split('/').next().unwrap().to_string();
    let runtime_url = format!("mysql://aip_t_diff_rt:runtime_test_only@{host}/{SOURCE}");
    let mut mapping = json!({"schema": SOURCE, "tables": {}});
    for (resource, definition) in facts["resources"].as_object().unwrap() {
        let columns: serde_json::Map<String, Value> = definition["fields"]
            .as_object()
            .unwrap()
            .keys()
            .map(|field| (field.clone(), json!(sqlgen::column(&facts, resource, field).unwrap())))
            .collect();
        mapping["tables"][resource] = json!({"table": sqlgen::snake(resource), "columns": columns});
    }
    std::fs::write(dir.join("mapping.json"), mapping.to_string()).unwrap();
    let my_config = dir.join("mysql.json");
    std::fs::write(
        &my_config,
        json!({
            "schema": META, "external_mapping": "mapping.json", "database_adapter": "mysql",
            "database_url_env": "AIP_DIFF_MYSQL_RUNTIME", "migrate_database_url_env": "AIP_DIFF_MYSQL_ADOPT",
            "listen": "127.0.0.1:0", "wire": "decimal", "rate_limit": null, "auth": auth,
        })
        .to_string(),
    )
    .unwrap();

    let file_arg = file.to_str().unwrap();
    let mut servers: Vec<Deployment> = vec![];
    let outcome = async {
        // Members are the actor rows both deployments bind principals to.
        run(Side::Postgres, &["init", file_arg], dir, &pg_config, &admin_url, &runtime_url).await.expect("pg init");
        let db = spike_v2_read::connect_owned_with_url(PG).await.unwrap();
        db.batch_execute(&format!("INSERT INTO {pg_schema}.member(id) VALUES (1),(2)")).await.unwrap();
        setup.query_drop(format!("INSERT INTO `{SOURCE}`.`member` (id) VALUES (1), (2)")).await.unwrap();
        let plan = run(Side::Mysql, &["adopt-external", file_arg], dir, &my_config, &admin_url, &runtime_url).await.expect("mysql plan");
        run(Side::Mysql, &["adopt-external", file_arg, "--apply", plan["digest"].as_str().unwrap()], dir, &my_config, &admin_url, &runtime_url)
            .await
            .expect("mysql adopt");
        for (side, config) in [(Side::Postgres, &pg_config), (Side::Mysql, &my_config)] {
            for (subject, actor) in [("user-1", "1"), ("user-2", "2")] {
                run(side, &["principal", "bind", "--subject", subject, "--actor", actor], dir, config, &admin_url, &runtime_url)
                    .await
                    .unwrap_or_else(|e| panic!("{side:?} bind {subject}: {e}"));
            }
        }
        // The same preflight verdict on both before either starts.
        for (side, config, adapter) in [(Side::Postgres, &pg_config, "postgres"), (Side::Mysql, &my_config, "mysql")] {
            let report = run(side, &["preflight", file_arg, "--adapter", adapter], dir, config, &admin_url, &runtime_url).await.unwrap_or_else(|e| e);
            assert_eq!(report["ok"], true, "{adapter}: {report}");
        }
        servers.push(start(Side::Postgres, dir, &file, &pg_config, &admin_url, &runtime_url).await);
        servers.push(start(Side::Mysql, dir, &file, &my_config, &admin_url, &runtime_url).await);
        // What `aip service gen` writes into the SDK for this definition (the official generator, no database needed).
        let generated = std::process::Command::new(env!("CARGO_BIN_EXE_aip"))
            .args(["service", "gen", file_arg, "--out", dir.join("generated.ts").to_str().unwrap()])
            .output()
            .unwrap();
        assert!(generated.status.success(), "{}", String::from_utf8_lossy(&generated.stderr));
        let sdk_fingerprint = serde_json::from_slice::<Value>(&generated.stdout).unwrap()["fingerprint"].as_str().unwrap().to_owned();
        println!("fingerprints: generated SDK {sdk_fingerprint}, postgres {}, mysql {}", servers[0].fingerprint, servers[1].fingerprint);

        let tokens = [("user-1", token(&private, "user-1")), ("user-2", token(&private, "user-2"))];
        let token_of = |subject: Option<&str>| subject.map(|s| tokens.iter().find(|(name, _)| *name == s).unwrap().1.clone());
        let mut differing: Vec<(String, Value, Value)> = vec![];
        let mut compared = 0;
        for step in script(&sdk_fingerprint) {
            let mut answers = vec![];
            for server in &servers {
                let bearer = token_of(step.subject);
                let fingerprint = step.contract.clone().unwrap_or_else(|| server.fingerprint.clone());
                let contract = if fingerprint.is_empty() { None } else { Some(fingerprint.as_str()) };
                let (status, body) = http(&server.address, step.method, step.path, bearer.as_deref(), contract, &step.body).await;
                answers.push(json!({"status": status, "body": normalize(body)}));
            }
            compared += 1;
            if answers[0] != answers[1] {
                differing.push((step.name.clone(), answers[0].clone(), answers[1].clone()));
            }
        }
        for (name, pg, my) in &differing {
            println!("DIFF {name}\n  postgres: {pg}\n  mysql:    {my}");
        }
        // The database state behind the answers.
        let pg_rows = db
            .query(&format!("SELECT id, title, content, amount::text, version, done, hits, owner_id FROM {pg_schema}.note ORDER BY id"), &[])
            .await
            .unwrap();
        let pg_state: Vec<String> = pg_rows
            .iter()
            .map(|r| {
                format!(
                    "{}|{}|{:?}|{:?}|{}|{}|{}|{}",
                    r.get::<_, i64>(0),
                    r.get::<_, String>(1),
                    r.get::<_, Option<String>>(2),
                    r.get::<_, Option<String>>(3),
                    r.get::<_, i64>(4),
                    r.get::<_, bool>(5),
                    r.get::<_, i64>(6),
                    r.get::<_, i64>(7)
                )
            })
            .collect();
        let my_rows: Vec<NoteRow> = setup
            .query(format!("SELECT id, title, content, CAST(amount AS CHAR), version, done, hits, owner_id FROM `{SOURCE}`.`note` ORDER BY id"))
            .await
            .unwrap();
        let my_state: Vec<String> =
            my_rows.iter().map(|r| format!("{}|{}|{:?}|{:?}|{}|{}|{}|{}", r.0, r.1, r.2, r.3, r.4, r.5 != 0, r.6, r.7)).collect();
        println!("compared {compared} steps; postgres rows {pg_state:?}; mysql rows {my_state:?}");
        db.batch_execute(&format!("DROP SCHEMA IF EXISTS {pg_schema} CASCADE")).await.unwrap();
        (differing, pg_state, my_state)
    }
    .await;
    drop(servers);
    setup.query_drop("DROP USER IF EXISTS 'aip_t_diff_rt'@'%'").await.unwrap();
    for schema in [META, SOURCE] {
        setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
    }
    let (differing, pg_state, my_state) = outcome;

    assert_eq!(pg_state, my_state, "the rows behind the answers are the same on both adapters");
    let names: Vec<&str> = differing.iter().map(|(name, _, _)| name.as_str()).collect();
    let allowed: Vec<&str> = ALLOWED_DIFFERENCES.iter().map(|(name, _)| *name).collect();
    for name in &names {
        assert!(allowed.contains(name), "undeclared adapter difference: {name} (see the DIFF lines above)");
    }
    for name in &allowed {
        assert!(names.contains(name), "declared adapter difference no longer happens, remove it from ALLOWED_DIFFERENCES: {name}");
    }
}
