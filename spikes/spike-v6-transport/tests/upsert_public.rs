//! DATA-21 on PostgreSQL: the public `{"upsert": ..}` request through the real /apply handler. Concurrent requests,
//! cross-tenant conflicts, authorization of both paths and rollback are checked against the database.
use futures_util::future::join_all;
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect_with_url, id_wire::IdWire, plan::Caller, sqlgen};
use spike_v6_transport::handle;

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
  expose upsert { key owner, code; onConflict bump }
}
resource Slug {
  fields { id: Id; owner: Member; slug: Text(1..20); tag: Text(1..20); hits: Int(0..100) }
  rows read when owner = actor
  unique slug
  unique owner, tag
  expose create { allow owner = actor; fields owner, slug, tag, hits }
  transition bump { from hits < 2; allow owner = actor; to hits = hits + 1 }
  expose apply bump { target id; bulk maxRows 1 }
  expose upsert { key slug; onConflict bump }
}
resource Plain {
  fields { id: Id; owner: Member; code: Text(1..20) }
  rows read when owner = actor
  unique owner, code
  expose create { allow owner = actor; fields owner, code }
}
"#;

fn owner(wire: IdWire, id: i64) -> Value {
    if wire == IdWire::SafeNumber {
        json!(id)
    } else {
        json!(id.to_string())
    }
}

async fn apply(db: &mut tokio_postgres::Client, facts: &Value, caller: &Caller, wire: IdWire, key: &str, request: Value) -> Value {
    handle(db, facts, "/apply", &json!({"key":key,"request":request}), caller, wire).await
}

/// Hot-row contention may exhaust the server's bounded retries. WIRE.CONFLICT is retryable with the same key, so the client does.
async fn apply_retrying(db: &mut tokio_postgres::Client, facts: &Value, caller: &Caller, wire: IdWire, key: &str, request: Value) -> Value {
    for attempt in 0..40 {
        let result = apply(db, facts, caller, wire, key, request.clone()).await;
        if result["code"] != "WIRE.CONFLICT" {
            return result;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5 * (attempt + 1))).await;
    }
    panic!("conflict never settled");
}

#[tokio::test]
async fn public_upsert_is_atomic_authorized_and_tenant_safe() {
    for wire in [IdWire::Legacy, IdWire::DecimalString, IdWire::SafeNumber] {
        exercise(wire).await;
    }
}

async fn exercise(wire: IdWire) {
    let schema = format!("aip_public_upsert_{}", std::process::id());
    sqlgen::set_schema(&schema);
    let facts = load_str(SPEC, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let mut db = connect_with_url(DB).await.unwrap();
    for statement in sqlgen::create_ddl(&facts).unwrap() {
        db.batch_execute(&statement).await.unwrap();
    }
    spike_v6_transport::prepare(&db).await;
    db.batch_execute(&format!("INSERT INTO {schema}.member(id) VALUES (1),(2)")).await.unwrap();
    let one = Caller { actor_id: Some(1), now: "2026-12-26T00:00:00Z".into() };
    let two = Caller { actor_id: Some(2), now: one.now.clone() };
    let anonymous = Caller { actor_id: None, now: one.now.clone() };
    let counter = |id: i64, code: &str| json!({"upsert":"Counter","values":{"owner":owner(wire, id),"code":code,"hits":0}});

    // First request creates, the next one with a new idempotency key updates the same row, and a retry replays.
    let created = apply(&mut db, &facts, &one, wire, "c1", counter(1, "sku")).await;
    assert_eq!((created["ok"].clone(), created["outcome"].clone()), (json!(true), json!("created")), "{created}");
    assert_eq!(created["tags"], json!(["Counter"]));
    let updated = apply(&mut db, &facts, &one, wire, "c2", counter(1, "sku")).await;
    assert_eq!(updated["outcome"], "updated", "{updated}");
    assert_eq!(updated["id"], created["id"]);
    assert_eq!(updated["changed"], json!([created["id"]]));
    let replay = apply(&mut db, &facts, &one, wire, "c2", counter(1, "sku")).await;
    assert_eq!(replay["replayed"], true, "{replay}");
    assert_eq!(replay["outcome"], "updated");
    let mismatch = apply(&mut db, &facts, &one, wire, "c2", counter(1, "other")).await;
    assert_eq!(mismatch["code"], "WIRE.IDEMPOTENCY_MISMATCH", "{mismatch}");
    let row = db.query_one(&format!("SELECT count(*), max(hits)::bigint FROM {schema}.counter WHERE owner_id=1 AND code='sku'"), &[]).await.unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, Option<i64>>(1)), (1, Some(1)));

    // Many simultaneous requests for one absent key on separate connections: exactly one creates, the rest update.
    let mut clients = vec![];
    for _ in 0..6 {
        clients.push(connect_with_url(DB).await.unwrap());
    }
    let results = join_all(clients.iter_mut().enumerate().map(|(i, client)| {
        let (facts, one) = (&facts, &one);
        let request = counter(1, "race");
        async move { apply_retrying(client, facts, one, wire, &format!("race-{i}"), request).await }
    }))
    .await;
    for result in &results {
        assert_eq!(result["ok"], true, "{result}");
    }
    let creators = results.iter().filter(|r| r["outcome"] == "created").count();
    assert_eq!(creators, 1, "{results:?}");
    let ids: std::collections::BTreeSet<String> = results.iter().map(|r| r["id"].to_string()).collect();
    assert_eq!(ids.len(), 1, "every request must resolve to the same row: {results:?}");
    let row = db.query_one(&format!("SELECT count(*), max(hits)::bigint FROM {schema}.counter WHERE owner_id=1 AND code='race'"), &[]).await.unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, Option<i64>>(1)), (1, Some(5)), "one row, five updates");

    // A request key is never reused for a different natural key; two actors may use the same code independently.
    let own = apply(&mut db, &facts, &two, wire, "c1", counter(2, "sku")).await;
    assert_eq!(own["outcome"], "created", "{own}");
    assert_ne!(own["id"], created["id"]);

    // Cross-tenant: slug is unique across all tenants. Another tenant sees only a generic conflict and changes nothing.
    let slug = |id: i64, slug: &str, tag: &str| json!({"upsert":"Slug","values":{"owner":owner(wire, id),"slug":slug,"tag":tag,"hits":0}});
    let mine = apply(&mut db, &facts, &one, wire, "s1", slug(1, "taken", "t1")).await;
    assert_eq!(mine["outcome"], "created", "{mine}");
    let stolen = apply(&mut db, &facts, &two, wire, "s2", slug(2, "taken", "t2")).await;
    assert_eq!((stolen["ok"].clone(), stolen["code"].clone()), (json!(false), json!("WIRE.ALREADY_EXISTS")), "{stolen}");
    assert!(stolen.get("id").is_none() && stolen.get("outcome").is_none(), "{stolen}");
    let row = db.query_one(&format!("SELECT owner_id, hits::bigint, tag FROM {schema}.slug WHERE slug='taken'"), &[]).await.unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1), row.get::<_, String>(2)), (1, 0, "t1".to_string()));
    let count: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.slug"), &[]).await.unwrap().get(0);
    assert_eq!(count, 1);
    // The same request is idempotent, and the refusal did not settle a journal entry.
    let again = apply(&mut db, &facts, &two, wire, "s2", slug(2, "taken", "t2")).await;
    assert_eq!(again["code"], "WIRE.ALREADY_EXISTS", "{again}");
    // Supplying the other tenant as owner does not turn the call into an update of their row.
    let forged = apply(&mut db, &facts, &two, wire, "s3", slug(1, "taken", "t1")).await;
    assert_eq!(forged["ok"], false, "{forged}");
    assert_ne!(forged["outcome"], "updated");
    let hits: i64 = db.query_one(&format!("SELECT hits::bigint FROM {schema}.slug WHERE slug='taken'"), &[]).await.unwrap().get(0);
    assert_eq!(hits, 0);
    let anon = apply(&mut db, &facts, &anonymous, wire, "s4", slug(1, "taken", "t1")).await;
    assert_eq!(anon["ok"], false, "{anon}");

    // A conflict on another unique constraint is not an update of the row the declared key points to.
    let other = apply(&mut db, &facts, &one, wire, "s5", slug(1, "second", "t1")).await;
    assert_eq!((other["ok"].clone(), other["code"].clone()), (json!(false), json!("WIRE.ALREADY_EXISTS")), "{other}");
    let hits: i64 = db.query_one(&format!("SELECT hits::bigint FROM {schema}.slug WHERE slug='taken'"), &[]).await.unwrap().get(0);
    assert_eq!(hits, 0);

    // Two tenants racing for one global slug: one creates it, the other only sees the generic conflict and never updates it.
    let (mut left, mut right) = (connect_with_url(DB).await.unwrap(), connect_with_url(DB).await.unwrap());
    let (a, b) = tokio::join!(
        apply_retrying(&mut left, &facts, &one, wire, "slug-race-1", slug(1, "contested", "r1")),
        apply_retrying(&mut right, &facts, &two, wire, "slug-race-2", slug(2, "contested", "r2"))
    );
    let outcomes =
        [a["outcome"].as_str().unwrap_or(a["code"].as_str().unwrap_or("?")), b["outcome"].as_str().unwrap_or(b["code"].as_str().unwrap_or("?"))];
    assert!(outcomes == ["created", "WIRE.ALREADY_EXISTS"] || outcomes == ["WIRE.ALREADY_EXISTS", "created"], "{a} {b}");
    let row = db.query_one(&format!("SELECT count(*), max(hits)::bigint FROM {schema}.slug WHERE slug='contested'"), &[]).await.unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, Option<i64>>(1)), (1, Some(0)));

    // The update path is authorized by the transition itself: `from hits < 2` stops the third call and rolls it back.
    for (i, expected) in [(0, "updated"), (1, "updated")] {
        let result = apply(&mut db, &facts, &one, wire, &format!("s-up-{i}"), slug(1, "taken", "t1")).await;
        assert_eq!(result["outcome"], expected, "{result}");
    }
    let refused = apply(&mut db, &facts, &one, wire, "s-up-2", slug(1, "taken", "t1")).await;
    assert_eq!(refused["ok"], false, "{refused}");
    let hits: i64 = db.query_one(&format!("SELECT hits::bigint FROM {schema}.slug WHERE slug='taken'"), &[]).await.unwrap().get(0);
    assert_eq!(hits, 2);
    let settled: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.aip_idem WHERE key='s-up-2'"), &[]).await.unwrap().get(0);
    assert_eq!(settled, 0, "a refused upsert must not leave a settled journal claim");

    // The insert path is authorized too: a candidate the create `allow` refuses is never inserted or updated.
    let denied = apply(&mut db, &facts, &one, wire, "d1", counter(2, "sku")).await;
    assert_eq!(denied["ok"], false, "{denied}");
    let hits: i64 = db.query_one(&format!("SELECT hits::bigint FROM {schema}.counter WHERE owner_id=2 AND code='sku'"), &[]).await.unwrap().get(0);
    assert_eq!(hits, 0);

    // Only declared shapes: callers cannot name the key, transition or resource policy, and undeclared resources refuse.
    for (key, request, code) in [
        ("b1", json!({"upsert":"Counter","values":{"owner":owner(wire,1),"code":"x","hits":0},"key":["code"]}), "WIRE.UNKNOWN_KEY"),
        ("b2", json!({"upsert":"Counter","values":{"owner":owner(wire,1),"code":"x","hits":0},"onConflict":"bump"}), "WIRE.UNKNOWN_KEY"),
        ("b3", json!({"upsert":"Plain","values":{"owner":owner(wire,1),"code":"x"}}), "WIRE.NOT_EXPOSED"),
        ("b4", json!({"upsert":"Nope","values":{}}), "WIRE.NOT_EXPOSED"),
        ("b5", json!({"upsert":"Counter","values":[]}), "WIRE.BAD_VALUE"),
        ("b6", json!({"upsert":"Counter","values":{"owner":owner(wire,1),"hits":0}}), "WIRE.BAD_VALUE"),
        (
            "b7",
            json!({"upsert":"Counter","values":{"owner":owner(wire,1),"code":"x","hits":0},"update":{"target":{"ids":["1"]}}}),
            "WIRE.UNKNOWN_KEY",
        ),
    ] {
        let result = apply(&mut db, &facts, &one, wire, key, request).await;
        assert_eq!((result["ok"].clone(), result["code"].clone()), (json!(false), json!(code)), "{key}: {result}");
    }
    let count: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.counter WHERE code='x'"), &[]).await.unwrap().get(0);
    assert_eq!(count, 0);
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
