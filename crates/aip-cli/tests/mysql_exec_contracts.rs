#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! EXEC-03 / EXEC-08 on MySQL 8.4: the MySQL twin of `spike-v6-transport/tests/{exec03_extension_access,exec08_error_classes}.rs`.
//! Same definition (`exec-contract.aip`) and same worker files, through the real `aip service serve` binary with real Node and
//! Python workers. Internal transitions are applied only through a grant, the actor policy binds every ctx call, a synchronous
//! write extension rolls back everything while a durable job keeps each committed effect once, and business refusals, worker
//! failures and an infrastructure failure are three different outcomes on the read, write and job paths without private text.
//!
//! Run with `-- --ignored --test-threads=1` against a run-owned MySQL 8.4 (`AIP_TEST_MYSQL_URL`).
mod mysql_worker_harness;

use mysql_worker_harness::{Harness, Server, Spec, post};
use serde_json::{Value, json};

const APP: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/exec-contract.aip");
const EX_MJS: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/exec-contract/ex.mjs");
const EX_PY: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/exec-contract/ex.py");
const SOURCE_SQL: &str = "CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY, suspended TINYINT(1) NOT NULL DEFAULT 0) ENGINE=InnoDB;
CREATE TABLE tally (
  id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY, owner_id BIGINT NOT NULL, total BIGINT NOT NULL DEFAULT 0, version BIGINT NOT NULL DEFAULT 0,
  CONSTRAINT fk_tally_owner FOREIGN KEY (owner_id) REFERENCES member (id)
) ENGINE=InnoDB;
INSERT INTO member (id, suspended) VALUES (1, 0), (2, 0), (3, 1);
";
const MARKER: &str = "private-marker-7f3a";

async fn call(h: &Harness, server: &Server, subject: &str, path: &str, body: Value) -> Value {
    post(&server.address, path, Some(&h.token(subject)), &server.fingerprint, &body).await
}

async fn ext(h: &Harness, server: &Server, subject: &str, name: &str, id: i64, amount: i64, mode: &str, key: &str) -> Value {
    call(
        h,
        server,
        subject,
        "/apply",
        json!({"key":key,"request":{"extension":format!("Tally.{name}"),"input":{"id":id,"amount":amount,"version":0,"mode":mode}}}),
    )
    .await
}

async fn total(h: &Harness, table: &str, id: i64) -> (i64, i64) {
    let rows = h.strings(&format!("SELECT CONCAT(total,',',version) FROM {table} WHERE id={id}")).await;
    let (t, v) = rows[0].split_once(',').unwrap();
    (t.parse().unwrap(), v.parse().unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn extension_access_and_error_classes_hold_on_mysql() {
    let h = Harness::new(Spec {
        tag: "exec",
        app: APP.to_string(),
        source_sql: SOURCE_SQL,
        mapping_tables: json!({
            "Member": {"table": "member", "columns": {"id": "id", "suspended": "suspended"}},
            "Tally": {"table": "tally", "columns": {"id": "id", "owner": "owner_id", "total": "total", "version": "version"}},
        }),
        extensions: vec![("ex.mjs", EX_MJS.to_string()), ("ex.py", EX_PY.to_string())],
        subjects: vec![("a1", 1), ("a2", 2), ("a3", 3)],
    })
    .await;
    let tally = h.source_table("tally");
    for language in ["node", "python"] {
        let l = language;
        h.exec(&format!("DELETE FROM {tally}")).await;
        h.exec(&format!(
            "INSERT INTO {tally}(id,owner_id,total,version) VALUES(11,1,0,0),(12,1,0,0),(13,1,0,0),(14,1,0,0),(15,1,0,0),(16,1,0,0),(17,1,0,0),(18,1,0,0),(21,2,0,0),(31,3,0,0)"
        ))
        .await;
        let server = h.start(language, json!({})).await;

        // EXEC-03: the internal transition is not public; a write extension that holds the grant applies it in the caller's transaction.
        let direct = call(
            &h,
            &server,
            "a1",
            "/apply",
            json!({"key":format!("direct-{l}"),"request":{"apply":"Tally.add","target":{"ids":[11]},"values":{"total":99},"expect":{"version":0}}}),
        )
        .await;
        assert_eq!(direct["code"], "WIRE.NOT_EXPOSED", "{l}: {direct}");
        assert_eq!(total(&h, &tally, 11).await, (0, 0), "{l}");
        let ok = ext(&h, &server, "a1", "bump", 11, 40, "ok", &format!("ok-{l}")).await;
        assert_eq!(ok["output"], json!({"total":40,"seen":""}), "{l}: {ok}");
        assert_eq!(total(&h, &tally, 11).await, (40, 1), "{l}");
        let replay = ext(&h, &server, "a1", "bump", 11, 40, "ok", &format!("ok-{l}")).await;
        assert_eq!(replay["replayed"], true, "{l}: {replay}");
        assert_eq!(total(&h, &tally, 11).await, (40, 1), "{l}");
        let ungranted = ext(&h, &server, "a1", "noInternal", 12, 1, "ok", &format!("ungranted-{l}")).await;
        assert_eq!(ungranted["code"], "WIRE.EXTENSION_ERROR", "{l}: {ungranted}");
        assert_eq!(total(&h, &tally, 12).await, (0, 0), "{l}");

        // Actor policy: another actor's row and a suspended actor's own row are out of reach.
        let stranger = ext(&h, &server, "a2", "bump", 11, 1, "ok", &format!("stranger-{l}")).await;
        assert_eq!(stranger["ok"], false, "{l}: {stranger}");
        let suspended = ext(&h, &server, "a3", "bump", 31, 1, "ok", &format!("suspended-{l}")).await;
        assert_eq!(suspended["ok"], false, "{l}: {suspended}");
        assert_eq!((total(&h, &tally, 11).await, total(&h, &tally, 31).await), ((40, 1), (0, 0)), "{l}");

        // Write extension failures roll back the applied transition and map to their own codes, never carrying the private text.
        for (id, mode, code, retry) in [
            (13, "throw", "WIRE.EXTENSION_ERROR", "never"),
            (14, "reject", "WIRE.EXTENSION_REJECTED", "never"),
            (15, "foreign", "WIRE.EXTENSION_ERROR", "never"),
            (16, "exit", "WIRE.WORKER_FAILED", "later"),
        ] {
            let failed = ext(&h, &server, "a1", "bump", id, 5, mode, &format!("fail-{mode}-{l}")).await;
            assert_eq!(failed["code"], code, "{l} {mode}: {failed}");
            assert_eq!(failed["retry"], retry, "{l} {mode}: {failed}");
            assert!(failed["requestId"].is_string(), "{l} {mode}: {failed}");
            assert!(!failed.to_string().contains(MARKER) && failed.get("cause").is_none(), "{l} {mode}: {failed}");
            assert_eq!(total(&h, &tally, id).await, (0, 0), "{l} {mode}: the applied internal transition was not rolled back");
            assert_eq!(total(&h, &tally, 21).await, (0, 0), "{l} {mode}: a row the caller cannot see changed");
        }
        let capped = ext(&h, &server, "a1", "bump", 17, 600, "check", &format!("check-{l}")).await;
        assert_eq!(capped["ok"], false, "{l}: {capped}");
        assert_eq!(total(&h, &tally, 17).await, (0, 0), "{l}");
        let pages = ext(&h, &server, "a1", "bump", 11, 0, "pages", &format!("pages-{l}")).await;
        assert_eq!(pages["output"]["seen"], "11,12,13,14,15,16,17,18", "{l}: {pages}");

        // The synchronous read operation path does not exist on the MySQL adapter: it refuses with a stable code instead of running
        // the extension (the Postgres test covers the read-path error classes).
        let read = call(&h, &server, "a1", "/operation", json!({"operation":"probe","input":{"mode":"reject"}})).await;
        assert_eq!(read["code"], "WIRE.ADAPTER_UNSUPPORTED", "{l}: {read}");

        // Durable job: same grant and policy, each effect committed once and kept whatever happens after it.
        let run = h.enqueue_id(&server, "a1", "bumpJob", json!({"id":11,"amount":42,"version":1,"mode":"ok"}), &format!("job-ok-{l}")).await;
        let status = h.settled(&server, "a1", &run, 30).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{l}: {status}");
        assert_eq!(total(&h, &tally, 11).await, (42, 2), "{l}");
        let denied = h.enqueue(&server, "a3", "bumpJob", json!({"id":31,"amount":1,"version":0,"mode":"ok"}), &format!("deny-{l}")).await;
        assert_eq!(denied["code"], "WIRE.ACCESS_DENIED", "{l}: {denied}");
        let stranger =
            h.enqueue_id(&server, "a2", "bumpJob", json!({"id":12,"amount":3,"version":0,"mode":"ok"}), &format!("job-stranger-{l}")).await;
        let status = h.settled(&server, "a2", &stranger, 30).await;
        assert_eq!(status["run"]["state"], "FAILED", "{l}: {status}");
        assert_eq!(total(&h, &tally, 12).await, (0, 0), "{l}: a2's job changed a1's row");
        for (id, mode, code, attempts) in [
            (13, "throw", "WIRE.EXTENSION_ERROR", 1),
            (14, "reject", "WIRE.EXTENSION_REJECTED", 1),
            (16, "exit", "WIRE.WORKER_FAILED", 3),
            // A reason outside the limits of `ctx.reject` is an extension defect: it never becomes a business reason.
            (18, "reject_bad", "WIRE.EXTENSION_ERROR", 1),
        ] {
            let run = h.enqueue_id(&server, "a1", "bumpJob", json!({"id":id,"amount":5,"version":0,"mode":mode}), &format!("job-{mode}-{l}")).await;
            let status = h.settled(&server, "a1", &run, 60).await;
            assert_eq!(status["run"]["state"], "FAILED", "{l} {mode}: {status}");
            assert_eq!(status["run"]["error"], code, "{l} {mode}: {status}");
            assert_eq!(status["run"]["attempt"], attempts, "{l} {mode}: {status}");
            assert!(!status.to_string().contains(MARKER), "{l} {mode}: {status}");
            // The caller reads the business reason of a rejection, and only of a rejection (EXEC-08 residual).
            if mode == "reject" {
                assert_eq!(status["run"]["rejection"], json!({"appCode":"NOT_ALLOWED","message":"business rule refused"}), "{l} {mode}: {status}");
            } else {
                assert!(status["run"].get("rejection").is_none(), "{l} {mode}: no reason without a rejection: {status}");
            }
            assert_eq!(total(&h, &tally, id).await, (5, 1), "{l} {mode}: the committed effect stays, exactly once");
            let receipts = h.count(&format!("SELECT COUNT(*) FROM {} WHERE run_id='{run}' AND state='SUCCEEDED'", h.meta_table("aip_effects"))).await;
            assert_eq!(receipts, 1, "{l} {mode}");
        }
        drop(server);
    }
}
