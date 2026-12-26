//! RT-12: real MongoDB behind a loopback TCP proxy. A write whose reply is lost after the server applied it is reported as
//! unavailable and not resent by the driver (so a non-idempotent `$inc` is never counted twice), a down or silent endpoint fails
//! inside the budget instead of returning empty data, and the same driver serves again after the endpoint returns.
//! The store is the run-owned MongoDB addressed by `AIP_TEST_MONGO_URL` (loopback only).
use serde_json::json;
use spike_v4_worker::{CapabilityPrincipal, MongoCapability, MongoDriverCapability};
use std::{
    collections::HashSet,
    net::SocketAddr,
    time::{Duration, Instant},
};

#[path = "support/tcp_fault_proxy.rs"]
mod tcp_fault_proxy;
use tcp_fault_proxy::{Proxy, BLACKHOLE, DOWN, DROP_NEXT_REPLY, PASS};

const DATABASE: &str = "aip_test_claude_rt12_fault";
const COLLECTION: &str = "youtube_watching_data";

fn endpoint() -> (url::Url, SocketAddr) {
    let value = std::env::var("AIP_TEST_MONGO_URL").expect("AIP_TEST_MONGO_URL is required for the run-owned MongoDB");
    let parsed = url::Url::parse(&value).expect("Mongo URL");
    assert_eq!(parsed.host_str(), Some("127.0.0.1"), "fault tests only target a loopback MongoDB");
    assert_eq!(parsed.port(), Some(15441), "fault tests only target the dedicated fixture port");
    let address = "127.0.0.1:15441".parse().unwrap();
    (parsed, address)
}

fn via(original: &url::Url, proxy: &Proxy) -> String {
    let mut routed = original.clone();
    routed.set_port(Some(proxy.address.port())).unwrap();
    // One proxied host and a direct connection keep the driver from discovering the real port or batching around the fault.
    routed.query_pairs_mut().append_pair("directConnection", "true");
    routed.to_string()
}

fn principal() -> CapabilityPrincipal {
    CapabilityPrincipal { actor_id: Some(7), actor_uuid: None, grants: HashSet::from([format!("mongo.{COLLECTION}")]) }
}

fn frame() -> serde_json::Value {
    json!({
        "command": "find_one_and_update", "upsert": true,
        "filter": {"video_view_log_id": "fault-log"},
        "update": {
            "$set": {"most_emotion_timeline.2029": "happy", "updated_at": {"$date": "2026-10-22T00:00:00Z"}},
            "$setOnInsert": {"video_id": "v1", "created_at": {"$date": "2026-10-22T00:00:00Z"}, "completion_rate": 0.0},
            "$inc": {"frame_count": 1},
        },
    })
}

async fn frame_count(database: &mongodb::Database) -> Option<i64> {
    let document =
        database.collection::<mongodb::bson::Document>(COLLECTION).find_one(mongodb::bson::doc! {"video_view_log_id": "fault-log"}).await.unwrap()?;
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

#[tokio::test]
async fn lost_reply_down_and_silent_endpoints_are_unavailable_and_the_driver_recovers() {
    let (original, backend) = endpoint();
    let direct = mongodb::Client::with_uri_str(original.as_str()).await.expect("dedicated Mongo fixture");
    let database = direct.database(DATABASE);
    database.drop().await.expect("drop the run-owned database");
    let proxy = Proxy::start(backend).await;
    let budget = Duration::from_secs(2);
    let driver = MongoDriverCapability::connect(&via(&original, &proxy), DATABASE, 2, budget)
        .await
        .expect("driver readiness")
        .enable_writes(&[COLLECTION])
        .expect("writes");
    let who = principal();

    driver.write(&who, COLLECTION, &frame()).await.expect("baseline frame");
    assert_eq!(frame_count(&database).await, Some(1));

    // The `$inc` reaches MongoDB but its reply is lost. A resent write would count the frame twice.
    proxy.set(DROP_NEXT_REPLY);
    let lost = driver.write(&who, COLLECTION, &frame()).await;
    assert_eq!(lost.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"), "a lost reply is an unknown outcome, never success");
    assert_eq!(frame_count(&database).await, Some(2), "applied exactly once; the driver did not resend the increment");
    settle(&driver, &who).await;

    // Endpoint down: reads and writes fail as unavailable inside the budget and write nothing.
    proxy.set(DOWN);
    let started = Instant::now();
    assert_eq!(
        driver
            .call(&who, COLLECTION, &json!({"command":"find","filter":{"video_id":1},"projection":{"user_id":1,"video_id":1}}))
            .await
            .err()
            .map(|e| e.code),
        Some("WIRE.ADAPTER_UNAVAILABLE")
    );
    assert_eq!(driver.write(&who, COLLECTION, &frame()).await.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"));
    assert!(started.elapsed() < budget * 8, "two failed calls stayed bounded: {:?}", started.elapsed());
    assert_eq!(frame_count(&database).await, Some(2), "an outage write left the store untouched");

    // Silent endpoint: the call ends near its budget instead of hanging.
    proxy.set(BLACKHOLE);
    let started = Instant::now();
    let silent = driver.call(&who, COLLECTION, &json!({"command":"find","filter":{"video_id":1},"projection":{"user_id":1,"video_id":1}})).await;
    assert_eq!(silent.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"));
    assert!(started.elapsed() < budget * 4, "a silent endpoint must not outlive the budget by much: {:?}", started.elapsed());

    // The endpoint returns: the same driver serves again without being rebuilt.
    proxy.set(PASS);
    settle(&driver, &who).await;
    driver.write(&who, COLLECTION, &frame()).await.expect("write after recovery");
    assert_eq!(frame_count(&database).await, Some(3));

    // Starting against a down endpoint is refused at readiness.
    proxy.set(DOWN);
    let refused = MongoDriverCapability::connect(&via(&original, &proxy), DATABASE, 1, Duration::from_millis(500)).await;
    assert_eq!(refused.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"));

    database.drop().await.expect("drop the run-owned database");
}
