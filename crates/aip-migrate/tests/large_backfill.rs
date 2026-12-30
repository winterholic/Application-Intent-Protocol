//! Large-table backfill measurements. They are `#[ignore]`d because they take minutes:
//! `AIP_BACKFILL_ROWS=3000000 cargo test -p aip-migrate --test large_backfill -- --ignored --nocapture`
use aip_migrate::{apply, init, plan, preflight};
use serde_json::json;
use spike_v1_fixture::{Form, load_str};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

const DB: &str = aip_test_support::test_database_url!();
static NEXT: AtomicU64 = AtomicU64::new(0);

struct OwnedSchema(String);
impl OwnedSchema {
    fn new() -> Self {
        Self(format!("aip_backfill_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)))
    }
}
impl Drop for OwnedSchema {
    fn drop(&mut self) {
        let name = self.0.clone();
        std::thread::spawn(move || {
            let _ = std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {name} CASCADE")]).output();
        })
        .join()
        .ok();
    }
}

fn facts() -> serde_json::Value {
    load_str(include_str!("../../../product/examples/default-starter/app.aip"), Form::A).unwrap().execution
}

fn rows() -> i64 {
    std::env::var("AIP_BACKFILL_ROWS").ok().and_then(|value| value.parse().ok()).unwrap_or(2_000_000)
}

async fn client() -> tokio_postgres::Client {
    let (client, connection) = tokio_postgres::connect(DB, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(async move {
        let _ = connection.await;
    });
    client
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "large synthetic table; run explicitly to measure"]
async fn measure_required_column_backfill_on_a_large_table() {
    let schema = OwnedSchema::new();
    let before = facts();
    init(DB, &schema.0, &before).await.unwrap();
    let db = client().await;
    let n = rows();
    assert!(n > 0, "large backfill fixture must contain rows");
    let started = Instant::now();
    db.execute(&format!("INSERT INTO {}.member(id) SELECT g FROM generate_series(1,{n}) g", schema.0), &[]).await.unwrap();
    println!("seeded {n} rows in {:?}", started.elapsed());
    let mut after = before.clone();
    after["resources"]["Member"]["fields"]["score"] = json!({"ty":"Int"});
    let migration = Some(json!({"backfill":[{"resource":"Member","field":"score","value":7}]}));
    let planned = Instant::now();
    let report = plan(DB, &schema.0, &after, &migration).await.unwrap();
    println!("plan took {:?}", planned.elapsed());

    // A second connection measures how long ordinary traffic is blocked while the migration runs.
    let probe_schema = schema.0.clone();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_flag = stop.clone();
    let start = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    let probe_start = start.clone();
    let probe = tokio::spawn(async move {
        let db = client().await;
        probe_start.wait().await;
        let mut worst = std::time::Duration::ZERO;
        let mut failures = 0u32;
        let mut reads = 0u64;
        while !stop_flag.load(Ordering::SeqCst) {
            let tick = Instant::now();
            reads += 1;
            match db.query_one(&format!("SELECT 1 FROM {probe_schema}.member WHERE id=1"), &[]).await {
                Ok(_) => worst = worst.max(tick.elapsed()),
                Err(_) => failures += 1,
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        (worst, failures, reads)
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), start.wait()).await.expect("reader connection must be ready before the measurement");
    let applied = Instant::now();
    let result = apply(DB, &schema.0, &after, &migration, report["digest"].as_str().unwrap()).await;
    let elapsed = applied.elapsed();
    stop.store(true, Ordering::SeqCst);
    let (worst, failures, reads) = probe.await.unwrap();
    println!("worst point-read latency during migration: {worst:?}, failed reads: {failures}, attempts: {reads}");
    println!(
        "apply took {elapsed:?}: {}",
        match &result {
            Ok(_) => "ok".to_string(),
            Err(error) => error.to_string(),
        }
    );
    let remaining: i64 =
        db.query_one(&format!("SELECT count(*) FROM {}.member WHERE score IS NULL", schema.0), &[]).await.map(|row| row.get(0)).unwrap_or(-1);
    println!("rows still without score after apply: {remaining}");
    assert!(result.is_ok(), "a constant backfill must finish inside the 20s statement limit: {result:?}");
    assert_eq!(remaining, 0);
    assert_eq!(failures, 0, "ordinary concurrent point reads must succeed");
    assert!(reads > 0, "the reader must actually issue at least one query during the measured migration");
    let row = db
        .query_one(&format!("SELECT count(*), min(id), max(id), count(*) FILTER (WHERE score IS DISTINCT FROM 7) FROM {}.member", schema.0), &[])
        .await
        .unwrap();
    assert_eq!(row.get::<_, i64>(0), n, "the constant backfill preserves every row");
    assert_eq!(row.get::<_, i64>(1), 1);
    assert_eq!(row.get::<_, i64>(2), n);
    assert_eq!(row.get::<_, i64>(3), 0, "every row has exactly the acknowledged value");
    preflight(DB, &schema.0, &after).await.unwrap();
    assert!(elapsed < std::time::Duration::from_secs(10), "catalog-only backfill took {elapsed:?}");
    assert!(worst < std::time::Duration::from_secs(5), "readers were blocked for {worst:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "large synthetic table; run explicitly to measure"]
async fn measure_column_type_conversion_on_a_large_table_fails_safe() {
    let schema = OwnedSchema::new();
    let mut before = facts();
    before["resources"]["Member"]["fields"]["score"] = json!({"ty":"Text?"});
    init(DB, &schema.0, &before).await.unwrap();
    let db = client().await;
    let n = rows();
    assert!(n > 0, "large backfill fixture must contain rows");
    db.execute(&format!("INSERT INTO {}.member(id,score) SELECT g, g::text FROM generate_series(1,{n}) g", schema.0), &[]).await.unwrap();
    let marker_before =
        db.query_one(&format!("SELECT facts_digest,structure_digest FROM {}.aip_migrate_meta WHERE singleton=true", schema.0), &[]).await.unwrap();
    let old_marker = (marker_before.get::<_, String>(0), marker_before.get::<_, String>(1));
    let journal_sql = format!("SELECT count(*) FROM {}.aip_migrate_journal", schema.0);
    let journal_before: i64 = db.query_one(&journal_sql, &[]).await.unwrap().get(0);
    let column_sql = "SELECT data_type FROM information_schema.columns WHERE table_schema=$1 AND table_name='member' AND column_name='score'";
    let before_type: String = db.query_one(column_sql, &[&schema.0]).await.unwrap().get(0);
    assert_eq!(before_type, "text");
    let mut after = before.clone();
    after["resources"]["Member"]["fields"]["score"] = json!({"ty":"Int?"});
    let conversion = Some(json!({"convert":[{"resource":"Member","field":"score","to":"Int?"}]}));
    let report = plan(DB, &schema.0, &after, &conversion).await.unwrap();
    let applied = Instant::now();
    let result = apply(DB, &schema.0, &after, &conversion, report["digest"].as_str().unwrap()).await;
    println!(
        "conversion of {n} rows took {:?}: {}",
        applied.elapsed(),
        match &result {
            Ok(_) => "ok".to_string(),
            Err(error) => error.to_string(),
        }
    );
    // Count plus full value comparison and the PK range establish the exact original dataset,
    // including rollback after a bounded migration failure. A row count alone can miss corruption.
    let row = db
        .query_one(
            &format!("SELECT count(*), min(id), max(id), count(*) FILTER (WHERE score::text IS DISTINCT FROM id::text) FROM {}.member", schema.0),
            &[],
        )
        .await
        .unwrap();
    let (intact, min_id, max_id, mismatched) = (row.get::<_, i64>(0), row.get::<_, i64>(1), row.get::<_, i64>(2), row.get::<_, i64>(3));
    println!("rows intact after the attempt: {intact}, value mismatches: {mismatched}");
    assert_eq!((intact, min_id, max_id, mismatched), (n, 1, n, 0), "every original id/value survives the attempt");
    let column_type: String = db.query_one(column_sql, &[&schema.0]).await.unwrap().get(0);
    let marker =
        db.query_one(&format!("SELECT facts_digest,structure_digest FROM {}.aip_migrate_meta WHERE singleton=true", schema.0), &[]).await.unwrap();
    let journal_after: i64 = db.query_one(&journal_sql, &[]).await.unwrap().get(0);
    let returned_error = result.as_ref().err().and_then(|error| error["code"].as_str());
    // A lost COMMIT response can be reconciled against the actual marker and journal;
    // it must not be described as a rollback just because the caller saw an error.
    if column_type == "bigint" {
        assert!(
            result.is_ok() || matches!(returned_error, Some("COMMIT_UNSETTLED" | "MIGRATION_UNSETTLED")),
            "unexpected committed error: {result:?}"
        );
        assert_eq!(marker.get::<_, String>(0), report["newDigest"].as_str().unwrap());
        assert_eq!(journal_after, journal_before + 1, "the successful conversion is journaled once");
        let stored_plan: String =
            db.query_one(&format!("SELECT plan_digest FROM {}.aip_migrate_journal ORDER BY id DESC LIMIT 1", schema.0), &[]).await.unwrap().get(0);
        assert_eq!(stored_plan, report["digest"].as_str().unwrap());
        preflight(DB, &schema.0, &after).await.unwrap();
    } else {
        assert_eq!(column_type, "text", "only old or new declared type is permitted");
        assert!(
            matches!(returned_error, Some("DB_LOCK" | "MIGRATION_FAILED" | "COMMIT_UNSETTLED" | "MIGRATION_UNSETTLED")),
            "unexpected conversion refusal: {result:?}"
        );
        assert_eq!((marker.get::<_, String>(0), marker.get::<_, String>(1)), old_marker, "the rollback preserves the original marker");
        assert_eq!(journal_after, journal_before, "a rolled-back conversion creates no journal entry");
        preflight(DB, &schema.0, &before).await.unwrap();
    }
    println!("verified exact values, catalog type {column_type}, marker and journal after conversion");
}
