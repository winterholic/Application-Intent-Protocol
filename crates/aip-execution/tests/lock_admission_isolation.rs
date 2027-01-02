//! Real PostgreSQL owner/row lock admission must see post-wait state.
use aip_execution::{
    object_ledger::{Error, ObjectLedger, Usage},
    objects::{MultipartUpload, ObjectKey},
    rate_limit::{Decision, Policy, RateLimiter},
};
use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio_postgres::Client;
const DB: &str = aip_test_support::test_database_url!();
static NEXT: AtomicU64 = AtomicU64::new(0);

async fn client(url: &str) -> Client {
    assert_eq!(aip_test_support::database_url(), DB, "one explicit test DSN");
    aip_test_support::validate_database_url(url).expect("explicit owned test DB");
    let (db, driver) = tokio_postgres::connect(url, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(async move {
        let _ = driver.await;
    });
    db
}
struct Owned {
    schema: String,
    oid: u32,
}
impl Owned {
    async fn new(db: &Client) -> Self {
        aip_test_support::validate_database_url(DB).expect("explicit owned test DB");
        let schema = format!("aip_adm_iso_{}", uuid::Uuid::new_v4().simple());
        assert!(db.query_one("SELECT to_regnamespace($1) IS NULL", &[&schema]).await.unwrap().get::<_, bool>(0));
        db.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        let oid = db
            .query_one("SELECT oid FROM pg_namespace WHERE nspname=$1 AND nspowner=(SELECT oid FROM pg_roles WHERE rolname=current_user)", &[&schema])
            .await
            .unwrap()
            .get(0);
        Self { schema, oid }
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        let (schema, oid) = (self.schema.clone(), self.oid);
        let _=std::thread::spawn(move || {
            let sql=format!("DO $$ BEGIN IF EXISTS (SELECT 1 FROM pg_namespace WHERE nspname='{schema}' AND oid={oid}::oid AND nspowner=(SELECT oid FROM pg_roles WHERE rolname=current_user)) THEN EXECUTE 'DROP SCHEMA {schema} CASCADE'; END IF; END $$");
            let _=std::process::Command::new("psql").args(["-X","-q","-v","ON_ERROR_STOP=1","-d",DB,"-c",&sql]).output();
        }).join();
    }
}
fn rr_url(app: &str) -> String {
    let url = aip_test_support::database_url_with_option(DB, "options", r"-c default_transaction_isolation=repeatable\ read");
    aip_test_support::database_url_with_option(&url, "application_name", app)
}
async fn pair<T, F, Fut>(namespace: i32, key: &str, action: F) -> [T; 2]
where
    T: Send + 'static,
    F: Fn(Client, usize) -> Fut,
    Fut: Future<Output = T> + Send + 'static,
{
    let mut hold_db = client(DB).await;
    let watch = client(DB).await;
    let prefix = format!("aip_adm_wait_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let names = vec![format!("{prefix}_a"), format!("{prefix}_b")];
    let a = client(&rr_url(&names[0])).await;
    let b = client(&rr_url(&names[1])).await;
    for (db, name) in [(&a, &names[0]), (&b, &names[1])] {
        assert_eq!(db.query_one("SHOW application_name", &[]).await.unwrap().get::<_, String>(0), *name);
        assert_eq!(db.query_one("SHOW default_transaction_isolation", &[]).await.unwrap().get::<_, String>(0), "repeatable read");
        assert_eq!(db.query_one("SHOW transaction_isolation", &[]).await.unwrap().get::<_, String>(0), "repeatable read");
    }
    let pid: i32 = hold_db.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
    let hold = hold_db.transaction().await.unwrap();
    hold.query_one("SELECT pg_advisory_xact_lock($1,hashtext($2))", &[&namespace, &key]).await.unwrap();
    let one = tokio::spawn(action(a, 0));
    let two = tokio::spawn(action(b, 1));
    // The rate limiter's lock_timeout is one second. Both real contenders
    // have already connected; release only after observing both waits.
    let observed=tokio::time::timeout(Duration::from_millis(700),async {
        loop {
            let n:i64=watch.query_one(
                "SELECT count(*) FROM pg_stat_activity WHERE application_name=ANY($1) AND wait_event_type='Lock' AND wait_event='advisory' AND $2=ANY(pg_blocking_pids(pid))",
                &[&names,&pid],
            ).await.unwrap().get(0);
            if n==2 { return; }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }).await;
    hold.commit().await.unwrap();
    let result = [one.await.unwrap(), two.await.unwrap()];
    assert!(observed.is_ok(), "both real RR sessions must reach the held lock");
    result
}
fn counts<T>(results: &[Result<T, Error>; 2]) -> (usize, usize) {
    (results.iter().filter(|r| r.is_ok()).count(), results.iter().filter(|r| matches!(r, Err(Error::QuotaExceeded))).count())
}
const OWNER_LOCK: i32 = 1_095_323_728;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn object_slots_and_part_bytes_are_admitted_once_after_owner_lock() {
    let mut db = client(DB).await;
    let owned = Owned::new(&db).await;
    let schema = &owned.schema;
    db.batch_execute(&ObjectLedger::ddl(schema).unwrap()).await.unwrap();
    let ledger = ObjectLedger::new(schema, 100, 2).unwrap();
    ledger.reserve_put(&mut db, "put-owner", "seed", 10, 600).await.unwrap();
    let puts = pair(OWNER_LOCK, &format!("{schema}:put-owner"), |mut conn, index| {
        let ledger = ledger.clone();
        async move { ledger.reserve_put(&mut conn, "put-owner", &format!("slot-{index}"), 10, 600).await }
    })
    .await;
    let put_usage = ledger.usage(&db, "put-owner").await.unwrap();
    // Re-signing the exact winner does not create a second slot.
    let winner = puts.iter().position(|r| r.is_ok()).expect("at least one actual put admitted");
    ledger.reserve_put(&mut db, "put-owner", &format!("slot-{winner}"), 10, 600).await.unwrap();
    let put_replay = ledger.usage(&db, "put-owner").await.unwrap();

    let starts_ledger = ObjectLedger::new(schema, 100, 1).unwrap();
    starts_ledger.register_owner(&mut db, "multipart-owner").await.unwrap();
    let callbacks = Arc::new(AtomicU64::new(0));
    let starts = pair(OWNER_LOCK, &format!("{schema}:multipart-owner"), |mut conn, _index| {
        let ledger = starts_ledger.clone();
        let callbacks = callbacks.clone();
        async move {
            let key = ObjectKey::generate();
            let id = key.to_string();
            ledger
                .start_multipart_with(&mut conn, "multipart-owner", &id, 600, move || async move {
                    // Explicitly local synthetic provider receipt, never any
                    // provider request. Denied reservation must not call this.
                    callbacks.fetch_add(1, Ordering::Relaxed);
                    Ok(MultipartUpload { key, upload_id: "fixture-upload".into() })
                })
                .await
        }
    })
    .await;
    let starts_usage = starts_ledger.usage(&db, "multipart-owner").await.unwrap();

    let part_ledger = ObjectLedger::new(schema, 10, 1).unwrap();
    part_ledger.start_multipart(&mut db, "part-owner", "part-key", "upload", 600).await.unwrap();
    let parts = pair(OWNER_LOCK, &format!("{schema}:part-owner"), |mut conn, index| {
        let ledger = part_ledger.clone();
        async move { ledger.reserve_part(&mut conn, "part-owner", "part-key", "upload", (index + 1) as u16, 6, 600).await }
    })
    .await;
    let parts_usage = part_ledger.usage(&db, "part-owner").await.unwrap();
    let part_rows: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.aip_object_parts WHERE owner='part-owner'"), &[]).await.unwrap().get(0);
    let start_counts =
        (starts.iter().filter(|r| matches!(r, Ok(Ok(_)))).count(), starts.iter().filter(|r| matches!(r, Err(Error::QuotaExceeded))).count());
    eprintln!(
        "actual put={puts:?}/{put_usage:?}, replay={put_replay:?}; start={starts:?}/{starts_usage:?}, callbacks={}; part={parts:?}/{parts_usage:?}, rows={part_rows}",
        callbacks.load(Ordering::Relaxed)
    );
    assert_eq!(counts(&puts), (1, 1));
    assert_eq!(put_usage, Usage { bytes: 20, objects: 2 });
    assert_eq!(put_replay, put_usage);
    assert_eq!(start_counts, (1, 1));
    assert_eq!(starts_usage, Usage { bytes: 0, objects: 1 });
    assert_eq!(callbacks.load(Ordering::Relaxed), 1);
    assert_eq!(counts(&parts), (1, 1));
    assert_eq!(parts_usage, Usage { bytes: 6, objects: 1 });
    assert_eq!(part_rows, 1);
    // A distinct owner retains its own independent quota.
    assert!(ledger.reserve_put(&mut db, "other-owner", "independent", 100, 600).await.is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_first_rate_hits_preserve_one_window_under_rr_default() {
    let mut db = client(DB).await;
    let owned = Owned::new(&db).await;
    let limiter = RateLimiter::new(&owned.schema).unwrap();
    limiter.install(&db).await.unwrap();
    let policy = Policy { limit: 1, window: Duration::from_secs(60) };
    let results = pair(1_095_323_726, &owned.schema, |mut conn, _| {
        let limiter = limiter.clone();
        async move { limiter.check(&mut conn, "principal", "read", policy).await }
    })
    .await;
    let rows = db.query(&format!("SELECT used FROM {}.aip_rate_limits", owned.schema), &[]).await.unwrap();
    eprintln!("actual rate outcomes: {results:?}; rows={}, used={:?}", rows.len(), rows.iter().map(|r| r.get::<_, i64>(0)).collect::<Vec<_>>());
    assert_eq!(results.iter().filter(|r| matches!(r, Ok(Decision::Allowed))).count(), 1);
    assert_eq!(results.iter().filter(|r| matches!(r, Ok(Decision::Limited { retry_after_ms: 1..=60000 }))).count(), 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<_, i64>(0), 1);
    assert!(matches!(limiter.check(&mut db, "principal", "read", policy).await.unwrap(), Decision::Limited { .. }));
    assert_eq!(limiter.check(&mut db, "another-principal", "read", policy).await.unwrap(), Decision::Allowed);
}
