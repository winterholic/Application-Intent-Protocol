use aip_execution::rate_limit::{Decision, Policy, RateLimiter};
use std::time::Duration;

#[tokio::test]
async fn separate_connections_share_an_atomic_limit_and_expired_windows_reset() {
    let (mut db, driver) = tokio_postgres::connect(aip_test_support::test_database_url!(), tokio_postgres::NoTls).await.unwrap();
    let task = tokio::spawn(driver);
    let schema = format!("aip_rate_{}", std::process::id());
    db.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
    let limiter = RateLimiter::new(&schema).unwrap();
    limiter.install(&db).await.unwrap();
    let policy = Policy { limit: 3, window: Duration::from_secs(60) };
    for _ in 0..3 {
        assert_eq!(limiter.check(&mut db, "principal-a", "read", policy).await.unwrap(), Decision::Allowed);
    }
    let (mut other, other_driver) = tokio_postgres::connect(aip_test_support::test_database_url!(), tokio_postgres::NoTls).await.unwrap();
    let other_task = tokio::spawn(other_driver);
    assert!(matches!(limiter.check(&mut other, "principal-a", "read", policy).await.unwrap(), Decision::Limited { retry_after_ms: 1..=60000 }));
    assert_eq!(limiter.check(&mut other, "principal-b", "read", policy).await.unwrap(), Decision::Allowed);
    assert_eq!(limiter.check(&mut other, "principal-a", "write", policy).await.unwrap(), Decision::Allowed);
    db.batch_execute(&format!("UPDATE {schema}.aip_rate_limits SET reset_at=clock_timestamp()-interval '1 second'")).await.unwrap();
    assert_eq!(limiter.check(&mut db, "principal-a", "read", policy).await.unwrap(), Decision::Allowed);
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    task.abort();
    other_task.abort();
}

#[test]
fn invalid_policies_and_schema_are_rejected() {
    assert!(RateLimiter::new("bad;sql").is_err());
    assert!(Policy { limit: 0, window: Duration::from_secs(1) }.validate().is_err());
    assert!(Policy { limit: 1, window: Duration::ZERO }.validate().is_err());
}

async fn full_limiter(label: &str, reset_at: &str) -> (tokio_postgres::Client, tokio::task::JoinHandle<()>, RateLimiter, String) {
    let (db, driver) = tokio_postgres::connect(aip_test_support::test_database_url!(), tokio_postgres::NoTls).await.unwrap();
    let task = tokio::spawn(async move {
        let _ = driver.await;
    });
    let schema = format!("aip_rate_{label}_{}", std::process::id());
    db.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
    let limiter = RateLimiter::new(&schema).unwrap();
    limiter.install(&db).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.aip_rate_limits(scope,used,reset_at) SELECT 'filler-' || g, 1, {reset_at} FROM generate_series(1,100000) g"
    ))
    .await
    .unwrap();
    (db, task, limiter, schema)
}

/// Windows that already ended carry no state, so they must not count toward the scope quota; a limiter with
/// only minute-long windows would otherwise reject every new principal once 100000 scopes passed through in a day.
#[tokio::test]
async fn expired_windows_do_not_keep_new_principals_out_at_the_scope_limit() {
    let (mut db, task, limiter, schema) = full_limiter("expired", "clock_timestamp() - interval '2 minutes'").await;
    let policy = Policy { limit: 3, window: Duration::from_secs(60) };
    assert_eq!(limiter.check(&mut db, "new-principal", "read", policy).await.unwrap(), Decision::Allowed);
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    task.abort();
}

/// When every scope is still active the oldest ones are evicted instead of refusing a new principal with a 503.
#[tokio::test]
async fn the_oldest_scopes_are_evicted_when_every_scope_is_active() {
    let (mut db, task, limiter, schema) = full_limiter("active", "clock_timestamp() + interval '1 minute' + g * interval '1 millisecond'").await;
    let policy = Policy { limit: 3, window: Duration::from_secs(60) };
    assert_eq!(limiter.check(&mut db, "new-principal", "read", policy).await.unwrap(), Decision::Allowed);
    let rows: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.aip_rate_limits"), &[]).await.unwrap().get(0);
    assert!(rows <= 100_000, "the table stays within the scope quota, has {rows} rows");
    let evicted: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.aip_rate_limits WHERE scope='filler-1'"), &[]).await.unwrap().get(0);
    assert_eq!(evicted, 0, "the scope that resets soonest is the one removed");
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    task.abort();
}

#[tokio::test]
async fn concurrent_first_hits_for_one_scope_share_the_same_quota_at_capacity() {
    let (mut db, task, limiter, schema) = full_limiter("same", "clock_timestamp() + interval '2 minutes'").await;
    let (mut other, driver) = tokio_postgres::connect(aip_test_support::test_database_url!(), tokio_postgres::NoTls).await.unwrap();
    let other_task = tokio::spawn(driver);
    let policy = Policy { limit: 1, window: Duration::from_secs(60) };
    let (first, second) = tokio::join!(limiter.check(&mut db, "new", "read", policy), limiter.check(&mut other, "new", "read", policy));
    let results = [first.unwrap(), second.unwrap()];
    assert_eq!(results.iter().filter(|decision| matches!(decision, Decision::Allowed)).count(), 1);
    assert_eq!(results.iter().filter(|decision| matches!(decision, Decision::Limited { .. })).count(), 1);
    let rows: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.aip_rate_limits"), &[]).await.unwrap().get(0);
    assert!(rows <= 100_000);
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    task.abort();
    other_task.abort();
}

#[tokio::test]
async fn scope_waiting_for_row_lock_renews_one_coherent_window() {
    let (mut db, driver) = tokio_postgres::connect(aip_test_support::test_database_url!(), tokio_postgres::NoTls).await.unwrap();
    let task = tokio::spawn(driver);
    let (mut other, other_driver) = tokio_postgres::connect(aip_test_support::test_database_url!(), tokio_postgres::NoTls).await.unwrap();
    let other_task = tokio::spawn(other_driver);
    let schema = format!("aip_rate_boundary_{}", std::process::id());
    db.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
    let limiter = RateLimiter::new(&schema).unwrap();
    limiter.install(&db).await.unwrap();
    let policy = Policy { limit: 1, window: Duration::from_secs(3) };
    assert_eq!(limiter.check(&mut db, "boundary-principal", "read", policy).await.unwrap(), Decision::Allowed);
    let tx = db.transaction().await.unwrap();
    tx.batch_execute(&format!("UPDATE {schema}.aip_rate_limits SET reset_at=clock_timestamp()-interval '1 second'")).await.unwrap();
    let (verdict, committed) = tokio::join!(limiter.check(&mut other, "boundary-principal", "read", policy), async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        tx.commit().await
    });
    committed.unwrap();
    assert_eq!(verdict.unwrap(), Decision::Allowed);
    let row = db.query_one(&format!("SELECT used, reset_at>clock_timestamp() FROM {schema}.aip_rate_limits"), &[]).await.unwrap();
    assert_eq!(row.get::<_, i64>(0), 1);
    assert!(row.get::<_, bool>(1));
    assert!(matches!(limiter.check(&mut other, "boundary-principal", "read", policy).await.unwrap(), Decision::Limited { .. }));
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    task.abort();
    other_task.abort();
}

/// Several scopes of one call count together: a refusal in any of them rolls the others back, and two connections that
/// race for the last slot of one scope never admit more than the limit.
#[tokio::test]
async fn check_all_counts_every_scope_or_none_and_serializes_racing_connections() {
    let (db, driver) = tokio_postgres::connect(aip_test_support::test_database_url!(), tokio_postgres::NoTls).await.unwrap();
    let task = tokio::spawn(driver);
    let schema = format!("aip_rate_all_{}", std::process::id());
    db.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
    let limiter = RateLimiter::new(&schema).unwrap();
    limiter.install(&db).await.unwrap();
    let wide = Policy { limit: 100, window: Duration::from_secs(60) };
    let narrow = Policy { limit: 1, window: Duration::from_secs(60) };
    let mut one = tokio_postgres::connect(aip_test_support::test_database_url!(), tokio_postgres::NoTls).await.unwrap();
    let one_task = tokio::spawn(one.1);
    let scopes = [("p", "wide", wide), ("p", "narrow", narrow)];
    assert_eq!(limiter.check_all(&mut one.0, &scopes).await.unwrap(), Decision::Allowed);
    for _ in 0..3 {
        assert!(matches!(limiter.check_all(&mut one.0, &scopes).await.unwrap(), Decision::Limited { retry_after_ms: 1..=60000 }));
    }
    let used: Vec<i64> =
        db.query(&format!("SELECT used FROM {schema}.aip_rate_limits ORDER BY used"), &[]).await.unwrap().iter().map(|row| row.get(0)).collect();
    assert_eq!(used, vec![1, 1], "the wide scope did not keep the three refused calls");
    assert!(limiter.check_all(&mut one.0, &[]).await.is_err());
    assert!(limiter.check_all(&mut one.0, &[("p", "x", wide), ("p", "x", wide)]).await.is_err(), "the same scope twice is not a policy");

    let mut racers = Vec::new();
    for _ in 0..12 {
        let limiter = limiter.clone();
        racers.push(tokio::spawn(async move {
            let (mut client, driver) = tokio_postgres::connect(aip_test_support::test_database_url!(), tokio_postgres::NoTls).await.unwrap();
            let task = tokio::spawn(driver);
            let decision = limiter
                .check_all(&mut client, &[("racer", "wide", Policy { limit: 5, window: Duration::from_secs(60) }), ("racer", "other", wide)])
                .await
                .unwrap();
            task.abort();
            decision
        }));
    }
    let mut admitted = 0;
    for racer in racers {
        if racer.await.unwrap() == Decision::Allowed {
            admitted += 1;
        }
    }
    assert_eq!(admitted, 5);
    let other: i64 = db.query_one(&format!("SELECT sum(used)::bigint FROM {schema}.aip_rate_limits WHERE used=5"), &[]).await.unwrap().get(0);
    assert_eq!(other, 10, "both racing scopes counted exactly the five admitted calls");
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    task.abort();
    one_task.abort();
}

#[tokio::test]
async fn weighted_spend_is_atomic_across_scopes_and_an_oversized_weight_never_touches_a_window() {
    let (mut db, driver) = tokio_postgres::connect(aip_test_support::test_database_url!(), tokio_postgres::NoTls).await.unwrap();
    let task = tokio::spawn(driver);
    let schema = format!("aip_rate_weighted_{}", std::process::id());
    db.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
    let limiter = RateLimiter::new(&schema).unwrap();
    limiter.install(&db).await.unwrap();
    let budget = Policy { limit: 100, window: Duration::from_secs(60) };
    let tight = Policy { limit: 5, window: Duration::from_secs(60) };

    // 60 + 30 fits the budget of 100, a further 11 does not, and the refusal leaves the window at 90.
    assert_eq!(limiter.check_weighted(&mut db, &[("tenant:1", "cost", budget, 60)]).await.unwrap(), Decision::Allowed);
    assert_eq!(limiter.check_weighted(&mut db, &[("tenant:1", "cost", budget, 30)]).await.unwrap(), Decision::Allowed);
    assert!(matches!(limiter.check_weighted(&mut db, &[("tenant:1", "cost", budget, 11)]).await.unwrap(), Decision::Limited { .. }));
    assert_eq!(used(&db, &schema).await, 90);
    assert_eq!(limiter.check_weighted(&mut db, &[("tenant:1", "cost", budget, 10)]).await.unwrap(), Decision::Allowed);
    // Another tenant has its own window.
    assert_eq!(limiter.check_weighted(&mut db, &[("tenant:2", "cost", budget, 100)]).await.unwrap(), Decision::Allowed);
    // Two scopes in one call: the tight one refuses, so the roomy one must not keep the spend.
    let before = used(&db, &schema).await;
    let both = [("tenant:3", "cost", budget, 40), ("tenant:3", "actions", tight, 6)];
    assert!(matches!(limiter.check_weighted(&mut db, &both).await.unwrap(), Decision::Limited { .. }));
    assert_eq!(used(&db, &schema).await, before, "a refused call spends nothing in any scope");
    // A weight above the whole limit is refused up front and creates no window at all.
    assert!(matches!(limiter.check_weighted(&mut db, &[("tenant:4", "cost", budget, 101)]).await.unwrap(), Decision::Limited { .. }));
    assert_eq!(used(&db, &schema).await, before);
    assert!(limiter.check_weighted(&mut db, &[("tenant:4", "cost", budget, 0)]).await.is_err());
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    task.abort();
}

async fn used(db: &tokio_postgres::Client, schema: &str) -> i64 {
    db.query_one(&format!("SELECT coalesce(sum(used),0)::bigint FROM {schema}.aip_rate_limits"), &[]).await.unwrap().get(0)
}

/// SEC-12: what a fixed window got wrong. Twenty scopes each spend their whole limit, wait most of a window and try again. A fixed
/// window renews at some point inside that wait for most scopes (whatever second the first burst landed in) and would admit the
/// second burst; a sliding window refuses every one of them because the first burst is still inside the last window.
#[tokio::test]
async fn a_second_burst_inside_one_window_is_refused_whatever_the_clock_boundary() {
    let (mut db, driver) = tokio_postgres::connect(aip_test_support::test_database_url!(), tokio_postgres::NoTls).await.unwrap();
    let task = tokio::spawn(driver);
    let schema = format!("aip_rate_slide_{}", std::process::id());
    db.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
    let limiter = RateLimiter::new(&schema).unwrap();
    limiter.install(&db).await.unwrap();
    // The window is long against the work of a slow machine: every scope is judged by its own age, never by an assumed schedule.
    let window = Duration::from_millis(3000);
    let policy = Policy { limit: 4, window };
    let scopes: Vec<String> = (0..20).map(|n| format!("burst-{n}")).collect();
    let mut started = Vec::new();
    for scope in &scopes {
        for _ in 0..4 {
            assert_eq!(limiter.check(&mut db, scope, "read", policy).await.unwrap(), Decision::Allowed);
        }
        started.push(std::time::Instant::now());
        // Spread the first bursts over different clock offsets.
        tokio::time::sleep(Duration::from_millis(11)).await;
    }
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let slack = Duration::from_millis(400); // the counter is conservative by up to one sub-bucket (a tenth of the window)
    let mut judged = 0;
    for (scope, first) in scopes.iter().zip(&started) {
        let age = first.elapsed();
        let decision = limiter.check(&mut db, scope, "read", policy).await.unwrap();
        if age + slack < window {
            judged += 1;
            assert!(
                matches!(decision, Decision::Limited { retry_after_ms } if (1..=3000).contains(&retry_after_ms)),
                "{scope} at {age:?}: {decision:?}"
            );
        }
    }
    assert!(judged >= 10, "the machine was too slow to judge the burst ({judged} of 20)");
    // Everything is freed once the last burst left the window (and one sub-bucket).
    tokio::time::sleep((window + slack).saturating_sub(started[started.len() - 1].elapsed())).await;
    for scope in &scopes {
        assert_eq!(limiter.check(&mut db, scope, "read", policy).await.unwrap(), Decision::Allowed, "{scope} frees up after the window");
    }
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    task.abort();
}

/// A table provisioned before the sliding window has no counters, so the limiter reports it instead of failing on first use.
#[tokio::test]
async fn a_table_from_before_the_sliding_window_is_detected_and_upgraded_in_place() {
    let (db, driver) = tokio_postgres::connect(aip_test_support::test_database_url!(), tokio_postgres::NoTls).await.unwrap();
    let task = tokio::spawn(driver);
    let schema = format!("aip_rate_old_{}", std::process::id());
    let policy = Policy { limit: 2, window: Duration::from_secs(60) };
    let legacy_scope = aip_execution::rate_limit::keyed_scopes(&[("legacy", "read", policy, 1)]).unwrap().remove(0).0;
    db.batch_execute(&format!(
        "CREATE SCHEMA {schema}; CREATE TABLE {schema}.aip_rate_limits (scope text PRIMARY KEY, used bigint NOT NULL, reset_at timestamptz NOT NULL); \
         INSERT INTO {schema}.aip_rate_limits VALUES ('{legacy_scope}', 2, now() + interval '1 minute')"
    ))
    .await
    .unwrap();
    let limiter = RateLimiter::new(&schema).unwrap();
    assert!(!limiter.storage_is_current(&db).await);
    limiter.install(&db).await.unwrap();
    assert!(limiter.storage_is_current(&db).await);
    let mut db = db;
    // A legacy row has no counters: it is read as empty (one window of the old count is forgotten) rather than failing, and
    // from then on it carries real ones and enforces the limit.
    for _ in 0..2 {
        assert_eq!(limiter.check(&mut db, "legacy", "read", policy).await.unwrap(), Decision::Allowed);
    }
    assert!(matches!(limiter.check(&mut db, "legacy", "read", policy).await.unwrap(), Decision::Limited { .. }));
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    task.abort();
}
