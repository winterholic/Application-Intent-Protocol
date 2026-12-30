//! R01: direct typed numeric input can feed internal create effects without a
//! public create operation. Real disposable PostgreSQL write-core only.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{
    connect_with_url,
    id_wire::{EntityId, IdWire},
    plan::Caller,
    sqlgen,
};
use spike_v3_write::{apply_in_with_wire, bundle_in, checks_in, create_effect_numeric_input, ApplyInput, Knobs};
const DB: &str = aip_test_support::test_database_url!();
const SOURCE: &str = include_str!("../../../product/tests/fixtures/ordinary-direct-loan-checkout/app.aip");
fn facts() -> Value {
    load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution
}
fn rejected(source: &str, code: &str) {
    let errors = load_str(source, Form::A).err().expect("invalid definition accepted");
    assert!(errors.iter().any(|e| e.code == code), "{errors:?}");
}
#[test]
fn only_direct_validated_numeric_input_can_feed_internal_create() {
    let f = facts();
    let value = &f["resources"]["Stock"]["transitions"]["checkout"]["effects"][0]["values"]["quantity"];
    assert_eq!(value, &json!({"path":{"root":"input.qty","segs":[]},"ty":"Int"}));
    assert!(f["resources"]["Loan"]["exposeCreate"].is_null());
    for (source, code) in [
        (SOURCE.replace("quantity = input.qty", "quantity = input.missing"), "DEF.UNKNOWN_FIELD"),
        (SOURCE.replace("quantity: Int(1..2)", "quantity: Text(1..2)"), "DEF.TYPE_MISMATCH"),
        (SOURCE.replace("quantity: Int(1..2)", "quantity: Borrower"), "DEF.TYPE_MISMATCH"),
        (SOURCE.replace("to available = available - input.qty", "to available = input.qty"), "DEF.UNSUPPORTED"),
        (SOURCE.replace("qty: Int(1..3)", "qty: Int(0..3)"), "DEF.BAD_RANGE"),
        (SOURCE.replace("qty: Int(1..3)", "qty: Text(1..3)"), "DEF.TYPE_MISMATCH"),
        (SOURCE.replace("borrower: Borrower; amount: Decimal(8,2)", "borrower: Borrower; amount: Decimal(6,2)"), "DEF.TYPE_MISMATCH"),
        (SOURCE.replace("borrower: Borrower; amount: Decimal(8,2)", "borrower: Borrower; amount: Decimal(8,1)"), "DEF.TYPE_MISMATCH"),
    ] {
        rejected(&source, code);
    }
    assert!(load_str(&SOURCE.replace("quantity = input.qty", "quantity = input.qty + 1"), Form::A).is_err());
    // A caller-controlled new create value must not open a check oracle over a
    // hidden field. Newly created inputs do not make hidden fields globally known.
    let hidden=SOURCE.replace("quantity: Int(1..2) }","quantity: Int(1..2); privateCap: Int(0..10) }")
        .replace("  rows read when borrower = actor\n  expose read { select id, stock, borrower, quantity;","  rows read when borrower = actor\n  field privateCap read when false\n  check withinCap when quantity <= privateCap\n  expose read { select id, stock, borrower, quantity;")
        .replace("quantity = input.qty }","quantity = input.qty; privateCap = 2 }");
    rejected(&hidden, "DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION");
    let parameter = ApplyInput { args: vec![("qty".into(), "2".into(), "bigint")], ..Default::default() };
    assert_eq!(create_effect_numeric_input(&f, "Loan", "quantity", value, Some(&parameter)).unwrap(), Some(("2".into(), "bigint")));
    for (s, cast) in [("0", "bigint"), ("3", "bigint"), ("01", "bigint"), ("2", "numeric")] {
        let p = ApplyInput { args: vec![("qty".into(), s.into(), cast)], ..Default::default() };
        assert!(create_effect_numeric_input(&f, "Loan", "quantity", value, Some(&p)).is_err());
    }
    assert_eq!(create_effect_numeric_input(&f, "Loan", "quantity", value, None).unwrap_err().code, "WIRE.BAD_VALUE");
    assert_eq!(create_effect_numeric_input(&f, "Loan", "quantity", &json!(2), Some(&parameter)).unwrap(), None);
    let amount = &f["resources"]["Account"]["transitions"]["charge"]["effects"][0]["values"]["amount"];
    for scalar in ["1.251", "1000000.00", "0.00", "-1.25"] {
        let p = ApplyInput { args: vec![("amount".into(), scalar.into(), "numeric")], ..Default::default() };
        assert!(create_effect_numeric_input(&f, "Fee", "amount", amount, Some(&p)).is_err());
    }
}
fn request(resource: &str, transition: &str, id: Value, input: Value) -> Value {
    json!({"apply":format!("{resource}.{transition}"),"target":{"ids":[id]},"input":input})
}
async fn state(db: &tokio_postgres::Client, schema: &str) -> Vec<(i64, i64)> {
    db.query(&format!("SELECT id,available FROM {schema}.stock ORDER BY id"), &[]).await.unwrap().iter().map(|r| (r.get(0), r.get(1))).collect()
}
async fn loan_rows(db: &tokio_postgres::Client, schema: &str) -> Vec<(i64, i64, i64)> {
    db.query(&format!("SELECT stock_id,borrower_id,quantity FROM {schema}.loan ORDER BY id"), &[])
        .await
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect()
}
#[tokio::test]
async fn pg_direct_checkout_copies_exact_quantity_and_rolls_back_target_failures() {
    let f = facts();
    let schema = format!("aip_r01_input_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let mut db = connect_with_url(DB).await.unwrap();
    let ddl = sqlgen::create_ddl_in(&schema, &f).unwrap();
    assert!(!ddl.is_empty());
    db.batch_execute(&ddl[0]).await.expect("fresh owned schema");
    for statement in ddl.iter().skip(1) {
        db.batch_execute(statement).await.unwrap();
    }
    db.batch_execute(&format!("INSERT INTO {schema}.borrower(id) VALUES(1),(2); INSERT INTO {schema}.stock(id,owner_id,available) VALUES(1,1,4),(2,1,4),(3,2,5); INSERT INTO {schema}.account(id,owner_id,balance) VALUES(1,1,10.00),(2,1,10.00)")).await.unwrap();
    let caller = Caller { actor_id: Some(1), now: "2026-12-30T00:00:00Z".into() };
    db.batch_execute(&spike_v3_write::audit_ddl(&schema)).await.unwrap();
    spike_v3_write::set_audit_table(Some(format!("{schema}.aip_audit"))).unwrap();
    let knobs = Knobs { audit_via: Some("apply"), audit_key: Some("r01-native-core".into()), ..Knobs::default() };
    for (wire, n) in [(IdWire::DecimalString, 1), (IdWire::SafeNumber, 2)] {
        let id = |n: i64| if wire == IdWire::SafeNumber { json!(n) } else { json!(n.to_string()) };
        let initial = state(&db, &schema).await;
        let loans = loan_rows(&db, &schema).await;
        let audit_before: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.aip_audit"), &[]).await.unwrap().get(0);
        // Target range narrower than validated input. Parent update cannot survive.
        for (req, code) in [
            (request("Stock", "checkout", id(n), json!({"qty":3})), "WIRE.BAD_VALUE"),
            (request("Stock", "checkout", id(n), json!({})), "WIRE.BAD_VALUE"),
            (request("Stock", "checkout", id(n), json!({"qty":0})), "WIRE.BAD_VALUE"),
            (request("Stock", "checkout", id(n), json!({"qty":true})), "WIRE.BAD_VALUE"),
            (request("Stock", "checkout", id(n), json!({"qty":1,"extra":1})), "WIRE.FIELD_NOT_EXPOSED"),
            (request("Stock", "checkout", id(3), json!({"qty":1})), "WIRE.MISSING_TARGET"),
        ] {
            let tx = db.transaction().await.unwrap();
            let e = apply_in_with_wire(&tx, &f, &req, &caller, &knobs, wire).await.unwrap_err();
            assert_eq!(e.code, code, "{req}: {e:?}");
            tx.rollback().await.unwrap();
            assert_eq!(state(&db, &schema).await, initial);
            assert_eq!(loan_rows(&db, &schema).await, loans);
            assert_eq!(db.query_one(&format!("SELECT count(*) FROM {schema}.aip_audit"), &[]).await.unwrap().get::<_, i64>(0), audit_before);
        }
        let tx = db.transaction().await.unwrap();
        let denied =
            bundle_in(&tx, &f, &json!({"atomic":[{"create":"Loan","values":{"stock":id(n),"borrower":id(1),"quantity":1}}]}), &caller, &knobs, wire)
                .await
                .unwrap_err();
        assert_eq!(denied.code, "WIRE.NOT_EXPOSED");
        tx.rollback().await.unwrap();
        assert_eq!(loan_rows(&db, &schema).await, loans);
        assert_eq!(db.query_one(&format!("SELECT count(*) FROM {schema}.aip_audit"), &[]).await.unwrap().get::<_, i64>(0), audit_before);
        // First successful core operation is not committed independently when a later
        // internal create assignment breaches its target range.
        let tx = db.transaction().await.unwrap();
        let invalid = bundle_in(
            &tx,
            &f,
            &json!({"atomic":[request("Stock","checkout",id(n),json!({"qty":1})),request("Stock","checkout",id(n),json!({"qty":3}))]}),
            &caller,
            &knobs,
            wire,
        )
        .await
        .unwrap_err();
        assert_eq!(invalid.code, "WIRE.BAD_VALUE");
        tx.rollback().await.unwrap();
        assert_eq!(state(&db, &schema).await, initial);
        assert_eq!(loan_rows(&db, &schema).await, loans);
        assert_eq!(db.query_one(&format!("SELECT count(*) FROM {schema}.aip_audit"), &[]).await.unwrap().get::<_, i64>(0), audit_before);
        let tx = db.transaction().await.unwrap();
        let applied = apply_in_with_wire(&tx, &f, &request("Stock", "checkout", id(n), json!({"qty":2})), &caller, &knobs, wire).await.unwrap();
        assert_eq!(applied.changed, vec![EntityId::Number(n)]);
        assert!(applied.unchanged.is_empty());
        checks_in(&tx, &f, &caller, &knobs).await.unwrap();
        tx.commit().await.unwrap();
        let mut expected = loans.clone();
        expected.push((n, 1, 2));
        assert_eq!(loan_rows(&db, &schema).await, expected);
        assert_eq!(state(&db, &schema).await.iter().find(|(i, _)| *i == n).unwrap().1, 2);
        let tx = db.transaction().await.unwrap();
        let applied = apply_in_with_wire(&tx, &f, &request("Stock", "checkout", id(n), json!({"qty":2})), &caller, &knobs, wire).await.unwrap();
        assert_eq!(applied.changed, vec![EntityId::Number(n)]);
        checks_in(&tx, &f, &caller, &knobs).await.unwrap();
        tx.commit().await.unwrap();
        expected.push((n, 1, 2));
        assert_eq!(loan_rows(&db, &schema).await, expected);
        let tx = db.transaction().await.unwrap();
        let e = apply_in_with_wire(&tx, &f, &request("Stock", "checkout", id(n), json!({"qty":1})), &caller, &knobs, wire).await.unwrap_err();
        assert_eq!(e.code, "WIRE.INVALID_STATE");
        tx.rollback().await.unwrap();
        assert_eq!(loan_rows(&db, &schema).await, expected);
        assert_eq!(state(&db, &schema).await.iter().find(|(i, _)| *i == n).unwrap().1, 0);
        for amount in ["1.251", "1000000.00", "0.00", "-1.25"] {
            let tx = db.transaction().await.unwrap();
            let e =
                apply_in_with_wire(&tx, &f, &request("Account", "charge", id(n), json!({"amount":amount})), &caller, &knobs, wire).await.unwrap_err();
            assert_eq!(e.code, "WIRE.BAD_VALUE");
            tx.rollback().await.unwrap();
            assert_eq!(
                db.query_one(&format!("SELECT balance::text FROM {schema}.account WHERE id=$1"), &[&n]).await.unwrap().get::<_, String>(0),
                "10.00"
            );
            assert_eq!(db.query_one(&format!("SELECT count(*) FROM {schema}.fee WHERE account_id=$1"), &[&n]).await.unwrap().get::<_, i64>(0), 0);
        }
        let tx = db.transaction().await.unwrap();
        let charge =
            apply_in_with_wire(&tx, &f, &request("Account", "charge", id(n), json!({"amount":"1.25"})), &caller, &knobs, wire).await.unwrap();
        assert_eq!(charge.changed, vec![EntityId::Number(n)]);
        checks_in(&tx, &f, &caller, &knobs).await.unwrap();
        tx.commit().await.unwrap();
        let balance: String = db.query_one(&format!("SELECT balance::text FROM {schema}.account WHERE id=$1"), &[&n]).await.unwrap().get(0);
        assert_eq!(balance, "8.75");
        let amount: String = db.query_one(&format!("SELECT amount::text FROM {schema}.fee WHERE account_id=$1"), &[&n]).await.unwrap().get(0);
        assert_eq!(amount, "1.25");
        let audits = db
            .query(&format!("SELECT resource,transition,request_key FROM {schema}.aip_audit ORDER BY id OFFSET $1"), &[&audit_before])
            .await
            .unwrap();
        assert_eq!(audits.len(), 3);
        assert_eq!(
            audits.iter().map(|r| (r.get::<_, String>(0), r.get::<_, String>(1), r.get::<_, String>(2))).collect::<Vec<_>>(),
            vec![
                ("Stock".into(), "checkout".into(), "r01-native-core".into()),
                ("Stock".into(), "checkout".into(), "r01-native-core".into()),
                ("Account".into(), "charge".into(), "r01-native-core".into())
            ]
        );
    }
    assert_eq!(loan_rows(&db, &schema).await.len(), 4);
    assert_eq!(state(&db, &schema).await, vec![(1, 0), (2, 0), (3, 5)]);
    spike_v3_write::set_audit_table(None).unwrap();
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
