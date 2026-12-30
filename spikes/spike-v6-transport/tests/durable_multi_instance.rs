//! JOB-12 two service instances on one deployment schema, with real Node/Python workers.
//! Each instance caps its own concurrent jobs (`resource_limits.jobs`, default 2). Horizontal scale comes from the
//! shared lease table: a job is claimed by exactly one instance, the total never exceeds the sum of the caps, and when
//! an instance dies its leased jobs are reclaimed by a survivor under a new epoch without losing or repeating work.
mod nested_support;

use nested_support::{post, Harness, SCHEMA_LOCK};
use serde_json::{json, Value};
use spike_v6_transport::{infrastructure::Infrastructure, server::WorkerLang};
use std::time::Duration;

async fn running(harness: &Harness) -> Vec<(String, String)> {
    let s = &harness.schema;
    harness
        .db
        .query(&format!("SELECT id::text,lease_owner FROM {s}.aip_jobs WHERE state='RUNNING'"), &[])
        .await
        .unwrap()
        .into_iter()
        .map(|row| (row.get(0), row.get::<_, Option<String>>(1).unwrap_or_default()))
        .collect()
}

fn executions(events: &[Value], n: i64) -> Vec<i64> {
    events.iter().filter(|event| event["hold"] == n).filter_map(|event| event["attempt"].as_i64()).collect()
}

/// Six queued jobs, two instances: concurrency passes one instance's cap but never the sum of both caps, every job is
/// executed exactly once and no job is claimed twice (lease epoch and attempt stay 1).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_instances_share_one_queue_within_their_summed_job_caps() {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let harness = Harness::new().await;
        let a = harness.start(lang, aip_test_support::test_database_url!().into(), Infrastructure::default()).await;
        let b = harness.start(lang, aip_test_support::test_database_url!().into(), Infrastructure::default()).await;
        let mut ids = Vec::new();
        for n in 0..6 {
            ids.push(harness.enqueue(&a, "holdJob", json!({"n":n,"holdMs":2500}), &format!("multi-{lang:?}-{n}")).await);
        }
        let mut peak = 0;
        let mut owners = std::collections::BTreeSet::new();
        for _ in 0..1200 {
            let now = running(&harness).await;
            peak = peak.max(now.len());
            owners.extend(now.into_iter().map(|row| row.1));
            let done: i64 =
                harness.db.query_one(&format!("SELECT count(*) FROM {}.aip_jobs WHERE state='SUCCEEDED'", harness.schema), &[]).await.unwrap().get(0);
            if done == 6 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!((3..=4).contains(&peak), "{lang:?}: two instances with a cap of 2 each must run 3 or 4 jobs at once, saw {peak}");
        assert_eq!(owners.len(), 2, "{lang:?}: both instances must have claimed work: {owners:?}");
        let events = harness.events().await;
        for (n, id) in ids.iter().enumerate() {
            let status = post(a.address, "/jobs/status", &harness.fp, json!({"id":id})).await;
            assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
            assert_eq!(status["run"]["attempt"], 1, "{lang:?}: a job is claimed by exactly one instance, once: {status}");
            assert_eq!(executions(&events, n as i64), vec![1], "{lang:?}: job {n} ran once");
        }
        a.shutdown().await.unwrap();
        b.shutdown().await.unwrap();
        harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
    }
}

/// Instance A holds two running jobs and dies. Instance B holds two others. After A's leases lapse B reclaims A's jobs
/// under a new lease epoch and finishes them; B's own jobs are untouched, and no journaled effect repeats.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn surviving_instance_reclaims_jobs_leased_by_a_dead_instance() {
    let _lock = SCHEMA_LOCK.lock().await;
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let harness = Harness::new().await;
        let a = harness.start(lang, aip_test_support::test_database_url!().into(), Infrastructure::default()).await;
        let mut ids = Vec::new();
        for n in 0..2 {
            ids.push(harness.enqueue(&a, "holdJob", json!({"n":n,"holdMs":6000}), &format!("reclaim-{lang:?}-{n}")).await);
        }
        let mut owner_a = String::new();
        for _ in 0..400 {
            let now = running(&harness).await;
            if now.len() == 2 {
                owner_a = now[0].1.clone();
                assert_eq!(now[0].1, now[1].1, "{lang:?}: a single instance holds both");
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(!owner_a.is_empty(), "{lang:?}: instance A never claimed its jobs");
        let b = harness.start(lang, aip_test_support::test_database_url!().into(), Infrastructure::default()).await;
        for n in 2..4 {
            ids.push(harness.enqueue(&b, "holdJob", json!({"n":n,"holdMs":6000}), &format!("reclaim-{lang:?}-{n}")).await);
        }
        for _ in 0..400 {
            if running(&harness).await.len() == 4 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let now = running(&harness).await;
        assert_eq!(now.len(), 4, "{lang:?}: {now:?}");
        let owner_b = now.iter().map(|row| row.1.clone()).find(|owner| *owner != owner_a).expect("B claimed the other two");
        // RUNNING only means claimed; wait until every attempt-1 body has started, or A could die before its worker ran
        // (seen on a loaded Linux runner as A's job with executions [2] only).
        let mut started = false;
        for _ in 0..400 {
            let events = harness.events().await;
            if (0..4).all(|n| executions(&events, n) == vec![1]) {
                started = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(started, "{lang:?}: attempt-1 bodies did not all start before the simulated death");
        // Instance A dies: its server task and workers are aborted. Its leases lapse (shortened here instead of waiting for the TTL).
        drop(a);
        let lapsed = harness
            .db
            .execute(
                &format!(
                    "UPDATE {}.aip_jobs SET lease_until=clock_timestamp()-interval '1 second' WHERE state='RUNNING' AND lease_owner=$1",
                    harness.schema
                ),
                &[&owner_a],
            )
            .await
            .unwrap();
        assert_eq!(lapsed, 2, "{lang:?}");
        for id in &ids {
            let mut settled = false;
            for _ in 0..1600 {
                let status = post(b.address, "/jobs/status", &harness.fp, json!({"id":id})).await;
                if status["run"]["state"] == "SUCCEEDED" {
                    settled = true;
                    break;
                }
                assert!(["QUEUED", "RUNNING"].contains(&status["run"]["state"].as_str().unwrap()), "{lang:?}: {status}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(settled, "{lang:?}: job {id} never finished after the reclaim");
        }
        let events = harness.events().await;
        let s = &harness.schema;
        for (n, id) in ids.iter().enumerate() {
            let row = harness.db.query_one(&format!("SELECT attempt,lease_epoch FROM {s}.aip_jobs WHERE id=$1::text::uuid"), &[id]).await.unwrap();
            let (attempt, epoch): (i32, i64) = (row.get(0), row.get(1));
            if n < 2 {
                assert_eq!((attempt, epoch), (2, 2), "{lang:?}: A's job {n} was reclaimed once under a new epoch");
                assert_eq!(executions(&events, n as i64), vec![1, 2], "{lang:?}: A's job {n} ran once per attempt");
            } else {
                assert_eq!((attempt, epoch), (1, 1), "{lang:?}: B's own job {n} was never disturbed");
                assert_eq!(executions(&events, n as i64), vec![1], "{lang:?}");
            }
            let effect = events.iter().filter(|event| event["effect"] == n as i64).count();
            assert_eq!(effect, 1, "{lang:?}: the journaled effect of job {n} is not repeated by the reclaim");
        }
        assert_ne!(owner_b, owner_a);
        b.shutdown().await.unwrap();
        harness.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", harness.schema)).await.unwrap();
    }
}
