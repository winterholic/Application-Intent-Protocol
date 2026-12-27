#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! FINAL-15 on MySQL 8.4 through the real `aip service serve` process: the per-principal retained-job cap (`limits.jobs_retained`)
//! counts jobs that still hold a result, not the tombstones kept afterwards only to remember idempotency keys.
//! Run with `-- --ignored --test-threads=1` against a run-owned MySQL 8.4 (`AIP_TEST_MYSQL_URL`).
mod mysql_worker_harness;

use mysql_worker_harness::{Harness, Spec};
use serde_json::json;

const APP: &str = r#"
resource Member { fields { id: Id } }
actor Member
operation job count { input { text: Text(1..1000) } output { length: Int } allow actor != null effect none deadline 10s implementation "ret.count" }
"#;
const WORKER: &str = "export function count(input) { return {length:[...input.text].length}; }\n";
const OWNER: &str = "owner";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and a Node worker under the platform sandbox"]
async fn expired_tombstones_free_the_retained_cap_and_live_results_fill_it_on_mysql() {
    let h = Harness::new(Spec {
        tag: "retain",
        app: APP.into(),
        source_sql: "CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB;\nINSERT INTO member (id) VALUES (1);\n",
        mapping_tables: json!({"Member": {"table": "member", "columns": {"id": "id"}}}),
        extensions: vec![("ret.mjs", WORKER.to_string())],
        subjects: vec![(OWNER, 1)],
    })
    .await;
    let server = h.start("node", json!({"limits":{"jobs_retained":3}})).await;
    let mut ids = Vec::new();
    for n in 0..3 {
        let id = h.enqueue_id(&server, OWNER, "count", json!({"text":format!("job {n}")}), &format!("ret-{n}")).await;
        assert_eq!(h.settled(&server, OWNER, &id, 60).await["run"]["state"], "SUCCEEDED");
        ids.push(id);
    }
    let full = h.enqueue(&server, OWNER, "count", json!({"text":"fourth"}), "ret-3").await;
    assert_eq!(
        (full["ok"].clone(), full["code"].clone()),
        (json!(false), json!("WIRE.QUOTA_EXCEEDED")),
        "three live results fill a cap of three: {full}"
    );
    // A replay of an accepted key is not new retention.
    assert_eq!(h.enqueue(&server, OWNER, "count", json!({"text":"job 0"}), "ret-0").await["ok"], true);
    // The results expire; only tombstones are left (the collector keeps them 30 days for idempotency).
    h.exec(&format!("UPDATE {} SET result_expires_at = UTC_TIMESTAMP(6) - INTERVAL 1 SECOND WHERE state='SUCCEEDED'", h.meta_table("aip_jobs")))
        .await;
    let again = h.enqueue(&server, OWNER, "count", json!({"text":"fourth"}), "ret-3").await;
    assert_eq!(again["ok"], true, "expired tombstones no longer count against the cap: {again}");
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM {}", h.meta_table("aip_jobs"))).await >= 4, true, "the tombstones are still there");
}

/// Many enqueues at once, several principals, jobs running meanwhile: InnoDB may pick one transaction as a deadlock victim (errno 1213).
/// The whole transaction is rolled back and enqueue is idempotent by key, so the service retries it inside the request instead of handing
/// the client a `WIRE.DB_UNAVAILABLE` for a perfectly healthy database (the 342 such answers of the 190 minute soak on MySQL).
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and a Node worker under the platform sandbox"]
async fn concurrent_enqueues_of_several_principals_never_answer_db_unavailable_on_a_healthy_database() {
    let subjects = ["p1", "p2", "p3", "p4", "p5"];
    let h = Harness::new(Spec {
        tag: "contend",
        app: APP.into(),
        source_sql: "CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB;\nINSERT INTO member (id) VALUES (1);\n",
        mapping_tables: json!({"Member": {"table": "member", "columns": {"id": "id"}}}),
        extensions: vec![("ret.mjs", WORKER.to_string())],
        subjects: subjects.iter().map(|subject| (*subject, 1)).collect(),
    })
    .await;
    let server = h.start("node", json!({"limits":{"jobs":8}})).await;
    let (address, fingerprint) = (server.address.clone(), server.fingerprint.clone());
    let mut lanes = Vec::new();
    for lane in 0..24usize {
        let (address, fingerprint) = (address.clone(), fingerprint.clone());
        let token = h.token(subjects[lane % subjects.len()]);
        lanes.push(tokio::spawn(async move {
            let mut answers = Vec::new();
            for n in 0..15 {
                let reply = mysql_worker_harness::post(
                    &address,
                    "/jobs/enqueue",
                    Some(&token),
                    &fingerprint,
                    &json!({"operation":"count","input":{"text":format!("lane {lane} job {n}")},"key":format!("c-{lane}-{n}"),"delayMs":0}),
                )
                .await;
                answers.push(reply["code"].as_str().unwrap_or("ok").to_owned());
            }
            answers
        }));
    }
    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    for lane in lanes {
        for answer in lane.await.unwrap() {
            *counts.entry(answer).or_default() += 1;
        }
    }
    println!("ENQUEUE_CONTENTION {counts:?}");
    assert_eq!(counts.keys().collect::<Vec<_>>(), ["ok"], "every enqueue on a healthy database is accepted: {counts:?}");
}

/// A deployment adopted before the `owner` index existed gets it on the next `adopt-external --apply`, and keeps working without it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and a Node worker under the platform sandbox"]
async fn readopting_adds_the_owner_index_to_an_older_job_table_on_mysql() {
    let h = Harness::new(Spec {
        tag: "index",
        app: APP.into(),
        source_sql: "CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB;\nINSERT INTO member (id) VALUES (1);\n",
        mapping_tables: json!({"Member": {"table": "member", "columns": {"id": "id"}}}),
        extensions: vec![("ret.mjs", WORKER.to_string())],
        subjects: vec![(OWNER, 1)],
    })
    .await;
    let indexed = |h: &Harness| {
        format!(
            "SELECT COUNT(*) FROM information_schema.statistics WHERE table_schema = '{}' AND table_name = 'aip_jobs' AND index_name = 'aip_jobs_owner'",
            h.meta_name()
        )
    };
    assert_eq!(h.count(&indexed(&h)).await, 1, "a fresh adoption creates the index");
    h.exec(&format!("ALTER TABLE {} DROP KEY aip_jobs_owner", h.meta_table("aip_jobs"))).await;
    assert_eq!(h.count(&indexed(&h)).await, 0);
    // Without the index the service still works (it only reads more rows).
    let server = h.start("node", json!({})).await;
    let id = h.enqueue_id(&server, OWNER, "count", json!({"text":"old table"}), "old-1").await;
    assert_eq!(h.settled(&server, OWNER, &id, 60).await["run"]["state"], "SUCCEEDED");
    drop(server);
    h.readopt().await.expect("re-adopt");
    assert_eq!(h.count(&indexed(&h)).await, 1, "re-adopting adds the missing index");
    h.readopt().await.expect("re-adopt is repeatable");
}
