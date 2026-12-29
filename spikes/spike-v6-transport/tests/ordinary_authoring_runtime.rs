//! First-party direct transport/PG proof for the same five-form authored fixtures.
//! Explicit test Callers exercise row policies, not login or auth-provider behavior.
//! No listener, Worker, external callback, SDK, or full RC is claimed.
use serde_json::{json, Value};
use spike_v2_read::{connect_with_url, id_wire::IdWire, plan::Caller, sqlgen};
use spike_v6_transport::{handle, prepare};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio_postgres::Client;

#[path = "../../spike-v1-fixture/tests/common/ordinary_authoring_domains.rs"]
mod ordinary_authoring_domains;
use ordinary_authoring_domains::{canonical, domains, Domain};

const DB: &str = aip_test_support::test_database_url!();

struct Cleanup(String);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        if let Ok(thread) = std::thread::Builder::new().name("ordinary-authoring-cleanup".into()).spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = connect_with_url(DB).await {
                    let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                }
            });
        }) {
            let _ = thread.join();
        }
    }
}

fn caller(actor: i64) -> Caller {
    Caller { actor_id: Some(actor), now: "2026-12-29T00:00:00Z".into() }
}

fn id(n: i64, wire: IdWire) -> Value {
    match wire {
        IdWire::DecimalString => json!(n.to_string()),
        IdWire::Legacy => panic!("test covers the two stable configured wires"),
        IdWire::SafeNumber => json!(n),
    }
}

async fn request(db: &mut Client, facts: &Value, wire: IdWire, actor: i64, path: &str, body: Value) -> Value {
    handle(db, facts, path, &body, &caller(actor), wire).await
}

async fn write(db: &mut Client, facts: &Value, wire: IdWire, actor: i64, key: &str, req: &Value) -> Value {
    request(db, facts, wire, actor, "/apply", json!({"key":key,"request":req})).await
}

async fn status(db: &mut Client, facts: &Value, wire: IdWire, actor: i64, key: &str, req: &Value) -> Value {
    request(db, facts, wire, actor, "/status", json!({"key":key,"request":req})).await
}

fn ok(result: &Value) {
    assert_eq!(result["ok"], true, "{result}");
}

fn refused(result: &Value, code: &str) {
    assert_eq!(result["ok"], false, "{result}");
    assert_eq!(result["code"], code, "{result}");
    assert_ne!(result["replayed"], true, "{result}");
}

fn edit(domain: &Domain, wire: IdWire, values: Value, revision: Option<i64>) -> Value {
    let mut req = json!({"apply":format!("{}.{}",domain.resource,domain.edit),"target":{"ids":[id(10,wire)]},"values":values});
    if let Some(revision) = revision {
        req["expect"] = json!({"revision":revision});
    }
    req
}

fn compose(domain: &Domain, wire: IdWire) -> Value {
    let receipt = if domain.resource == "EquipmentLoan" { "InspectionReceipt" } else { "AppointmentReceipt" };
    let field = if domain.resource == "EquipmentLoan" { "toolCode" } else { "visitDate" };
    let mut values = json!({"owner":{"item":"owner"}});
    values[field] = json!({"item":field});
    json!({"compose":domain.resource,"targets":{"ids":[id(10,wire)]},"steps":[
        {"transition":domain.terminal},
        {"create":receipt,"values":values}
    ]})
}

async fn read(db: &mut Client, facts: &Value, domain: &Domain, wire: IdWire, actor: i64) -> Value {
    let select = if domain.resource == "EquipmentLoan" {
        json!(["id", "toolCode", "conditionNote", "revision", "closed"])
    } else {
        json!(["id", "visitDate", "message", "status"])
    };
    let result = request(db, facts, wire, actor, "/read", json!({"query":{"read":domain.resource,"select":select,"sort":[{"field":"id"}]}})).await;
    ok(&result);
    result["rows"].clone()
}

fn expected_loan(wire: IdWire, note: Option<&str>, revision: i64, closed: bool) -> Value {
    json!([{"id":id(10,wire),"toolCode":"scope-kit","conditionNote":note,"revision":revision,"closed":closed}])
}

fn expected_visit(wire: IdWire, date: &str, message: Option<&str>, status: &str) -> Value {
    json!([{"id":id(10,wire),"visitDate":date,"message":message,"status":status}])
}

async fn stored(db: &Client, schema: &str, domain: &Domain, wire: IdWire) -> Value {
    if domain.resource == "EquipmentLoan" {
        let r =
            db.query_one(&format!("SELECT id,tool_code,condition_note,revision,closed FROM {schema}.equipment_loan WHERE id=10"), &[]).await.unwrap();
        json!([{"id":id(r.get(0),wire),"toolCode":r.get::<_,String>(1),"conditionNote":r.get::<_,Option<String>>(2),"revision":r.get::<_,i64>(3),"closed":r.get::<_,bool>(4)}])
    } else {
        let r = db
            .query_one(&format!("SELECT id,visit_date::text,message,status::text FROM {schema}.reading_appointment WHERE id=10"), &[])
            .await
            .unwrap();
        json!([{"id":id(r.get(0),wire),"visitDate":r.get::<_,String>(1),"message":r.get::<_,Option<String>>(2),"status":r.get::<_,String>(3)}])
    }
}

async fn assert_state(db: &mut Client, schema: &str, facts: &Value, domain: &Domain, wire: IdWire, expected: &Value) {
    assert_eq!(read(db, facts, domain, wire, 1).await, *expected);
    assert_eq!(stored(db, schema, domain, wire).await, *expected);
}

async fn receipt_rows(db: &Client, schema: &str, domain: &Domain, wire: IdWire) -> Vec<Value> {
    let (table, column) =
        if domain.resource == "EquipmentLoan" { ("inspection_receipt", "tool_code") } else { ("appointment_receipt", "visit_date") };
    db.query(&format!("SELECT id,owner_id,{column}::text FROM {schema}.{table} ORDER BY id"), &[])
        .await
        .unwrap()
        .iter()
        .map(|r| json!({"id":id(r.get(0),wire),"owner":id(r.get(1),wire),"value":r.get::<_,String>(2)}))
        .collect()
}

async fn fresh_setup(db: &Client, facts: &Value, schema: &str, domain: &Domain) {
    // Every run gets its own freshly recreated namespace within the process's one schema name.
    for ddl in sqlgen::ddl(facts).unwrap() {
        db.batch_execute(&ddl).await.unwrap_or_else(|e| panic!("{ddl}: {e}"));
    }
    prepare(db).await;
    let seed = if domain.resource == "EquipmentLoan" {
        format!(
            "INSERT INTO {schema}.keeper(id) VALUES (1),(2);
                INSERT INTO {schema}.equipment_loan(id,owner_id,tool_code,condition_note,revision,closed)
                VALUES (10,1,'scope-kit','initial inspection',0,false),(20,2,'spare-kit','other keeper',0,false)"
        )
    } else {
        format!(
            "INSERT INTO {schema}.reader(id) VALUES (1),(2);
                INSERT INTO {schema}.reading_appointment(id,owner_id,visit_date,message,status)
                VALUES (10,1,'2026-12-30','quiet room','PENDING'),(20,2,'2026-12-31','other reader','PENDING')"
        )
    };
    db.batch_execute(&seed).await.unwrap();
}

#[tokio::test]
async fn authored_partial_change_and_compose_commit_or_rollback_across_both_id_wires() {
    let schema = format!("aip_authoring_runtime_{}_{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos());
    sqlgen::set_schema(&schema);
    let _cleanup = Cleanup(schema.clone());
    // One schema singleton is used exactly as in the production direct transport.
    for domain in domains() {
        assert!(domain.text.contains(domain.edit_body));
        let facts = canonical(&domain, domain.text, &domain.host);
        assert_eq!(facts["resources"][domain.resource]["transitions"][domain.terminal]["repeat"], "reject");
        for wire in [IdWire::DecimalString, IdWire::SafeNumber] {
            let mut db = connect_with_url(DB).await.unwrap();
            fresh_setup(&db, &facts, &schema, &domain).await;
            let loan = domain.resource == "EquipmentLoan";
            let (initial, other, first_request, first_state, second_request, edited) = if loan {
                (
                    expected_loan(wire, Some("initial inspection"), 0, false),
                    json!([{"id":id(20,wire),"toolCode":"spare-kit","conditionNote":"other keeper","revision":0,"closed":false}]),
                    edit(&domain, wire, json!({"conditionNote":"checked clean"}), Some(0)),
                    expected_loan(wire, Some("checked clean"), 1, false),
                    edit(&domain, wire, json!({"conditionNote":null}), Some(1)),
                    expected_loan(wire, None, 2, false),
                )
            } else {
                (
                    expected_visit(wire, "2026-12-30", Some("quiet room"), "PENDING"),
                    json!([{"id":id(20,wire),"visitDate":"2026-12-31","message":"other reader","status":"PENDING"}]),
                    edit(&domain, wire, json!({"visitDate":"2027-01-02"}), None),
                    expected_visit(wire, "2027-01-02", Some("quiet room"), "PENDING"),
                    edit(&domain, wire, json!({"message":null}), None),
                    expected_visit(wire, "2027-01-02", None, "PENDING"),
                )
            };
            assert_state(&mut db, &schema, &facts, &domain, wire, &initial).await;
            assert_eq!(read(&mut db, &facts, &domain, wire, 2).await, other);

            // Hidden row and absent target have the same public refusal; neither leaves a journal or edit.
            refused(&write(&mut db, &facts, wire, 2, "hidden-edit", &first_request).await, "WIRE.MISSING_TARGET");
            let mut absent = first_request.clone();
            absent["target"]["ids"] = json!([id(99, wire)]);
            refused(&write(&mut db, &facts, wire, 2, "absent-edit", &absent).await, "WIRE.MISSING_TARGET");
            refused(&status(&mut db, &facts, wire, 2, "hidden-edit", &first_request).await, "WIRE.NOT_FOUND");
            assert_state(&mut db, &schema, &facts, &domain, wire, &initial).await;
            let first = write(&mut db, &facts, wire, 1, "first-edit", &first_request).await;
            ok(&first);
            assert_eq!(first["changed"], json!([id(10, wire)]), "{first}");
            assert_state(&mut db, &schema, &facts, &domain, wire, &first_state).await;
            if loan {
                // A different key cannot silently overwrite an optimistic revision.
                refused(&write(&mut db, &facts, wire, 1, "stale-revision", &first_request).await, "WIRE.CONFLICT");
                refused(&status(&mut db, &facts, wire, 1, "stale-revision", &first_request).await, "WIRE.NOT_FOUND");
                assert_state(&mut db, &schema, &facts, &domain, wire, &first_state).await;
            }
            let second = write(&mut db, &facts, wire, 1, "second-edit", &second_request).await;
            ok(&second);
            assert_eq!(second["changed"], json!([id(10, wire)]), "{second}");
            assert_state(&mut db, &schema, &facts, &domain, wire, &edited).await;
            assert_eq!(read(&mut db, &facts, &domain, wire, 2).await, other);

            let publish = compose(&domain, wire);
            // Entire request passes compose preflight. The first transition and receipt create
            // precede the repeated reject-state transition, so the failure is transactional.
            let mut rollback = publish.clone();
            rollback["steps"].as_array_mut().unwrap().push(json!({"transition":domain.terminal}));
            assert!(spike_v3_write::compose_plan(&facts, &rollback, wire).is_ok());
            refused(&write(&mut db, &facts, wire, 2, "hidden-compose", &publish).await, "WIRE.MISSING_TARGET");
            refused(&write(&mut db, &facts, wire, 1, "publish", &rollback).await, "WIRE.INVALID_STATE");
            refused(&status(&mut db, &facts, wire, 1, "publish", &rollback).await, "WIRE.NOT_FOUND");
            assert!(receipt_rows(&db, &schema, &domain, wire).await.is_empty());
            assert_state(&mut db, &schema, &facts, &domain, wire, &edited).await;

            let published = write(&mut db, &facts, wire, 1, "publish", &publish).await;
            ok(&published);
            assert_eq!(published["applied"][0]["changed"], json!([id(10, wire)]), "{published}");
            assert_eq!(published["created"].as_array().unwrap().len(), 1, "{published}");
            assert_eq!(published["created"][0]["resource"], if loan { "InspectionReceipt" } else { "AppointmentReceipt" }, "{published}");
            let receipt_id = published["created"][0]["id"].clone();
            assert!(
                match wire {
                    IdWire::DecimalString => receipt_id.as_str().and_then(|s| s.parse::<i64>().ok()).is_some(),
                    IdWire::SafeNumber => receipt_id.is_i64(),
                    IdWire::Legacy => false,
                },
                "{published}"
            );
            let closed = if loan { expected_loan(wire, None, 2, true) } else { expected_visit(wire, "2027-01-02", None, "CONFIRMED") };
            let expected_receipts = vec![json!({"id":receipt_id,"owner":id(1,wire),"value":if loan {"scope-kit"}else{"2027-01-02"}})];
            assert_state(&mut db, &schema, &facts, &domain, wire, &closed).await;
            assert_eq!(receipt_rows(&db, &schema, &domain, wire).await, expected_receipts);
            drop(db);

            // Fresh DB connection has no preceding request-local result. The persisted journal
            // settles only the exact same request/principal; a new key cannot run the terminal transition again.
            let mut db = connect_with_url(DB).await.unwrap();
            let same_status = status(&mut db, &facts, wire, 1, "publish", &publish).await;
            ok(&same_status);
            assert_eq!(same_status["replayed"], true, "{same_status}");
            assert_eq!(same_status["created"], published["created"]);
            let replay = write(&mut db, &facts, wire, 1, "publish", &publish).await;
            ok(&replay);
            assert_eq!(replay["replayed"], true, "{replay}");
            assert_eq!(replay["created"], published["created"]);
            let old_edit = write(&mut db, &facts, wire, 1, "first-edit", &first_request).await;
            ok(&old_edit);
            assert_eq!(old_edit["replayed"], true, "{old_edit}");
            assert_eq!(old_edit["changed"], first["changed"]);
            refused(&status(&mut db, &facts, wire, 2, "publish", &publish).await, "WIRE.NOT_FOUND");
            refused(&write(&mut db, &facts, wire, 2, "publish", &publish).await, "WIRE.MISSING_TARGET");
            refused(&write(&mut db, &facts, wire, 1, "publish", &rollback).await, "WIRE.IDEMPOTENCY_MISMATCH");
            refused(&write(&mut db, &facts, wire, 1, "repeat-new-key", &publish).await, "WIRE.INVALID_STATE");
            assert_state(&mut db, &schema, &facts, &domain, wire, &closed).await;
            assert_eq!(read(&mut db, &facts, &domain, wire, 2).await, other);
            assert_eq!(receipt_rows(&db, &schema, &domain, wire).await, expected_receipts);
            println!("{} {wire:?}: physical partial/null/guard/rollback/receipt/reconnect/status/replay PASS", domain.resource);
        }
    }
}
