//! Real ciphertext delete and audit oracle at the existing native candidate boundary.
//! This tests logical PostgreSQL row deletion, never physical erasure, KEK destruction,
//! backup removal or listener/operational activation.
use aip_crypto::{cell::parse_header, provider::LocalProvider};
use aip_execution::{
    encryption::{DekStore, Scope},
    read_opener::StoreOpener,
    write_sealer::StoreSealer,
};
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{
    connect,
    opened::execute_opened,
    plan::{plan_read, Caller},
    sqlgen,
};
use spike_v3_write::{apply, audit_ddl, bundle, set_audit_table, Knobs};
use std::sync::Arc;
use tokio_postgres::Client;

const OLD: &str = "fixture-old:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";
const NEW: &str = "fixture-new:CAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAg=";
const V0: &str = "encrypted-delete-old-ref-9f2c";
const N0: &str = "encrypted-delete-old-service-77d0";
const V1: &str = "encrypted-delete-new-ref-41ab";
const V2: &str = "encrypted-delete-unrelated-ref-a019";
const N2: &str = "encrypted-delete-unrelated-service-c3e9";

const SOURCE: &str = r#"
resource Member { fields { id: Id } rows read when true }
actor Member
resource Project { fields { id: Id } rows read when true }
resource Secret {
  fields {
    id: Id
    owner: Member
    project: Project
    value: Text(1..100) encrypted(scope: project)
    note: Text(1..100)? encrypted(scope: service)
  }
  rows read when owner = actor
  expose read {
    select id, value, note
    sort id
    budget { rows 10; depth 1; deadline 2s; cost 1000 }
  }
  expose create { allow owner = actor; fields owner, project, value, note }
  transition erase { from true; delete; allow owner = actor }
  expose apply erase { target id; bulk maxRows 2 }
}
"#;

fn old() -> LocalProvider {
    LocalProvider::from_spec(OLD, "fixture-old").unwrap()
}
fn new() -> LocalProvider {
    LocalProvider::from_spec(NEW, "fixture-new").unwrap()
}
fn retained() -> LocalProvider {
    LocalProvider::from_spec(&format!("{OLD},{NEW}"), "fixture-new").unwrap()
}
fn caller(actor_id: Option<i64>) -> Caller {
    Caller { actor_id, now: "2026-12-25T00:00:00Z".into() }
}
fn erase(ids: &[&str]) -> Value {
    json!({"apply":"Secret.erase","target":{"ids":ids}})
}

type Stored = (i64, i64, i64, String, Option<String>);

async fn rows(db: &Client, schema: &str) -> Vec<Stored> {
    db.query(&format!("SELECT id,owner_id,project_id,value,note FROM {schema}.secret ORDER BY id"), &[])
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4)))
        .collect()
}
async fn audits(db: &Client, schema: &str) -> Vec<Value> {
    db.query(&format!("SELECT row_to_json(a)::jsonb FROM {schema}.aip_audit a ORDER BY id"), &[])
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.get(0))
        .collect()
}
async fn metadata(db: &Client, store: &DekStore) -> Vec<String> {
    let infra = store.infrastructure_schema();
    let mut out: Vec<String> = db
        .query(&format!("SELECT row_to_json(d)::text FROM {infra}.aip_encryption_deks d ORDER BY scope_kind,scope_id,version"), &[])
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.get(0))
        .collect();
    out.extend(
        db.query(&format!("SELECT row_to_json(s)::text FROM {infra}.aip_encryption_scopes s ORDER BY scope_kind,scope_id"), &[])
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.get::<_, String>(0)),
    );
    out
}
async fn outbox(db: &Client, schema: &str) -> Option<i64> {
    let table = format!("{schema}.aip_outbox");
    let exists: bool = db.query_one("SELECT to_regclass($1) IS NOT NULL", &[&table]).await.unwrap().get(0);
    if exists {
        Some(db.query_one(&format!("SELECT count(*)::bigint FROM {table}"), &[]).await.unwrap().get(0))
    } else {
        None
    }
}
async fn create(db: &mut Client, facts: &Value, knobs: &Knobs, id: &str, owner: i64, value: &str, note: Option<&str>) {
    let owner_id = owner.to_string();
    let r = bundle(
        db,
        facts,
        &json!({"atomic":[{"create":"Secret","values":{"id":id,"owner":owner_id,"project":"1","value":value,"note":note}}]}),
        &caller(Some(owner)),
        knobs,
    )
    .await
    .unwrap();
    assert_eq!(r.created, 1);
}
async fn read(db: &mut Client, facts: &Value, store: &DekStore, owner: Option<i64>) -> Vec<Value> {
    let plan = plan_read(facts, &json!({"read":"Secret","select":["id","value","note"],"sort":[{"field":"id"}]}), &caller(owner)).unwrap();
    execute_opened(db, &plan, &StoreOpener::new(store.clone(), retained())).await.unwrap()
}
fn assert_redacted_audit(audit: &Value, key: &str, id: i64, version: u32, service_version: Option<u32>) {
    let marker = |version: u32| json!({"$encrypted":true,"changed":true,"keyVersion":version});
    assert_eq!(audit["actor_id"], json!(1));
    assert_eq!(audit["via"], json!("apply"));
    assert_eq!(audit["request_key"], json!(key));
    assert_eq!(audit["resource"], json!("Secret"));
    assert_eq!(audit["transition"], json!("erase"));
    assert_eq!(audit["target_id"], json!(id));
    assert_eq!(
        audit["before"],
        json!({"id":id,"owner":1,"project":1,"value":marker(version),"note":service_version.map(marker).unwrap_or(Value::Null)})
    );
    assert!(audit["after"].is_null());
}
fn assert_no_secret_audit(audits: &[Value], originals: &[Stored]) {
    let text = serde_json::to_string(audits).unwrap();
    for canary in [V0, N0, V1, V2, N2, OLD.split_once(':').unwrap().1, NEW.split_once(':').unwrap().1] {
        assert!(!text.contains(canary), "audit contains plaintext or raw fixture KEK");
    }
    for stored in originals {
        assert!(!text.contains(stored.3.as_str()), "audit contains raw encrypted ref frame");
        if let Some(note) = stored.4.as_ref() {
            assert!(!text.contains(note.as_str()), "audit contains raw encrypted service frame");
        }
    }
}

#[tokio::test]
async fn native_encrypted_delete_preserves_other_rows_and_redacts_audit() {
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    assert_eq!(spike_v1_fixture::sema::require_supported_runtime(&facts).unwrap_err().code, "DEF.ENCRYPTION_RUNTIME_UNAVAILABLE");
    let schema = format!("aip_encdelete_{}", std::process::id());
    sqlgen::set_schema(&schema);
    let store = DekStore::new(&schema).unwrap();
    let mut db = connect().await;
    for statement in sqlgen::ddl(&facts).unwrap() {
        db.batch_execute(&statement).await.unwrap();
    }
    db.batch_execute(&store.ddl()).await.unwrap();
    db.batch_execute(&audit_ddl(&schema)).await.unwrap();
    set_audit_table(Some(format!("{schema}.aip_audit"))).unwrap();
    db.batch_execute(&format!("INSERT INTO {schema}.member(id) VALUES(1),(2); INSERT INTO {schema}.project(id) VALUES(1)")).await.unwrap();

    let service = Scope::service();
    let project = Scope::reference("Project", "1").unwrap();
    let tx = db.transaction().await.unwrap();
    store.ensure_active_in(&tx, &service, &old()).await.unwrap();
    store.ensure_active_in(&tx, &project, &old()).await.unwrap();
    tx.commit().await.unwrap();
    let old_knobs = Knobs { seal: Some(Arc::new(StoreSealer::new(store.clone(), old(), connect().await))), ..Knobs::default() };
    create(&mut db, &facts, &old_knobs, "100", 1, V0, Some(N0)).await;
    drop(old_knobs);
    let tx = db.transaction().await.unwrap();
    let new_project = store.promote_in(&tx, &project, 1, &new()).await.unwrap();
    let new_service = store.promote_in(&tx, &service, 1, &new()).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(new_project.dek().version(), 2);
    assert_eq!(new_service.dek().version(), 2);
    let seal = Arc::new(StoreSealer::new(store.clone(), retained(), connect().await));
    let new_knobs = Knobs { seal: Some(seal.clone()), ..Knobs::default() };
    create(&mut db, &facts, &new_knobs, "101", 1, V1, None).await;
    create(&mut db, &facts, &new_knobs, "102", 2, V2, Some(N2)).await;

    let original = rows(&db, &schema).await;
    assert_eq!(original.len(), 3);
    assert_eq!(original.iter().map(|r| (r.0, r.1, r.2)).collect::<Vec<_>>(), [(100, 1, 1), (101, 1, 1), (102, 2, 1)]);
    for (r, version, note_version) in [(&original[0], 1, Some(1)), (&original[1], 2, None), (&original[2], 2, Some(2))] {
        let h = parse_header(&r.3).unwrap();
        assert_eq!(h.version, version);
        assert_eq!(r.4.as_ref().map(|note| parse_header(note).unwrap().version), note_version);
        for canary in [V0, N0, V1, V2, N2] {
            assert!(!r.3.contains(canary) && !r.4.as_ref().is_some_and(|note| note.contains(canary)));
        }
    }
    assert_eq!(read(&mut db, &facts, &store, Some(1)).await, vec![json!({"id":100,"value":V0,"note":N0}), json!({"id":101,"value":V1,"note":null})]);
    assert_eq!(read(&mut db, &facts, &store, Some(2)).await, vec![json!({"id":102,"value":V2,"note":N2})]);
    let audit_before = audits(&db, &schema).await;
    let metadata_before = metadata(&db, &store).await;
    let outbox_before = outbox(&db, &schema).await;
    assert_eq!(metadata_before.len(), 6);
    assert_no_secret_audit(&audit_before, &original);

    let deny_knobs = Knobs { audit_via: Some("apply"), audit_key: Some("deny".into()), seal: Some(seal.clone()), ..Knobs::default() };
    // Hidden/missing IDs must not distinguish cross-owner vs absent or leave partial mutations.
    for (actor, request) in [
        (Some(2), erase(&["100"])),
        (Some(1), erase(&["102"])),
        (None, erase(&["100"])),
        (Some(1), erase(&["100", "102"])),
        (Some(1), erase(&["999"])),
    ] {
        assert_eq!(apply(&mut db, &facts, &request, &caller(actor), &deny_knobs).await.unwrap_err().code, "WIRE.MISSING_TARGET");
        assert_eq!(rows(&db, &schema).await, original);
        assert_eq!(audits(&db, &schema).await, audit_before);
        assert_eq!(metadata(&db, &store).await, metadata_before);
        assert_eq!(outbox(&db, &schema).await, outbox_before);
    }
    // A later denied step must not commit an earlier permitted delete or an audit row.
    let denied_bundle = json!({"atomic":[erase(&["101"]),erase(&["102"])]});
    assert_eq!(bundle(&mut db, &facts, &denied_bundle, &caller(Some(1)), &deny_knobs).await.unwrap_err().code, "WIRE.MISSING_TARGET");
    assert_eq!(rows(&db, &schema).await, original);
    assert_eq!(audits(&db, &schema).await, audit_before);

    let erase_old = Knobs { audit_via: Some("apply"), audit_key: Some("delete-old".into()), seal: Some(seal.clone()), ..Knobs::default() };
    let result = apply(&mut db, &facts, &erase(&["100"]), &caller(Some(1)), &erase_old).await.unwrap();
    assert_eq!(result.changed, [100]);
    assert!(result.unchanged.is_empty());
    assert_eq!(rows(&db, &schema).await, original[1..].to_vec());
    let audit_after_old = audits(&db, &schema).await;
    assert_eq!(audit_after_old.len(), audit_before.len() + 1);
    assert_eq!(&audit_after_old[..audit_before.len()], audit_before.as_slice());
    assert_redacted_audit(audit_after_old.last().unwrap(), "delete-old", 100, 1, Some(1));
    assert_no_secret_audit(&audit_after_old, &original);
    assert_eq!(read(&mut db, &facts, &store, Some(1)).await, vec![json!({"id":101,"value":V1,"note":null})]);

    let erase_new = Knobs { audit_via: Some("apply"), audit_key: Some("delete-new".into()), seal: Some(seal), ..Knobs::default() };
    let result = apply(&mut db, &facts, &erase(&["101"]), &caller(Some(1)), &erase_new).await.unwrap();
    assert_eq!(result.changed, [101]);
    assert!(result.unchanged.is_empty());
    assert_eq!(rows(&db, &schema).await, vec![original[2].clone()]);
    let final_audit = audits(&db, &schema).await;
    assert_eq!(final_audit.len(), audit_before.len() + 2);
    assert_eq!(&final_audit[..audit_after_old.len()], audit_after_old.as_slice());
    assert_redacted_audit(final_audit.last().unwrap(), "delete-new", 101, 2, None);
    assert_no_secret_audit(&final_audit, &original);
    // No logical resource rows for either deleted id, no newly created outbox, no key removal/rotation.
    assert!(read(&mut db, &facts, &store, Some(1)).await.is_empty());
    assert!(read(&mut db, &facts, &store, None).await.is_empty());
    assert_eq!(read(&mut db, &facts, &store, Some(2)).await, vec![json!({"id":102,"value":V2,"note":N2})]);
    assert_eq!(metadata(&db, &store).await, metadata_before);
    assert_eq!(outbox(&db, &schema).await, outbox_before);
    assert_eq!(apply(&mut db, &facts, &erase(&["100"]), &caller(Some(1)), &erase_old).await.unwrap_err().code, "WIRE.MISSING_TARGET");
    assert_eq!(audits(&db, &schema).await, final_audit);
    assert_eq!(spike_v1_fixture::sema::require_supported_runtime(&facts).unwrap_err().code, "DEF.ENCRYPTION_RUNTIME_UNAVAILABLE");
    set_audit_table(None).unwrap();
    db.batch_execute(&format!(
        "SET lock_timeout='2s'; SET statement_timeout='5s'; DROP SCHEMA {schema} CASCADE; DROP SCHEMA {} CASCADE",
        store.infrastructure_schema()
    ))
    .await
    .unwrap();
    println!("logical native deletion: two owned rows removed, unrelated ciphertext intact, denied mixed/atomic deletion unchanged, two redacted audit markers, retained key metadata");
}
