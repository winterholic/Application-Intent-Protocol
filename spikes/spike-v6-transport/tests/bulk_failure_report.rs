//! BIZ-02 on real PostgreSQL: the opt-in `report: "all"` of a refused bulk `apply` (D-4 A).
//!
//! Domain A (lots): a row policy, an owner `allow`, `from`, a typed `require` and a numeric id, on both numeric id wires.
//! Domain B (invoices): UUID ids, `repeat unchanged` and a small bound for the cap edge.
//! The property the tests keep coming back to: every listed target carries exactly the code a request for that target alone gets,
//! so the list never says more than single-target calls already say (no existence oracle, no detail for the unauthorized).
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect_with_url, id_wire::IdWire, plan::Caller, sqlgen};
use std::sync::Arc;

const DB: &str = aip_test_support::test_database_url!();

const LOTS: &str = r#"
actor Member
error NOT_READY "Lot is not ready to ship"
resource Member { fields { id: Id } rows read when true }
resource Lot {
  fields { id: Id; owner: Member; listed: Bool; level: Int(0..1000); shipped: Bool }
  rows read when listed = true
  expose read { select id, level, shipped; filter id.eq, level.eq; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
  transition ship {
    allow owner = actor
    from shipped = false
    require level >= 60 else NOT_READY
    to shipped = true
  }
  expose apply ship { target id, where; bulk maxRows 8 }
}
"#;

// Second domain, appended to the first definition: one deployment, one schema.
const INVOICES: &str = r#"
resource Invoice {
  fields { id: Uuid; paid: Bool; frozen: Bool }
  rows read when true
  transition pay { allow actor != null; from paid = false and frozen = false; to paid = true; repeat unchanged }
  expose apply pay { target id; bulk maxRows 3 }
}
"#;

fn caller(actor: Option<i64>) -> Caller {
    Caller { actor_id: actor, now: "2027-01-02T00:00:00Z".into() }
}

async fn post(db: &mut tokio_postgres::Client, facts: &Value, wire: IdWire, actor: Option<i64>, key: &str, request: Value) -> Value {
    spike_v6_transport::handle(db, facts, "/apply", &json!({"key": key, "request": request}), &caller(actor), wire).await
}

fn id(n: i64, wire: IdWire) -> Value {
    if wire == IdWire::SafeNumber {
        json!(n)
    } else {
        json!(n.to_string())
    }
}

fn ship(ids: &[i64], wire: IdWire, report: bool) -> Value {
    let mut request = json!({"apply": "Lot.ship", "target": {"ids": ids.iter().map(|n| id(*n, wire)).collect::<Vec<_>>()}});
    if report {
        request["report"] = json!("all");
    }
    request
}

/// The refusal without its list.
fn plain(body: &Value) -> Value {
    let mut body = body.clone();
    body.as_object_mut().unwrap().remove("failures");
    body
}

async fn reset(db: &tokio_postgres::Client, schema: &str) {
    db.batch_execute(&format!(
        "TRUNCATE {schema}.lot; TRUNCATE {schema}.aip_idem; \
         INSERT INTO {schema}.lot(id,owner_id,listed,level,shipped) VALUES \
           (1,1,true,80,false),(2,1,true,80,false),(3,1,true,80,true),(4,1,true,50,false),(5,2,true,80,false),(6,1,false,80,false),(7,1,true,40,false),\
           (10,1,true,90,false),(11,1,true,90,false),(12,1,true,90,false),(13,1,true,90,false)"
    ))
    .await
    .unwrap();
}

async fn shipped(db: &tokio_postgres::Client, schema: &str) -> Vec<i64> {
    db.query(format!("SELECT id FROM {schema}.lot WHERE shipped ORDER BY id").as_str(), &[]).await.unwrap().iter().map(|row| row.get(0)).collect()
}

async fn journal_rows(db: &tokio_postgres::Client, schema: &str) -> i64 {
    db.query_one(format!("SELECT count(*) FROM {schema}.aip_idem").as_str(), &[]).await.unwrap().get(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bulk_failure_report_lists_every_failed_target_on_postgres() {
    // One schema per process: both domains are resources of one definition.
    let schema = format!("aip_bizrep_{}", std::process::id());
    sqlgen::set_schema(&schema);
    let source = format!("{LOTS}\n{INVOICES}");
    let facts = Arc::new(load_str(&source, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution);
    let setup = connect_with_url(DB).await.unwrap();
    setup.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await.unwrap();
    for statement in sqlgen::create_ddl(&facts).unwrap() {
        setup.batch_execute(&statement).await.unwrap();
    }
    spike_v6_transport::prepare(&setup).await;
    setup.batch_execute(&format!("INSERT INTO {schema}.member(id) VALUES (1),(2)")).await.unwrap();
    lots(&setup, &schema, facts.clone(), IdWire::DecimalString).await;
    lots(&setup, &schema, facts.clone(), IdWire::SafeNumber).await;
    invoices(&setup, &schema, &facts).await;
    setup.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}

async fn lots(setup: &tokio_postgres::Client, schema: &str, facts: Arc<Value>, wire: IdWire) {
    let mut db = connect_with_url(DB).await.unwrap();
    let alice = Some(1);
    let bob = Some(2);
    let missing = |n: i64| json!({"target": id(n, wire), "code": "WIRE.MISSING_TARGET"});

    // 1. All pass: the same success with and without the option, and the option adds nothing to a success.
    reset(setup, schema).await;
    let with = post(&mut db, &facts, wire, alice, "a1", ship(&[1, 2], wire, true)).await;
    assert_eq!(with["ok"], true, "{with}");
    assert!(with.get("failures").is_none(), "{with}");
    assert_eq!(shipped(setup, schema).await, vec![1, 2, 3]);
    reset(setup, schema).await;
    let without = post(&mut db, &facts, wire, alice, "a1b", ship(&[1, 2], wire, false)).await;
    assert_eq!(with, without, "a success is byte-identical with and without the option");

    // 2. One failure: the same refusal, plus the one-entry list; the passing target is rolled back and no receipt is kept.
    reset(setup, schema).await;
    let one = post(&mut db, &facts, wire, alice, "b1", ship(&[1, 3], wire, true)).await;
    let one_plain = post(&mut db, &facts, wire, alice, "b1p", ship(&[1, 3], wire, false)).await;
    assert_eq!(one["code"], "WIRE.INVALID_STATE", "{one}");
    assert_eq!(plain(&one), one_plain, "without the option the response is unchanged and the option only adds `failures`");
    assert!(one_plain.get("failures").is_none());
    assert_eq!(one["failures"], json!([{"target": id(3, wire), "code": "WIRE.INVALID_STATE"}]));
    assert_eq!(shipped(setup, schema).await, vec![3], "the refused request changed nothing");
    assert_eq!(journal_rows(setup, schema).await, 0, "a refusal keeps no idempotency record");

    // 3. Several failures of every kind, listed at once: the refused rows in id order (the first is the top-level answer), then the
    // targets nobody answered for. Each entry equals what a request for that target alone answers.
    let several = post(&mut db, &facts, wire, alice, "c1", ship(&[99, 7, 6, 5, 4, 3, 1], wire, true)).await;
    let several_plain = post(&mut db, &facts, wire, alice, "c1p", ship(&[99, 7, 6, 5, 4, 3, 1], wire, false)).await;
    assert_eq!(plain(&several), several_plain, "the top-level answer is the one without the option");
    assert_eq!(several["code"], "WIRE.INVALID_STATE", "first refused row by id is 3: {several}");
    assert_eq!(
        several["failures"],
        json!([
            {"target": id(3, wire), "code": "WIRE.INVALID_STATE"},
            {"target": id(4, wire), "code": "WIRE.RULE_REFUSED", "appCode": "NOT_READY"},
            {"target": id(5, wire), "code": "WIRE.FORBIDDEN"},
            {"target": id(7, wire), "code": "WIRE.RULE_REFUSED", "appCode": "NOT_READY"},
            missing(6),
            missing(99),
        ])
    );
    assert_eq!(several["failures"][0]["code"], several["code"], "the first entry is the row the top-level answer is about");
    for entry in several["failures"].as_array().unwrap() {
        let target = if wire == IdWire::SafeNumber { entry["target"].as_i64().unwrap() } else { entry["target"].as_str().unwrap().parse().unwrap() };
        let alone = post(&mut db, &facts, wire, alice, &format!("single-{target}"), ship(&[target], wire, false)).await;
        assert_eq!(alone["code"], entry["code"], "target {target}: {alone}");
        assert_eq!(alone.get("appCode"), entry.get("appCode"), "target {target}: {alone}");
    }
    assert_eq!(shipped(setup, schema).await, vec![3]);

    // 4. Hidden and absent targets are the same entry, and a request that fails only on them answers the count as before.
    let mixed = post(&mut db, &facts, wire, alice, "d1", ship(&[1, 6, 99], wire, true)).await;
    let mixed_plain = post(&mut db, &facts, wire, alice, "d1p", ship(&[1, 6, 99], wire, false)).await;
    assert_eq!(mixed["code"], "WIRE.MISSING_TARGET", "{mixed}");
    assert_eq!(plain(&mixed), mixed_plain);
    assert_eq!(mixed["failures"], json!([missing(6), missing(99)]));
    let hidden_only = post(&mut db, &facts, wire, alice, "d2", ship(&[6], wire, true)).await;
    let absent_only = post(&mut db, &facts, wire, alice, "d3", ship(&[98], wire, true)).await;
    assert_eq!(hidden_only["msg"], absent_only["msg"]);
    assert_eq!(
        hidden_only["failures"][0].as_object().unwrap().keys().collect::<Vec<_>>(),
        absent_only["failures"][0].as_object().unwrap().keys().collect::<Vec<_>>()
    );
    assert_eq!(shipped(setup, schema).await, vec![3]);

    // 5. An unauthorized caller learns nothing more than single-target calls tell: the code, never the declared requirement, and a
    // target she cannot see is still just missing.
    for actor in [bob, None] {
        let denied = post(&mut db, &facts, wire, actor, "e1", ship(&[1, 3, 4, 6, 99], wire, true)).await;
        assert_eq!(denied["code"], "WIRE.FORBIDDEN", "{denied}");
        assert_eq!(
            denied["failures"],
            json!([
                {"target": id(1, wire), "code": "WIRE.FORBIDDEN"},
                {"target": id(3, wire), "code": "WIRE.FORBIDDEN"},
                {"target": id(4, wire), "code": "WIRE.FORBIDDEN"},
                missing(6),
                missing(99),
            ]),
            "the typed refusal of lot 4 is for its owner only"
        );
        assert!(!denied.to_string().contains("NOT_READY") && denied.get("appCode").is_none(), "{denied}");
        assert_eq!(plain(&denied), post(&mut db, &facts, wire, actor, "e1p", ship(&[1, 3, 4, 6, 99], wire, false)).await);
    }
    assert_eq!(shipped(setup, schema).await, vec![3]);

    // 6. Cap edge: the bound (8) is listed in full, one more is refused as a whole with no list.
    let at_cap: Vec<i64> = (90..98).collect();
    let full = post(&mut db, &facts, wire, alice, "f1", ship(&at_cap, wire, true)).await;
    assert_eq!(full["code"], "WIRE.MISSING_TARGET", "{full}");
    assert_eq!(full["failures"].as_array().unwrap().len(), 8, "{full}");
    let over: Vec<i64> = (90..99).collect();
    let too_many = post(&mut db, &facts, wire, alice, "f2", ship(&over, wire, true)).await;
    assert_eq!(too_many["code"], "WIRE.BULK_LIMIT", "{too_many}");
    assert!(too_many.get("failures").is_none(), "{too_many}");
    assert_eq!(plain(&too_many), post(&mut db, &facts, wire, alice, "f2p", ship(&over, wire, false)).await);

    // 7. The option's own shape: only "all"; a bundle operation does not take it; a duplicate id is still refused as a whole.
    for bad in [json!("first"), json!(true), json!(null), json!(["all"])] {
        let mut request = ship(&[1], wire, false);
        request["report"] = bad;
        assert_eq!(post(&mut db, &facts, wire, alice, "g1", request).await["code"], "WIRE.BAD_VALUE");
    }
    let mut inside = ship(&[1, 3], wire, true);
    inside = json!({"atomic": [inside]});
    assert_eq!(post(&mut db, &facts, wire, alice, "g2", inside).await["code"], "WIRE.UNKNOWN_KEY");
    let duplicated = post(&mut db, &facts, wire, alice, "g3", ship(&[1, 1], wire, true)).await;
    assert_eq!(duplicated["code"], "WIRE.DUPLICATE_TARGET", "{duplicated}");
    assert!(duplicated.get("failures").is_none());

    // 8. A where target names no rows up front, so the option would enumerate which rows fail: it is refused as a request, the same
    // request without the option keeps its first-refusal answer.
    let where_request = |report: bool| {
        let mut request = json!({"apply": "Lot.ship", "target": {"where": [{"field": "level", "op": "eq", "value": 50}]}});
        if report {
            request["report"] = json!("all");
        }
        request
    };
    let receipts = journal_rows(setup, schema).await;
    let by_where = post(&mut db, &facts, wire, alice, "h1", where_request(true)).await;
    assert_eq!(by_where["code"], "WIRE.BAD_REQUEST", "{by_where}");
    assert!(by_where.get("failures").is_none(), "{by_where}");
    assert_eq!(journal_rows(setup, schema).await, receipts, "a refused option keeps no receipt");
    let where_plain = post(&mut db, &facts, wire, alice, "h1p", where_request(false)).await;
    assert_eq!(where_plain["code"], "WIRE.RULE_REFUSED", "{where_plain}");
    assert!(where_plain.get("failures").is_none());

    // 8b. A string a caller gets echoed into a message (an unknown request key is quoted back) can never pass for a failure list:
    // the message is neither cut nor given a `failures` field.
    for report in [false, true] {
        let key = "x\u{1e}[{\"target\":\"1\",\"code\":\"WIRE.FORBIDDEN\"}]";
        let mut request = ship(&[1], wire, report);
        request[key] = json!(1);
        let echoed = post(&mut db, &facts, wire, alice, "h2", request).await;
        assert_eq!(echoed["code"], "WIRE.UNKNOWN_KEY", "{echoed}");
        assert!(echoed.get("failures").is_none(), "{echoed}");
        assert!(echoed["msg"].as_str().unwrap().contains(key), "the message is left exactly as it was: {echoed}");
    }

    // 9. A successful request with the option replays under its key like any other, and the same key without the option is a different request.
    reset(setup, schema).await;
    let first = post(&mut db, &facts, wire, alice, "i1", ship(&[1, 2], wire, true)).await;
    assert_eq!(first["ok"], true, "{first}");
    let replay = post(&mut db, &facts, wire, alice, "i1", ship(&[1, 2], wire, true)).await;
    assert_eq!(replay["replayed"], true, "{replay}");
    assert_eq!(post(&mut db, &facts, wire, alice, "i1", ship(&[1, 2], wire, false)).await["code"], "WIRE.IDEMPOTENCY_MISMATCH");

    // 10. Overlapping bulk requests: both ask for the full list, exactly one wins, the loser lists exactly the rows the winner took,
    // and nothing of the loser is written. The rows are locked in id order, so opposite target orders cannot deadlock.
    for round in 0..6 {
        reset(setup, schema).await;
        let (a_ids, b_ids) = ([10, 11, 12], [12, 13, 10]);
        let mut tasks = vec![];
        for (name, ids) in [("A", a_ids), ("B", b_ids)] {
            let facts = facts.clone();
            tasks.push(tokio::spawn(async move {
                let mut db = connect_with_url(DB).await.unwrap();
                post(&mut db, &facts, wire, alice, &format!("race-{round}-{name}"), ship(&ids, wire, true)).await
            }));
        }
        let results: Vec<Value> = futures_util::future::join_all(tasks).await.into_iter().map(Result::unwrap).collect();
        let winners: Vec<usize> = results.iter().enumerate().filter(|(_, r)| r["ok"] == true).map(|(i, _)| i).collect();
        assert_eq!(winners.len(), 1, "round {round}: exactly one request wins: {results:?}");
        let loser = &results[1 - winners[0]];
        assert_eq!(loser["code"], "WIRE.INVALID_STATE", "{loser}");
        assert_eq!(
            loser["failures"],
            json!([{"target": id(10, wire), "code": "WIRE.INVALID_STATE"}, {"target": id(12, wire), "code": "WIRE.INVALID_STATE"}]),
            "round {round}: the loser lists the rows the winner took"
        );
        assert_eq!(shipped(setup, schema).await, if winners[0] == 0 { vec![3, 10, 11, 12] } else { vec![3, 10, 12, 13] }, "round {round}");
    }
}

async fn invoices(setup: &tokio_postgres::Client, schema: &str, facts: &Value) {
    let wire = IdWire::DecimalString;
    let u = |n: u8| format!("aaaaaaaa-0000-4000-8000-0000000000{n:02x}");
    setup
        .batch_execute(&format!(
            "INSERT INTO {schema}.invoice(id,paid,frozen) VALUES ('{}',false,false),('{}',false,false),('{}',true,false),('{}',false,true),('{}',false,false)",
            u(1),
            u(2),
            u(3),
            u(4),
            u(5)
        ))
        .await
        .unwrap();
    let mut db = connect_with_url(DB).await.unwrap();
    let pay = |ids: &[u8], report: bool| {
        let mut request = json!({"apply": "Invoice.pay", "target": {"ids": ids.iter().map(|n| u(*n)).collect::<Vec<_>>()}});
        if report {
            request["report"] = json!("all");
        }
        request
    };
    // All pass (repeat unchanged is not a failure).
    let ok = post(&mut db, facts, wire, Some(1), "u1", pay(&[1, 3], true)).await;
    assert_eq!(ok["ok"], true, "{ok}");
    assert_eq!(ok["changed"], json!([u(1)]));
    assert_eq!(ok["unchanged"], json!([u(3)]));
    // One failure.
    let one = post(&mut db, facts, wire, Some(1), "u2", pay(&[2, 4], true)).await;
    assert_eq!(one["code"], "WIRE.INVALID_STATE", "{one}");
    assert_eq!(one["failures"], json!([{"target": u(4), "code": "WIRE.INVALID_STATE"}]));
    assert_eq!(paid_invoices(setup, schema).await, vec![u(1), u(3)], "the passing target of a refused request is not paid");
    // Several failures: a frozen one, an unseen-by-anyone one and an unknown one, sorted by uuid.
    let absent = "bbbbbbbb-0000-4000-8000-000000000001";
    let several =
        post(&mut db, facts, wire, Some(1), "u3", json!({"apply": "Invoice.pay", "target": {"ids": [absent, u(4), u(2)]}, "report": "all"})).await;
    assert_eq!(
        several["failures"],
        json!([{"target": u(4), "code": "WIRE.INVALID_STATE"}, {"target": absent, "code": "WIRE.MISSING_TARGET"}]),
        "{several}"
    );
    // Unauthenticated caller: the same code for every visible target, and the missing one stays missing.
    let anonymous = post(&mut db, facts, wire, None, "u4", pay(&[2, 4], true)).await;
    assert_eq!(anonymous["code"], "WIRE.FORBIDDEN", "{anonymous}");
    assert_eq!(anonymous["failures"], json!([{"target": u(2), "code": "WIRE.FORBIDDEN"}, {"target": u(4), "code": "WIRE.FORBIDDEN"}]));
    // Cap edge (maxRows 3): three failing targets are listed in full, a fourth target is refused as a whole with no list.
    let (ghost_a, ghost_b) = ("bbbbbbbb-0000-4000-8000-000000000002", "bbbbbbbb-0000-4000-8000-000000000003");
    let at_cap =
        post(&mut db, facts, wire, Some(1), "u5", json!({"apply": "Invoice.pay", "target": {"ids": [ghost_b, u(4), ghost_a]}, "report": "all"}))
            .await;
    assert_eq!(at_cap["code"], "WIRE.INVALID_STATE", "{at_cap}");
    assert_eq!(at_cap["failures"].as_array().unwrap().len(), 3, "{at_cap}");
    let four = post(&mut db, facts, wire, Some(1), "u6", pay(&[1, 2, 4, 5], true)).await;
    assert_eq!(four["code"], "WIRE.BULK_LIMIT", "{four}");
    assert!(four.get("failures").is_none());
    assert_eq!(paid_invoices(setup, schema).await, vec![u(1), u(3)]);
    // Malformed uuid is a whole-request error, as before.
    let bad = post(
        &mut db,
        facts,
        wire,
        Some(1),
        "u7",
        json!({"apply": "Invoice.pay", "target": {"ids": ["AAAAAAAA-0000-4000-8000-000000000001"]}, "report": "all"}),
    )
    .await;
    assert_eq!(bad["code"], "WIRE.BAD_VALUE", "{bad}");
}

async fn paid_invoices(db: &tokio_postgres::Client, schema: &str) -> Vec<String> {
    db.query(format!("SELECT id::text FROM {schema}.invoice WHERE paid ORDER BY id").as_str(), &[])
        .await
        .unwrap()
        .iter()
        .map(|r| r.get::<_, String>(0))
        .collect()
}
