#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! OPS-09 resilience on MySQL 8.4 through the real `aip service serve` process: the MySQL twin of
//! `spike-v6-transport/tests/ops09_resilience.rs`. Phases (about a minute): a pool-size sweep (`pool_max` in the runtime URL),
//! overload past the worker limiter, a killed worker process, loss of one of two instances sharing a meta schema (SIGKILL of the
//! whole process group, then lease takeover), bounded memory growth, and nothing left behind. Each phase prints one
//! `OPS09_RESILIENCE_MYSQL {...}` line with p50/p95/p99 and throughput of this machine; the assertions are structural.
//!
//! Run with `-- --ignored --test-threads=1` against a run-owned MySQL 8.4 (`AIP_TEST_MYSQL_URL`).
mod mysql_worker_harness;

use mysql_worker_harness::{Harness, Server, Spec, post};
use serde_json::{Value, json};
use std::{
    process::Command,
    time::{Duration, Instant},
};

const APP: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Item {
  fields { id: Id; owner: Member; qty: Int(0..1000000) }
  rows read when owner = actor
  expose read { select id, qty; filter id.eq; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
  transition set { allow owner = actor; from true; patch qty }
  expose apply set { target id; bulk maxRows 1 }
  extension write slowSet { input { id: Item.Id; ms: Int(0..10000) } output { ok: Bool } access Item.set effect db deadline 8s implementation "load.slowSet" }
}
operation job count { input { text: Text(1..1000) } output { length: Int } allow actor != null effect none deadline 10s implementation "load.count" }
operation job slow { input {} output { length: Int } allow actor != null effect none deadline 20s implementation "load.slow" }
"#;
const WORKER: &str = r#"
export function count(input) { return {length:[...input.text].length}; }
export async function slow() { await new Promise(r => setTimeout(r, 5000)); return {length:1}; }
export async function slowSet(input, ctx) {
  await new Promise(r => setTimeout(r, input.ms));
  await ctx.data.apply("Item", "set", [input.id], "slow-set-" + input.id, { qty: 7 });
  return {ok:true};
}
"#;
const SOURCE_SQL: &str = "CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB;
CREATE TABLE item (
  id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY, owner_id BIGINT NOT NULL, qty BIGINT NOT NULL DEFAULT 0,
  CONSTRAINT fk_item_owner FOREIGN KEY (owner_id) REFERENCES member (id)
) ENGINE=InnoDB;
INSERT INTO member (id) VALUES (1);
INSERT INTO item (id, owner_id, qty) VALUES (11, 1, 0);
";
const OWNER: &str = "owner";

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    sorted[((sorted.len() as f64 * p).ceil() as usize).clamp(1, sorted.len()) - 1]
}

fn summary(label: &str, extra: Value, mut latencies: Vec<f64>, elapsed: f64) {
    latencies.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!(
        "OPS09_RESILIENCE_MYSQL {}",
        json!({"phase":label,"requests":latencies.len(),"elapsed_s":elapsed,"throughput_per_s":latencies.len() as f64 / elapsed,
            "p50_ms":percentile(&latencies,0.50),"p95_ms":percentile(&latencies,0.95),"p99_ms":percentile(&latencies,0.99),"detail":extra})
    );
}

fn rss_kib(pid: u32) -> u64 {
    let output = Command::new("ps").args(["-o", "rss=", "-p", &pid.to_string()]).output().expect("ps");
    String::from_utf8_lossy(&output.stdout).trim().parse().unwrap_or(0)
}

fn children(pid: u32) -> Vec<u32> {
    let output = Command::new("pgrep").args(["-P", &pid.to_string()]).output().expect("pgrep");
    String::from_utf8_lossy(&output.stdout).lines().filter_map(|line| line.trim().parse().ok()).collect()
}

fn group_members(pgid: u32) -> usize {
    let output = Command::new("pgrep").args(["-g", &pgid.to_string()]).output().expect("pgrep");
    String::from_utf8_lossy(&output.stdout).lines().filter(|line| !line.trim().is_empty()).count()
}

async fn harness() -> Harness {
    Harness::new(Spec {
        tag: "ops09",
        app: APP.into(),
        source_sql: SOURCE_SQL,
        mapping_tables: json!({
            "Member": {"table": "member", "columns": {"id": "id"}},
            "Item": {"table": "item", "columns": {"id": "id", "owner": "owner_id", "qty": "qty"}},
        }),
        extensions: vec![("load.mjs", WORKER.to_string())],
        subjects: vec![(OWNER, 1)],
    })
    .await
}

/// `clients` lanes each send `each` direct database reads; returns latencies, failures and elapsed seconds. `peak` samples the
/// number of server-side connections of the runtime account while the load runs.
async fn reads(h: &Harness, server: &Server, clients: usize, each: usize) -> (Vec<f64>, usize, f64, i64) {
    let started = Instant::now();
    let token = h.token(OWNER);
    let sampling = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let sampler = {
        let (sampling, user, admin) = (sampling.clone(), h.runtime_user().to_owned(), h.admin_url.clone());
        tokio::spawn(async move {
            let driver = aip_migrate::mysql_driver::MysqlDriver::connect(&admin).await.unwrap();
            let mut peak = 0i64;
            while sampling.load(std::sync::atomic::Ordering::SeqCst) {
                let mut conn = driver.pool().get_conn().await.unwrap();
                let current: Option<i64> = aip_migrate::mysql_driver::mysql_async::prelude::Queryable::exec_first(
                    &mut conn,
                    "SELECT COUNT(*) FROM information_schema.PROCESSLIST WHERE USER=?",
                    (user.as_str(),),
                )
                .await
                .unwrap();
                peak = peak.max(current.unwrap_or(0));
                drop(conn);
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
            peak
        })
    };
    let mut lanes = Vec::new();
    for _ in 0..clients {
        let (address, fingerprint, token) = (server.address.clone(), server.fingerprint.clone(), token.clone());
        lanes.push(tokio::spawn(async move {
            let (mut latencies, mut failed) = (Vec::new(), 0usize);
            for _ in 0..each {
                let t = Instant::now();
                let reply = post(&address, "/read", Some(&token), &fingerprint, &json!({"query":{"read":"Item","select":["id","qty"]}})).await;
                if reply["ok"] == true {
                    latencies.push(t.elapsed().as_secs_f64() * 1000.0);
                } else {
                    failed += 1;
                }
            }
            (latencies, failed)
        }));
    }
    let (mut latencies, mut failed) = (Vec::new(), 0);
    for lane in lanes {
        let (l, f) = lane.await.unwrap();
        latencies.extend(l);
        failed += f;
    }
    sampling.store(false, std::sync::atomic::Ordering::SeqCst);
    let peak = sampler.await.unwrap();
    (latencies, failed, started.elapsed().as_secs_f64(), peak)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and a Node worker under the platform sandbox"]
async fn the_managed_path_survives_pool_pressure_overload_a_killed_worker_and_a_lost_instance_on_mysql() {
    let h = harness().await;
    let item = h.source_table("item");

    // 1. Pool-size sweep: more clients than connections never deadlocks or fails, and the server never holds more connections than
    // `pool_max` plus the few the authentication and job supervision keep (they share the same pool, so the bound is the pool).
    let mut throughput = Vec::new();
    for pool_max in [1usize, 4, 16] {
        let url = format!("{}?pool_max={pool_max}", h.runtime_url());
        let server = h.start_via("node", json!({}), Some(&url)).await;
        let (latencies, failed, elapsed, peak) = reads(&h, &server, 8, 60).await;
        assert_eq!(failed, 0, "pool of {pool_max}: every request completes");
        assert_eq!(latencies.len(), 480);
        assert!(peak <= pool_max as i64 + 1, "no more server connections than pool slots: {peak} > {pool_max}");
        throughput.push(latencies.len() as f64 / elapsed);
        summary("pool-sweep", json!({"pool_max":pool_max,"clients":8,"peak_connections":peak}), latencies, elapsed);
        drop(server);
    }
    assert!(throughput[2] > throughput[0] * 0.5, "a larger pool is not slower than a pool of one by more than 2x: {throughput:?}");

    // 2. Overload past the worker limiter: the excess is refused fast with the retryable code, none hangs, the service recovers.
    for i in 0..24 {
        h.exec(&format!("INSERT INTO {item}(id,owner_id,qty) VALUES({},1,0)", 100 + i)).await;
    }
    let server = h.start("node", json!({})).await;
    let started = Instant::now();
    let mut burst = Vec::new();
    for i in 0..24 {
        let (address, fingerprint, token) = (server.address.clone(), server.fingerprint.clone(), h.token(OWNER));
        burst.push(tokio::spawn(async move {
            let t = Instant::now();
            let reply = post(
                &address,
                "/apply",
                Some(&token),
                &fingerprint,
                &json!({"key":format!("burst-{i}"),"request":{"extension":"Item.slowSet","input":{"id":100 + i,"ms":1500}}}),
            )
            .await;
            (reply["ok"] == true, reply["code"].as_str().unwrap_or_default().to_owned(), t.elapsed().as_secs_f64() * 1000.0, reply.to_string())
        }));
    }
    let mut outcomes = Vec::new();
    for task in burst {
        outcomes.push(task.await.unwrap());
    }
    let admitted = outcomes.iter().filter(|o| o.0).count();
    let busy = outcomes.iter().filter(|o| o.1 == "WIRE.WORKER_BUSY").count();
    // Concurrent write transactions on one meta schema may meet InnoDB lock contention; that is the typed, retryable `WIRE.CONFLICT`
    // (retry later), never an untyped failure or a hang.
    let conflict = outcomes.iter().filter(|o| o.1 == "WIRE.CONFLICT" && o.3.contains("\"retry\":\"later\"")).count();
    assert_eq!(
        admitted + busy + conflict,
        24,
        "only success, WORKER_BUSY or a retryable conflict: {:?}",
        outcomes.iter().filter(|o| !o.0 && o.1 != "WIRE.WORKER_BUSY" && o.1 != "WIRE.CONFLICT").collect::<Vec<_>>()
    );
    assert!(
        admitted + conflict >= 2 && busy >= 1,
        "the limiter admitted work and refused the excess: {admitted} admitted, {conflict} conflicts, {busy} busy"
    );
    assert!(outcomes.iter().all(|o| o.2 < 30_000.0), "nothing hung: {outcomes:?}");
    summary(
        "overload",
        json!({"extension_slots":4,"sent":24,"admitted":admitted,"worker_busy":busy,"retryable_conflict":conflict}),
        outcomes.iter().map(|o| o.2).collect(),
        started.elapsed().as_secs_f64(),
    );
    let after = post(
        &server.address,
        "/apply",
        Some(&h.token(OWNER)),
        &server.fingerprint,
        &json!({"key":"after-burst","request":{"extension":"Item.slowSet","input":{"id":11,"ms":0}}}),
    )
    .await;
    assert_eq!(after["ok"], true, "recovers after the burst: {after}");
    drop(server);

    // 3. A worker process killed mid-job: the run reaches a terminal state, later jobs still run, no process is left behind.
    let server = h.start("node", json!({})).await;
    let started = Instant::now();
    let slow_id = h.enqueue_id(&server, OWNER, "slow", json!({}), "crash-me").await;
    let mut workers = vec![];
    for _ in 0..200 {
        workers = children(server.pid());
        if !workers.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!workers.is_empty(), "the job started a worker process");
    Command::new("pkill").args(["-9", "-P", &server.pid().to_string()]).status().expect("pkill");
    let state = h.settled(&server, OWNER, &slow_id, 120).await;
    let terminal = state["run"]["state"].as_str().unwrap_or("");
    assert!(["SUCCEEDED", "FAILED", "CANCELLED"].contains(&terminal), "a killed worker never leaves a run active forever: {state}");
    let attempts = state["run"]["attempt"].as_i64().unwrap_or(0);
    assert!(terminal != "SUCCEEDED" || attempts >= 2, "the kill was observed: a run that succeeded did so on a later attempt: {state}");
    let next = h.enqueue_id(&server, OWNER, "count", json!({"text":"after crash"}), "after-crash").await;
    assert_eq!(h.settled(&server, OWNER, &next, 60).await["run"]["state"], "SUCCEEDED");
    summary(
        "worker-kill",
        json!({"terminal_state":terminal,"attempts":attempts}),
        vec![started.elapsed().as_secs_f64() * 1000.0],
        started.elapsed().as_secs_f64(),
    );
    drop(server);

    // 4. Two instances share the queue; SIGKILL of one (its whole process group) mid-run neither loses nor repeats a job. A run that
    // was executing on the lost instance is taken over once its lease has expired.
    let a = h.start("node", json!({})).await;
    let b = h.start("node", json!({})).await;
    let started = Instant::now();
    let mut ids = Vec::new();
    for i in 0..30 {
        let server = if i % 2 == 0 { &a } else { &b };
        ids.push(h.enqueue_id(server, OWNER, "count", json!({"text":format!("job {i}")}), &format!("pair-{i}")).await);
    }
    let long: Vec<String> = {
        let mut long = Vec::new();
        for i in 0..2 {
            long.push(h.enqueue_id(&a, OWNER, "slow", json!({}), &format!("pair-slow-{i}")).await);
        }
        long
    };
    // Wait until a slow run is executing, then lose the instance that claimed it.
    let mut running_on_lost = false;
    for _ in 0..200 {
        if h.count(&format!("SELECT COUNT(*) FROM {} WHERE idempotency_key LIKE 'pair-slow-%' AND state='RUNNING'", h.meta_table("aip_jobs"))).await
            > 0
        {
            running_on_lost = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(running_on_lost, "a slow run was executing when the instance was lost");
    let b_pid = b.pid();
    a.crash().await;
    // The lease of the lost instance's runs expires; the survivor takes them over.
    h.expire_lease("state='RUNNING'").await;
    let mut attempts = Vec::new();
    for id in ids.iter().chain(&long) {
        let state = h.settled(&b, OWNER, id, 120).await;
        assert_eq!(state["run"]["state"], "SUCCEEDED", "{state}");
        attempts.push(state["run"]["attempt"].as_i64().unwrap_or(-1));
    }
    let retried = attempts.iter().filter(|attempt| **attempt == 2).count();
    assert!(
        attempts.iter().all(|attempt| (1..=2).contains(attempt)) && retried >= 1 && retried <= 6,
        "only runs in flight on the lost instance are retried: {attempts:?}"
    );
    let rows = h.count(&format!("SELECT COUNT(*) FROM {} WHERE idempotency_key LIKE 'pair-%'", h.meta_table("aip_jobs"))).await;
    assert_eq!(rows, 32, "no duplicate rows");
    summary(
        "instance-loss",
        json!({"jobs":32,"instances":2,"taken_over":retried}),
        vec![started.elapsed().as_secs_f64() * 1000.0],
        started.elapsed().as_secs_f64(),
    );

    // 5. Memory: after a warm-up, a long run of requests grows the surviving instance by a small bounded amount.
    let _ = reads(&h, &b, 4, 60).await;
    let warm = rss_kib(b_pid);
    let (latencies, failed, elapsed, _) = reads(&h, &b, 4, 300).await;
    let end = rss_kib(b_pid);
    assert_eq!(failed, 0);
    let growth_kib = end.saturating_sub(warm);
    summary("memory", json!({"rss_kib_warm":warm,"rss_kib_end":end,"growth_kib":growth_kib}), latencies, elapsed);
    assert!(growth_kib < 64 * 1024, "1200 requests after warm-up grew the process by {growth_kib} KiB");

    // 6. Nothing left behind: no unsettled run, no process of the stopped instance, no connection of the runtime account.
    let unsettled =
        h.count(&format!("SELECT COUNT(*) FROM {} WHERE state NOT IN ('SUCCEEDED','FAILED','CANCELLED')", h.meta_table("aip_jobs"))).await;
    assert_eq!(unsettled, 0, "jobs left unsettled");
    drop(b);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(group_members(b_pid), 0, "processes of the stopped instance left behind");
    let leftover = h.count(&format!("SELECT COUNT(*) FROM information_schema.PROCESSLIST WHERE USER='{}'", h.runtime_user())).await;
    assert_eq!(leftover, 0, "connections of the runtime account left behind");
}
