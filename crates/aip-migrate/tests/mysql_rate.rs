#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! SEC-12 on MySQL 8.4: the inbound sliding-window counters (`aip_rate_limits`) over a real server. One limit shared by every
//! connection and instance, every scope of a call admitted together or not at all, and no interval of one window admitting more
//! than the limit. Run with `-- --ignored` against a run-owned container (`scripts/mysql-live-fixture.sh`).
use aip_execution::rate_limit::{Decision, Policy, RateStore};
use aip_migrate::mysql_driver::{MysqlDriver, mysql_async::prelude::Queryable};
use aip_migrate::mysql_rate::MysqlRateStore;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

const META: &str = "aip_t_rate_meta";
const SOURCE: &str = "aip_t_rate_src";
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
        driver.ensure_meta_schema_bootstrap(META, SOURCE, FACTS).await.expect("meta bootstrap creates the rate table");
        Self { url, driver, _serial: serial }
    }

    /// One more server instance: its own driver and connection pool.
    async fn instance(&self) -> MysqlRateStore {
        MysqlRateStore::new(MysqlDriver::connect(&self.url).await.unwrap(), META).unwrap()
    }

    async fn used(&self) -> Vec<i64> {
        self.driver
            .pool()
            .get_conn()
            .await
            .unwrap()
            .query(format!("SELECT CAST(used AS SIGNED) FROM `{META}`.aip_rate_limits ORDER BY used"))
            .await
            .unwrap()
    }
}

fn policy(limit: u32, millis: u64) -> Policy {
    Policy { limit, window: Duration::from_millis(millis) }
}

async fn spend(store: &MysqlRateStore, scopes: &[(&str, &str, Policy, u32)]) -> Result<Decision, String> {
    store.check_weighted(scopes, Instant::now() + Duration::from_secs(5)).await
}

#[tokio::test]
#[ignore = "needs a run-owned MySQL 8.4 container (AIP_TEST_MYSQL_URL)"]
async fn instances_share_one_limit_and_a_refusal_spends_nothing() {
    let h = Harness::new().await;
    let (one, two) = (h.instance().await, h.instance().await);
    one.check_storage().await.unwrap();
    let narrow = policy(3, 60_000);
    let wide = policy(100, 60_000);
    for store in [&one, &two, &one] {
        assert_eq!(spend(store, &[("p", "read", narrow, 1)]).await.unwrap(), Decision::Allowed);
    }
    assert!(matches!(spend(&two, &[("p", "read", narrow, 1)]).await.unwrap(), Decision::Limited { retry_after_ms: 1..=60_000 }));
    assert_eq!(spend(&two, &[("q", "read", narrow, 1)]).await.unwrap(), Decision::Allowed, "another principal has its own window");
    // Two scopes of one call: the narrow one refuses, so the wide one keeps nothing of the call.
    let before = h.used().await;
    assert!(matches!(spend(&one, &[("p", "read", narrow, 1), ("t", "wide", wide, 40)]).await.unwrap(), Decision::Limited { .. }));
    assert_eq!(h.used().await, before, "a refused call spends nothing in any scope");
    // A weight above the whole limit is refused up front and creates no row.
    assert!(matches!(spend(&one, &[("big", "cost", wide, 101)]).await.unwrap(), Decision::Limited { .. }));
    assert_eq!(h.used().await, before);
    assert!(spend(&one, &[("z", "x", wide, 0)]).await.is_err());
    assert!(spend(&one, &[]).await.is_err());
    assert!(spend(&one, &[("a", "x", wide, 1), ("a", "x", wide, 1)]).await.is_err());
    // Weighted spend adds up exactly.
    assert_eq!(spend(&one, &[("w", "cost", wide, 60)]).await.unwrap(), Decision::Allowed);
    assert_eq!(spend(&two, &[("w", "cost", wide, 30)]).await.unwrap(), Decision::Allowed);
    assert!(matches!(spend(&one, &[("w", "cost", wide, 11)]).await.unwrap(), Decision::Limited { .. }));
    assert_eq!(spend(&two, &[("w", "cost", wide, 10)]).await.unwrap(), Decision::Allowed);
}

#[tokio::test]
#[ignore = "needs a run-owned MySQL 8.4 container (AIP_TEST_MYSQL_URL)"]
async fn racing_instances_never_admit_more_than_the_limit() {
    let h = Harness::new().await;
    let mut instances = Vec::new();
    for _ in 0..4 {
        instances.push(Arc::new(h.instance().await));
    }
    let mut racers = Vec::new();
    for n in 0..16 {
        let store = instances[n % instances.len()].clone();
        racers.push(tokio::spawn(async move {
            spend(&store, &[("racer", "narrow", policy(5, 60_000), 1), ("racer", "other", policy(100, 60_000), 1)]).await.unwrap()
        }));
    }
    let mut admitted = 0;
    for racer in racers {
        if racer.await.unwrap() == Decision::Allowed {
            admitted += 1;
        }
    }
    assert_eq!(admitted, 5);
    assert_eq!(h.used().await, vec![5, 5], "both racing scopes counted exactly the five admitted calls");
}

/// The weakness of a fixed window: eight scopes each spend their whole limit, wait most of a window and try again. A fixed window
/// renews inside that wait for most scopes and would admit the second burst; the sliding window refuses every one of them.
#[tokio::test]
#[ignore = "needs a run-owned MySQL 8.4 container (AIP_TEST_MYSQL_URL)"]
async fn a_second_burst_inside_one_window_is_refused_whatever_the_clock_boundary() {
    let h = Harness::new().await;
    let store = h.instance().await;
    let p = policy(4, 3000);
    let scopes: Vec<String> = (0..8).map(|n| format!("burst-{n}")).collect();
    for scope in &scopes {
        for _ in 0..4 {
            assert_eq!(spend(&store, &[(scope, "read", p, 1)]).await.unwrap(), Decision::Allowed);
        }
        tokio::time::sleep(Duration::from_millis(11)).await;
    }
    // The whole first round took well under a second, so every first burst is still inside the 3 s window here.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    for scope in &scopes {
        let decision = spend(&store, &[(scope, "read", p, 1)]).await.unwrap();
        assert!(matches!(decision, Decision::Limited { retry_after_ms } if (1..=3000).contains(&retry_after_ms)), "{scope}: {decision:?}");
    }
    tokio::time::sleep(Duration::from_millis(2000)).await;
    for scope in &scopes {
        assert_eq!(spend(&store, &[(scope, "read", p, 1)]).await.unwrap(), Decision::Allowed, "{scope} frees up after the window");
    }
}

#[tokio::test]
#[ignore = "needs a run-owned MySQL 8.4 container (AIP_TEST_MYSQL_URL)"]
async fn an_ended_state_starts_again_and_storage_loss_fails_closed() {
    let h = Harness::new().await;
    let store = h.instance().await;
    let p = policy(2, 60_000);
    for _ in 0..2 {
        assert_eq!(spend(&store, &[("e", "read", p, 1)]).await.unwrap(), Decision::Allowed);
    }
    assert!(matches!(spend(&store, &[("e", "read", p, 1)]).await.unwrap(), Decision::Limited { .. }));
    h.driver
        .pool()
        .get_conn()
        .await
        .unwrap()
        .query_drop(format!("UPDATE `{META}`.aip_rate_limits SET reset_at=DATE_SUB(UTC_TIMESTAMP(6),INTERVAL 1 SECOND)"))
        .await
        .unwrap();
    assert_eq!(spend(&store, &[("e", "read", p, 1)]).await.unwrap(), Decision::Allowed);
    // A deadline that has already passed is a refusal, not a hang.
    assert!(store.check_weighted(&[("e", "read", p, 1)], Instant::now()).await.is_err());
    // The table gone: no counter, no admission.
    let mut conn = h.driver.pool().get_conn().await.unwrap();
    conn.query_drop(format!("RENAME TABLE `{META}`.aip_rate_limits TO `{META}`.aip_rate_limits_away")).await.unwrap();
    assert!(store.check_storage().await.is_err());
    assert!(spend(&store, &[("e", "read", p, 1)]).await.is_err(), "storage loss fails closed");
    conn.query_drop(format!("RENAME TABLE `{META}`.aip_rate_limits_away TO `{META}`.aip_rate_limits")).await.unwrap();
    assert!(store.check_storage().await.is_ok());
    assert!(MysqlRateStore::new(MysqlDriver::connect(&h.url).await.unwrap(), "bad schema;").is_err());
}
