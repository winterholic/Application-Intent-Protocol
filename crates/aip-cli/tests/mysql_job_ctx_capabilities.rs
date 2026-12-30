#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! EXEC-03 / EXEC-06 on MySQL 8.4: a durable job reaches data only through its declared grants and the caller's policies, and
//! the one named rule `working` decides read rows, the public transition, the standalone aggregate, a synchronous operation
//! and the job alike. This is the MySQL twin of `spike-v6-transport/tests/job_ctx_capabilities.rs` and runs the same
//! definition (`tests/fixtures/job-ctx.aip`) and the same worker files, through the real `aip service serve` binary with real
//! Node and Python workers (see `mysql_worker_harness`).
//!
//! Run with `-- --ignored --test-threads=1` against a run-owned MySQL 8.4 (`AIP_TEST_MYSQL_URL`).
mod mysql_worker_harness;

use mysql_worker_harness::{Harness, Server, Spec, post};
use serde_json::{Value, json};

const APP: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/job-ctx.aip");
const TICKET_MJS: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/job-ctx/ticket.mjs");
const TICKET_PY: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/job-ctx/ticket.py");
const SOURCE_SQL: &str = "CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY, suspended TINYINT(1) NOT NULL DEFAULT 0) ENGINE=InnoDB;
CREATE TABLE ticket (
  id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY, owner_id BIGINT NOT NULL, seq BIGINT NOT NULL,
  title VARCHAR(20) NOT NULL, note VARCHAR(20) NOT NULL, closed TINYINT(1) NOT NULL DEFAULT 0,
  CONSTRAINT fk_ticket_owner FOREIGN KEY (owner_id) REFERENCES member (id)
) ENGINE=InnoDB;
CREATE TABLE secret (
  id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY, owner_id BIGINT NOT NULL, body VARCHAR(20) NOT NULL,
  CONSTRAINT fk_secret_owner FOREIGN KEY (owner_id) REFERENCES member (id)
) ENGINE=InnoDB;
INSERT INTO member (id, suspended) VALUES (1, 0), (2, 1), (3, 0);
";

fn code(response: &Value) -> String {
    response["code"].as_str().unwrap_or("ok").to_string()
}

async fn settle(h: &Harness, server: &Server, subject: &str, id: &str) -> Value {
    h.settled(server, subject, id, 30).await
}

async fn call(h: &Harness, server: &Server, subject: &str, path: &str, body: Value) -> Value {
    post(&server.address, path, Some(&h.token(subject)), &server.fingerprint, &body).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn job_ctx_data_obeys_grants_budgets_and_the_shared_named_rule() {
    // The rule body exists once; every guarded path refers to it by name.
    assert_eq!(APP.matches("not m.suspended").count(), 1);
    assert!(!APP.contains("actor.suspended"));
    let h = Harness::new(Spec {
        tag: "ctx",
        app: APP.to_string(),
        source_sql: SOURCE_SQL,
        mapping_tables: json!({
            "Member": {"table": "member", "columns": {"id": "id", "suspended": "suspended"}},
            "Ticket": {"table": "ticket", "columns": {"id": "id", "owner": "owner_id", "seq": "seq", "title": "title", "note": "note", "closed": "closed"}},
            "Secret": {"table": "secret", "columns": {"id": "id", "owner": "owner_id", "body": "body"}},
        }),
        extensions: vec![("ticket.mjs", TICKET_MJS.to_string()), ("ticket.py", TICKET_PY.to_string())],
        subjects: vec![("a1", 1), ("a2", 2), ("a3", 3)],
    })
    .await;
    let ticket = h.source_table("ticket");
    let member = h.source_table("member");
    for language in ["node", "python"] {
        let label = language;
        h.exec(&format!("DELETE FROM {ticket}")).await;
        h.exec(&format!("DELETE FROM {}", h.source_table("secret"))).await;
        h.exec(&format!("UPDATE {member} SET suspended=(id=2)")).await;
        h.exec(&format!(
            "INSERT INTO {ticket}(id,owner_id,seq,title,note,closed) VALUES
               (101,1,5,'t101','n',0),(102,1,1,'t102','n',0),(103,1,3,'t103','n',0),(104,1,4,'t104','n',0),
               (105,1,2,'t105','n',0),(106,1,900,'t106','n',0),(201,3,0,'t201','n',0),(301,2,1,'t301','n',0),(302,2,7,'t302','n',0)"
        ))
        .await;
        h.exec(&format!("INSERT INTO {}(id,owner_id,body) VALUES(1,1,'mine'),(2,3,'theirs')", h.source_table("secret"))).await;
        let server = h.start(language, json!({})).await;

        // The working actor's job: pages by offset and by keyset see only the actor's own rows in the declared order, the aggregate
        // applies the same rule, one transition commits, and every refusal below carries a stable code.
        let id = h.enqueue_id(&server, "a1", "sweep", json!({"upTo":5}), &format!("sweep-{label}")).await;
        let status = settle(&h, &server, "a1", &id).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{language}: {status}");
        let result = h.result(&server, "a1", &id).await;
        let output = &result["output"];
        assert_eq!(output["offsetIds"], "102,105,103,104,101", "{language}: {result}");
        assert_eq!(output["cursorIds"], "102,105,103,104,101", "{language}: {result}");
        assert_eq!(output["total"], 915, "{language}: {result}");
        assert_eq!(output["closed"], 1, "{language}: {result}");
        // Business refusals inside the run are catchable and carry stable codes; the field policy and the declared budget bind jobs too.
        assert_eq!(output["hidden"], "WIRE.FIELD_NOT_EXPOSED", "{language}: {result}");
        assert_eq!(output["overBudget"], "WIRE.ROWS_EXCEEDED", "{language}: {result}");
        let closed = h.strings(&format!("SELECT id FROM {ticket} WHERE closed ORDER BY id")).await;
        assert_eq!(closed, vec!["102"], "{language}: only the granted transition on the caller's own visible row committed");
        let receipts = h.count(&format!("SELECT COUNT(*) FROM {} WHERE run_id='{id}' AND state='SUCCEEDED'", h.meta_table("aip_effects"))).await;
        assert_eq!(receipts, 1, "{language}: reads leave no journal entry; the one transition leaves one");

        // Host-owned capability failures end the whole run before any SQL, whatever the extension catches, and leave no effect.
        for (operation, input, expected) in [
            ("peek", json!({"which":"secret"}), "WIRE.ACCESS_NOT_DECLARED"),
            ("peek", json!({"which":"aggregate"}), "WIRE.BAD_VALUE"),
            ("unkeyed", json!({"id":103}), "WIRE.BAD_VALUE"),
        ] {
            let key = format!("{operation}-{}-{label}", input.to_string().len());
            let run = h.enqueue_id(&server, "a1", operation, input, &key).await;
            let status = settle(&h, &server, "a1", &run).await;
            assert_eq!(status["run"]["state"], "FAILED", "{language} {operation}: {status}");
            assert_eq!(status["run"]["error"], expected, "{language} {operation}: {status}");
            assert!(status["run"]["output"].is_null(), "{language} {operation}: {status}");
            let effects = h.count(&format!("SELECT COUNT(*) FROM {} WHERE run_id='{run}'", h.meta_table("aip_effects"))).await;
            assert_eq!(effects, 0, "{language} {operation}: no effect before the refusal");
        }
        let still_open = h.count(&format!("SELECT COUNT(*) FROM {ticket} WHERE closed")).await;
        assert_eq!(still_open, 1, "{language}: a refused run closed nothing");

        // A declared `check` guards the transition identically for a direct /apply and for the job's ctx.data.apply: the same refusal
        // code, nothing written, and the job (which may catch it) still succeeds. A legal value goes through both paths.
        let direct = call(
            &h,
            &server,
            "a1",
            "/apply",
            json!({"key":format!("rename-direct-{label}"),"request":{"apply":"Ticket.rename","target":{"ids":[103]},"values":{"title":"blocked"}}}),
        )
        .await;
        let refusal = direct["code"].as_str().unwrap_or_else(|| panic!("{language}: the check did not refuse a direct apply: {direct}")).to_string();
        let title = |id: i64| {
            let (h, ticket) = (&h, &ticket);
            async move { h.strings(&format!("SELECT title FROM {ticket} WHERE id={id}")).await.remove(0) }
        };
        assert_eq!(title(103).await, "t103", "{language}: the refused direct apply wrote nothing");
        for (suffix, new_title, expected) in [("blocked", "blocked", refusal.as_str()), ("legal", "renamed", "none")] {
            let run = h
                .enqueue_id(
                    &server,
                    "a1",
                    "renameTicket",
                    json!({"id":103,"title":new_title,"key":format!("rename-{suffix}")}),
                    &format!("rename-job-{suffix}-{label}"),
                )
                .await;
            let status = settle(&h, &server, "a1", &run).await;
            assert_eq!(status["run"]["state"], "SUCCEEDED", "{language} {suffix}: {status}");
            let result = h.result(&server, "a1", &run).await;
            assert_eq!(result["output"]["outcome"], expected, "{language} {suffix}: {result}");
            assert_eq!(title(103).await, if suffix == "legal" { "renamed" } else { "t103" }, "{language} {suffix}");
        }
        let direct_legal = call(
            &h,
            &server,
            "a1",
            "/apply",
            json!({"key":format!("rename-direct-legal-{label}"),"request":{"apply":"Ticket.rename","target":{"ids":[104]},"values":{"title":"renamed"}}}),
        )
        .await;
        assert_eq!(direct_legal["changed"], json!([104]), "{language}: {direct_legal}");

        // One named rule, four paths on MySQL. A suspended actor is refused everywhere (the row policy hides the data, the allow-based
        // paths deny) and the same database flip admits it on every path at once. The fifth PostgreSQL path, the synchronous
        // `operation read` over `/operation`, is not implemented by the relational adapters: it is refused by name for every actor,
        // before the rule could matter (`relational.rs` answers `WIRE.ADAPTER_UNSUPPORTED`), and never answers from a substitute.
        for (round, suspended) in [true, false, true].into_iter().enumerate() {
            h.exec(&format!("UPDATE {member} SET suspended={} WHERE id=2", u8::from(suspended))).await;
            h.exec(&format!("UPDATE {ticket} SET closed=0 WHERE owner_id=2")).await;
            let state = format!("{language} suspended={suspended}");
            let read = call(&h, &server, "a2", "/read", json!({"query":{"read":"Ticket","select":["id","seq"]}})).await;
            let aggregate = call(&h, &server, "a2", "/read", json!({"query":{"aggregate":"Ticket.openSeq","input":{}}})).await;
            let measure = call(&h, &server, "a2", "/operation", json!({"operation":"measure","input":{"text":"가😀A"}})).await;
            let queued = h.enqueue(&server, "a2", "sweep", json!({"upTo":5}), &format!("sweep2-{label}-{round}")).await;
            let mut job_output = Value::Null;
            if queued["ok"] == true {
                let run = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{state}: {queued}")).to_string();
                let status = settle(&h, &server, "a2", &run).await;
                assert_eq!(status["run"]["state"], "SUCCEEDED", "{state}: {status}");
                job_output = h.result(&server, "a2", &run).await["output"].clone();
            }
            let apply = call(
                &h,
                &server,
                "a2",
                "/apply",
                json!({"key":format!("close-{label}-{round}"),"request":{"apply":"Ticket.close","target":{"ids":[302]}}}),
            )
            .await;
            assert_eq!(code(&measure), "WIRE.ADAPTER_UNSUPPORTED", "{state}: {measure}");
            assert!(measure.get("output").is_none(), "{state}: a refused /operation answered with output: {measure}");
            if suspended {
                assert_eq!(read["rows"], json!([]), "{state}: {read}");
                assert_eq!(code(&aggregate), "WIRE.ACCESS_DENIED", "{state}: {aggregate}");
                assert_eq!(code(&apply), "WIRE.MISSING_TARGET", "{state}: {apply}");
                assert_eq!(code(&queued), "WIRE.ACCESS_DENIED", "{state}: {queued}");
                let touched = h.count(&format!("SELECT COUNT(*) FROM {ticket} WHERE closed AND owner_id=2")).await;
                assert_eq!(touched, 0, "{state}: a refused path changed data");
            } else {
                assert_eq!(read["rows"], json!([{"id":301,"seq":1},{"id":302,"seq":7}]), "{state}: {read}");
                assert_eq!(aggregate["rows"], json!([8]), "{state}: {aggregate}");
                assert_eq!(job_output["offsetIds"], "301", "{state}: {job_output}");
                assert_eq!(job_output["total"], 8, "{state}: {job_output}");
                assert_eq!(job_output["closed"], 1, "{state}: {job_output}");
                assert_eq!(apply["changed"], json!([302]), "{state}: {apply}");
            }
        }
        server.crash().await;
    }
}
