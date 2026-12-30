#![cfg(feature = "mysql")]
//! SEC-05 on MySQL 8.4 through the transport: a write holds a shared row lock on its principal's `aip_principals` row (and on the
//! actor's own resource row) from before the receipt to COMMIT. A revocation or an actor deletion that committed earlier refuses the
//! write with nothing stored; one that arrives later waits for the commit and is ordered after the write. The authenticator here keeps
//! accepting the token, so every refusal below is the lease and not an earlier check. Run with `-- --ignored` against a run-owned
//! container.
mod support;
use serde_json::{Value, json};
use spike_v6_transport::infrastructure::Infrastructure;
use std::sync::Arc;
use std::time::Duration;
use support::{Fixture, Options, SERIAL};

const META: &str = "aip_t_mysql_lease";
const SOURCE: &str = "aip_t_mysql_lease_src";

const DEFINITION: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Note {
  fields { id: Id; owner: Member; title: Text(1..8); hits: Int(0..1000) default database }
  rows read when true
  transition hit { from true; allow actor != null; to hits = hits + 1 }
  expose apply hit { target id; bulk maxRows 5 }
  expose read { select id, title, hits; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
"#;

async fn start() -> Fixture {
    let f = Fixture::start(Options {
        meta: META,
        source: SOURCE,
        definition: DEFINITION,
        seed: vec![
            "INSERT INTO `{SOURCE}`.`member` (id) VALUES (1), (2), (3)".into(),
            "INSERT INTO `{SOURCE}`.`note` (id, owner_id, title) VALUES (10, 1, 'a'), (11, 1, 'b'), (12, 2, 'c')".into(),
        ],
        infrastructure: Infrastructure::default(),
    })
    .await;
    // The principals the stub authenticator names: issuer https://issuer.test, subject user-<actor>, iat 1, min_iat 0.
    f.sql(&format!(
        "INSERT INTO `{META}`.aip_principals (issuer, subject, actor_id, enabled, min_iat) VALUES \
         ('https://issuer.test','user-1',1,1,0), ('https://issuer.test','user-2',2,1,0), ('https://issuer.test','user-3',3,1,0)"
    ))
    .await;
    f
}

fn hit(key: &str, id: i64) -> Value {
    json!({"key": key, "request": {"apply": "Note.hit", "target": {"ids": [id.to_string()]}}})
}

async fn hits(f: &Fixture, id: i64) -> i64 {
    f.count(&format!("SELECT hits FROM `{SOURCE}`.note WHERE id={id}")).await
}

async fn receipts(f: &Fixture, key: &str) -> i64 {
    f.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_idem WHERE idem_key='{key}'")).await
}

/// Holds a row lock on a note from another connection until `release`, so a request that writes it waits inside its transaction.
struct Holder {
    release: tokio::sync::oneshot::Sender<()>,
    done: tokio::task::JoinHandle<()>,
}

async fn hold_note(f: &Fixture, id: i64) -> Holder {
    use aip_migrate::mysql_driver::mysql_async::prelude::Queryable;
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let (locked_tx, locked) = tokio::sync::oneshot::channel::<()>();
    let admin = f.admin.clone();
    let done = tokio::spawn(async move {
        let mut conn = admin.pool().get_conn().await.unwrap();
        conn.query_drop("START TRANSACTION").await.unwrap();
        conn.query_drop(format!("SELECT id FROM `{SOURCE}`.note WHERE id={id} FOR UPDATE")).await.unwrap();
        let _ = locked_tx.send(());
        let _ = released.await;
        conn.query_drop("COMMIT").await.unwrap();
    });
    locked.await.unwrap();
    Holder { release, done }
}

impl Holder {
    async fn finish(self) {
        let _ = self.release.send(());
        self.done.await.unwrap();
    }
}

/// Waits until some statement is waiting for a InnoDB lock whose text contains `needle`.
async fn wait_for_lock_wait(f: &Fixture, needle: &str) {
    for _ in 0..200 {
        let waiting = f
            .count(&format!(
                "SELECT COUNT(*) FROM performance_schema.data_lock_waits w JOIN information_schema.processlist p \
                 ON p.id = (SELECT t.processlist_id FROM performance_schema.threads t WHERE t.thread_id = w.requesting_thread_id) \
                 WHERE p.info LIKE '%{needle}%'"
            ))
            .await;
        if waiting > 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no statement matching `{needle}` is waiting for a lock");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn a_principal_revoked_while_a_write_waits_is_refused_with_nothing_stored() {
    let _serial = SERIAL.lock().await;
    let f = Arc::new(start().await);
    for (case, key, revoke, restore) in [
        ("disabled", "r1", "enabled = 0", "enabled = 1"),
        ("min_iat bumped", "r2", "min_iat = UNIX_TIMESTAMP() + 1000", "min_iat = 0"),
        ("principal row removed", "r3", "subject = 'gone-1'", "subject = 'user-1'"),
    ] {
        let holder = hold_note(&f, 10).await;
        let request = tokio::spawn({
            let f = f.clone();
            async move { f.post("/apply", Some(1), &hit(key, 10)).await }
        });
        wait_for_lock_wait(&f, "note").await;
        // The request is inside its transaction, blocked at the business row. The revocation commits now.
        f.sql(&format!("UPDATE `{META}`.aip_principals SET {revoke} WHERE issuer = 'https://issuer.test' AND actor_id = 1")).await;
        holder.finish().await;
        let reply = request.await.unwrap();
        assert_eq!(reply["code"], "WIRE.UNAUTHENTICATED", "{case}: {reply}");
        assert_eq!(hits(&f, 10).await, 0, "{case}: the business row must not change");
        assert_eq!(receipts(&f, key).await, 0, "{case}: no receipt may be left behind");
        f.sql(&format!("UPDATE `{META}`.aip_principals SET {restore} WHERE issuer = 'https://issuer.test' AND actor_id = 1")).await;
    }
    // Control: with the principal valid the same request commits, so the refusals above were the lease and nothing else.
    let ok = f.post("/apply", Some(1), &hit("r4", 10)).await;
    assert_eq!(ok["ok"], true, "{ok}");
    assert_eq!(hits(&f, 10).await, 1);
    // A request without a durable principal row binding (another actor) is unaffected by actor 1's state.
    assert_eq!(f.post("/apply", Some(2), &hit("r5", 12)).await["ok"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn a_revocation_that_arrives_during_the_commit_phase_waits_and_orders_after_the_write() {
    let _serial = SERIAL.lock().await;
    let f = Arc::new(start().await);
    // The receipt insert comes after the lease; a trigger holds the request there while the lease is taken.
    f.sql(&format!("CREATE TRIGGER `{META}`.aip_test_hold BEFORE INSERT ON `{META}`.aip_idem FOR EACH ROW SET @aip_hold = SLEEP(1.5)")).await;
    let request = tokio::spawn({
        let f = f.clone();
        async move { f.post("/apply", Some(1), &hit("h1", 10)).await }
    });
    // Wait for the request to be inside the trigger (its lease is taken before the receipt).
    for _ in 0..200 {
        if f.count("SELECT COUNT(*) FROM information_schema.processlist WHERE info LIKE '%aip_idem%' AND time >= 0 AND state LIKE '%User sleep%'")
            .await
            > 0
            || f.count("SELECT COUNT(*) FROM information_schema.processlist WHERE state LIKE '%User sleep%'").await > 0
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let finished = Arc::new(std::sync::Mutex::new(None::<std::time::Instant>));
    let revoke = tokio::spawn({
        let (f, finished) = (f.clone(), finished.clone());
        async move {
            f.sql(&format!("UPDATE `{META}`.aip_principals SET enabled = 0 WHERE issuer = 'https://issuer.test' AND actor_id = 1")).await;
            *finished.lock().unwrap() = Some(std::time::Instant::now());
        }
    });
    wait_for_lock_wait(&f, "aip_principals").await;
    assert!(finished.lock().unwrap().is_none(), "the revocation must wait for the in-flight write");
    assert_eq!(hits(&f, 10).await, 0, "the write is not visible before it commits");
    let reply = request.await.unwrap();
    let write_done = std::time::Instant::now();
    revoke.await.unwrap();
    assert_eq!(reply["ok"], true, "the write was ordered before the revocation: {reply}");
    assert_eq!(hits(&f, 10).await, 1);
    assert!(finished.lock().unwrap().unwrap() >= write_done - Duration::from_millis(100), "the revocation completed after the write's commit");
    f.sql(&format!("DROP TRIGGER `{META}`.aip_test_hold")).await;
    // And the revocation is in force for everything after it, although the authenticator still accepts the token.
    let after = f.post("/apply", Some(1), &hit("h2", 11)).await;
    assert_eq!(after["code"], "WIRE.UNAUTHENTICATED", "{after}");
    assert_eq!(hits(&f, 11).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn a_deleted_actor_resource_refuses_the_write_and_a_deletion_that_races_it_waits() {
    let _serial = SERIAL.lock().await;
    let f = Arc::new(start().await);
    // Actor 3 owns nothing, so its row can be deleted; the principal row stays enabled and valid.
    let holder = hold_note(&f, 10).await;
    let request = tokio::spawn({
        let f = f.clone();
        async move { f.post("/apply", Some(3), &hit("d1", 10)).await }
    });
    wait_for_lock_wait(&f, "note").await;
    f.sql(&format!("DELETE FROM `{SOURCE}`.member WHERE id = 3")).await;
    holder.finish().await;
    let reply = request.await.unwrap();
    assert_eq!(reply["code"], "WIRE.UNAUTHENTICATED", "{reply}");
    assert_eq!(hits(&f, 10).await, 0);
    assert_eq!(receipts(&f, "d1").await, 0);
    f.sql(&format!("INSERT INTO `{SOURCE}`.member (id) VALUES (3)")).await;

    // A deletion that arrives while the write holds its lease waits for the commit.
    f.sql(&format!("CREATE TRIGGER `{META}`.aip_test_hold BEFORE INSERT ON `{META}`.aip_idem FOR EACH ROW SET @aip_hold = SLEEP(1.5)")).await;
    let request = tokio::spawn({
        let f = f.clone();
        async move { f.post("/apply", Some(3), &hit("d2", 10)).await }
    });
    for _ in 0..200 {
        if f.count("SELECT COUNT(*) FROM information_schema.processlist WHERE state LIKE '%User sleep%'").await > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let finished = Arc::new(std::sync::Mutex::new(None::<std::time::Instant>));
    let delete = tokio::spawn({
        let (f, finished) = (f.clone(), finished.clone());
        async move {
            f.sql(&format!("DELETE FROM `{SOURCE}`.member WHERE id = 3")).await;
            *finished.lock().unwrap() = Some(std::time::Instant::now());
        }
    });
    wait_for_lock_wait(&f, "member").await;
    assert!(finished.lock().unwrap().is_none(), "the deletion must wait for the in-flight write");
    let reply = request.await.unwrap();
    delete.await.unwrap();
    assert_eq!(reply["ok"], true, "the write was ordered before the deletion: {reply}");
    assert_eq!(hits(&f, 10).await, 1);
    f.sql(&format!("DROP TRIGGER `{META}`.aip_test_hold")).await;
    let after = f.post("/apply", Some(3), &hit("d3", 11)).await;
    assert_eq!(after["code"], "WIRE.UNAUTHENTICATED", "{after}");
}
