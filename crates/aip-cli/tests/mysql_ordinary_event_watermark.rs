#![cfg(feature = "mysql")]
//! Ordinary durable inventory changes and their event watermark, over a service restart.
//! The public /events/read cursor is persisted independently of any consumer state.
mod mysql_worker_harness;

use mysql_worker_harness::{post, Harness, Spec};
use serde_json::{json, Value};
use std::time::Duration;

const APP: &str = r#"
resource Clerk { fields { id: Id } }
actor Clerk
resource Bin {
  fields { id: Id; clerk: Clerk; units: Int(0..1000) }
  rows read when clerk = actor
  expose read { select id, units; filter id.eq; budget { rows 4; depth 1; deadline 1s; cost 100 } }
  transition receive { input { quantity: Int(1..10) }; from true; allow clerk = actor; to units = units + input.quantity }
  expose apply receive { target id; bulk maxRows 1; internal }
}
operation job receiveLot {
  input { bin: Bin.Id; quantity: Int(1..10); lot: Text(1..40) }
  output { units: Int; cursor: Text }
  allow actor != null
  access read.Bin, Bin.receive, events.stock_moves
  effect managed
  deadline 10s
  implementation "warehouse.receiveLot"
}
"#;
const WORKER: &str = r#"
async def receiveLot(input, ctx):
    changed = await ctx.data.apply("Bin", "receive", [input["bin"]], "receive", input={"quantity": input["quantity"]})
    if len(changed["changed"]) != 1:
        raise Exception("expected one bin update")
    result = await ctx.data.read({"read": "Bin", "select": ["id", "units"],
                                  "filter": [{"field": "id", "op": "eq", "value": input["bin"]}]})
    units = result["rows"][0]["units"]
    event = await ctx.events.publish("stock_moves", "movement-" + input["lot"], {"lot": input["lot"], "units": units})
    return {"units": units, "cursor": event["cursor"]}
"#;
const SOURCE: &str = "
CREATE TABLE clerk (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB;
CREATE TABLE bin (
  id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY,
  clerk_id BIGINT NOT NULL,
  units BIGINT NOT NULL,
  CONSTRAINT fk_bin_clerk FOREIGN KEY (clerk_id) REFERENCES clerk(id)
) ENGINE=InnoDB;
INSERT INTO clerk(id) VALUES (1);
INSERT INTO bin(id,clerk_id,units) VALUES (31,1,20);
";

async fn page(h: &Harness, server: &mysql_worker_harness::Server, after: &str, limit: u64) -> Value {
    post(&server.address, "/events/read", Some(&h.token("clerk1")), &server.fingerprint, &json!({"stream":"stock_moves","after":after,"limit":limit}))
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: requires run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and a real Python worker sandbox"]
async fn ordinary_event_watermark_survives_restart_and_committed_request_replay() {
    let h = Harness::new(Spec {
        tag: "ordwatermark",
        app: APP.to_owned(),
        source_sql: SOURCE,
        mapping_tables: json!({
            "Clerk":{"table":"clerk","columns":{"id":"id"}},
            "Bin":{"table":"bin","columns":{"id":"id","clerk":"clerk_id","units":"units"}}
        }),
        extensions: vec![("warehouse.py", WORKER.to_owned())],
        subjects: vec![("clerk1", 1)],
    })
    .await;
    let server = h.start("python", json!({})).await;
    let table = h.source_table("bin");
    let mut inventory = 20;
    let mut expected = Vec::new();
    let mut runs = Vec::new();
    for (index, (lot, quantity)) in [("agate", 4), ("slate", 7)].into_iter().enumerate() {
        let input = json!({"bin":31,"quantity":quantity,"lot":lot});
        let id = h.enqueue_id(&server, "clerk1", "receiveLot", input.clone(), lot).await;
        let status = h.settled(&server, "clerk1", &id, 30).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{status}");
        inventory += quantity;
        let cursor = (index + 1).to_string();
        expected.push(json!({"lot":lot,"units":inventory}));
        assert_eq!(h.result(&server, "clerk1", &id).await["output"], json!({"units":inventory,"cursor":cursor}));
        runs.push((id, input, lot));
    }
    assert_eq!(h.count(&format!("SELECT units FROM {table} WHERE id=31")).await, inventory);
    assert_eq!(h.events("stock_moves").await, expected);
    let first = page(&h, &server, "0", 1).await;
    assert_eq!(first["ok"], true, "{first}");
    assert_eq!(first["events"].as_array().unwrap().len(), 1);
    assert_eq!(first["events"][0]["payload"], expected[0]);
    assert_eq!(first["cursor"], "1");
    let cursor = first["cursor"].as_str().unwrap().to_owned();

    // The consumer keeps only the persisted cursor across a normal service restart.
    let (exit, _) = server.terminate(Duration::from_secs(20)).await;
    assert!(exit.success(), "{exit}");
    let server = h.start("python", json!({})).await;
    let second = page(&h, &server, &cursor, 1).await;
    assert_eq!(second["ok"], true, "{second}");
    assert_eq!(second["events"].as_array().unwrap().len(), 1);
    assert_eq!(second["events"][0]["payload"], expected[1]);
    assert_eq!(second["cursor"], "2");

    let (initial_id, input, lot) = &runs[0];
    let replay = h.enqueue_id(&server, "clerk1", "receiveLot", input.clone(), lot).await;
    assert_eq!(&replay, initial_id);
    assert_eq!(h.count(&format!("SELECT units FROM {table} WHERE id=31")).await, inventory);
    assert_eq!(h.events("stock_moves").await, expected);

    let id = h.enqueue_id(&server, "clerk1", "receiveLot", json!({"bin":31,"quantity":2,"lot":"mica"}), "mica").await;
    let status = h.settled(&server, "clerk1", &id, 30).await;
    assert_eq!(status["run"]["state"], "SUCCEEDED", "{status}");
    inventory += 2;
    expected.push(json!({"lot":"mica","units":inventory}));
    assert_eq!(h.result(&server, "clerk1", &id).await["output"], json!({"units":inventory,"cursor":"3"}));
    let third = page(&h, &server, "2", 10).await;
    assert_eq!(third["ok"], true, "{third}");
    assert_eq!(third["events"].as_array().unwrap().len(), 1);
    assert_eq!(third["events"][0]["payload"], expected[2]);
    assert_eq!(third["cursor"], "3");
    let end = page(&h, &server, "3", 10).await;
    assert_eq!(end["ok"], true, "{end}");
    assert_eq!(end["events"], json!([]));
    assert_eq!(end["cursor"], "3");
    assert_eq!(h.events("stock_moves").await, expected);
    assert_eq!(h.count(&format!("SELECT units FROM {table} WHERE id=31")).await, inventory);
    let (exit, _) = server.terminate(Duration::from_secs(20)).await;
    assert!(exit.success(), "{exit}");
}
