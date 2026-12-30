//! SEC-07: an operator may bind a transition or `$create` to row ownership. A delegated request then changes or creates only rows
//! whose owner field is the subject; without the binding the grantee's own policy is the only data scope (the documented default).
//! One test body: the delegation and audit tables are process-wide settings.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect_with_url, plan::Caller, sqlgen};
use spike_v3_write::{
    apply, audit_ddl, bundle,
    delegation::{self, DelegationCtx, DelegationTables, NewGrant},
    set_audit_table, Knobs,
};

// The administrator may close any ticket by policy; the owner field is what ties a ticket to a person.
const SOURCE: &str = r#"
resource Member {
  fields { id: Id }
  rows read when actor != null
}
actor Member
resource Ticket {
  fields { id: Id; owner: Member; closed: Bool; note: Text(0..20)? }
  rows read when actor != null
  transition close { allow actor != null; from closed = false; to closed = true }
  expose apply close { target id; bulk maxRows 5 }
  expose create { allow actor != null; fields owner, closed, note }
}
"#;

fn close(ids: &[i64]) -> Value {
    json!({"apply":"Ticket.close","target":{"ids":ids.iter().map(ToString::to_string).collect::<Vec<_>>()}})
}

fn create(owner: Option<&str>) -> Value {
    let mut values = json!({"closed":false,"note":"n"});
    if let Some(owner) = owner {
        values["owner"] = json!(owner);
    }
    json!({"atomic":[{"create":"Ticket","values":values}]})
}

fn knobs(delegation: Option<DelegationCtx>) -> Knobs {
    Knobs { audit_via: Some("apply"), audit_key: Some("k".into()), delegation, ..Knobs::default() }
}

#[tokio::test]
async fn a_delegated_write_is_confined_to_rows_the_subject_owns_when_the_operator_binds_the_operation() {
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let schema = format!("aip_delegown_{}", std::process::id());
    sqlgen::set_schema(&schema);
    let mut db = connect_with_url(aip_test_support::test_database_url!()).await.unwrap();
    for statement in sqlgen::create_ddl_in(&schema, &facts).unwrap() {
        db.batch_execute(&statement).await.unwrap();
    }
    db.batch_execute(&audit_ddl(&schema)).await.unwrap();
    db.batch_execute(&delegation::delegation_ddl(&schema)).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1),(2),(3); \
         INSERT INTO {schema}.ticket(id,owner_id,closed) VALUES (10,2,false),(11,2,false),(12,3,false),(13,3,false),(14,3,true),(15,2,false),(16,2,false),(17,1,false)"
    ))
    .await
    .unwrap();
    set_audit_table(Some(format!("{schema}.aip_audit"))).unwrap();
    let tables = DelegationTables {
        grants: format!("{schema}.aip_delegations"),
        required: format!("{schema}.aip_delegation_required"),
        owner: Some(format!("{schema}.aip_delegation_owner")),
    };
    delegation::set_delegation_tables(Some(tables.clone())).unwrap();
    let admin = Caller { actor_id: Some(1), now: "2026-12-26T00:00:00Z".into() };
    let for_subject = |subject: &str| DelegationCtx::new(1, subject.to_string(), "apply");
    let grant = |operation: &'static str| NewGrant {
        grantee_actor: 1,
        subject: "2",
        audience: "apply",
        resource: "Ticket",
        operation,
        valid_for_secs: 600,
        not_before_in_secs: 0,
        created_by: "ops",
    };
    delegation::create_grant(&db, &tables, &grant("close")).await.unwrap();
    delegation::create_grant(&db, &tables, &grant("$create")).await.unwrap();
    let reader = connect_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let closed = |id: i64| {
        let (db, schema) = (&reader, schema.clone());
        async move { db.query_one(&format!("SELECT closed FROM {schema}.ticket WHERE id={id}"), &[]).await.unwrap().get::<_, bool>(0) }
    };

    // Default contract: with a grant but no binding the grantee's own policy is the only data scope, so closing another person's
    // ticket "on behalf of" subject 2 is allowed. This is the documented behaviour, and the binding below is what narrows it.
    apply(&mut db, &facts, &close(&[13]), &admin, &knobs(Some(for_subject("2")))).await.unwrap();
    assert!(closed(13).await);

    // Operator validation: only a transition or `$create` of the definition, bound to a field that references the actor resource.
    for (resource, operation, field) in [
        ("Ticket", "close", "note"),
        ("Ticket", "close", "closed"),
        ("Ticket", "close", "id"),
        ("Ticket", "close", "nope"),
        ("Ticket", "reopen", "owner"),
        ("Nothing", "close", "owner"),
        ("Ticket", "close", "owner; DROP TABLE x"),
        ("Member", "close", "owner"),
    ] {
        assert!(delegation::bind_owner(&db, &tables, &facts, resource, operation, field, false).await.is_err(), "{resource}.{operation} {field}");
    }
    delegation::bind_owner(&db, &tables, &facts, "Ticket", "close", "owner", false).await.unwrap();
    delegation::bind_owner(&db, &tables, &facts, "Ticket", "$create", "owner", false).await.unwrap();

    // Rows of the subject: allowed. Rows of someone else, a mixed bulk and an already-closed row of someone else: the same uniform refusal,
    // and nothing is changed (the bulk is all or nothing, and the refusal does not tell "already closed" from "closed now").
    apply(&mut db, &facts, &close(&[10]), &admin, &knobs(Some(for_subject("2")))).await.unwrap();
    assert!(closed(10).await);
    for ids in [vec![12], vec![11, 12], vec![14]] {
        let e = apply(&mut db, &facts, &close(&ids), &admin, &knobs(Some(for_subject("2")))).await.unwrap_err();
        assert_eq!((e.code, e.msg.as_str()), ("WIRE.FORBIDDEN", "위임 권한 없음"), "{ids:?}");
    }
    assert!(!closed(11).await && !closed(12).await, "a refused delegated write changed nothing, even the subject's own row in the same bulk");
    // A subject other than the one granted is refused at the grant, before ownership is even considered.
    assert_eq!(apply(&mut db, &facts, &close(&[12]), &admin, &knobs(Some(for_subject("3")))).await.unwrap_err().code, "WIRE.FORBIDDEN");
    // An ordinary request (no subject) is not narrowed: the administrator acts under their own policy.
    apply(&mut db, &facts, &close(&[12]), &admin, &knobs(None)).await.unwrap();
    assert!(closed(12).await);

    // Create: the value for the owner field must be the subject itself. Another owner, a missing owner and an unrelated value fail.
    assert_eq!(bundle(&mut db, &facts, &create(Some("2")), &admin, &knobs(Some(for_subject("2")))).await.unwrap().created, 1);
    for owner in [Some("3"), None, Some("1")] {
        let e = bundle(&mut db, &facts, &create(owner), &admin, &knobs(Some(for_subject("2")))).await.unwrap_err();
        assert_eq!(e.code, "WIRE.FORBIDDEN", "{owner:?}");
    }
    let tickets: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.ticket"), &[]).await.unwrap().get(0);
    assert_eq!(tickets, 9, "only the one allowed create inserted a row");
    // The audit names the grantee as actor and the subject, for the allowed write only.
    let audited: Vec<(Option<i64>, Option<String>)> = db
        .query(&format!("SELECT actor_id, subject_id FROM {schema}.aip_audit WHERE transition='close' AND target_id=10"), &[])
        .await
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    assert_eq!(audited, vec![(Some(1), Some("2".to_string()))]);

    // Unbinding restores the default.
    delegation::bind_owner(&db, &tables, &facts, "Ticket", "close", "owner", true).await.unwrap();
    apply(&mut db, &facts, &close(&[15]), &admin, &knobs(Some(for_subject("2")))).await.unwrap();
    // A process that predates the owner table (no `owner` entry) binds nothing and stays at the default.
    delegation::bind_owner(&db, &tables, &facts, "Ticket", "close", "owner", false).await.unwrap();
    delegation::set_delegation_tables(Some(DelegationTables { owner: None, ..tables.clone() })).unwrap();
    apply(&mut db, &facts, &close(&[17]), &admin, &knobs(Some(for_subject("2")))).await.unwrap();
    assert!(closed(17).await);

    set_audit_table(None).unwrap();
    delegation::set_delegation_tables(None).unwrap();
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
