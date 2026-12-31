use aip_execution::messages::{Error, MessageLease, MessageStore, NewMessage};
use serde_json::{json, Value};
use tokio_postgres::GenericClient;

type Result<T> = std::result::Result<T, &'static str>;
fn error(e: Error) -> &'static str {
    match e {
        Error::IdempotencyConflict => "WIRE.IDEMPOTENCY_MISMATCH",
        Error::Database(_) => crate::durable::db_error(()),
        Error::SnapshotConflict | Error::DeadlockConflict => crate::durable::request_conflict(),
        Error::PayloadTooLarge => "WIRE.PAYLOAD_TOO_LARGE",
        _ => "WIRE.BAD_VALUE",
    }
}
fn number(body: &Value, key: &str, default: i64, min: i64, max: i64) -> Result<i64> {
    body.get(key).map_or(Ok(default), |v| v.as_i64().filter(|n| (*n >= min) && (*n <= max)).ok_or("WIRE.BAD_VALUE"))
}
fn text<'a>(body: &'a Value, key: &str) -> Result<&'a str> {
    body[key].as_str().ok_or("WIRE.BAD_REQUEST")
}
fn shape(body: &Value, required: &[&str], optional: &[&str]) -> Result<()> {
    if !body.as_object().is_some_and(|o| {
        required.iter().all(|k| o.contains_key(*k)) && o.keys().all(|k| required.contains(&k.as_str()) || optional.contains(&k.as_str()))
    }) {
        return Err("WIRE.BAD_REQUEST");
    }
    Ok(())
}

fn check_quota(count: i64, bytes: i64, replay: Option<bool>, payload_bytes: i64) -> Result<()> {
    if count < 0 || bytes < 0 || (count == 0) != replay.is_none() || (count == 0 && bytes != 0) {
        return Err("WIRE.DB_UNAVAILABLE");
    }
    if replay != Some(true) && (count >= 1000 || bytes.saturating_add(payload_bytes) > 64 * 1024 * 1024) {
        return Err("WIRE.QUOTA_EXCEEDED");
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn publish(
    db: &impl GenericClient,
    schema: &str,
    owner: &str,
    queue: &str,
    key: &str,
    payload: Value,
    delay_ms: i64,
    ttl_ms: i64,
    max_deliveries: i32,
) -> Result<Value> {
    // Validate the schema before interpolating it into the quota query.
    let store = MessageStore::new(schema).map_err(error)?;
    db.query_one("SELECT pg_advisory_xact_lock(1095323727,hashtext($1))", &[&format!("{schema}:{owner}")]).await.map_err(crate::durable::db_error)?;
    let row=db.query_one(&format!("SELECT count(*)::bigint,COALESCE(sum(octet_length(payload::text)),0)::bigint, bool_or(queue=$2 AND idempotency_key=$3) FROM {schema}.aip_messages WHERE owner=$1 AND expires_at>clock_timestamp()"),&[&owner,&queue,&key]).await.map_err(crate::durable::db_error)?;
    let count: i64 = row.try_get(0).map_err(crate::durable::db_error)?;
    let bytes: i64 = row.try_get(1).map_err(crate::durable::db_error)?;
    let replay: Option<bool> = row.try_get(2).map_err(crate::durable::db_error)?;
    check_quota(count, bytes, replay, payload.to_string().len() as i64)?;
    let message = store
        .enqueue(db, NewMessage { owner: owner.into(), queue: queue.into(), key: key.into(), payload, delay_ms, ttl_ms, max_deliveries })
        .await
        .map_err(error)?;
    Ok(json!({"message":message}))
}

pub(crate) async fn handle(
    db: &impl GenericClient,
    rt: &crate::server::Runtime,
    facts: &Value,
    schema: &str,
    owner: &str,
    path: &str,
    body: &Value,
) -> Result<Value> {
    if !rt.infrastructure.messaging {
        return Err("WIRE.NOT_EXPOSED");
    }
    match path {
        "/messages/enqueue" if !rt.infrastructure.client_publish => return Err("WIRE.NOT_EXPOSED"),
        "/messages/claim" | "/messages/ack" | "/messages/nack" | "/messages/dead" | "/messages/redrive" if !rt.infrastructure.client_consume => {
            return Err("WIRE.NOT_EXPOSED");
        }
        "/messages/enqueue" | "/messages/claim" | "/messages/ack" | "/messages/nack" | "/messages/dead" | "/messages/redrive" => {}
        _ => return Err("WIRE.NOT_FOUND"),
    }
    let queue = text(body, "queue")?;
    if !spike_v1_fixture::jobs::job_holds(facts, &format!("messages.{queue}")) {
        return Err("WIRE.NOT_EXPOSED");
    }
    let store = MessageStore::new(schema).map_err(error)?;
    let mut out = match path {
        "/messages/enqueue" => {
            shape(body, &["queue", "key", "payload"], &["delayMs", "ttlMs", "maxDeliveries"])?;
            publish(
                db,
                schema,
                owner,
                queue,
                text(body, "key")?,
                body["payload"].clone(),
                number(body, "delayMs", 0, 0, 86_400_000)?,
                number(body, "ttlMs", 86_400_000, 1, 86_400_000)?,
                number(body, "maxDeliveries", 3, 1, 100)? as i32,
            )
            .await?
        }
        "/messages/claim" => {
            shape(body, &["queue", "worker"], &["leaseMs"])?;
            json!({"lease":store.claim(db,owner,queue,text(body,"worker")?,number(body,"leaseMs",30_000,100,300_000)?).await.map_err(error)?})
        }
        "/messages/ack" | "/messages/nack" => {
            shape(body, &["queue", "lease"], if path.ends_with("nack") { &["error"] } else { &[] })?;
            let mut lease: MessageLease = serde_json::from_value(body["lease"].clone()).map_err(|_| "WIRE.BAD_REQUEST")?;
            lease.owner = owner.into();
            lease.queue = queue.into();
            if path.ends_with("/ack") {
                json!({"acknowledged":store.ack(db,&lease).await.map_err(error)?})
            } else {
                json!({"released":store.nack(db,&lease,body.get("error").map_or(Ok("WIRE.CONSUMER_FAILED"),|v|v.as_str().ok_or("WIRE.BAD_REQUEST"))?).await.map_err(error)?})
            }
        }
        "/messages/dead" => {
            shape(body, &["queue"], &["limit", "after"])?;
            serde_json::to_value(
                store
                    .dead_letters_after(
                        db,
                        owner,
                        queue,
                        body.get("after").map(|v| v.as_str().ok_or("WIRE.BAD_REQUEST")).transpose()?,
                        number(body, "limit", 100, 1, 100)?,
                    )
                    .await
                    .map_err(error)?,
            )
            .map_err(|_| "WIRE.INTERNAL")?
        }
        "/messages/redrive" => {
            shape(body, &["queue", "id"], &["maxDeliveries"])?;
            json!({"redriven":store.redrive(db,owner,queue,text(body,"id")?,number(body,"maxDeliveries",3,1,100)? as i32).await.map_err(error)?})
        }
        _ => return Err("WIRE.NOT_FOUND"),
    };
    out["ok"] = json!(true);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_refuses_inconsistent_metadata_without_rejecting_valid_replays() {
        let cap = 64 * 1024 * 1024;
        assert_eq!(check_quota(0, 0, None, 1), Ok(()));
        assert_eq!(check_quota(999, cap - 1, Some(false), 1), Ok(()));
        assert_eq!(check_quota(999, cap, Some(false), 1), Err("WIRE.QUOTA_EXCEEDED"));
        assert_eq!(check_quota(1000, 0, Some(false), 1), Err("WIRE.QUOTA_EXCEEDED"));
        assert_eq!(check_quota(1000, cap, Some(true), 1), Ok(()));
        assert_eq!(check_quota(1, i64::MAX, Some(false), 1), Err("WIRE.QUOTA_EXCEEDED"));
        for (count, bytes, replay) in [(-1, 0, None), (0, -1, None), (0, 1, None), (1, 0, None), (0, 0, Some(true))] {
            assert_eq!(check_quota(count, bytes, replay, 1), Err("WIRE.DB_UNAVAILABLE"));
        }
    }
}
