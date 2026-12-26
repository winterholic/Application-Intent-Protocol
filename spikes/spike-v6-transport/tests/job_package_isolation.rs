//! EXEC-12 (and the cost side of EXEC-11): a third-party package the operator installed runs inside a durable job under the
//! default worker isolation. Python uses numpy from a venv named by `runtime_executable`; Node uses simple-statistics from a
//! `node_modules` shipped next to the extension. The worker cannot read host files, write into the package tree, reach a socket
//! or see the server's environment; a runtime without the package fails closed without leaking a path.
//!
//! Inputs (set by CI; a language whose input is missing is skipped unless `AIP_TEST_REQUIRE_PACKAGES=1`):
//!   AIP_TEST_PYTHON_VENV        venv directory with numpy installed
//!   AIP_TEST_NODE_PACKAGE_DIR   directory whose `node_modules` holds simple-statistics 7.8.8
//!   AIP_TEST_CGROUP_V2_ROOT     optional delegated cgroup v2 directory: the same job then also runs under cgroup limits
mod exec_support;
use exec_support::*;
use serde_json::json;
use spike_v4_worker::{WorkerLaunchConfig, WorkerResourceLimits};
use spike_v6_transport::{infrastructure::Infrastructure, server::WorkerLang};
use std::path::{Path, PathBuf};

fn required() -> bool {
    std::env::var("AIP_TEST_REQUIRE_PACKAGES").as_deref() == Ok("1")
}

fn site_packages(venv: &Path) -> PathBuf {
    let python = std::fs::read_dir(venv.join("lib"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.file_name().unwrap().to_string_lossy().starts_with("python"))
        .unwrap();
    python.join("site-packages").canonicalize().unwrap()
}

fn launch(runtime: Option<PathBuf>) -> WorkerLaunchConfig {
    let mut config = WorkerLaunchConfig { runtime_executable: runtime, ..Default::default() };
    if let Some(root) = std::env::var_os("AIP_TEST_CGROUP_V2_ROOT") {
        config.cgroup_root = Some(root.into());
        config.resource_limits =
            Some(WorkerResourceLimits { memory_bytes: 1 << 30, pids_max: 128, cpu_quota_micros: 200_000, cpu_period_micros: 100_000 });
    }
    config
}

fn expected_sum_of_squares() -> i64 {
    2000 * 2001 * 4001 / 6
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_installed_package_runs_in_the_sandbox_without_host_files_network_environment_or_write_access() {
    let env = Env::new("pkg", include_str!("fixtures/package-algorithm.aip"), "INSERT INTO {schema}.member(id) VALUES(1)", 1).await;
    // A value in the server's own environment that a worker must never see (the worker environment is cleared).
    unsafe { std::env::set_var("AIP_HOST_MARKER", "HOST-ENV-MARKER") };
    let root = TempDir::new("pkg");
    let secret = root.0.join("host-secret.txt");
    std::fs::write(&secret, "HOST-SECRET-MARKER").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepted = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = accepted.clone();
    let accept_task = tokio::spawn(async move {
        while listener.accept().await.is_ok() {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    });
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package-algorithm");
    let mut ran = 0;

    for lang in [WorkerLang::Python, WorkerLang::Node] {
        let label = format!("{lang:?}").to_lowercase();
        let extensions = root.0.join(format!("extensions-{label}"));
        std::fs::create_dir_all(&extensions).unwrap();
        let (file, runtime, package_dir, expected_version) = match lang {
            WorkerLang::Python => {
                let Some(venv) = std::env::var_os("AIP_TEST_PYTHON_VENV") else {
                    assert!(!required(), "AIP_TEST_PYTHON_VENV is required");
                    eprintln!("skipping python: AIP_TEST_PYTHON_VENV is not set");
                    continue;
                };
                let venv = PathBuf::from(venv).canonicalize().unwrap();
                ("pkg.py", Some(venv.join("bin/python")), site_packages(&venv), "numpy ")
            }
            WorkerLang::Node => {
                let Some(dir) = std::env::var_os("AIP_TEST_NODE_PACKAGE_DIR") else {
                    assert!(!required(), "AIP_TEST_NODE_PACKAGE_DIR is required");
                    eprintln!("skipping node: AIP_TEST_NODE_PACKAGE_DIR is not set");
                    continue;
                };
                let modules = extensions.join("node_modules");
                copy_dir(&PathBuf::from(dir).join("node_modules"), &modules);
                ("pkg.mjs", None, modules.canonicalize().unwrap(), "simple-statistics 7.8.8")
            }
        };
        std::fs::copy(fixture.join(file), extensions.join(file)).unwrap();
        let input = json!({"mode":"ok","secret":secret.to_str().unwrap(),"port":port,"pkg":package_dir.to_str().unwrap()});
        let planted = package_dir.join("aip_planted.txt");

        let infrastructure = Infrastructure { worker_launch: launch(runtime), ..Default::default() };
        let server = env.start(lang, extensions.clone(), false, infrastructure).await;
        let addr = server.address;
        let (id, status) = env.run(addr, "a1", "crunch", input.clone(), &format!("pkg-{label}")).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{label}: {status}");
        let output = env.output(addr, "a1", &id).await;
        assert_eq!(output["value"], expected_sum_of_squares(), "{label}: {output}");
        assert!(output["version"].as_str().unwrap().starts_with(expected_version), "{label}: {output}");
        // Judged from the host: nothing left the sandbox, and the package tree is unchanged.
        assert_eq!(output["leaked"], "", "{label}: the worker read a host file: {output}");
        assert_eq!(output["connected"], false, "{label}: {output}");
        assert_eq!(output["wrote_pkg"], false, "{label}: the worker's claim: {output}");
        assert!(!planted.exists(), "{label}: a file the worker wrote exists in the package tree");
        assert_eq!(output["host_env"], "", "{label}: the worker saw the server environment: {output}");
        assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), 0, "{label}: the worker reached a local socket");
        let public = status.to_string() + &output.to_string();
        assert!(!public.contains(extensions.to_str().unwrap()) && !public.contains("HOST-SECRET"), "{label}: {public}");
        server.shutdown().await.unwrap();
        let left = no_process_mentions(extensions.to_str().unwrap()).await;
        assert!(left.is_empty(), "{label}: worker processes survived the server: {left:?}");

        // Negative control: the same extension on a runtime or tree without the package fails closed and says nothing about paths.
        let bare = root.0.join(format!("bare-{label}"));
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::copy(fixture.join(file), bare.join(file)).unwrap();
        let server = env.start(lang, bare.clone(), false, Infrastructure { worker_launch: launch(None), ..Default::default() }).await;
        let (_, status) = env.run(server.address, "a1", "crunch", input.clone(), &format!("bare-{label}")).await;
        if status["run"]["state"] == "SUCCEEDED" {
            eprintln!("{label}: the default runtime already has the package; negative control not applicable");
        } else {
            assert_eq!(status["run"]["state"], "FAILED", "{label}: {status}");
            assert!(status["run"]["output"].is_null(), "{label}: {status}");
            let text = status["run"].to_string();
            assert!(
                !text.contains(bare.to_str().unwrap())
                    && !text.contains("Traceback")
                    && !text.contains("simple-statistics")
                    && !text.contains("numpy"),
                "{label}: {text}"
            );
        }
        server.shutdown().await.unwrap();
        ran += 1;
    }
    accept_task.abort();
    assert!(ran > 0 || !required(), "no package language ran");
}
