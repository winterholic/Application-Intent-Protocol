#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! RT-05 on MySQL 8.4 with a real ClamAV `clamd`, through the real `aip service serve` binary and Node and Python workers: a
//! file stored in a quarantined bucket is unreadable (client read and job `ctx.files.get`) until the scanner accepts it, the EICAR
//! test file is rejected and its bytes are gone, a scanner that is down never lets anything through, and a bucket that is not
//! quarantined (and a file stored before) behaves as before.
//!
//! Needs `AIP_TEST_CLAMD=host:port` (the `clamav/clamav` container) and a run-owned MySQL 8.4 (`AIP_TEST_MYSQL_URL`).
mod mysql_worker_harness;

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use mysql_worker_harness::{Harness, Server, Spec, post};
use serde_json::{Value, json};
use std::time::Duration;

const APP: &str = r#"actor Member
resource Member { fields { id: Id } }
operation job ingest {
  input { text: Text(1..1000) }
  output { file: Text; scan: Text }
  allow actor != null
  access files.uploads
  effect managed
  deadline 10s
  implementation "scan.ingest"
}
operation job fetch {
  input { file: Text }
  output { text: Text; code: Text }
  allow actor != null
  access files.uploads
  effect managed
  deadline 10s
  implementation "scan.fetch"
}
operation job keep {
  input { text: Text(1..1000) }
  output { file: Text }
  allow actor != null
  access files.plain
  effect managed
  deadline 10s
  implementation "scan.keep"
}
"#;
const SCAN_MJS: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/file-scan/scan.mjs");
const SCAN_PY: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/file-scan/scan.py");
const KEEP_MJS: &str = "\nexport async function keep(input, ctx) { const f = await ctx.files.put(\"plain\", {name:\"p.txt\",mediaType:\"text/plain\",base64:btoa(input.text)}, \"keep\"); return {file: f.id}; }\n";
const KEEP_PY: &str = "\n\nasync def keep(input, ctx):\n    f = await ctx.files.put(\"plain\", {\"name\": \"p.txt\", \"mediaType\": \"text/plain\", \"base64\": base64.b64encode(input[\"text\"].encode()).decode()}, \"keep\")\n    return {\"file\": f[\"id\"]}\n";

/// The standard anti-virus test string, assembled at run time so this source is not itself flagged by a scanner.
fn eicar() -> String {
    ["X5O!P%@AP[4\\PZX54(P^)7CC)7}$", "EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*"].concat()
}

fn live_guard() -> String {
    assert!(std::env::var_os("AIP_TEST_MYSQL_URL").is_some(), "set AIP_TEST_MYSQL_URL to a run-owned MySQL 8.4 container");
    std::env::var("AIP_TEST_CLAMD").expect("AIP_TEST_CLAMD names the clamd address, e.g. 127.0.0.1:3310")
}

fn config(address: &str) -> Value {
    json!({
        "file_scan": {"buckets": ["uploads"], "poll_ms": 100,
            "scanner": {"kind": "clamd", "address": address, "timeout_ms": 20000, "allow_loopback": true, "allow_private_networks": true}},
        "workers": {"enable_file_uploads": true},
    })
}

async fn put(h: &Harness, server: &Server, who: &str, bucket: &str, name: &str, bytes: &[u8]) -> Value {
    post(
        &server.address,
        "/files/put",
        Some(&h.token(who)),
        &server.fingerprint,
        &json!({"bucket":bucket,"name":name,"mediaType":"text/plain","base64":B64.encode(bytes)}),
    )
    .await
}

async fn get(h: &Harness, server: &Server, who: &str, id: &str) -> Value {
    post(&server.address, "/files/get", Some(&h.token(who)), &server.fingerprint, &json!({"id":id})).await
}

async fn state(h: &Harness, id: &str) -> String {
    h.strings(&format!("SELECT state FROM {} WHERE handle='{id}'", h.meta_table("aip_managed_file_scans"))).await.pop().unwrap_or_default()
}

async fn wait_state(h: &Harness, id: &str, wanted: &str) {
    for _ in 0..300 {
        if state(h, id).await == wanted {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{id} never became {wanted}, is {}", state(h, id).await);
}

async fn run(h: &Harness, server: &Server, who: &str, operation: &str, input: Value, key: &str) -> Value {
    let id = h.enqueue_id(server, who, operation, input, key).await;
    let done = h.settled(server, who, &id, 60).await;
    assert_eq!(done["run"]["state"], "SUCCEEDED", "{done}");
    h.result(server, who, &id).await["output"].clone()
}

/// A job stores a file (pending), reads it once accepted, is refused a rejected file, and its own EICAR upload is rejected.
async fn jobs_round(h: &Harness, server: &Server, tag: &str, rejected_id: &str) {
    let by_job = run(h, server, "owner", "ingest", json!({"text":format!("written by a {tag} job")}), &format!("ingest-{tag}")).await;
    assert_eq!(by_job["scan"], "PENDING", "{by_job}");
    let job_file = by_job["file"].as_str().unwrap().to_owned();
    wait_state(h, &job_file, "ACCEPTED").await;
    assert_eq!(
        run(h, server, "owner", "fetch", json!({"file":job_file}), &format!("fetch-{tag}-1")).await["text"],
        format!("written by a {tag} job")
    );
    assert_eq!(run(h, server, "owner", "fetch", json!({"file":rejected_id}), &format!("fetch-{tag}-2")).await["code"], "WIRE.FILE_REJECTED");
    let bad_job = run(h, server, "owner", "ingest", json!({"text":eicar()}), &format!("ingest-bad-{tag}")).await;
    let bad_job_file = bad_job["file"].as_str().unwrap().to_owned();
    wait_state(h, &bad_job_file, "REJECTED").await;
    assert_eq!(run(h, server, "owner", "fetch", json!({"file":bad_job_file}), &format!("fetch-{tag}-3")).await["code"], "WIRE.FILE_REJECTED");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL), a ClamAV clamd (AIP_TEST_CLAMD) and Node and Python workers under the platform sandbox"]
async fn mysql_quarantine_holds_files_until_clamav_accepts_them_and_rejects_eicar() {
    let clamd = live_guard();
    let h = Harness::new(Spec {
        tag: "fscan",
        app: APP.to_string(),
        source_sql: "CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB;\nINSERT INTO member (id) VALUES (1);\n",
        mapping_tables: json!({"Member": {"table": "member", "columns": {"id": "id"}}}),
        extensions: vec![("scan.mjs", format!("{SCAN_MJS}{KEEP_MJS}")), ("scan.py", format!("{SCAN_PY}{KEEP_PY}"))],
        subjects: vec![("owner", 1), ("other", 1)],
    })
    .await;

    // A quarantined bucket no job declares is refused at startup (it would quarantine nothing).
    let mut typo = config(&clamd);
    typo["file_scan"]["buckets"] = json!(["uplods"]);
    let refused = std::panic::AssertUnwindSafe(h.start("node", typo));
    assert!(futures_util::FutureExt::catch_unwind(refused).await.is_err(), "startup refuses an undeclared quarantine bucket");

    // 1. Without quarantine: a file stays readable at once, and it still is after quarantine is switched on.
    let plain = h.start("node", json!({"workers": {"enable_file_uploads": true}})).await;
    let before = put(&h, &plain, "owner", "uploads", "old.txt", b"from before").await;
    assert!(before["file"].get("scan").is_none(), "{before}");
    let old_id = before["file"]["id"].as_str().unwrap().to_owned();
    drop(plain);

    // 2. Scanner down: stored, pending, never readable.
    let down = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().to_string()
    };
    let server = h.start("node", config(&down)).await;
    let stuck = put(&h, &server, "owner", "uploads", "stuck.txt", b"clean text").await;
    assert_eq!((stuck["ok"].as_bool(), stuck["file"]["scan"].as_str()), (Some(true), Some("PENDING")), "{stuck}");
    let stuck_id = stuck["file"]["id"].as_str().unwrap().to_owned();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(get(&h, &server, "owner", &stuck_id).await["code"], "WIRE.FILE_SCAN_PENDING", "a dead scanner never accepts");
    assert_eq!(state(&h, &stuck_id).await, "PENDING");
    assert_eq!(get(&h, &server, "owner", &old_id).await["ok"], true, "a file from before quarantine is still readable");
    drop(server);

    // 3. Scanner back (Node workers): the pending file is accepted, EICAR is rejected and emptied.
    let server = h.start("node", config(&clamd)).await;
    wait_state(&h, &stuck_id, "ACCEPTED").await;
    let read = get(&h, &server, "owner", &stuck_id).await;
    assert_eq!(read["base64"].as_str(), Some(B64.encode(b"clean text").as_str()), "{read}");
    let bad = put(&h, &server, "owner", "uploads", "eicar.txt", eicar().as_bytes()).await;
    assert_eq!(bad["file"]["scan"], "PENDING", "{bad}");
    let bad_id = bad["file"]["id"].as_str().unwrap().to_owned();
    let early = get(&h, &server, "owner", &bad_id).await;
    assert!(["WIRE.FILE_SCAN_PENDING", "WIRE.FILE_REJECTED"].contains(&early["code"].as_str().unwrap_or("")), "{early}");
    wait_state(&h, &bad_id, "REJECTED").await;
    assert_eq!(get(&h, &server, "owner", &bad_id).await["code"], "WIRE.FILE_REJECTED");
    let sizes = h
        .strings(&format!(
            "SELECT CONCAT(LENGTH(content),'|',(SELECT reason FROM {} q WHERE q.handle=f.handle)) FROM {} f WHERE f.handle='{bad_id}'",
            h.meta_table("aip_managed_file_scans"),
            h.meta_table("aip_managed_files")
        ))
        .await;
    assert_eq!(sizes, ["0|infected"], "the rejected bytes are gone");

    // 4. Jobs obey the same rule, in Node and in Python.
    jobs_round(&h, &server, "node", &bad_id).await;
    drop(server);
    let server = h.start("python", config(&clamd)).await;
    jobs_round(&h, &server, "python", &bad_id).await;

    // 5. A bucket that is not quarantined has no scan row and is readable at once.
    let kept = run(&h, &server, "owner", "keep", json!({"text":"plain bucket"}), "keep-1").await;
    let kept_id = kept["file"].as_str().unwrap();
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM {} WHERE handle='{kept_id}'", h.meta_table("aip_managed_file_scans"))).await, 0);

    // 6. Ownership is unchanged, and an owner can delete a rejected file (its scan row goes with it).
    assert_eq!(get(&h, &server, "other", &stuck_id).await["code"], "WIRE.NOT_FOUND");
    let foreign = post(&server.address, "/files/delete", Some(&h.token("other")), &server.fingerprint, &json!({"id":bad_id})).await;
    assert_eq!(foreign["code"], "WIRE.NOT_FOUND");
    let deleted = post(&server.address, "/files/delete", Some(&h.token("owner")), &server.fingerprint, &json!({"id":bad_id})).await;
    assert_eq!(deleted["deleted"], true, "{deleted}");
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM {} WHERE handle='{bad_id}'", h.meta_table("aip_managed_file_scans"))).await, 0, "cascade");
}
