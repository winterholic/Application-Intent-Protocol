use aip_execution::object_ledger::{Error, Kind, MultipartEffect, ObjectLedger, Outcome, ScanPageReport, ScanPolicy, State, Usage};
use aip_execution::objects::{Error as ObjectError, ListPage, ObjectKey, owner_prefix};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio_postgres::{Client, NoTls};

const DB: &str = aip_test_support::test_database_url!();
static NEXT: AtomicU64 = AtomicU64::new(0);
const MIB: u64 = 1024 * 1024;

struct Db {
    client: Client,
    schema: String,
}

impl Db {
    async fn new() -> Self {
        let schema = format!("aip_ledger_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let (client, connection) = tokio_postgres::connect(DB, NoTls).await.expect("connect to local test PostgreSQL");
        tokio::spawn(async move {
            let _ = connection.await;
        });
        client.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        client.batch_execute(&ObjectLedger::ddl(&schema).unwrap()).await.unwrap();
        Self { client, schema }
    }

    fn ledger(&self, max_bytes: u64, max_objects: usize) -> ObjectLedger {
        ObjectLedger::new(&self.schema, max_bytes, max_objects).unwrap()
    }

    /// Makes every reservation due without waiting for the real timers.
    async fn expire_all(&self) {
        self.client
            .batch_execute(&format!(
                "UPDATE {}.aip_object_ledger SET expires_at=clock_timestamp()-interval '1 second' WHERE expires_at IS NOT NULL",
                self.schema
            ))
            .await
            .unwrap();
    }

    async fn row(&self, owner: &str, object_id: &str) -> Option<(String, i64, i64)> {
        self.client
            .query_opt(
                &format!("SELECT state,bytes,version FROM {}.aip_object_ledger WHERE owner=$1 AND object_id=$2", self.schema),
                &[&owner, &object_id],
            )
            .await
            .unwrap()
            .map(|row| (row.get(0), row.get(1), row.get(2)))
    }

    async fn owner_rows(&self) -> i64 {
        self.client.query_one(&format!("SELECT count(*) FROM {}.aip_object_owners", self.schema), &[]).await.unwrap().get(0)
    }

    async fn owner_token(&self, owner: &str) -> Option<String> {
        self.client
            .query_one(&format!("SELECT continuation_token FROM {}.aip_object_owners WHERE owner=$1", self.schema), &[&owner])
            .await
            .unwrap()
            .get(0)
    }

    /// Makes every registered owner due again and drops its lease, as if its delay had passed.
    async fn owners_due(&self) {
        self.client
            .batch_execute(&format!(
                "UPDATE {}.aip_object_owners SET next_scan_at=clock_timestamp()-interval '1 second',lease_until=NULL",
                self.schema
            ))
            .await
            .unwrap();
    }

    async fn rows(&self) -> i64 {
        self.client.query_one(&format!("SELECT count(*) FROM {}.aip_object_ledger", self.schema), &[]).await.unwrap().get(0)
    }

    async fn part_rows(&self) -> i64 {
        self.client.query_one(&format!("SELECT count(*) FROM {}.aip_object_parts", self.schema), &[]).await.unwrap().get(0)
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        let schema = self.schema.clone();
        std::thread::spawn(move || {
            let _ =
                std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).output();
        })
        .join()
        .unwrap();
    }
}

#[tokio::test]
async fn signed_put_bytes_count_against_the_owner_quota_before_any_upload() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.reserve_put(&mut db.client, "alice", "a", 6 * MIB, 600).await.unwrap();
    assert_eq!(ledger.reserve_put(&mut db.client, "alice", "b", 5 * MIB, 600).await, Err(Error::QuotaExceeded), "6 + 5 MiB passes a 10 MiB ceiling");
    ledger.reserve_put(&mut db.client, "alice", "b", 4 * MIB, 600).await.unwrap();
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 10 * MIB, objects: 2 });
    // The ceiling is per owner: another owner has its own 10 MiB.
    ledger.reserve_put(&mut db.client, "bob", "c", 10 * MIB, 600).await.unwrap();
}

#[tokio::test]
async fn object_count_ceiling_is_enforced_and_replacing_an_object_does_not_add_one() {
    let mut db = Db::new().await;
    let ledger = db.ledger(100 * MIB, 2);
    ledger.reserve_put(&mut db.client, "alice", "a", MIB, 600).await.unwrap();
    ledger.reserve_put(&mut db.client, "alice", "b", MIB, 600).await.unwrap();
    assert_eq!(ledger.reserve_put(&mut db.client, "alice", "c", MIB, 600).await, Err(Error::QuotaExceeded));
    assert_eq!(
        ledger.start_multipart(&mut db.client, "alice", "d", "up-d", 3600).await,
        Err(Error::QuotaExceeded),
        "multipart counts as an object too"
    );
    ledger.reserve_put(&mut db.client, "alice", "a", 2 * MIB, 600).await.unwrap();
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 3 * MIB, objects: 2 });
}

#[tokio::test]
async fn multipart_start_admits_before_contacting_provider_and_rejects_existing_key() {
    let mut db = Db::new().await;
    let ledger = db.ledger(100, 1);
    let key = ObjectKey::generate();
    let id = key.to_string();
    let failed = ledger
        .start_multipart_with(&mut db.client, "alice", &id, 600, || async { Err(ObjectError::Http("lost initiation reply".into())) })
        .await
        .unwrap();
    assert!(failed.is_err());
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().objects, 0);
    let upload = aip_execution::objects::MultipartUpload { key, upload_id: "up".into() };
    let started = ledger.start_multipart_with(&mut db.client, "alice", &id, 600, || async { Ok(upload.clone()) }).await.unwrap().unwrap();
    assert_eq!(started, upload);
    let duplicate = ledger
        .start_multipart_with(&mut db.client, "alice", &id, 600, || async {
            panic!("existing key must not contact provider");
        })
        .await;
    assert!(matches!(duplicate, Err(Error::InvalidRequest)));
    let next = ObjectKey::generate().to_string();
    let full = ledger
        .start_multipart_with(&mut db.client, "alice", &next, 600, || async {
            panic!("quota rejection must not contact provider");
        })
        .await;
    assert!(matches!(full, Err(Error::QuotaExceeded)));
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 0, objects: 1 });
}

#[tokio::test]
async fn simultaneous_multipart_starts_call_provider_only_for_the_admitted_slot() {
    let db = Db::new().await;
    let ledger = db.ledger(100, 1);
    let calls = Arc::new(AtomicU64::new(0));
    let mut tasks = Vec::new();
    for _ in 0..4 {
        let ledger = ledger.clone();
        let calls = calls.clone();
        tasks.push(tokio::spawn(async move {
            let (mut client, connection) = tokio_postgres::connect(DB, NoTls).await.unwrap();
            tokio::spawn(async move {
                let _ = connection.await;
            });
            let key = ObjectKey::generate();
            let id = key.to_string();
            ledger
                .start_multipart_with(&mut client, "alice", &id, 600, move || async move {
                    calls.fetch_add(1, Ordering::Relaxed);
                    Ok(aip_execution::objects::MultipartUpload { key, upload_id: "up".into() })
                })
                .await
        }));
    }
    let mut admitted = 0;
    for task in tasks {
        match task.await.unwrap() {
            Ok(Ok(_)) => admitted += 1,
            Err(Error::QuotaExceeded) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(admitted, 1);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().objects, 1);
}

#[tokio::test]
async fn replacing_a_signed_size_releases_the_old_charge() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.reserve_put(&mut db.client, "alice", "a", 9 * MIB, 600).await.unwrap();
    // Re-signing the same object for a smaller file must not be charged on top of the 9 MiB.
    ledger.reserve_put(&mut db.client, "alice", "a", 2 * MIB, 600).await.unwrap();
    ledger.reserve_put(&mut db.client, "alice", "b", 8 * MIB, 600).await.unwrap();
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().bytes, 10 * MIB);
}

#[tokio::test]
async fn concurrent_reservations_cannot_jointly_exceed_the_quota() {
    let db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    let mut tasks = Vec::new();
    for index in 0..8 {
        let ledger = ledger.clone();
        tasks.push(tokio::spawn(async move {
            let (mut client, connection) = tokio_postgres::connect(DB, NoTls).await.unwrap();
            tokio::spawn(async move {
                let _ = connection.await;
            });
            ledger.reserve_put(&mut client, "alice", &format!("o{index}"), 3 * MIB, 600).await
        }));
    }
    let mut accepted = 0;
    for task in tasks {
        match task.await.unwrap() {
            Ok(()) => accepted += 1,
            Err(Error::QuotaExceeded) => {}
            Err(other) => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(accepted, 3, "3 x 3 MiB fits in 10 MiB and the fourth does not");
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().bytes, 9 * MIB);
}

#[tokio::test]
async fn expired_put_reservation_is_released_when_the_store_has_no_object() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.reserve_put(&mut db.client, "alice", "abandoned", 7 * MIB, 600).await.unwrap();
    assert!(ledger.claim_due(&mut db.client, 10, 300).await.unwrap().is_empty(), "nothing is due before the timer");
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    assert_eq!((due.len(), due[0].kind, due[0].state, due[0].bytes), (1, Kind::Put, State::Pending, 7 * MIB as i64));
    assert!(ledger.claim_due(&mut db.client, 10, 300).await.unwrap().is_empty(), "a claimed row is leased, not handed out twice");
    assert!(ledger.resolve(&mut db.client, &due[0], Outcome::Absent).await.unwrap());
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 0, objects: 0 });
    ledger.reserve_put(&mut db.client, "alice", "next", 10 * MIB, 600).await.unwrap();
}

/// A ledger table created before the `settling` column existed (the earlier 8.5 build) is upgraded in place by the same DDL, keeping its rows.
#[tokio::test]
async fn the_ddl_upgrades_a_ledger_table_that_predates_the_hold_column() {
    let mut db = Db::new().await;
    let schema = db.schema.clone();
    db.client
        .batch_execute(&format!(
            "DROP TABLE {schema}.aip_object_ledger; \
             CREATE TABLE {schema}.aip_object_ledger (owner text NOT NULL, object_id text NOT NULL, \
             kind text NOT NULL CHECK (kind IN ('PUT','MULTIPART')), upload_id text, \
             state text NOT NULL CHECK (state IN ('PENDING','COMPLETE','DELETING')), \
             bytes bigint NOT NULL CHECK (bytes >= 0), expires_at timestamptz, version bigint NOT NULL DEFAULT 0, \
             created_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(owner,object_id)); \
             INSERT INTO {schema}.aip_object_ledger (owner,object_id,kind,state,bytes) VALUES ('alice','old','PUT','COMPLETE',{})",
            2 * MIB
        ))
        .await
        .unwrap();
    db.client.batch_execute(&ObjectLedger::ddl(&schema).unwrap()).await.unwrap();
    db.client.batch_execute(&ObjectLedger::ddl(&schema).unwrap()).await.expect("running the DDL twice is harmless");
    let ledger = db.ledger(10 * MIB, 100);
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 2 * MIB, objects: 1 }, "existing rows survive");
    ledger.reserve_put(&mut db.client, "alice", "new", 3 * MIB, 600).await.unwrap();
}

const HOLD: u64 = 86_400;

#[tokio::test]
async fn first_miss_of_a_put_keeps_the_charge_and_only_the_second_miss_releases_it() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.reserve_put(&mut db.client, "alice", "slow", 7 * MIB, 600).await.unwrap();
    db.expire_all().await;
    let first = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    assert!(!first[0].settling);
    assert!(ledger.resolve(&mut db.client, &first[0], Outcome::NotYetStored { hold_secs: HOLD }).await.unwrap());
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 7 * MIB, objects: 1 }, "the charge is kept, not released");
    assert_eq!(
        ledger.reserve_put(&mut db.client, "alice", "other", 4 * MIB, 600).await.unwrap_err(),
        Error::QuotaExceeded,
        "held bytes cannot be handed to another upload"
    );
    assert!(ledger.claim_due(&mut db.client, 10, 300).await.unwrap().is_empty(), "the second look is a day away");

    db.expire_all().await;
    let second = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    assert_eq!((second.len(), second[0].settling), (1, true));
    assert!(ledger.resolve(&mut db.client, &second[0], Outcome::NotYetStored { hold_secs: HOLD }).await.unwrap());
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 0, objects: 0 }, "the second miss releases the reservation");
}

#[tokio::test]
async fn an_upload_that_lands_during_the_hold_is_confirmed_at_its_real_size() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.reserve_put(&mut db.client, "alice", "slow", 7 * MIB, 600).await.unwrap();
    db.expire_all().await;
    let first = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    ledger.resolve(&mut db.client, &first[0], Outcome::NotYetStored { hold_secs: HOLD }).await.unwrap();
    db.expire_all().await;
    let second = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    assert!(ledger.resolve(&mut db.client, &second[0], Outcome::Stored(7 * MIB)).await.unwrap());
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 7 * MIB, objects: 1 });
    db.expire_all().await;
    assert!(ledger.claim_due(&mut db.client, 10, 300).await.unwrap().is_empty(), "a confirmed object has no timer");
}

#[tokio::test]
async fn signing_a_held_object_again_starts_a_fresh_reservation_and_a_stale_hold_is_ignored() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.reserve_put(&mut db.client, "alice", "slow", 7 * MIB, 600).await.unwrap();
    db.expire_all().await;
    let first = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    // The owner signs the same object again before the reconciler's answer arrives.
    ledger.reserve_put(&mut db.client, "alice", "slow", 6 * MIB, 600).await.unwrap();
    assert!(!ledger.resolve(&mut db.client, &first[0], Outcome::NotYetStored { hold_secs: HOLD }).await.unwrap(), "stale answer");
    db.expire_all().await;
    let again = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    assert!(!again[0].settling, "a re-sign resets the hold: it gets its own first look");
    assert_eq!(again[0].bytes, 6 * MIB as i64);
}

#[tokio::test]
async fn a_signed_delete_that_finds_the_object_gone_is_released_not_held() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.reserve_put(&mut db.client, "alice", "obj", 3 * MIB, 600).await.unwrap();
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    ledger.resolve(&mut db.client, &due[0], Outcome::Stored(3 * MIB)).await.unwrap();
    ledger.delete_signed(&mut db.client, "alice", "obj", 360).await.unwrap();
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    assert_eq!(due[0].state, State::Deleting);
    assert!(ledger.resolve(&mut db.client, &due[0], Outcome::NotYetStored { hold_secs: HOLD }).await.unwrap());
    assert_eq!(db.rows().await, 0, "the confirmed-gone object leaves the ledger");
}

#[tokio::test]
async fn expired_put_reservation_becomes_a_stored_object_with_its_real_size() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.reserve_put(&mut db.client, "alice", "used", 7 * MIB, 600).await.unwrap();
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    assert!(ledger.resolve(&mut db.client, &due[0], Outcome::Stored(5 * MIB)).await.unwrap());
    assert_eq!(
        ledger.usage(&db.client, "alice").await.unwrap(),
        Usage { bytes: 5 * MIB, objects: 1 },
        "stored bytes keep counting, at the real size"
    );
    db.expire_all().await;
    assert!(ledger.claim_due(&mut db.client, 10, 300).await.unwrap().is_empty(), "a confirmed object has no timer");
}

#[tokio::test]
async fn a_request_that_touches_a_claimed_row_wins_over_the_stale_resolution() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.reserve_put(&mut db.client, "alice", "k", MIB, 600).await.unwrap();
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    // The caller signs the same object again while the collector is asking the store.
    ledger.reserve_put(&mut db.client, "alice", "k", 2 * MIB, 600).await.unwrap();
    assert!(!ledger.resolve(&mut db.client, &due[0], Outcome::Absent).await.unwrap(), "stale outcome must not delete a fresh reservation");
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 2 * MIB, objects: 1 });
}

#[tokio::test]
async fn multipart_parts_are_charged_and_resigning_a_part_replaces_its_size() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.start_multipart(&mut db.client, "alice", "big", "up-1", 3600).await.unwrap();
    ledger.reserve_part(&mut db.client, "alice", "big", "up-1", 1, 6 * MIB, 3600).await.unwrap();
    assert_eq!(ledger.reserve_part(&mut db.client, "alice", "big", "up-1", 2, 5 * MIB, 3600).await, Err(Error::QuotaExceeded));
    ledger.reserve_part(&mut db.client, "alice", "big", "up-1", 2, 4 * MIB, 3600).await.unwrap();
    // Part 1 signed again after a failed attempt, smaller this time.
    ledger.reserve_part(&mut db.client, "alice", "big", "up-1", 1, 5 * MIB, 3600).await.unwrap();
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 9 * MIB, objects: 1 });
    // Another object of the same owner shares the ceiling.
    assert_eq!(ledger.reserve_put(&mut db.client, "alice", "other", 2 * MIB, 600).await, Err(Error::QuotaExceeded));
    ledger.reserve_put(&mut db.client, "alice", "other", MIB, 600).await.unwrap();
}

#[tokio::test]
async fn multipart_parts_need_an_upload_this_ledger_started() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.start_multipart(&mut db.client, "alice", "big", "up-1", 3600).await.unwrap();
    assert_eq!(ledger.reserve_part(&mut db.client, "alice", "big", "other-upload", 1, MIB, 3600).await, Err(Error::NotFound));
    assert_eq!(ledger.reserve_part(&mut db.client, "bob", "big", "up-1", 1, MIB, 3600).await, Err(Error::NotFound), "another owner cannot extend it");
    assert_eq!(ledger.require_open_multipart(&mut db.client, "alice", "nope", "up-1").await, Err(Error::NotFound));
    ledger.require_open_multipart(&mut db.client, "alice", "big", "up-1").await.unwrap();
    // A plain PUT reservation cannot take over a multipart object id.
    assert_eq!(ledger.reserve_put(&mut db.client, "alice", "big", MIB, 600).await, Err(Error::InvalidRequest));
}

#[tokio::test]
async fn completing_a_multipart_keeps_the_summed_size_and_drops_the_timer_and_parts() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.start_multipart(&mut db.client, "alice", "big", "up-1", 3600).await.unwrap();
    ledger.reserve_part(&mut db.client, "alice", "big", "up-1", 1, 3 * MIB, 3600).await.unwrap();
    ledger.reserve_part(&mut db.client, "alice", "big", "up-1", 2, 2 * MIB, 3600).await.unwrap();
    ledger.complete_multipart(&mut db.client, "alice", "big", "up-1").await.unwrap();
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 5 * MIB, objects: 1 });
    assert_eq!(db.part_rows().await, 0);
    db.expire_all().await;
    assert!(ledger.claim_due(&mut db.client, 10, 300).await.unwrap().is_empty());
    assert_eq!(
        ledger.complete_multipart(&mut db.client, "alice", "big", "up-1").await,
        Err(Error::NotFound),
        "a finished upload cannot be completed twice"
    );
}

#[tokio::test]
async fn idle_multipart_upload_is_due_and_aborting_it_frees_every_charged_part() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.start_multipart(&mut db.client, "alice", "big", "up-1", 3600).await.unwrap();
    ledger.reserve_part(&mut db.client, "alice", "big", "up-1", 1, 8 * MIB, 3600).await.unwrap();
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    assert_eq!((due.len(), due[0].kind, due[0].upload_id.as_deref(), due[0].bytes), (1, Kind::Multipart, Some("up-1"), 8 * MIB as i64));
    assert!(ledger.resolve(&mut db.client, &due[0], Outcome::Absent).await.unwrap());
    assert_eq!((db.rows().await, db.part_rows().await), (0, 0));
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 0, objects: 0 });
}

#[tokio::test]
async fn missing_multipart_id_preserves_charge_until_provider_reconciliation() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.start_multipart(&mut db.client, "alice", "big", "up-1", 3600).await.unwrap();
    ledger.reserve_part(&mut db.client, "alice", "big", "up-1", 1, 8 * MIB, 3600).await.unwrap();
    assert!(!ledger.reconcile_missing_multipart(&db.client, "bob", "big", "up-1").await.unwrap());
    assert!(!ledger.reconcile_missing_multipart(&db.client, "alice", "big", "wrong").await.unwrap());
    assert!(ledger.claim_due(&mut db.client, 10, 300).await.unwrap().is_empty());
    assert!(ledger.reconcile_missing_multipart(&db.client, "alice", "big", "up-1").await.unwrap());
    let due = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    assert_eq!(due.len(), 1);
    assert!(ledger.resolve(&mut db.client, &due[0], Outcome::NotYetStored { hold_secs: HOLD }).await.unwrap());
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 8 * MIB, objects: 1 });
    assert_eq!(db.part_rows().await, 1);
    assert!(!ledger.reconcile_missing_multipart(&db.client, "alice", "big", "up-1").await.unwrap());
    assert!(ledger.claim_due(&mut db.client, 10, 300).await.unwrap().is_empty(), "repeated abort cannot shorten the hold");
    assert_eq!(ledger.reserve_put(&mut db.client, "alice", "other", 3 * MIB, 600).await.unwrap_err(), Error::QuotaExceeded);
    db.expire_all().await;
    let second = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    assert!(second[0].settling);
    assert!(!ledger.resolve(&mut db.client, &due[0], Outcome::Absent).await.unwrap(), "old claimant cannot release the reservation");
    assert!(ledger.resolve(&mut db.client, &second[0], Outcome::Stored(6 * MIB)).await.unwrap());
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 6 * MIB, objects: 1 });
    assert_eq!(db.part_rows().await, 0);
    assert!(!ledger.reconcile_missing_multipart(&db.client, "alice", "big", "up-1").await.unwrap());
}

#[tokio::test]
async fn ambiguous_multipart_absence_releases_only_after_second_look_and_resigning_resets_hold() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.start_multipart(&mut db.client, "alice", "big", "up-1", 3600).await.unwrap();
    ledger.reserve_part(&mut db.client, "alice", "big", "up-1", 1, MIB, 3600).await.unwrap();
    for reset in [true, false] {
        db.expire_all().await;
        let first = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
        assert!(!first[0].settling);
        assert!(ledger.resolve(&mut db.client, &first[0], Outcome::NotYetStored { hold_secs: HOLD }).await.unwrap());
        assert_eq!(db.part_rows().await, 1);
        if reset {
            ledger.reserve_part(&mut db.client, "alice", "big", "up-1", 1, 2 * MIB, 3600).await.unwrap();
            assert!(ledger.claim_due(&mut db.client, 10, 300).await.unwrap().is_empty());
        }
    }
    db.expire_all().await;
    let second = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    assert!(second[0].settling);
    assert!(ledger.resolve(&mut db.client, &second[0], Outcome::NotYetStored { hold_secs: HOLD }).await.unwrap());
    assert_eq!((db.rows().await, db.part_rows().await), (0, 0));
}

#[tokio::test]
async fn activity_restarts_the_multipart_idle_timer() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.start_multipart(&mut db.client, "alice", "big", "up-1", 3600).await.unwrap();
    db.expire_all().await;
    ledger.reserve_part(&mut db.client, "alice", "big", "up-1", 1, MIB, 3600).await.unwrap();
    assert!(ledger.claim_due(&mut db.client, 10, 300).await.unwrap().is_empty(), "signing a part is activity");
}

#[tokio::test]
async fn aborting_an_upload_releases_its_charge_but_cannot_release_a_stored_object() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.start_multipart(&mut db.client, "alice", "big", "up-1", 3600).await.unwrap();
    ledger.reserve_part(&mut db.client, "alice", "big", "up-1", 1, 8 * MIB, 3600).await.unwrap();
    assert!(!ledger.abort_multipart(&mut db.client, "alice", "big", "wrong-upload").await.unwrap());
    assert!(!ledger.abort_multipart(&mut db.client, "bob", "big", "up-1").await.unwrap(), "another owner cannot abort it");
    assert_eq!(db.rows().await, 1);
    assert!(ledger.abort_multipart(&mut db.client, "alice", "big", "up-1").await.unwrap());
    assert_eq!((db.rows().await, db.part_rows().await), (0, 0));

    ledger.reserve_put(&mut db.client, "alice", "stored", 6 * MIB, 600).await.unwrap();
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    ledger.resolve(&mut db.client, &due[0], Outcome::Stored(6 * MIB)).await.unwrap();
    assert!(!ledger.abort_multipart(&mut db.client, "alice", "stored", "invented").await.unwrap());
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 6 * MIB, objects: 1 }, "the stored object keeps its charge");
}

#[tokio::test]
async fn a_signed_delete_keeps_the_charge_until_the_store_confirms_the_object_is_gone() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.reserve_put(&mut db.client, "alice", "a", 4 * MIB, 600).await.unwrap();
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    ledger.resolve(&mut db.client, &due[0], Outcome::Stored(4 * MIB)).await.unwrap();

    ledger.delete_signed(&mut db.client, "alice", "a", 360).await.unwrap();
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().bytes, 4 * MIB, "the URL may be unused, so the bytes still count");
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    assert_eq!((due.len(), due[0].state), (1, State::Deleting));
    // The store still has it: the delete URL was not used and the object counts again, without a timer.
    ledger.resolve(&mut db.client, &due[0], Outcome::Stored(4 * MIB)).await.unwrap();
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().bytes, 4 * MIB);
    ledger.delete_signed(&mut db.client, "alice", "a", 360).await.unwrap();
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    ledger.resolve(&mut db.client, &due[0], Outcome::Absent).await.unwrap();
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 0, objects: 0 });
}

#[tokio::test]
async fn a_signed_delete_for_an_unknown_or_unconfirmed_object_changes_nothing() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.delete_signed(&mut db.client, "alice", "never-seen", 360).await.unwrap();
    ledger.reserve_put(&mut db.client, "alice", "pending", MIB, 600).await.unwrap();
    ledger.delete_signed(&mut db.client, "alice", "pending", 360).await.unwrap();
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 10, 300).await.unwrap();
    assert_eq!((due.len(), due[0].state), (1, State::Pending), "a signed delete does not turn an unconfirmed upload into a deletion");
}

#[tokio::test]
async fn claims_are_bounded_and_oldest_first() {
    let mut db = Db::new().await;
    let ledger = db.ledger(100 * MIB, 100);
    for index in 0..5 {
        ledger.reserve_put(&mut db.client, "alice", &format!("o{index}"), MIB, 600).await.unwrap();
    }
    db.expire_all().await;
    assert_eq!(ledger.claim_due(&mut db.client, 2, 300).await.unwrap().len(), 2);
    assert_eq!(ledger.claim_due(&mut db.client, 10, 300).await.unwrap().len(), 3);
}

#[tokio::test]
async fn invalid_configuration_and_inputs_are_rejected() {
    let mut db = Db::new().await;
    assert!(ObjectLedger::new("public", MIB, 1).is_err());
    assert!(ObjectLedger::new(&db.schema, 0, 1).is_err());
    assert!(ObjectLedger::new(&db.schema, MIB, 0).is_err());
    let ledger = db.ledger(MIB, 1);
    assert_eq!(ledger.reserve_put(&mut db.client, "alice", "a", u64::MAX, 600).await, Err(Error::QuotaExceeded));
    assert_eq!(ledger.reserve_put(&mut db.client, "alice", "a", 1, 0).await, Err(Error::InvalidRequest));
}

#[tokio::test]
async fn observed_existing_objects_are_counted_even_when_they_exceed_quota() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10, 1);
    ledger.adopt_object(&mut db.client, "alice", "historical", 12).await.unwrap();
    ledger.adopt_object(&mut db.client, "alice", "historical", 12).await.unwrap();
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 12, objects: 1 });
    assert_eq!(ledger.reserve_put(&mut db.client, "alice", "next", 1, 600).await, Err(Error::QuotaExceeded));
    ledger.adopt_object(&mut db.client, "bob", "empty", 0).await.unwrap();
    assert_eq!(ledger.usage(&db.client, "bob").await.unwrap(), Usage { bytes: 0, objects: 1 });
    assert!(ledger.adopt_object(&mut db.client, "alice", "bad", u64::MAX).await.is_err());
    assert_eq!(db.rows().await, 2);
}

#[tokio::test]
async fn confirmation_never_releases_a_pending_put_or_delete_and_fences_stale_reconciliation() {
    let mut db = Db::new().await;
    let ledger = db.ledger(100, 10);
    ledger.reserve_put(&mut db.client, "alice", "pending", 90, 600).await.unwrap();
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 10, 60).await.unwrap().pop().unwrap();
    ledger.adopt_object(&mut db.client, "alice", "pending", 3).await.unwrap();
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().bytes, 90);
    assert!(!ledger.resolve(&mut db.client, &due, Outcome::Absent).await.unwrap());
    let state: String = db
        .client
        .query_one(&format!("SELECT state FROM {}.aip_object_ledger WHERE object_id='pending' AND expires_at IS NOT NULL", db.schema), &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(state, "PENDING");
    ledger.adopt_object(&mut db.client, "alice", "stored", 10).await.unwrap();
    ledger.delete_signed(&mut db.client, "alice", "stored", 600).await.unwrap();
    ledger.adopt_object(&mut db.client, "alice", "stored", 2).await.unwrap();
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().bytes, 100);
    let state: String = db
        .client
        .query_one(&format!("SELECT state FROM {}.aip_object_ledger WHERE object_id='stored' AND expires_at IS NOT NULL", db.schema), &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(state, "DELETING");
}

#[tokio::test]
async fn confirmation_cannot_convert_an_active_multipart_into_a_completed_object() {
    let mut db = Db::new().await;
    let ledger = db.ledger(100, 10);
    ledger.start_multipart(&mut db.client, "alice", "active", "upload", 600).await.unwrap();
    ledger.reserve_part(&mut db.client, "alice", "active", "upload", 1, 90, 600).await.unwrap();
    assert_eq!(ledger.adopt_object(&mut db.client, "alice", "active", 1).await, Err(Error::InvalidRequest));
    ledger.require_open_multipart(&mut db.client, "alice", "active", "upload").await.unwrap();
    assert_eq!(db.part_rows().await, 1);
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().bytes, 90);
}

const ALICE_PREFIX: &str = "2bd806c97f0e00af1a1fc3328fa763a9269723c8db8fac4f93af71db186d6e90";

#[tokio::test]
async fn owner_registration_is_automatic_and_survives_the_last_ledger_row() {
    let mut db = Db::new().await;
    let ledger = db.ledger(100 * MIB, 100);
    assert_eq!(db.owner_rows().await, 0);
    ledger.reserve_put(&mut db.client, "alice", "a", MIB, 600).await.unwrap();
    ledger.reserve_put(&mut db.client, "alice", "b", MIB, 600).await.unwrap();
    ledger.start_multipart(&mut db.client, "bob", "m", "upload", 600).await.unwrap();
    ledger.adopt_object(&mut db.client, "carol", "c", 3).await.unwrap();
    assert_eq!(db.owner_rows().await, 3, "each owner is registered once, by whichever write came first");
    assert_eq!(ledger.owner_for_prefix(&db.client, ALICE_PREFIX).await.unwrap().as_deref(), Some("alice"));
    assert_eq!(ledger.owner_for_prefix(&db.client, &owner_prefix("carol").unwrap()).await.unwrap().as_deref(), Some("carol"));
    assert_eq!(ledger.owner_for_prefix(&db.client, &"0".repeat(64)).await.unwrap(), None);

    // The hold expires, the store has nothing, and the last ledger row of the owner is deleted.
    db.expire_all().await;
    for due in ledger.claim_due(&mut db.client, 10, 60).await.unwrap() {
        let outcome = if due.kind == Kind::Multipart { Outcome::Absent } else { Outcome::Stored(MIB) };
        assert!(ledger.resolve(&mut db.client, &due, outcome).await.unwrap());
    }
    ledger.delete_signed(&mut db.client, "alice", "a", 600).await.unwrap();
    db.expire_all().await;
    for due in ledger.claim_due(&mut db.client, 10, 60).await.unwrap() {
        assert!(ledger.resolve(&mut db.client, &due, Outcome::Absent).await.unwrap());
    }
    assert_eq!(db.row("alice", "a").await, None);
    assert_eq!(db.owner_rows().await, 3, "an owner with no ledger row is still known, so its prefix can still be scanned");
    assert_eq!(ledger.owner_for_prefix(&db.client, ALICE_PREFIX).await.unwrap().as_deref(), Some("alice"));
    assert_eq!(ledger.register_owner(&mut db.client, "alice").await.unwrap(), ALICE_PREFIX);
    assert_eq!(db.owner_rows().await, 3);
    assert_eq!(ledger.register_owner(&mut db.client, "").await, Err(Error::InvalidRequest));
}

#[tokio::test]
async fn installing_the_ledger_registers_owners_that_already_have_rows() {
    let db = Db::new().await;
    db.client
        .batch_execute(&format!(
            "INSERT INTO {0}.aip_object_ledger (owner,object_id,kind,state,bytes) VALUES ('alice','a','PUT','COMPLETE',1),('alice','b','PUT','COMPLETE',1),('bob','c','PUT','COMPLETE',1)",
            db.schema
        ))
        .await
        .unwrap();
    db.client.batch_execute(&ObjectLedger::ddl(&db.schema).unwrap()).await.unwrap();
    db.client.batch_execute(&ObjectLedger::ddl(&db.schema).unwrap()).await.unwrap();
    assert_eq!(db.owner_rows().await, 2);
    let prefix: String =
        db.client.query_one(&format!("SELECT owner_prefix FROM {}.aip_object_owners WHERE owner='alice'", db.schema), &[]).await.unwrap().get(0);
    assert_eq!(prefix, ALICE_PREFIX, "the SQL backfill must hash exactly like the bucket path does");
}

#[tokio::test]
async fn out_of_band_owner_seed_is_idempotent_and_keeps_prefixes_isolated() {
    let mut db = Db::new().await;
    let ledger = db.ledger(100 * MIB, 100);
    assert!(!ledger.owner_seed_completed(&db.client).await.unwrap());
    assert_eq!(ledger.seed_owners_once(&mut db.client, &[String::new()]).await, Err(Error::InvalidRequest));
    assert!(!ledger.owner_seed_completed(&db.client).await.unwrap(), "invalid input cannot mark an incomplete seed complete");

    let owners = vec!["alice".to_owned(), "bob".to_owned()];
    assert!(ledger.seed_owners_once(&mut db.client, &owners).await.unwrap());
    assert!(!ledger.seed_owners_once(&mut db.client, &owners).await.unwrap(), "a repeated seed is a no-op");
    assert!(ledger.owner_seed_completed(&db.client).await.unwrap());
    assert_eq!(db.owner_rows().await, 2);
    assert_eq!(db.rows().await, 0, "seeding owners does not fabricate object ledger entries");
    assert_eq!(ledger.owner_for_prefix(&db.client, &owner_prefix("alice").unwrap()).await.unwrap().as_deref(), Some("alice"));
    assert_eq!(ledger.owner_for_prefix(&db.client, &owner_prefix("bob").unwrap()).await.unwrap().as_deref(), Some("bob"));
    assert_ne!(owner_prefix("alice").unwrap(), owner_prefix("bob").unwrap());
    assert_eq!(ledger.owner_for_prefix(&db.client, &"0".repeat(64)).await.unwrap(), None);
}

#[tokio::test]
async fn scan_targets_are_leased_and_resume_from_the_persisted_continuation_token() {
    let mut db = Db::new().await;
    let ledger = db.ledger(100 * MIB, 100);
    ledger.register_owner(&mut db.client, "alice").await.unwrap();
    let targets = ledger.claim_scan_targets(&mut db.client, 10, 60).await.unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!((targets[0].owner.as_str(), targets[0].owner_prefix.as_str(), targets[0].continuation_token.clone()), ("alice", ALICE_PREFIX, None));
    assert!(ledger.claim_scan_targets(&mut db.client, 10, 60).await.unwrap().is_empty(), "a leased owner is not handed out twice");

    let none = Default::default();
    let first = [("00000000-0000-4000-8000-000000000001".to_owned(), 5)];
    let report = ledger.apply_scan_page(&mut db.client, "alice", &none, &first, Some("token-1"), 3600, 1).await.unwrap();
    assert_eq!(report, ScanPageReport { adopted: 1, ..Default::default() });
    assert_eq!(db.owner_token("alice").await.as_deref(), Some("token-1"));
    assert!(ledger.claim_scan_targets(&mut db.client, 10, 60).await.unwrap().is_empty(), "the next page waits for its delay");

    db.owners_due().await;
    let targets = ledger.claim_scan_targets(&mut db.client, 10, 60).await.unwrap();
    assert_eq!(targets[0].continuation_token.as_deref(), Some("token-1"), "the next scan continues where the last one stopped");

    let snapshot = ledger.snapshot_owner_versions(&db.client, "alice").await.unwrap();
    let second = [("00000000-0000-4000-8000-000000000002".to_owned(), 6)];
    ledger.apply_scan_page(&mut db.client, "alice", &snapshot, &second, None, 3600, 1).await.unwrap();
    assert_eq!(db.owner_token("alice").await, None, "a finished listing starts over next time");
    let (finished, due_in_secs): (bool, f64) = db
        .client
        .query_one(
            &format!(
                "SELECT last_scanned_at IS NOT NULL AND lease_until IS NULL, EXTRACT(EPOCH FROM next_scan_at-clock_timestamp())::float8 FROM {}.aip_object_owners",
                db.schema
            ),
            &[],
        )
        .await
        .map(|row| (row.get(0), row.get(1)))
        .unwrap();
    assert!(finished && due_in_secs > 3000.0, "rescan is one interval away, not due now: {due_in_secs}");
    assert!(ledger.claim_scan_targets(&mut db.client, 10, 60).await.unwrap().is_empty());
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 11, objects: 2 });
}

#[tokio::test]
async fn a_scan_never_bumps_the_version_of_a_row_that_already_matches() {
    let mut db = Db::new().await;
    let ledger = db.ledger(100, 10);
    // PENDING put: a claimed reconcile of it must still be able to resolve after a listing saw a smaller or equal object.
    ledger.reserve_put(&mut db.client, "alice", "pending", 90, 600).await.unwrap();
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 10, 60).await.unwrap().pop().unwrap();
    let before = ledger.snapshot_owner_versions(&db.client, "alice").await.unwrap();
    let report = ledger.apply_scan_page(&mut db.client, "alice", &before, &[("pending".into(), 3)], None, 3600, 1).await.unwrap();
    assert_eq!(report, ScanPageReport { unchanged: 1, ..Default::default() });
    assert!(ledger.resolve(&mut db.client, &due, Outcome::Stored(90)).await.unwrap(), "the listing must not invalidate the claimed due row");

    // DELETING: same.
    ledger.adopt_object(&mut db.client, "alice", "deleting", 10).await.unwrap();
    ledger.delete_signed(&mut db.client, "alice", "deleting", 600).await.unwrap();
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 10, 60).await.unwrap().pop().unwrap();
    let before = ledger.snapshot_owner_versions(&db.client, "alice").await.unwrap();
    ledger.apply_scan_page(&mut db.client, "alice", &before, &[("deleting".into(), 10)], None, 3600, 1).await.unwrap();
    assert!(ledger.resolve(&mut db.client, &due, Outcome::Absent).await.unwrap());

    // COMPLETE with the same size: untouched, and a different size is corrected.
    ledger.adopt_object(&mut db.client, "alice", "stored", 4).await.unwrap();
    let version = db.row("alice", "stored").await.unwrap().2;
    let before = ledger.snapshot_owner_versions(&db.client, "alice").await.unwrap();
    let report = ledger.apply_scan_page(&mut db.client, "alice", &before, &[("stored".into(), 4)], None, 3600, 1).await.unwrap();
    assert_eq!(report, ScanPageReport { unchanged: 1, ..Default::default() });
    assert_eq!(db.row("alice", "stored").await.unwrap().2, version, "an identical observation writes nothing");
    let report = ledger.apply_scan_page(&mut db.client, "alice", &before, &[("stored".into(), 5)], None, 3600, 1).await.unwrap();
    assert_eq!(report, ScanPageReport { adopted: 1, ..Default::default() });
    assert_eq!(db.row("alice", "stored").await.unwrap(), ("COMPLETE".into(), 5, version + 1));
}

#[tokio::test]
async fn a_stale_listing_cannot_resurrect_an_object_the_reconciler_just_deleted() {
    let mut db = Db::new().await;
    let ledger = db.ledger(100, 10);
    ledger.adopt_object(&mut db.client, "alice", "gone", 10).await.unwrap();
    ledger.delete_signed(&mut db.client, "alice", "gone", 600).await.unwrap();
    // t0: the scan snapshots the ledger and asks the store, which still lists the object.
    let before = ledger.snapshot_owner_versions(&db.client, "alice").await.unwrap();
    assert_eq!(before["gone"].0, State::Deleting);
    // The reconciler sees HEAD 404 and releases the row before the scan applies its page at t1.
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 10, 60).await.unwrap().pop().unwrap();
    assert!(ledger.resolve(&mut db.client, &due, Outcome::Absent).await.unwrap());
    assert_eq!(db.row("alice", "gone").await, None);

    let late = "late-arrival";
    let report = ledger.apply_scan_page(&mut db.client, "alice", &before, &[("gone".into(), 10), (late.into(), 7)], None, 3600, 1).await.unwrap();
    assert_eq!(db.row("alice", "gone").await, None, "the deleted object must stay deleted");
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 7, objects: 1 });
    assert_eq!(report, ScanPageReport { adopted: 1, skipped_fenced: 1, ..Default::default() });
    assert_eq!(db.row("alice", late).await.unwrap().0, "COMPLETE", "an object the ledger never knew is still adopted");
}

#[tokio::test]
async fn a_row_changed_after_the_snapshot_is_left_to_its_newer_writer() {
    let mut db = Db::new().await;
    let ledger = db.ledger(100, 10);
    ledger.reserve_put(&mut db.client, "alice", "x", 5, 600).await.unwrap();
    let before = ledger.snapshot_owner_versions(&db.client, "alice").await.unwrap();
    ledger.reserve_put(&mut db.client, "alice", "x", 7, 600).await.unwrap();
    // A row created after the snapshot is just as unknown to the listing.
    ledger.reserve_put(&mut db.client, "alice", "y", 2, 600).await.unwrap();
    let report = ledger.apply_scan_page(&mut db.client, "alice", &before, &[("x".into(), 50), ("y".into(), 50)], None, 3600, 1).await.unwrap();
    assert_eq!(report, ScanPageReport { skipped_fenced: 2, ..Default::default() });
    assert_eq!(db.row("alice", "x").await.unwrap().1, 7);
    assert_eq!(db.row("alice", "y").await.unwrap().1, 2);
}

#[tokio::test]
async fn an_active_multipart_upload_is_skipped_without_stopping_the_page() {
    let mut db = Db::new().await;
    let ledger = db.ledger(100, 10);
    ledger.start_multipart(&mut db.client, "alice", "active", "upload", 600).await.unwrap();
    ledger.reserve_part(&mut db.client, "alice", "active", "upload", 1, 90, 600).await.unwrap();
    let before = ledger.snapshot_owner_versions(&db.client, "alice").await.unwrap();
    let items = [("early".to_owned(), 5), ("active".to_owned(), 1), ("late".to_owned(), 6)];
    let report = ledger.apply_scan_page(&mut db.client, "alice", &before, &items, Some("next"), 3600, 1).await.unwrap();
    assert_eq!(report, ScanPageReport { adopted: 2, skipped_multipart: 1, ..Default::default() });
    assert_eq!(db.row("alice", "early").await.unwrap().1, 5);
    assert_eq!(db.row("alice", "late").await.unwrap().1, 6);
    assert_eq!(db.row("alice", "active").await.unwrap(), ("PENDING".into(), 90, 1));
    assert_eq!(db.part_rows().await, 1);
    assert_eq!(db.owner_token("alice").await.as_deref(), Some("next"), "the cursor still advances past a skipped key");
    ledger.require_open_multipart(&mut db.client, "alice", "active", "upload").await.unwrap();
}

/// Pages a fake store hands out per owner: page `n` of an owner holds `per_page` objects and `Some(token)` unless it is the last.
struct FakeStore {
    pages: usize,
    per_page: usize,
    calls: Mutex<Vec<(String, Option<String>, u16)>>,
}

impl FakeStore {
    fn new(pages: usize, per_page: usize) -> Arc<Self> {
        Arc::new(Self { pages, per_page, calls: Mutex::new(Vec::new()) })
    }

    fn page(&self, owner: &str, token: Option<String>, max_keys: u16) -> Result<ListPage, ObjectError> {
        self.calls.lock().unwrap().push((owner.to_owned(), token.clone(), max_keys));
        if owner == "broken" {
            return Err(ObjectError::Http("object store returned 503".into()));
        }
        let index: usize = token.as_deref().map(|t| t.trim_start_matches("page-").parse().unwrap()).unwrap_or(0);
        let items = (0..self.per_page).map(|_| (ObjectKey::generate(), 10)).collect();
        let next_token = (index + 1 < self.pages).then(|| format!("page-{}", index + 1));
        Ok(ListPage { items, skipped_keys: 1, next_token })
    }

    fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

fn policy(max_pages: u16) -> ScanPolicy {
    ScanPolicy { page_keys: 25, max_pages, lease_secs: 60, rescan_secs: 3600, resume_secs: 30 }
}

#[tokio::test]
async fn a_scan_tick_spends_at_most_its_page_budget_and_the_next_tick_continues() {
    let mut db = Db::new().await;
    let ledger = db.ledger(1000 * MIB, 1000);
    ledger.register_owner(&mut db.client, "alice").await.unwrap();
    let store = FakeStore::new(5, 3);

    let first = {
        let store = store.clone();
        ledger
            .scan_tick(&mut db.client, &policy(2), move |target, token, max_keys| {
                let store = store.clone();
                async move { store.page(&target.owner, token, max_keys) }
            })
            .await
            .unwrap()
    };
    assert_eq!((first.pages, first.owners_completed, first.rows.adopted, first.skipped_keys), (2, 0, 6, 2));
    assert_eq!(store.call_count(), 2, "the budget is a hard cap on billed list requests");
    assert_eq!(db.owner_token("alice").await.as_deref(), Some("page-2"));
    assert!(store.calls.lock().unwrap().iter().all(|(_, _, max_keys)| *max_keys == 25));

    // Not due again until the resume delay has passed.
    let idle = ledger.scan_tick(&mut db.client, &policy(2), |_, _, _| async { unreachable!("nothing is due") }).await.unwrap();
    assert_eq!(idle.pages, 0);

    for expected_pages in [2, 1] {
        db.owners_due().await;
        let store = store.clone();
        let tick = ledger
            .scan_tick(&mut db.client, &policy(2), move |target, token, max_keys| {
                let store = store.clone();
                async move { store.page(&target.owner, token, max_keys) }
            })
            .await
            .unwrap();
        assert_eq!(tick.pages, expected_pages);
    }
    assert_eq!(store.call_count(), 5);
    assert_eq!(store.calls.lock().unwrap()[2].1.as_deref(), Some("page-2"), "the second tick resumed from the stored token, not from the start");
    assert_eq!(db.owner_token("alice").await, None);
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().objects, 15);
}

#[tokio::test]
async fn scan_tick_rejects_cyclic_continuation_before_adopting_the_bad_page() {
    let mut db = Db::new().await;
    let ledger = db.ledger(1000 * MIB, 1000);
    ledger.register_owner(&mut db.client, "alice").await.unwrap();
    let report = ledger
        .scan_tick(&mut db.client, &policy(5), |_, token, _| async move {
            let next = match token.as_deref() {
                None => "a",
                Some("a") => "b",
                Some("b") => "a",
                _ => unreachable!("invalid continuation"),
            };
            Ok(ListPage { items: vec![(ObjectKey::generate(), 10)], skipped_keys: 0, next_token: Some(next.into()) })
        })
        .await
        .unwrap();
    assert_eq!(report.pages, 3);
    assert_eq!(report.owners_failed, 1);
    assert_eq!(report.owners_completed, 0);
    assert_eq!(report.rows.adopted, 2);
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().objects, 2);
    assert_eq!(db.owner_token("alice").await.as_deref(), Some("b"));
}

#[tokio::test]
async fn a_scan_tick_shares_its_budget_between_owners_and_isolates_a_failing_one() {
    let mut db = Db::new().await;
    let ledger = db.ledger(1000 * MIB, 1000);
    for owner in ["alice", "bob", "broken", "carol"] {
        ledger.register_owner(&mut db.client, owner).await.unwrap();
    }
    let store = FakeStore::new(4, 1);
    let tick = {
        let store = store.clone();
        ledger
            .scan_tick(&mut db.client, &policy(3), move |target, token, max_keys| {
                let store = store.clone();
                async move { store.page(&target.owner, token, max_keys) }
            })
            .await
            .unwrap()
    };
    assert_eq!(tick.pages, 3, "four owners are due but only three pages are paid for");
    assert_eq!(store.call_count(), 3);
    let owners: std::collections::HashSet<String> = store.calls.lock().unwrap().iter().map(|(owner, _, _)| owner.clone()).collect();
    assert_eq!(owners.len(), 3, "each claimed owner got a page before anyone got a second one");
    // The owner left unclaimed is picked up next tick; the failing one stays leased even once everything else is due.
    db.client.batch_execute(&format!("UPDATE {}.aip_object_owners SET next_scan_at=clock_timestamp()-interval '1 second'", db.schema)).await.unwrap();
    let before = store.call_count();
    let second = {
        let store = store.clone();
        ledger
            .scan_tick(&mut db.client, &policy(10), move |target, token, max_keys| {
                let store = store.clone();
                async move { store.page(&target.owner, token, max_keys) }
            })
            .await
            .unwrap()
    };
    let broken_calls = store.calls.lock().unwrap().iter().filter(|(owner, _, _)| owner == "broken").count();
    assert_eq!(broken_calls, 1, "a failing owner is retried after its lease, not every tick");
    assert!(second.pages > 0 && store.call_count() > before);
    assert!(tick.owners_failed + second.owners_failed <= 1);
}

#[tokio::test]
async fn expired_reconcile_claim_cannot_settle_a_reclaimed_reservation() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.reserve_put(&mut db.client, "alice", "slow", 7 * MIB, 600).await.unwrap();
    db.expire_all().await;
    let first = ledger.claim_due(&mut db.client, 1, 300).await.unwrap();
    db.expire_all().await;
    let second = ledger.claim_due(&mut db.client, 1, 300).await.unwrap();
    assert_ne!(first[0], second[0]);
    assert!(!ledger.resolve(&mut db.client, &first[0], Outcome::Absent).await.unwrap());
    assert!(!ledger.resolve(&mut db.client, &first[0], Outcome::Stored(MIB)).await.unwrap());
    assert!(!ledger.resolve(&mut db.client, &first[0], Outcome::NotYetStored { hold_secs: HOLD }).await.unwrap());
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 7 * MIB, objects: 1 });
    assert!(ledger.resolve(&mut db.client, &second[0], Outcome::Stored(7 * MIB)).await.unwrap());
    assert_eq!(db.row("alice", "slow").await.unwrap().0, "COMPLETE");
}

#[tokio::test]
async fn scan_tick_rejects_page_after_its_owner_claim_is_replaced() {
    let mut db = Db::new().await;
    let ledger = db.ledger(1000 * MIB, 1000);
    ledger.register_owner(&mut db.client, "alice").await.unwrap();
    let (other, connection) = tokio_postgres::connect(DB, NoTls).await.unwrap();
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let other = Arc::new(tokio::sync::Mutex::new(other));
    let schema = db.schema.clone();
    let competing = ledger.clone();
    let report = ledger
        .scan_tick(&mut db.client, &policy(1), move |target, _, _| {
            let other = other.clone();
            let schema = schema.clone();
            let competing = competing.clone();
            async move {
                let mut conn = other.lock().await;
                conn.batch_execute(&format!("UPDATE {schema}.aip_object_owners SET lease_until=clock_timestamp()-interval '1 second'"))
                    .await
                    .unwrap();
                let fresh = competing.claim_scan_targets(&mut conn, 1, 300).await.unwrap();
                assert_eq!(fresh.len(), 1);
                assert_ne!(fresh[0], target);
                Ok(ListPage { items: vec![(ObjectKey::generate(), 99)], next_token: Some("stale".into()), skipped_keys: 0 })
            }
        })
        .await
        .unwrap();
    assert_eq!(report.owners_failed, 1);
    assert_eq!(report.rows.adopted, 0);
    assert_eq!(db.owner_token("alice").await, None);
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().objects, 0);
    assert!(ledger.claim_scan_targets(&mut db.client, 1, 60).await.unwrap().is_empty(), "stale claimant did not clear the replacement lease");
}

#[tokio::test]
async fn scan_tick_cannot_overwrite_a_recreated_object_with_the_same_version() {
    let mut db = Db::new().await;
    let ledger = db.ledger(1000, 100);
    let key = ObjectKey::generate();
    let id = key.to_string();
    ledger.adopt_object(&mut db.client, "alice", &id, 80).await.unwrap();
    let (other, connection) = tokio_postgres::connect(DB, NoTls).await.unwrap();
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let other = Arc::new(tokio::sync::Mutex::new(other));
    let schema = db.schema.clone();
    let competing = ledger.clone();
    let report = ledger
        .scan_tick(&mut db.client, &policy(1), move |_, _, _| {
            let other = other.clone();
            let schema = schema.clone();
            let competing = competing.clone();
            let key = key.clone();
            let id = id.clone();
            async move {
                let mut conn = other.lock().await;
                competing.delete_signed(&mut conn, "alice", &id, 600).await.unwrap();
                conn.batch_execute(&format!("UPDATE {schema}.aip_object_ledger SET expires_at=clock_timestamp()-interval '1 second'")).await.unwrap();
                let due = competing.claim_due(&mut conn, 1, 60).await.unwrap().remove(0);
                assert!(competing.resolve(&mut conn, &due, Outcome::Absent).await.unwrap());
                competing.adopt_object(&mut conn, "alice", &id, 80).await.unwrap();
                // Ensure a different incarnation even on a coarse clock, while
                // retaining the exact same state, bytes and initial version.
                conn.batch_execute(&format!("UPDATE {schema}.aip_object_ledger SET created_at=clock_timestamp()+interval '1 second'")).await.unwrap();
                Ok(ListPage { items: vec![(key, 3), (ObjectKey::generate(), 7)], next_token: None, skipped_keys: 0 })
            }
        })
        .await
        .unwrap();
    assert_eq!(report.owners_completed, 1);
    assert_eq!(report.rows, ScanPageReport { adopted: 1, skipped_fenced: 1, ..Default::default() });
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 87, objects: 2 });
}

#[tokio::test]
async fn stale_or_expired_reconcile_claim_does_not_call_provider() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.start_multipart(&mut db.client, "alice", "big", "up", 3600).await.unwrap();
    ledger.reserve_part(&mut db.client, "alice", "big", "up", 1, MIB, 3600).await.unwrap();
    db.expire_all().await;
    let first = ledger.claim_due(&mut db.client, 1, 300).await.unwrap();
    ledger.reserve_part(&mut db.client, "alice", "big", "up", 1, 2 * MIB, 3600).await.unwrap();
    assert!(
        !ledger
            .reconcile_claim_with(&mut db.client, &first[0], || async {
                panic!("stale claim must not contact provider");
            })
            .await
            .unwrap()
    );
    db.expire_all().await;
    let second = ledger.claim_due(&mut db.client, 1, 300).await.unwrap();
    db.expire_all().await;
    assert!(
        !ledger
            .reconcile_claim_with(&mut db.client, &second[0], || async {
                panic!("expired claim must not contact provider");
            })
            .await
            .unwrap()
    );
    let live = ledger.claim_due(&mut db.client, 1, 300).await.unwrap();
    assert!(ledger.reconcile_claim_with(&mut db.client, &live[0], || async { Some(Outcome::Stored(2 * MIB)) }).await.unwrap());
    assert_eq!(db.part_rows().await, 0);
}

#[tokio::test]
async fn multipart_effect_fences_other_owner_and_preserves_unknown_charge() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.start_multipart(&mut db.client, "alice", "big", "up", 3600).await.unwrap();
    ledger.reserve_part(&mut db.client, "alice", "big", "up", 1, MIB, 3600).await.unwrap();
    let denied = ledger
        .multipart_effect(&mut db.client, "bob", "big", "up", true, || async {
            panic!("untracked completion must not contact provider");
        })
        .await;
    assert_eq!(denied, Err::<(), _>(Error::NotFound));
    ledger.multipart_effect(&mut db.client, "alice", "big", "up", true, || async { ((), MultipartEffect::Keep) }).await.unwrap();
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().bytes, MIB);
    ledger.multipart_effect(&mut db.client, "alice", "big", "wrong", false, || async { ((), MultipartEffect::Abort) }).await.unwrap();
    assert_eq!(db.part_rows().await, 1);
    ledger.multipart_effect(&mut db.client, "alice", "big", "up", true, || async { ((), MultipartEffect::Stored(2 * MIB)) }).await.unwrap();
    assert_eq!(db.row("alice", "big").await.unwrap().0, "COMPLETE");
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().bytes, 2 * MIB);
    assert_eq!(db.part_rows().await, 0);
}

#[tokio::test]
async fn multipart_cleanup_without_completion_authority_preserves_uncertain_reservation() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.start_multipart(&mut db.client, "alice", "cleanup", "up", 3600).await.unwrap();
    ledger.reserve_part(&mut db.client, "alice", "cleanup", "up", 1, MIB, 3600).await.unwrap();
    // The postflight cleanup uses the explicit abort path, which permits
    // cleanup without completion authority but never assumes remote success.
    ledger.multipart_effect(&mut db.client, "alice", "cleanup", "up", false, || async { ((), MultipartEffect::Keep) }).await.unwrap();
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: MIB, objects: 1 });
    assert!(ledger.claim_due(&mut db.client, 1, 60).await.unwrap().is_empty());
    ledger.multipart_effect(&mut db.client, "alice", "cleanup", "up", false, || async { ((), MultipartEffect::Missing) }).await.unwrap();
    let due = ledger.claim_due(&mut db.client, 1, 60).await.unwrap().remove(0);
    assert!(ledger.resolve(&mut db.client, &due, Outcome::NotYetStored { hold_secs: HOLD }).await.unwrap());
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().bytes, MIB);
    // Repeated missing aborts must not shorten the second-look hold.
    ledger.multipart_effect(&mut db.client, "alice", "cleanup", "up", false, || async { ((), MultipartEffect::Missing) }).await.unwrap();
    assert!(ledger.claim_due(&mut db.client, 1, 60).await.unwrap().is_empty());
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 1, 60).await.unwrap().remove(0);
    assert!(ledger.resolve(&mut db.client, &due, Outcome::Stored(2 * MIB)).await.unwrap());
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 2 * MIB, objects: 1 });
    assert_eq!(db.part_rows().await, 0);
}

#[tokio::test]
async fn live_provider_fence_serializes_part_reservation_without_blocking_other_owners() {
    use std::time::Duration;
    use tokio::sync::oneshot;

    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.start_multipart(&mut db.client, "alice", "big", "up", 3600).await.unwrap();
    ledger.reserve_part(&mut db.client, "alice", "big", "up", 1, MIB, 3600).await.unwrap();
    db.expire_all().await;
    let due = ledger.claim_due(&mut db.client, 1, 300).await.unwrap().remove(0);
    let (mut worker, connection) = tokio_postgres::connect(DB, NoTls).await.unwrap();
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let fenced = ledger.clone();
    let operation = tokio::spawn(async move {
        fenced
            .reconcile_claim_with(&mut worker, &due, || async {
                entered_tx.send(()).unwrap();
                release_rx.await.unwrap();
                Some(Outcome::Absent)
            })
            .await
            .unwrap()
    });
    tokio::time::timeout(Duration::from_secs(5), entered_rx).await.unwrap().unwrap();
    // While the callback holds its row/owner locks, another request cannot
    // issue a new part reservation for an upload about to be aborted.
    let (mut contender, connection) = tokio_postgres::connect(DB, NoTls).await.unwrap();
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let other = ledger.clone();
    let (started_tx, started_rx) = oneshot::channel();
    let mut reservation = tokio::spawn(async move {
        started_tx.send(()).unwrap();
        other.reserve_part(&mut contender, "alice", "big", "up", 2, MIB, 3600).await
    });
    started_rx.await.unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(100), &mut reservation).await.is_err());
    // Other owners remain usable; the fence is not a global ledger lock.
    ledger.reserve_put(&mut db.client, "bob", "other", MIB, 600).await.unwrap();
    release_tx.send(()).unwrap();
    assert!(tokio::time::timeout(Duration::from_secs(5), operation).await.unwrap().unwrap());
    assert_eq!(tokio::time::timeout(Duration::from_secs(5), reservation).await.unwrap().unwrap(), Err(Error::NotFound));
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: 0, objects: 0 });
}

#[tokio::test]
async fn old_claim_cannot_settle_a_recreated_object_at_the_same_version() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.reserve_put(&mut db.client, "alice", "same", MIB, 600).await.unwrap();
    db.expire_all().await;
    let old = ledger.claim_due(&mut db.client, 1, 300).await.unwrap().remove(0);
    assert!(ledger.resolve(&mut db.client, &old, Outcome::Absent).await.unwrap());
    ledger.reserve_put(&mut db.client, "alice", "same", 2 * MIB, 600).await.unwrap();
    // Force distinct row incarnation even on a coarse clock.
    db.client.batch_execute(&format!("UPDATE {}.aip_object_ledger SET created_at=clock_timestamp()+interval '1 second'", db.schema)).await.unwrap();
    db.expire_all().await;
    let new = ledger.claim_due(&mut db.client, 1, 300).await.unwrap().remove(0);
    assert_eq!(db.row("alice", "same").await.unwrap().2, 1);
    assert!(!ledger.resolve(&mut db.client, &old, Outcome::Absent).await.unwrap());
    assert!(!ledger.resolve(&mut db.client, &old, Outcome::Stored(1)).await.unwrap());
    assert!(
        !ledger
            .reconcile_claim_with(&mut db.client, &old, || async {
                panic!("old incarnation must not contact provider");
            })
            .await
            .unwrap()
    );
    assert!(ledger.resolve(&mut db.client, &new, Outcome::Stored(2 * MIB)).await.unwrap());
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().bytes, 2 * MIB);
}

#[tokio::test]
async fn expired_claim_without_replacement_cannot_settle() {
    let mut db = Db::new().await;
    let ledger = db.ledger(100, 10);
    ledger.reserve_put(&mut db.client, "alice", "same", 40, 600).await.unwrap();
    db.expire_all().await;
    let old = ledger.claim_due(&mut db.client, 1, 300).await.unwrap().remove(0);
    db.expire_all().await;
    assert!(!ledger.resolve(&mut db.client, &old, Outcome::Absent).await.unwrap());
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().bytes, 40);
}

#[tokio::test]
async fn observed_usage_above_signed_bigint_is_counted_without_quota_overflow() {
    let mut db = Db::new().await;
    let ledger = db.ledger(i64::MAX as u64, 10);
    ledger.adopt_object(&mut db.client, "alice", "large-a", i64::MAX as u64).await.unwrap();
    ledger.adopt_object(&mut db.client, "alice", "large-b", 2).await.unwrap();
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().bytes, i64::MAX as u64 + 2);
    assert_eq!(ledger.reserve_put(&mut db.client, "alice", "new", 1, 600).await, Err(Error::QuotaExceeded));
    ledger.adopt_object(&mut db.client, "alice", "large-c", i64::MAX as u64).await.unwrap();
    ledger.adopt_object(&mut db.client, "alice", "large-d", 1).await.unwrap();
    assert!(ledger.usage(&db.client, "alice").await.is_err(), "usage above u64 is not truncated");
    assert_eq!(ledger.reserve_put(&mut db.client, "alice", "new", 1, 600).await, Err(Error::QuotaExceeded));
}

#[tokio::test]
async fn repeated_delete_signature_renews_the_reconciliation_deadline() {
    let mut db = Db::new().await;
    let ledger = db.ledger(100, 10);
    ledger.adopt_object(&mut db.client, "alice", "stored", 40).await.unwrap();
    ledger.delete_signed(&mut db.client, "alice", "stored", 60).await.unwrap();
    db.expire_all().await;
    let old = ledger.claim_due(&mut db.client, 1, 300).await.unwrap().remove(0);
    ledger.delete_signed(&mut db.client, "alice", "stored", 360).await.unwrap();
    assert!(!ledger.resolve(&mut db.client, &old, Outcome::Absent).await.unwrap());
    assert!(ledger.claim_due(&mut db.client, 1, 300).await.unwrap().is_empty());
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().bytes, 40);
    db.expire_all().await;
    let fresh = ledger.claim_due(&mut db.client, 1, 300).await.unwrap().remove(0);
    assert!(ledger.resolve(&mut db.client, &fresh, Outcome::Absent).await.unwrap());
}

#[tokio::test]
async fn fenced_confirmation_preserves_failed_observations_and_identical_complete_rows() {
    let mut db = Db::new().await;
    let ledger = db.ledger(100, 10);
    ledger.adopt_object(&mut db.client, "alice", "stored", 40).await.unwrap();
    let before = db.row("alice", "stored").await.unwrap();
    assert!(matches!(ledger.adopt_observed_with(&mut db.client, "alice", "stored", || async { Ok(None) }).await.unwrap(), Ok(None)));
    assert!(matches!(
        ledger.adopt_observed_with(&mut db.client, "alice", "stored", || async { Err(ObjectError::NotFound) }).await.unwrap(),
        Err(ObjectError::NotFound)
    ));
    assert!(matches!(ledger.adopt_observed_with(&mut db.client, "alice", "stored", || async { Ok(Some(40)) }).await.unwrap(), Ok(Some(40))));
    assert_eq!(db.row("alice", "stored").await.unwrap(), before);
    assert!(matches!(ledger.adopt_observed_with(&mut db.client, "alice", "stored", || async { Ok(Some(50)) }).await.unwrap(), Ok(Some(50))));
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap().bytes, 50);
}

#[tokio::test]
async fn unknown_persisted_kind_is_not_treated_as_multipart_or_overwritten() {
    let mut db = Db::new().await;
    let ledger = db.ledger(10 * MIB, 100);
    ledger.reserve_put(&mut db.client, "alice", "a", MIB, 600).await.unwrap();
    db.client
        .batch_execute(&format!(
            "ALTER TABLE {0}.aip_object_ledger DROP CONSTRAINT aip_object_ledger_kind_check; UPDATE {0}.aip_object_ledger SET kind='UNKNOWN'",
            db.schema
        ))
        .await
        .unwrap();
    assert_eq!(ledger.reserve_put(&mut db.client, "alice", "a", 2 * MIB, 600).await, Err(Error::InvalidRequest));
    db.expire_all().await;
    assert_eq!(ledger.claim_due(&mut db.client, 10, 300).await, Err(Error::InvalidRequest));
    assert_eq!(ledger.usage(&db.client, "alice").await.unwrap(), Usage { bytes: MIB, objects: 1 });
}
