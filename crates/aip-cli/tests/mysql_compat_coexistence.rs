#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! OPS-01 on MySQL 8.4: two real `aip service serve` processes (adjacent versions of one definition, each with its own meta schema)
//! and an operator manifest (`aip-operation-compatibility/2`, made by `aip service compat-plan`, the newer version authored as a
//! TypeScript embedded definition). A client that still carries the other version's contract fingerprint may read, apply, run a bundle,
//! run a write extension and enqueue a durable job only where the manifest lists it; everything else is `WIRE.COMPAT_UNSUPPORTED` before
//! anything runs. The MySQL twin of `product/tests/compat-coexistence.test.mjs`.
//!
//! Run with `-- --ignored --test-threads=1` against a run-owned MySQL 8.4 (`AIP_TEST_MYSQL_URL`).
mod mysql_worker_harness;

use mysql_worker_harness::{Harness, Server, Spec, post};
use serde_json::{Value, json};
use std::{path::Path, process::Command};

const OLD: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Item {
  fields { id: Id; owner: Member; qty: Int(0..1000000) }
  rows read when owner = actor
  expose read { select id, qty; filter id.eq; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
  transition set { allow owner = actor; from true; patch qty }
  expose apply set { target id; bulk maxRows 1 }
  expose create { allow owner = actor; fields owner, qty }
  extension write stamp { input { owner: Member.Id; qty: Int(0..1000) } output { id: Text(0..200) } access create.Item effect db deadline 8s implementation "c.stamp" }
}
operation job count { input { text: Text(1..1000) } output { length: Int } allow actor != null effect none deadline 10s implementation "c.count" }
"#;
const ADDED: &str = r#"operation job later { input { text: Text(1..1000) } output { length: Int } allow actor != null effect none deadline 10s implementation "c.count" }
"#;
const WORKER: &str = r#"
export function count(input) { return {length:[...input.text].length}; }
export async function stamp(input, ctx) { const id = await ctx.data.create("Item", { owner: input.owner, qty: input.qty }); return { id: String(id) }; }
"#;
const SOURCE_SQL: &str = "CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB;
CREATE TABLE item (
  id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY, owner_id BIGINT NOT NULL, qty BIGINT NOT NULL DEFAULT 0,
  CONSTRAINT fk_item_owner FOREIGN KEY (owner_id) REFERENCES member (id)
) ENGINE=InnoDB;
INSERT INTO member (id) VALUES (1),(2);
INSERT INTO item (id, owner_id, qty) VALUES (11, 1, 0),(12, 1, 0),(13, 2, 0);
";

async fn harness(tag: &'static str, app: String) -> Harness {
    Harness::new(Spec {
        tag,
        app,
        source_sql: SOURCE_SQL,
        mapping_tables: json!({
            "Member": {"table": "member", "columns": {"id": "id"}},
            "Item": {"table": "item", "columns": {"id": "id", "owner": "owner_id", "qty": "qty"}}
        }),
        extensions: vec![("c.mjs", WORKER.to_string())],
        subjects: vec![("owner", 1), ("guest", 2)],
    })
    .await
}

fn plan(old: &Path, new: &Path, out: &Path, args: &[&str]) -> Result<Value, Value> {
    let output = Command::new(env!("CARGO_BIN_EXE_aip"))
        .args(["service", "compat-plan", "--old"])
        .arg(old)
        .arg("--new")
        .arg(new)
        .args(["--wire", "safe", "--out"])
        .arg(out)
        .args(args)
        .output()
        .expect("run compat-plan");
    if output.status.success() {
        Ok(serde_json::from_slice(&output.stdout).unwrap())
    } else {
        Err(serde_json::from_slice(&output.stderr).unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&output.stderr)})))
    }
}

async fn marker_digest(h: &Harness) -> String {
    h.strings(&format!("SELECT facts_digest FROM {} WHERE singleton = 1", h.meta_table("aip_migrate_meta"))).await.remove(0)
}

struct Peer<'a> {
    harness: &'a Harness,
    server: &'a Server,
    /// The contract fingerprint of the OTHER version: what this caller still sends.
    client_fingerprint: &'a str,
}

impl Peer<'_> {
    async fn call(&self, subject: &str, path: &str, body: Value) -> Value {
        post(&self.server.address, path, Some(&self.harness.token(subject)), self.client_fingerprint, &body).await
    }
    async fn own(&self, subject: &str, path: &str, body: Value) -> Value {
        post(&self.server.address, path, Some(&self.harness.token(subject)), &self.server.fingerprint, &body).await
    }
}

fn code(reply: &Value) -> &str {
    reply["code"].as_str().unwrap_or("")
}

async fn items(h: &Harness) -> i64 {
    h.count(&format!("SELECT COUNT(*) FROM {}", h.source_table("item"))).await
}

async fn qty(h: &Harness, id: i64) -> i64 {
    h.count(&format!("SELECT qty FROM {} WHERE id = {id}", h.source_table("item"))).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and a Node worker under the platform sandbox"]
async fn adjacent_versions_answer_writes_and_jobs_on_mysql_only_as_listed() {
    let new_app = format!("{OLD}{ADDED}");
    let old = harness("compat_old", OLD.to_string()).await;
    let new = harness("compat_new", new_app.clone()).await;

    // The older version as a Code DSL file, the newer one as a TypeScript embedded definition: the form does not matter.
    let dir = old.dir.path();
    std::fs::write(dir.join("old.aip"), OLD).unwrap();
    std::fs::write(dir.join("new.e.ts"), format!("import {{ aip }} from \"@aip/define\"\n\nexport default aip`\n{new_app}\n`")).unwrap();
    let manifest = dir.join("compat.json");
    let approved = [
        "--allow-resource-read",
        "Item",
        "--allow-write",
        "Item.set",
        "--allow-write",
        "Item.$create",
        "--allow-write-extension",
        "Item.stamp",
        "--allow-job",
        "count",
    ];
    let planned = plan(&dir.join("old.aip"), &dir.join("new.e.ts"), &manifest, &approved).expect("compat-plan");
    assert_eq!(planned["manifestVersion"], "aip-operation-compatibility/2", "{planned}");
    // A scope that disagrees with what MySQL serves is a startup refusal, not a silent no-op: this deployment has worker writes and jobs.
    let narrow = dir.join("narrow.json");
    std::fs::write(
        dir.join("new-read.aip"),
        format!("{OLD}operation read added {{ input {{ text: Text(1..10) }} output {{ length: Int }} allow actor != null effect none deadline 2s implementation \"c.count\" }}\n"),
    )
    .unwrap();
    plan(&dir.join("old.aip"), &dir.join("new-read.aip"), &narrow, &["--allow-job", "count", "--scope", "extensions"]).expect("plan narrow");
    let config = |path: &Path| json!({"compatibility": {"manifest": path}});
    let refusal = new.start_refused("node", config(&narrow)).await;
    assert!(refusal.contains("COMPAT_CONFIG") && refusal.contains("InvalidScope"), "{refusal}");
    // A manifest of another pair never starts the service either.
    let other = dir.join("other.json");
    std::fs::write(dir.join("old2.aip"), format!("{OLD}{}", ADDED.replace("later", "sooner"))).unwrap();
    plan(&dir.join("old.aip"), &dir.join("old2.aip"), &other, &approved).expect("plan other");
    assert!(new.start_refused("node", config(&other)).await.contains("COMPAT_CONFIG"));

    let old_server = old.start("node", config(&manifest)).await;
    let new_server = new.start("node", config(&manifest)).await;
    let new_second = new.start("node", config(&manifest)).await;
    assert_ne!(old_server.fingerprint, new_server.fingerprint);
    assert_eq!(new_server.fingerprint, new_second.fingerprint);

    for (label, harness, server, client_fingerprint) in [
        ("old client, new service", &new, &new_server, &old_server.fingerprint),
        ("new client, old service", &old, &old_server, &new_server.fingerprint),
    ] {
        let peer = Peer { harness, server, client_fingerprint };
        let digest = marker_digest(harness).await;
        let echoed = |reply: &Value| {
            assert_eq!(reply["contractFingerprint"], json!(client_fingerprint), "{label}: {reply}");
            assert_eq!(
                reply["compatibility"],
                json!({"version": "aip-operation-compatibility/2", "serverFingerprint": server.fingerprint, "serverFactsDigest": digest}),
                "{label}"
            );
        };

        let found = peer.call("owner", "/capabilities", json!({"compatibility": "aip-operation-compatibility/2"})).await;
        assert_eq!(found["ok"], true, "{label}: {found}");
        assert_eq!(found["resourceReads"], json!(["Item"]));
        assert_eq!(found["writes"], json!(["Item.$create", "Item.set", "Item.stamp"]));
        assert_eq!(found["jobs"], json!(["count"]));
        echoed(&found);

        let rows = peer.call("owner", "/read", json!({"query": {"read": "Item", "select": ["id", "qty"]}})).await;
        assert_eq!(rows["ok"], true, "{label}: {rows}");
        assert_eq!(rows["rows"].as_array().unwrap().len(), 2, "the server's own row policy applies: the owner sees two items");
        echoed(&rows);

        let tag = label.replace([' ', ','], "-");
        let set = json!({"apply": "Item.set", "target": {"ids": [11]}, "values": {"qty": 7}});
        let applied = peer.call("owner", "/apply", json!({"key": format!("set-{tag}"), "request": set})).await;
        assert_eq!(applied["ok"], true, "{label}: {applied}");
        echoed(&applied);
        assert_eq!(qty(harness, 11).await, 7);
        let replay = peer.call("owner", "/apply", json!({"key": format!("set-{tag}"), "request": set})).await;
        assert_eq!(replay["replayed"], true, "{label}: {replay}");
        let own = peer.own("owner", "/apply", json!({"key": format!("set-{tag}"), "request": set})).await;
        assert_eq!(own["replayed"], true, "{label}: the server's own client sees the compat write as completed: {own}");
        let status = peer.call("owner", "/status", json!({"key": format!("set-{tag}"), "request": set})).await;
        assert_eq!(status["ok"], true, "{label}: {status}");
        let different = peer
            .call(
                "owner",
                "/apply",
                json!({"key": format!("set-{tag}"), "request": {"apply": "Item.set", "target": {"ids": [11]}, "values": {"qty": 8}}}),
            )
            .await;
        assert_eq!(code(&different), "WIRE.IDEMPOTENCY_MISMATCH", "{label}: {different}");
        assert_eq!(qty(harness, 11).await, 7);

        // A bundle whose every step is listed.
        let before = items(harness).await;
        let bundle = peer
            .call(
                "owner",
                "/apply",
                json!({"key": format!("bundle-{tag}"), "request": {"atomic": [
                    {"create": "Item", "values": {"owner": 1, "qty": 3}},
                    {"apply": "Item.set", "target": {"ids": [12]}, "values": {"qty": 9}}]}}),
            )
            .await;
        assert_eq!(bundle["ok"], true, "{label}: {bundle}");
        assert_eq!(items(harness).await, before + 1);
        assert_eq!(qty(harness, 12).await, 9);

        // The write extension, run by this server's worker.
        let stamped = peer
            .call("owner", "/apply", json!({"key": format!("stamp-{tag}"), "request": {"extension": "Item.stamp", "input": {"owner": 1, "qty": 5}}}))
            .await;
        assert_eq!(stamped["ok"], true, "{label}: {stamped}");
        echoed(&stamped);
        assert_eq!(items(harness).await, before + 2);
        let again = peer
            .call("owner", "/apply", json!({"key": format!("stamp-{tag}"), "request": {"extension": "Item.stamp", "input": {"owner": 1, "qty": 5}}}))
            .await;
        assert_eq!(again["replayed"], true, "{label}: {again}");
        assert_eq!(items(harness).await, before + 2, "a replayed write extension is not run again");

        // The server's own policy decides every listed call.
        let guest = peer
            .call(
                "guest",
                "/apply",
                json!({"key": format!("guest-{tag}"), "request": {"apply": "Item.set", "target": {"ids": [11]}, "values": {"qty": 99}}}),
            )
            .await;
        let guest_own = peer
            .own(
                "guest",
                "/apply",
                json!({"key": format!("guest-own-{tag}"), "request": {"apply": "Item.set", "target": {"ids": [11]}, "values": {"qty": 99}}}),
            )
            .await;
        assert_eq!(guest["ok"], false);
        assert_eq!(code(&guest), code(&guest_own), "{label}: the same refusal as the server's own client");
        assert_eq!(qty(harness, 11).await, 7);

        // Durable job: enqueue by key, status, result; the same key is the same run.
        let queued = peer
            .call("owner", "/jobs/enqueue", json!({"operation": "count", "input": {"text": "hello"}, "key": format!("job-{tag}"), "delayMs": 0}))
            .await;
        assert_eq!(queued["ok"], true, "{label}: {queued}");
        echoed(&queued);
        let id = queued["run"]["id"].as_str().unwrap().to_string();
        let mut state = Value::Null;
        for _ in 0..150 {
            state = peer.call("owner", "/jobs/status", json!({"id": id})).await;
            if !["QUEUED", "RUNNING"].contains(&state["run"]["state"].as_str().unwrap_or("")) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert_eq!(state["run"]["state"], "SUCCEEDED", "{label}: {state}");
        echoed(&state);
        let result = peer.call("owner", "/jobs/result", json!({"id": id})).await;
        assert_eq!(result["ok"], true, "{label}: {result}");
        let same = peer
            .call("owner", "/jobs/enqueue", json!({"operation": "count", "input": {"text": "hello"}, "key": format!("job-{tag}"), "delayMs": 0}))
            .await;
        assert_eq!(same["run"]["id"], json!(id), "{label}: the same key is the same run");
        let runs = harness.count(&format!("SELECT COUNT(*) FROM {} WHERE idempotency_key = 'job-{tag}'", harness.meta_table("aip_jobs"))).await;
        assert_eq!(runs, 1);

        // Everything not listed is refused with the typed code before anything runs.
        let rows_before = items(harness).await;
        for (path, body) in [
            ("/read", json!({"query": {"read": "Member", "select": ["id"]}})),
            ("/apply", json!({"key": format!("u1-{tag}"), "request": {"upsert": "Item", "values": {"owner": 1, "qty": 1}}})),
            (
                "/apply",
                json!({"key": format!("u2-{tag}"), "request": {"atomic": [
                {"apply": "Item.set", "target": {"ids": [11]}, "values": {"qty": 1}}, {"compose": "Item", "values": {}}]}}),
            ),
            ("/apply", json!({"key": format!("u3-{tag}"), "request": {"extension": "Item.other", "input": {}}})),
            ("/jobs/enqueue", json!({"operation": "later", "input": {"text": "x"}, "key": format!("u4-{tag}"), "delayMs": 0})),
            ("/extension", json!({"extension": "Item.x", "input": {}})),
            ("/events/read", json!({})),
        ] {
            let refused = peer.call("owner", path, body.clone()).await;
            assert_eq!((refused["ok"].clone(), code(&refused)), (json!(false), "WIRE.COMPAT_UNSUPPORTED"), "{label} {path} {body}: {refused}");
        }
        assert_eq!(items(harness).await, rows_before, "a refused call changes nothing");
        assert_eq!(qty(harness, 11).await, 7);
        let refused_runs =
            harness.count(&format!("SELECT COUNT(*) FROM {} WHERE idempotency_key LIKE 'u%-{tag}'", harness.meta_table("aip_jobs"))).await;
        assert_eq!(refused_runs, 0, "a refused enqueue created no run");

        // Authentication first, unapproved pins unchanged, delegation never a compat call.
        let anonymous = post(&server.address, "/apply", None, client_fingerprint, &json!({"key": "k", "request": set})).await;
        assert_ne!(code(&anonymous), "WIRE.COMPAT_UNSUPPORTED", "{label}: an unauthenticated caller learns nothing about the manifest");
        assert_eq!(anonymous["ok"], false);
        let stranger = post(&server.address, "/apply", Some(&harness.token("owner")), &"a".repeat(64), &json!({"key": "k", "request": set})).await;
        assert_eq!(code(&stranger), "WIRE.CONTRACT_MISMATCH", "{label}: {stranger}");
        let missing = post(&server.address, "/apply", Some(&harness.token("owner")), "", &json!({"key": "k", "request": set})).await;
        assert_eq!(code(&missing), "WIRE.CONTRACT_REQUIRED", "{label}: {missing}");
    }

    // A second instance of the newer version shares the journal: the key the first instance completed is a replay there.
    let peer = Peer { harness: &new, server: &new_second, client_fingerprint: &old_server.fingerprint };
    let set = json!({"apply": "Item.set", "target": {"ids": [11]}, "values": {"qty": 7}});
    let replay = peer.call("owner", "/apply", json!({"key": "set-old-client--new-service", "request": set})).await;
    assert_eq!(replay["replayed"], true, "{replay}");
}

/// A deployment without a worker runtime serves the same contract fingerprint as one with workers: the one `aip service gen` writes
/// into an SDK and the `listening` event announces. The operator manifest of OPS-01 must be pinned to that same fingerprint. It was
/// pinned to the narrowest surface the MySQL configuration allowed (`apply` without workers), so a manifest planned like every other
/// (`--scope all-extensions`, the default) was refused at start and one planned for `apply` never matched a client carrying the
/// announced fingerprint.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL)"]
async fn compat_without_workers_is_pinned_to_the_fingerprint_clients_carry() {
    const LEAN: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Item {
  fields { id: Id; owner: Member; qty: Int(0..1000000) }
  rows read when owner = actor
  expose read { select id, qty; filter id.eq; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
"#;
    let new_app = format!("{LEAN}{ADDED}");
    let old = harness("compat_lean_old", LEAN.to_string()).await;
    let new = harness("compat_lean_new", new_app.clone()).await;
    let dir = old.dir.path();
    std::fs::write(dir.join("old.aip"), LEAN).unwrap();
    std::fs::write(dir.join("new.aip"), &new_app).unwrap();
    let manifest = dir.join("compat.json");
    // The default scope, as every PostgreSQL deployment plans it.
    plan(&dir.join("old.aip"), &dir.join("new.aip"), &manifest, &["--allow-resource-read", "Item"]).expect("compat-plan");

    let config = json!({"workers": null, "compatibility": {"manifest": manifest}});
    let old_server = old.start("node", config.clone()).await;
    let new_server = new.start("node", config).await;
    assert_ne!(old_server.fingerprint, new_server.fingerprint);

    for (label, harness, server, client_fingerprint) in [
        ("old client, new service", &new, &new_server, &old_server.fingerprint),
        ("new client, old service", &old, &old_server, &new_server.fingerprint),
    ] {
        let peer = Peer { harness, server, client_fingerprint };
        let rows = peer.call("owner", "/read", json!({"query": {"read": "Item", "select": ["id", "qty"]}})).await;
        assert_eq!(rows["ok"], true, "{label}: {rows}");
        assert_eq!(rows["rows"].as_array().unwrap().len(), 2, "{label}: the server's own row policy applies");
        let refused = peer.call("owner", "/read", json!({"query": {"read": "Member", "select": ["id"]}})).await;
        assert_eq!(code(&refused), "WIRE.COMPAT_UNSUPPORTED", "{label}: {refused}");
    }
}
