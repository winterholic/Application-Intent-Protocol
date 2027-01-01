//! Actual MySQL scoped opt-in age collector using disposable AIP-owned
//! outbox rows and deployment-fenced product runtime. Run individually.
use super::mysql_job_stores_tests::Fixture;
use super::*;
use spike_v6_transport::triggers::{OutboxHandler, ServicePrincipal};

#[tokio::test]
#[ignore = "requires a run-owned MySQL 8.4 fixture; no worker launch"]
async fn mysql_unhandled_outbox_age_retention_is_explicit_and_preserves_delivery_receipts() {
    const TAG: &str = "outbox_age";
    const DELIVERY: &str = r#"
operation job deliverNotice {
 input { event: Text(1..4096) }
 output { count: Int }
 allow actor != null
 access events.audit
 effect managed
 deadline 5s
 implementation "worker.jobView"
}
"#;
    let mut f = Fixture::start_full(TAG, "events.audit", DELIVERY, false, |infra| {
        infra.retention.outbox_unhandled_days = Some(5);
        std::sync::Arc::get_mut(&mut infra.triggers).expect("unshared fixture triggers").outbox.push(OutboxHandler {
            topic: "handled".into(),
            operation: "deliverNotice".into(),
            principal: ServicePrincipal { issuer: "https://test.example".into(), subject: "user-1".into(), tenant: None },
        });
    }).await;
    // All rows in this owned fixture are artificial. Actual database UTC
    // time, real InnoDB locks and product receipt entries are exercised.
    f.setup.query_drop("SET SESSION time_zone = '+00:00'").await.unwrap();
    let outbox = format!("`{}`.`aip_outbox`", f.meta);
    let dispatch = format!("`{}`.`aip_outbox_dispatch`", f.meta);
    f.setup.query_drop(format!(
        "INSERT INTO {outbox}(id,topic,source,source_id,created_at) VALUES
         (1,'handled','Video','10',UTC_TIMESTAMP(6)-INTERVAL 10 DAY),
         (2,'Handled','Video','10',UTC_TIMESTAMP(6)-INTERVAL 10 DAY),
         (3,'handled ','Video','10',UTC_TIMESTAMP(6)-INTERVAL 10 DAY),
         (4,'old','Video','10',UTC_TIMESTAMP(6)-INTERVAL 10 DAY),
         (5,'young','Video','10',UTC_TIMESTAMP(6)-INTERVAL 1 DAY),
         (6,'retired','Video','10',UTC_TIMESTAMP(6)-INTERVAL 10 DAY),
         (7,'mismatch','Video','10',UTC_TIMESTAMP(6)-INTERVAL 10 DAY),
         (8,'locked','Video','10',UTC_TIMESTAMP(6)-INTERVAL 10 DAY)"
    )).await.unwrap();
    f.setup.query_drop(format!(
        "INSERT INTO {dispatch}(outbox_id,outbox_created_at,job_id,dispatched_at)
         SELECT id,IF(id=7,created_at-INTERVAL 1 DAY,created_at),'00000000-0000-4000-8000-000000000001',UTC_TIMESTAMP(6)-INTERVAL 8 DAY
         FROM {outbox} WHERE id IN (6,7)"
    )).await.unwrap();
    // More than one collector batch, while a young row is interspersed
    // below later old ids. Existing head-batch semantics may stop at a
    // partially fresh batch; the next pass must monotonically finish.
    f.setup.query_drop(format!(
        "INSERT INTO {outbox}(topic,source,source_id,created_at)
         SELECT 'bulk-old','Video','10',UTC_TIMESTAMP(6)-INTERVAL 10 DAY FROM `{}`.`aip_tx_locks` LIMIT 1000",
        f.meta
    )).await.unwrap();

    let mut conn = f.driver.pool().get_conn().await.unwrap();
    let mut held = conn.start_transaction(mysql_async::TxOpts::default()).await.unwrap();
    let locked: Option<i64> = held.query_first(format!("SELECT id FROM {outbox} WHERE id=8 FOR UPDATE")).await.unwrap();
    assert_eq!(locked, Some(8));
    let first = f.runtime.collect_unhandled_outbox().await.unwrap();
    assert!(first > 0 && first <= 1003, "actual bounded batch: {first}");
    let locked_count: Option<u64> = held.query_first(format!("SELECT COUNT(*) FROM {outbox} WHERE id=8")).await.unwrap();
    assert_eq!(locked_count, Some(1), "locked candidate was not touched");
    held.rollback().await.unwrap();
    drop(conn);
    let second = f.runtime.collect_unhandled_outbox().await.unwrap();
    assert_eq!(first+second, 1004, "all and only the eligible old unhandled rows");
    assert_eq!(f.runtime.collect_unhandled_outbox().await.unwrap(), 0, "idempotent repeated sweep");
    let remaining: Vec<i64> = f.setup.query(format!("SELECT id FROM {outbox} ORDER BY id")).await.unwrap();
    assert_eq!(remaining, vec![1,5,6,7], "handled pending, young, existing and mismatched receipt ids survive");
    let receipts: Vec<i64> = f.setup.query(format!("SELECT outbox_id FROM {dispatch} ORDER BY outbox_id")).await.unwrap();
    assert_eq!(receipts, vec![6,7]);

    // The retained old handled row is still genuine pending work. The
    // ordinary service admission/relay receipts it once, then replay is a
    // no-op. No worker is started and no external effect is invoked.
    f.runtime.relay_outbox(0).await.unwrap();
    f.runtime.relay_outbox(0).await.unwrap();
    let jobs = f.count(format!("SELECT COUNT(*) FROM `{}`.`aip_jobs` WHERE operation='deliverNotice'",f.meta)).await;
    assert_eq!(jobs,1);
    let after: Vec<i64> = f.setup.query(format!("SELECT outbox_id FROM {dispatch} ORDER BY outbox_id")).await.unwrap();
    assert_eq!(after,vec![1,6,7]);
    assert_eq!(f.runtime.collect_unhandled_outbox().await.unwrap(),0);
    let remaining: Vec<i64> = f.setup.query(format!("SELECT id FROM {outbox} ORDER BY id")).await.unwrap();
    assert_eq!(remaining,vec![1,5,6,7]);
    f.finish(TAG).await;
}

#[tokio::test]
#[ignore = "requires a run-owned MySQL 8.4 fixture; no worker launch"]
async fn mysql_unhandled_outbox_age_retention_omitted_keeps_old_rows() {
    const TAG:&str="outbox_keep";
    let mut f=Fixture::start(TAG,"events.audit").await;
    assert_eq!(f.runtime.outbox_unhandled_days,None);
    let outbox=format!("`{}`.`aip_outbox`",f.meta);
    f.setup.query_drop(format!("INSERT INTO {outbox}(topic,source,source_id,created_at) VALUES
        ('old','Video','10',UTC_TIMESTAMP(6)-INTERVAL 45 DAY)")).await.unwrap();
    assert_eq!(f.runtime.collect_unhandled_outbox().await.unwrap(),0);
    assert_eq!(f.count(format!("SELECT COUNT(*) FROM {outbox}")).await,1);
    f.finish(TAG).await;
}
