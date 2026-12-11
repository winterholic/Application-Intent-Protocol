//! Internal natural-key write reuses the same transaction and journal as direct SQL writes.
use serde_json::json;
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect_with_url, id_wire::IdWire, plan::Caller, sqlgen};
use spike_v3_write::conflict::UpsertSpec;
use spike_v6_transport::{handle, handle_internal_upsert};

const DB: &str = aip_test_support::test_database_url!();
const SPEC: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Counter {
  fields { id: Id; owner: Member; code: Text(1..20); hits: Int(0..100) }
  rows read when owner = actor
  unique owner, code
  expose create { allow owner = actor; fields owner, code, hits }
  transition bump { from true; allow owner = actor; to hits = hits + 1 }
  expose apply bump { target id; bulk maxRows 1 }
}
"#;

#[tokio::test]
async fn internal_upsert_journal_replays_once_and_cannot_be_replayed_by_public_apply() {
    // The SQL generator binds one schema per process. Each exercise drops
    // its schema before the next wire recreates it with fresh tables.
    for wire in [IdWire::Legacy, IdWire::DecimalString, IdWire::SafeNumber] {
        exercise_journal(wire).await;
    }
}

async fn exercise_journal(wire: IdWire) {
    let schema = format!("aip_internal_upsert_{}", std::process::id());
    sqlgen::set_schema(&schema);
    let facts = load_str(SPEC, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let mut db = connect_with_url(DB).await.unwrap();
    for statement in sqlgen::create_ddl(&facts).unwrap() {
        db.batch_execute(&statement).await.unwrap();
    }
    spike_v6_transport::prepare(&db).await;
    db.batch_execute(&format!("INSERT INTO {schema}.member(id) VALUES (1),(2)")).await.unwrap();
    let spec = UpsertSpec { resource: "Counter", key: &["owner", "code"], transition: "bump" };
    let caller = Caller { actor_id: Some(1), now: "2026-12-11T00:00:00Z".into() };
    let other = Caller { actor_id: Some(2), now: caller.now.clone() };
    let owner = |id: i64| if wire == IdWire::SafeNumber { json!(id) } else { json!(id.to_string()) };
    let candidate = json!({"owner":owner(1),"code":"sku","hits":0});
    let changed = json!({"owner":owner(1),"code":"sku","hits":1});
    let update = serde_json::Map::new();
    let values = candidate.as_object().unwrap();
    let first = handle_internal_upsert(&mut db, &facts, &spec, values, &update, &caller, wire, "create").await;
    assert_eq!(first["ok"], true, "{first}");
    let replay = handle_internal_upsert(&mut db, &facts, &spec, values, &update, &caller, wire, "create").await;
    assert_eq!(replay["replayed"], true, "{replay}");
    assert_eq!(first["created"], replay["created"]);
    let second = handle_internal_upsert(&mut db, &facts, &spec, values, &update, &caller, wire, "update").await;
    assert_eq!(second["changed"], json!([first["created"]]), "{second}");
    let replay = handle_internal_upsert(&mut db, &facts, &spec, values, &update, &caller, wire, "update").await;
    assert_eq!(replay["replayed"], true, "{replay}");
    let mismatch = handle_internal_upsert(&mut db, &facts, &spec, changed.as_object().unwrap(), &update, &caller, wire, "update").await;
    assert_eq!(mismatch["code"], "WIRE.IDEMPOTENCY_MISMATCH", "{mismatch}");
    let refused = handle_internal_upsert(&mut db, &facts, &spec, values, &update, &other, wire, "update").await;
    // The referenced owner is hidden from the other principal, so the existing
    // reference-visibility gate must reject before the create allow predicate.
    assert_eq!(refused["code"], "WIRE.MISSING_TARGET", "{refused}");
    let stored: String = db.query_one(&format!("SELECT request FROM {schema}.aip_idem WHERE key='update'"), &[]).await.unwrap().get(0);
    let request: serde_json::Value = serde_json::from_str(&stored).unwrap();
    let public_status = handle(&mut db, &facts, "/status", &json!({"key":"update","request":request}), &caller, wire).await;
    assert_eq!(public_status["code"], "WIRE.NOT_FOUND", "{public_status}");
    let public = handle(&mut db, &facts, "/apply", &json!({"key":"update","request":request}), &caller, wire).await;
    assert_eq!(public["ok"], false, "{public}");
    assert!(public["replayed"].is_null(), "{public}");
    // Competing connections must settle a single result for the same update key.
    let mut peer = connect_with_url(DB).await.unwrap();
    let (left, right) = tokio::join!(
        handle_internal_upsert(&mut db, &facts, &spec, values, &update, &caller, wire, "race"),
        handle_internal_upsert(&mut peer, &facts, &spec, values, &update, &caller, wire, "race")
    );
    assert_eq!(left["ok"], true, "{left}");
    assert_eq!(right["ok"], true, "{right}");
    assert_ne!(left["replayed"] == true, right["replayed"] == true);
    assert_eq!(left["changed"], right["changed"]);
    // The same key is independent for another authorized actor with its own natural key.
    let other_candidate = json!({"owner":owner(2),"code":"sku","hits":0});
    let other_values = other_candidate.as_object().unwrap();
    let own = handle_internal_upsert(&mut db, &facts, &spec, other_values, &update, &other, wire, "update").await;
    assert_eq!(own["ok"], true, "{own}");
    assert_ne!(own["created"], first["created"]);
    let own_replay = handle_internal_upsert(&mut db, &facts, &spec, other_values, &update, &other, wire, "update").await;
    assert_eq!(own_replay["replayed"], true, "{own_replay}");
    assert_eq!(own_replay["created"], own["created"]);
    let row = db.query_one(&format!("SELECT count(*),sum(hits)::bigint FROM {schema}.counter WHERE owner_id=1"), &[]).await.unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1)), (1, 2));
    let row = db.query_one(&format!("SELECT count(*),sum(hits)::bigint FROM {schema}.counter WHERE owner_id=2"), &[]).await.unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1)), (1, 0));
    let count: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.aip_idem"), &[]).await.unwrap().get(0);
    assert_eq!(count, 4, "rejections must not settle journal claims");
    // Different idempotency keys contend for a previously absent natural key.
    // Exactly one request creates it; the other must update that same row.
    let fresh = json!({"owner":owner(1),"code":"fresh","hits":0});
    let fresh_values = fresh.as_object().unwrap();
    let (left, right) = tokio::join!(
        handle_internal_upsert(&mut db, &facts, &spec, fresh_values, &update, &caller, wire, "fresh-left"),
        handle_internal_upsert(&mut peer, &facts, &spec, fresh_values, &update, &caller, wire, "fresh-right")
    );
    assert_eq!(left["ok"], true, "{left}");
    assert_eq!(right["ok"], true, "{right}");
    let (created, updated) = if left.get("created").is_some() { (&left, &right) } else { (&right, &left) };
    assert!(!created["created"].is_null(), "{created}");
    assert_eq!(updated["changed"], json!([created["created"]]), "{updated}");
    let row = db.query_one(&format!("SELECT count(*),sum(hits)::bigint FROM {schema}.counter WHERE owner_id=1 AND code='fresh'"), &[]).await.unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1)), (1, 1));
    // A rejected transition must roll back its journal claim, permitting the
    // same request key to be used for a corrected candidate.
    db.batch_execute(&format!("UPDATE {schema}.counter SET hits=100 WHERE owner_id=1 AND code='fresh'")).await.unwrap();
    let failed = handle_internal_upsert(&mut db, &facts, &spec, fresh_values, &update, &caller, wire, "recover").await;
    assert_eq!(failed["code"], "WIRE.BAD_VALUE", "{failed}");
    let count: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.aip_idem WHERE key='recover'"), &[]).await.unwrap().get(0);
    assert_eq!(count, 0, "failed transition must roll back its journal claim");
    let corrected = json!({"owner":owner(1),"code":"corrected","hits":0});
    let recovered = handle_internal_upsert(&mut db, &facts, &spec, corrected.as_object().unwrap(), &update, &caller, wire, "recover").await;
    assert_eq!(recovered["ok"], true, "{recovered}");
    let row = db.query_one(&format!("SELECT hits FROM {schema}.counter WHERE owner_id=1 AND code='fresh'"), &[]).await.unwrap();
    assert_eq!(row.get::<_, i64>(0), 100);
    let count: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.aip_idem"), &[]).await.unwrap().get(0);
    assert_eq!(count, 7, "one settlement per successful key");
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
