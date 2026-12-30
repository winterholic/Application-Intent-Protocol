use aip_execution::events::Store;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_postgres::{Client, NoTls};

const DB: &str = aip_test_support::test_database_url!();
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Db {
    client: Client,
    schema: String,
}

impl Db {
    async fn new() -> Self {
        let schema = format!("aip_events_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let (client, connection) = tokio_postgres::connect(DB, NoTls).await.expect("connect to local test PostgreSQL");
        tokio::spawn(async move {
            let _ = connection.await;
        });
        client.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        let store = Store::new(&schema).unwrap();
        client.batch_execute(&store.ddl()).await.unwrap();
        Self { client, schema }
    }

    fn store(&self) -> Store {
        Store::new(&self.schema).unwrap()
    }

    async fn second_client() -> Client {
        let (client, connection) = tokio_postgres::connect(DB, NoTls).await.expect("second local PostgreSQL connection");
        tokio::spawn(async move {
            let _ = connection.await;
        });
        client
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        let schema = self.schema.clone();
        std::thread::spawn(move || {
            let _ =
                std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).output();
        })
        .join()
        .unwrap();
    }
}

#[tokio::test]
async fn publish_is_idempotent_but_same_key_with_different_input_conflicts() {
    let mut db = Db::new().await;
    let store = db.store();
    let payload = json!({"type":"invoice.paid","invoice":"i-1"});

    let first = store.publish(&mut db.client, "owner", "billing", "evt-1", payload.clone()).await.unwrap();
    let retry = store.publish(&mut db.client, "owner", "billing", "evt-1", payload).await.unwrap();
    assert_eq!(first, retry);
    assert!(store.publish(&mut db.client, "owner", "billing", "evt-1", json!({"invoice":"i-2"})).await.is_err());
}

#[tokio::test]
async fn invalid_ledger_cursor_cannot_acknowledge_a_publish_or_advance_the_stream() {
    use aip_execution::events::Error;
    let mut db = Db::new().await;
    let store = db.store();
    let payload = json!({"n":1});
    assert_eq!(store.publish(&mut db.client, "owner", "audit", "k1", payload.clone()).await.unwrap(), "1");
    db.client
        .execute(&format!("UPDATE {}.aip_event_keys SET cursor=99 WHERE owner='owner' AND stream='audit' AND idempotency_key='k1'", db.schema), &[])
        .await
        .unwrap();
    assert_eq!(store.publish(&mut db.client, "owner", "audit", "k1", payload).await.unwrap_err(), Error::InvalidEvent);
    let page = store.scan(&db.client, "owner", "audit", "0", 10).await.unwrap();
    assert_eq!(page.next_cursor, "1");
    assert_eq!(page.events.len(), 1);
    assert_eq!(store.publish(&mut db.client, "owner", "audit", "k2", json!({"n":2})).await.unwrap(), "2");
}

#[tokio::test]
async fn scan_returns_bounded_replayable_cursors_scoped_to_owner_and_stream() {
    let mut db = Db::new().await;
    let store = db.store();
    let first = store.publish(&mut db.client, "owner-a", "billing", "k1", json!({"n":1})).await.unwrap();
    let second = store.publish(&mut db.client, "owner-a", "billing", "k2", json!({"n":2})).await.unwrap();
    store.publish(&mut db.client, "owner-a", "support", "k3", json!({"n":3})).await.unwrap();
    store.publish(&mut db.client, "owner-b", "billing", "k4", json!({"n":4})).await.unwrap();

    let page = store.scan(&db.client, "owner-a", "billing", "0", 1).await.unwrap();
    assert_eq!(page.events.len(), 1);
    assert_eq!(page.events[0].cursor, first);
    let replay = store.scan(&db.client, "owner-a", "billing", "0", 1).await.unwrap();
    assert_eq!(page, replay);
    let next = store.scan(&db.client, "owner-a", "billing", &page.next_cursor, 10).await.unwrap();
    assert_eq!(next.events.len(), 1);
    assert_eq!(next.events[0].cursor, second);
    assert!(store.scan(&db.client, "owner-a", "billing", "0", 0).await.is_err());
}

#[tokio::test]
async fn retention_marks_old_cursor_expired_and_preserves_new_replay() {
    let mut db = Db::new().await;
    let store = db.store();
    let first = store.publish(&mut db.client, "owner", "orders", "k1", json!({"n":1})).await.unwrap();
    let second = store.publish(&mut db.client, "owner", "orders", "k2", json!({"n":2})).await.unwrap();
    let third = store.publish(&mut db.client, "owner", "orders", "k3", json!({"n":3})).await.unwrap();

    store.prune(&mut db.client, "owner", "orders", &second).await.unwrap();
    assert!(store.scan(&db.client, "owner", "orders", &first, 10).await.is_err());
    let page = store.scan(&db.client, "owner", "orders", &second, 10).await.unwrap();
    assert_eq!(page.events.len(), 1);
    assert_eq!(page.events[0].cursor, third);
    assert_eq!(store.publish(&mut db.client, "owner", "orders", "k1", json!({"n":1})).await.unwrap(), first);
    assert!(store.publish(&mut db.client, "owner", "orders", "k1", json!({"n":99})).await.is_err());
}

#[tokio::test]
async fn scan_racing_retention_is_complete_or_explicitly_expired() {
    let mut db = Db::new().await;
    let store = db.store();
    for n in 0..3 {
        store.publish(&mut db.client, "owner", "orders", &format!("k{n}"), json!({"n":n})).await.unwrap();
    }
    let mut other = Db::second_client().await;

    let (scan, prune) = tokio::join!(store.scan(&db.client, "owner", "orders", "0", 10), store.prune(&mut other, "owner", "orders", "2"));
    prune.unwrap();
    match scan {
        Ok(page) => assert_eq!(page.events.len(), 3),
        Err(aip_execution::events::Error::CursorExpired) => {}
        Err(error) => panic!("unexpected scan result: {error:?}"),
    }
}

#[tokio::test]
async fn invalid_owner_stream_key_and_cursor_are_rejected() {
    let mut db = Db::new().await;
    let store = db.store();

    assert!(store.publish(&mut db.client, "", "orders", "k", json!({})).await.is_err());
    assert!(store.publish(&mut db.client, "owner", "../orders", "k", json!({})).await.is_err());
    assert!(store.publish(&mut db.client, "owner", "orders", "", json!({})).await.is_err());
    assert!(store.scan(&db.client, "owner", "orders", "-1", 10).await.is_err());
    assert!(store.scan(&db.client, "owner", "orders", "not-a-cursor", 10).await.is_err());
    assert!(store.scan(&db.client, "owner", "orders", "1", 10).await.is_err());
    let owner = "a".repeat(512);
    let stream = "s".repeat(128);
    let key = "k".repeat(256);
    assert_eq!(store.publish(&mut db.client, &owner, &stream, &key, json!({})).await.unwrap(), "1");
    assert_eq!(store.scan(&db.client, &owner, &stream, "000", 10).await.unwrap().next_cursor, "1");
    for (owner, name, key) in [
        ("a".repeat(513), stream.clone(), key.clone()),
        (owner.clone(), "s".repeat(129), key.clone()),
        (owner.clone(), stream.clone(), "k".repeat(257)),
    ] {
        assert_eq!(store.publish(&mut db.client, &owner, &name, &key, json!({})).await.unwrap_err(), aip_execution::events::Error::InvalidEvent);
    }
    for cursor in ["+0", "9223372036854775808", "١"] {
        assert_eq!(store.scan(&db.client, &owner, &stream, cursor, 10).await.unwrap_err(), aip_execution::events::Error::InvalidEvent);
    }
    assert_eq!(store.head(&db.client, &owner, &stream).await.unwrap(), "1");
}

#[tokio::test]
async fn publish_in_uses_the_callers_transaction() {
    let mut db = Db::new().await;
    let store = db.store();
    let tx = db.client.transaction().await.unwrap();
    let cursor = store.publish_in(&tx, "owner", "orders", "tx-event", json!({"n":1})).await.unwrap();
    tx.rollback().await.unwrap();

    let page = store.scan(&db.client, "owner", "orders", "0", 10).await.unwrap();
    assert!(page.events.is_empty());
    assert_eq!(cursor, "1");
}

#[tokio::test]
async fn payload_is_limited_to_64_kibibytes() {
    let mut db = Db::new().await;
    let store = db.store();
    let too_large = json!("x".repeat(64 * 1024));

    assert!(store.publish(&mut db.client, "owner", "notices", "large", too_large).await.is_err());
}

#[tokio::test]
async fn scan_pages_are_bounded_by_total_payload_bytes() {
    let mut db = Db::new().await;
    let store = db.store();
    let payload = json!("x".repeat(60 * 1024));
    for index in 0..18 {
        store.publish(&mut db.client, "owner", "large-notices", &format!("k{index}"), payload.clone()).await.unwrap();
    }

    let page = store.scan(&db.client, "owner", "large-notices", "0", 1000).await.unwrap();
    let returned_bytes: usize = page.events.iter().map(|event| serde_json::to_vec(&event.payload).unwrap().len()).sum();
    assert!(returned_bytes <= 1024 * 1024);
    assert!(page.events.len() < 18);
    let next = store.scan(&db.client, "owner", "large-notices", &page.next_cursor, 1000).await.unwrap();
    assert_eq!(page.events.len() + next.events.len(), 18);
}

#[tokio::test]
async fn automatic_retention_keeps_last_thousand_and_preserves_idempotency_ledger() {
    let mut db = Db::new().await;
    let store = db.store();
    for index in 0..1001 {
        store.publish(&mut db.client, "owner", "busy", &format!("k{index}"), json!({"n":index})).await.unwrap();
    }

    assert!(matches!(store.scan(&db.client, "owner", "busy", "0", 10).await, Err(aip_execution::events::Error::CursorExpired)));
    let page = store.scan(&db.client, "owner", "busy", "1", 10).await.unwrap();
    assert_eq!(page.events[0].cursor, "2");
    assert_eq!(store.publish(&mut db.client, "owner", "busy", "k0", json!({"n":0})).await.unwrap(), "1");
    assert!(store.publish(&mut db.client, "owner", "busy", "k0", json!({"n":999})).await.is_err());
}

/// O-20: the idempotency ledger used to grow forever, one row per event ever published, because only the replay
/// payloads were trimmed. Keys now stay for a bounded window of cursors beyond the replay window.
#[tokio::test]
async fn idempotency_ledger_is_bounded_beyond_the_replay_window() {
    let mut db = Db::new().await;
    let store = db.store().with_ledger_window(100);
    for index in 0..1300 {
        store.publish(&mut db.client, "owner", "busy", &format!("k{index}"), json!({"n":index})).await.unwrap();
    }
    let keys: i64 = db.client.query_one(&format!("SELECT count(*) FROM {}.aip_event_keys", db.schema), &[]).await.unwrap().get(0);
    // 1000 replayable events + 100 extra cursors + at most one prune interval of lag.
    assert!(keys <= 1000 + 100 + 100, "ledger kept {keys} keys");
    // Recent keys, including ones that already left the replay window, still deduplicate.
    assert_eq!(store.publish(&mut db.client, "owner", "busy", "k299", json!({"n":299})).await.unwrap(), "300");
    assert!(store.publish(&mut db.client, "owner", "busy", "k299", json!({"n":1})).await.is_err());
    // Another stream's ledger is untouched.
    store.publish(&mut db.client, "owner", "quiet", "only", json!({})).await.unwrap();
    assert_eq!(store.publish(&mut db.client, "owner", "quiet", "only", json!({})).await.unwrap(), "1");
}

/// Backdates the events of a stream so a time-based sweep sees them as old.
async fn age(db: &Db, owner: &str, stream: &str, through_cursor: i64, days: i64) {
    db.client
        .execute(
            &format!("UPDATE {}.aip_events SET created_at = clock_timestamp() - make_interval(days => $4::int) WHERE owner=$1 AND stream=$2 AND cursor<=$3", db.schema),
            &[&owner, &stream, &through_cursor, &(days as i32)],
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn age_based_sweep_expires_old_events_per_stream_and_keeps_replay_and_ledger_semantics() {
    let mut db = Db::new().await;
    let store = db.store();
    for n in 1..=5 {
        store.publish(&mut db.client, "owner", "orders", &format!("k{n}"), json!({"n":n})).await.unwrap();
    }
    store.publish(&mut db.client, "owner", "quiet", "q1", json!({"n":1})).await.unwrap();
    age(&db, "owner", "orders", 3, 40).await;
    age(&db, "owner", "quiet", 1, 5).await;

    assert_eq!(store.expire_older_than(&db.client, 30, 100).await.unwrap(), 3, "three events of one stream are older than 30 days");
    assert!(matches!(store.scan(&db.client, "owner", "orders", "1", 10).await, Err(aip_execution::events::Error::CursorExpired)));
    let page = store.scan(&db.client, "owner", "orders", "3", 10).await.unwrap();
    assert_eq!(page.events.iter().map(|e| e.cursor.as_str()).collect::<Vec<_>>(), ["4", "5"]);
    assert_eq!(store.scan(&db.client, "owner", "quiet", "0", 10).await.unwrap().events.len(), 1, "a stream whose events are younger is untouched");

    // The stream keeps counting from its head and an old idempotency key still deduplicates.
    assert_eq!(store.publish(&mut db.client, "owner", "orders", "k6", json!({"n":6})).await.unwrap(), "6");
    assert_eq!(store.publish(&mut db.client, "owner", "orders", "k1", json!({"n":1})).await.unwrap(), "1");
    assert_eq!(store.expire_older_than(&db.client, 30, 100).await.unwrap(), 0, "nothing further is old enough");
}

#[tokio::test]
async fn age_based_sweep_is_bounded_by_streams_per_pass() {
    let mut db = Db::new().await;
    let store = db.store();
    for stream in ["s1", "s2", "s3"] {
        store.publish(&mut db.client, "owner", stream, "k", json!({"n":1})).await.unwrap();
        age(&db, "owner", stream, 1, 60).await;
    }
    assert_eq!(store.expire_older_than(&db.client, 30, 2).await.unwrap(), 2);
    assert_eq!(store.expire_older_than(&db.client, 30, 2).await.unwrap(), 1);
    assert_eq!(store.expire_older_than(&db.client, 30, 2).await.unwrap(), 0);
}

#[tokio::test]
async fn age_based_sweep_rejects_an_unusable_retention() {
    let db = Db::new().await;
    let store = db.store();
    assert!(store.expire_older_than(&db.client, 0, 10).await.is_err());
    assert!(store.expire_older_than(&db.client, 30, 0).await.is_err());
}

#[tokio::test]
async fn age_sweep_never_discards_a_fresh_event_before_an_older_timestamp() {
    let mut db = Db::new().await;
    let store = db.store();
    for n in 1..=3 {
        store.publish(&mut db.client, "owner", "orders", &format!("k{n}"), json!({"n":n})).await.unwrap();
    }
    db.client
        .batch_execute(&format!("UPDATE {}.aip_events SET created_at=clock_timestamp()-interval '40 days' WHERE cursor IN (1,3)", db.schema))
        .await
        .unwrap();
    assert_eq!(store.expire_older_than(&db.client, 30, 100).await.unwrap(), 1);
    let page = store.scan(&db.client, "owner", "orders", "1", 10).await.unwrap();
    assert_eq!(page.events.iter().map(|e| e.cursor.as_str()).collect::<Vec<_>>(), ["2", "3"]);
    assert_eq!(store.expire_older_than(&db.client, 30, 100).await.unwrap(), 0);
    age(&db, "owner", "orders", 3, 40).await;
    assert_eq!(store.expire_older_than(&db.client, 30, 100).await.unwrap(), 2);
}

#[tokio::test]
async fn age_sweep_skips_locked_stream_before_applying_batch_limit() {
    let mut db = Db::new().await;
    let store = db.store();
    for stream in ["s1", "s2"] {
        store.publish(&mut db.client, "owner", stream, "k", json!({"n":1})).await.unwrap();
        age(&db, "owner", stream, 1, 60).await;
    }
    let mut other = Db::second_client().await;
    let tx = other.transaction().await.unwrap();
    tx.query_one(&format!("SELECT head FROM {}.aip_event_streams WHERE owner='owner' AND stream='s1' FOR UPDATE", db.schema), &[]).await.unwrap();
    let deleted = tokio::time::timeout(std::time::Duration::from_secs(2), store.expire_older_than(&db.client, 30, 1))
        .await
        .expect("locked stream must not stall retention")
        .unwrap();
    assert_eq!(deleted, 1);
    assert_eq!(store.scan(&db.client, "owner", "s1", "0", 10).await.unwrap().events.len(), 1);
    assert!(matches!(store.scan(&db.client, "owner", "s2", "0", 10).await, Err(aip_execution::events::Error::CursorExpired)));
    tx.rollback().await.unwrap();
    assert_eq!(store.expire_older_than(&db.client, 30, 1).await.unwrap(), 1);
}

#[tokio::test]
async fn impossible_retention_floor_is_not_reported_as_a_normal_expiry_or_repaired_by_publish() {
    use aip_execution::events::Error;
    let mut db = Db::new().await;
    let store = db.store();
    let payload = json!({"n":1});
    assert_eq!(store.publish(&mut db.client, "owner", "chat", "k1", payload.clone()).await.unwrap(), "1");
    db.client
        .execute(&format!("UPDATE {}.aip_event_streams SET retained_from=3 WHERE owner='owner' AND stream='chat'", db.schema), &[])
        .await
        .unwrap();
    assert_eq!(store.scan(&db.client, "owner", "chat", "0", 10).await.unwrap_err(), Error::InvalidEvent);
    assert_eq!(store.publish(&mut db.client, "owner", "chat", "k1", payload).await.unwrap_err(), Error::InvalidEvent);
    assert_eq!(store.publish(&mut db.client, "owner", "chat", "k2", json!({"n":2})).await.unwrap_err(), Error::InvalidEvent);
    assert_eq!(store.prune(&mut db.client, "owner", "chat", "1").await.unwrap_err(), Error::InvalidEvent);
    let row = db
        .client
        .query_one(&format!("SELECT head,retained_from FROM {}.aip_event_streams WHERE owner='owner' AND stream='chat'", db.schema), &[])
        .await
        .unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1)), (1, 3));
    db.client
        .execute(&format!("UPDATE {}.aip_event_streams SET retained_from=1 WHERE owner='owner' AND stream='chat'", db.schema), &[])
        .await
        .unwrap();
    assert_eq!(store.scan(&db.client, "owner", "chat", "0", 10).await.unwrap().events.len(), 1);
    assert_eq!(store.publish(&mut db.client, "owner", "chat", "k2", json!({"n":2})).await.unwrap(), "2");
}

#[tokio::test]
async fn owner_message_stream_concurrent_publishers_deduplicate_and_delayed_reader_resumes_in_cursor_order() {
    use aip_execution::events::Error;
    let mut db = Db::new().await;
    // Separate store handles and independent DB connections model competing
    // appenders/readers. This is intentionally not a room ACL or network push test.
    let publisher_a = db.store();
    let publisher_b = db.store();
    let reader = db.store();
    let mut other = Db::second_client().await;
    let mut reader_conn = Db::second_client().await;
    let initial = json!({"message":"fixture first","client":"a","sequence":0});
    let (first, replay) = tokio::join!(
        publisher_a.publish(&mut db.client, "fixture-owner-a", "chat", "shared-key", initial.clone()),
        publisher_b.publish(&mut other, "fixture-owner-a", "chat", "shared-key", initial.clone())
    );
    assert_eq!(first.unwrap(), "1");
    assert_eq!(replay.unwrap(), "1");
    let saved = reader.scan(&reader_conn, "fixture-owner-a", "chat", "0", 1).await.unwrap();
    assert_eq!(saved.next_cursor, "1");
    assert_eq!(saved.events[0].payload, initial);

    let (left, right) = tokio::join!(
        async {
            let mut receipts = Vec::new();
            for sequence in 1..=24 {
                let key = format!("a-{sequence:02}");
                let payload = json!({"message":format!("fixture A {sequence}"),"client":"a","sequence":sequence});
                let cursor = publisher_a.publish(&mut db.client, "fixture-owner-a", "chat", &key, payload.clone()).await.unwrap();
                receipts.push((cursor, key, payload));
            }
            receipts
        },
        async {
            let mut receipts = Vec::new();
            for sequence in 1..=24 {
                let key = format!("b-{sequence:02}");
                let payload = json!({"message":format!("fixture B {sequence}"),"client":"b","sequence":sequence});
                let cursor = publisher_b.publish(&mut other, "fixture-owner-a", "chat", &key, payload.clone()).await.unwrap();
                receipts.push((cursor, key, payload));
            }
            receipts
        }
    );
    for receipts in [&left, &right] {
        assert!(receipts.windows(2).all(|pair| pair[0].0.parse::<u64>().unwrap() < pair[1].0.parse::<u64>().unwrap()));
    }
    let mut expected = left.into_iter().chain(right).collect::<Vec<_>>();
    expected.sort_by_key(|item| item.0.parse::<u64>().unwrap());
    assert_eq!(expected.iter().map(|item| item.0.parse::<u64>().unwrap()).collect::<Vec<_>>(), (2..=49).collect::<Vec<_>>());
    assert_eq!(
        publisher_b.publish(&mut other, "fixture-owner-a", "chat", "shared-key", json!({"message":"different fixture"})).await.unwrap_err(),
        Error::IdempotencyConflict
    );
    for (owner, stream, message) in [("fixture-owner-b", "chat", "other owner"), ("fixture-owner-a", "other", "other stream")] {
        assert_eq!(publisher_b.publish(&mut other, owner, stream, "shared-key", json!({"message":message})).await.unwrap(), "1");
        let page = reader.scan(&reader_conn, owner, stream, "0", 10).await.unwrap();
        assert_eq!(page.events.len(), 1);
        assert_eq!(page.events[0].payload["message"], message);
    }

    // The consumer reconnects on a fresh connection and fetches bounded pages.
    // An explicit retry from the same cursor is identical; never infer ordering
    // from message text, timestamps, or wall-clock scheduling of the publishers.
    drop(reader_conn);
    reader_conn = Db::second_client().await;
    let mut after = saved.next_cursor.clone();
    let mut observed = Vec::new();
    let mut pages = 0;
    loop {
        let page = reader.scan(&reader_conn, "fixture-owner-a", "chat", &after, 5).await.unwrap();
        assert_eq!(page, reader.scan(&reader_conn, "fixture-owner-a", "chat", &after, 5).await.unwrap());
        assert!(page.events.len() <= 5);
        if page.events.is_empty() {
            assert_eq!(page.next_cursor, after);
            break;
        }
        pages += 1;
        after = page.next_cursor;
        observed.extend(page.events.into_iter().map(|event| (event.cursor, event.idempotency_key, event.payload)));
    }
    assert_eq!(pages, 10);
    assert_eq!(after, "49");
    assert_eq!(observed, expected);
    // Explicit retention expiration must reject a stale reader rather than
    // silently skipping the first nine unavailable messages.
    publisher_a.prune(&mut db.client, "fixture-owner-a", "chat", "10").await.unwrap();
    assert_eq!(reader.scan(&reader_conn, "fixture-owner-a", "chat", &saved.next_cursor, 5).await.unwrap_err(), Error::CursorExpired);
    let recovered = reader.scan(&reader_conn, "fixture-owner-a", "chat", "10", 5).await.unwrap();
    assert_eq!(recovered.events[0].cursor, "11");
    assert_eq!(publisher_b.publish(&mut other, "fixture-owner-a", "chat", "shared-key", initial).await.unwrap(), "1");
    assert_eq!(reader.scan(&reader_conn, "fixture-owner-a", "chat", "49", 5).await.unwrap().events.len(), 0);
}
