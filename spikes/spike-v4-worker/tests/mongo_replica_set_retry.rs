//! RT-12: MongoDB retryable writes against a single-node replica set. On a standalone server (the CI fixture) a reply lost after the
//! server applied a `$inc` is an unknown outcome and the driver never resends. On a replica set the driver may resend once with the same
//! transaction number and the server answers from its record instead of applying again, so the write is reported as done and counted
//! exactly once. With `retryWrites=false` the lost reply stays an unknown outcome (applied once, reported unavailable).
//!
//! Run-owned replica set only: `AIP_TEST_MONGO_RS_URL` is its loopback URI (no credentials needed). Ignored by default (needs the fixture of
//! `.github/workflows/native-store-hardening.yml`).
use serde_json::json;
use spike_v4_worker::{CapabilityPrincipal, MongoCapability, MongoDriverCapability};
use std::{collections::HashSet, net::SocketAddr, time::Duration};

#[path = "support/tcp_fault_proxy.rs"]
mod tcp_fault_proxy;
use tcp_fault_proxy::{Proxy, DROP_NEXT_REPLY, PASS};

const DATABASE: &str = "aip_test_claude_rt12_replica_set";
const COLLECTION: &str = "youtube_watching_data";

fn principal() -> CapabilityPrincipal {
    CapabilityPrincipal { actor_id: Some(7), actor_uuid: None, grants: HashSet::from([format!("mongo.{COLLECTION}")]) }
}

fn frame() -> serde_json::Value {
    json!({
        "command": "find_one_and_update", "upsert": true,
        "filter": {"video_view_log_id": "rs-log"},
        "update": {
            "$set": {"updated_at": {"$date": "2026-10-22T00:00:00Z"}},
            "$setOnInsert": {"video_id": "v1", "created_at": {"$date": "2026-10-22T00:00:00Z"}},
            "$inc": {"frame_count": 1},
        },
    })
}

async fn frame_count(database: &mongodb::Database) -> Option<i64> {
    let document =
        database.collection::<mongodb::bson::Document>(COLLECTION).find_one(mongodb::bson::doc! {"video_view_log_id": "rs-log"}).await.unwrap()?;
    Some(document.get_i32("frame_count").map(i64::from).or_else(|_| document.get_i64("frame_count")).unwrap())
}

async fn settle(driver: &MongoDriverCapability, who: &CapabilityPrincipal) {
    for _ in 0..60 {
        if driver.call(who, COLLECTION, &json!({"command":"find","filter":{"video_id":1},"projection":{"user_id":1,"video_id":1}})).await.is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the driver did not recover");
}

/// A fresh driver through the proxy for each retry setting; `directConnection` keeps the driver on the proxied address.
async fn driver_via(original: &url::Url, proxy: &Proxy, retry_writes: bool) -> MongoDriverCapability {
    let mut routed = original.clone();
    routed.set_port(Some(proxy.address.port())).unwrap();
    routed.query_pairs_mut().append_pair("directConnection", "true").append_pair("retryWrites", if retry_writes { "true" } else { "false" });
    MongoDriverCapability::connect(routed.as_str(), DATABASE, 2, Duration::from_secs(3))
        .await
        .expect("driver readiness")
        .enable_writes(&[COLLECTION])
        .expect("writes")
}

#[tokio::test]
#[ignore = "needs the single-node replica set fixture"]
async fn a_lost_reply_is_deduplicated_by_the_server_only_when_retryable_writes_are_on() {
    let value = std::env::var("AIP_TEST_MONGO_RS_URL").expect("AIP_TEST_MONGO_RS_URL is required; see the file header");
    let original = url::Url::parse(&value).expect("Mongo URL");
    assert_eq!(original.host_str(), Some("127.0.0.1"), "only a loopback MongoDB is used");
    let backend: SocketAddr = format!("127.0.0.1:{}", original.port().expect("port")).parse().unwrap();
    let direct = mongodb::Client::with_uri_str(original.as_str()).await.expect("replica set fixture");
    let database = direct.database(DATABASE);
    let hello = database.run_command(mongodb::bson::doc! {"hello": 1}).await.expect("hello");
    assert!(hello.get_str("setName").is_ok(), "the fixture must be a replica set, not a standalone server: {hello}");
    database.drop().await.expect("drop the run-owned database");
    let proxy = Proxy::start(backend).await;
    let who = principal();

    // retryWrites=true: the driver resends with the same transaction number and the server does not apply the increment twice.
    let driver = driver_via(&original, &proxy, true).await;
    driver.write(&who, COLLECTION, &frame()).await.expect("baseline frame");
    assert_eq!(frame_count(&database).await, Some(1));
    proxy.set(DROP_NEXT_REPLY);
    let retried = driver.write(&who, COLLECTION, &frame()).await;
    assert!(retried.is_ok(), "a retried write the server recognises is a completed write: {:?}", retried.err().map(|e| e.code));
    assert_eq!(frame_count(&database).await, Some(2), "the increment was applied exactly once although the request was sent twice");
    proxy.set(PASS);
    settle(&driver, &who).await;

    // retryWrites=false: nothing is resent, so the applied write is reported as an unknown outcome.
    let driver = driver_via(&original, &proxy, false).await;
    proxy.set(DROP_NEXT_REPLY);
    let lost = driver.write(&who, COLLECTION, &frame()).await;
    assert_eq!(lost.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"), "without retryable writes a lost reply is unknown, never success");
    assert_eq!(frame_count(&database).await, Some(3), "applied once, not resent");
    proxy.set(PASS);
    settle(&driver, &who).await;
    driver.write(&who, COLLECTION, &frame()).await.expect("the driver serves again");
    assert_eq!(frame_count(&database).await, Some(4));
    database.drop().await.expect("drop the run-owned database");
}
