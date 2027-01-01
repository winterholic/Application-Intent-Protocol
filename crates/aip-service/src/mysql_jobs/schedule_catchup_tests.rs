//! Actual MySQL managed schedule selection and admission; no worker launch.
//! The existing run-owned fixture supplies separate disposable schemas,
//! DML-only account, declared job and actual configured principal.
use super::mysql_job_stores_tests::Fixture;
use super::*;
use spike_v6_transport::triggers::{Schedule, ServicePrincipal};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a run-owned MySQL 8.4 fixture; actual managed schedule submission and DB idempotency"]
async fn mysql_schedule_catches_up_bounded_slots_via_existing_service_admission() {
    const TAG: &str = "schedule_catchup";
    let principal = ServicePrincipal { issuer: "https://test.example".into(), subject: "user-1".into(), tenant: None };
    let f = Fixture::start_with(TAG, "events.audit", |infra| {
        std::sync::Arc::get_mut(&mut infra.triggers).expect("unshared fixture triggers").schedules.push(Schedule {
            name: "collection".into(),
            operation: "storeJob".into(),
            cron: spike_v6_transport::schedule::Cron::parse("* * * * *", "UTC").unwrap().with_catch_up_limit(3).unwrap(),
            input: json!({"id":"10"}),
            principal: principal.clone(),
            misfire_grace: Duration::from_secs(180),
        });
    })
    .await;
    let actor = DurablePrincipal { issuer: principal.issuer, subject: principal.subject, actor_id: 1, issued_at: 1, min_iat: 0 };
    let refused = f.runtime.handle("/jobs/enqueue", &json!({"operation":"storeJob","input":{"id":"10"},"key":"own-key","delayMs":0}), &actor).await;
    assert_eq!(refused["code"], "WIRE.ACCESS_DENIED");
    let first_before = f.runtime.triggers.schedules[0].due_slots();
    assert_eq!(first_before.len(), 3);
    f.runtime.fire_schedules(0).await.unwrap();
    let first_after = f.runtime.triggers.schedules[0].due_slots();
    let mut conn = f.driver.pool().get_conn().await.unwrap();
    let key_sql = format!(
        "SELECT idempotency_key FROM {}.aip_jobs WHERE idempotency_key LIKE 'schedule:collection:%' ORDER BY created_at,idempotency_key",
        f.meta
    );
    let first: Vec<String> = conn.query(&key_sql).await.unwrap();
    let keys = |slots: &[i64]| slots.iter().map(|slot| spike_v6_transport::triggers::schedule_key("collection", *slot)).collect::<Vec<_>>();
    assert!(first == keys(&first_before) || first == keys(&first_after), "{first:?}");
    let (a, b) = tokio::join!(f.runtime.fire_schedules(0), f.runtime.fire_schedules(0));
    a.unwrap();
    b.unwrap();
    let final_keys: Vec<String> = conn.query(&key_sql).await.unwrap();
    assert!(final_keys.starts_with(&first));
    assert_eq!(final_keys.iter().collect::<std::collections::BTreeSet<_>>().len(), final_keys.len());
    assert!((3..=4).contains(&final_keys.len()), "{final_keys:?}");
    assert!(
        final_keys
            .windows(2)
            .all(|w| w[0].rsplit(':').next().unwrap().parse::<i64>().unwrap() < w[1].rsplit(':').next().unwrap().parse::<i64>().unwrap())
    );
    let counts: Option<(u64, u64, u64)> =
        conn.query_first(format!("SELECT COUNT(*),COUNT(DISTINCT id),SUM(state='QUEUED') FROM {}.aip_jobs", f.meta)).await.unwrap();
    assert_eq!(counts, Some((final_keys.len() as u64, final_keys.len() as u64, final_keys.len() as u64)));
    println!("actual bounded schedule slots {final_keys:?}; no worker launch");
    drop(conn);
    f.finish(TAG).await;
}
