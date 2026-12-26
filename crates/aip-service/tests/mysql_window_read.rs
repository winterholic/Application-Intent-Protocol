#![cfg(feature = "mysql")]
//! DATA-14 on MySQL 8.4: the declared window projections return exactly what the independent Rust oracle computes from the
//! policy-visible rows, hidden rows never move a rank or a running value, and the `windowRows` probe fails the read whole.
//! The PostgreSQL twin is `spikes/spike-v2-read/tests/window.rs`; both share `window_oracle`.
//! Run with `-- --ignored` against a run-owned MySQL container (`scripts/mysql-live-fixture.sh`).
// The oracle file is also compiled by the standalone spike-v2-read crate, whose default rustfmt style differs from
// this workspace's rustfmt.toml; formatting it from both sides never converges, so only the spike's style owns it.
#[rustfmt::skip]
#[path = "../../../spikes/spike-v2-read/tests/window_oracle/mod.rs"]
mod window_oracle;

use aip_migrate::mysql_backend::MysqlBackend;
use aip_migrate::mysql_driver::{MysqlDeploymentFence, MysqlDriver, mysql_async::prelude::Queryable};
use aip_migrate::mysql_external::view_statements;
use serde_json::{Value, json};
use spike_v1_fixture::{Form, load_str};
use spike_v2_read::backend::RelationalBackend;
use spike_v2_read::external::{Mapping, Table};
use spike_v2_read::id_wire::IdWire;
use spike_v2_read::plan::{Caller, Reject, plan_read_in};
use spike_v2_read::sqlgen::{self, Dialect};
use window_oracle::{DEF, expected, insert_sql};

const META: &str = "aip_t_mysql_window_meta";
const SOURCE: &str = "aip_t_mysql_window_src";

fn caller(actor: Option<i64>) -> Caller {
    Caller { actor_id: actor, now: "2026-12-26T00:00:00Z".into() }
}

async fn run(backend: &MysqlBackend, facts: &Value, request: Value, actor: Option<i64>) -> Result<Vec<Value>, Reject> {
    let plan = plan_read_in(Dialect::MySql, facts, &request, &caller(actor), IdWire::SafeNumber)?;
    backend.read(&plan, IdWire::SafeNumber).await
}

#[tokio::test]
#[ignore = "needs AIP_TEST_MYSQL_URL pointing at a run-owned MySQL 8.4 container"]
async fn mysql_windows_match_the_oracle_and_fail_closed() {
    let admin_url = std::env::var("AIP_TEST_MYSQL_URL").expect("set AIP_TEST_MYSQL_URL to a run-owned MySQL 8.4 container");
    aip_test_support::validate_mysql_admin_url(&admin_url).unwrap_or_else(|reason| panic!("AIP_TEST_MYSQL_URL is unsafe: {reason}"));
    assert!(admin_url.starts_with("mysql://"), "this test targets MySQL 8.4");
    let facts = load_str(DEF, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    sqlgen::try_set_schema(META).unwrap();

    let admin = MysqlDriver::connect(&admin_url).await.expect("admin connection");
    let mut setup = admin.pool().get_conn().await.unwrap();
    for schema in [META, SOURCE] {
        setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
    }
    setup.query_drop(format!("CREATE DATABASE `{SOURCE}`")).await.unwrap();
    for statement in [
        "CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB",
        "CREATE TABLE trade (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY, owner_id BIGINT NOT NULL, market VARCHAR(255) NOT NULL, \
         symbol VARCHAR(255) NOT NULL, day DATE NOT NULL, volume BIGINT NOT NULL, price DECIMAL(10,2) NULL, secret VARCHAR(255) NOT NULL) ENGINE=InnoDB",
    ] {
        setup.query_drop(format!("USE `{SOURCE}`")).await.unwrap();
        setup.query_drop(statement).await.unwrap_or_else(|e| panic!("{statement}: {e}"));
    }
    setup.query_drop(format!("USE `{SOURCE}`")).await.unwrap();
    for statement in insert_sql("").split("; ") {
        setup.query_drop(statement).await.unwrap_or_else(|e| panic!("{statement}: {e}"));
    }
    let mut mapping = Mapping { schema: SOURCE.into(), tables: Default::default() };
    for (resource, definition) in facts["resources"].as_object().unwrap() {
        let columns =
            definition["fields"].as_object().unwrap().keys().map(|field| (field.clone(), sqlgen::column(&facts, resource, field).unwrap())).collect();
        mapping.tables.insert(resource.clone(), Table { table: sqlgen::snake(resource), columns, shared_pk_without_fk: false });
    }
    let facts_digest = spike_v1_fixture::digest(&facts);
    let fingerprint = admin.ensure_meta_schema_bootstrap(META, SOURCE, &facts_digest).await.expect("meta bootstrap");
    for statement in view_statements(META, &facts, &mapping).unwrap() {
        setup.query_drop(statement).await.unwrap_or_else(|e| panic!("view: {e}"));
    }
    setup.query_drop("DROP USER IF EXISTS 'aip_t_window'@'%'").await.unwrap();
    setup.query_drop("CREATE USER 'aip_t_window'@'%' IDENTIFIED BY 'window_test_only'").await.unwrap();
    for schema in [META, SOURCE] {
        setup.query_drop(format!("GRANT SELECT, CREATE TEMPORARY TABLES ON `{schema}`.* TO 'aip_t_window'@'%'")).await.unwrap();
    }
    let host = admin_url.split_once('@').unwrap().1.split('/').next().unwrap();
    let runtime = MysqlDriver::from_url(&format!("mysql://aip_t_window:window_test_only@{host}/{SOURCE}")).unwrap();
    let fence = MysqlDeploymentFence::from_fingerprint(META, SOURCE, &facts_digest, &fingerprint).unwrap();
    let backend = MysqlBackend::new(runtime, fence);
    backend.check_server_profile().await.expect("MySQL 8.4 strict profile");

    let select = ["id", "market", "symbol", "day", "volume", "price"];
    let all = ["top", "dense", "pos", "run", "avg3", "spread"];
    let request = |select: &[&str], windows: &[&str]| json!({"read":"Trade","window":windows,"select":select});
    for actor in [1, 2] {
        for first in all {
            let mut windows: Vec<&str> = all.to_vec();
            windows.retain(|w| *w != first);
            windows.insert(0, first);
            let windows = &windows[..4];
            let rows = run(&backend, &facts, request(&select, windows), Some(actor)).await.unwrap_or_else(|e| panic!("{e:?}"));
            assert_eq!(rows, expected(Some(actor), &select, windows, None, None, 50), "actor {actor}, first {first}");
        }
    }
    assert_eq!(run(&backend, &facts, request(&select, &["top"]), None).await.unwrap(), Vec::<Value>::new());

    let mut req = request(&select, &["top", "dense", "pos"]);
    req["partition"] = json!({"market": "A"});
    req["rankAtMost"] = json!({"top": 2});
    assert_eq!(
        run(&backend, &facts, req.clone(), Some(1)).await.unwrap(),
        expected(Some(1), &select, &["top", "dense", "pos"], Some(("market", "A")), Some(("top", 2)), 50)
    );
    req["limit"] = json!(1);
    assert_eq!(run(&backend, &facts, req, Some(1)).await.unwrap().len(), 1);
    let mut req = request(&["id"], &["run"]);
    req["partition"] = json!({"symbol": "s1"});
    assert_eq!(run(&backend, &facts, req, Some(1)).await.unwrap(), expected(Some(1), &["id"], &["run"], Some(("symbol", "s1")), None, 50));

    // The same bound as PostgreSQL: more visible rows than `windowRows` fails whole with the same code.
    setup.query_drop(format!("USE `{SOURCE}`")).await.unwrap();
    let extra = (100..105).map(|i| format!("({i},1,'A','s9','2026-02-01',{i},NULL,'x')")).collect::<Vec<_>>().join(",");
    setup.query_drop(format!("INSERT INTO trade(id,owner_id,market,symbol,day,volume,price,secret) VALUES {extra}")).await.unwrap();
    let error = run(&backend, &facts, request(&["id"], &["top"]), Some(1)).await.err().unwrap();
    assert_eq!(error.code, "WIRE.WINDOW_INPUT_EXCEEDED", "{error:?}");
    assert!(run(&backend, &facts, request(&["id"], &["top"]), Some(2)).await.is_ok(), "the probe counts only rows the actor may read");
    let mut narrowed = request(&["id"], &["run"]);
    narrowed["partition"] = json!({"symbol": "s9"});
    assert_eq!(run(&backend, &facts, narrowed, Some(1)).await.unwrap().len(), 5);

    for schema in [META, SOURCE] {
        setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
    }
    setup.query_drop("DROP USER IF EXISTS 'aip_t_window'@'%'").await.unwrap();
}
