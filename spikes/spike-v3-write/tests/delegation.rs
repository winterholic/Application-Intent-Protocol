//! SEC-07: a delegated write needs an exact, unexpired, unrevoked grant; the audit row keeps the original actor and the subject.
//! One test body: the delegation and audit tables are process-wide settings, like the audit table itself.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect_with_url, plan::Caller, sqlgen};
use spike_v3_write::{
    apply, audit_ddl, bundle,
    delegation::{self, DelegationCtx, DelegationTables, NewGrant},
    set_audit_table, Knobs,
};

const SOURCE: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Order {
  fields { id: Id; owner: Member; paid: Bool; note: Text(0..20)? }
  rows read when owner = actor
  transition pay { allow owner = actor; from paid = false; to paid = true }
  transition refund { allow owner = actor; from paid = true; to paid = false }
  expose apply pay { target id; bulk maxRows 5 }
  expose apply refund { target id; bulk maxRows 5 }
  expose create { allow owner = actor; fields owner, paid, note }
}
"#;

fn pay(id: i64) -> Value {
    json!({"apply":"Order.pay","target":{"ids":[id.to_string()]}})
}
fn refund(id: i64) -> Value {
    json!({"apply":"Order.refund","target":{"ids":[id.to_string()]}})
}

async fn audit(db: &tokio_postgres::Client, schema: &str) -> Vec<(Option<i64>, String, i64, Option<String>, Option<i64>)> {
    db.query(&format!("SELECT actor_id,transition,target_id,subject_id,delegation_id FROM {schema}.aip_audit ORDER BY id"), &[])
        .await
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4)))
        .collect()
}

fn knobs(delegation: Option<DelegationCtx>) -> Knobs {
    Knobs { audit_via: Some("apply"), audit_key: Some("k".into()), delegation, ..Knobs::default() }
}

#[tokio::test]
async fn a_delegated_write_needs_an_exact_live_grant_and_the_audit_row_names_both_identities() {
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let schema = format!("aip_deleg_{}", std::process::id());
    sqlgen::set_schema(&schema);
    let mut db = connect_with_url(aip_test_support::test_database_url!()).await.unwrap();
    for statement in sqlgen::create_ddl_in(&schema, &facts).unwrap() {
        db.batch_execute(&statement).await.unwrap();
    }
    db.batch_execute(&audit_ddl(&schema)).await.unwrap();
    db.batch_execute(&delegation::delegation_ddl(&schema)).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1),(2),(3); \
         INSERT INTO {schema}.\"order\"(id,owner_id,paid) VALUES (10,1,false),(11,1,false),(12,1,false),(13,1,false),(14,1,false),(15,1,false)"
    ))
    .await
    .unwrap();
    set_audit_table(Some(format!("{schema}.aip_audit"))).unwrap();
    let tables = DelegationTables {
        grants: format!("{schema}.aip_delegations"),
        required: format!("{schema}.aip_delegation_required"),
        owner: Some(format!("{schema}.aip_delegation_owner")),
    };
    let caller = Caller { actor_id: Some(1), now: "2026-12-26T00:00:00Z".into() };
    let ctx = |grantee: i64, subject: &str| DelegationCtx::new(grantee, subject.to_string(), "apply");
    let new = |subject: &'static str, operation: &'static str, valid_for_secs: i64| NewGrant {
        grantee_actor: 1,
        subject,
        audience: "apply",
        resource: "Order",
        operation,
        valid_for_secs,
        not_before_in_secs: 0,
        created_by: "ops",
    };

    // Delegation not installed in this process: a request naming a subject is refused, not ignored.
    delegation::set_delegation_tables(None).unwrap();
    assert_eq!(apply(&mut db, &facts, &pay(10), &caller, &knobs(Some(ctx(1, "2")))).await.unwrap_err().code, "WIRE.FORBIDDEN");
    delegation::set_delegation_tables(Some(tables.clone())).unwrap();

    // No grant at all: one uniform refusal, and nothing changed.
    let denied = apply(&mut db, &facts, &pay(10), &caller, &knobs(Some(ctx(1, "2")))).await.unwrap_err();
    assert_eq!((denied.code, denied.msg.as_str()), ("WIRE.FORBIDDEN", "위임 권한 없음"));
    let paid = |id: i64| format!("SELECT paid FROM {schema}.\"order\" WHERE id={id}");
    assert!(!db.query_one(&paid(10), &[]).await.unwrap().get::<_, bool>(0));

    // A grant is scoped to (grantee, subject, audience, resource, operation).
    let grant = delegation::create_grant(&db, &tables, &new("2", "pay", 600)).await.unwrap();
    assert!(apply(&mut db, &facts, &pay(10), &caller, &knobs(Some(ctx(1, "2")))).await.is_ok());
    // Different operation (confused deputy), different subject, different grantee, different audience: the same refusal each time.
    let others = [
        (refund(10), ctx(1, "2")),
        (pay(11), ctx(1, "3")),
        (pay(11), ctx(2, "2")),
        (pay(11), DelegationCtx::new(1, "2".into(), "job")),
        (pay(11), DelegationCtx::new(1, "2".into(), "read")),
    ];
    for (request, delegated) in others {
        let e = apply(&mut db, &facts, &request, &caller, &knobs(Some(delegated))).await.unwrap_err();
        assert_eq!((e.code, e.msg.as_str()), ("WIRE.FORBIDDEN", "위임 권한 없음"), "{request}");
    }
    // The same grant does not turn a write the grantee may not do into one it may: the grantee's own policy still decides.
    let stranger = Caller { actor_id: Some(2), now: caller.now.clone() };
    let own = delegation::create_grant(&db, &tables, &NewGrant { grantee_actor: 2, ..new("3", "pay", 600) }).await.unwrap();
    let e = apply(&mut db, &facts, &pay(11), &stranger, &knobs(Some(ctx(2, "3")))).await.unwrap_err();
    assert!(["WIRE.MISSING_TARGET", "WIRE.FORBIDDEN"].contains(&e.code), "own policy still applies: {}", e.code);
    assert!(!db.query_one(&paid(11), &[]).await.unwrap().get::<_, bool>(0), "grantee 2 owns no order: the grant created nothing");
    let _ = own;

    // The audit row keeps the original actor (the grantee) and names the subject and the grant.
    assert_eq!(audit(&db, &schema).await, vec![(Some(1), "pay".to_string(), 10, Some("2".to_string()), Some(grant))]);
    // An ordinary (non delegated) write keeps NULL subject columns.
    apply(&mut db, &facts, &pay(11), &caller, &knobs(None)).await.unwrap();
    assert_eq!(audit(&db, &schema).await[1], (Some(1), "pay".to_string(), 11, None, None));

    // Revocation: the next request is refused; revoking twice is harmless.
    assert!(delegation::revoke_grant(&db, &tables, grant).await.unwrap());
    assert!(!delegation::revoke_grant(&db, &tables, grant).await.unwrap());
    assert_eq!(apply(&mut db, &facts, &pay(12), &caller, &knobs(Some(ctx(1, "2")))).await.unwrap_err().code, "WIRE.FORBIDDEN");

    // Expiry and not-before: a grant outside its window is refused.
    let short = delegation::create_grant(&db, &tables, &new("2", "pay", 1)).await.unwrap();
    assert!(apply(&mut db, &facts, &pay(12), &caller, &knobs(Some(ctx(1, "2")))).await.is_ok());
    db.execute(
        &format!(
            "UPDATE {} SET expires_at = clock_timestamp() - interval '1 second', not_before = clock_timestamp() - interval '1 minute' WHERE id=$1",
            tables.grants
        ),
        &[&short],
    )
    .await
    .unwrap();
    assert_eq!(apply(&mut db, &facts, &pay(13), &caller, &knobs(Some(ctx(1, "2")))).await.unwrap_err().code, "WIRE.FORBIDDEN");
    let future = NewGrant { not_before_in_secs: 3600, ..new("2", "pay", 600) };
    delegation::create_grant(&db, &tables, &future).await.unwrap();
    assert_eq!(apply(&mut db, &facts, &pay(13), &caller, &knobs(Some(ctx(1, "2")))).await.unwrap_err().code, "WIRE.FORBIDDEN");

    // Grant creation is bounded and refuses a self grant, malformed names, unknown audience and a window over 30 days.
    for bad in [
        NewGrant { subject: "1", ..new("1", "pay", 60) },
        NewGrant { subject: "2; DROP", ..new("2", "pay", 60) },
        NewGrant { audience: "admin", ..new("2", "pay", 60) },
        NewGrant { resource: "Order\"", ..new("2", "pay", 60) },
        new("2", "pay", 31 * 24 * 3600),
        new("2", "pay", 0),
    ] {
        assert!(delegation::create_grant(&db, &tables, &bad).await.is_err(), "{bad:?}");
    }

    // A transition marked delegation-only refuses an ordinary request, and still runs under a grant.
    delegation::require_operation(&db, &tables, "Order", "refund", true).await.unwrap();
    assert_eq!(apply(&mut db, &facts, &refund(10), &caller, &knobs(None)).await.unwrap_err().code, "WIRE.FORBIDDEN");
    let g = delegation::create_grant(&db, &tables, &new("2", "refund", 600)).await.unwrap();
    assert!(apply(&mut db, &facts, &refund(10), &caller, &knobs(Some(ctx(1, "2")))).await.is_ok());
    assert_eq!(audit(&db, &schema).await.last().unwrap(), &(Some(1), "refund".to_string(), 10, Some("2".to_string()), Some(g)));
    delegation::require_operation(&db, &tables, "Order", "refund", false).await.unwrap();
    assert!(apply(&mut db, &facts, &refund(11), &caller, &knobs(None)).await.is_ok());

    // A create is covered by `$create`; a bundle keeps every operation's own audit row attributable.
    let create = json!({"atomic":[{"create":"Order","values":{"owner":"1","paid":false,"note":"n"}}]});
    assert_eq!(bundle(&mut db, &facts, &create, &caller, &knobs(Some(ctx(1, "2")))).await.unwrap_err().code, "WIRE.FORBIDDEN");
    let cg = delegation::create_grant(&db, &tables, &new("2", "$create", 600)).await.unwrap();
    assert_eq!(bundle(&mut db, &facts, &create, &caller, &knobs(Some(ctx(1, "2")))).await.unwrap().created, 1);
    let last = audit(&db, &schema).await.pop().unwrap();
    assert_eq!((last.1.as_str(), last.3.as_deref(), last.4), ("$create", Some("2"), Some(cg)));

    // Expiry race: a grant that ends before COMMIT cannot be used even though it was valid when the statement ran.
    let racing = delegation::create_grant(&db, &tables, &new("2", "pay", 1)).await.unwrap();
    let tx_db = &mut db;
    let tx = tx_db.transaction().await.unwrap();
    let racing_ctx = ctx(1, "2");
    spike_v3_write::apply_in(&tx, &facts, &pay(14), &caller, &knobs(Some(racing_ctx.clone()))).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1300)).await;
    let late = delegation::recheck_before_commit(&tx, Some(&racing_ctx)).await.unwrap_err();
    assert_eq!(late.code, "WIRE.FORBIDDEN");
    tx.rollback().await.unwrap();
    let _ = racing;
    assert!(!db.query_one(&paid(14), &[]).await.unwrap().get::<_, bool>(0), "the rolled back write left no trace");

    // Revocation is atomic with an in-flight transaction: the grant row is locked FOR SHARE, so the revoke waits for the
    // transaction, and the transaction's own write is already attributed to a grant that was live when it ran.
    let live = delegation::create_grant(&db, &tables, &new("2", "pay", 600)).await.unwrap();
    let tx = db.transaction().await.unwrap();
    let held = ctx(1, "2");
    spike_v3_write::apply_in(&tx, &facts, &pay(15), &caller, &knobs(Some(held.clone()))).await.unwrap();
    let url = aip_test_support::test_database_url!();
    let revoker = connect_with_url(url).await.unwrap();
    let revoke_tables = tables.clone();
    let revoke = tokio::spawn(async move { delegation::revoke_grant(&revoker, &revoke_tables, live).await });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!revoke.is_finished(), "revocation waits for the transaction that relies on the grant");
    tx.commit().await.unwrap();
    assert!(revoke.await.unwrap().unwrap());
    assert_eq!(apply(&mut db, &facts, &pay(15), &caller, &knobs(Some(ctx(1, "2")))).await.unwrap_err().code, "WIRE.FORBIDDEN");

    set_audit_table(None).unwrap();
    delegation::set_delegation_tables(None).unwrap();
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
