#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! OPS-11 rollout gates on MySQL 8.4 through the real `aip service serve` and `aip service rollout` binaries, with two service
//! instances on one meta schema. It is the MySQL twin of `spike-v6-transport/tests/rollout_http.rs`: same document, same
//! restrict-only semantics, same fail-closed behaviour, same operator history.
//!
//! Run with `-- --ignored --test-threads=1` against a run-owned MySQL 8.4 (`AIP_TEST_MYSQL_URL`).
mod mysql_worker_harness;

use aip_migrate::mysql_driver::mysql_async::{self, prelude::Queryable};
use mysql_worker_harness::{Harness, Server, Spec, post};
use serde_json::{Value, json};
use std::time::Duration;

const APP: &str = r#"
resource Member { fields { id: Id } }
actor Member
operation job count { input { text: Text(1..1000) } output { length: Int } allow actor != null effect none deadline 10s implementation "jobs.count" }
operation job other { input { text: Text(1..1000) } output { length: Int } allow actor != null effect none deadline 10s implementation "jobs.count" }
"#;
const WORKER: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/jobs/jobs.mjs");

fn rollout_config() -> Value {
    json!({"rollout": {"refresh_secs": 1, "max_staleness_secs": 3}})
}

async fn harness() -> Harness {
    Harness::new(Spec {
        tag: "rollout",
        app: APP.into(),
        source_sql: "CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB;\nINSERT INTO member (id) VALUES (1),(2);\n",
        mapping_tables: json!({"Member": {"table": "member", "columns": {"id": "id"}}}),
        extensions: vec![("jobs.mjs", WORKER.to_string())],
        subjects: vec![("owner", 1), ("guest", 2)],
    })
    .await
}

async fn enqueue(h: &Harness, server: &Server, subject: &str, operation: &str, key: &str) -> Value {
    h.enqueue(server, subject, operation, json!({"text": "hello"}), key).await
}

async fn wait_for_code(h: &Harness, server: &Server, subject: &str, operation: &str, code: Option<&str>, tag: &str) -> Value {
    let mut last = Value::Null;
    for i in 0..60 {
        last = enqueue(h, server, subject, operation, &format!("{tag}-{i}")).await;
        let got = last["code"].as_str();
        if got == code && (code.is_some() || last["ok"] == true) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    panic!("{operation} for {subject} never answered {code:?}: {last}");
}

fn apply_file(h: &Harness, name: &str, document: &Value) -> String {
    let path = h.dir.path().join(name);
    std::fs::write(&path, document.to_string()).unwrap();
    path.to_str().unwrap().to_string()
}

async fn operator(h: &Harness, args: &[&str]) -> Result<Value, Value> {
    h.operator("rollout", args, rollout_config()).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and a Node worker under the platform sandbox"]
async fn gates_converge_across_instances_restrict_only_and_fail_closed_on_mysql() {
    let h = harness().await;

    // A server configured with rollout refuses to start before the tables exist.
    let refusal = h.start_refused("node", rollout_config()).await;
    assert!(refusal.contains("rollout") || refusal.contains("ROLLOUT"), "{refusal}");
    assert_eq!(operator(&h, &["status"]).await.unwrap_err()["code"], "ROLLOUT_UNAVAILABLE", "commands need `enable` first");
    operator(&h, &["enable"]).await.expect("enable");
    operator(&h, &["enable"]).await.expect("enable is idempotent");

    let a = h.start("node", rollout_config()).await;
    let b = h.start("node", rollout_config()).await;

    // Nothing is gated yet: both users run both operations on both instances.
    for server in [&a, &b] {
        for subject in ["owner", "guest"] {
            let answer = enqueue(&h, server, subject, "count", &format!("open-{subject}-{}", server.address)).await;
            assert_eq!(answer["ok"], true, "{answer}");
        }
    }

    // Operator input is validated: unknown members, dangling flags, a typo in a target and an out-of-range percent never become a generation.
    for (name, bad) in [
        ("unknown", json!({"version":"aip-rollout/1","extra":1})),
        ("dangling", json!({"version":"aip-rollout/1","gates":{"operation:count":"nope"}})),
        ("typo", json!({"version":"aip-rollout/1","flags":{"f":{"enabled":true}},"gates":{"operation:cuont":"f"}})),
        ("percent", json!({"version":"aip-rollout/1","flags":{"f":{"enabled":true,"percent":101}}})),
    ] {
        let file = apply_file(&h, &format!("bad-{name}.json"), &bad);
        let refusal = operator(&h, &["apply", "--file", &file]).await.unwrap_err();
        assert_eq!(refusal["code"], "BAD_ROLLOUT", "{name}: {refusal}");
    }
    assert_eq!(operator(&h, &["show"]).await.unwrap()["generation"], 0, "nothing malformed became a generation");

    // Generation 1: `count` only for actor 1 (percent 0 plus an allow list).
    let gen1 =
        json!({"version":"aip-rollout/1","flags":{"count_flag":{"enabled":true,"percent":0,"allow":[1]}},"gates":{"operation:count":"count_flag"}});
    let file1 = apply_file(&h, "gen1.json", &gen1);
    let applied = operator(&h, &["apply", "--file", &file1, "--expect-generation", "0", "--actor", "alice", "--note", "first cohort"]).await.unwrap();
    assert_eq!(applied["generation"], 1, "{applied}");
    let stale = operator(&h, &["apply", "--file", &file1, "--expect-generation", "0"]).await.unwrap_err();
    assert_eq!(stale["code"], "BAD_ROLLOUT", "optimistic concurrency refuses a stale writer: {stale}");

    for server in [&a, &b] {
        wait_for_code(&h, server, "guest", "count", Some("WIRE.FEATURE_DISABLED"), "g1-guest").await;
        wait_for_code(&h, server, "owner", "count", None, "g1-owner").await;
        // Restrict-only: a gate on `count` does not touch `other`, and a refused caller never reaches the queue.
        assert_eq!(enqueue(&h, server, "guest", "other", &format!("other-{}", server.address)).await["ok"], true);
    }
    for server in [&a, &b] {
        let refused = enqueue(&h, server, "guest", "count", "refused-final").await;
        assert_eq!(refused["code"], "WIRE.FEATURE_DISABLED", "{refused}");
    }
    let refused_rows = h.count(&format!("SELECT COUNT(*) FROM {} WHERE idempotency_key = 'refused-final'", h.meta_table("aip_jobs"))).await;
    assert_eq!(refused_rows, 0, "a gated refusal enqueues nothing");

    // An allow-listed actor without a valid token is refused by authentication first.
    let unauthenticated =
        post(&a.address, "/jobs/enqueue", None, &a.fingerprint, &json!({"operation":"count","input":{"text":"x"},"key":"k","delayMs":0})).await;
    assert_eq!(unauthenticated["code"], "WIRE.UNAUTHENTICATED", "{unauthenticated}");
    let forged = post(
        &a.address,
        "/jobs/enqueue",
        Some("not.a.token"),
        &a.fingerprint,
        &json!({"operation":"count","input":{"text":"x"},"key":"k","delayMs":0}),
    )
    .await;
    assert_ne!(forged["ok"], true);

    // Both instances report the newest generation.
    let mut converged = Value::Null;
    for _ in 0..40 {
        converged = operator(&h, &["status", "--within-secs", "60"]).await.unwrap();
        if converged["converged"] == true && converged["instances"].as_array().is_some_and(|i| i.len() == 2) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert_eq!(converged["converged"], true, "{converged}");
    assert_eq!(converged["newestGeneration"], 1);

    // Generation 2: the kill switch beats the allow list.
    let gen2 = json!({"version":"aip-rollout/1","flags":{"count_flag":{"enabled":false,"percent":100,"allow":[1]}},"gates":{"operation:count":"count_flag"}});
    assert_eq!(operator(&h, &["apply", "--file", &apply_file(&h, "gen2.json", &gen2), "--note", "kill"]).await.unwrap()["generation"], 2);
    for server in [&a, &b] {
        wait_for_code(&h, server, "owner", "count", Some("WIRE.FEATURE_DISABLED"), "g2-owner").await;
    }

    // Rollback appends a new generation with the original digest; nothing is edited.
    let rolled = operator(&h, &["rollback", "--to", "1", "--actor", "bob"]).await.unwrap();
    assert_eq!(rolled["generation"], 3);
    assert_eq!(rolled["digest"], operator(&h, &["show", "--generation", "1"]).await.unwrap()["digest"]);
    for server in [&a, &b] {
        wait_for_code(&h, server, "owner", "count", None, "g3-owner").await;
    }
    let history = operator(&h, &["history"]).await.unwrap();
    let generations = history["generations"].as_array().unwrap();
    assert_eq!(generations.len(), 3);
    assert_eq!(generations[0]["parent"], 1);
    assert_eq!(generations[0]["actor"], "bob");
    assert_eq!(generations[2]["actor"], "alice");
    assert_eq!(generations[2]["note"], "first cohort");

    // Append-only: the runtime role cannot empty the history, and the triggers stop UPDATE and DELETE even for a role with DML.
    let runtime = mysql_async::Pool::new(format!("mysql://{}:{}@{}/{}", h.runtime_user(), h.runtime_password(), h.admin_host(), h.meta).as_str());
    let mut conn = runtime.get_conn().await.unwrap();
    for statement in [
        format!("UPDATE {} SET actor='mallory'", h.meta_table("aip_rollout_generation")),
        format!("DELETE FROM {}", h.meta_table("aip_rollout_generation")),
        format!("TRUNCATE TABLE {}", h.meta_table("aip_rollout_generation")),
        format!("DROP TABLE {}", h.meta_table("aip_rollout_generation")),
    ] {
        assert!(conn.query_drop(&statement).await.is_err(), "{statement}");
    }
    drop(conn);
    runtime.disconnect().await.unwrap();
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM {}", h.meta_table("aip_rollout_generation"))).await, 3);
    // The documented minimal runtime grant (SELECT on generations, INSERT and UPDATE on the instance table) can read but not write history.
    let narrow = format!("aip_rt_narrow_{}", std::process::id());
    h.exec(&format!("DROP USER IF EXISTS '{narrow}'@'%'")).await;
    h.exec(&format!("CREATE USER '{narrow}'@'%' IDENTIFIED BY 'narrow_test_only'")).await;
    h.exec(&format!("GRANT SELECT ON {} TO '{narrow}'@'%'", h.meta_table("aip_rollout_generation"))).await;
    h.exec(&format!("GRANT INSERT, UPDATE ON {} TO '{narrow}'@'%'", h.meta_table("aip_rollout_instances"))).await;
    let narrow_pool = mysql_async::Pool::new(format!("mysql://{narrow}:narrow_test_only@{}/{}", h.admin_host(), h.meta).as_str());
    let mut conn = narrow_pool.get_conn().await.unwrap();
    assert!(conn.query_drop(format!("SELECT generation FROM {}", h.meta_table("aip_rollout_generation"))).await.is_ok());
    let forged = format!(
        "INSERT INTO {}(generation,actor,doc,digest) VALUES (4,'mallory','{{}}','{}')",
        h.meta_table("aip_rollout_generation"),
        "0".repeat(64)
    );
    assert!(conn.query_drop(forged).await.is_err(), "the narrow role cannot append a generation");
    drop(conn);
    narrow_pool.disconnect().await.unwrap();
    h.exec(&format!("DROP USER '{narrow}'@'%'")).await;

    // Tamper with the newest row behind the triggers (migration role drops them): the digest no longer matches, gated targets fail
    // closed on every instance, ungated ones keep serving, and a new valid generation heals it.
    h.exec(&format!("DROP TRIGGER `{}`.`aip_rollout_no_update`", h.meta)).await;
    h.exec(&format!(
        "UPDATE {} SET doc = JSON_SET(doc, '$.flags.count_flag.percent', 100) WHERE generation = 3",
        h.meta_table("aip_rollout_generation")
    ))
    .await;
    for server in [&a, &b] {
        wait_for_code(&h, server, "owner", "count", Some("WIRE.ROLLOUT_UNAVAILABLE"), "tamper-owner").await;
        assert_eq!(
            enqueue(&h, server, "guest", "other", &format!("tamper-other-{}", server.address)).await["ok"],
            true,
            "ungated target is untouched"
        );
    }
    let healed = operator(&h, &["apply", "--file", &file1, "--note", "heal"]).await.unwrap();
    assert_eq!(healed["generation"], 4);
    for server in [&a, &b] {
        wait_for_code(&h, server, "owner", "count", None, "healed-owner").await;
    }
    // Restore the trigger as `enable` does.
    operator(&h, &["enable"]).await.unwrap();

    // The history shrinking (an emptied table) is never trusted: gated targets go stale and refuse, ungated ones serve.
    h.exec(&format!("TRUNCATE TABLE {}", h.meta_table("aip_rollout_generation"))).await;
    for server in [&a, &b] {
        wait_for_code(&h, server, "owner", "count", Some("WIRE.ROLLOUT_UNAVAILABLE"), "empty-owner").await;
        assert_eq!(enqueue(&h, server, "guest", "other", &format!("empty-other-{}", server.address)).await["ok"], true);
    }
    // A restarted server on the emptied table has no history to apply and starts with nothing gated.
    drop((a, b));
    let c = h.start("node", rollout_config()).await;
    assert_eq!(enqueue(&h, &c, "guest", "count", "fresh-after-empty").await["ok"], true);
}
