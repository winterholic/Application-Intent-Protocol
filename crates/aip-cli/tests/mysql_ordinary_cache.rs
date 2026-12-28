#![cfg(feature = "mysql")]
//! Ordinary managed relational write and consumer-cache projection in the
//! documented MySQL 8.4 native-store runtime. Uses only run-owned fixtures.
mod mysql_worker_harness;

use mysql_worker_harness::{Harness, Spec};
use serde_json::json;
use std::time::Duration;

const APP: &str = include_str!("../../../product/tests/fixtures/ordinary-cache-native/instrument.aip");
const WORKER: &str = include_str!("../../../product/tests/fixtures/ordinary-cache-native/cache.py");
const SOURCE_SQL: &str = "
CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB;
CREATE TABLE instrument (
  id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY, operator_id BIGINT NOT NULL,
  total BIGINT NOT NULL, samples BIGINT NOT NULL,
  CONSTRAINT fk_instrument_operator FOREIGN KEY (operator_id) REFERENCES member(id)
) ENGINE=InnoDB;
INSERT INTO member(id) VALUES(1);
INSERT INTO instrument(id,operator_id,total,samples) VALUES(71,1,7,2);
";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: requires run-owned MySQL 8.4, Redis on loopback port 34394 and a real Python worker sandbox"]
async fn ordinary_mysql_instrument_producer_and_consumer_share_the_cache() {
    let redis_url = std::env::var("AIP_TEST_REDIS_URL").expect("dedicated Redis fixture required");
    let endpoint = url::Url::parse(&redis_url).expect("Redis fixture URL");
    assert_eq!(endpoint.scheme(), "redis");
    assert_eq!(endpoint.host_str(), Some("127.0.0.1"));
    assert_eq!(endpoint.port(), Some(34394));
    let h = Harness::new(Spec {
        tag: "ordcache",
        app: APP.to_string(),
        source_sql: SOURCE_SQL,
        mapping_tables: json!({
            "Member": {"table":"member","columns":{"id":"id"}},
            "Instrument": {"table":"instrument","columns":{"id":"id","operator":"operator_id","total":"total","samples":"samples"}},
        }),
        extensions: vec![("cache.py", WORKER.to_owned())],
        subjects: vec![("a1", 1)],
    })
    .await;
    h.set_env(&[("AIP_ORDINARY_CACHE_REDIS_URL", redis_url.as_str())]);
    let server = h.start(
        "python",
        json!({"workers":{"redis":{"uri_env":"AIP_ORDINARY_CACHE_REDIS_URL","prefixes":["ordinary-instrument:"],"max_in_flight":8,"timeout_ms":3000}}}),
    ).await;
    let batch = uuid::Uuid::new_v4().simple().to_string();
    let table = h.source_table("instrument");
    assert_eq!(h.count(&format!("SELECT total FROM {table} WHERE id=71")).await, 7);
    assert_eq!(h.count(&format!("SELECT samples FROM {table} WHERE id=71")).await, 2);

    let request = json!({"instrument":71,"amount":6,"batch":batch});
    let producer = h.enqueue_id(&server, "a1", "recordSample", request.clone(), "reading").await;
    let status = h.settled(&server, "a1", &producer, 30).await;
    assert_eq!(status["run"]["state"], "SUCCEEDED", "{status}");
    assert_eq!(h.result(&server, "a1", &producer).await["output"], json!({"total":13,"samples":3}));
    assert_eq!(h.count(&format!("SELECT total FROM {table} WHERE id=71")).await, 13);
    assert_eq!(h.count(&format!("SELECT samples FROM {table} WHERE id=71")).await, 3);

    let consumer = h.enqueue_id(&server, "a1", "cachedSummary", json!({"batch":batch}), "consumer").await;
    let status = h.settled(&server, "a1", &consumer, 30).await;
    assert_eq!(status["run"]["state"], "SUCCEEDED", "{status}");
    assert_ne!(producer, consumer);
    assert_eq!(h.result(&server, "a1", &consumer).await["output"], json!({"summary":"13:3"}));

    let replay = h.enqueue_id(&server, "a1", "recordSample", request, "reading").await;
    assert_eq!(replay, producer);
    assert_eq!(h.count(&format!("SELECT total FROM {table} WHERE id=71")).await, 13);
    assert_eq!(h.count(&format!("SELECT samples FROM {table} WHERE id=71")).await, 3);
    let (exit, _) = server.terminate(Duration::from_secs(20)).await;
    assert!(exit.success(), "{exit}");
}
