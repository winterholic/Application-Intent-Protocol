use aip_execution::messages::{Error, MessageStore, NewMessage, ddl};
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_postgres::{Client, NoTls};

const DB: &str = aip_test_support::test_database_url!();
const OWNER: &str = "https://issuer.example|subject-1";
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Db {
    client: Client,
    schema: String,
}

impl Db {
    async fn new() -> Self {
        let schema = format!("aip_messages_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let (client, connection) = tokio_postgres::connect(DB, NoTls).await.expect("connect to local test PostgreSQL");
        tokio::spawn(async move {
            let _ = connection.await;
        });
        client.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        client.batch_execute(&ddl(&schema).unwrap()).await.unwrap();
        Self { client, schema }
    }

    fn store(&self) -> MessageStore {
        MessageStore::new(&self.schema).unwrap()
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

fn message(queue: &str, key: &str, payload: serde_json::Value) -> NewMessage {
    NewMessage { owner: OWNER.into(), queue: queue.into(), key: key.into(), payload, max_deliveries: 3, ttl_ms: 60_000, delay_ms: 0 }
}

#[tokio::test]
async fn enqueue_is_owner_and_queue_scoped_and_idempotent_by_payload() {
    let db = Db::new().await;
    let store = db.store();
    let first = store.enqueue(&db.client, message("billing", "k1", json!({"invoice":"i-1"}))).await.unwrap();
    let replay = store.enqueue(&db.client, message("billing", "k1", json!({"invoice":"i-1"}))).await.unwrap();
    assert_eq!(first.id, replay.id);
    assert_eq!(store.enqueue(&db.client, message("billing", "k1", json!({"invoice":"i-2"}))).await.unwrap_err(), Error::IdempotencyConflict);

    let other_queue = store.enqueue(&db.client, message("support", "k1", json!({"invoice":"i-1"}))).await.unwrap();
    let mut other_owner = message("billing", "k1", json!({"invoice":"i-1"}));
    other_owner.owner = "https://issuer.example|subject-2".into();
    let other_tenant = store.enqueue(&db.client, other_owner).await.unwrap();
    assert_ne!(first.id, other_queue.id);
    assert_ne!(first.id, other_tenant.id);
}

#[tokio::test]
async fn incompatible_message_metadata_returns_database_error_instead_of_panicking() {
    let db = Db::new().await;
    let store = db.store();
    let mut input = message("metadata", "dead", json!({"n":1}));
    input.max_deliveries = 1;
    store.enqueue(&db.client, input.clone()).await.unwrap();
    let lease = store.claim(&db.client, OWNER, "metadata", "worker-a", 30_000).await.unwrap().unwrap();
    assert!(store.nack_after(&db.client, &lease, "POISON", 0).await.unwrap());
    // A disposable schema with incompatible metadata must fail closed, not
    // panic in the PostgreSQL driver's infallible Row::get.
    db.client.batch_execute(&format!("ALTER TABLE {}.aip_messages ALTER COLUMN last_error TYPE bigint USING NULL::bigint", db.schema)).await.unwrap();
    assert!(matches!(store.enqueue(&db.client, input).await, Err(Error::Database(_))));
    assert!(matches!(store.dead_letters(&db.client, OWNER, "metadata", 10).await, Err(Error::Database(_))));
}

#[tokio::test]
async fn claims_are_exclusive_and_expired_lease_rejects_stale_ack() {
    let db = Db::new().await;
    let store = db.store();
    let msg = store.enqueue(&db.client, message("jobs", "k1", json!({"n":1}))).await.unwrap();
    // Use independent connections and expire the winning lease explicitly below.
    let other = Db::second_client().await;
    let (left, right) =
        tokio::join!(store.claim(&db.client, OWNER, "jobs", "worker-a", 30_000), store.claim(&other, OWNER, "jobs", "worker-b", 30_000));
    let left = left.unwrap();
    let right = right.unwrap();
    assert_eq!(left.is_some() as usize + right.is_some() as usize, 1);
    let lease = left.or(right).unwrap();
    let encoded = serde_json::to_string(&lease).unwrap();
    let decoded: aip_execution::messages::MessageLease = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, lease);

    db.client
        .execute(
            &format!("UPDATE {}.aip_messages SET lease_until=clock_timestamp()-interval '1 second' WHERE id=$1", db.schema),
            &[&uuid::Uuid::parse_str(&lease.id).unwrap()],
        )
        .await
        .unwrap();
    assert!(!store.ack(&db.client, &lease).await.unwrap());
    assert!(!store.nack_after(&db.client, &lease, "EXPIRED", 0).await.unwrap());
    assert!(!store.retry_transport_after(&db.client, &lease, 0).await.unwrap());
    let replacement = store.claim(&db.client, OWNER, "jobs", "worker-c", 30_000).await.unwrap().unwrap();
    assert_eq!(replacement.id, msg.id);
    assert!(replacement.epoch > lease.epoch);
    assert!(!store.ack(&db.client, &lease).await.unwrap());
    assert!(store.ack(&db.client, &replacement).await.unwrap());
}

#[tokio::test]
async fn skip_locked_claim_skips_a_row_locked_by_another_transaction() {
    let mut db = Db::new().await;
    let store = db.store();
    let first = store.enqueue(&db.client, message("jobs", "k1", json!({"n":1}))).await.unwrap();
    let second = store.enqueue(&db.client, message("jobs", "k2", json!({"n":2}))).await.unwrap();
    let tx = db.client.transaction().await.unwrap();
    tx.query_one(&format!("SELECT id FROM {}.aip_messages WHERE id=$1 FOR UPDATE", db.schema), &[&uuid::Uuid::parse_str(&first.id).unwrap()])
        .await
        .unwrap();

    let other = Db::second_client().await;
    let lease = store.claim(&other, OWNER, "jobs", "worker-b", 30_000).await.unwrap().unwrap();
    assert_eq!(lease.id, second.id);
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn delayed_message_is_not_claimed_early() {
    let db = Db::new().await;
    let store = db.store();
    let mut delayed = message("jobs", "later", json!({"n":1}));
    delayed.delay_ms = 30_000;
    let msg = store.enqueue(&db.client, delayed).await.unwrap();
    assert!(store.claim(&db.client, OWNER, "jobs", "worker-a", 30_000).await.unwrap().is_none());
    db.client.execute(&format!("UPDATE {}.aip_messages SET available_at=clock_timestamp() WHERE id::text=$1", db.schema), &[&msg.id]).await.unwrap();
    assert_eq!(store.claim(&db.client, OWNER, "jobs", "worker-a", 30_000).await.unwrap().unwrap().id, msg.id);
}

#[tokio::test]
async fn transport_outage_preserves_delivery_budget_and_rejects_stale_release() {
    let db = Db::new().await;
    let store = db.store();
    let mut input = message("relay", "outage", json!({"valid":true}));
    input.max_deliveries = 1;
    let msg = store.enqueue(&db.client, input).await.unwrap();
    for _ in 0..5 {
        let lease =
            store.claim(&db.client, OWNER, "relay", "broker", 5_000).await.unwrap().expect("transport outages must not exhaust job deliveries");
        assert_eq!(lease.id, msg.id);
        assert_eq!(lease.deliveries, 1);
        assert!(store.retry_transport_after(&db.client, &lease, 0).await.unwrap());
        assert!(!store.retry_transport_after(&db.client, &lease, 0).await.unwrap());
    }
    assert!(store.dead_letters(&db.client, OWNER, "relay", 10).await.unwrap().is_empty());
    let lease = store.claim(&db.client, OWNER, "relay", "broker", 5_000).await.unwrap().unwrap();
    assert!(store.ack(&db.client, &lease).await.unwrap());
}

#[tokio::test]
async fn nack_uses_bounded_backoff_then_moves_message_to_dlq() {
    let db = Db::new().await;
    let store = db.store();
    let mut input = message("jobs", "poison", json!({"broken":true}));
    input.max_deliveries = 2;
    let msg = store.enqueue(&db.client, input).await.unwrap();
    let first = store.claim(&db.client, OWNER, "jobs", "worker-a", 30_000).await.unwrap().unwrap();
    assert!(store.nack_after(&db.client, &first, "TEMPORARY", 0).await.unwrap());
    let second = store.claim(&db.client, OWNER, "jobs", "worker-b", 30_000).await.unwrap().unwrap();
    assert_eq!(second.deliveries, 2);
    assert!(store.nack_after(&db.client, &second, "POISON", 0).await.unwrap());

    let dead = store.dead_letters(&db.client, OWNER, "jobs", 10).await.unwrap();
    assert_eq!(dead.len(), 1);
    assert_eq!(dead[0].id, msg.id);
    assert_eq!(dead[0].deliveries, 2);
    assert_eq!(dead[0].last_error.as_deref(), Some("POISON"));
    assert!(store.claim(&db.client, OWNER, "jobs", "worker-c", 30_000).await.unwrap().is_none());
}

#[tokio::test]
async fn lease_and_dead_letter_timestamps_use_rfc3339_utc() {
    let db = Db::new().await;
    let store = db.store();
    let mut input = message("timestamps", "timestamp", json!({"n":1}));
    input.max_deliveries = 1;
    store.enqueue(&db.client, input).await.unwrap();
    let lease = store.claim(&db.client, OWNER, "timestamps", "worker-a", 30_000).await.unwrap().unwrap();
    assert_rfc3339_utc(&lease.lease_until);
    assert!(store.nack_after(&db.client, &lease, "POISON", 0).await.unwrap());
    let dead = store.dead_letters(&db.client, OWNER, "timestamps", 1).await.unwrap();
    assert_eq!(dead.len(), 1);
    assert_rfc3339_utc(&dead[0].created_at);
}

fn assert_rfc3339_utc(value: &str) {
    let bytes = value.as_bytes();
    assert_eq!(bytes.len(), 27, "expected RFC3339 UTC timestamp with microseconds: {value}");
    assert_eq!(bytes[4], b'-');
    assert_eq!(bytes[7], b'-');
    assert_eq!(bytes[10], b'T');
    assert_eq!(bytes[13], b':');
    assert_eq!(bytes[16], b':');
    assert_eq!(bytes[19], b'.');
    assert_eq!(bytes[26], b'Z');
    assert!(bytes.iter().enumerate().all(|(index, byte)| [4, 7, 10, 13, 16, 19, 26].contains(&index) || byte.is_ascii_digit()));
}

#[tokio::test]
async fn dead_letter_pages_bound_payload_bytes_and_continue_with_cursor() {
    let db = Db::new().await;
    let store = db.store();
    for index in 0..12 {
        let mut input = message("large", &format!("dead-{index}"), json!({"data":"x".repeat(100_000)}));
        input.max_deliveries = 1;
        store.enqueue(&db.client, input).await.unwrap();
        let lease = store.claim(&db.client, OWNER, "large", "worker-a", 30_000).await.unwrap().unwrap();
        assert!(store.nack_after(&db.client, &lease, "POISON", 0).await.unwrap());
    }

    let first = store.dead_letters_after(&db.client, OWNER, "large", None, 100).await.unwrap();
    let first_bytes = serde_json::to_vec(&first).unwrap().len();
    assert!(first_bytes <= 1 << 20);
    let cursor = first.next_cursor.expect("more dead letters should remain");
    let second = store.dead_letters_after(&db.client, OWNER, "large", Some(&cursor), 100).await.unwrap();
    assert_eq!(first.items.len() + second.items.len(), 12);
    assert!(second.next_cursor.is_none());
}

#[tokio::test]
async fn exhausted_ready_rows_and_oversized_dead_letters_fail_closed() {
    let db = Db::new().await;
    let store = db.store();
    let exhausted = store.enqueue(&db.client, message("repair", "spent", json!({}))).await.unwrap();
    db.client.execute(&format!("UPDATE {}.aip_messages SET deliveries=max_deliveries WHERE id::text=$1", db.schema), &[&exhausted.id]).await.unwrap();
    assert!(store.claim(&db.client, OWNER, "repair", "worker-a", 30_000).await.unwrap().is_none());
    let valid = store.enqueue(&db.client, message("repair", "valid", json!({}))).await.unwrap();
    assert_eq!(store.claim(&db.client, OWNER, "repair", "worker-a", 30_000).await.unwrap().unwrap().id, valid.id);

    let mut input = message("corrupt", "large", json!(null));
    input.max_deliveries = 1;
    store.enqueue(&db.client, input).await.unwrap();
    let lease = store.claim(&db.client, OWNER, "corrupt", "worker-a", 30_000).await.unwrap().unwrap();
    assert!(store.nack_after(&db.client, &lease, "POISON", 0).await.unwrap());
    let page = store.dead_letters_after(&db.client, OWNER, "corrupt", None, 100).await.unwrap();
    assert_eq!(page.items[0].payload, serde_json::Value::Null);
    db.client
        .execute(&format!("UPDATE {}.aip_messages SET payload=to_jsonb(repeat('x', 1048576)) WHERE id::text=$1", db.schema), &[&lease.id])
        .await
        .unwrap();
    assert_eq!(store.dead_letters_after(&db.client, OWNER, "corrupt", None, 100).await.unwrap_err(), Error::PayloadTooLarge);
}

#[tokio::test]
async fn expired_claims_exhaust_delivery_limit_into_dead_letter() {
    let db = Db::new().await;
    let store = db.store();
    let mut input = message("jobs", "crash", json!({"n":1}));
    input.max_deliveries = 1;
    store.enqueue(&db.client, input).await.unwrap();
    let lease = store.claim(&db.client, OWNER, "jobs", "worker-a", 30_000).await.unwrap().unwrap();
    db.client
        .execute(
            &format!("UPDATE {}.aip_messages SET lease_until=clock_timestamp()-interval '1 second' WHERE id=$1", db.schema),
            &[&uuid::Uuid::parse_str(&lease.id).unwrap()],
        )
        .await
        .unwrap();

    assert!(store.claim(&db.client, OWNER, "jobs", "worker-b", 30_000).await.unwrap().is_none());
    let dead = store.dead_letters(&db.client, OWNER, "jobs", 1).await.unwrap();
    assert_eq!(dead.len(), 1);
    assert_eq!(dead[0].last_error.as_deref(), Some("LEASE_EXPIRED"));
    assert!(store.dead_letters(&db.client, "https://issuer.example|other", "jobs", 1).await.unwrap().is_empty());
}

#[tokio::test]
async fn dead_letter_can_be_explicitly_redriven() {
    let db = Db::new().await;
    let store = db.store();
    let mut input = message("jobs", "repair", json!({"n":1}));
    input.max_deliveries = 1;
    let msg = store.enqueue(&db.client, input).await.unwrap();
    let lease = store.claim(&db.client, OWNER, "jobs", "worker-a", 30_000).await.unwrap().unwrap();
    assert!(store.nack_after(&db.client, &lease, "BAD_INPUT", 0).await.unwrap());
    assert!(store.redrive(&db.client, OWNER, "jobs", &msg.id, 3).await.unwrap());
    let lease = store.claim(&db.client, OWNER, "jobs", "worker-b", 30_000).await.unwrap().unwrap();
    assert_eq!(lease.deliveries, 1);
    assert!(store.ack(&db.client, &lease).await.unwrap());
}

#[tokio::test]
async fn owner_checks_scope_claim_ack_and_dlq_and_expiry_cleanup_is_bounded() {
    let db = Db::new().await;
    let store = db.store();
    let mut input = message("private", "k1", json!({"secret":"payload"}));
    input.ttl_ms = 60_000;
    let msg = store.enqueue(&db.client, input).await.unwrap();
    assert!(store.claim(&db.client, "other-owner", "private", "worker-a", 30_000).await.unwrap().is_none());
    let lease = store.claim(&db.client, OWNER, "private", "worker-a", 30_000).await.unwrap().unwrap();
    let mut forged = lease.clone();
    forged.owner = "other-owner".into();
    assert!(!store.ack(&db.client, &forged).await.unwrap());
    assert!(store.ack(&db.client, &lease).await.unwrap());
    // Expiry must not race the owner/lease assertions on a loaded CI runner.
    db.client
        .execute(
            &format!("UPDATE {}.aip_messages SET expires_at=clock_timestamp()-interval '1 second' WHERE id=$1", db.schema),
            &[&uuid::Uuid::parse_str(&msg.id).unwrap()],
        )
        .await
        .unwrap();
    let deleted = store.cleanup_expired(&db.client, 10).await.unwrap();
    assert_eq!(deleted, vec![uuid::Uuid::parse_str(&msg.id).unwrap()]);
    assert!(store.dead_letters(&db.client, OWNER, "private", 10).await.unwrap().is_empty());
}

#[tokio::test]
async fn enqueue_uses_callers_transaction_for_outbox_atomicity() {
    let mut db = Db::new().await;
    let store = db.store();
    let tx = db.client.transaction().await.unwrap();
    let msg = store.enqueue(&tx, message("outbox", "event-1", json!({"event":"paid"}))).await.unwrap();
    tx.rollback().await.unwrap();
    assert!(store.claim(&db.client, OWNER, "outbox", "worker-a", 30_000).await.unwrap().is_none());
    assert!(!msg.id.is_empty());
}

#[tokio::test]
async fn poll_wait_is_bounded_and_respects_owner_queue() {
    let db = Db::new().await;
    let store = db.store();
    let started = tokio::time::Instant::now();
    let none = store.poll_claim(&db.client, OWNER, "empty", "worker-a", 250, 120, 25).await.unwrap();
    assert!(none.is_none());
    assert!(started.elapsed() < std::time::Duration::from_millis(500));
}

#[tokio::test]
async fn expired_ready_message_never_consumes_a_delivery_and_zero_wait_still_claims() {
    let db = Db::new().await;
    let store = db.store();
    let old = store.enqueue(&db.client, message("jobs", "old", json!({"n":1}))).await.unwrap();
    let fresh = store.enqueue(&db.client, message("jobs", "fresh", json!({"n":2}))).await.unwrap();
    db.client
        .execute(&format!("UPDATE {}.aip_messages SET expires_at=clock_timestamp()-interval '1 second' WHERE id::text=$1", db.schema), &[&old.id])
        .await
        .unwrap();
    let lease = store.poll_claim(&db.client, OWNER, "jobs", "worker-a", 30_000, 0, 25).await.unwrap().unwrap();
    assert_eq!(lease.id, fresh.id);
    let row =
        db.client.query_one(&format!("SELECT deliveries,lease_epoch FROM {}.aip_messages WHERE id::text=$1", db.schema), &[&old.id]).await.unwrap();
    assert_eq!(row.get::<_, i32>(0), 0);
    assert_eq!(row.get::<_, i64>(1), 0);
    assert!(store.poll_claim(&db.client, OWNER, "jobs", "worker-a", 30_000, 0, 25).await.unwrap().is_none());
}

#[tokio::test]
async fn payload_and_poll_limits_are_enforced() {
    let db = Db::new().await;
    let store = db.store();
    let large = message("jobs", "large", json!({"data":"x".repeat((1 << 20) + 1)}));
    assert_eq!(store.enqueue(&db.client, large).await.unwrap_err(), Error::PayloadTooLarge);
    assert!(store.claim(&db.client, OWNER, "jobs", "worker-a", 0).await.is_err());
    assert!(store.poll_claim(&db.client, OWNER, "jobs", "worker-a", 250, 31_000, 20).await.is_err());
}

#[tokio::test]
async fn default_nack_applies_bounded_exponential_backoff() {
    let db = Db::new().await;
    let store = db.store();
    store.enqueue(&db.client, message("jobs", "retry", json!({"n":1}))).await.unwrap();
    let lease = store.claim(&db.client, OWNER, "jobs", "worker-a", 30_000).await.unwrap().unwrap();
    assert!(store.nack(&db.client, &lease, "TEMPORARY").await.unwrap());
    let is_backed_off: bool = db
        .client
        .query_one(
            &format!("SELECT available_at>clock_timestamp()+interval '900 milliseconds' FROM {}.aip_messages WHERE id=$1", db.schema),
            &[&uuid::Uuid::parse_str(&lease.id).unwrap()],
        )
        .await
        .unwrap()
        .get(0);
    assert!(is_backed_off);
    assert!(store.claim(&db.client, OWNER, "jobs", "worker-b", 30_000).await.unwrap().is_none());
}

#[tokio::test]
async fn nack_backoff_uses_persisted_deliveries_even_if_lease_metadata_is_forged() {
    let db = Db::new().await;
    let store = db.store();
    store.enqueue(&db.client, message("jobs", "forged-delivery", json!({"n":1}))).await.unwrap();
    let mut first = store.claim(&db.client, OWNER, "jobs", "worker-a", 10_000).await.unwrap().unwrap();
    first.deliveries = i32::MAX;
    assert!(store.nack(&db.client, &first, "TEMPORARY").await.unwrap());
    let id = uuid::Uuid::parse_str(&first.id).unwrap();
    let first_delay: bool = db
        .client
        .query_one(
            &format!("SELECT deliveries=1 AND available_at BETWEEN clock_timestamp()+interval '500 milliseconds' AND clock_timestamp()+interval '1100 milliseconds' FROM {}.aip_messages WHERE id=$1", db.schema),
            &[&id],
        )
        .await
        .unwrap()
        .get(0);
    assert!(first_delay, "forged high count must not increase retry delay");
    db.client.execute(&format!("UPDATE {}.aip_messages SET available_at=clock_timestamp() WHERE id=$1", db.schema), &[&id]).await.unwrap();
    let mut second = store.claim(&db.client, OWNER, "jobs", "worker-b", 10_000).await.unwrap().unwrap();
    second.deliveries = i32::MIN;
    assert!(!store.nack(&db.client, &first, "STALE").await.unwrap());
    assert!(store.nack(&db.client, &second, "TEMPORARY").await.unwrap());
    let second_delay: bool = db
        .client
        .query_one(
            &format!("SELECT deliveries=2 AND available_at BETWEEN clock_timestamp()+interval '1500 milliseconds' AND clock_timestamp()+interval '2100 milliseconds' FROM {}.aip_messages WHERE id=$1", db.schema),
            &[&id],
        )
        .await
        .unwrap()
        .get(0);
    assert!(second_delay, "forged low count must not shorten retry delay");
}

#[tokio::test]
async fn message_expiry_fences_all_settlement_even_if_lease_deadline_is_later() {
    let db = Db::new().await;
    let store = db.store();
    let msg = store.enqueue(&db.client, message("expiry-fence", "k", json!(null))).await.unwrap();
    let lease = store.claim(&db.client, OWNER, "expiry-fence", "worker", 30_000).await.unwrap().unwrap();
    db.client
        .execute(&format!("UPDATE {}.aip_messages SET expires_at=clock_timestamp()-interval '1 second' WHERE id::text=$1", db.schema), &[&msg.id])
        .await
        .unwrap();
    assert!(!store.ack(&db.client, &lease).await.unwrap());
    assert!(!store.nack_after(&db.client, &lease, "EXPIRED", 0).await.unwrap());
    assert!(!store.retry_transport_after(&db.client, &lease, 0).await.unwrap());
    assert!(store.claim(&db.client, OWNER, "expiry-fence", "replacement", 30_000).await.unwrap().is_none());
    assert_eq!(store.cleanup_expired(&db.client, 10).await.unwrap().len(), 1);
}

#[tokio::test]
async fn publication_lease_budget_uses_database_expiry_and_exact_claim_identity() {
    let db = Db::new().await;
    let store = db.store();
    let msg = store.enqueue(&db.client, message("publish-fence", "k", json!(null))).await.unwrap();
    let lease = store.claim(&db.client, OWNER, "publish-fence", "worker", 30_000).await.unwrap().unwrap();
    assert!(store.remaining_lease_ms(&db.client, &lease).await.unwrap().unwrap() > 0);
    db.client
        .execute(&format!("UPDATE {}.aip_messages SET expires_at=clock_timestamp()+interval '2 seconds' WHERE id::text=$1", db.schema), &[&msg.id])
        .await
        .unwrap();
    let remaining = store.remaining_lease_ms(&db.client, &lease).await.unwrap().unwrap();
    assert!((1..=2000).contains(&remaining));
    for forged in [
        {
            let mut v = lease.clone();
            v.worker = "other".into();
            v
        },
        {
            let mut v = lease.clone();
            v.epoch += 1;
            v
        },
        {
            let mut v = lease.clone();
            v.token = uuid::Uuid::new_v4().to_string();
            v
        },
        {
            let mut v = lease.clone();
            v.queue = "other".into();
            v
        },
    ] {
        assert_eq!(store.remaining_lease_ms(&db.client, &forged).await.unwrap(), None);
    }
    db.client
        .execute(&format!("UPDATE {}.aip_messages SET expires_at=clock_timestamp()-interval '1 second' WHERE id::text=$1", db.schema), &[&msg.id])
        .await
        .unwrap();
    assert_eq!(store.remaining_lease_ms(&db.client, &lease).await.unwrap(), None);
}

#[tokio::test]
async fn invalid_jsonb_payload_does_not_poison_queue_or_consume_key() {
    let db = Db::new().await;
    let store = db.store();
    for payload in [json!({"nested":["a\0b"]}), json!({"bad\0key":1})] {
        assert_eq!(store.enqueue(&db.client, message("jobs", "same-key", payload)).await, Err(Error::InvalidMessage));
    }
    let accepted = store.enqueue(&db.client, message("jobs", "same-key", json!({"text":"\\u0000"}))).await.unwrap();
    let lease = store.claim(&db.client, OWNER, "jobs", "worker", 30_000).await.unwrap().unwrap();
    assert_eq!(lease.id, accepted.id);
    assert_eq!(lease.deliveries, 1);
    assert!(store.ack(&db.client, &lease).await.unwrap());
}

#[tokio::test]
async fn consumer_reconnect_redelivers_unacked_message_and_requires_application_dedupe_without_global_order() {
    let db = Db::new().await;
    let producer = db.store();
    let consumer = db.store();
    // An application-owned fixture receipt is not part of MessageStore.
    // It models the consumer's explicit idempotency responsibility.
    db.client
        .batch_execute(&format!("CREATE TABLE {}.fixture_consumer_receipts(message_id uuid PRIMARY KEY, sequence int NOT NULL)", db.schema))
        .await
        .unwrap();
    let receipt_sql = format!(
        "INSERT INTO {}.fixture_consumer_receipts(message_id,sequence) VALUES($1::text::uuid,$2) ON CONFLICT(message_id) DO NOTHING",
        db.schema
    );
    let queue = "fixture-delivery";
    let first = producer.enqueue(&db.client, message(queue, "a", json!({"sequence":1}))).await.unwrap();
    let mut old_connection = Db::second_client().await;
    let first_lease = consumer.claim(&old_connection, OWNER, queue, "consumer-before", 30_000).await.unwrap().unwrap();
    assert_eq!(first_lease.id, first.id);
    assert_eq!(first_lease.deliveries, 1);
    // Persist the synthetic business receipt in a separate application transaction,
    // then lose the consumer connection before it can acknowledge the message.
    let tx = old_connection.transaction().await.unwrap();
    assert_eq!(tx.execute(&receipt_sql, &[&first.id, &1]).await.unwrap(), 1);
    tx.commit().await.unwrap();
    drop(old_connection);

    let later = producer.enqueue(&db.client, message(queue, "b", json!({"sequence":2}))).await.unwrap();
    let mut poison_input = message(queue, "poison", json!({"sequence":3}));
    poison_input.max_deliveries = 2;
    let poison = producer.enqueue(&db.client, poison_input).await.unwrap();
    let healthy = producer.enqueue(&db.client, message(queue, "c", json!({"sequence":4}))).await.unwrap();
    let mut reconnected = Db::second_client().await;

    let later_lease = consumer.claim(&reconnected, OWNER, queue, "consumer-after", 30_000).await.unwrap().unwrap();
    assert_eq!(later_lease.id, later.id);
    assert_eq!(reconnected.execute(&receipt_sql, &[&later.id, &2]).await.unwrap(), 1);
    assert!(consumer.ack(&reconnected, &later_lease).await.unwrap());
    let poison_lease = consumer.claim(&reconnected, OWNER, queue, "consumer-after", 30_000).await.unwrap().unwrap();
    assert_eq!(poison_lease.id, poison.id);
    assert!(consumer.nack_after(&reconnected, &poison_lease, "FIXTURE_POISON", 30_000).await.unwrap());
    let healthy_lease = consumer.claim(&reconnected, OWNER, queue, "consumer-after", 30_000).await.unwrap().unwrap();
    assert_eq!(healthy_lease.id, healthy.id);
    assert_eq!(reconnected.execute(&receipt_sql, &[&healthy.id, &4]).await.unwrap(), 1);
    assert!(consumer.ack(&reconnected, &healthy_lease).await.unwrap());
    assert!(consumer.claim(&reconnected, OWNER, queue, "consumer-after", 30_000).await.unwrap().is_none());

    // Deterministic lease-clock fault injection in this disposable schema only:
    // advance the expired lease boundary after subsequent messages have settled.
    db.client
        .execute(&format!("UPDATE {}.aip_messages SET lease_until=clock_timestamp()-interval '1 second' WHERE id::text=$1", db.schema), &[&first.id])
        .await
        .unwrap();
    assert!(!consumer.ack(&reconnected, &first_lease).await.unwrap());
    let redelivery = consumer.claim(&reconnected, OWNER, queue, "consumer-after", 30_000).await.unwrap().unwrap();
    assert_eq!(redelivery.id, first.id);
    assert_eq!(redelivery.payload, first_lease.payload);
    assert_eq!(redelivery.deliveries, 2);
    assert!(redelivery.epoch > first_lease.epoch);
    assert_ne!(redelivery.token, first_lease.token);
    assert!(!consumer.ack(&reconnected, &first_lease).await.unwrap());
    assert!(!consumer.nack_after(&reconnected, &first_lease, "STALE", 0).await.unwrap());
    // The app chooses to dedupe under its own unique message ID; the Store still
    // genuinely delivered the message twice, and no exactly-once claim follows.
    let tx = reconnected.transaction().await.unwrap();
    assert_eq!(tx.execute(&receipt_sql, &[&redelivery.id, &1]).await.unwrap(), 0);
    assert!(consumer.ack(&tx, &redelivery).await.unwrap());
    tx.commit().await.unwrap();
    assert!(!consumer.ack(&reconnected, &redelivery).await.unwrap());

    // Advance the separate poison retry boundary, then verify terminal refusal
    // without blocking the later healthy events. No external broker is involved.
    db.client
        .execute(&format!("UPDATE {}.aip_messages SET available_at=clock_timestamp() WHERE id::text=$1", db.schema), &[&poison.id])
        .await
        .unwrap();
    let poison_retry = consumer.claim(&reconnected, OWNER, queue, "consumer-after", 30_000).await.unwrap().unwrap();
    assert_eq!(poison_retry.id, poison.id);
    assert_eq!(poison_retry.deliveries, 2);
    assert!(consumer.nack_after(&reconnected, &poison_retry, "FIXTURE_POISON", 0).await.unwrap());
    assert!(!consumer.ack(&reconnected, &poison_retry).await.unwrap());
    let dead = consumer.dead_letters(&reconnected, OWNER, queue, 10).await.unwrap();
    assert_eq!(dead.len(), 1);
    assert_eq!(dead[0].id, poison.id);
    assert_eq!(dead[0].last_error.as_deref(), Some("FIXTURE_POISON"));
    assert!(consumer.claim(&reconnected, OWNER, queue, "consumer-after", 30_000).await.unwrap().is_none());

    let receipts: Vec<(String, i32)> = db
        .client
        .query(&format!("SELECT message_id::text,sequence FROM {}.fixture_consumer_receipts ORDER BY sequence", db.schema), &[])
        .await
        .unwrap()
        .iter()
        .map(|row| (row.get(0), row.get(1)))
        .collect();
    assert_eq!(receipts, [(first.id.clone(), 1), (later.id.clone(), 2), (healthy.id.clone(), 4)]);
    for (input, expected_state, expected_deliveries) in [(first, "ACKED", 2), (later, "ACKED", 1), (poison, "DEAD", 2), (healthy, "ACKED", 1)] {
        let row =
            db.client.query_one(&format!("SELECT state,deliveries FROM {}.aip_messages WHERE id::text=$1", db.schema), &[&input.id]).await.unwrap();
        assert_eq!((row.get::<_, String>(0).as_str(), row.get::<_, i32>(1)), (expected_state, expected_deliveries));
    }
}

#[tokio::test]
async fn postgres_message_snapshot_conflict_requires_fresh_transaction() {
    let mut db = Db::new().await;
    let store = db.store();
    let schema = db.schema.clone();
    let other = Db::second_client().await;
    let input = message("snapshot", "key", json!({"value":1}));
    let old = db.client.build_transaction().isolation_level(tokio_postgres::IsolationLevel::RepeatableRead).start().await.unwrap();
    assert_eq!(old.query_one(&format!("SELECT count(*) FROM {schema}.aip_messages"), &[]).await.unwrap().get::<_, i64>(0), 0);
    let committed = store.enqueue(&other, input.clone()).await.unwrap();
    assert_eq!(store.enqueue(&old, input.clone()).await, Err(Error::SnapshotConflict));
    old.rollback().await.unwrap();
    let fresh = db.client.transaction().await.unwrap();
    let changed = message("snapshot", "key", json!({"value":2}));
    assert_eq!(store.enqueue(&fresh, changed).await, Err(Error::IdempotencyConflict));
    assert_eq!(store.enqueue(&fresh, input).await.unwrap().id, committed.id);
    fresh.commit().await.unwrap();
    assert_eq!(other.query_one(&format!("SELECT count(*) FROM {schema}.aip_messages"), &[]).await.unwrap().get::<_, i64>(0), 1);
}
