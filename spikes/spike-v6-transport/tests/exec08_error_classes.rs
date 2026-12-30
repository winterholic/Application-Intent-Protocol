//! EXEC-08: a business refusal (`ctx.reject`), a worker failure (exception, abrupt exit) and an infrastructure failure (the database
//! connection lost mid-call) are three different outcomes on every extension path (synchronous read operation, transactional write
//! extension, durable job), in Node and Python, and none of them carries the extension's private text. The test runs its scenario in a
//! child process so the parent can read the server's own log: every failure a caller saw can be found there by its request id (or run
//! id) with the same platform code, and the log never holds the private marker.
mod exec_support;
use exec_support::*;
use serde_json::{json, Value};
use spike_v6_transport::{infrastructure::Infrastructure, server::WorkerLang};
use std::process::Command;

const TEST: &str = "business_worker_and_infrastructure_errors_are_distinct_on_read_write_and_job_paths";
const SETUP: &str = "INSERT INTO {schema}.member(id,suspended) VALUES(1,false);
    INSERT INTO {schema}.tally(id,owner_id,total,version) VALUES(11,1,0,0),(12,1,0,0),(13,1,0,0),(14,1,0,0),(15,1,0,0),(16,1,0,0),(17,1,0,0)";

fn corr(value: Value) {
    println!("CORR {value}");
}

async fn scenario() {
    let env = Env::new("exec08", include_str!("fixtures/exec-contract.aip"), SETUP, 1).await;
    let root = TempDir::new("exec08");
    let total = |id: i64| {
        let env = &env;
        async move { env.db.query_one(&format!("SELECT total,version FROM {}.tally WHERE id=$1", env.schema), &[&id]).await.unwrap().get::<_, i64>(0) }
    };
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let label = format!("{lang:?}").to_lowercase();
        env.db.batch_execute(&format!("UPDATE {}.tally SET total=0, version=0", env.schema)).await.unwrap();
        let extensions = root.0.join(format!("ext-{label}"));
        std::fs::create_dir_all(&extensions).unwrap();
        let file = if lang == WorkerLang::Node { "ex.mjs" } else { "ex.py" };
        std::fs::copy(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/exec-contract").join(file), extensions.join(file))
            .unwrap();
        let server = env.start(lang, extensions.clone(), true, Infrastructure::default()).await;
        let addr = server.address;

        // Synchronous read operation: three classes, three codes, the same envelope shape.
        for (mode, code, retry) in
            [("reject", "WIRE.EXTENSION_REJECTED", "never"), ("throw", "WIRE.EXTENSION_ERROR", "never"), ("exit", "WIRE.WORKER_FAILED", "later")]
        {
            let r = post(addr, "a1", "/operation", &env.fp, json!({"operation":"probe","input":{"mode":mode}})).await;
            assert_eq!(r["code"], code, "{label} read {mode}: {r}");
            assert_eq!(r["retry"], retry, "{label} read {mode}: {r}");
            assert!(r["requestId"].as_str().is_some_and(|id| id.starts_with("req_")), "{label} read {mode}: {r}");
            if mode == "reject" {
                assert_eq!((r["appCode"].as_str(), r["msg"].as_str()), (Some("NOT_READY"), Some("business rule refused")), "{label}: {r}");
            } else {
                assert!(r.get("appCode").is_none() && !r.to_string().contains("private-marker-7f3a"), "{label} read {mode}: {r}");
            }
            corr(json!({"kind":"sync","code":code,"requestId":r["requestId"]}));
        }

        // Transactional write extension: the same three classes, plus the database going away under it.
        for (id, mode, code, retry) in [
            (11, "reject", "WIRE.EXTENSION_REJECTED", "never"),
            (12, "throw", "WIRE.EXTENSION_ERROR", "never"),
            (13, "exit", "WIRE.WORKER_FAILED", "later"),
        ] {
            let r = post(
                addr,
                "a1",
                "/apply",
                &env.fp,
                json!({"key":format!("w-{mode}-{label}"),"request":{"extension":"Tally.bump","input":{"id":id,"amount":5,"version":0,"mode":mode}}}),
            )
            .await;
            assert_eq!(r["code"], code, "{label} write {mode}: {r}");
            assert_eq!(r["retry"], retry, "{label} write {mode}: {r}");
            assert!(r["requestId"].is_string(), "{label} write {mode}: {r}");
            assert!(!r.to_string().contains("private-marker-7f3a") && r.get("cause").is_none(), "{label} write {mode}: {r}");
            assert_eq!(total(id).await, 0, "{label} write {mode}: nothing committed");
            corr(json!({"kind":"sync","code":code,"requestId":r["requestId"]}));
        }
        server.shutdown().await.unwrap();

        // Infrastructure: the connection is cut after the apply's UPDATE and before COMMIT. For a write extension that is a retryable
        // unavailability, nothing committed, and the same key later succeeds once. For a job it is a retried attempt, not a failed run.
        let needle: &'static str = Box::leak(format!("UPDATE {}.tally", env.schema).into_boxed_str());
        for path in ["write", "job"] {
            let (proxy, fired) = aip_test_fault_proxy::start_after(needle, aip_test_fault_proxy::Fault::CutAfterStatement(needle)).await;
            let url = aip_test_support::database_url_via_proxy(proxy.port());
            let server = env.start_via(lang, extensions.clone(), true, Infrastructure::default(), url).await;
            let addr = server.address;
            if path == "write" {
                let call = || {
                    post(
                        addr,
                        "a1",
                        "/apply",
                        &env.fp,
                        json!({"key":format!("w-infra-{label}"),"request":{"extension":"Tally.bump","input":{"id":14,"amount":5,"version":0,"mode":"ok"}}}),
                    )
                };
                let cut = call().await;
                assert_eq!(cut["code"], "WIRE.DB_UNAVAILABLE", "{label}: {cut}");
                assert_eq!(cut["retry"], "later", "{label}: {cut}");
                assert!(fired.await.is_ok(), "{label}: the proxy never cut");
                assert_eq!(total(14).await, 0, "{label}: a cut before COMMIT committed something");
                corr(json!({"kind":"sync","code":"WIRE.DB_UNAVAILABLE","requestId":cut["requestId"]}));
                let again = call().await;
                assert_eq!(again["output"], json!({"total":5,"seen":""}), "{label}: {again}");
                assert_eq!(total(14).await, 5, "{label}");
            } else {
                let (id, status) =
                    env.run(addr, "a1", "bumpJob", json!({"id":15,"amount":5,"version":0,"mode":"ok"}), &format!("j-infra-{label}")).await;
                assert!(fired.await.is_ok(), "{label}: the proxy never cut");
                assert_eq!(status["run"]["state"], "SUCCEEDED", "{label}: {status}");
                assert_eq!(status["run"]["attempt"], 2, "{label}: an infrastructure failure costs an attempt, not the run: {status}");
                assert_eq!(total(15).await, 5, "{label}: the effect happens once");
                corr(json!({"kind":"job","id":id,"attempts":[["RETRY","WIRE.DB_UNAVAILABLE"],["SUCCEEDED",null]]}));
            }
            server.shutdown().await.unwrap();
        }

        // Durable job: business refusal and a worker exception end the run at once with their own codes; an abrupt exit is retried.
        let server = env.start(lang, extensions, true, Infrastructure::default()).await;
        let addr = server.address;
        for (id, mode, code, attempts) in
            [(11, "reject", "WIRE.EXTENSION_REJECTED", 1), (12, "throw", "WIRE.EXTENSION_ERROR", 1), (13, "exit", "WIRE.WORKER_FAILED", 3)]
        {
            let (run, status) =
                env.run(addr, "a1", "bumpJob", json!({"id":id,"amount":5,"version":0,"mode":mode}), &format!("j-{mode}-{label}")).await;
            assert_eq!(status["run"]["state"], "FAILED", "{label} job {mode}: {status}");
            assert_eq!(status["run"]["error"], code, "{label} job {mode}: {status}");
            assert_eq!(status["run"]["attempt"], attempts, "{label} job {mode}: {status}");
            assert!(status["run"]["output"].is_null() && !status.to_string().contains("private-marker-7f3a"), "{label} job {mode}: {status}");
            // The caller reads the business reason of a rejection, and only of a rejection (EXEC-08 residual).
            if mode == "reject" {
                assert_eq!(
                    status["run"]["rejection"],
                    json!({"appCode":"NOT_ALLOWED","message":"business rule refused"}),
                    "{label} job {mode}: {status}"
                );
            } else {
                assert!(status["run"].get("rejection").is_none(), "{label} job {mode}: no reason without a rejection: {status}");
            }
            let attempts_seen: Vec<Value> = (0..attempts - 1).map(|_| json!(["RETRY", code])).chain([json!(["FAILED", code])]).collect();
            corr(json!({"kind":"job","id":run,"attempts":attempts_seen}));
        }
        // A reason outside the limits is an extension defect: no appCode and no text reach the status, and the worker's text stays unread.
        let (_, bad) = env.run(addr, "a1", "bumpJob", json!({"id":16,"amount":5,"version":0,"mode":"reject_bad"}), &format!("j-bad-{label}")).await;
        assert_eq!(bad["run"]["state"], "FAILED", "{label}: {bad}");
        assert_eq!(bad["run"]["error"], "WIRE.EXTENSION_ERROR", "{label}: {bad}");
        assert!(bad["run"].get("rejection").is_none() && !bad.to_string().contains("private-marker-7f3a"), "{label}: {bad}");
        server.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn business_worker_and_infrastructure_errors_are_distinct_on_read_write_and_job_paths() {
    if std::env::var("AIP_EXEC08_CHILD").is_ok() {
        scenario().await;
        return;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TEST, "--nocapture", "--test-threads=1"])
        .env("AIP_EXEC08_CHILD", "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(output.status.success(), "scenario failed:\n{stdout}\n{stderr}");
    assert!(!stdout.contains("private-marker-7f3a") && !stderr.contains("private-marker-7f3a"), "the private marker reached the server log");
    let logs: Vec<Value> = stderr.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
    let corr: Vec<Value> =
        stdout.lines().filter_map(|line| line.split_once("CORR ")).filter_map(|(_, rest)| serde_json::from_str(rest).ok()).collect();
    assert_eq!(corr.len(), 22, "3 read + 3 write + 1 infrastructure write + 1 infrastructure job + 3 job outcomes, in two languages");
    for item in &corr {
        match item["kind"].as_str().unwrap() {
            "sync" => {
                let id = item["requestId"].as_str().unwrap();
                let line = logs.iter().find(|l| l["event"] == "request" && l["requestId"] == id);
                let line = line.unwrap_or_else(|| panic!("request {id} is not in the log"));
                assert_eq!(line["code"], item["code"], "request {id}: the log and the response disagree: {line}");
            }
            _ => {
                let id = item["id"].as_str().unwrap();
                let finished: Vec<(String, Value)> = logs
                    .iter()
                    .filter(|l| l["event"] == "job_attempt_finished" && l["id"] == id)
                    .map(|l| (l["state"].as_str().unwrap().to_string(), l["code"].clone()))
                    .collect();
                let expected: Vec<(String, Value)> =
                    item["attempts"].as_array().unwrap().iter().map(|a| (a[0].as_str().unwrap().to_string(), a[1].clone())).collect();
                assert_eq!(finished, expected, "job {id}: attempt log lines");
                assert!(logs
                    .iter()
                    .filter(|l| l["id"] == id)
                    .all(|l| l.get("input").is_none() && l.get("output").is_none() && l.get("msg").is_none()));
            }
        }
    }
}
