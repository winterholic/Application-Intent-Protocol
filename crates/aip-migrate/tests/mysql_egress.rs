#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! HTTP-11 on MySQL 8.4: the outbound rate-limit counters (`aip_egress_limits`) over a real server. Fixed windows on the database
//! clock, every scope of a call admitted together or not at all, and one limit shared by every connection and instance.
//! Run with `-- --ignored` against a run-owned container (`scripts/mysql-live-fixture.sh`).
use aip_execution::egress::{self, EgressDecision, EgressLimiter, EgressLimits, EgressRate, EgressWindow};
use aip_migrate::mysql_driver::{MysqlDriver, mysql_async::prelude::Queryable};
use aip_migrate::mysql_egress::MysqlEgressLimiter;
use std::sync::Arc;
use std::time::Duration;

const META: &str = "aip_t_egress_meta";
const SOURCE: &str = "aip_t_egress_src";
const FACTS: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Harness {
    url: String,
    driver: MysqlDriver,
    _serial: tokio::sync::MutexGuard<'static, ()>,
}

impl Harness {
    async fn new() -> Self {
        let serial = SERIAL.lock().await;
        let url = std::env::var("AIP_TEST_MYSQL_URL").expect("set AIP_TEST_MYSQL_URL to a run-owned MySQL 8.4 container");
        aip_test_support::validate_mysql_admin_url(&url).unwrap_or_else(|reason| panic!("AIP_TEST_MYSQL_URL is unsafe: {reason}"));
        let driver = MysqlDriver::connect(&url).await.expect("admin connection");
        let mut setup = driver.pool().get_conn().await.unwrap();
        for schema in [META, SOURCE] {
            setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
        }
        setup.query_drop(format!("CREATE DATABASE `{SOURCE}`")).await.unwrap();
        setup.query_drop(format!("CREATE TABLE `{SOURCE}`.`t` (id INT PRIMARY KEY) ENGINE=InnoDB")).await.unwrap();
        drop(setup);
        driver.ensure_meta_schema_bootstrap(META, SOURCE, FACTS).await.expect("meta bootstrap creates the egress table");
        Self { url, driver, _serial: serial }
    }

    /// One more server instance: its own driver and connection pool.
    async fn instance(&self) -> MysqlEgressLimiter {
        MysqlEgressLimiter::new(MysqlDriver::connect(&self.url).await.unwrap(), META).unwrap()
    }

    async fn used(&self) -> Vec<i64> {
        self.driver
            .pool()
            .get_conn()
            .await
            .unwrap()
            .query(format!("SELECT CAST(used AS SIGNED) FROM `{META}`.aip_egress_limits ORDER BY used"))
            .await
            .unwrap()
    }
}

fn window(limit: u32, millis: u64) -> EgressWindow {
    EgressWindow { limit, window: Duration::from_millis(millis) }
}

fn rate(limit: u32) -> EgressRate {
    EgressRate { sustained: window(limit, 60_000), burst: None }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn instances_racing_for_one_limit_admit_exactly_the_limit_and_count_only_admitted_calls() {
    let h = Harness::new().await;
    let limiters = [Arc::new(h.instance().await), Arc::new(h.instance().await)];
    limiters[0].check_storage().await.unwrap();
    let scopes = Arc::new(egress::scopes("crm", "alice", &EgressLimits { endpoint: Some(rate(5)), principal: None }));
    let mut calls = Vec::new();
    for index in 0..24 {
        let (limiter, scopes) = (limiters[index % 2].clone(), scopes.clone());
        calls.push(tokio::spawn(async move { limiter.admit(&scopes).await.unwrap() }));
    }
    let mut allowed = 0;
    for call in calls {
        match call.await.unwrap() {
            EgressDecision::Allowed => allowed += 1,
            EgressDecision::Limited { retry_after_ms } => assert!((1..=60_000).contains(&retry_after_ms), "{retry_after_ms}"),
        }
    }
    assert_eq!(allowed, 5);
    assert_eq!(h.used().await, vec![5], "refused calls were rolled back, not counted");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn a_refusal_in_one_scope_leaves_the_others_uncounted_and_windows_reset_on_the_database_clock() {
    let h = Harness::new().await;
    let limiter = h.instance().await;
    let both = EgressLimits { endpoint: Some(rate(10)), principal: Some(rate(1)) };
    let alice = egress::scopes("crm", "alice", &both);
    assert_eq!(limiter.admit(&alice).await.unwrap(), EgressDecision::Allowed);
    for _ in 0..3 {
        assert!(matches!(limiter.admit(&alice).await.unwrap(), EgressDecision::Limited { .. }));
    }
    assert_eq!(h.used().await, vec![1, 1], "the endpoint scope did not keep the refused calls");
    // Bob has his own principal scope; the endpoint scope is shared with Alice.
    assert_eq!(limiter.admit(&egress::scopes("crm", "bob", &both)).await.unwrap(), EgressDecision::Allowed);
    assert_eq!(h.used().await, vec![1, 1, 2]);
    // An ended window starts again at one, on the database clock.
    h.driver
        .pool()
        .get_conn()
        .await
        .unwrap()
        .query_drop(format!("UPDATE `{META}`.aip_egress_limits SET reset_at=DATE_SUB(UTC_TIMESTAMP(6),INTERVAL 1 SECOND)"))
        .await
        .unwrap();
    assert_eq!(limiter.admit(&alice).await.unwrap(), EgressDecision::Allowed);
    assert_eq!(h.used().await, vec![1, 1], "expired rows were reclaimed or restarted at one");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn a_burst_window_caps_a_short_spike() {
    let h = Harness::new().await;
    let limiter = h.instance().await;
    let rate = EgressRate { sustained: window(100, 60_000), burst: Some(window(2, 700)) };
    let scopes = egress::scopes("crm", "alice", &EgressLimits { endpoint: Some(rate), principal: None });
    assert_eq!(limiter.admit(&scopes).await.unwrap(), EgressDecision::Allowed);
    assert_eq!(limiter.admit(&scopes).await.unwrap(), EgressDecision::Allowed);
    assert!(matches!(limiter.admit(&scopes).await.unwrap(), EgressDecision::Limited { retry_after_ms: 1..=700 }));
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(limiter.admit(&scopes).await.unwrap(), EgressDecision::Allowed);
    assert_eq!(h.used().await, vec![1, 3], "burst window restarted, sustained window kept its three admitted calls");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn missing_storage_and_malformed_scopes_are_unavailable_not_allowed() {
    let h = Harness::new().await;
    let limiter = h.instance().await;
    let scopes = egress::scopes("crm", "alice", &EgressLimits { endpoint: Some(rate(5)), principal: None });
    h.driver.pool().get_conn().await.unwrap().query_drop(format!("DROP TABLE `{META}`.aip_egress_limits")).await.unwrap();
    assert!(limiter.admit(&scopes).await.is_err());
    assert!(limiter.check_storage().await.is_err());
    let mut conn = h.driver.pool().get_conn().await.unwrap();
    conn.query_drop(aip_migrate::mysql_egress::egress_limit_ddl(META)).await.unwrap();
    drop(conn);
    limiter.check_storage().await.unwrap();
    assert!(limiter.admit(&[]).await.is_err());
    assert!(limiter.admit(&[scopes[0].clone(), scopes[0].clone()]).await.is_err());
    let mut bad = scopes[0].clone();
    bad.key = "not-a-digest".into();
    assert!(limiter.admit(&[bad]).await.is_err());
    assert!(MysqlEgressLimiter::new(MysqlDriver::connect(&h.url).await.unwrap(), "x`; DROP DATABASE y; --").is_err());
    assert_eq!(h.used().await, Vec::<i64>::new());
}
