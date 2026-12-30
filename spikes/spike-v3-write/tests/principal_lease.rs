//! SEC-05: the principal lease of a write transaction at the isolation levels the write path uses, on a real PostgreSQL.
use spike_v3_write::lease::{self, PrincipalLease};

const DB: &str = aip_test_support::test_database_url!();

/// Both tests use the process-wide schema name of the SQL generator, so they take turns.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Schema(String);
impl Drop for Schema {
    fn drop(&mut self) {
        let _ = std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {} CASCADE", self.0)]).output();
    }
}

fn principal() -> PrincipalLease {
    PrincipalLease { issuer: "test".into(), subject: "s".into(), actor_id: 7, issued_at: 100, min_iat: 0, actor_resource: None }
}

async fn setup() -> (Schema, spike_v2_read::OwnedConnection) {
    let schema = format!("aip_lease_{}", std::process::id());
    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    db.batch_execute(&format!(
        "DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}; \
         CREATE TABLE {schema}.aip_principals(issuer text, subject text, actor_id bigint NOT NULL, enabled boolean NOT NULL DEFAULT true, min_iat bigint NOT NULL DEFAULT 0, PRIMARY KEY(issuer, subject)); \
         INSERT INTO {schema}.aip_principals(issuer, subject, actor_id) VALUES ('test','s',7)"
    ))
    .await
    .unwrap();
    spike_v2_read::sqlgen::try_set_schema(&schema).unwrap();
    (Schema(schema), db)
}

async fn run<F: std::future::Future>(future: F) -> F::Output {
    lease::scope(async {
        assert!(lease::bind(principal()));
        assert!(!lease::bind(principal()), "a principal can be bound once; a later layer cannot swap it");
        future.await
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_lease_refuses_what_changed_before_and_blocks_what_changes_after() {
    let _serial = SERIAL.lock().await;
    let (cleanup, mut db) = setup().await;
    let schema = cleanup.0.clone();
    // No bound principal: nothing to lease, behaviour unchanged.
    {
        let tx = db.transaction().await.unwrap();
        assert!(lease::recheck_before_commit(&tx).await.is_ok());
    }
    run(async {
        for level in ["READ COMMITTED", "REPEATABLE READ", "SERIALIZABLE"] {
            // Valid principal: the lease is granted and holds a share lock.
            let tx = db.transaction().await.unwrap();
            tx.batch_execute(&format!("SET TRANSACTION ISOLATION LEVEL {level}")).await.unwrap();
            tx.query("SELECT 1", &[]).await.unwrap();
            lease::recheck_before_commit(&tx).await.unwrap();
            let blocked = {
                let other = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
                other.batch_execute("SET lock_timeout = '300ms'").await.unwrap();
                other.batch_execute(&format!("UPDATE {schema}.aip_principals SET enabled = false")).await
            };
            let error = blocked.expect_err(&format!("{level}: a revocation must wait for the lease holder"));
            assert_eq!(error.code().map(|c| c.code()), Some("55P03"), "{level}: lock timeout, not success: {error}");
            tx.commit().await.unwrap();

            // Revoked after the transaction took its snapshot: refused, or a serialization conflict that the owned retry repeats.
            let tx = db.transaction().await.unwrap();
            tx.batch_execute(&format!("SET TRANSACTION ISOLATION LEVEL {level}")).await.unwrap();
            tx.query(&format!("SELECT 1 FROM {schema}.aip_principals"), &[]).await.unwrap();
            let other = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
            other.batch_execute(&format!("UPDATE {schema}.aip_principals SET enabled = false")).await.unwrap();
            let refused = lease::recheck_before_commit(&tx).await.expect_err(&format!("{level}: a committed revocation must refuse the write"));
            assert!(["WIRE.UNAUTHENTICATED", "WIRE.CONFLICT"].contains(&refused.code), "{level}: {}", refused.code);
            if level != "READ COMMITTED" {
                assert_eq!(refused.code, "WIRE.CONFLICT", "{level}: snapshot isolation reports a serialization conflict the retry loop owns");
            } else {
                assert_eq!(refused.code, "WIRE.UNAUTHENTICATED");
            }
            drop(tx);
            other.batch_execute(&format!("UPDATE {schema}.aip_principals SET enabled = true")).await.unwrap();
        }
        // Changed identity fields are refused whatever the snapshot: another actor, a bumped min_iat, a deleted row.
        for (change, what) in [("actor_id = 8", "rebound to another actor"), ("min_iat = 101", "min_iat advanced past the token")] {
            db.batch_execute(&format!("UPDATE {schema}.aip_principals SET {change}")).await.unwrap();
            let tx = db.transaction().await.unwrap();
            let refused = lease::recheck_before_commit(&tx).await.expect_err(what);
            assert_eq!(refused.code, "WIRE.UNAUTHENTICATED", "{what}");
            drop(tx);
            db.batch_execute(&format!("UPDATE {schema}.aip_principals SET actor_id = 7, min_iat = 0")).await.unwrap();
        }
        db.batch_execute(&format!("DELETE FROM {schema}.aip_principals")).await.unwrap();
        let tx = db.transaction().await.unwrap();
        assert_eq!(lease::recheck_before_commit(&tx).await.expect_err("principal row deleted").code, "WIRE.UNAUTHENTICATED");
    })
    .await;
}

/// An actor that is a resource of the application (a uuid actor behind an identity row, or an adopted external actor table) can
/// be deleted without touching the principal row. The lease covers that row too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_actor_resource_row_is_leased_with_the_principal_and_its_deletion_is_ordered_against_the_write() {
    let _serial = SERIAL.lock().await;
    let (cleanup, db) = setup().await;
    let schema = cleanup.0.clone();
    db.batch_execute(&format!(
        "CREATE TABLE {schema}.member_uuid(id uuid PRIMARY KEY); \
         CREATE TABLE {schema}.aip_actor_identities(id bigint PRIMARY KEY, resource_id uuid NOT NULL); \
         INSERT INTO {schema}.member_uuid VALUES ('00000000-0000-4000-8000-000000000007'); \
         INSERT INTO {schema}.aip_actor_identities VALUES (7, '00000000-0000-4000-8000-000000000007'); \
         CREATE TABLE {schema}.member_ext(id bigint PRIMARY KEY); INSERT INTO {schema}.member_ext VALUES (7)"
    ))
    .await
    .unwrap();
    // The mapping mirrors the authenticator's for each mode; a principal-only actor has none.
    let uuid = lease::actor_resource(&serde_json::json!({"actor": "MemberUuid", "resources": {"MemberUuid": {"idKind": "uuid"}}}))
        .expect("a uuid actor is a resource");
    let external = lease::actor_resource(&serde_json::json!({"actor": "MemberExt", "externalStorage": {"x": 1}, "actorMode": "resource"}))
        .expect("an adopted external actor is a resource");
    assert_eq!((uuid.table.as_str(), uuid.uuid, external.table.as_str(), external.uuid), ("member_uuid", true, "member_ext", false));
    let (uuid_sql, external_sql) = (lease::actor_row_sql(&uuid), lease::actor_row_sql(&external));
    assert!(uuid_sql.contains("aip_actor_identities") && uuid_sql.ends_with("FOR SHARE"), "{uuid_sql}");
    assert!(!external_sql.contains("aip_actor_identities") && external_sql.ends_with("FOR SHARE"), "{external_sql}");
    assert_eq!(lease::actor_resource(&serde_json::json!({"actor": "Member"})), None, "a managed or plain actor has no separate row to lease");
    assert_eq!(lease::actor_resource(&serde_json::json!({"actor": "Member", "externalStorage": {"x": 1}, "actorMode": "principal"})), None);

    for (mode, sql, table, level) in [
        ("uuid", &uuid, "member_uuid", "READ COMMITTED"),
        ("external", &external, "member_ext", "READ COMMITTED"),
        ("uuid", &uuid, "member_uuid", "REPEATABLE READ"),
        ("external", &external, "member_ext", "REPEATABLE READ"),
    ] {
        let snapshot_row = db.query_one(&format!("SELECT count(*) FROM {schema}.{table}"), &[]).await.unwrap().get::<_, i64>(0);
        assert_eq!(snapshot_row, 1, "{mode}: seeded");
        let mut leased = principal();
        leased.actor_resource = Some(sql.clone());
        let mut db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
        lease::scope(async {
            assert!(lease::bind(leased));
            // The actor row is present: the lease is granted, and a deletion of that row waits for the lease holder.
            let tx = db.transaction().await.unwrap();
            tx.batch_execute(&format!("SET TRANSACTION ISOLATION LEVEL {level}")).await.unwrap();
            tx.query("SELECT 1", &[]).await.unwrap();
            lease::recheck_before_commit(&tx).await.unwrap();
            let other = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
            other.batch_execute("SET lock_timeout = '300ms'").await.unwrap();
            let blocked = other.batch_execute(&format!("DELETE FROM {schema}.{table}")).await.expect_err("the deletion must wait for the write");
            assert_eq!(blocked.code().map(|c| c.code()), Some("55P03"), "{mode} {level}: {blocked}");
            tx.commit().await.unwrap();

            // Deleted after this transaction's snapshot: refused (or the serialization conflict the retry loop owns), never granted.
            let tx = db.transaction().await.unwrap();
            tx.batch_execute(&format!("SET TRANSACTION ISOLATION LEVEL {level}")).await.unwrap();
            tx.query(&format!("SELECT 1 FROM {schema}.{table}"), &[]).await.unwrap();
            other.batch_execute(&format!("DELETE FROM {schema}.{table}")).await.unwrap();
            let refused = lease::recheck_before_commit(&tx).await.expect_err(&format!("{mode} {level}: a deleted actor row must refuse the write"));
            let expected = if level == "READ COMMITTED" { "WIRE.UNAUTHENTICATED" } else { "WIRE.CONFLICT" };
            assert_eq!(refused.code, expected, "{mode} {level}");
            drop(tx);
            // A new attempt sees the deletion and is refused outright.
            let tx = db.transaction().await.unwrap();
            assert_eq!(lease::recheck_before_commit(&tx).await.expect_err("deleted").code, "WIRE.UNAUTHENTICATED", "{mode} {level}");
            drop(tx);
            // Control: put the row back, the same lease is granted again, so the refusals were the actor row and nothing else.
            let restore = if mode == "uuid" {
                format!("INSERT INTO {schema}.{table} VALUES ('00000000-0000-4000-8000-000000000007')")
            } else {
                format!("INSERT INTO {schema}.{table} VALUES (7)")
            };
            other.batch_execute(&restore).await.unwrap();
            let tx = db.transaction().await.unwrap();
            lease::recheck_before_commit(&tx).await.unwrap_or_else(|e| panic!("{mode} {level}: restored actor row must be accepted: {}", e.code));
            drop(tx);
        })
        .await;
    }
}
