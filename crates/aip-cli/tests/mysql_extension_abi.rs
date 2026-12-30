#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! EXEC-01 on MySQL 8.4: the MySQL twin of `spike-v6-transport/tests/extension_abi.rs`, through the real `aip service serve` binary
//! with real Node and Python workers. A module without the ABI declaration (written before it existed) and one declaring ABI 1 run
//! and report `ctx.abi == 1`; one that needs a newer major or declares a malformed value is refused before its code runs, on a
//! transactional write extension and on a durable job, with one fixed code, nothing written, no retry, and no module name or
//! declared value in any public body. Node and Python must agree on every variant and path. The synchronous read operation path
//! does not exist on the MySQL adapter (`WIRE.ADAPTER_UNSUPPORTED`, covered by `mysql_exec_contracts`), so it has no MySQL twin.
//!
//! Run with `-- --ignored --test-threads=1` against a run-owned MySQL 8.4 (`AIP_TEST_MYSQL_URL`).
mod mysql_worker_harness;

use mysql_worker_harness::{Harness, Spec, post};
use serde_json::{Value, json};

/// (module name, declaration value as source text, supported by this server).
const VARIANTS: [(&str, Option<&str>, bool); 4] =
    [("legacy", None, true), ("one", Some("1"), true), ("future", Some("2"), false), ("malformed", Some("\"1\""), false)];

const SOURCE_SQL: &str = "CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB;
CREATE TABLE item (
  id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY, owner_id BIGINT NOT NULL, qty BIGINT NOT NULL DEFAULT 0,
  CONSTRAINT fk_item_owner FOREIGN KEY (owner_id) REFERENCES member (id)
) ENGINE=InnoDB;
INSERT INTO member (id) VALUES (1);
";

fn definition() -> String {
    let mut text = String::from(
        "resource Member { fields { id: Id } }\nactor Member\nresource Item {\n  fields { id: Id; owner: Member; qty: Int(0..1000) }\n  rows read when owner = actor\n  \
         expose read { select id, qty; filter id.eq; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }\n  \
         transition set { allow owner = actor; from true; patch qty }\n  expose apply set { target id; bulk maxRows 1 }\n",
    );
    for (name, _, _) in VARIANTS {
        text += &format!(
            "  extension write abiWrite_{name} {{ input {{ id: Item.Id }} output {{ name: Text(1..20); abi: Int }} access Item.set effect db deadline 3s implementation \"abi_{name}.write\" }}\n"
        );
    }
    text += "}\n";
    for (name, _, _) in VARIANTS {
        text += &format!(
            "operation job abiJob_{name} {{ input {{ id: Item.Id }} output {{ name: Text(1..20); abi: Int }} allow actor != null access Item.set effect managed deadline 10s implementation \"abi_{name}.job\" }}\n"
        );
    }
    text
}

fn module(node: bool, name: &str, declared: Option<&str>) -> String {
    if node {
        format!(
            "{}export async function write(input, ctx) {{ await ctx.data.apply(\"Item\", \"set\", [input.id], \"w-{name}\", {{ qty: 5 }}); return {{ name: \"{name}\", abi: ctx.abi }}; }}\n\
             export async function job(input, ctx) {{ await ctx.data.apply(\"Item\", \"set\", [input.id], \"j-{name}\", {{ qty: 6 }}); return {{ name: \"{name}\", abi: ctx.abi }}; }}\n",
            declared.map(|v| format!("export const aipAbi = {v};\n")).unwrap_or_default()
        )
    } else {
        format!(
            "{}async def write(input, ctx):\n    await ctx.data.apply(\"Item\", \"set\", [input[\"id\"]], \"w-{name}\", {{\"qty\": 5}})\n    return {{\"name\": \"{name}\", \"abi\": ctx.abi}}\n\n\
             async def job(input, ctx):\n    await ctx.data.apply(\"Item\", \"set\", [input[\"id\"]], \"j-{name}\", {{\"qty\": 6}})\n    return {{\"name\": \"{name}\", \"abi\": ctx.abi}}\n",
            declared.map(|v| format!("AIP_ABI = {v}\n")).unwrap_or_default()
        )
    }
}

fn extensions() -> Vec<(&'static str, String)> {
    let mut files = vec![];
    for (name, declared, _) in VARIANTS {
        let (mjs, py): (&'static str, &'static str) = match name {
            "legacy" => ("abi_legacy.mjs", "abi_legacy.py"),
            "one" => ("abi_one.mjs", "abi_one.py"),
            "future" => ("abi_future.mjs", "abi_future.py"),
            _ => ("abi_malformed.mjs", "abi_malformed.py"),
        };
        files.push((mjs, module(true, name, declared)));
        files.push((py, module(false, name, declared)));
    }
    files
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn the_abi_declaration_gates_write_and_job_extensions_identically_in_both_languages_on_mysql() {
    let h = Harness::new(Spec {
        tag: "abi",
        app: definition(),
        source_sql: SOURCE_SQL,
        mapping_tables: json!({
            "Member": {"table": "member", "columns": {"id": "id"}},
            "Item": {"table": "item", "columns": {"id": "id", "owner": "owner_id", "qty": "qty"}},
        }),
        extensions: extensions(),
        subjects: vec![("a1", 1)],
    })
    .await;
    let item = h.source_table("item");
    let qty = || async { h.count(&format!("SELECT qty FROM {item} WHERE id=11")).await };
    let mut seen: Vec<Value> = vec![];
    for language in ["node", "python"] {
        let l = language;
        let server = h.start(language, json!({})).await;
        let mut observed = serde_json::Map::new();
        for (name, _, supported) in VARIANTS {
            h.exec(&format!("DELETE FROM {item}")).await;
            h.exec(&format!("INSERT INTO {item}(id,owner_id,qty) VALUES(11,1,0)")).await;
            // Transactional write extension.
            let write = post(
                &server.address,
                "/apply",
                Some(&h.token("a1")),
                &server.fingerprint,
                &json!({"key":format!("abi-w-{l}-{name}"),"request":{"extension":format!("Item.abiWrite_{name}"),"input":{"id":11}}}),
            )
            .await;
            let after_write = qty().await;
            // Durable job.
            let run = h.enqueue_id(&server, "a1", &format!("abiJob_{name}"), json!({"id":11}), &format!("abi-j-{l}-{name}")).await;
            let job = h.settled(&server, "a1", &run, 60).await;
            let after_job = qty().await;
            let public = format!("{write}{job}");
            assert!(!public.contains(&format!("abi_{name}")) && !public.contains("aipAbi") && !public.contains("AIP_ABI"), "{l} {name}: {public}");
            let mut job_output = Value::Null;
            if supported {
                assert_eq!(write["output"], json!({"name":name,"abi":1}), "{l} {name}: {write}");
                assert_eq!(after_write, 5, "{l} {name}");
                assert_eq!(job["run"]["state"], "SUCCEEDED", "{l} {name}: {job}");
                assert_eq!(after_job, 6, "{l} {name}");
                job_output = h.result(&server, "a1", &run).await["output"].clone();
                assert_eq!(job_output, json!({"name":name,"abi":1}), "{l} {name}");
            } else {
                assert_eq!(write["ok"], false, "{l} {name}: {write}");
                assert_eq!(write["code"], "WIRE.EXTENSION_ABI_UNSUPPORTED", "{l} {name}: {write}");
                assert_eq!(write["retry"], "never", "{l} {name}: {write}");
                assert!(write["requestId"].is_string(), "{l} {name}: {write}");
                assert!(write.get("appCode").is_none() && write.get("cause").is_none(), "{l} {name}: {write}");
                assert_eq!(after_write, 0, "{l} {name}: a refused module wrote");
                assert_eq!(job["run"]["state"], "FAILED", "{l} {name}: {job}");
                assert_eq!(job["run"]["error"], "WIRE.EXTENSION_ABI_UNSUPPORTED", "{l} {name}: {job}");
                assert_eq!(job["run"]["attempt"], 1, "{l} {name}: a refused module must not be retried: {job}");
                assert!(job["run"].get("rejection").is_none(), "{l} {name}: a platform refusal is not a business rejection: {job}");
                assert_eq!(after_job, 0, "{l} {name}: a refused module wrote");
            }
            observed.insert(name.into(), json!({"write":[write["output"],write["code"]],"job":[job["run"]["state"],job["run"]["error"],job_output]}));
        }
        seen.push(Value::Object(observed));
        drop(server);
    }
    assert_eq!(seen[0], seen[1], "Node and Python must agree on every variant and path");
}
