//! JOB-12 named queues, per-queue worker pools and the queue metrics, with two service instances on one deployment schema and a real
//! Node worker. `holdJob` declares `queue slow`; `fanChild` declares none, so it is in the `default` queue.
mod nested_support;

use nested_support::{post, Harness, SCHEMA_LOCK};
use serde_json::json;
use spike_v6_transport::{infrastructure::Infrastructure, server::WorkerLang};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const TOKEN: &str = "queue-metrics-token-0123456789abcdef";

fn infrastructure(pools: &[(&str, usize)]) -> Infrastructure {
    Infrastructure {
        job_pools: Some(pools.iter().map(|(name, cap)| (name.to_string(), *cap)).collect()),
        metrics_token: Some(TOKEN.into()),
        ..Infrastructure::default()
    }
}

async fn scrape(addr: std::net::SocketAddr) -> String {
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(format!("GET /metrics HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer {TOKEN}\r\nconnection: close\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(8), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    String::from_utf8(out).unwrap()
}

/// The value of one series, or None when it is not exposed. `series` is the name with its full label set as printed.
fn value(metrics: &str, series: &str) -> Option<f64> {
    metrics.lines().find_map(|line| line.strip_prefix(series)?.strip_prefix(' ')?.parse().ok())
}

async fn running(harness: &Harness) -> Vec<(String, String)> {
    let s = &harness.schema;
    harness
        .db
        .query(&format!("SELECT operation,COALESCE(lease_owner,'') FROM {s}.aip_jobs WHERE state='RUNNING'"), &[])
        .await
        .unwrap()
        .into_iter()
        .map(|row| (row.get(0), row.get(1)))
        .collect()
}

async fn wait_for(what: &str, mut condition: impl AsyncFnMut() -> bool) {
    for _ in 0..600 {
        if condition().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

/// Two instances with disjoint pools: every job runs on the instance that serves its queue, each pool stays under its own cap while its
/// queue has more work than slots, and the metrics report the depth, the claims and the pool occupancy per queue.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pools_confine_each_instance_to_its_queue_and_cap_and_the_metrics_say_so() {
    let _lock = SCHEMA_LOCK.lock().await;
    let harness = Harness::new().await;
    let url: String = aip_test_support::test_database_url!().into();
    let slow = harness.start(WorkerLang::Node, url.clone(), infrastructure(&[("slow", 3)])).await;
    let default = harness.start(WorkerLang::Node, url, infrastructure(&[("default", 2)])).await;
    let mut ids = Vec::new();
    for n in 0..7 {
        ids.push(harness.enqueue(&slow, "holdJob", json!({"n":n,"holdMs":2500}), &format!("slow-{n}")).await);
    }
    for n in [0, 1, 3, 4, 5, 6] {
        ids.push(harness.enqueue(&default, "fanChild", json!({"n":n}), &format!("fast-{n}")).await);
    }
    let mut peak: BTreeMap<String, usize> = BTreeMap::new();
    let mut owners: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let (mut depth_seen, mut sampled_slow_running) = (false, false);
    let mut scraped = String::new();
    for _ in 0..1200 {
        let now = running(&harness).await;
        let mut per_op: BTreeMap<String, usize> = BTreeMap::new();
        for (operation, owner) in &now {
            *per_op.entry(operation.clone()).or_default() += 1;
            owners.entry(operation.clone()).or_default().insert(owner.clone());
        }
        for (operation, n) in per_op {
            let seen = peak.entry(operation).or_default();
            *seen = (*seen).max(n);
        }
        if !depth_seen {
            let metrics = scrape(slow.address).await;
            let ready = value(&metrics, r#"aip_job_queue_depth{backend="postgres",queue="slow",state="ready"}"#);
            let running = value(&metrics, r#"aip_job_queue_depth{backend="postgres",queue="slow",state="running"}"#);
            if running == Some(3.0) && ready.is_some_and(|n| n >= 1.0) {
                depth_seen = true;
                sampled_slow_running = true;
                scraped = metrics;
            }
        }
        let done: i64 = harness
            .db
            .query_one(&format!("SELECT count(*) FROM {}.aip_jobs WHERE state IN ('SUCCEEDED','FAILED')", harness.schema), &[])
            .await
            .unwrap()
            .get(0);
        if done == ids.len() as i64 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(peak.get("holdJob"), Some(&3), "the slow pool fills its cap of 3 and never passes it: {peak:?}");
    assert!(peak.get("fanChild").is_some_and(|n| (1..=2).contains(n)), "the default pool stays within its cap of 2: {peak:?}");
    assert_eq!(owners["holdJob"].len(), 1, "one instance serves the slow queue: {owners:?}");
    assert_eq!(owners["fanChild"].len(), 1, "one instance serves the default queue: {owners:?}");
    assert_ne!(owners["holdJob"], owners["fanChild"], "and they are not the same instance");
    for id in &ids {
        let status = post(slow.address, "/jobs/status", &harness.fp, json!({"id":id})).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{status}");
        assert_eq!(status["run"]["attempt"], 1, "{status}");
    }
    assert!(sampled_slow_running, "the depth gauge showed 3 running and a ready backlog in the slow queue while it was busy");
    assert!(value(&scraped, r#"aip_job_queue_oldest_ready_seconds{backend="postgres",queue="slow"}"#).is_some_and(|age| age > 0.0), "{scraped}");

    // Let the sampler see the drained queues, then read the final picture.
    let mut metrics = String::new();
    wait_for("the sampler to report empty queues", async || {
        metrics = scrape(slow.address).await;
        value(&metrics, r#"aip_job_queue_depth{backend="postgres",queue="slow",state="running"}"#) == Some(0.0)
            && value(&metrics, r#"aip_job_queue_depth{backend="postgres",queue="slow",state="ready"}"#) == Some(0.0)
            && value(&metrics, r#"aip_job_pool_running{backend="postgres",pool="slow"}"#) == Some(0.0)
    })
    .await;
    assert_eq!(value(&metrics, r#"aip_job_pool_capacity{backend="postgres",pool="slow"}"#), Some(3.0));
    assert_eq!(value(&metrics, r#"aip_job_pool_capacity{backend="postgres",pool="default"}"#), Some(2.0));
    assert!(value(&metrics, r#"aip_job_claims_total{backend="postgres",pool="slow",outcome="claimed"}"#).is_some_and(|n| n >= 7.0), "{metrics}");
    assert!(value(&metrics, r#"aip_job_claims_total{backend="postgres",pool="default",outcome="claimed"}"#).is_some_and(|n| n >= 6.0), "{metrics}");
    assert!(value(&metrics, r#"aip_job_claims_total{backend="postgres",pool="slow",outcome="empty"}"#).is_some_and(|n| n >= 1.0), "{metrics}");
    assert_eq!(
        value(&metrics, r#"aip_job_queue_depth{backend="postgres",queue="default",state="ready"}"#),
        Some(0.0),
        "every queue is reported, also an empty one"
    );
    slow.shutdown().await.unwrap();
    default.shutdown().await.unwrap();
    harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
}

/// A queue no instance serves waits and says so in the metrics; the runs are not taken by an instance that serves other queues.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_queue_without_a_pool_waits_and_its_age_is_visible() {
    let _lock = SCHEMA_LOCK.lock().await;
    let harness = Harness::new().await;
    let slow = harness.start(WorkerLang::Node, aip_test_support::test_database_url!().into(), infrastructure(&[("slow", 2)])).await;
    let id = harness.enqueue(&slow, "fanChild", json!({"n":1}), "unserved").await;
    let mut metrics = String::new();
    wait_for("the default queue to show an aging ready run", async || {
        metrics = scrape(slow.address).await;
        value(&metrics, r#"aip_job_queue_depth{backend="postgres",queue="default",state="ready"}"#) == Some(1.0)
            && value(&metrics, r#"aip_job_queue_oldest_ready_seconds{backend="postgres",queue="default"}"#).is_some_and(|age| age > 0.0)
    })
    .await;
    let status = post(slow.address, "/jobs/status", &harness.fp, json!({"id":id})).await;
    assert_eq!(status["run"]["state"], "QUEUED", "an instance without a default pool does not take default work: {status}");
    assert_eq!(status["run"]["attempt"], 0, "{status}");
    slow.shutdown().await.unwrap();
    harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
}

/// Lease contention: a run whose lease ran out while its worker was still going is a lost lease for that worker, and the next claim
/// that takes the run over is counted as a reclaim, both per queue.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lapsed_lease_is_counted_as_lost_for_the_worker_and_reclaimed_by_the_next_claim() {
    let _lock = SCHEMA_LOCK.lock().await;
    let harness = Harness::new().await;
    let server = harness.start(WorkerLang::Node, aip_test_support::test_database_url!().into(), infrastructure(&[("slow", 1)])).await;
    let before = scrape(server.address).await;
    let counter = |metrics: &str, event: &str| {
        value(metrics, &format!(r#"aip_job_lease_events_total{{backend="postgres",queue="slow",event="{event}"}}"#)).unwrap_or(0.0)
    };
    let (lost_before, reclaimed_before) = (counter(&before, "lost"), counter(&before, "reclaimed"));
    let id = harness.enqueue(&server, "holdJob", json!({"n":0,"holdMs":4000}), "lapse").await;
    wait_for("the run to start", async || !running(&harness).await.is_empty()).await;
    harness
        .db
        .execute(&format!("UPDATE {}.aip_jobs SET lease_until=clock_timestamp()-interval '1 second' WHERE state='RUNNING'", harness.schema), &[])
        .await
        .unwrap();
    let mut metrics = String::new();
    wait_for("the lost lease and the reclaim to be counted", async || {
        metrics = scrape(server.address).await;
        counter(&metrics, "lost") > lost_before && counter(&metrics, "reclaimed") > reclaimed_before
    })
    .await;
    let status = harness.settled(&server, &id, 40).await;
    assert_eq!(status["run"]["state"], "SUCCEEDED", "the reclaimed attempt finishes the run: {status}");
    server.shutdown().await.unwrap();
    harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
}

/// A pool for a queue nothing declares, or caps beyond the instance bound, stops the server at start instead of idling or overcommitting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pool_for_an_undeclared_queue_or_an_oversized_total_refuses_to_start() {
    let _lock = SCHEMA_LOCK.lock().await;
    let harness = Harness::new().await;
    let url: String = aip_test_support::test_database_url!().into();
    for (what, pools) in [
        ("typo", infrastructure(&[("slwo", 1)])),
        ("zero", infrastructure(&[("slow", 0)])),
        ("too many", infrastructure(&[("slow", 20), ("default", 20)])),
    ] {
        let error = harness.try_start(WorkerLang::Node, url.clone(), pools).await.err().unwrap_or_else(|| panic!("{what}: started"));
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{what}: {error}");
        assert!(error.to_string().contains("job_pools"), "{what}: {error}");
    }
    harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
}
