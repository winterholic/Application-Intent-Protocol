#![cfg(feature = "mysql")]
//! WBS 7.2.1.2 write path over a real MySQL 8.4: `/apply` through the adoption views, the idempotency journal, audit,
//! outbox, effects, capacity limits, commit-time checks, concurrency and the deployment fence.
//!
//! The deployment is built through the library calls the CLI uses (`adopt_external`, `deployment`), then served in
//! process. Run with `-- --ignored` against a run-owned container (`scripts/mysql-live-fixture.sh`).
use aip_migrate::mysql_adopt;
use aip_migrate::mysql_backend::MysqlBackend;
use aip_migrate::mysql_driver::mysql_async::{Row, prelude::Queryable};
use aip_migrate::mysql_driver::{MysqlDeploymentFence, MysqlDriver};
use serde_json::{Value, json};
use spike_v1_fixture::{Form, load_str};
use spike_v2_read::backend::{RelationalBackend, RelationalWorkerWrite};
use spike_v2_read::external::{Mapping, Table};
use spike_v2_read::id_wire::IdWire;
use spike_v2_read::plan::{Caller, Reject};
use spike_v2_read::sqlgen;
use spike_v4_worker::host::HostFuture;
use spike_v4_worker::write::{WriteActionHost, WriteWorker, invoke_write_action};
use spike_v6_transport::infrastructure::Infrastructure;
use spike_v6_transport::server::{ServerOptions, listen_relational};
use std::sync::Arc;
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const DEFINITION: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Log { fields { id: Id; title: Text } }
limit maxOpen on Note = atMost 2 where done = false
resource Note {
  fields { id: Id; owner: Member; title: Text(1..8); content: Text?; amount: Decimal(8,2)?; version: Int(0..100) default database; done: Bool default database; hits: Int(0..5) default database }
  rows read when true
  transition edit { from true; allow owner = actor; patch title, content, amount; expect version; to version = version + 1; create Log { title = title }; notify owner "note.edited" }
  transition finish { from done = false; allow owner = actor; to done = true; repeat unchanged }
  transition reopen { from done = true; allow owner = actor; to done = false }
  transition hit { from true; allow actor != null; to hits = hits + 1 }
  expose apply edit { target id; bulk maxRows 1 }
  expose apply finish { target id; bulk maxRows 5 }
  expose apply reopen { target id; bulk maxRows 5 }
  expose apply hit { target id; bulk maxRows 5 }
  expose create { allow owner = actor; fields owner, title, content }
  expose read { select id, title, content, amount, version, done, hits; filter done.eq; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
  invariant maxOpen per owner
  check notBlocked when title != "blocked"
}
"#;
// One schema per process (the planner's namespace is process-wide), so the tests take turns.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const META: &str = "aip_t_mysql_write";
const SOURCE: &str = "aip_t_mysql_write_src";

fn ddl_for(facts: &Value) -> Vec<String> {
    let mut statements = vec![];
    for (resource, definition) in facts["resources"].as_object().unwrap() {
        let mut columns = vec![];
        let mut constraints = vec![];
        for (field, fd) in definition["fields"].as_object().unwrap() {
            let ty = fd["ty"].as_str().unwrap();
            let base = ty.trim_end_matches('?');
            let column = sqlgen::column(facts, resource, field).unwrap();
            let uuid_key = |res: &str| facts["resources"][res]["idKind"] == "uuid";
            let sql_ty = if field == "id" && uuid_key(resource) {
                "CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NOT NULL PRIMARY KEY".to_string()
            } else if field == "id" {
                "BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY".to_string()
            } else {
                let physical = if let Some(target) = base.strip_prefix("Ref<").and_then(|rest| rest.strip_suffix('>')) {
                    constraints.push(format!(
                        "CONSTRAINT `fk_{}_{column}` FOREIGN KEY (`{column}`) REFERENCES `{}` (`id`)",
                        sqlgen::snake(resource),
                        sqlgen::snake(target)
                    ));
                    if uuid_key(target) { "CHAR(36) CHARACTER SET ascii COLLATE ascii_bin".to_string() } else { "BIGINT".to_string() }
                } else if base.starts_with("Enum<") {
                    "VARCHAR(16)".to_string()
                } else if let Some(inner) = base.strip_prefix("Decimal<").and_then(|rest| rest.strip_suffix('>')) {
                    format!("DECIMAL({inner})")
                } else {
                    match base {
                        "Text" | "Email" | "Url" => "VARCHAR(255)".to_string(),
                        "Int" => "BIGINT".to_string(),
                        "Bool" => "TINYINT(1)".to_string(),
                        "Time" => "DATETIME(6)".to_string(),
                        other => panic!("test DDL has no type for {other}"),
                    }
                };
                let enum_default = base
                    .strip_prefix("Enum<")
                    .and_then(|rest| rest.strip_suffix('>'))
                    .and_then(|name| facts["enums"][name][0].as_str())
                    .filter(|_| fd["databaseDefault"] == true)
                    .map(|first| format!(" DEFAULT '{first}'"));
                let default = enum_default.unwrap_or_else(|| if base == "Bool" || base == "Int" { " DEFAULT 0".to_string() } else { String::new() });
                format!("{physical}{}{default}", if ty.ends_with('?') { " NULL" } else { " NOT NULL" })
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

async fn post(addr: std::net::SocketAddr, path: &str, token: Option<&str>, fingerprint: &str, body: &Value) -> Value {
    post_with(addr, path, token, fingerprint, &[], body).await
}

async fn post_with(addr: std::net::SocketAddr, path: &str, token: Option<&str>, fingerprint: &str, headers: &[&str], body: &Value) -> Value {
    let extra: String = headers.iter().map(|header| format!("{header}\r\n")).collect();
    let body = body.to_string();
    let auth = token.map(|token| format!("authorization: Bearer {token}\r\n")).unwrap_or_default();
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nhost: localhost\r\n{auth}x-aip-contract: {fingerprint}\r\n{extra}content-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(std::time::Duration::from_secs(15), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    let text = String::from_utf8(out).unwrap();
    serde_json::from_str(text.split_once("\r\n\r\n").unwrap().1).unwrap_or_else(|_| panic!("not JSON: {text}"))
}

struct Harness {
    addr: std::net::SocketAddr,
    contract: String,
    owner: String,
    other: String,
    admin: MysqlDriver,
    facts: Value,
    backend: Arc<MysqlBackend>,
    /// The runtime account's driver and the deployment fence, for tests that run the managed-job write path in their own transaction.
    runtime: MysqlDriver,
    fence: MysqlDeploymentFence,
    _server: spike_v6_transport::server::Server,
}

impl Harness {
    async fn apply(&self, token: &str, key: &str, request: Value) -> Value {
        post(self.addr, "/apply", Some(token), &self.contract, &json!({"key": key, "request": request})).await
    }
    async fn sql(&self, sql: &str) -> Vec<Vec<Option<String>>> {
        let mut conn = self.admin.pool().get_conn().await.unwrap();
        let rows: Vec<Row> = conn.query(sql).await.unwrap();
        rows.into_iter().map(|row| (0..row.len()).map(|i| row.get::<Option<String>, _>(i).unwrap_or(None)).collect()).collect()
    }
    async fn count(&self, sql: &str) -> i64 {
        self.sql(sql).await[0][0].clone().unwrap().parse().unwrap()
    }
}

async fn harness() -> Harness {
    harness_via(None).await
}

/// `proxy`: a fault proxy the runtime account connects through (the admin connection stays direct).
async fn harness_via(proxy: Option<&MysqlProxy>) -> Harness {
    let seed = [
        "INSERT INTO `{SOURCE}`.`member` (id) VALUES (1), (2)".to_string(),
        "INSERT INTO `{SOURCE}`.`note` (id, owner_id, title, content, version, done, hits) VALUES \
         (10, 1, 'before', 'body', 0, 0, 0), (11, 1, 'second', NULL, 0, 0, 0), (12, 2, 'theirs', NULL, 0, 0, 0)"
            .to_string(),
    ];
    harness_with(DEFINITION, &seed, "SELECT, INSERT, UPDATE, DELETE", proxy).await
}

/// `seed`: SQL run on the business schema before adoption; `{SOURCE}` stands for its name.
async fn harness_with(definition: &str, seed: &[String], source_grants: &str, proxy: Option<&MysqlProxy>) -> Harness {
    harness_with_wire(definition, seed, source_grants, proxy, IdWire::DecimalString).await
}

async fn harness_with_wire(definition: &str, seed: &[String], source_grants: &str, proxy: Option<&MysqlProxy>, wire: IdWire) -> Harness {
    let wire_mode = match wire {
        IdWire::DecimalString => "decimal",
        IdWire::SafeNumber => "safe",
        IdWire::Legacy => panic!("this adopted-product harness uses negotiated ID wires"),
    };
    let admin_url = std::env::var("AIP_TEST_MYSQL_URL").expect("set AIP_TEST_MYSQL_URL to a run-owned MySQL 8.4 container");
    aip_test_support::validate_mysql_admin_url(&admin_url).unwrap_or_else(|reason| panic!("AIP_TEST_MYSQL_URL is unsafe: {reason}"));
    assert!(admin_url.starts_with("mysql://"), "this test targets MySQL 8.4");
    let facts = load_str(definition, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    sqlgen::try_set_schema(META).unwrap();
    let admin = MysqlDriver::connect(&admin_url).await.expect("admin connection");
    let mut setup = admin.pool().get_conn().await.unwrap();
    for schema in [META, SOURCE] {
        setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
    }
    setup.query_drop(format!("CREATE DATABASE `{SOURCE}`")).await.unwrap();
    for statement in ddl_for(&facts) {
        setup.query_drop(&statement).await.unwrap_or_else(|e| panic!("{statement}: {e}"));
    }
    for statement in seed {
        let statement = statement.replace("{SOURCE}", SOURCE);
        setup.query_drop(&statement).await.unwrap_or_else(|e| panic!("{statement}: {e}"));
    }
    let mut mapping = Mapping { schema: SOURCE.into(), tables: Default::default() };
    for (resource, definition) in facts["resources"].as_object().unwrap() {
        let columns =
            definition["fields"].as_object().unwrap().keys().map(|field| (field.clone(), sqlgen::column(&facts, resource, field).unwrap())).collect();
        mapping.tables.insert(resource.clone(), Table { table: sqlgen::snake(resource), columns, shared_pk_without_fk: false });
    }
    // The runtime account may read and write the business tables and the AIP schema, nothing more.
    setup.query_drop("DROP USER IF EXISTS 'aip_t_writer'@'%'").await.unwrap();
    setup.query_drop("CREATE USER 'aip_t_writer'@'%' IDENTIFIED BY 'writer_test_only'").await.unwrap();
    setup.query_drop(format!("GRANT SELECT, INSERT, UPDATE, DELETE ON `{META}`.* TO 'aip_t_writer'@'%'")).await.unwrap();
    setup.query_drop(format!("GRANT {source_grants}, CREATE TEMPORARY TABLES ON `{SOURCE}`.* TO 'aip_t_writer'@'%'")).await.unwrap();
    drop(setup);

    let plan = mysql_adopt::plan_external(&admin_url, META, &facts, &mapping, wire_mode).await.unwrap_or_else(|e| panic!("plan: {e}"));
    let digest = plan["digest"].as_str().unwrap();
    mysql_adopt::adopt_external(&admin_url, META, &facts, &mapping, wire_mode, digest).await.unwrap_or_else(|e| panic!("adopt: {e}"));

    let host = admin_url.split_once('@').unwrap().1.split('/').next().unwrap();
    let runtime_host = proxy.map_or_else(|| host.to_string(), |proxy| proxy.addr.to_string());
    let runtime_url = format!("mysql://aip_t_writer:writer_test_only@{runtime_host}/{SOURCE}");
    let deployment = mysql_adopt::deployment(&runtime_url, META, &facts, &mapping, wire_mode).await.unwrap_or_else(|e| panic!("deployment: {e}"));
    let runtime = MysqlDriver::from_url(&runtime_url).unwrap();
    let fence = MysqlDeploymentFence::new(META, SOURCE, &deployment.source_tables, &deployment.facts_digest, &deployment.structure_digest).unwrap();
    let backend = Arc::new(MysqlBackend::new(runtime.clone(), fence.clone()));
    backend.check_server_profile().await.expect("MySQL 8.4 strict profile");
    let deployed = deployment.facts;
    let contract = spike_v5_sdk::contract_fingerprint_with_all_extensions(&deployed, wire);
    let server = listen_relational(
        deployed.clone(),
        wire,
        "127.0.0.1:0".parse().unwrap(),
        backend.clone(),
        ServerOptions::default(),
        Infrastructure::default(),
        None,
    )
    .await
    .expect("listen");
    let (owner, other) = (server.keys.issue(1, 600), server.keys.issue(2, 600));
    Harness { addr: server.address, contract, owner, other, admin, facts: deployed, backend, runtime, fence, _server: server }
}

const WORKER_ACTION: &str = include_str!("../../../product/tests/fixtures/mysql-worker-action/video-action.aip");

#[tokio::test]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn mysql_worker_action_uses_one_fenced_idempotent_transaction() {
    let harness = harness_with(
        WORKER_ACTION,
        &[
            "INSERT INTO `{SOURCE}`.`member` (id) VALUES (1), (2)".into(),
            "INSERT INTO `{SOURCE}`.`video` (id, owner_id, views) VALUES (10, 1, 0), (11, 2, 0)".into(),
        ],
        "SELECT, INSERT, UPDATE, DELETE",
        None,
    )
    .await;
    let wire = IdWire::DecimalString;
    let now = harness.backend.now().await.unwrap();
    let caller = spike_v2_read::plan::Caller { actor_id: Some(1), now };
    let request = json!({"extension":"Video.view","input":{"id":"10"}});
    let transition = json!({"apply":"Video.increment","target":{"ids":["10"]}});
    let forged_caller = spike_v2_read::plan::Caller { actor_id: Some(2), now: caller.now.clone() };
    let start = harness.backend.begin_worker_write(&harness.facts, "action-ok", &request, &caller, wire).await.unwrap();
    let spike_v2_read::backend::RelationalWorkerWriteStart::New(mut session) = start else { panic!("new key must start a transaction") };
    let applied = session.apply("Video.increment", &transition, &forged_caller, wire).await.unwrap();
    assert_eq!(applied["changed"], json!(["10"]));
    let committed = session.commit(json!({"ok":true,"output":{"count":1},"tags":["Video"]})).await.unwrap();
    assert_eq!(committed["output"]["count"], 1);
    assert_eq!(harness.count(&format!("SELECT views FROM `{SOURCE}`.`video` WHERE id=10")).await, 1);
    assert_eq!(harness.count(&format!("SELECT COUNT(*) FROM `{META}`.`aip_audit` WHERE request_key = 'action-ok'")).await, 1);

    let mut no_grant_facts = harness.facts.clone();
    no_grant_facts["resources"]["Video"]["extensions"]["view"]["access"] = json!({});
    let no_grant = harness.backend.begin_worker_write(&no_grant_facts, "action-no-grant", &request, &caller, wire).await;
    assert_eq!(no_grant.err().unwrap().code, "WIRE.ACCESS_NOT_DECLARED");
    assert_eq!(harness.count(&format!("SELECT views FROM `{SOURCE}`.`video` WHERE id=10")).await, 1);

    let replay = harness.backend.begin_worker_write(&harness.facts, "action-ok", &request, &caller, wire).await.unwrap();
    let spike_v2_read::backend::RelationalWorkerWriteStart::Replay(replay) = replay else { panic!("same request must replay") };
    assert_eq!(replay["replayed"], true);
    assert_eq!(harness.count(&format!("SELECT views FROM `{SOURCE}`.`video` WHERE id=10")).await, 1);
    assert_eq!(harness.count(&format!("SELECT COUNT(*) FROM `{META}`.`aip_audit` WHERE request_key = 'action-ok'")).await, 1);

    let conflicting_request = json!({"extension":"Video.view","input":{"id":"11"}});
    let conflict = harness.backend.begin_worker_write(&harness.facts, "action-ok", &conflicting_request, &caller, wire).await;
    assert_eq!(conflict.err().unwrap().code, "WIRE.IDEMPOTENCY_MISMATCH");
    assert_eq!(
        spike_v4_worker::write::validate_write(&harness.facts, "Video.view", &json!({"id":"10","actor":2}), wire).unwrap_err().code,
        "WIRE.BAD_VALUE"
    );

    let other_owner_request = json!({"apply":"Video.increment","target":{"ids":["11"]}});
    let start = harness.backend.begin_worker_write(&harness.facts, "action-denied", &request, &caller, wire).await.unwrap();
    let spike_v2_read::backend::RelationalWorkerWriteStart::New(mut session) = start else { panic!("new denial case") };
    assert_eq!(session.apply("Video.increment", &other_owner_request, &forged_caller, wire).await.unwrap_err().code, "WIRE.FORBIDDEN");
    drop(session);
    assert_eq!(harness.count(&format!("SELECT views FROM `{SOURCE}`.`video` WHERE id=11")).await, 0);

    let mut deadline_facts = harness.facts.clone();
    // Allow the real DB fence and mutation to finish before deliberately expiring
    // the already-open session. A 10ms deadline races ordinary CI database latency.
    deadline_facts["resources"]["Video"]["extensions"]["view"]["deadlineMs"] = json!(3_000);
    let start = harness.backend.begin_worker_write(&deadline_facts, "action-deadline", &request, &caller, wire).await.unwrap();
    let spike_v2_read::backend::RelationalWorkerWriteStart::New(mut session) = start else { panic!("new rollback case") };
    session.apply("Video.increment", &transition, &caller, wire).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(3_100)).await;
    assert_eq!(session.commit(json!({"ok":true})).await.unwrap_err().code, "WIRE.DEADLINE_EXCEEDED");
    assert_eq!(harness.count(&format!("SELECT views FROM `{SOURCE}`.`video` WHERE id=10")).await, 1);
    assert_eq!(harness.count(&format!("SELECT COUNT(*) FROM `{META}`.`aip_audit` WHERE request_key = 'action-deadline'")).await, 0);
    let retry = harness.backend.begin_worker_write(&harness.facts, "action-deadline", &request, &caller, wire).await.unwrap();
    assert!(matches!(retry, spike_v2_read::backend::RelationalWorkerWriteStart::New(_)));
    drop(retry);

    let start = harness.backend.begin_worker_write(&harness.facts, "action-invalid-output", &request, &caller, wire).await.unwrap();
    let spike_v2_read::backend::RelationalWorkerWriteStart::New(mut session) = start else { panic!("new invalid output case") };
    session.apply("Video.increment", &transition, &caller, wire).await.unwrap();
    let invalid_output = spike_v4_worker::write::validate_write_output(&harness.facts, "Video.view", &json!({"count":11}), wire);
    assert_eq!(invalid_output.unwrap_err().code, "WIRE.OUTPUT_INVALID");
    // The transport returns this validation error without calling commit, so dropping the owned session rolls back.
    drop(session);
    assert_eq!(harness.count(&format!("SELECT views FROM `{SOURCE}`.`video` WHERE id=10")).await, 1);
}

// --- P2 supplement: the real `invoke_write_action` entry decides commit vs rollback ---
//
// The test above drives `session.apply`/`session.commit` by hand and never enters
// `spike_v4_worker::write::invoke_write_action`, so the callback -> output-validation ->
// commit coupling was unverified. The tests below enter the real function with a scripted
// in-process worker peer (no Node/Python subprocess, no HTTP): the peer only replays fixed
// protocol lines, while callback auth, the real validator and the real DB transaction stay.
// Transport (`spike-v6-transport`) calls `session.commit` only when `invoke_write_action`
// returns `Ok`; on `Err` the owned session is dropped and MySQL rolls back. Both tests
// below mirror that decision one-to-one.

/// One scripted worker line per server frame.
type ScriptFn = Box<dyn FnMut(&[Value]) -> Option<String> + Send>;

/// In-process stand-in for the Node/Python worker process: replays fixed protocol lines.
/// Only the peer is scripted; `invoke_write_action`, its validator and the host are real.
struct ScriptedPeer {
    next: u64,
    sent: Vec<Value>,
    next_line: ScriptFn,
}

impl ScriptedPeer {
    fn new(script: impl FnMut(&[Value]) -> Option<String> + Send + 'static) -> Self {
        Self { next: 0, sent: Vec::new(), next_line: Box::new(script) }
    }
}

impl WriteWorker for ScriptedPeer {
    fn next_invoke_id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn read_line<'a>(&'a mut self) -> HostFuture<'a, std::io::Result<Option<String>>> {
        let line = (self.next_line)(&self.sent);
        Box::pin(async move { Ok(line) })
    }

    fn send_before<'a>(&'a mut self, message: &'a Value, _expires: Instant) -> HostFuture<'a, Result<(), Reject>> {
        self.sent.push(message.clone());
        Box::pin(async move { Ok(()) })
    }
}

/// Plays `calls` (apply callbacks) then one `done`, reading the real invoke token/id back
/// from the invoke line the server sent.
fn play(calls: Vec<(String, Value)>, done_output: Option<Value>) -> ScriptedPeer {
    let mut step = 0usize;
    ScriptedPeer::new(move |sent: &[Value]| {
        step += 1;
        let token = sent[0]["token"].clone();
        let invoke = sent[0]["invoke"].clone();
        if step <= calls.len() {
            let (name, input) = &calls[step - 1];
            Some(json!({"type":"call","call":step,"token":token,"op":"apply","name":name,"input":input}).to_string())
        } else if step == calls.len() + 1 {
            done_output.clone().map(|output| json!({"type":"done","invoke":invoke,"output":output}).to_string())
        } else {
            None
        }
    })
}

/// No-database host: applying to ids ["11"] is forbidden, everything else applies.
/// Records the authoritative caller each callback arrived with.
struct FakeHost {
    calls: Vec<(String, Value, Option<i64>)>,
}

impl WriteActionHost for FakeHost {
    fn apply<'a>(&'a mut self, transition: &'a str, request: &'a Value, caller: &'a Caller, _wire: IdWire) -> HostFuture<'a, Result<Value, Reject>> {
        Box::pin(async move {
            self.calls.push((transition.to_string(), request.clone(), caller.actor_id));
            if request["target"]["ids"] == json!(["11"]) {
                return Err(Reject { code: "WIRE.FORBIDDEN", msg: "not yours".into() });
            }
            Ok(json!({"changed": request["target"]["ids"].clone(), "unchanged": []}))
        })
    }
}

/// The validator outcome routes to commit or rollback, without any database.
#[tokio::test]
async fn worker_action_validator_decides_commit_without_database() {
    let facts: Value = load_str(WORKER_ACTION, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    let wire = IdWire::DecimalString;
    let caller = Caller { actor_id: Some(1), now: "2026-10-18T00:00:00Z".into() };
    let input = json!({"id":"10"});

    // Success: one callback and a valid output. Transport commits only on this path.
    let mut host = FakeHost { calls: vec![] };
    let mut peer = play(vec![("Video.increment".to_string(), json!({"ids":["10"]}))], Some(json!({"count":1})));
    let prepared = invoke_write_action(&mut host, &mut peer, &facts, "Video.view", &input, &caller, wire).await;
    assert_eq!(prepared.unwrap().output, json!({"count": 1}));
    assert_eq!(host.calls.len(), 1);
    assert_eq!(host.calls[0].2, Some(1), "the authoritative caller reaches the host, never a peer-forged actor");

    // First callback applied, second forbidden: poisoned, so a later success is refused.
    let mut host = FakeHost { calls: vec![] };
    let mut peer = play(
        vec![("Video.increment".to_string(), json!({"ids":["10"]})), ("Video.increment".to_string(), json!({"ids":["11"]}))],
        Some(json!({"count": 2})),
    );
    let poisoned = invoke_write_action(&mut host, &mut peer, &facts, "Video.view", &input, &caller, wire).await;
    let Err(error) = poisoned else { panic!("a poisoned run must fail") };
    assert_eq!(error.code, "WIRE.EXTENSION_ERROR");
    assert_eq!(host.calls.len(), 2);

    // The real validator rejects the worker output before any commit.
    let mut host = FakeHost { calls: vec![] };
    let mut peer = play(vec![("Video.increment".to_string(), json!({"ids":["10"]}))], Some(json!({"count":11})));
    let invalid = invoke_write_action(&mut host, &mut peer, &facts, "Video.view", &input, &caller, wire).await;
    let Err(error) = invalid else { panic!("an invalid output must fail") };
    assert_eq!(error.code, "WIRE.OUTPUT_INVALID");
    assert_eq!(host.calls.len(), 1);

    // Prefix near-misses of a granted transition never reach the host at all.
    for name in ["Video.incremen", "Video.incrementX", "Video.increment*", "Video.*"] {
        let mut host = FakeHost { calls: vec![] };
        let mut peer = play(vec![(name.to_string(), json!({"ids":["10"]}))], Some(json!({"count":1})));
        let denied = invoke_write_action(&mut host, &mut peer, &facts, "Video.view", &input, &caller, wire).await;
        let Err(error) = denied else { panic!("{name} must fail") };
        assert_eq!(error.code, "WIRE.EXTENSION_ERROR", "{name}");
        assert!(host.calls.is_empty(), "{name} must not touch the database");
    }
}

/// A host whose creates are refused by a unique constraint: `ctx.data.create` answers WIRE.ALREADY_EXISTS.
struct DuplicateHost;

impl WriteActionHost for DuplicateHost {
    fn apply<'a>(&'a mut self, transition: &'a str, request: &'a Value, _caller: &'a Caller, _wire: IdWire) -> HostFuture<'a, Result<Value, Reject>> {
        Box::pin(async move {
            assert_eq!(transition, "create.Video");
            assert_eq!(request, &json!({"atomic":[{"create":"Video","values":{}}]}));
            Err(Reject { code: "WIRE.ALREADY_EXISTS", msg: "unique".into() })
        })
    }
}

/// One refused `ctx.data.create`, then the extension ends with `error_code` (or with a value when it is `None`).
fn play_refused_create(error_code: Option<&'static str>) -> ScriptedPeer {
    let mut step = 0usize;
    ScriptedPeer::new(move |sent: &[Value]| {
        step += 1;
        let (token, invoke) = (sent[0]["token"].clone(), sent[0]["invoke"].clone());
        match step {
            1 => Some(json!({"type":"call","call":1,"token":token,"op":"create","name":"Video","input":{"values":{}}}).to_string()),
            2 => Some(
                match error_code {
                    Some(code) => json!({"type":"done","invoke":invoke,"error":{"code":code,"message":code}}),
                    None => json!({"type":"done","invoke":invoke,"output":{"count":1}}),
                }
                .to_string(),
            ),
            _ => None,
        }
    })
}

/// A create the unique constraint refused ends the call with WIRE.ALREADY_EXISTS when the extension passes it on, and with WIRE.CONFLICT when
/// the extension asks the caller to send it again; anything else (a failing extension, a success after the refusal) stays an extension error.
#[tokio::test]
async fn a_refused_create_reaches_the_caller_only_as_the_extension_passes_it_on() {
    let mut facts: Value = load_str(WORKER_ACTION, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    facts["resources"]["Video"]["extensions"]["view"]["access"]["create.Video"] = json!({});
    let caller = Caller { actor_id: Some(1), now: "2026-10-18T00:00:00Z".into() };
    let input = json!({"id":"10"});
    for (ends_with, want) in [
        (Some("WIRE.ALREADY_EXISTS"), "WIRE.ALREADY_EXISTS"),
        (Some("WIRE.CONFLICT"), "WIRE.CONFLICT"),
        (Some("WIRE.BAD_VALUE"), "WIRE.EXTENSION_ERROR"),
        (Some("WIRE.RETRY_LATER"), "WIRE.EXTENSION_ERROR"),
        (None, "WIRE.EXTENSION_ERROR"),
    ] {
        let mut peer = play_refused_create(ends_with);
        let outcome = invoke_write_action(&mut DuplicateHost, &mut peer, &facts, "Video.view", &input, &caller, IdWire::DecimalString).await;
        let Err(error) = outcome else { panic!("{ends_with:?}: a refused create never commits") };
        assert_eq!(error.code, want, "{ends_with:?}");
        assert_eq!(peer.sent[1]["error"]["code"], "WIRE.ALREADY_EXISTS", "must reach the host's unique refusal");
    }

    // Boolean grants are malformed, not an alternative spelling of an enabled grant.
    facts["resources"]["Video"]["extensions"]["view"]["access"]["create.Video"] = json!(true);
    let mut peer = play_refused_create(Some("WIRE.ALREADY_EXISTS"));
    let outcome = invoke_write_action(&mut DuplicateHost, &mut peer, &facts, "Video.view", &input, &caller, IdWire::DecimalString).await;
    let Err(error) = outcome else { panic!("malformed grant must not commit") };
    assert_eq!(error.code, "WIRE.EXTENSION_ERROR");
    assert_eq!(peer.sent[1]["error"]["code"], "WIRE.ACCESS_NOT_DECLARED");
}

/// The real fenced session behind the real entry point: validated output commits the same
/// transaction, a poisoned or invalid run rolls everything back on drop.
struct CouplingHost {
    session: Box<dyn RelationalWorkerWrite>,
}

impl WriteActionHost for CouplingHost {
    fn apply<'a>(&'a mut self, transition: &'a str, request: &'a Value, caller: &'a Caller, wire: IdWire) -> HostFuture<'a, Result<Value, Reject>> {
        Box::pin(async move { self.session.apply(transition, request, caller, wire).await })
    }
}

#[tokio::test]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn mysql_write_action_coupling_commits_or_rolls_back_same_transaction() {
    let _turn = SERIAL.lock().await;
    let harness = harness_with(
        WORKER_ACTION,
        &[
            "INSERT INTO `{SOURCE}`.`member` (id) VALUES (1), (2)".into(),
            "INSERT INTO `{SOURCE}`.`video` (id, owner_id, views) VALUES (10, 1, 0), (11, 2, 0)".into(),
        ],
        "SELECT, INSERT, UPDATE, DELETE",
        None,
    )
    .await;
    let wire = IdWire::DecimalString;
    let now = harness.backend.now().await.unwrap();
    let caller = Caller { actor_id: Some(1), now };
    let request = json!({"extension":"Video.view","input":{"id":"10"}});
    let views = |id: i64| format!("SELECT views FROM `{SOURCE}`.`video` WHERE id = {id}");
    let idem = |key: &str| format!("SELECT COUNT(*) FROM `{META}`.`aip_idem` WHERE idem_key = '{key}'");
    let audit = |key: &str| format!("SELECT COUNT(*) FROM `{META}`.`aip_audit` WHERE request_key = '{key}'");
    let total_audit = format!("SELECT COUNT(*) FROM `{META}`.`aip_audit`");

    // Success through the real entry point: the validated output commits the same transaction.
    let start = harness.backend.begin_worker_write(&harness.facts, "couple-ok", &request, &caller, wire).await.unwrap();
    let spike_v2_read::backend::RelationalWorkerWriteStart::New(session) = start else { panic!("new key must start a transaction") };
    let mut host = CouplingHost { session };
    let mut peer = play(vec![("Video.increment".to_string(), json!({"ids":["10"]}))], Some(json!({"count":1})));
    let prepared = invoke_write_action(&mut host, &mut peer, &harness.facts, "Video.view", &request["input"], &caller, wire).await.unwrap();
    assert_eq!(prepared.output, json!({"count": 1}));
    let total_before = harness.count(&total_audit).await;
    let committed = host.session.commit(json!({"ok":true,"output":prepared.output,"tags":["Video"]})).await.unwrap();
    assert_eq!(committed["output"]["count"], 1);
    assert_eq!(harness.count(&views(10)).await, 1);
    assert_eq!(harness.count(&idem("couple-ok")).await, 1);
    assert_eq!(harness.count(&audit("couple-ok")).await, 1);
    assert_eq!(harness.count(&total_audit).await, total_before + 1);

    // First callback applied, second forbidden: dropping the session undoes both writes.
    let total_before = harness.count(&total_audit).await;
    let start = harness.backend.begin_worker_write(&harness.facts, "couple-poison", &request, &caller, wire).await.unwrap();
    let spike_v2_read::backend::RelationalWorkerWriteStart::New(session) = start else { panic!("poison case must start a transaction") };
    let mut host = CouplingHost { session };
    let mut peer = play(
        vec![("Video.increment".to_string(), json!({"ids":["10"]})), ("Video.increment".to_string(), json!({"ids":["11"]}))],
        Some(json!({"count":2})),
    );
    let poisoned = invoke_write_action(&mut host, &mut peer, &harness.facts, "Video.view", &request["input"], &caller, wire).await;
    let Err(error) = poisoned else { panic!("a poisoned run must fail") };
    assert_eq!(error.code, "WIRE.EXTENSION_ERROR");
    drop(host);
    assert_eq!(harness.count(&views(10)).await, 1, "the first callback's write was undone too");
    assert_eq!(harness.count(&views(11)).await, 0);
    assert_eq!(harness.count(&idem("couple-poison")).await, 0);
    assert_eq!(harness.count(&audit("couple-poison")).await, 0);
    assert_eq!(harness.count(&total_audit).await, total_before);

    // The real validator rejects the worker output before commit: nothing is kept.
    let total_before = harness.count(&total_audit).await;
    let start = harness.backend.begin_worker_write(&harness.facts, "couple-invalid", &request, &caller, wire).await.unwrap();
    let spike_v2_read::backend::RelationalWorkerWriteStart::New(session) = start else { panic!("invalid case must start a transaction") };
    let mut host = CouplingHost { session };
    let mut peer = play(vec![("Video.increment".to_string(), json!({"ids":["10"]}))], Some(json!({"count":11})));
    let invalid = invoke_write_action(&mut host, &mut peer, &harness.facts, "Video.view", &request["input"], &caller, wire).await;
    let Err(error) = invalid else { panic!("an invalid output must fail") };
    assert_eq!(error.code, "WIRE.OUTPUT_INVALID");
    drop(host);
    assert_eq!(harness.count(&views(10)).await, 1);
    assert_eq!(harness.count(&views(11)).await, 0);
    assert_eq!(harness.count(&idem("couple-invalid")).await, 0);
    assert_eq!(harness.count(&audit("couple-invalid")).await, 0);
    assert_eq!(harness.count(&total_audit).await, total_before);

    // Prefix near-misses and wildcards of a granted transition are rejected at both entry points
    // (real invoke_write_action entry and real session.apply) and leave DB views/idem/audit untouched.
    for name in ["Video.incremen", "Video.incrementX", "Video.increment*", "Video.*"] {
        // 1. Rejected at the real entry point with a real session behind it.
        let total_before = harness.count(&total_audit).await;
        let key_entry = format!("couple-prefix-entry-{}", name.replace('.', "-").replace('*', "wild"));
        let start = harness.backend.begin_worker_write(&harness.facts, &key_entry, &request, &caller, wire).await.unwrap();
        let spike_v2_read::backend::RelationalWorkerWriteStart::New(session) = start else { panic!("prefix entry case must start a transaction") };
        let mut host = CouplingHost { session };
        let mut peer = play(vec![(name.to_string(), json!({"ids":["10"]}))], Some(json!({"count":1})));
        let denied = invoke_write_action(&mut host, &mut peer, &harness.facts, "Video.view", &request["input"], &caller, wire).await;
        let Err(error) = denied else { panic!("{name} entry must fail") };
        assert_eq!(error.code, "WIRE.EXTENSION_ERROR", "{name} entry error code");
        drop(host);
        assert_eq!(harness.count(&views(10)).await, 1, "{name} entry views untouched");
        assert_eq!(harness.count(&views(11)).await, 0, "{name} entry views untouched");
        assert_eq!(harness.count(&idem(&key_entry)).await, 0, "{name} entry idem empty");
        assert_eq!(harness.count(&audit(&key_entry)).await, 0, "{name} entry audit empty");
        assert_eq!(harness.count(&total_audit).await, total_before, "{name} entry total audit untouched");

        // 2. Rejected at the real session apply directly.
        let total_before = harness.count(&total_audit).await;
        let key_session = format!("couple-prefix-sess-{}", name.replace('.', "-").replace('*', "wild"));
        let start = harness.backend.begin_worker_write(&harness.facts, &key_session, &request, &caller, wire).await.unwrap();
        let spike_v2_read::backend::RelationalWorkerWriteStart::New(mut session) = start else {
            panic!("prefix session case must start a transaction")
        };
        let forged_transition = json!({"apply": name, "target": {"ids": ["10"]}});
        let err = session.apply(name, &forged_transition, &caller, wire).await.unwrap_err();
        assert_eq!(err.code, "WIRE.ACCESS_NOT_DECLARED", "{name} session grant expansion");
        drop(session);
        assert_eq!(harness.count(&views(10)).await, 1, "{name} session views untouched");
        assert_eq!(harness.count(&views(11)).await, 0, "{name} session views untouched");
        assert_eq!(harness.count(&idem(&key_session)).await, 0, "{name} session idem empty");
        assert_eq!(harness.count(&audit(&key_session)).await, 0, "{name} session audit empty");
        assert_eq!(harness.count(&total_audit).await, total_before, "{name} session total audit untouched");
    }
}

/// One-shot MySQL fault injection between the server's runtime account and the database. Faults fire on the first matching
/// COM_QUERY and every later connection passes through untouched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// COMMIT is swallowed and both sides are closed: the server never saw it and rolls the transaction back.
    CutOnCommit,
    /// COMMIT reaches the server, which commits; the reply is dropped and both sides are closed.
    DropAckAfterCommit,
    /// The statement containing this text is swallowed and both sides are closed: nothing of the write is committed.
    CutOnStatement(&'static str),
}

struct MysqlProxy {
    addr: std::net::SocketAddr,
    armed: Arc<std::sync::Mutex<Option<Fault>>>,
}

impl MysqlProxy {
    async fn start(target: std::net::SocketAddr) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let armed: Arc<std::sync::Mutex<Option<Fault>>> = Arc::default();
        let shared = armed.clone();
        tokio::spawn(async move {
            loop {
                let Ok((client, _)) = listener.accept().await else { return };
                tokio::spawn(Self::connection(client, target, shared.clone()));
            }
        });
        Self { addr, armed }
    }

    fn arm(&self, fault: Fault) {
        *self.armed.lock().unwrap() = Some(fault);
    }

    fn take(armed: &std::sync::Mutex<Option<Fault>>, wanted: impl Fn(Fault) -> bool) -> bool {
        let mut slot = armed.lock().unwrap();
        if slot.is_some_and(wanted) {
            *slot = None;
            true
        } else {
            false
        }
    }

    async fn connection(client: TcpStream, target: std::net::SocketAddr, armed: Arc<std::sync::Mutex<Option<Fault>>>) {
        let Ok(server) = TcpStream::connect(target).await else { return };
        let (mut client_read, mut client_write) = client.into_split();
        let (mut server_read, mut server_write) = server.into_split();
        let drop_ack = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let forward = {
            let (armed, drop_ack) = (armed.clone(), drop_ack.clone());
            async move {
                let mut buf = vec![0u8; 65536];
                loop {
                    let Ok(n) = client_read.read(&mut buf).await else { return };
                    if n == 0 {
                        return;
                    }
                    // Packets are 3 length bytes, 1 sequence byte and the payload; a command payload starts with its command byte.
                    let (mut at, mut commit, mut statement) = (0usize, false, String::new());
                    while at + 4 < n {
                        let len = usize::from(buf[at]) | usize::from(buf[at + 1]) << 8 | usize::from(buf[at + 2]) << 16;
                        if at + 4 + len > n {
                            break;
                        }
                        // COM_QUERY (0x03) carries text; the driver prepares statements with COM_STMT_PREPARE (0x16).
                        if matches!(buf[at + 4], 0x03 | 0x16) {
                            let text = String::from_utf8_lossy(&buf[at + 5..at + 4 + len]).to_string();
                            if buf[at + 4] == 0x03 && text.trim().eq_ignore_ascii_case("COMMIT") {
                                commit = true;
                            }
                            statement.push_str(&text);
                        }
                        at += 4 + len;
                    }
                    if commit && Self::take(&armed, |f| f == Fault::CutOnCommit) {
                        return;
                    }
                    if !statement.is_empty() && Self::take(&armed, |f| matches!(f, Fault::CutOnStatement(text) if statement.contains(text))) {
                        return;
                    }
                    if commit && Self::take(&armed, |f| f == Fault::DropAckAfterCommit) {
                        drop_ack.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                    if server_write.write_all(&buf[..n]).await.is_err() {
                        return;
                    }
                }
            }
        };
        let backward = async move {
            let mut buf = vec![0u8; 65536];
            loop {
                let Ok(n) = server_read.read(&mut buf).await else { return };
                if n == 0 || drop_ack.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                if client_write.write_all(&buf[..n]).await.is_err() {
                    return;
                }
            }
        };
        // Either direction ending closes both: the dropped halves reset the sockets.
        tokio::select! { _ = forward => {}, _ = backward => {} }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_apply_is_atomic_idempotent_audited_and_fenced() {
    let _turn = SERIAL.lock().await;
    let h = harness().await;
    let meta = |table: &str| format!("`{META}`.`{table}`");

    // A patch with an expectation, effects and the journal in one transaction.
    let edit = json!({"apply": "Note.edit", "target": {"ids": ["10"]}, "values": {"title": "새 제목", "amount": "123.45"}, "expect": {"version": 0}});
    let done = h.apply(&h.owner, "edit-1", edit.clone()).await;
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["changed"], json!(["10"]));
    assert_eq!(done["tags"], json!(["Log", "Note"]));
    let rows = h.sql(&format!("SELECT title, content, version, amount FROM `{SOURCE}`.`note` WHERE id = 10")).await;
    assert_eq!(
        rows[0],
        [Some("새 제목".into()), Some("body".into()), Some("1".into()), Some("123.45".into())],
        "content is untouched by a partial patch"
    );
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`log` WHERE title = '새 제목'")).await, 1, "create effect");
    assert_eq!(
        h.count(&format!("SELECT COUNT(*) FROM {} WHERE topic = 'note.edited' AND recipient_id = '1' AND source_id = '10'", meta("aip_outbox")))
            .await,
        1,
        "notify effect"
    );
    let audit = h
        .sql(&format!(
            "SELECT actor_id, via, request_key, resource, transition, target_id, CAST(before_values AS CHAR), CAST(after_values AS CHAR) FROM {}",
            meta("aip_audit")
        ))
        .await;
    assert_eq!(audit.len(), 1);
    assert_eq!(
        &audit[0][..6],
        &[Some("1".into()), Some("apply".into()), Some("edit-1".into()), Some("Note".into()), Some("edit".into()), Some("10".into())]
    );
    let (before, after): (Value, Value) =
        (serde_json::from_str(audit[0][6].as_ref().unwrap()).unwrap(), serde_json::from_str(audit[0][7].as_ref().unwrap()).unwrap());
    assert_eq!((before["title"].clone(), before["version"].clone()), (json!("before"), json!(0)), "{before}");
    assert_eq!((after["title"].clone(), after["version"].clone(), after["amount"].clone()), (json!("새 제목"), json!(1), json!("123.45")), "{after}");

    // The same key replays the stored result and writes nothing; another request on the key is refused.
    let replay = h.apply(&h.owner, "edit-1", edit.clone()).await;
    assert_eq!((replay["ok"].clone(), replay["replayed"].clone(), replay["changed"].clone()), (json!(true), json!(true), json!(["10"])), "{replay}");
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`log`")).await, 1);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM {}", meta("aip_audit"))).await, 1);
    let mut other_request = edit.clone();
    other_request["values"]["title"] = json!("다른");
    assert_eq!(h.apply(&h.owner, "edit-1", other_request).await["code"], "WIRE.IDEMPOTENCY_MISMATCH");
    let status = post(h.addr, "/status", Some(&h.owner), &h.contract, &json!({"key": "edit-1", "request": edit})).await;
    assert_eq!((status["ok"].clone(), status["replayed"].clone()), (json!(true), json!(true)), "{status}");
    assert_eq!(post(h.addr, "/status", Some(&h.owner), &h.contract, &json!({"key": "never", "request": {}})).await["code"], "WIRE.NOT_FOUND");

    // A stale expectation matches nothing: the whole write is cancelled, including its effects and journal row.
    let stale = json!({"apply": "Note.edit", "target": {"ids": ["10"]}, "values": {"title": "stale"}, "expect": {"version": 0}});
    let rejected = h.apply(&h.owner, "edit-stale", stale).await;
    assert_eq!(rejected["code"], "WIRE.CONFLICT", "{rejected}");
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`log`")).await, 1, "effects rolled back");
    assert_eq!(
        h.count(&format!("SELECT COUNT(*) FROM {} WHERE idem_key = 'edit-stale'", meta("aip_idem"))).await,
        0,
        "no journal row for a failed write"
    );
    assert_eq!(h.count(&format!("SELECT version FROM `{SOURCE}`.`note` WHERE id = 10")).await, 1);

    // Authorization, values and the declared limits are decided before anything is written.
    let theirs = json!({"apply": "Note.edit", "target": {"ids": ["12"]}, "values": {"title": "x"}, "expect": {"version": 0}});
    assert_eq!(h.apply(&h.owner, "edit-theirs", theirs).await["code"], "WIRE.FORBIDDEN");
    for (values, code) in
        [(json!({"title": "123456789"}), "WIRE.BAD_VALUE"), (json!({"title": null}), "WIRE.BAD_VALUE"), (json!({}), "WIRE.BAD_VALUE")]
    {
        let request = json!({"apply": "Note.edit", "target": {"ids": ["10"]}, "values": values, "expect": {"version": 1}});
        assert_eq!(h.apply(&h.owner, &format!("bad-{code}-{values}"), request).await["code"], code, "{values}");
    }
    let hidden = json!({"apply": "Note.edit", "target": {"ids": ["999"]}, "values": {"title": "x"}, "expect": {"version": 0}});
    assert_eq!(h.apply(&h.owner, "edit-missing", hidden).await["code"], "WIRE.MISSING_TARGET");

    // The commit-time check sees exactly the rows this transaction wrote.
    let blocked = json!({"apply": "Note.edit", "target": {"ids": ["10"]}, "values": {"title": "blocked"}, "expect": {"version": 1}});
    let failed = h.apply(&h.owner, "edit-blocked", blocked).await;
    assert_eq!(failed["code"], "WIRE.CHECK_FAILED", "{failed}");
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`note` WHERE title = 'blocked'")).await, 0);

    // Repeat-unchanged, bulk and the other direction.
    let finish = json!({"apply": "Note.finish", "target": {"ids": ["10", "11"]}});
    let first = h.apply(&h.owner, "finish-1", finish.clone()).await;
    assert_eq!((first["changed"].clone(), first["unchanged"].clone()), (json!(["10", "11"]), json!([])), "{first}");
    let again = h.apply(&h.owner, "finish-2", finish).await;
    assert_eq!((again["changed"].clone(), again["unchanged"].clone()), (json!([]), json!(["10", "11"])), "{again}");
    assert_eq!(h.apply(&h.owner, "reopen-1", json!({"apply": "Note.reopen", "target": {"ids": ["10"]}})).await["changed"], json!(["10"]));

    // Bounded increment: the declared range stops the sixth hit and the failed one changes nothing.
    for n in 1..=5 {
        let hit = h.apply(&h.owner, &format!("hit-{n}"), json!({"apply": "Note.hit", "target": {"ids": ["12"]}})).await;
        assert_eq!(hit["ok"], true, "{n}: {hit}");
    }
    let over = h.apply(&h.owner, "hit-6", json!({"apply": "Note.hit", "target": {"ids": ["12"]}})).await;
    assert_eq!(over["code"], "WIRE.BAD_VALUE", "{over}");
    assert_eq!(h.count(&format!("SELECT hits FROM `{SOURCE}`.`note` WHERE id = 12")).await, 5);

    // Bundles: create then act, in one transaction; a refusal anywhere undoes the lot.
    let bundle = json!({"atomic": [
        {"create": "Note", "values": {"owner": "1", "title": "made", "content": "c"}},
        {"apply": "Note.hit", "target": {"created": 0}},
    ]});
    let made = h.apply(&h.owner, "bundle-1", bundle.clone()).await;
    assert_eq!(made["ok"], true, "{made}");
    let new_id = made["created"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(made["created"][0]["resource"], "Note");
    assert_eq!(made["applied"][0]["changed"], json!([new_id]));
    assert_eq!(
        made["ops"],
        json!([
            {"kind":"create","applied":[0,0],"created":[0,1]},
            {"kind":"apply","applied":[0,1],"created":[1,1]}
        ])
    );
    let replay = h.apply(&h.owner, "bundle-1", bundle).await;
    assert_eq!(replay["created"], made["created"]);
    assert_eq!(replay["applied"], made["applied"]);
    assert_eq!(h.count(&format!("SELECT hits FROM `{SOURCE}`.`note` WHERE id = {new_id}")).await, 1);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`note` WHERE id = {new_id} AND title = 'made' AND owner_id = 1")).await, 1);
    let forged_owner = json!({"atomic": [{"create": "Note", "values": {"owner": "2", "title": "forged"}}]});
    // Member has no row-read policy, so another member is not a row the caller may point at: same answer as a missing row.
    assert_eq!(h.apply(&h.owner, "bundle-forged", forged_owner).await["code"], "WIRE.MISSING_TARGET");
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`note` WHERE title = 'forged'")).await, 0, "a refused create leaves no row");
    let half = json!({"atomic": [
        {"apply": "Note.hit", "target": {"ids": ["10"]}},
        {"create": "Note", "values": {"owner": "2", "title": "denied"}},
    ]});
    let hits_before = h.count(&format!("SELECT hits FROM `{SOURCE}`.`note` WHERE id = 10")).await;
    assert_eq!(h.apply(&h.owner, "bundle-half", half).await["code"], "WIRE.MISSING_TARGET");
    assert_eq!(h.count(&format!("SELECT hits FROM `{SOURCE}`.`note` WHERE id = 10")).await, hits_before, "the first operation was undone too");

    // Malformed later items are refused before an earlier business operation is judged.
    // The first target is missing, so sequential execution would return MISSING_TARGET instead.
    let malformed = json!({"atomic": [
        {"apply": "Note.hit", "target": {"ids": ["999999"]}},
        {"apply": "Note.hit", "target": {"ids": ["10", "10"]}},
    ]});
    assert_eq!(h.apply(&h.owner, "bundle-preflight", malformed).await["code"], "WIRE.DUPLICATE_TARGET");
    assert_eq!(h.count(&format!("SELECT hits FROM `{SOURCE}`.`note` WHERE id = 10")).await, hits_before);

    // An undeclared compose is refused by the shared request planner.
    let compose = h.apply(&h.owner, "compose-1", json!({"compose": "Note", "steps": []})).await;
    assert_eq!(compose["code"], "WIRE.NOT_EXPOSED", "{compose}");

    // The runtime role cannot rewrite the audit trail.
    let mut conn = h.admin.pool().get_conn().await.unwrap();
    assert!(conn.query_drop(format!("UPDATE {} SET via = 'x'", meta("aip_audit"))).await.is_err(), "audit rows are append-only");
    assert!(conn.query_drop(format!("DELETE FROM {}", meta("aip_audit"))).await.is_err(), "audit rows are append-only");

    // Drift closes the write path as it does the read path, and writes nothing.
    conn.query_drop(format!("ALTER TABLE `{SOURCE}`.`log` MODIFY `title` VARCHAR(254) NOT NULL")).await.unwrap();
    let drifted = h.apply(&h.owner, "after-drift", json!({"apply": "Note.hit", "target": {"ids": ["11"]}})).await;
    assert_eq!(drifted["code"], "WIRE.DEPLOYMENT_CHANGED", "{drifted}");
    assert_eq!(h.count(&format!("SELECT hits FROM `{SOURCE}`.`note` WHERE id = 11")).await, 0);
    conn.query_drop(format!("ALTER TABLE `{SOURCE}`.`log` MODIFY `title` VARCHAR(255) NOT NULL")).await.unwrap();
    assert_eq!(h.apply(&h.owner, "after-restore", json!({"apply": "Note.hit", "target": {"ids": ["11"]}})).await["ok"], true);
    let _ = &h.other;
}

/// Concurrent writers: a capacity limit that two requests race for, increments that must not overwrite each other, a key
/// sent many times at once, and an expectation only one writer can meet.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_concurrent_writes_keep_capacity_counters_and_keys_exact() {
    let _turn = SERIAL.lock().await;
    let h = Arc::new(harness().await);
    let note = |id: i64| format!("`{SOURCE}`.`note` WHERE id = {id}");

    // Capacity: owner 1 may hold at most 2 open notes. Three finished notes are reopened at once, several rounds.
    h.sql(&format!("INSERT INTO `{SOURCE}`.`note` (id, owner_id, title, done) VALUES (13, 1, 'third', 0)")).await;
    for round in 0..5 {
        h.sql(&format!("UPDATE `{SOURCE}`.`note` SET done = 1 WHERE owner_id = 1")).await;
        let mut joins = vec![];
        for id in [10, 11, 13] {
            let h = h.clone();
            joins.push(tokio::spawn(async move {
                h.apply(&h.owner, &format!("reopen-{round}-{id}"), json!({"apply": "Note.reopen", "target": {"ids": [id.to_string()]}})).await
            }));
        }
        let mut answers = vec![];
        for join in joins {
            answers.push(join.await.unwrap());
        }
        let ok = answers.iter().filter(|a| a["ok"] == true).count();
        let refused = answers.iter().filter(|a| a["code"] == "WIRE.INVARIANT_VIOLATED").count();
        assert_eq!((ok, refused), (2, 1), "round {round}: {answers:?}");
        assert_eq!(
            h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`note` WHERE owner_id = 1 AND done = 0")).await,
            2,
            "round {round}: never above the limit"
        );
    }

    // Counters: eight concurrent hits on a row capped at 5 end at exactly 5; none is lost, none overshoots.
    h.sql(&format!("UPDATE `{SOURCE}`.`note` SET hits = 0 WHERE id = 12")).await;
    let mut joins = vec![];
    for n in 0..8 {
        let h = h.clone();
        joins.push(tokio::spawn(async move {
            h.apply(&h.other, &format!("hit-race-{n}"), json!({"apply": "Note.hit", "target": {"ids": ["12"]}})).await
        }));
    }
    let mut ok = 0;
    for join in joins {
        let answer = join.await.unwrap();
        if answer["ok"] == true {
            ok += 1;
        } else {
            assert_eq!(answer["code"], "WIRE.BAD_VALUE", "{answer}");
        }
    }
    assert_eq!(ok, 5);
    assert_eq!(h.count(&format!("SELECT hits FROM {}", note(12))).await, 5);

    // One key sent six times at once: executed once, the rest replay it.
    h.sql(&format!("UPDATE `{SOURCE}`.`note` SET version = 0, title = 'start' WHERE id = 10")).await;
    let before_logs = h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`log`")).await;
    let request = json!({"apply": "Note.edit", "target": {"ids": ["10"]}, "values": {"title": "once"}, "expect": {"version": 0}});
    let mut joins = vec![];
    for _ in 0..6 {
        let (h, request) = (h.clone(), request.clone());
        joins.push(tokio::spawn(async move { h.apply(&h.owner, "same-key", request).await }));
    }
    let mut fresh = 0;
    for join in joins {
        let answer = join.await.unwrap();
        assert_eq!(answer["ok"], true, "{answer}");
        if answer["replayed"] != true {
            fresh += 1;
        }
    }
    assert_eq!(fresh, 1, "exactly one execution");
    assert_eq!(h.count(&format!("SELECT version FROM {}", note(10))).await, 1);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`log`")).await, before_logs + 1, "the create effect ran once");
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{META}`.`aip_audit` WHERE request_key = 'same-key'")).await, 1);

    // An expectation only one writer can meet: the others see the changed version and are cancelled.
    h.sql(&format!("UPDATE `{SOURCE}`.`note` SET version = 0 WHERE id = 11")).await;
    let mut joins = vec![];
    for n in 0..6 {
        let h = h.clone();
        let request = json!({"apply": "Note.edit", "target": {"ids": ["11"]}, "values": {"title": format!("t{n}")}, "expect": {"version": 0}});
        joins.push(tokio::spawn(async move { h.apply(&h.owner, &format!("expect-race-{n}"), request).await }));
    }
    let mut winners = 0;
    for join in joins {
        let answer = join.await.unwrap();
        if answer["ok"] == true {
            winners += 1;
        } else {
            assert_eq!(answer["code"], "WIRE.CONFLICT", "{answer}");
        }
    }
    assert_eq!(winners, 1);
    assert_eq!(h.count(&format!("SELECT version FROM {}", note(11))).await, 1);
}

/// The three ways a connection can fail around COMMIT, and what each lets the client conclude (WBS 7.2.1.2 gate W4).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_connection_loss_around_commit_is_reported_by_what_could_have_happened() {
    let _turn = SERIAL.lock().await;
    let admin_url = std::env::var("AIP_TEST_MYSQL_URL").expect("set AIP_TEST_MYSQL_URL");
    let target = admin_url.split_once('@').unwrap().1.split('/').next().unwrap().parse().unwrap();
    let proxy = MysqlProxy::start(target).await;
    let h = harness_via(Some(&proxy)).await;
    let hit = |id: &str| json!({"apply": "Note.hit", "target": {"ids": [id]}});
    let hits = |id: i64| format!("SELECT hits FROM `{SOURCE}`.`note` WHERE id = {id}");
    let journal = |key: &str| format!("SELECT COUNT(*) FROM `{META}`.`aip_idem` WHERE idem_key = '{key}'");

    // The statement is cut before COMMIT: nothing committed and the client may simply send the same key again.
    proxy.arm(Fault::CutOnStatement("UPDATE"));
    let cut = h.apply(&h.owner, "w4-c", hit("11")).await;
    assert_eq!(cut["code"], "WIRE.DB_UNAVAILABLE", "{cut}");
    assert_eq!((h.count(&hits(11)).await, h.count(&journal("w4-c")).await), (0, 0));
    let retried = h.apply(&h.owner, "w4-c", hit("11")).await;
    assert_eq!((retried["ok"].clone(), retried["replayed"].clone()), (json!(true), Value::Null), "{retried}");
    assert_eq!(h.count(&hits(11)).await, 1);

    // COMMIT never reaches the server: the connection drop rolls the transaction back, yet the client cannot know that.
    proxy.arm(Fault::CutOnCommit);
    let unknown = h.apply(&h.owner, "w4-a", hit("11")).await;
    assert_eq!(unknown["code"], "WIRE.COMMIT_UNKNOWN", "{unknown}");
    assert_eq!((h.count(&hits(11)).await, h.count(&journal("w4-a")).await), (1, 0), "server rolled back");
    let resolved = h.apply(&h.owner, "w4-a", hit("11")).await;
    assert_eq!(resolved["ok"], true, "{resolved}");
    assert_eq!(h.count(&hits(11)).await, 2, "the retry did the write");

    // The server commits and the acknowledgement is lost: the same key replays the committed result and writes nothing more.
    proxy.arm(Fault::DropAckAfterCommit);
    let lost = h.apply(&h.owner, "w4-b", hit("11")).await;
    assert_eq!(lost["code"], "WIRE.COMMIT_UNKNOWN", "{lost}");
    assert_eq!((h.count(&hits(11)).await, h.count(&journal("w4-b")).await), (3, 1), "server committed");
    let replayed = h.apply(&h.owner, "w4-b", hit("11")).await;
    assert_eq!(
        (replayed["ok"].clone(), replayed["replayed"].clone(), replayed["changed"].clone()),
        (json!(true), json!(true), json!(["11"])),
        "{replayed}"
    );
    assert_eq!(h.count(&hits(11)).await, 3, "no second effect");
}

const TEAMS: &str = r#"
enum Role { OWNER, MEMBER }
enum RequestState { PENDING, APPROVED }
resource User { fields { id: Uuid; name: Text(1..20) } rows read when true }
actor User
resource Team { fields { id: Uuid; name: Text(1..20) } rows read when true }
resource Membership { fields { id: Uuid; team: Team; user: User; role: Role } rows read when true }
predicate ownerOf(u: User, t: Team) = exists Membership where team = t and user = u and role = OWNER
predicate slotTaken(s: Slot) = exists Booking where slot = s
resource Flag { fields { id: Uuid; post: Post; raised: Bool default database } rows read when false }
resource Post {
  fields { id: Uuid; team: Team; author: User; title: Text(1..20); pinned: Bool default database; likes: Int default database }
  rows read when true
  transition pin { from pinned = false; allow ownerOf(actor, team); to pinned = true
    update many Flag maxRows 3 where post = this.id and raised = true { raised = false } }
  transition like { from true; allow actor != null; to likes = likes + 1 }
  expose apply pin { target id; bulk maxRows 5 }
  expose apply like { target id; bulk maxRows 5 }
  unique author, title
  expose create { allow author = actor; fields team, author, title }
  expose read { select id, title, pinned, likes; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
resource Slot { fields { id: Uuid; name: Text(1..20) } rows read when true }
resource Booking { fields { id: Uuid; slot: Slot; user: User } rows read when true }
resource Request {
  fields { id: Uuid; slot: Slot; user: User; state: RequestState default database }
  rows read when true
  transition approve { from state = PENDING; allow not slotTaken(slot)
    to state = APPROVED
    create Booking { slot = this.slot; user = this.user } }
  expose apply approve { target id; bulk maxRows 1 }
}
"#;

fn uuid(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

/// UUID resources and actors, role policies that read other rows (locked FOR SHARE), the `update many` effect, and a policy
/// that needs a row to be absent, which MySQL runs SERIALIZABLE and retries.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_uuid_resources_cross_row_policies_effects_and_absence_races() {
    let _turn = SERIAL.lock().await;
    let (u1, u2, team, post1, post2) = (uuid(1), uuid(2), uuid(10), uuid(20), uuid(21));
    let mut seed = vec![
        "ALTER TABLE `{SOURCE}`.`post` ADD UNIQUE KEY `post_author_title` (author_id, title)".to_string(),
        format!("INSERT INTO `{{SOURCE}}`.`user` (id, name) VALUES ('{u1}', 'owner'), ('{u2}', 'member')"),
        format!("INSERT INTO `{{SOURCE}}`.`team` (id, name) VALUES ('{team}', 'team')"),
        format!(
            "INSERT INTO `{{SOURCE}}`.`membership` (id, team_id, user_id, role) VALUES ('{}', '{team}', '{u1}', 'OWNER'), ('{}', '{team}', '{u2}', 'MEMBER')",
            uuid(30),
            uuid(31)
        ),
        format!(
            "INSERT INTO `{{SOURCE}}`.`post` (id, team_id, author_id, title, pinned, likes) VALUES ('{post1}', '{team}', '{u2}', 'one', 0, 0), ('{post2}', '{team}', '{u2}', 'two', 0, 0)"
        ),
        format!(
            "INSERT INTO `{{SOURCE}}`.`flag` (id, post_id, raised) VALUES ('{}', '{post1}', 1), ('{}', '{post1}', 1), ('{}', '{post2}', 1)",
            uuid(40),
            uuid(41),
            uuid(42)
        ),
        format!("INSERT INTO `{{SOURCE}}`.`slot` (id, name) VALUES ('{}', 'slot')", uuid(50)),
    ];
    for n in 0..8 {
        seed.push(format!(
            "INSERT INTO `{{SOURCE}}`.`request` (id, slot_id, user_id, state) VALUES ('{}', '{}', '{}', 'PENDING')",
            uuid(100 + n),
            uuid(50),
            if n % 2 == 0 { &u1 } else { &u2 }
        ));
    }
    let h = Arc::new(harness_with(TEAMS, &seed, "SELECT, INSERT, UPDATE, DELETE", None).await);
    // Actors are UUID resources: a numeric handle per actor lives in aip_actor_identities, and tokens carry the handle.
    h.sql(&format!("INSERT INTO `{META}`.`aip_actor_identities` (resource_id) VALUES ('{u1}'), ('{u2}')")).await;
    assert_eq!(h.count(&format!("SELECT id FROM `{META}`.`aip_actor_identities` WHERE resource_id = '{u1}'")).await, 1);
    let (owner, member) = (h.owner.clone(), h.other.clone());

    // Role policy reads another table; the member is not an owner.
    let pin = |id: &str| json!({"apply": "Post.pin", "target": {"ids": [id]}});
    assert_eq!(h.apply(&member, "pin-denied", pin(&post1)).await["code"], "WIRE.FORBIDDEN");
    let pinned = h.apply(&owner, "pin-1", pin(&post1)).await;
    assert_eq!((pinned["ok"].clone(), pinned["changed"].clone()), (json!(true), json!([post1.clone()])), "{pinned}");
    // The `update many` effect cleared exactly this post's flags, and nothing else.
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`flag` WHERE post_id = '{post1}' AND raised = 0")).await, 2);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`flag` WHERE post_id = '{post2}' AND raised = 1")).await, 1);
    assert_eq!(h.apply(&owner, "pin-again", pin(&post1)).await["code"], "WIRE.INVALID_STATE");

    // Create with an engine-generated UUID; allow `author = actor` refuses a forged author.
    let create = |author: &str| json!({"atomic": [{"create": "Post", "values": {"team": team, "author": author, "title": "fresh"}}]});
    let made = h.apply(&member, "create-1", create(&u2)).await;
    assert_eq!(made["ok"], true, "{made}");
    let new_id = made["created"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(new_id.len(), 36, "{made}");
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`post` WHERE id = '{new_id}' AND author_id = '{u2}' AND title = 'fresh'")).await, 1);
    let forged = h.apply(&member, "create-forged", create(&u1)).await;
    assert_eq!(forged["code"], "WIRE.FORBIDDEN", "{forged}");
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`post` WHERE title = 'fresh'")).await, 1, "the refused create left no row");
    // Both references are readable; a forged UUID owner must not disclose a natural-key conflict.
    let duplicate = h.apply(&member, "create-duplicate", create(&u2)).await;
    assert_eq!(duplicate["code"], "WIRE.ALREADY_EXISTS", "{duplicate}");
    let hidden_conflict = h.apply(&owner, "create-forged-conflict", create(&u2)).await;
    assert_eq!(hidden_conflict["code"], "WIRE.FORBIDDEN", "{hidden_conflict}");

    // Increments by UUID target.
    let like = h.apply(&member, "like-1", json!({"apply": "Post.like", "target": {"ids": [post2.clone()]}})).await;
    assert_eq!(like["ok"], true, "{like}");
    assert_eq!(h.count(&format!("SELECT likes FROM `{SOURCE}`.`post` WHERE id = '{post2}'")).await, 1);

    // The read path shows the same rows through the UUID wire.
    let read = post(
        h.addr,
        "/read",
        Some(&member),
        &h.contract,
        &json!({"query": {"read": "Post", "select": ["id", "title", "pinned", "likes"], "sort": [{"field": "id", "dir": "asc"}]}}),
    )
    .await;
    assert_eq!(read["ok"], true, "{read}");
    assert_eq!(read["rows"][0]["id"], json!(post1), "{read}");
    assert_eq!(read["rows"][0]["pinned"], true);

    // Absence race: eight requests for one slot, approved at once. A policy that needs a row to be absent runs SERIALIZABLE
    // and the server retries the deadlock victim, so exactly one booking ever exists.
    let mut joins = vec![];
    for n in 0..8u32 {
        let (h, token, id) = (h.clone(), if n % 2 == 0 { owner.clone() } else { member.clone() }, uuid(100 + n));
        joins.push(tokio::spawn(async move {
            h.apply(&token, &format!("approve-{n}"), json!({"apply": "Request.approve", "target": {"ids": [id]}})).await
        }));
    }
    let mut approved = 0;
    for join in joins {
        let answer = join.await.unwrap();
        if answer["ok"] == true {
            approved += 1;
        } else {
            assert!(matches!(answer["code"].as_str(), Some("WIRE.FORBIDDEN" | "WIRE.CONFLICT")), "{answer}");
        }
    }
    assert_eq!(approved, 1, "exactly one request wins the slot");
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`booking`")).await, 1, "no double booking");
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`request` WHERE state = 'APPROVED'")).await, 1);
}

/// A read-only business grant is enough to serve reads and never enough to write: the failure names the missing grant and
/// nothing is committed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_write_without_business_grants_names_the_missing_privilege() {
    let _turn = SERIAL.lock().await;
    let seed = [
        "INSERT INTO `{SOURCE}`.`member` (id) VALUES (1), (2)".to_string(),
        "INSERT INTO `{SOURCE}`.`note` (id, owner_id, title, version, done, hits) VALUES (10, 1, 'before', 0, 0, 0)".to_string(),
    ];
    let h = harness_with(DEFINITION, &seed, "SELECT", None).await;
    let read = post(
        h.addr,
        "/read",
        Some(&h.owner),
        &h.contract,
        &json!({"query": {"read": "Note", "select": ["id", "title"], "sort": [{"field": "id", "dir": "asc"}]}}),
    )
    .await;
    assert_eq!(read["rows"][0]["title"], "before", "{read}");
    let denied = h.apply(&h.owner, "no-grant", json!({"apply": "Note.hit", "target": {"ids": ["10"]}})).await;
    assert_eq!(denied["code"], "WIRE.INTERNAL", "{denied}");
    assert!(denied["msg"].as_str().unwrap().contains("INSERT·UPDATE·DELETE 권한"), "{denied}");
    assert_eq!(h.count(&format!("SELECT hits FROM `{SOURCE}`.`note` WHERE id = 10")).await, 0);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{META}`.`aip_idem`")).await, 0);
}

const TASKS: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Project {
  fields { id: Id; name: Text; touched: Bool default database }
  rows read when true
  expose read { select id, name, touched; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
resource Task {
  fields { id: Id; project: Project; owner: Member; tag: Text(1..8); done: Bool default database }
  rows read when true
  transition complete { from done = false; allow owner = actor; to done = true; update Project where id = project { touched = true } }
  transition sweep { from done = false; allow owner = actor; to done = true }
  expose apply complete { target id; bulk maxRows 3 }
  expose apply sweep { target id, where; bulk maxRows 3; sameScope project }
  expose read { select id, project, owner, tag, done; filter project.eq, done.eq, tag.eq; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
"#;

/// A `where` target, `sameScope` and the single-row `update` effect, none of which the other tests reach.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_where_target_same_scope_and_single_update_effect() {
    let _turn = SERIAL.lock().await;
    let seed = [
        "INSERT INTO `{SOURCE}`.`member` (id) VALUES (1), (2)".to_string(),
        "INSERT INTO `{SOURCE}`.`project` (id, name, touched) VALUES (1, 'a', 0), (2, 'b', 0)".to_string(),
        "INSERT INTO `{SOURCE}`.`task` (id, project_id, owner_id, tag, done) VALUES \
         (10, 1, 1, 'x', 0), (11, 1, 1, 'x', 0), (12, 2, 1, 'solo', 0), (13, 1, 2, 'x', 0), (14, 1, 1, 'x', 1), (15, 2, 1, 'x', 0)"
            .to_string(),
    ];
    let h = harness_with(TASKS, &seed, "SELECT, INSERT, UPDATE, DELETE", None).await;
    let touched = |project: i64| format!("SELECT touched FROM `{SOURCE}`.`project` WHERE id = {project}");
    let done = |task: i64| format!("SELECT done FROM `{SOURCE}`.`task` WHERE id = {task}");
    let owner = h.owner.clone();
    let sweep = |target: Value| json!({"apply": "Task.sweep", "target": target});

    // `where` picks the rows `from` lets change now: tag x and still open are 10, 11, 13 and 15, more than the cap of 3.
    let wide = h.apply(&owner, "where-1", sweep(json!({"where": [{"field": "tag", "op": "eq", "value": "x"}]}))).await;
    // The rows span two projects, so `sameScope` refuses it before the row cap is reached.
    assert_eq!(wide["code"], "WIRE.NOT_SAME_SCOPE", "{wide}");
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`task` WHERE done = 0")).await, 5, "a refused request changes nothing");

    // A reference field is not an allowed `where` condition: the caller names rows by id instead.
    let by_reference = h.apply(&owner, "where-ref", sweep(json!({"where": [{"field": "project", "op": "eq", "value": "1"}]}))).await;
    assert_eq!(by_reference["code"], "WIRE.FILTER_NOT_ALLOWED", "{by_reference}");

    // A `where` that matches exactly one row.
    let single = h.apply(&owner, "where-2", sweep(json!({"where": [{"field": "tag", "op": "eq", "value": "solo"}]}))).await;
    assert_eq!(single["ok"], true, "{single}");
    assert_eq!(single["changed"], json!(["12"]), "{single}");
    assert_eq!(h.count(&done(12)).await, 1);
    let replay = h.apply(&owner, "where-2", sweep(json!({"where": [{"field": "tag", "op": "eq", "value": "solo"}]}))).await;
    assert_eq!(replay["replayed"], true, "{replay}");

    // Two tasks of one project would update the same project row twice. The effect needs one target row per task, so the whole
    // request is refused and both tasks stay open (the PostgreSQL path has the same rule).
    let twice = h.apply(&owner, "complete-twice", json!({"apply": "Task.complete", "target": {"ids": ["10", "11"]}})).await;
    assert_eq!(twice["code"], "WIRE.EFFECT_TARGET_MISSING", "{twice}");
    assert_eq!((h.count(&done(10)).await, h.count(&done(11)).await, h.count(&touched(1)).await), (0, 0, 0), "nothing of it was kept");

    // `sameScope project`: two tasks of one project pass, two projects in one request are refused though both are the caller's.
    let mixed = h.apply(&owner, "scope-2", sweep(json!({"ids": ["11", "15"]}))).await;
    assert_eq!(mixed["code"], "WIRE.NOT_SAME_SCOPE", "{mixed}");
    assert_eq!((h.count(&done(11)).await, h.count(&done(15)).await), (0, 0), "a refused request changes nothing");
    let same = h.apply(&owner, "scope-1", sweep(json!({"ids": ["10", "11"]}))).await;
    assert_eq!((same["ok"].clone(), same["changed"].clone()), (json!(true), json!(["10", "11"])), "{same}");

    // The single-row `update` effect: one task, one project row, marked in the same transaction.
    let completed = h.apply(&owner, "complete-1", json!({"apply": "Task.complete", "target": {"ids": ["15"]}})).await;
    assert_eq!(completed["ok"], true, "{completed}");
    assert_eq!(h.count(&touched(2)).await, 1, "the effect marked the project");
    assert_eq!(h.count(&touched(1)).await, 0, "and only the project it names");
    let again = h.apply(&owner, "complete-2", json!({"apply": "Task.complete", "target": {"ids": ["15"]}})).await;
    assert_ne!(again["ok"], true, "a finished task is no longer a target: {again}");
}

// --- WBS 7.2.5: Mongo and Redis writes of a write extension reach the host only through a declared grant ---

const EFFECTS: &str = include_str!("../../../product/tests/fixtures/external-effects/effects.aip");

/// Like `play`, with the operation named per call (`apply`, `mongo`, `redis`, ...).
fn play_ops(calls: Vec<(&'static str, String, Value)>, done_output: Option<Value>) -> ScriptedPeer {
    let mut step = 0usize;
    ScriptedPeer::new(move |sent: &[Value]| {
        step += 1;
        let token = sent[0]["token"].clone();
        let invoke = sent[0]["invoke"].clone();
        if step <= calls.len() {
            let (op, name, input) = &calls[step - 1];
            Some(json!({"type":"call","call":step,"token":token,"op":op,"name":name,"input":input}).to_string())
        } else if step == calls.len() + 1 {
            done_output.clone().map(|output| json!({"type":"done","invoke":invoke,"output":output}).to_string())
        } else {
            None
        }
    })
}

#[derive(Default)]
struct ExternalHost {
    applied: usize,
    external: Vec<(String, String, Value)>,
    fail_external: bool,
}

impl WriteActionHost for ExternalHost {
    fn apply<'a>(
        &'a mut self,
        _transition: &'a str,
        request: &'a Value,
        _caller: &'a Caller,
        _wire: IdWire,
    ) -> HostFuture<'a, Result<Value, Reject>> {
        Box::pin(async move {
            self.applied += 1;
            Ok(json!({"changed": request["target"]["ids"].clone(), "unchanged": []}))
        })
    }

    fn external<'a>(&'a mut self, kind: &'a str, resource: &'a str, input: &'a Value) -> HostFuture<'a, Result<Value, Reject>> {
        Box::pin(async move {
            self.external.push((kind.to_string(), resource.to_string(), input.clone()));
            if self.fail_external {
                return Err(Reject { code: "WIRE.ADAPTER_UNAVAILABLE", msg: "store is down".into() });
            }
            Ok(json!({"set": true}))
        })
    }
}

#[tokio::test]
async fn worker_action_external_writes_reach_the_host_only_through_a_declared_grant() {
    let facts: Value = load_str(EFFECTS, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    let wire = IdWire::DecimalString;
    let caller = Caller { actor_id: Some(1), now: "2026-10-22T00:00:00Z".into() };
    let video = "bbbbbbbb-0000-4000-8000-000000000001";
    let input = json!({"video_id": video, "log_id": "log-1", "scenario": "ok"});
    let done = Some(json!({"counted": true, "frames": 1}));
    let set = ("redis", "effects:dedupe:log-1".to_string(), json!({"command":"set_nx_ex","value":"1","ttl_seconds":60,"compensate":true}));
    let upsert = (
        "mongo",
        "youtube_watching_data".to_string(),
        json!({"command":"find_one_and_update","filter":{"video_view_log_id":"log-1"},"update":{"$inc":{"frame_count":1}},"upsert":true}),
    );
    let view = ("apply", "Video.view".to_string(), json!({"ids":[video]}));

    // Granted Redis, Mongo and transition calls all arrive, in order, with the input the extension gave.
    let mut host = ExternalHost::default();
    let mut peer = play_ops(vec![set.clone(), upsert.clone(), view.clone()], done.clone());
    let prepared = invoke_write_action(&mut host, &mut peer, &facts, "Video.track", &input, &caller, wire).await.unwrap();
    assert_eq!(prepared.output, json!({"counted": true, "frames": 1}));
    assert_eq!(host.applied, 1);
    assert_eq!(host.external.len(), 2);
    assert_eq!((host.external[0].0.as_str(), host.external[0].1.as_str()), ("redis", "effects:dedupe:log-1"));
    assert_eq!((host.external[1].0.as_str(), host.external[1].1.as_str()), ("mongo", "youtube_watching_data"));
    assert_eq!(host.external[0].2["compensate"], true);

    // A store failure poisons the run: the extension cannot swallow it and report success.
    let mut host = ExternalHost { fail_external: true, ..Default::default() };
    let mut peer = play_ops(vec![set.clone()], done.clone());
    let error = invoke_write_action(&mut host, &mut peer, &facts, "Video.track", &input, &caller, wire).await.err().expect("poisoned");
    assert_eq!(error.code, "WIRE.EXTENSION_ERROR");
    assert_eq!(host.external.len(), 1);

    // An operation that is neither apply nor a declared store never reaches the host.
    let mut host = ExternalHost::default();
    let mut peer = play_ops(vec![("sql", "select 1".to_string(), json!({}))], done.clone());
    assert!(invoke_write_action(&mut host, &mut peer, &facts, "Video.track", &input, &caller, wire).await.is_err());
    assert!(host.external.is_empty() && host.applied == 0);

    // An extension that declares no Mongo grant cannot write to Mongo even if the host would allow it.
    let mut no_mongo = facts.clone();
    no_mongo["resources"]["Video"]["extensions"]["track"]["access"] = json!({"Video.view": "transition", "redis.effects:dedupe:*": {}});
    let mut host = ExternalHost::default();
    let mut peer = play_ops(vec![upsert.clone()], done.clone());
    assert!(invoke_write_action(&mut host, &mut peer, &no_mongo, "Video.track", &input, &caller, wire).await.is_err());
    assert!(host.external.is_empty(), "no grant, no call");

    // The 20-call budget counts external writes too.
    let mut host = ExternalHost::default();
    let mut peer = play_ops((0..21).map(|_| set.clone()).collect(), done.clone());
    assert!(invoke_write_action(&mut host, &mut peer, &facts, "Video.track", &input, &caller, wire).await.is_err());
    assert_eq!(host.external.len(), 20);

    // The default host refuses external writes (a host that does not implement them).
    struct Plain;
    impl WriteActionHost for Plain {
        fn apply<'a>(&'a mut self, _: &'a str, _: &'a Value, _: &'a Caller, _: IdWire) -> HostFuture<'a, Result<Value, Reject>> {
            Box::pin(async { Ok(json!({"changed": [], "unchanged": []})) })
        }
    }
    let mut peer = play_ops(vec![set], done);
    assert!(invoke_write_action(&mut Plain, &mut peer, &facts, "Video.track", &input, &caller, wire).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_composite_unique_create_respects_actor_gate_before_insert() {
    let _turn = SERIAL.lock().await;
    let definition = r#"
resource Member { fields { id: Id; enabled: Bool } rows read when true }
actor Member
resource Reservation {
  fields { id: Id; owner: Member; code: Text(1..20) }
  rows read when owner = actor
  unique owner, code
  expose create { allow actor.enabled = true and owner = actor; fields owner, code }
}
"#;
    let seed = [
        "ALTER TABLE `{SOURCE}`.`reservation` ADD UNIQUE KEY `reservation_owner_code` (owner_id, code)".to_string(),
        "INSERT INTO `{SOURCE}`.`member` (id, enabled) VALUES (1,1),(2,0)".to_string(),
    ];
    let h = Arc::new(harness_with(definition, &seed, "SELECT, INSERT, UPDATE, DELETE", None).await);
    let create = |owner: &str, code: &str| json!({"create":"Reservation","values":{"owner":owner,"code":code}});
    let duplicate = json!({"atomic":[create("1","same"),create("1","same")]});
    assert_eq!(h.apply(&h.owner, "unique-rollback", duplicate).await["code"], "WIRE.ALREADY_EXISTS");
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`reservation`")).await, 0);

    let mut joins = vec![];
    for n in 0..4 {
        let h = h.clone();
        let req = json!({"atomic":[create("1","same")]});
        joins.push(tokio::spawn(async move { h.apply(&h.owner, &format!("unique-race-{n}"), req).await }));
    }
    let mut answers = vec![];
    for join in joins {
        answers.push(join.await.unwrap());
    }
    assert_eq!(answers.iter().filter(|answer| answer["ok"] == true).count(), 1, "{answers:?}");
    assert_eq!(answers.iter().filter(|answer| answer["code"] == "WIRE.ALREADY_EXISTS").count(), 3, "{answers:?}");

    // Member rows are readable, so reference validation alone cannot hide the key.
    for code in ["same", "absent"] {
        let req = json!({"atomic":[create("1",code)]});
        assert_eq!(h.apply(&h.other, &format!("denied-{code}"), req).await["code"], "WIRE.FORBIDDEN");
    }
    h.sql(&format!("UPDATE `{SOURCE}`.`member` SET enabled = 1 WHERE id = 2")).await;
    // Now the actor-only gate passes, but the supplied owner still differs.
    for code in ["same", "absent"] {
        let req = json!({"atomic":[create("1",code)]});
        assert_eq!(h.apply(&h.other, &format!("wrong-owner-{code}"), req).await["code"], "WIRE.FORBIDDEN");
    }
    assert_eq!(h.apply(&h.other, "other-owner", json!({"atomic":[create("2","same")]})).await["ok"], true);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`reservation` WHERE code = 'same'")).await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_bundle_created_references_recheck_visibility_and_roll_back() {
    let _turn = SERIAL.lock().await;
    let definition = r#"
resource Member { fields { id: Id } }
actor Member
resource Parent {
  fields { id: Uuid; owner: Member; visible: Bool }
  rows read when owner = actor and visible = true
  expose create { allow owner = actor; fields owner, visible }
  transition hide { from visible = true; allow owner = actor; to visible = false }
  expose apply hide { target id; bulk maxRows 1 }
}
resource Child {
  fields { id: Id; parent: Parent; owner: Member }
  rows read when owner = actor
  expose create { allow owner = actor; fields parent, owner }
  transition relink { from true; allow owner = actor; patch parent }
  expose apply relink { target id; bulk maxRows 1 }
}
"#;
    let seed = ["INSERT INTO `{SOURCE}`.`member` (id) VALUES (1),(2)".to_string()];
    let h = harness_with(definition, &seed, "SELECT, INSERT, UPDATE, DELETE", None).await;
    let parent = |visible| json!({"create":"Parent","values":{"owner":"1","visible":visible}});
    let child = |index| json!({"create":"Child","values":{"owner":"1"},"refs":{"parent":{"created":index}}});
    let hide = |index| json!({"apply":"Parent.hide","target":{"created":index}});
    let good = json!({"atomic":[parent(true),child(0)]});
    let result = h.apply(&h.owner, "ref-good", good.clone()).await;
    assert_eq!(result["ok"], true, "{result}");
    let id = result["created"][0]["id"].as_str().unwrap();
    assert_eq!(id.len(), 36);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`child` WHERE parent_id = '{id}'")).await, 1);
    let replay = h.apply(&h.owner, "ref-good", good).await;
    assert_eq!(replay["created"], result["created"]);
    assert_eq!(replay["ops"], result["ops"]);
    let counts = || async {
        (h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`parent`")).await, h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`child`")).await)
    };
    for (key, request, code) in [
        ("hidden", json!({"atomic":[parent(false),child(0)]}), "WIRE.MISSING_TARGET"),
        ("revoked", json!({"atomic":[parent(true),hide(0),child(0)]}), "WIRE.MISSING_TARGET"),
        ("forward", json!({"atomic":[child(1),parent(true)]}), "WIRE.BAD_VALUE"),
        ("wrong-type", json!({"atomic":[parent(true),child(0),hide(1)]}), "WIRE.TYPE_MISMATCH"),
        ("not-create", json!({"atomic":[parent(true),hide(0),child(1)]}), "WIRE.VALUE_SOURCE_NOT_ALLOWED"),
    ] {
        let result = h.apply(&h.owner, key, request).await;
        assert_eq!(result["code"], code, "{key}: {result}");
        assert_eq!(counts().await, (1, 1), "{key}: all preceding operations must roll back");
    }
    let child_id = result["created"][1]["id"].as_str().unwrap();
    let hidden = h.apply(&h.owner, "literal-hidden-parent", json!({"atomic":[parent(false)]})).await;
    assert_eq!(hidden["ok"], true, "{hidden}");
    let hidden_id = hidden["created"][0]["id"].as_str().unwrap();
    let literal = |parent_id: &str| json!({"atomic":[{"create":"Child","values":{"owner":"1","parent":parent_id}}]});
    let patch = |parent_id: &str| json!({"apply":"Child.relink","target":{"ids":[child_id]},"values":{"parent":parent_id}});
    for (n, target) in [hidden_id, "00000000-0000-4000-8000-000000000001"].into_iter().enumerate() {
        assert_eq!(h.apply(&h.owner, &format!("literal-denied-{n}"), literal(target)).await["code"], "WIRE.MISSING_TARGET");
        assert_eq!(h.apply(&h.owner, &format!("patch-denied-{n}"), patch(target)).await["code"], "WIRE.MISSING_TARGET");
    }
    assert_eq!(counts().await, (2, 1));
    // A concurrent visibility change is uncommitted when the caller attempts
    // the reference. Wait for the actual row lock conflict, not a fixed delay.
    let mut blocker = h.admin.pool().get_conn().await.unwrap();
    blocker.query_drop("START TRANSACTION").await.unwrap();
    blocker.query_drop(format!("UPDATE `{SOURCE}`.`parent` SET visible=0 WHERE id='{id}'")).await.unwrap();
    let request = literal(id);
    let pending = h.apply(&h.owner, "visibility-race", request);
    tokio::pin!(pending);
    let wait = async {
        loop {
            if h.count(&format!(
                "SELECT COUNT(*) FROM performance_schema.data_lock_waits w JOIN performance_schema.data_locks l ON l.ENGINE_LOCK_ID=w.REQUESTING_ENGINE_LOCK_ID WHERE l.OBJECT_SCHEMA='{SOURCE}' AND l.OBJECT_NAME='parent'"
            ))
            .await
                > 0
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        result = &mut pending => panic!("reference completed before the policy row was released: {result}"),
        result = tokio::time::timeout(std::time::Duration::from_secs(1), wait) => result.expect("reference must wait for the parent row"),
    }
    blocker.query_drop("COMMIT").await.unwrap();
    let denied = pending.await;
    assert_eq!(denied["code"], "WIRE.MISSING_TARGET", "{denied}");
    assert_eq!(counts().await, (2, 1), "visibility revocation must not leave a child row");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_parameterized_integer_transition_preserves_policy_range_and_atomic_replay() {
    let _turn = SERIAL.lock().await;
    let definition = r#"
resource Member { fields { id: Id } }
actor Member
resource Stock {
  fields { id: Id; owner: Member; amount: Int(0..100) }
  rows read when owner = actor
  transition take { input { qty: Int(1..10) }; from amount >= input.qty; allow owner = actor; to amount = amount - input.qty }
  expose apply take { target id; bulk maxRows 5 }
  transition add { input { qty: Int(1..10) }; from true; allow owner = actor; to amount = amount + input.qty }
  expose apply add { target id; bulk maxRows 5 }
  transition multiply { from true; allow owner = actor; to amount = amount * 2 }
  expose apply multiply { target id; bulk maxRows 5 }
}
"#;
    let seed = [
        "INSERT INTO `{SOURCE}`.`member` (id) VALUES (1),(2)".to_string(),
        "INSERT INTO `{SOURCE}`.`stock` (id,owner_id,amount) VALUES (10,1,10),(11,1,99),(12,2,10)".to_string(),
    ];
    let h = harness_with(definition, &seed, "SELECT, INSERT, UPDATE, DELETE", None).await;
    let request = |name: &str, ids: &[&str], qty: Value| json!({"apply":name,"target":{"ids":ids},"input":{"qty":qty}});
    let take = request("Stock.take", &["10"], json!(3));
    let first = h.apply(&h.owner, "take", take.clone()).await;
    assert_eq!(first["changed"], json!(["10"]), "{first}");
    let replay = h.apply(&h.owner, "take", take).await;
    assert_eq!(replay["changed"], first["changed"]);
    assert_eq!(h.apply(&h.owner, "take", request("Stock.take", &["10"], json!(2))).await["code"], "WIRE.IDEMPOTENCY_MISMATCH");
    for (n, qty) in [json!(0), json!(-1), json!(11), json!("2")].into_iter().enumerate() {
        assert_eq!(h.apply(&h.owner, &format!("bad-{n}"), request("Stock.take", &["10"], qty)).await["code"], "WIRE.BAD_VALUE");
    }
    assert_eq!(h.apply(&h.owner, "hidden", request("Stock.take", &["12"], json!(1))).await["code"], "WIRE.MISSING_TARGET");
    assert_eq!(h.apply(&h.owner, "state", request("Stock.take", &["10"], json!(8))).await["code"], "WIRE.INVALID_STATE");
    assert_eq!(h.apply(&h.owner, "range", request("Stock.add", &["10", "11"], json!(2))).await["code"], "WIRE.BAD_VALUE");
    let atomic = json!({"atomic":[request("Stock.add", &["10"], json!(1)),request("Stock.add", &["11"], json!(2))]});
    assert_eq!(h.apply(&h.owner, "atomic-range", atomic).await["code"], "WIRE.BAD_VALUE");
    assert_eq!(h.apply(&h.owner, "multiply-range", json!({"apply":"Stock.multiply","target":{"ids":["10","11"]}})).await["code"], "WIRE.BAD_VALUE");
    for (id, amount) in [(10, 7), (11, 99), (12, 10)] {
        assert_eq!(h.count(&format!("SELECT amount FROM `{SOURCE}`.`stock` WHERE id={id}")).await, amount);
    }
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_audit WHERE resource='Stock'")).await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_exact_decimal_and_integer_arithmetic_rejects_rounding_and_intermediate_overflow() {
    let _turn = SERIAL.lock().await;
    let definition = r#"
resource Member { fields { id: Id } }
actor Member
resource Account {
  fields { id: Id; owner: Member; balance: Decimal(12,2); units: Int }
  rows read when owner = actor
  transition credit { input { amount: Decimal(12,2) }; from true; allow owner = actor; to balance = balance + input.amount }
  expose apply credit { target id; bulk maxRows 5 }
  transition divide { input { qty: Int(1..10) }; from true; allow owner = actor; to balance = balance / input.qty }
  expose apply divide { target id; bulk maxRows 5 }
  transition multiply { from true; allow owner = actor; to balance = balance * 2 }
  expose apply multiply { target id; bulk maxRows 5 }
  transition intDivide { from true; allow owner = actor; to units = units / 2 }
  expose apply intDivide { target id; bulk maxRows 5 }
  transition chain { from true; allow owner = actor; to units = units + 1 - 1 }
  expose apply chain { target id; bulk maxRows 5 }
}
"#;
    let seed = [
        "INSERT INTO `{SOURCE}`.`member` (id) VALUES (1),(2)".to_string(),
        "INSERT INTO `{SOURCE}`.`account` (id,owner_id,balance,units) VALUES (10,1,7.50,-7),(11,1,1.00,9223372036854775807),(12,2,10.00,2)"
            .to_string(),
    ];
    let h = harness_with(definition, &seed, "SELECT, INSERT, UPDATE, DELETE", None).await;
    let apply = |name: &str, ids: &[&str]| json!({"apply":name,"target":{"ids":ids}});
    let mut divide = apply("Account.divide", &["10"]);
    divide["input"] = json!({"qty":3});
    let first = h.apply(&h.owner, "divide", divide.clone()).await;
    assert_eq!(first["changed"], json!(["10"]), "{first}");
    assert_eq!(h.apply(&h.owner, "divide", divide).await["changed"], first["changed"]);
    let mut inexact = apply("Account.divide", &["10", "11"]);
    inexact["input"] = json!({"qty":3});
    assert_eq!(h.apply(&h.owner, "inexact", inexact).await["code"], "WIRE.BAD_VALUE");
    let mut credit = apply("Account.credit", &["10"]);
    credit["input"] = json!({"amount":"0.01"});
    assert_eq!(h.apply(&h.owner, "credit", credit).await["ok"], true);
    assert_eq!(h.apply(&h.owner, "multiply", apply("Account.multiply", &["10"])).await["ok"], true);
    assert_eq!(h.apply(&h.owner, "int-divide", apply("Account.intDivide", &["10"])).await["ok"], true);
    assert_eq!(h.apply(&h.owner, "overflow-chain", apply("Account.chain", &["10", "11"])).await["code"], "WIRE.BAD_VALUE");
    assert_eq!(h.apply(&h.owner, "hidden", apply("Account.multiply", &["12"])).await["code"], "WIRE.MISSING_TARGET");
    let rows = h.sql(&format!("SELECT CAST(balance AS CHAR),CAST(units AS CHAR) FROM `{SOURCE}`.`account` ORDER BY id")).await;
    assert_eq!(
        rows,
        vec![
            vec![Some("5.02".into()), Some("-3".into())],
            vec![Some("1.00".into()), Some("9223372036854775807".into())],
            vec![Some("10.00".into()), Some("2".into())],
        ]
    );
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_audit WHERE resource='Account'")).await, 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_guarded_and_arithmetic_update_effects_preserve_pre_state_and_rollback() {
    let _turn = SERIAL.lock().await;
    let definition = r#"
resource Member { fields { id: Id } }
actor Member
resource Order {
  fields { id: Id; owner: Member; amount: Int(0..100); active: Bool }
  rows read when owner = actor
  transition finish { from true; allow owner = actor; to amount = amount + 1, active = false
    update Summary when active = true where order = this.id { copied = this.amount; total = total + 2 } }
  expose apply finish { target id; bulk maxRows 5 }
  transition charge { input { qty: Int(1..10) }; from true; allow owner = actor; to amount = amount + 1
    update Summary where order = this.id { total = total + input.qty } }
  expose apply charge { target id; bulk maxRows 5 }
  transition many { from true; allow owner = actor; to amount = amount + 1
    update many Summary maxRows 2 where order = this.id { total = total + 1 } }
  expose apply many { target id; bulk maxRows 5 }
}
resource Summary {
  fields { id: Id; order: Order; copied: Int(0..100); total: Int(0..10) }
  rows read when true
}
"#;
    let seed = [
        "INSERT INTO `{SOURCE}`.`member` (id) VALUES (1),(2)".to_string(),
        "INSERT INTO `{SOURCE}`.`order` (id,owner_id,amount,active) VALUES (10,1,5,1),(11,1,6,0),(12,1,7,1),(13,2,8,1),(14,1,9,1)".to_string(),
        "INSERT INTO `{SOURCE}`.`summary` (id,order_id,copied,total) VALUES (20,10,0,1),(21,12,0,9),(22,13,0,1)".to_string(),
    ];
    let h = harness_with(definition, &seed, "SELECT, INSERT, UPDATE, DELETE", None).await;
    let apply = |name: &str, ids: &[&str]| json!({"apply":name,"target":{"ids":ids}});
    let finish = apply("Order.finish", &["10", "11"]);
    let first = h.apply(&h.owner, "finish", finish.clone()).await;
    assert_eq!(first["changed"], json!(["10", "11"]), "{first}");
    assert_eq!(h.apply(&h.owner, "finish", finish).await["changed"], first["changed"]);
    let summary = |id| format!("SELECT CAST(copied AS CHAR), CAST(total AS CHAR) FROM `{SOURCE}`.summary WHERE id={id}");
    assert_eq!(h.sql(&summary(20)).await, vec![vec![Some("5".into()), Some("3".into())]]);
    let mut charge = apply("Order.charge", &["10"]);
    charge["input"] = json!({"qty":2});
    assert_eq!(h.apply(&h.owner, "charge", charge).await["ok"], true);
    assert_eq!(h.sql(&summary(20)).await, vec![vec![Some("5".into()), Some("5".into())]]);
    let mut bulk = apply("Order.charge", &["10", "12"]);
    bulk["input"] = json!({"qty":2});
    assert_eq!(h.apply(&h.owner, "range", bulk).await["code"], "WIRE.BAD_VALUE");
    assert_eq!(h.apply(&h.owner, "missing", apply("Order.finish", &["14"])).await["code"], "WIRE.EFFECT_TARGET_MISSING");
    assert_eq!(h.apply(&h.owner, "hidden", apply("Order.finish", &["13"])).await["code"], "WIRE.MISSING_TARGET");
    assert_eq!(h.sql(&summary(20)).await, vec![vec![Some("5".into()), Some("5".into())]]);
    assert_eq!(h.sql(&summary(21)).await, vec![vec![Some("0".into()), Some("9".into())]]);
    for (id, amount) in [(10, 7), (11, 7), (12, 7), (13, 8), (14, 9)] {
        assert_eq!(h.count(&format!("SELECT amount FROM `{SOURCE}`.`order` WHERE id={id}")).await, amount);
    }
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_audit WHERE resource='Summary'")).await, 2);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_audit WHERE resource='Order'")).await, 3);

    // Three children exceed the declared many cap. The already executed
    // parent transition and its audit must roll back as well.
    h.sql(&format!("INSERT INTO `{SOURCE}`.summary (id,order_id,copied,total) VALUES (23,10,0,1),(24,10,0,2)")).await;
    assert_eq!(h.apply(&h.owner, "many-over", apply("Order.many", &["10"])).await["code"], "WIRE.EFFECT_TARGET_MISSING");
    assert_eq!(h.count(&format!("SELECT amount FROM `{SOURCE}`.`order` WHERE id=10")).await, 7);
    assert_eq!(h.sql(&summary(20)).await, vec![vec![Some("5".into()), Some("5".into())]]);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_audit WHERE request_key='many-over'")).await, 0);

    h.sql(&format!("DELETE FROM `{SOURCE}`.summary WHERE id=24")).await;
    assert_eq!(h.apply(&h.owner, "many-ok", apply("Order.many", &["10"])).await["ok"], true);
    assert_eq!(h.sql(&summary(20)).await, vec![vec![Some("5".into()), Some("6".into())]]);
    assert_eq!(h.sql(&summary(23)).await, vec![vec![Some("0".into()), Some("2".into())]]);
    assert_eq!(h.count(&format!("SELECT amount FROM `{SOURCE}`.`order` WHERE id=10")).await, 8);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_audit WHERE request_key='many-ok'")).await, 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_compose_reuses_public_contracts_and_atomic_bundle_spans() {
    let _turn = SERIAL.lock().await;
    let definition = r#"
resource Member { fields { id: Id } }
actor Member
resource Ticket {
  fields { id: Id; owner: Member; state: Text(1..20) }
  rows read when owner = actor
  transition accept { from state = "open"; allow owner = actor; to state = "accepted" }
  transition close { from state = "accepted"; allow owner = actor; to state = "closed" }
  expose apply accept { target id; bulk maxRows 5 }
  expose apply close { target id; bulk maxRows 5 }
  expose compose { bulk maxRows 5; transitions accept, close; create Receipt from owner, state }
}
resource Receipt {
  fields { id: Id; owner: Member; label: Text(1..20) }
  rows read when owner = actor
  expose create { allow owner = actor; fields owner, label }
}
"#;
    let seed = [
        "INSERT INTO `{SOURCE}`.`member` (id) VALUES (1),(2)".to_string(),
        "INSERT INTO `{SOURCE}`.`ticket` (id,owner_id,state) VALUES (10,1,'open'),(11,1,'open'),(12,2,'open'),(13,1,'open')".to_string(),
    ];
    let h = harness_with(definition, &seed, "SELECT, INSERT, UPDATE, DELETE", None).await;
    let create = json!({"create":"Receipt","values":{"owner":{"item":"owner"},"label":{"item":"state"}}});
    let compose =
        |ids: &[&str]| json!({"compose":"Ticket","targets":{"ids":ids},"steps":[{"transition":"accept"},create.clone(),{"transition":"close"}]});
    let request = compose(&["10"]);
    let result = h.apply(&h.owner, "compose-ok", request.clone()).await;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["applied"], json!([{"changed":["10"],"unchanged":[]},{"changed":["10"],"unchanged":[]}]));
    assert_eq!(result["tags"], json!(["Receipt", "Ticket"]));
    assert_eq!(h.apply(&h.owner, "compose-ok", request).await["created"], result["created"]);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.receipt WHERE label='accepted' AND owner_id=1")).await, 1);
    assert_eq!(h.apply(&h.owner, "compose-hidden", compose(&["12"])).await["code"], "WIRE.MISSING_TARGET");
    let bad = json!({"compose":"Ticket","targets":{"ids":["11"]},"steps":[{"transition":"accept"},{"create":"Receipt","values":{"owner":{"const":"1"},"label":{"const":"x"}}}]});
    assert_eq!(h.apply(&h.owner, "compose-source", bad).await["code"], "WIRE.VALUE_SOURCE_NOT_ALLOWED");
    let rollback = json!({"atomic":[compose(&["11"]),{"apply":"Ticket.close","target":{"ids":["13"]}}]});
    assert_eq!(h.apply(&h.owner, "compose-rollback", rollback).await["code"], "WIRE.INVALID_STATE");
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.ticket WHERE id=11 AND state='open'")).await, 1);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.receipt")).await, 1);
    let bundle = json!({"atomic":[compose(&["11"]),{"apply":"Ticket.accept","target":{"ids":["13"]}}]});
    let result = h.apply(&h.owner, "compose-bundle", bundle).await;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(
        result["ops"],
        json!([
            {"kind":"compose","applied":[0,2],"created":[0,1]},
            {"kind":"apply","applied":[2,3],"created":[1,1]}
        ])
    );
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.receipt WHERE label='accepted'")).await, 2);
}

/// A created row leaves a `$create` audit row in the same transaction as the insert, like PostgreSQL (`spike-v3-write` `audit_create`).
/// A refused create, a bundle that rolls back and an extension run that never commits leave neither the row nor an audit row.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_created_rows_are_audited_and_refused_or_rolled_back_creates_are_not() {
    let _turn = SERIAL.lock().await;
    let definition = r#"
resource Member { fields { id: Id } }
actor Member
resource Note {
  fields { id: Id; owner: Member; title: Text(1..20); pinned: Bool? }
  rows read when owner = actor
  expose create { allow owner = actor and title != "denied"; fields owner, title, pinned }
  extension write make {
    input { title: Text(1..20) }
    output { count: Int(0..10) }
    access create.Note
    effect db
    deadline 3s
    implementation "worker.make"
  }
}
resource Draft {
  fields { id: Id; owner: Member; title: Text(1..20) }
  rows read when owner = actor
  expose compose { bulk maxRows 1; create Note from owner, title }
}
"#;
    let seed = [
        "INSERT INTO `{SOURCE}`.`member` (id) VALUES (1),(2)".to_string(),
        "INSERT INTO `{SOURCE}`.`draft` (id,owner_id,title) VALUES (10,1,'composed'),(11,2,'foreign')".to_string(),
    ];
    let h = harness_with(definition, &seed, "SELECT, INSERT, UPDATE, DELETE", None).await;
    let audit_sql = format!(
        "SELECT actor_id, via, request_key, resource, transition, target_id, CAST(before_values AS CHAR), CAST(after_values AS CHAR) FROM `{META}`.`aip_audit` ORDER BY id"
    );
    let create = |title: &str| json!({"create":"Note","values":{"owner":"1","title":title,"pinned":true}});

    // A direct create records who made which row, through which path and key, with the stored values.
    let made = h.apply(&h.owner, "k-create", json!({"atomic":[create("first")]})).await;
    assert_eq!(made["ok"], true, "{made}");
    let first = made["created"][0]["id"].as_str().unwrap().to_string();
    // Refused creates (allow is false, or the owner is someone else) and a bundle whose second create is refused leave nothing at all.
    let denied = h.apply(&h.owner, "k-denied", json!({"atomic":[create("denied")]})).await;
    assert_eq!(denied["code"], "WIRE.FORBIDDEN", "{denied}");
    let foreign = h.apply(&h.owner, "k-foreign", json!({"atomic":[{"create":"Note","values":{"owner":"2","title":"foreign"}}]})).await;
    assert!(["WIRE.FORBIDDEN", "WIRE.MISSING_TARGET"].contains(&foreign["code"].as_str().unwrap()), "{foreign}");
    let rolled_back = h.apply(&h.owner, "k-rollback", json!({"atomic":[create("rolled back"), create("denied")]})).await;
    assert_eq!(rolled_back["code"], "WIRE.FORBIDDEN", "{rolled_back}");
    // An idempotent replay writes nothing, so it audits nothing either.
    assert_eq!(h.apply(&h.owner, "k-create", json!({"atomic":[create("first")]})).await["replayed"], true);
    // A composed create is audited too.
    let composed = h
        .apply(
            &h.owner,
            "k-compose",
            json!({"compose":"Draft","targets":{"ids":["10"]},"steps":[{"create":"Note","values":{"owner":{"item":"owner"},"title":{"item":"title"}}}]}),
        )
        .await;
    assert_eq!(composed["ok"], true, "{composed}");
    let composed_id = composed["created"][0]["id"].as_str().unwrap().to_string();

    // `ctx.data.create` of a write extension: audited as `extension` under the /apply key once the extension commits.
    let wire = IdWire::DecimalString;
    let caller = Caller { actor_id: Some(1), now: h.backend.now().await.unwrap() };
    let request = json!({"extension":"Note.make","input":{"title":"from-ext"}});
    let ext_create = |title: &str| json!({"atomic":[{"create":"Note","values":{"owner":"1","title":title}}]});
    let start = h.backend.begin_worker_write(&h.facts, "k-ext", &request, &caller, wire).await.unwrap();
    let spike_v2_read::backend::RelationalWorkerWriteStart::New(mut session) = start else { panic!("new key must start a transaction") };
    let created = session.apply("create.Note", &ext_create("from-ext"), &caller, wire).await.unwrap();
    assert_eq!(created["created"].as_array().map(Vec::len), Some(1), "{created}");
    session.commit(json!({"ok":true,"output":{"count":1},"tags":["Note"]})).await.unwrap();
    // A refused `ctx.data.create` poisons the session; dropping it undoes the earlier create and its audit row.
    let start = h.backend.begin_worker_write(&h.facts, "k-ext-poison", &request, &caller, wire).await.unwrap();
    let spike_v2_read::backend::RelationalWorkerWriteStart::New(mut session) = start else { panic!("new key must start a transaction") };
    session.apply("create.Note", &ext_create("undone"), &caller, wire).await.unwrap();
    assert_eq!(session.apply("create.Note", &ext_create("denied"), &caller, wire).await.unwrap_err().code, "WIRE.FORBIDDEN");
    drop(session);

    let stored = h.sql(&format!("SELECT id, title FROM `{SOURCE}`.`note` ORDER BY id")).await;
    assert_eq!(
        stored.iter().map(|row| row[1].clone().unwrap()).collect::<Vec<_>>(),
        ["first", "composed", "from-ext"],
        "refused, rolled-back and never-committed creates left no rows"
    );
    let rows = h.sql(&audit_sql).await;
    assert_eq!(rows.len(), 3, "one audit row per row actually created: {rows:?}");
    // The audit row holds the stored values: this test DDL gives the unset nullable Bool column its database default 0.
    let expect = |index: usize, via: &str, key: &str, id: &str, title: &str, pinned: Value| {
        let row = &rows[index];
        assert_eq!(
            &row[..6],
            &[Some("1".into()), Some(via.into()), Some(key.into()), Some("Note".into()), Some("$create".into()), Some(id.into())],
            "{row:?}"
        );
        assert_eq!(serde_json::from_str::<Value>(row[6].as_ref().unwrap()).unwrap(), Value::Null, "before of a create is JSON null");
        let after: Value = serde_json::from_str(row[7].as_ref().unwrap()).unwrap();
        assert_eq!(after, json!({"id": id.parse::<i64>().unwrap(), "owner": 1, "title": title, "pinned": pinned}), "{row:?}");
    };
    expect(0, "apply", "k-create", &first, "first", json!(true));
    expect(1, "apply", "k-compose", &composed_id, "composed", json!(false));
    expect(2, "extension", "k-ext", stored[2][0].as_ref().unwrap(), "from-ext", json!(false));
    assert_eq!(
        h.count(&format!("SELECT COUNT(*) FROM `{META}`.`aip_audit` WHERE request_key IN ('k-denied','k-foreign','k-rollback','k-ext-poison')"))
            .await,
        0
    );
}

/// SEC-11: a MySQL audit row names the W3C trace of the request that wrote it (the caller's `traceparent`, or the trace the server
/// started), the same id the request log line and the OTLP span carry.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_audit_rows_carry_the_trace_of_the_request_that_wrote_them() {
    let _turn = SERIAL.lock().await;
    let h = harness().await;
    let trace_rows =
        || async { h.sql(&format!("SELECT request_key, trace_id FROM `{META}`.`aip_audit` WHERE transition <> '$create' ORDER BY id")).await };
    let caller = "4bf92f3577b34da6a3ce929d0e0e4b01";
    let parent = format!("traceparent: 00-{caller}-00f067aa0ba902b7-01");
    let request = |key: &str, id: &str| json!({"key": key, "request": {"apply":"Note.finish","target":{"ids":[id]}}});
    let done = post_with(h.addr, "/apply", Some(&h.owner), &h.contract, &[&parent], &request("trace-caller", "10")).await;
    assert_eq!(done["ok"], true, "{done}");
    // Without a traceparent the server's own trace id is recorded, never an empty value.
    let done = post(h.addr, "/apply", Some(&h.owner), &h.contract, &request("trace-generated", "11")).await;
    assert_eq!(done["ok"], true, "{done}");
    // A malformed header is not copied into the table.
    h.sql(&format!("UPDATE `{SOURCE}`.`note` SET done = 0 WHERE id IN (10, 11)")).await;
    let done = post_with(h.addr, "/apply", Some(&h.owner), &h.contract, &["traceparent: 00-short-01"], &request("trace-bad", "10")).await;
    assert_eq!(done["ok"], true, "{done}");
    let rows = trace_rows().await;
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(rows[0], [Some("trace-caller".into()), Some(caller.into())]);
    for row in &rows[1..] {
        let trace = row[1].as_deref().expect("a request without a valid traceparent still has a generated trace id");
        assert!(trace.len() == 32 && trace.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()), "{row:?}");
        assert_ne!(trace, caller);
    }
    assert_ne!(rows[1][1], rows[2][1], "each request starts its own trace");
}

/// A managed job's `ctx.data.apply` / `ctx.data.create` run `apply_job_effect_in` in the job's own fenced transaction. A declared `check`
/// refuses them with the same code as a direct `/apply` and writes nothing, and a created row is audited as `via = job` under the
/// `<run id>:<effect key>` key, like the PostgreSQL job path (`job_ctx_capabilities`, `audit_create`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_job_ctx_writes_obey_declared_checks_and_audit_created_rows() {
    let _turn = SERIAL.lock().await;
    let h = harness().await;
    let wire = IdWire::DecimalString;
    let caller = Caller { actor_id: Some(1), now: h.backend.now().await.unwrap() };
    // The definition caps open notes per owner at two; close one so the job's create below fits.
    h.sql(&format!("UPDATE `{SOURCE}`.`note` SET done = 1 WHERE id = 11")).await;
    // One job effect, as `MysqlJobs` runs it: a serializable fenced transaction, a savepoint around the effect, the effect's own audit key.
    // A refused effect rolls back to the savepoint (and so loses its audit row); the transaction itself still commits.
    let effect = |request: Value, key: &'static str| {
        let (h, caller) = (&h, &caller);
        async move {
            let mut fenced = h.runtime.begin_fenced_write_transaction(&h.fence, true).await.unwrap();
            let tx = fenced.as_mut().unwrap();
            tx.query_drop("SET SESSION time_zone = '+00:00', SESSION innodb_lock_wait_timeout = 2, SESSION max_execution_time = 5000").await.unwrap();
            tx.query_drop("SAVEPOINT aip_job_effect").await.unwrap();
            let out = aip_migrate::mysql_write::apply_job_effect_in(tx, &h.facts, &request, caller, wire, key).await;
            if out.is_err() {
                tx.query_drop("ROLLBACK TO SAVEPOINT aip_job_effect").await.unwrap();
            }
            fenced.commit().await.unwrap();
            out
        }
    };
    let hr = &h;
    let title = |id: i64| async move { hr.sql(&format!("SELECT title FROM `{SOURCE}`.`note` WHERE id = {id}")).await };
    let audit_rows =
        |key: &'static str| async move { hr.count(&format!("SELECT COUNT(*) FROM `{META}`.`aip_audit` WHERE request_key = '{key}'")).await };

    // A declared check refuses the direct apply; the job's ctx apply is refused with the same code and writes nothing.
    let direct = h
        .apply(&h.owner, "direct-blocked", json!({"apply":"Note.edit","target":{"ids":["10"]},"values":{"title":"blocked"},"expect":{"version":0}}))
        .await;
    let refusal = direct["code"].as_str().unwrap_or_else(|| panic!("the check did not refuse a direct apply: {direct}")).to_string();
    assert_eq!(title(10).await[0][0].as_deref(), Some("before"));
    let job_apply = |id: &str, new_title: &str| {
        spike_v4_worker::write::job_apply_request("Note.edit", &json!({"ids":[id],"values":{"title":new_title},"expect":{"version":0}}), wire)
            .unwrap()
    };
    let refused = effect(job_apply("10", "blocked"), "run-1:blocked").await.unwrap_err();
    assert_eq!(refused.code, refusal, "the same refusal code for the job path and the direct path");
    assert_eq!(title(10).await[0][0].as_deref(), Some("before"), "the refused job apply wrote nothing");
    assert_eq!(audit_rows("run-1:blocked").await, 0);
    // A legal value commits through both paths (and the job's audit row carries the job key and via).
    let direct_legal = h
        .apply(&h.owner, "direct-legal", json!({"apply":"Note.edit","target":{"ids":["10"]},"values":{"title":"direct"},"expect":{"version":0}}))
        .await;
    assert_eq!(direct_legal["changed"], json!(["10"]), "{direct_legal}");
    let done = effect(job_apply("11", "job"), "run-1:legal").await.unwrap();
    assert_eq!(done["changed"], json!(["11"]), "{done}");
    assert_eq!(title(11).await[0][0].as_deref(), Some("job"));
    let via = h.sql(&format!("SELECT via, transition FROM `{META}`.`aip_audit` WHERE request_key = 'run-1:legal'")).await;
    assert_eq!(via, vec![vec![Some("job".into()), Some("edit".into())]]);

    // A created row of a job is audited as `$create` under the job's effect key; a refused one leaves neither row nor audit row.
    let create = |owner: &str, new_title: &str| {
        spike_v4_worker::write::job_create_request("Note", &json!({"values":{"owner":owner,"title":new_title,"content":"c"}})).unwrap()
    };
    let made = effect(create("1", "from-job"), "run-2:create").await.unwrap();
    let id = made["created"][0]["id"].as_str().unwrap().to_string();
    let forged = effect(create("2", "forged"), "run-2:forged").await.unwrap_err();
    assert!(["WIRE.FORBIDDEN", "WIRE.MISSING_TARGET"].contains(&forged.code), "{}", forged.code);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`note` WHERE title = 'forged'")).await, 0);
    assert_eq!(audit_rows("run-2:forged").await, 0);
    let rows = h
        .sql(&format!(
            "SELECT actor_id, via, resource, transition, target_id, CAST(before_values AS CHAR), CAST(after_values AS CHAR) FROM `{META}`.`aip_audit` WHERE request_key = 'run-2:create'"
        ))
        .await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        &rows[0][..5],
        &[Some("1".into()), Some("job".into()), Some("Note".into()), Some("$create".into()), Some(id.clone())],
        "{:?}",
        rows[0]
    );
    assert_eq!(serde_json::from_str::<Value>(rows[0][5].as_ref().unwrap()).unwrap(), Value::Null);
    let after: Value = serde_json::from_str(rows[0][6].as_ref().unwrap()).unwrap();
    assert_eq!(
        (after["id"].clone(), after["title"].clone(), after["content"].clone()),
        (json!(id.parse::<i64>().unwrap()), json!("from-job"), json!("c")),
        "{after}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_opposite_order_compose_bundles_preserve_counts_and_journal() {
    let _turn = SERIAL.lock().await;
    let definition = r#"
resource Member { fields { id: Id } }
actor Member
resource Counter {
  fields { id: Id; owner: Member; amount: Int(0..1000) }
  rows read when owner = actor
  transition tick { from true; allow owner = actor; to amount = amount + 1 }
  expose apply tick { target id; bulk maxRows 5 }
  expose compose { bulk maxRows 5; transitions tick }
}
"#;
    let seed = [
        "INSERT INTO `{SOURCE}`.`member` (id) VALUES (1),(2)".to_string(),
        "INSERT INTO `{SOURCE}`.`counter` (id,owner_id,amount) VALUES (10,1,0),(11,1,0),(12,2,0)".to_string(),
    ];
    let h = harness_with(definition, &seed, "SELECT, INSERT, UPDATE, DELETE", None).await;
    let compose = |id: &str| json!({"compose":"Counter","targets":{"ids":[id]},"steps":[{"transition":"tick"}]});
    let apply = |id: &str| json!({"apply":"Counter.tick","target":{"ids":[id]}});
    let left = json!({"atomic":[compose("10"),apply("11")]});
    let right = json!({"atomic":[compose("11"),apply("10")]});
    for n in 0..6 {
        let lkey = format!("opposite-left-{n}");
        let rkey = format!("opposite-right-{n}");
        let (l, r) = tokio::join!(h.apply(&h.owner, &lkey, left.clone()), h.apply(&h.owner, &rkey, right.clone()));
        assert_eq!(l["ok"], true, "{l}");
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(h.apply(&h.owner, &lkey, left.clone()).await["applied"], l["applied"]);
    }
    for id in [10, 11] {
        assert_eq!(h.count(&format!("SELECT amount FROM `{SOURCE}`.counter WHERE id={id}")).await, 12);
    }
    let denied = json!({"atomic":[compose("10"),apply("12")]});
    assert_eq!(h.apply(&h.owner, "opposite-hidden", denied).await["code"], "WIRE.MISSING_TARGET");
    assert_eq!(h.count(&format!("SELECT amount FROM `{SOURCE}`.counter WHERE id=10")).await, 12);
    assert_eq!(h.count(&format!("SELECT amount FROM `{SOURCE}`.counter WHERE id=12")).await, 0);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_audit WHERE resource='Counter'")).await, 24);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_multi_assignment_copies_original_row_values_and_rolls_back() {
    let _turn = SERIAL.lock().await;
    let definition = r#"
resource Member { fields { id: Id } }
actor Member
resource Pair {
  fields { id: Id; owner: Member; a: Int(0..100); b: Int(0..100) }
  rows read when owner = actor
  transition swap { from true; allow owner = actor; to a = this.b, b = this.a }
  expose apply swap { target id; bulk maxRows 5 }
  transition advance { from true; allow owner = actor; to a = a + 1, b = this.a }
  expose apply advance { target id; bulk maxRows 5 }
}
"#;
    let seed = [
        "INSERT INTO `{SOURCE}`.`member` (id) VALUES (1),(2)".to_string(),
        "INSERT INTO `{SOURCE}`.`pair` (id,owner_id,a,b) VALUES (10,1,2,8),(11,1,100,4),(12,2,6,7)".to_string(),
    ];
    let h = harness_with(definition, &seed, "SELECT, INSERT, UPDATE, DELETE", None).await;
    let apply = |name: &str, ids: &[&str]| json!({"apply":name,"target":{"ids":ids}});
    let swap = apply("Pair.swap", &["10", "11"]);
    let first = h.apply(&h.owner, "swap", swap.clone()).await;
    assert_eq!(first["ok"], true, "{first}");
    assert_eq!(h.apply(&h.owner, "swap", swap).await["changed"], first["changed"]);
    let rows = || format!("SELECT CAST(a AS CHAR), CAST(b AS CHAR) FROM `{SOURCE}`.pair ORDER BY id");
    let expected =
        vec![vec![Some("8".into()), Some("2".into())], vec![Some("4".into()), Some("100".into())], vec![Some("6".into()), Some("7".into())]];
    assert_eq!(h.sql(&rows()).await, expected);
    assert_eq!(h.apply(&h.owner, "advance", apply("Pair.advance", &["10"])).await["ok"], true);
    h.sql(&format!("UPDATE `{SOURCE}`.pair SET a=100 WHERE id=11")).await;
    let before = h.sql(&rows()).await;
    assert_eq!(h.apply(&h.owner, "range", apply("Pair.advance", &["10", "11"])).await["code"], "WIRE.BAD_VALUE");
    assert_eq!(h.sql(&rows()).await, before);
    assert_eq!(h.apply(&h.owner, "hidden", apply("Pair.swap", &["10", "12"])).await["code"], "WIRE.MISSING_TARGET");
    assert_eq!(h.sql(&rows()).await, before);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_audit WHERE resource='Pair'")).await, 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_temporal_precision_preserves_exact_inputs_and_rolls_back_inexact_writes() {
    let _turn = SERIAL.lock().await;
    let definition = r#"
resource Member { fields { id: Id } }
actor Member
resource Sample {
  fields { id: Id; owner: Member; precise_at: Time; coarse_at: Time; count: Int }
  rows read when owner = actor
  expose create { allow owner = actor; fields owner, precise_at, coarse_at, count }
  transition patchTime { from true; allow owner = actor; patch coarse_at; to count = count + 1 }
  expose apply patchTime { target id; bulk maxRows 5 }
  transition copyTime { from true; allow owner = actor; to coarse_at = this.precise_at, count = count + 1 }
  expose apply copyTime { target id; bulk maxRows 5 }
  transition stamp {
    from true
    allow owner = actor
    to coarse_at = now, precise_at = now
    update many ClockChild maxRows 5 where sample = this.id { recorded_at = now }
    create ClockLog { recorded_at = now }
  }
  expose apply stamp { target id; bulk maxRows 5 }
}
resource ClockChild {
  fields { id: Id; sample: Sample; recorded_at: Time }
}
resource ClockLog {
  fields { id: Id; recorded_at: Time }
}
"#;
    let seed = [
        "ALTER TABLE `{SOURCE}`.sample MODIFY coarse_at DATETIME(0) NOT NULL".to_string(),
        "ALTER TABLE `{SOURCE}`.clock_child MODIFY recorded_at DATETIME(3) NOT NULL".to_string(),
        "ALTER TABLE `{SOURCE}`.clock_log MODIFY recorded_at TIMESTAMP(0) NOT NULL".to_string(),
        "INSERT INTO `{SOURCE}`.member (id) VALUES (1),(2)".to_string(),
        "INSERT INTO `{SOURCE}`.sample (id,owner_id,precise_at,coarse_at,count) VALUES \
         (10,1,'2026-12-13 01:02:03.000000','2026-12-12 00:00:00',0),\
         (11,1,'2026-12-13 01:02:03.123456','2026-12-12 00:00:00',0)"
            .to_string(),
        "INSERT INTO `{SOURCE}`.clock_child (id,sample_id,recorded_at) VALUES (20,10,'2026-12-12 00:00:00')".to_string(),
    ];
    let h = harness_with(definition, &seed, "SELECT, INSERT, UPDATE, DELETE", None).await;
    let read_rows = || format!("SELECT CAST(coarse_at AS CHAR), CAST(count AS CHAR) FROM `{SOURCE}`.sample ORDER BY id");
    let before = h.sql(&read_rows()).await;
    let copy = |ids: &[&str]| json!({"apply":"Sample.copyTime","target":{"ids":ids}});
    let bad_copy = h.apply(&h.owner, "inexact-copy", copy(&["10", "11"])).await;
    assert_eq!(bad_copy["code"], "WIRE.BAD_VALUE", "{bad_copy}");
    assert_eq!(h.sql(&read_rows()).await, before, "an inexact row rolls back the entire bulk write");
    let patch = |at: &str| json!({"apply":"Sample.patchTime","target":{"ids":["10"]},"values":{"coarse_at":at}});
    let bad_patch = h.apply(&h.owner, "inexact-patch", patch("2026-12-13T01:02:03.123456Z")).await;
    assert_eq!(bad_patch["code"], "WIRE.BAD_VALUE", "{bad_patch}");
    assert_eq!(h.sql(&read_rows()).await, before);
    let create = |at: &str| {
        let values = json!({"owner":"1","precise_at":"2026-12-13T01:02:03.123456Z","coarse_at":at,"count":0});
        json!({"atomic":[{"create":"Sample","values":values}]})
    };
    let bad_create = h.apply(&h.owner, "inexact-create", create("2026-12-13T01:02:03.123456Z")).await;
    assert_eq!(bad_create["code"], "WIRE.BAD_VALUE", "{bad_create}");
    assert_eq!(h.sql(&read_rows()).await, before);
    for key in ["inexact-copy", "inexact-patch", "inexact-create"] {
        assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_idem WHERE idem_key='{key}'")).await, 0);
        assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_audit WHERE request_key='{key}'")).await, 0);
    }
    let exact_copy = h.apply(&h.owner, "exact-copy", copy(&["10"])).await;
    assert_eq!(exact_copy["ok"], true, "{exact_copy}");
    let exact_patch = h.apply(&h.owner, "exact-patch", patch("2026-12-13T01:02:04Z")).await;
    assert_eq!(exact_patch["ok"], true, "{exact_patch}");
    let replay = h.apply(&h.owner, "exact-patch", patch("2026-12-13T01:02:04Z")).await;
    assert_eq!(replay["replayed"], true, "{replay}");
    let exact_create = h.apply(&h.owner, "exact-create", create("2026-12-13T01:02:05Z")).await;
    assert_eq!(exact_create["ok"], true, "{exact_create}");
    let created_id = exact_create["created"][0]["id"].as_str().expect("created identity");
    assert_eq!(
        h.sql(&format!("SELECT CAST(precise_at AS CHAR) FROM `{SOURCE}`.sample WHERE id={created_id}")).await,
        vec![vec![Some("2026-12-13 01:02:03.123456".into())]]
    );
    let rows = h.sql(&read_rows()).await;
    assert_eq!(rows[0], vec![Some("2026-12-13 01:02:04".into()), Some("2".into())]);
    assert_eq!(rows[1], before[1]);
    assert_eq!(rows[2], vec![Some("2026-12-13 01:02:05".into()), Some("0".into())]);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_audit WHERE request_key='exact-patch'")).await, 1);

    // Deliberately stale caller time: the real apply path must refresh it
    // after locking. Never disable rejudgment to make a clock fixture deterministic.
    let stale = h.sql("SELECT DATE_FORMAT(UTC_TIMESTAMP(6) - INTERVAL 1 DAY,'%Y-%m-%dT%H:%i:%s.%fZ')").await;
    let caller = Caller { actor_id: Some(1), now: stale[0][0].clone().unwrap() };
    let body = json!({"key":"native-clock","request":{"apply":"Sample.stamp","target":{"ids":["10"]}}});
    let outsider = Caller { actor_id: Some(2), now: caller.now.clone() };
    let denied = h.backend.apply(&h.facts, &body, &outsider, IdWire::DecimalString).await;
    assert_eq!(denied["code"], "WIRE.MISSING_TARGET", "{denied}");
    assert_eq!(h.sql(&read_rows()).await, rows);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.clock_log")).await, 0);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_audit WHERE request_key='native-clock'")).await, 0);
    let clock_sql = "SELECT DATE_FORMAT(UTC_TIMESTAMP(6),'%Y-%m-%d %H:%i:%s.%f')";
    let lower = h.sql(clock_sql).await;
    let stamped = h.backend.apply(&h.facts, &body, &caller, IdWire::DecimalString).await;
    assert_eq!(stamped["ok"], true, "{stamped}");
    let upper = h.sql(clock_sql).await;
    let sample_sql = format!(
        "SELECT DATE_FORMAT(coarse_at,'%Y-%m-%d %H:%i:%s.%f'), DATE_FORMAT(precise_at,'%Y-%m-%d %H:%i:%s.%f') FROM `{SOURCE}`.sample WHERE id=10"
    );
    let sample = h.sql(&sample_sql).await;
    let precise = sample[0][1].as_ref().unwrap();
    assert!(lower[0][0].as_ref().unwrap() <= precise && precise <= upper[0][0].as_ref().unwrap(), "{sample:?}");
    // The precise column is the actual rejudged clock. Compare each lower
    // precision field with the server's native projection of that same instant.
    let projection_sql = format!(
        "SELECT DATE_FORMAT(CAST(precise_at AS DATETIME(0)),'%Y-%m-%d %H:%i:%s.%f'), \
         DATE_FORMAT(CAST(precise_at AS DATETIME(3)),'%Y-%m-%d %H:%i:%s.%f') FROM `{SOURCE}`.sample WHERE id=10"
    );
    let projected = h.sql(&projection_sql).await;
    assert_eq!(sample[0][0], projected[0][0]);
    let child_sql = format!("SELECT DATE_FORMAT(recorded_at,'%Y-%m-%d %H:%i:%s.%f') FROM `{SOURCE}`.clock_child WHERE id=20");
    let log_sql = format!("SELECT DATE_FORMAT(recorded_at,'%Y-%m-%d %H:%i:%s.%f') FROM `{SOURCE}`.clock_log");
    let child = h.sql(&child_sql).await;
    let log = h.sql(&log_sql).await;
    assert_eq!(child, vec![vec![projected[0][1].clone()]]);
    assert_eq!(log, vec![vec![projected[0][0].clone()]]);
    let later = Caller { actor_id: Some(1), now: h.backend.now().await.unwrap() };
    let replay = h.backend.apply(&h.facts, &body, &later, IdWire::DecimalString).await;
    assert_eq!(replay["replayed"], true, "{replay}");
    assert_eq!(h.sql(&sample_sql).await, sample);
    assert_eq!(h.sql(&child_sql).await, child);
    assert_eq!(h.sql(&log_sql).await, log);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.clock_log")).await, 1);
}

/// SEC-05 on the worker write path: the extension's transaction takes the lease of the principal that started it right before its
/// receipt, so a revocation that committed while the extension ran refuses the commit with nothing stored, and one that arrives
/// during the commit waits for it.
#[tokio::test]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn a_worker_write_commits_only_while_the_principal_that_started_it_is_valid() {
    use spike_v3_write::lease::{self, PrincipalLease};
    let _turn = SERIAL.lock().await;
    let harness = harness_with(
        WORKER_ACTION,
        &[
            "INSERT INTO `{SOURCE}`.`member` (id) VALUES (1), (2)".into(),
            "INSERT INTO `{SOURCE}`.`video` (id, owner_id, views) VALUES (10, 1, 0), (11, 2, 0)".into(),
        ],
        "SELECT, INSERT, UPDATE, DELETE",
        None,
    )
    .await;
    harness
        .sql(&format!(
            "INSERT INTO `{META}`.aip_principals (issuer, subject, actor_id, enabled, min_iat) VALUES ('https://issuer.test','user-1',1,1,0)"
        ))
        .await;
    let wire = IdWire::DecimalString;
    let now = harness.backend.now().await.unwrap();
    let caller = Caller { actor_id: Some(1), now: now.clone() };
    let request = json!({"extension":"Video.view","input":{"id":"10"}});
    let transition = json!({"apply":"Video.increment","target":{"ids":["10"]}});
    let principal = PrincipalLease {
        issuer: "https://issuer.test".into(),
        subject: "user-1".into(),
        actor_id: 1,
        issued_at: 1,
        min_iat: 0,
        actor_resource: lease::actor_resource(&harness.facts),
    };
    assert!(principal.actor_resource.is_some(), "this deployment's actor is a resource, so its row is leased too");
    let h = &harness;
    let views = move || async move { h.count(&format!("SELECT views FROM `{SOURCE}`.`video` WHERE id=10")).await };
    let receipts =
        move |key: &'static str| async move { h.count(&format!("SELECT COUNT(*) FROM `{META}`.`aip_idem` WHERE idem_key = '{key}'")).await };
    let begin = |key: &'static str| {
        let (backend, facts, request, now) = (harness.backend.clone(), harness.facts.clone(), request.clone(), now.clone());
        async move {
            let caller = Caller { actor_id: Some(1), now };
            match backend.begin_worker_write(&facts, key, &request, &caller, wire).await.unwrap() {
                spike_v2_read::backend::RelationalWorkerWriteStart::New(session) => session,
                _ => panic!("a new key starts a transaction"),
            }
        }
    };
    lease::scope(async {
        assert!(lease::bind(principal));
        // 1. Revoked while the extension runs: the commit is refused, the business row and the receipt are not stored.
        let mut session = begin("lease-revoked").await;
        session.apply("Video.increment", &transition, &caller, wire).await.unwrap();
        harness.sql(&format!("UPDATE `{META}`.aip_principals SET enabled = 0 WHERE actor_id = 1")).await;
        let refused = session.commit(json!({"ok":true,"output":{"count":1},"tags":[]})).await.unwrap_err();
        assert_eq!(refused.code, "WIRE.UNAUTHENTICATED");
        assert_eq!((views().await, receipts("lease-revoked").await), (0, 0), "nothing of a refused worker write is stored");
        harness.sql(&format!("UPDATE `{META}`.aip_principals SET enabled = 1 WHERE actor_id = 1")).await;
        // 2. Control: valid again, the same kind of write commits.
        let mut session = begin("lease-valid").await;
        session.apply("Video.increment", &transition, &caller, wire).await.unwrap();
        session.commit(json!({"ok":true,"output":{"count":1},"tags":[]})).await.unwrap();
        assert_eq!((views().await, receipts("lease-valid").await), (1, 1));
        // 3. A revocation that arrives during the commit waits for it and is ordered after the write.
        harness
            .sql(&format!("CREATE TRIGGER `{META}`.aip_test_hold BEFORE INSERT ON `{META}`.aip_idem FOR EACH ROW SET @aip_hold = SLEEP(1.5)"))
            .await;
        let mut session = begin("lease-race").await;
        session.apply("Video.increment", &transition, &caller, wire).await.unwrap();
        let started = Instant::now();
        let revoker = async {
            // The commit is inside its trigger once a statement is sleeping.
            for _ in 0..200 {
                if harness.count("SELECT COUNT(*) FROM information_schema.processlist WHERE state LIKE '%User sleep%'").await > 0 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            harness.sql(&format!("UPDATE `{META}`.aip_principals SET enabled = 0 WHERE actor_id = 1")).await;
            Instant::now()
        };
        let (committed, revoked_at) = tokio::join!(session.commit(json!({"ok":true,"output":{"count":1},"tags":[]})), revoker);
        let committed_at = Instant::now();
        committed.expect("the write was ordered before the revocation");
        assert!(revoked_at >= committed_at - std::time::Duration::from_millis(100), "the revocation completed after the commit");
        assert!(started.elapsed() >= std::time::Duration::from_millis(1_000), "the commit really sat in the trigger");
        assert_eq!(views().await, 2);
        harness.sql(&format!("DROP TRIGGER `{META}`.aip_test_hold")).await;
        // 4. The revocation holds for every later write.
        let mut session = begin("lease-after").await;
        session.apply("Video.increment", &transition, &caller, wire).await.unwrap();
        assert_eq!(session.commit(json!({"ok":true,"output":{"count":1},"tags":[]})).await.unwrap_err().code, "WIRE.UNAUTHENTICATED");
        assert_eq!(views().await, 2);
    })
    .await;
}

// DATA-04/06, DEFAULT-01: existing compiler-valid internal create effects
// with no supplied business values must obtain the declared database defaults
// once per changed parent, independent of adapter and selected ID wire.
const EMPTY_DEFAULT_EFFECT_DEFINITION: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Receipt {
  fields { id: Id; units: Int(0..5) default database; memo: Text? }
  rows read when true
  expose read { select id, units, memo; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
resource BlankDraft { fields { id: Uuid; note: Text? } }
resource LabelReceipt { fields { id: Id; label: Text } }
resource WorkUnit {
  fields { id: Id; label: Text; done: Bool }
  rows read when true
  transition complete {
    allow actor != null; from done = false; to done = true; repeat unchanged
    create Receipt {}
    create BlankDraft {}
    create LabelReceipt { label = label }
  }
  transition labelOnly { allow actor != null; from done = false; to done = true; create LabelReceipt { label = label } }
  transition verify { allow actor != null; from done = false; to done = true }
  expose apply complete { target id; bulk maxRows 3 }
  expose apply labelOnly { target id; bulk maxRows 1 }
  expose apply verify { target id; bulk maxRows 1 }
  expose compose { bulk maxRows 2; transitions complete }
}
resource Sample {
  fields { id: Id; quantity: Int(1..2); level: Int(0..5) default database; memo: Text? }
}
resource Meter {
  fields { id: Id; available: Int(0..10) }
  rows read when true
  transition record {
    input { qty: Int(1..3) }
    allow actor != null; from available >= input.qty; to available = available - input.qty
    create Sample { quantity = input.qty }
  }
  expose apply record { target id; bulk maxRows 1 }
}
"#;

async fn assert_default_effect_counts(h: &Harness, receipts: i64, labels: i64) {
    for resource in ["receipt", "blank_draft"] {
        assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`{resource}`")).await, receipts, "{resource}");
        assert_eq!(h.count(&format!("SELECT COUNT(DISTINCT id) FROM `{SOURCE}`.`{resource}`")).await, receipts, "{resource} identity");
    }
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.receipt WHERE units=0 AND memo IS NULL")).await, receipts);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.blank_draft WHERE CHAR_LENGTH(id)=36 AND note IS NULL")).await, receipts);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.label_receipt")).await, labels);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mysql_empty_internal_create_defaults_are_atomic_per_changed_parent_on_both_wires() {
    let _turn = SERIAL.lock().await;
    let seed = [
        "INSERT INTO `{SOURCE}`.member (id) VALUES (1),(2)".to_string(),
        "INSERT INTO `{SOURCE}`.work_unit (id,label,done) VALUES (1,'a',0),(2,'b',0),(3,'c',0),(4,'d',0),(5,'e',0),(6,'f',0),(7,'g',0),(8,'h',0)"
            .to_string(),
        "INSERT INTO `{SOURCE}`.meter (id,available) VALUES (1,4)".to_string(),
    ];
    for wire in [IdWire::DecimalString, IdWire::SafeNumber] {
        let h = harness_with_wire(EMPTY_DEFAULT_EFFECT_DEFINITION, &seed, "SELECT, INSERT, UPDATE, DELETE", None, wire).await;
        let id = |n: i64| if wire == IdWire::SafeNumber { json!(n) } else { json!(n.to_string()) };
        let ids = |ns: &[i64]| json!(ns.iter().copied().map(id).collect::<Vec<_>>());
        let req = |name: &str, ns: &[i64]| json!({"apply":format!("WorkUnit.{name}"),"target":{"ids":ids(ns)}});
        let state = |done: i64| format!("SELECT COUNT(*) FROM `{SOURCE}`.work_unit WHERE done={done}");
        // The preexisting nonempty effect proves the fixture is valid.
        let label = h.apply(&h.owner, "nonempty", req("labelOnly", &[8])).await;
        assert_eq!(label["changed"], ids(&[8]), "{label}");
        assert_default_effect_counts(&h, 0, 1).await;
        let complete = req("complete", &[1, 2]);
        let first = h.apply(&h.owner, "complete", complete.clone()).await;
        if first["ok"] != true {
            assert_default_effect_counts(&h, 0, 1).await;
            assert_eq!(h.count(&state(1)).await, 1);
            assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_idem WHERE idem_key='complete'")).await, 0);
            panic!("compiler-valid ordinary empty default effect failed on {wire:?}: {first}");
        }
        assert_eq!(first["changed"], ids(&[1, 2]), "{first}");
        assert_default_effect_counts(&h, 2, 3).await;
        let replay = h.apply(&h.owner, "complete", complete.clone()).await;
        assert_eq!(replay["replayed"], true, "{replay}");
        assert_eq!(replay["changed"], ids(&[1, 2]));
        let repeat = h.apply(&h.owner, "repeat", complete).await;
        assert_eq!(repeat["changed"], json!([]), "{repeat}");
        assert_eq!(repeat["unchanged"], ids(&[1, 2]), "{repeat}");
        assert_default_effect_counts(&h, 2, 3).await;
        let bundled = h.apply(&h.owner, "bundle", json!({"atomic":[req("complete",&[3,4])]})).await;
        assert_eq!(bundled["ok"], true, "{bundled}");
        assert_default_effect_counts(&h, 4, 5).await;
        let composed =
            h.apply(&h.owner, "compose", json!({"compose":"WorkUnit","targets":{"ids":ids(&[5])},"steps":[{"transition":"complete"}]})).await;
        assert_eq!(composed["ok"], true, "{composed}");
        assert_default_effect_counts(&h, 5, 6).await;
        let rolled_back = h.apply(&h.owner, "rollback", json!({"atomic":[req("complete",&[6]),req("verify",&[1])]})).await;
        assert_eq!(rolled_back["code"], "WIRE.INVALID_STATE", "{rolled_back}");
        assert_default_effect_counts(&h, 5, 6).await;
        assert_eq!(h.count(&state(1)).await, 6);
        assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_idem WHERE idem_key='rollback'")).await, 0);
        let denied = h.apply(&h.owner, "direct-child", json!({"atomic":[{"create":"Receipt","values":{}}]})).await;
        assert_eq!(denied["code"], "WIRE.NOT_EXPOSED", "{denied}");
        let final_rows = h.apply(&h.owner, "finish", req("complete", &[6, 7])).await;
        assert_eq!(final_rows["changed"], ids(&[6, 7]), "{final_rows}");
        assert_default_effect_counts(&h, 7, 8).await;
        assert_eq!(h.count(&state(1)).await, 8);
        let visible = post(
            h.addr,
            "/read",
            Some(&h.owner),
            &h.contract,
            &json!({"query":{"read":"Receipt","select":["units","memo"],"sort":[{"field":"id"}]}}),
        )
        .await;
        assert_eq!(visible["rows"], json!(vec![json!({"units":0,"memo":null}); 7]), "{visible}");
        // Nonempty numeric child value + omitted default retain the same
        // target-range and rollback contract; the empty path must not change it.
        let sample_req = |qty: i64| json!({"apply":"Meter.record","target":{"ids":[id(1)]},"input":{"qty":qty}});
        let refused = h.apply(&h.owner, "sample-bad", sample_req(3)).await;
        assert_eq!(refused["code"], "WIRE.BAD_VALUE", "{refused}");
        assert_eq!(h.count(&format!("SELECT available FROM `{SOURCE}`.meter WHERE id=1")).await, 4);
        assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.sample")).await, 0);
        let done = h.apply(&h.owner, "sample-good", sample_req(2)).await;
        assert_eq!(done["changed"], ids(&[1]), "{done}");
        assert_eq!(h.count(&format!("SELECT available FROM `{SOURCE}`.meter WHERE id=1")).await, 2);
        assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.sample WHERE quantity=2 AND level=0 AND memo IS NULL")).await, 1);
    }
}
