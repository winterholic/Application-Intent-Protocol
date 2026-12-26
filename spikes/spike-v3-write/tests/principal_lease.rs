//! SEC-05: the principal lease of a write transaction at the isolation levels the write path uses, on a real PostgreSQL.
use spike_v3_write::lease::{self, PrincipalLease};

const DB: &str = aip_test_support::test_database_url!();

struct Schema(String);
impl Drop for Schema {
    fn drop(&mut self) {
        let _ = std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {} CASCADE", self.0)]).output();
    }
}

fn principal() -> PrincipalLease {
    PrincipalLease { issuer: "test".into(), subject: "s".into(), actor_id: 7, issued_at: 100, min_iat: 0 }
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
