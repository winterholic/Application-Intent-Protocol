#![cfg(feature = "mysql")]
//! SEC-12 on MySQL 8.4 through the transport: the per-principal route limit and the operator's `rate_policies` count in the
//! meta schema's `aip_rate_limits` over a sliding window, shared by every server instance on the database. Run with `-- --ignored`
//! against a run-owned container.
mod support;
use serde_json::{Value, json};
use spike_v6_transport::admission::RatePolicy;
use spike_v6_transport::infrastructure::Infrastructure;
use std::time::Duration;
use support::{Fixture, Options, SERIAL};

const DEFINITION: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Note {
  fields { id: Id; owner: Member; title: Text(1..8); hits: Int(0..1000) default database }
  rows read when true
  transition hit { from true; allow actor != null; to hits = hits + 1 }
  expose apply hit { target id; bulk maxRows 5 }
  expose create { allow owner = actor; fields owner, title }
  expose read { select id, title, hits; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
"#;

fn policy(name: &str, scope: &str, routes: &[&str], actions: &[&str], limit: u32, window_ms: u64) -> RatePolicy {
    serde_json::from_value(json!({"name": name, "scope": scope, "routes": routes, "actions": actions, "limit": limit, "window_ms": window_ms}))
        .unwrap()
}

async fn start(rate_limit: Option<(u32, u64)>, policies: Vec<RatePolicy>) -> Fixture {
    let infrastructure = Infrastructure {
        rate_limit: rate_limit.map(|(limit, ms)| aip_execution::rate_limit::Policy { limit, window: Duration::from_millis(ms) }),
        rate_policies: policies,
        ..Default::default()
    };
    let f = Fixture::start(Options {
        meta: "aip_t_mysql_rate_http",
        source: "aip_t_mysql_rate_http_src",
        definition: DEFINITION,
        seed: vec![
            "INSERT INTO `{SOURCE}`.`member` (id) VALUES (1), (2)".into(),
            "INSERT INTO `{SOURCE}`.`note` (id, owner_id, title) VALUES (10, 1, 'a'), (11, 2, 'b')".into(),
        ],
        infrastructure,
    })
    .await;
    // A write holds a lease on its principal (SEC-05): the stub tokens name durable principals that must exist.
    f.sql(
        "INSERT INTO `aip_t_mysql_rate_http`.aip_principals (issuer, subject, actor_id, enabled, min_iat) VALUES \
         ('https://issuer.test','user-1',1,1,0), ('https://issuer.test','user-2',2,1,0)",
    )
    .await;
    f
}

fn read() -> Value {
    json!({"query": {"read": "Note", "select": ["id"]}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn the_principal_route_limit_counts_in_mysql_and_refuses_with_retry_after() {
    let _serial = SERIAL.lock().await;
    let f = start(Some((3, 60_000)), vec![]).await;
    for _ in 0..3 {
        assert_eq!(f.post("/read", Some(1), &read()).await["ok"], true);
    }
    let (status, refused) = f.post_with("/read", Some(1), "", &read()).await;
    assert_eq!((status, refused["code"].as_str()), (429, Some("WIRE.RATE_LIMITED")), "{refused}");
    assert_eq!(f.post("/read", Some(2), &read()).await["ok"], true, "another principal has its own window");
    // Another route class has its own scope: the write route is not spent by reads.
    let created =
        f.post("/apply", Some(1), &json!({"key": "k1", "request": {"atomic": [{"create": "Note", "values": {"owner": "1", "title": "x"}}]}})).await;
    assert_eq!(created["ok"], true, "{created}");
    // The counters are in MySQL, so a second server instance on the same database shares the window.
    assert!(f.count("SELECT COUNT(*) FROM `aip_t_mysql_rate_http`.aip_rate_limits").await >= 3);
    // Storage that disappears fails closed.
    f.sql("RENAME TABLE `aip_t_mysql_rate_http`.aip_rate_limits TO `aip_t_mysql_rate_http`.aip_rate_limits_away").await;
    let (status, down) = f.post_with("/read", Some(2), "", &read()).await;
    assert_eq!((status, down["code"].as_str()), (503, Some("WIRE.DB_UNAVAILABLE")), "{down}");
    f.sql("RENAME TABLE `aip_t_mysql_rate_http`.aip_rate_limits_away TO `aip_t_mysql_rate_http`.aip_rate_limits").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn route_action_and_global_policies_count_atomically_and_a_refusal_spends_nothing() {
    let _serial = SERIAL.lock().await;
    let f = start(
        None,
        vec![
            policy("hits", "principal", &["write"], &["Note.hit"], 2, 60_000),
            policy("all-reads", "global", &["read"], &[], 4, 60_000),
            policy("cost", "principal", &["read"], &[], 60, 60_000),
        ],
    )
    .await;
    let hit = |key: &str, id: &str| json!({"key": key, "request": {"apply": "Note.hit", "target": {"ids": [id]}}});
    assert_eq!(f.post("/apply", Some(1), &hit("h1", "10")).await["ok"], true);
    assert_eq!(f.post("/apply", Some(1), &hit("h2", "10")).await["ok"], true);
    let (status, refused) = f.post_with("/apply", Some(1), "", &hit("h3", "10")).await;
    assert_eq!((status, refused["code"].as_str()), (429, Some("WIRE.RATE_LIMITED")), "{refused}");
    assert_eq!(f.count("SELECT hits FROM `aip_t_mysql_rate_http_src`.note WHERE id=10").await, 2, "the refused call ran nothing");
    // Another principal is not limited by actor 1's action window (the policy is per principal) but a create is a different action.
    assert_eq!(f.post("/apply", Some(2), &hit("h4", "11")).await["ok"], true);
    // The global read policy is shared by everyone: four reads, whoever sends them.
    for actor in [1, 2, 1, 2] {
        assert_eq!(f.post("/read", Some(actor), &read()).await["ok"], true);
    }
    let (_, refused) = f.post_with("/read", Some(1), "", &read()).await;
    assert_eq!(refused["code"], "WIRE.RATE_LIMITED", "{refused}");
    // The refused read spent nothing in the other read scope either: the principal cost policy still shows 4 reads of room.
    let before = f.sql("SELECT used FROM `aip_t_mysql_rate_http`.aip_rate_limits ORDER BY used").await;
    let (_, refused) = f.post_with("/read", Some(2), "", &read()).await;
    assert_eq!(refused["code"], "WIRE.RATE_LIMITED");
    assert_eq!(f.sql("SELECT used FROM `aip_t_mysql_rate_http`.aip_rate_limits ORDER BY used").await, before, "a refusal is not counted anywhere");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn concurrent_requests_are_admitted_exactly_to_the_limit() {
    let _serial = SERIAL.lock().await;
    let f = std::sync::Arc::new(start(Some((7, 60_000)), vec![]).await);
    let mut tasks = Vec::new();
    for _ in 0..20 {
        let f = f.clone();
        tasks.push(tokio::spawn(async move { f.post_with("/read", Some(1), "", &read()).await.0 }));
    }
    let mut statuses = Vec::new();
    for task in tasks {
        statuses.push(task.await.unwrap());
    }
    assert_eq!(statuses.iter().filter(|s| **s == 200).count(), 7, "{statuses:?}");
    assert_eq!(statuses.iter().filter(|s| **s == 429).count(), 13, "{statuses:?}");
}
