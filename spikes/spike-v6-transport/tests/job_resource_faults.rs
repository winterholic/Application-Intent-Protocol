//! EXEC-11: a durable job commits one granted effect and then its worker is killed (cgroup memory limit, abrupt exit) or
//! pushed against the pids limit. The committed outcome survives, a retry replays the receipt instead of writing again, and
//! afterwards no worker process, cgroup directory, database connection or worker slot is left behind.
//!
//! `AIP_TEST_CGROUP_V2_ROOT` (a delegated cgroup v2 directory with cpu, memory and pids enabled) adds the limit-driven cases;
//! without it only the abrupt-exit case runs. `AIP_TEST_REQUIRE_CGROUP=1` turns a missing root into a failure.
mod exec_support;
use exec_support::*;
use serde_json::json;
use spike_v4_worker::{WorkerLaunchConfig, WorkerResourceLimits};
use spike_v6_transport::{infrastructure::Infrastructure, server::WorkerLang};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MEMORY: u64 = 256 << 20;
const PIDS: u32 = 64;

fn child_dirs(root: &Path) -> BTreeSet<String> {
    std::fs::read_dir(root)
        .map(|entries| entries.filter_map(|e| e.ok()).filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

async fn connections(db: &spike_v2_read::OwnedConnection) -> i64 {
    db.query_one("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND pid<>pg_backend_pid()", &[]).await.unwrap().get(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_worker_killed_after_a_committed_effect_loses_nothing_and_leaks_nothing() {
    let cgroup: Option<PathBuf> = std::env::var_os("AIP_TEST_CGROUP_V2_ROOT").map(PathBuf::from);
    assert!(cgroup.is_some() || std::env::var("AIP_TEST_REQUIRE_CGROUP").as_deref() != Ok("1"), "AIP_TEST_CGROUP_V2_ROOT is required");
    let counters = (11..=40).map(|id| format!("({id},1,0)")).collect::<Vec<_>>().join(",");
    let env = Env::new(
        "faults",
        include_str!("fixtures/resource-faults.aip"),
        &format!("INSERT INTO {{schema}}.member(id) VALUES(1); INSERT INTO {{schema}}.counter(id,owner_id,hits) VALUES {counters}"),
        1,
    )
    .await;
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/resource-faults");
    let root = TempDir::new("faults");
    let mut next_counter = 10_i64;
    let mut take_counter = || {
        next_counter += 1;
        next_counter
    };

    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let label = format!("{lang:?}").to_lowercase();
        let extensions = root.0.join(format!("extensions-{label}"));
        std::fs::create_dir_all(&extensions).unwrap();
        let file = if lang == WorkerLang::Node { "faults.mjs" } else { "faults.py" };
        std::fs::copy(fixture.join(file), extensions.join(file)).unwrap();
        let mut launch = WorkerLaunchConfig::default();
        if let Some(root) = &cgroup {
            launch.cgroup_root = Some(root.clone());
            launch.resource_limits =
                Some(WorkerResourceLimits { memory_bytes: MEMORY, pids_max: PIDS, cpu_quota_micros: 100_000, cpu_period_micros: 100_000 });
        }
        let baseline_dirs = cgroup.as_deref().map(child_dirs);
        let baseline_connections = connections(&env.db).await;
        let server = env.start(lang, extensions.clone(), false, Infrastructure { worker_launch: launch, ..Default::default() }).await;
        let addr = server.address;
        let hits = |id: i64| {
            let env = &env;
            async move { env.db.query_one(&format!("SELECT hits FROM {}.counter WHERE id=$1", env.schema), &[&id]).await.unwrap().get::<_, i64>(0) }
        };
        let journal = |run: String| {
            let env = &env;
            async move {
                let rows = env.db.query(&format!("SELECT state FROM {}.aip_effects WHERE run_id=$1::text::uuid", env.schema), &[&run]).await.unwrap();
                rows.iter().map(|r| r.get::<_, String>(0)).collect::<Vec<_>>()
            }
        };

        // Faults after the commit: the effect stays, exactly one receipt exists even though the run was attempted again.
        let mut killers = vec!["exit"];
        if cgroup.is_some() {
            killers.push("memory");
        }
        for mode in killers {
            let counter = take_counter();
            let started = Instant::now();
            let (id, status) = env.run(addr, "a1", "fault", json!({"mode":mode,"id":counter}), &format!("{mode}-{label}")).await;
            assert_eq!(status["run"]["state"], "FAILED", "{label} {mode}: {status}");
            assert!(status["run"]["output"].is_null(), "{label} {mode}: {status}");
            assert!(status["run"]["attempt"].as_i64().unwrap() >= 2, "{label} {mode}: the run was not attempted again: {status}");
            let public = status.to_string();
            assert!(!public.contains(extensions.to_str().unwrap()) && !public.contains("Traceback"), "{label} {mode}: {public}");
            if mode == "memory" {
                assert!(
                    started.elapsed() < Duration::from_secs(25),
                    "{label}: the memory limit did not end the attempts promptly: {:?}",
                    started.elapsed()
                );
            }
            assert_eq!(hits(counter).await, 7, "{label} {mode}: the committed effect was lost");
            assert_eq!(journal(id).await, vec!["SUCCEEDED".to_string()], "{label} {mode}: the effect was journaled more or less than once");
        }

        // The pids limit contains a thread bomb. Either the runtime copes with the refusal and reports far fewer threads than it asked for
        // (Python), or it dies on the failed thread creation and the run ends as a worker failure (Node); without the limit the run
        // would succeed with every thread started. Either way the committed effect stays.
        if cgroup.is_some() {
            let counter = take_counter();
            let (id, status) = env.run(addr, "a1", "fault", json!({"mode":"threads","id":counter}), &format!("threads-{label}")).await;
            match status["run"]["state"].as_str().unwrap() {
                "SUCCEEDED" => {
                    let done = env.output(addr, "a1", &id).await["done"].as_str().unwrap().to_string();
                    let started: u32 = done.strip_prefix("started ").unwrap().parse().unwrap();
                    assert!(started < PIDS, "{label}: pids.max did not bound the thread bomb ({done})");
                }
                _ => assert_eq!(status["run"]["error"], "WIRE.WORKER_FAILED", "{label}: {status}"),
            }
            assert_eq!(hits(counter).await, 7, "{label}: the committed effect was lost");
        }

        // Slots: more concurrent faulting runs than worker slots (4) all end, and an ordinary run still gets a worker afterwards.
        let mut ids = vec![];
        for round in 0..10 {
            let counter = take_counter();
            ids.push(env.enqueue(addr, "a1", "fault", json!({"mode":"exit","id":counter}), &format!("burst-{label}-{round}")).await);
        }
        for id in &ids {
            let status = settle(addr, "a1", &env.fp, id).await;
            assert_eq!(status["run"]["state"], "FAILED", "{label}: {status}");
        }
        let counter = take_counter();
        let (id, status) = env.run(addr, "a1", "fault", json!({"mode":"ok","id":counter}), &format!("after-{label}")).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{label}: a worker slot leaked: {status}");
        assert_eq!(env.output(addr, "a1", &id).await["done"], "ok");

        server.shutdown().await.unwrap();
        let left = no_process_mentions(extensions.to_str().unwrap()).await;
        assert!(left.is_empty(), "{label}: worker processes survived the server: {left:?}");
        if let Some(root) = &cgroup {
            let mut dirs = child_dirs(root);
            for _ in 0..40 {
                if Some(&dirs) == baseline_dirs.as_ref() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
                dirs = child_dirs(root);
            }
            assert_eq!(Some(&dirs), baseline_dirs.as_ref(), "{label}: cgroup directories survived the server");
        }
        let mut open = connections(&env.db).await;
        for _ in 0..40 {
            if open <= baseline_connections {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            open = connections(&env.db).await;
        }
        assert!(open <= baseline_connections, "{label}: {open} database connections remain, {baseline_connections} before the server started");
    }
}
