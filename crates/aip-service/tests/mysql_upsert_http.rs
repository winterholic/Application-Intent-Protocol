#![cfg(feature = "mysql")]
//! DATA-21 over a real MySQL 8.4: the public `{"upsert": ..}` request through `/apply` on an adopted schema. Concurrent
//! requests, cross-tenant conflicts, authorization of both paths and rollback are checked against the database.
//! Run with `-- --ignored` against a run-owned container (`scripts/mysql-live-fixture.sh`).
use aip_migrate::mysql_adopt;
use aip_migrate::mysql_backend::MysqlBackend;
use aip_migrate::mysql_driver::mysql_async::{Row, prelude::Queryable};
use aip_migrate::mysql_driver::{MysqlDeploymentFence, MysqlDriver};
use serde_json::{Value, json};
use spike_v1_fixture::{Form, load_str};
use spike_v2_read::external::{Mapping, Table};
use spike_v2_read::id_wire::IdWire;
use spike_v2_read::sqlgen;
use spike_v6_transport::infrastructure::Infrastructure;
use spike_v6_transport::server::{ServerOptions, listen_relational};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const DEFINITION: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Counter {
  fields { id: Id; owner: Member; code: Text(1..20); hits: Int(0..100) }
  rows read when owner = actor
  unique owner, code
  expose create { allow owner = actor; fields owner, code, hits }
  transition bump { from true; allow owner = actor; to hits = hits + 1 }
  expose apply bump { target id; bulk maxRows 1 }
  expose upsert { key owner, code; onConflict bump }
}
resource Slug {
  fields { id: Id; owner: Member; slug: Text(1..20); tag: Text(1..20); hits: Int(0..100) }
  rows read when owner = actor
  unique slug
  unique owner, tag
  expose create { allow owner = actor; fields owner, slug, tag, hits }
  transition bump { from hits < 2; allow owner = actor; to hits = hits + 1 }
  expose apply bump { target id; bulk maxRows 1 }
  expose upsert { key slug; onConflict bump }
}
resource Plain {
  fields { id: Id; owner: Member; code: Text(1..20) }
  rows read when owner = actor
  unique owner, code
  expose create { allow owner = actor; fields owner, code }
}
"#;
const META: &str = "aip_t_dataimpl_upsert";
const SOURCE: &str = "aip_t_dataimpl_upsert_src";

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
    let body = body.to_string();
    let auth = token.map(|token| format!("authorization: Bearer {token}\r\n")).unwrap_or_default();
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(
            format!("POST {path} HTTP/1.1\r\nhost: localhost\r\n{auth}x-aip-contract: {fingerprint}\r\ncontent-length: {}\r\n\r\n{body}", body.len())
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
    _server: spike_v6_transport::server::Server,
}

impl Harness {
    async fn apply(&self, token: &str, key: &str, request: Value) -> Value {
        post(self.addr, "/apply", Some(token), &self.contract, &json!({"key": key, "request": request})).await
    }
    async fn text(&self, sql: &str) -> String {
        let mut conn = self.admin.pool().get_conn().await.unwrap();
        let rows: Vec<Row> = conn.query(sql).await.unwrap();
        rows[0].get::<Option<String>, _>(0).unwrap().unwrap_or_default()
    }
    async fn count(&self, sql: &str) -> i64 {
        self.text(sql).await.parse().unwrap()
    }
}

async fn harness() -> Harness {
    let admin_url = std::env::var("AIP_TEST_MYSQL_URL").expect("set AIP_TEST_MYSQL_URL to a run-owned MySQL 8.4 container");
    aip_test_support::validate_mysql_admin_url(&admin_url).unwrap_or_else(|reason| panic!("AIP_TEST_MYSQL_URL is unsafe: {reason}"));
    let facts = load_str(DEFINITION, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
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
    // The adoption gate wants the declared unique keys to exist as full unique constraints.
    for statement in [
        format!("ALTER TABLE `{SOURCE}`.`counter` ADD UNIQUE KEY `uq_counter_owner_code` (`owner_id`, `code`)"),
        format!("ALTER TABLE `{SOURCE}`.`slug` ADD UNIQUE KEY `uq_slug_slug` (`slug`), ADD UNIQUE KEY `uq_slug_owner_tag` (`owner_id`, `tag`)"),
        format!("ALTER TABLE `{SOURCE}`.`plain` ADD UNIQUE KEY `uq_plain_owner_code` (`owner_id`, `code`)"),
        format!("INSERT INTO `{SOURCE}`.`member` (id) VALUES (1), (2)"),
    ] {
        setup.query_drop(&statement).await.unwrap_or_else(|e| panic!("{statement}: {e}"));
    }
    let mut mapping = Mapping { schema: SOURCE.into(), tables: Default::default() };
    for (resource, definition) in facts["resources"].as_object().unwrap() {
        let columns =
            definition["fields"].as_object().unwrap().keys().map(|field| (field.clone(), sqlgen::column(&facts, resource, field).unwrap())).collect();
        mapping.tables.insert(resource.clone(), Table { table: sqlgen::snake(resource), columns, shared_pk_without_fk: false });
    }
    setup.query_drop("DROP USER IF EXISTS 'aip_t_upserter'@'%'").await.unwrap();
    setup.query_drop("CREATE USER 'aip_t_upserter'@'%' IDENTIFIED BY 'upserter_test_only'").await.unwrap();
    setup.query_drop(format!("GRANT SELECT, INSERT, UPDATE, DELETE ON `{META}`.* TO 'aip_t_upserter'@'%'")).await.unwrap();
    setup.query_drop(format!("GRANT SELECT, INSERT, UPDATE, DELETE, CREATE TEMPORARY TABLES ON `{SOURCE}`.* TO 'aip_t_upserter'@'%'")).await.unwrap();
    drop(setup);

    let plan = mysql_adopt::plan_external(&admin_url, META, &facts, &mapping, "decimal").await.unwrap_or_else(|e| panic!("plan: {e}"));
    let digest = plan["digest"].as_str().unwrap();
    mysql_adopt::adopt_external(&admin_url, META, &facts, &mapping, "decimal", digest).await.unwrap_or_else(|e| panic!("adopt: {e}"));
    let host = admin_url.split_once('@').unwrap().1.split('/').next().unwrap();
    let runtime_url = format!("mysql://aip_t_upserter:upserter_test_only@{host}/{SOURCE}");
    let deployment = mysql_adopt::deployment(&runtime_url, META, &facts, &mapping, "decimal").await.unwrap_or_else(|e| panic!("deployment: {e}"));
    let runtime = MysqlDriver::from_url(&runtime_url).unwrap();
    let fence = MysqlDeploymentFence::new(META, SOURCE, &deployment.source_tables, &deployment.facts_digest, &deployment.structure_digest).unwrap();
    let backend = Arc::new(MysqlBackend::new(runtime, fence));
    backend.check_server_profile().await.expect("MySQL 8.4 strict profile");
    let wire = IdWire::DecimalString;
    let deployed = deployment.facts;
    let contract = spike_v5_sdk::contract_fingerprint_with_all_extensions(&deployed, wire);
    let server =
        listen_relational(deployed, wire, "127.0.0.1:0".parse().unwrap(), backend, ServerOptions::default(), Infrastructure::default(), None)
            .await
            .expect("listen");
    let (owner, other) = (server.keys.issue(1, 600), server.keys.issue(2, 600));
    Harness { addr: server.address, contract, owner, other, admin, _server: server }
}

/// Hot-row contention may exhaust the server's bounded retries. WIRE.CONFLICT is retryable with the same key, so the client does.
async fn apply_retrying(harness: &Harness, token: &str, key: &str, request: Value) -> Value {
    for attempt in 0..40 {
        let result = harness.apply(token, key, request.clone()).await;
        if result["code"] != "WIRE.CONFLICT" {
            return result;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5 * (attempt + 1))).await;
    }
    panic!("conflict never settled");
}

#[tokio::test]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn mysql_upsert_is_atomic_authorized_and_tenant_safe() {
    let h = harness().await;
    let counter = |id: i64, code: &str| json!({"upsert":"Counter","values":{"owner":id.to_string(),"code":code,"hits":0}});
    let slug = |id: i64, slug: &str, tag: &str| json!({"upsert":"Slug","values":{"owner":id.to_string(),"slug":slug,"tag":tag,"hits":0}});

    let created = h.apply(&h.owner, "c1", counter(1, "sku")).await;
    assert_eq!((created["ok"].clone(), created["outcome"].clone()), (json!(true), json!("created")), "{created}");
    assert_eq!(created["tags"], json!(["Counter"]));
    let updated = h.apply(&h.owner, "c2", counter(1, "sku")).await;
    assert_eq!(updated["outcome"], "updated", "{updated}");
    assert_eq!(updated["id"], created["id"]);
    assert_eq!(updated["changed"], json!([created["id"]]));
    let replay = h.apply(&h.owner, "c2", counter(1, "sku")).await;
    assert_eq!(replay["replayed"], true, "{replay}");
    let mismatch = h.apply(&h.owner, "c2", counter(1, "other")).await;
    assert_eq!(mismatch["code"], "WIRE.IDEMPOTENCY_MISMATCH", "{mismatch}");
    assert_eq!(h.text(&format!("SELECT CONCAT(COUNT(*), ':', MAX(hits)) FROM `{SOURCE}`.`counter` WHERE owner_id=1 AND code='sku'")).await, "1:1");

    // Simultaneous requests for one absent key: exactly one creates, every other resolves to that row.
    let request = counter(1, "race");
    let (r0, r1, r2, r3, r4, r5) = tokio::join!(
        apply_retrying(&h, &h.owner, "race-0", request.clone()),
        apply_retrying(&h, &h.owner, "race-1", request.clone()),
        apply_retrying(&h, &h.owner, "race-2", request.clone()),
        apply_retrying(&h, &h.owner, "race-3", request.clone()),
        apply_retrying(&h, &h.owner, "race-4", request.clone()),
        apply_retrying(&h, &h.owner, "race-5", request.clone())
    );
    let results = [r0, r1, r2, r3, r4, r5];
    for result in &results {
        assert_eq!(result["ok"], true, "{result}");
    }
    assert_eq!(results.iter().filter(|r| r["outcome"] == "created").count(), 1, "{results:?}");
    let ids: std::collections::BTreeSet<String> = results.iter().map(|r| r["id"].to_string()).collect();
    assert_eq!(ids.len(), 1, "{results:?}");
    assert_eq!(h.text(&format!("SELECT CONCAT(COUNT(*), ':', MAX(hits)) FROM `{SOURCE}`.`counter` WHERE owner_id=1 AND code='race'")).await, "1:5");

    // Two actors use the same code independently.
    let own = h.apply(&h.other, "c1", counter(2, "sku")).await;
    assert_eq!(own["outcome"], "created", "{own}");
    assert_ne!(own["id"], created["id"]);

    // Cross-tenant: slug is unique across tenants. The other tenant sees a generic conflict and changes nothing.
    let mine = h.apply(&h.owner, "s1", slug(1, "taken", "t1")).await;
    assert_eq!(mine["outcome"], "created", "{mine}");
    let stolen = h.apply(&h.other, "s2", slug(2, "taken", "t2")).await;
    assert_eq!((stolen["ok"].clone(), stolen["code"].clone()), (json!(false), json!("WIRE.ALREADY_EXISTS")), "{stolen}");
    assert!(stolen.get("id").is_none() && stolen.get("outcome").is_none(), "{stolen}");
    assert_eq!(h.text(&format!("SELECT CONCAT(owner_id, ':', hits, ':', tag) FROM `{SOURCE}`.`slug` WHERE slug='taken'")).await, "1:0:t1");
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`slug`")).await, 1);
    let forged = h.apply(&h.other, "s3", slug(1, "taken", "t1")).await;
    assert_eq!(forged["ok"], false, "{forged}");
    assert_ne!(forged["outcome"], "updated");
    let anonymous = post(h.addr, "/apply", None, &h.contract, &json!({"key":"s4","request":slug(1, "taken", "t1")})).await;
    assert_eq!(anonymous["ok"], false, "{anonymous}");
    assert_eq!(h.count(&format!("SELECT hits FROM `{SOURCE}`.`slug` WHERE slug='taken'")).await, 0);

    // A conflict on another unique constraint is not an update of the row the declared key points to.
    let other_unique = h.apply(&h.owner, "s5", slug(1, "second", "t1")).await;
    assert_eq!((other_unique["ok"].clone(), other_unique["code"].clone()), (json!(false), json!("WIRE.ALREADY_EXISTS")), "{other_unique}");
    assert_eq!(h.count(&format!("SELECT hits FROM `{SOURCE}`.`slug` WHERE slug='taken'")).await, 0);

    // Two tenants racing for one global slug: one creates it, the other only sees the generic conflict.
    let (a, b) = tokio::join!(
        apply_retrying(&h, &h.owner, "slug-race-1", slug(1, "contested", "r1")),
        apply_retrying(&h, &h.other, "slug-race-2", slug(2, "contested", "r2"))
    );
    let outcome = |v: &Value| v["outcome"].as_str().or(v["code"].as_str()).unwrap_or("?").to_string();
    let mut seen = [outcome(&a), outcome(&b)];
    seen.sort();
    assert_eq!(seen, ["WIRE.ALREADY_EXISTS".to_string(), "created".to_string()], "{a} {b}");
    assert_eq!(h.text(&format!("SELECT CONCAT(COUNT(*), ':', MAX(hits)) FROM `{SOURCE}`.`slug` WHERE slug='contested'")).await, "1:0");

    // The update path is authorized by the transition itself: `from hits < 2` stops the third call and rolls it back.
    for i in 0..2 {
        let result = h.apply(&h.owner, &format!("s-up-{i}"), slug(1, "taken", "t1")).await;
        assert_eq!(result["outcome"], "updated", "{result}");
    }
    let refused = h.apply(&h.owner, "s-up-2", slug(1, "taken", "t1")).await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(h.count(&format!("SELECT hits FROM `{SOURCE}`.`slug` WHERE slug='taken'")).await, 2);
    assert_eq!(
        h.count(&format!("SELECT COUNT(*) FROM `{META}`.`aip_idem` WHERE idem_key='s-up-2'")).await,
        0,
        "a refused upsert must not settle a journal entry"
    );

    // The insert path is authorized too: a candidate the create `allow` refuses is never inserted or updated.
    let denied = h.apply(&h.owner, "d1", counter(2, "sku")).await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert_eq!(h.count(&format!("SELECT hits FROM `{SOURCE}`.`counter` WHERE owner_id=2 AND code='sku'")).await, 0);

    // Only declared shapes.
    for (key, request, code) in [
        ("b1", json!({"upsert":"Counter","values":{"owner":"1","code":"x","hits":0},"key":["code"]}), "WIRE.UNKNOWN_KEY"),
        ("b2", json!({"upsert":"Counter","values":{"owner":"1","code":"x","hits":0},"onConflict":"bump"}), "WIRE.UNKNOWN_KEY"),
        ("b3", json!({"upsert":"Plain","values":{"owner":"1","code":"x"}}), "WIRE.NOT_EXPOSED"),
        ("b4", json!({"upsert":"Nope","values":{}}), "WIRE.NOT_EXPOSED"),
        ("b5", json!({"upsert":"Counter","values":[]}), "WIRE.BAD_VALUE"),
        ("b6", json!({"upsert":"Counter","values":{"owner":"1","hits":0}}), "WIRE.BAD_VALUE"),
        ("b7", json!({"upsert":"Counter","values":{"owner":"1","code":"x","hits":0},"update":{"target":{"ids":["1"]}}}), "WIRE.UNKNOWN_KEY"),
    ] {
        let result = h.apply(&h.owner, key, request).await;
        assert_eq!((result["ok"].clone(), result["code"].clone()), (json!(false), json!(code)), "{key}: {result}");
    }
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.`counter` WHERE code='x'")).await, 0);
}
