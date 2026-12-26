//! SEC-14 consent gate at transaction level: the cases an HTTP caller cannot construct (no actor, a delegated request) fail closed.
use spike_v2_read::connect_with_url;
use spike_v3_write::consent_gate::{self, ConsentTables};

#[tokio::test]
async fn the_gate_fails_closed_without_an_actor_or_for_a_delegated_request_and_follows_the_latest_consent_event() {
    let schema = format!("aip_consentgate_{}", std::process::id());
    let mut db = connect_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "CREATE SCHEMA {schema}; \
         CREATE TABLE {schema}.aip_consent_required(resource text NOT NULL, operation text NOT NULL, purpose text NOT NULL, version text, PRIMARY KEY(resource, operation)); \
         CREATE TABLE {schema}.aip_consent_events(id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, actor_id bigint NOT NULL, purpose text NOT NULL, version text NOT NULL, action text NOT NULL)"
    ))
    .await
    .unwrap();
    let tables = ConsentTables { required: format!("{schema}.aip_consent_required"), events: format!("{schema}.aip_consent_events") };
    // Names that could reach SQL are refused on both sides.
    assert!(consent_gate::set_consent_tables(Some(ConsentTables { required: "x; DROP".into(), events: tables.events.clone() })).is_err());
    assert!(consent_gate::require(&db, &tables, "Order", "pay; DROP", "marketing", None, false).await.is_err());
    assert!(consent_gate::require(&db, &tables, "Order", "pay", "marketing", Some("v 1"), false).await.is_err());

    // Not installed in this process: nothing is checked.
    consent_gate::set_consent_tables(None).unwrap();
    assert_eq!(check(&mut db, None, false, "pay").await, Ok(()));
    consent_gate::set_consent_tables(Some(tables.clone())).unwrap();
    assert!(consent_gate::require(&db, &tables, "Order", "pay", "marketing", None, false).await.unwrap());

    assert_eq!(check(&mut db, Some(1), false, "refund").await, Ok(()), "an operation without a requirement is untouched");
    assert_eq!(check(&mut db, Some(1), false, "pay").await, Err("WIRE.CONSENT_REQUIRED"), "no event yet");
    db.batch_execute(&format!("INSERT INTO {schema}.aip_consent_events(actor_id,purpose,version,action) VALUES (1,'marketing','v1','GIVE'),(2,'marketing','v1','WITHDRAW'),(3,'other','v1','GIVE')")).await.unwrap();
    assert_eq!(check(&mut db, Some(1), false, "pay").await, Ok(()));
    assert_eq!(check(&mut db, Some(2), false, "pay").await, Err("WIRE.CONSENT_REQUIRED"), "withdrawn");
    assert_eq!(check(&mut db, Some(3), false, "pay").await, Err("WIRE.CONSENT_REQUIRED"), "consent to another purpose");
    assert_eq!(check(&mut db, None, false, "pay").await, Err("WIRE.CONSENT_REQUIRED"), "a service principal has no consent to give");
    assert_eq!(check(&mut db, Some(1), true, "pay").await, Err("WIRE.CONSENT_REQUIRED"), "the grantee's consent is not the subject's");

    // The latest event wins, in both directions.
    db.batch_execute(&format!(
        "INSERT INTO {schema}.aip_consent_events(actor_id,purpose,version,action) VALUES (1,'marketing','v1','WITHDRAW'),(2,'marketing','v1','GIVE')"
    ))
    .await
    .unwrap();
    assert_eq!(check(&mut db, Some(1), false, "pay").await, Err("WIRE.CONSENT_REQUIRED"));
    assert_eq!(check(&mut db, Some(2), false, "pay").await, Ok(()));
    // An exact version.
    consent_gate::require(&db, &tables, "Order", "pay", "marketing", Some("v2"), false).await.unwrap();
    assert_eq!(check(&mut db, Some(2), false, "pay").await, Err("WIRE.CONSENT_REQUIRED"), "v1 given, v2 required");
    db.batch_execute(&format!("INSERT INTO {schema}.aip_consent_events(actor_id,purpose,version,action) VALUES (2,'marketing','v2','GIVE')"))
        .await
        .unwrap();
    assert_eq!(check(&mut db, Some(2), false, "pay").await, Ok(()));
    // The log unreadable: refused, and not mistaken for "no requirement".
    db.batch_execute(&format!("ALTER TABLE {schema}.aip_consent_events RENAME TO moved")).await.unwrap();
    assert_eq!(check(&mut db, Some(2), false, "pay").await, Err("WIRE.DB_UNAVAILABLE"));

    consent_gate::set_consent_tables(None).unwrap();
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}

async fn check(db: &mut tokio_postgres::Client, actor: Option<i64>, delegated: bool, operation: &str) -> Result<(), &'static str> {
    let tx = db.transaction().await.unwrap();
    let result = consent_gate::gate(&tx, actor, delegated, "Order", operation).await.map_err(|r| r.code);
    tx.rollback().await.unwrap();
    result
}
