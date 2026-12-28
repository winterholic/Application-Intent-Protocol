//! Ordinary managed relational write and cache projection, independently authored.
//! Requires run-owned PostgreSQL and Redis fixtures; no external service.
mod exec_support;

use spike_v6_transport::{infrastructure::Infrastructure, server::WorkerLang};
use spike_v4_worker::RedisDriverCapability;
use exec_support::Env;
use serde_json::json;
use std::{path::PathBuf, sync::Arc, time::Duration};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "native: requires dedicated PG and loopback Redis port 15442; run explicitly"]
async fn sampled_instrument_updates_relational_total_and_serves_cached_summary() {
    let redis_url = std::env::var("AIP_TEST_REDIS_URL").expect("dedicated Redis fixture required");
    let endpoint = url::Url::parse(&redis_url).expect("Redis fixture URL");
    assert_eq!(endpoint.host_str(), Some("127.0.0.1"));
    assert_eq!(endpoint.port(), Some(15442));
    let redis =
        RedisDriverCapability::connect(&redis_url, vec!["ordinary-instrument:".to_owned()], Duration::from_secs(2)).await.expect("run-owned Redis");
    let env = Env::new(
        "ordinary_instrument",
        include_str!("../../../product/tests/fixtures/external-effects/ordinary.aip"),
        "INSERT INTO {schema}.member(id) VALUES(1); INSERT INTO {schema}.instrument(id,operator_id,total,samples) VALUES(71,1,7,2);",
        1,
    )
    .await;
    let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../product/tests/fixtures/external-effects/ordinary")).canonicalize().unwrap();
    let server = env.start(WorkerLang::Python, dir, false, Infrastructure { redis: Some(Arc::new(redis)), ..Default::default() }).await;
    // Different logical job and key for the consumer: it must actually read the cache
    // written by the producer, not reuse the producer's output.
    let batch = uuid::Uuid::new_v4().simple().to_string();
    let request = json!({"instrument":71,"amount":6,"batch":batch});
    let (first, status) = env.run(server.address, "a1", "recordSample", request.clone(), "reading").await;
    assert_eq!(status["run"]["state"], "SUCCEEDED", "{status}");
    assert_eq!(env.output(server.address, "a1", &first).await, json!({"total":13,"samples":3}));
    let row = env.db.query_one(&format!("SELECT total,samples FROM {}.instrument WHERE id=71", env.schema), &[]).await.unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1)), (13, 3));

    let (consumer, status) = env.run(server.address, "a1", "cachedSummary", json!({"batch":batch}), "consume").await;
    assert_eq!(status["run"]["state"], "SUCCEEDED", "{status}");
    assert_ne!(first, consumer);
    assert_eq!(env.output(server.address, "a1", &consumer).await, json!({"summary":"13:3"}));

    let replay = env.enqueue(server.address, "a1", "recordSample", request, "reading").await;
    assert_eq!(replay, first);
    let row = env.db.query_one(&format!("SELECT total,samples FROM {}.instrument WHERE id=71", env.schema), &[]).await.unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1)), (13, 3));
    server.shutdown().await.unwrap();
    // Cache is intentionally finite-TTL and isolated by this run's unique batch.
}
