//! A constant backfill must not rewrite or update existing rows, must quote hostile values, and a migration
//! that cannot get its lock must fail within the lock timeout and be safe to retry.
use aip_migrate::{apply, init, plan, preflight};
use serde_json::json;
use spike_v1_fixture::{Form, load_str};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const DB: &str = aip_test_support::test_database_url!();
static NEXT: AtomicU64 = AtomicU64::new(0);

struct OwnedSchema(String);
impl OwnedSchema {
    fn new() -> Self {
        Self(format!("aip_online_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)))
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

async fn client() -> tokio_postgres::Client {
    let (client, connection) = tokio_postgres::connect(DB, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(async move {
        let _ = connection.await;
    });
    client
}

async fn filenode(db: &tokio_postgres::Client, schema: &str) -> i64 {
    db.query_one(&format!("SELECT pg_relation_filenode('{schema}.member'::regclass)::bigint"), &[]).await.unwrap().get(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn required_backfill_adds_the_column_without_rewriting_or_updating_rows() {
    let schema = OwnedSchema::new();
    let before = facts();
    init(DB, &schema.0, &before).await.unwrap();
    let db = client().await;
    db.execute(&format!("INSERT INTO {}.member(id) SELECT g FROM generate_series(1,1000) g", schema.0), &[]).await.unwrap();
    let node_before = filenode(&db, &schema.0).await;
    let positions_before: String =
        db.query_one(&format!("SELECT string_agg(ctid::text, ',' ORDER BY id) FROM {}.member", schema.0), &[]).await.unwrap().get(0);
    let mut after = before.clone();
    after["resources"]["Member"]["fields"]["score"] = json!({"ty":"Int"});
    let migration = Some(json!({"backfill":[{"resource":"Member","field":"score","value":7}]}));
    let report = plan(DB, &schema.0, &after, &migration).await.unwrap();
    let sql: Vec<&str> = report["steps"].as_array().unwrap().iter().map(|step| step["sql"].as_str().unwrap()).collect();
    assert!(sql.iter().all(|sql| !sql.starts_with("UPDATE")), "no row-by-row UPDATE is planned: {sql:?}");
    apply(DB, &schema.0, &after, &migration, report["digest"].as_str().unwrap()).await.unwrap();

    assert_eq!(filenode(&db, &schema.0).await, node_before, "the table file was not rewritten");
    let positions_after: String =
        db.query_one(&format!("SELECT string_agg(ctid::text, ',' ORDER BY id) FROM {}.member", schema.0), &[]).await.unwrap().get(0);
    assert_eq!(positions_after, positions_before, "no existing row was updated (an UPDATE would move its ctid)");
    let sevens: i64 = db.query_one(&format!("SELECT count(*) FROM {}.member WHERE score=7", schema.0), &[]).await.unwrap().get(0);
    assert_eq!(sevens, 1000, "every existing row reads the backfilled value");
    let default_left: i64 = db
        .query_one(
            "SELECT count(*) FROM pg_attrdef d JOIN pg_attribute a ON a.attrelid=d.adrelid AND a.attnum=d.adnum WHERE d.adrelid=($1||'.member')::regclass AND a.attname='score'",
            &[&schema.0],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(default_left, 0, "the backfill default is removed so new rows must state the value");
    assert!(
        db.execute(&format!("INSERT INTO {}.member(id) VALUES(5000)", schema.0), &[]).await.is_err(),
        "a required column still rejects a row without a value"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backfill_values_with_quotes_and_backslashes_are_stored_verbatim() {
    let schema = OwnedSchema::new();
    let before = facts();
    init(DB, &schema.0, &before).await.unwrap();
    let db = client().await;
    db.execute(&format!("INSERT INTO {}.member(id) VALUES(1)", schema.0), &[]).await.unwrap();
    let hostile = r"it's \n $1 ''; DROP TABLE member; --";
    let mut after = before.clone();
    after["resources"]["Member"]["fields"]["label"] = json!({"ty":"Text"});
    let migration = Some(json!({"backfill":[{"resource":"Member","field":"label","value":hostile}]}));
    let report = plan(DB, &schema.0, &after, &migration).await.unwrap();
    apply(DB, &schema.0, &after, &migration, report["digest"].as_str().unwrap()).await.unwrap();
    let stored: String = db.query_one(&format!("SELECT label FROM {}.member WHERE id=1", schema.0), &[]).await.unwrap().get(0);
    assert_eq!(stored, hostile);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blocked_migration_gives_up_at_the_lock_timeout_changes_nothing_and_can_be_retried() {
    let schema = OwnedSchema::new();
    let before = facts();
    init(DB, &schema.0, &before).await.unwrap();
    let db = client().await;
    db.execute(&format!("INSERT INTO {}.member(id) VALUES(1)", schema.0), &[]).await.unwrap();
    let mut after = before.clone();
    after["resources"]["Member"]["fields"]["score"] = json!({"ty":"Int"});
    let migration = Some(json!({"backfill":[{"resource":"Member","field":"score","value":7}]}));
    let report = plan(DB, &schema.0, &after, &migration).await.unwrap();
    let digest = report["digest"].as_str().unwrap().to_string();

    // A long-running reader holds ACCESS SHARE on the table, which an ACCESS EXCLUSIVE lock must wait for.
    let reader = client().await;
    reader.batch_execute(&format!("BEGIN; SELECT count(*) FROM {}.member", schema.0)).await.unwrap();
    let started = Instant::now();
    let error = apply(DB, &schema.0, &after, &migration, &digest).await.unwrap_err();
    assert_eq!(error["code"], "DB_LOCK", "{error}");
    assert!(started.elapsed() < Duration::from_secs(6), "the lock wait is bounded, took {:?}", started.elapsed());
    let columns: i64 = db
        .query_one(
            "SELECT count(*) FROM information_schema.columns WHERE table_schema=$1 AND table_name='member' AND column_name='score'",
            &[&schema.0],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(columns, 0, "the failed attempt left no partial change");

    reader.batch_execute("COMMIT").await.unwrap();
    apply(DB, &schema.0, &after, &migration, &digest).await.unwrap();
    let value: i64 = db.query_one(&format!("SELECT score FROM {}.member WHERE id=1", schema.0), &[]).await.unwrap().get(0);
    assert_eq!(value, 7, "the same acknowledged plan applies once the lock is free");
}

/// Real connection interruption while the migration holds its transaction and waits for a managed
/// table lock. Current `apply` takes all managed table locks before DDL, so this is deliberately not
/// a claim of interruption after a partially executed DDL sequence or of background chunk recovery.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminated_migration_backend_releases_locks_and_retries_acknowledged_plan() {
    // Unlike ordinary test reads, termination requires the explicit loopback-only guard as well.
    // Never terminate another test, remote database connection, or any backend picked by name alone.
    aip_test_support::validate_admin_url(DB).expect("backend interruption requires a dedicated loopback fixture");
    let schema = OwnedSchema::new();
    let mut before = facts();
    before["resources"]["Member"]["fields"]["note"] = json!({"ty":"Text?"});
    init(DB, &schema.0, &before).await.unwrap();
    let db = client().await;
    let endpoint = db.query_one("SELECT host(inet_server_addr()), inet_server_port(), current_database()::text", &[]).await.unwrap();
    aip_test_support::server_endpoint_is_dedicated_fixture(endpoint.get::<_, Option<String>>(0).as_deref(), endpoint.get::<_, i32>(1), DB)
        .expect("the connection must reach the dedicated fixture");
    assert!(endpoint.get::<_, String>(2).starts_with("aip_test_"));
    db.batch_execute(&format!("INSERT INTO {}.member(id,note) VALUES(1,'first'),(2,NULL)", schema.0)).await.unwrap();
    let snapshot_sql = format!("SELECT id,note FROM {}.member ORDER BY id", schema.0);
    let before_rows = vec![(1_i64, Some("first".to_owned())), (2, None)];
    let marker_sql = format!("SELECT facts_digest,structure_digest FROM {}.aip_migrate_meta WHERE singleton=true", schema.0);
    let old_marker = db.query_one(&marker_sql, &[]).await.unwrap();
    let old_marker = (old_marker.get::<_, String>(0), old_marker.get::<_, String>(1));
    let journal_sql = format!("SELECT count(*) FROM {}.aip_migrate_journal", schema.0);
    let journal_before: i64 = db.query_one(&journal_sql, &[]).await.unwrap().get(0);
    let mut after = before.clone();
    after["resources"]["Member"]["fields"]["score"] = json!({"ty":"Int"});
    let migration = Some(json!({"backfill":[{"resource":"Member","field":"score","value":7}]}));
    let acknowledged = plan(DB, &schema.0, &after, &migration).await.unwrap();
    let digest = acknowledged["digest"].as_str().unwrap().to_owned();

    let reader = client().await;
    let reader_pid: i32 = reader.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
    reader.batch_execute(&format!("BEGIN; SELECT count(*) FROM {}.member", schema.0)).await.unwrap();
    let application = format!("{}_interrupt", schema.0);
    let tagged_url = aip_test_support::database_url_with_option(DB, "application_name", &application);
    let (name, next_facts, directives, ack) = (schema.0.clone(), after.clone(), migration.clone(), digest.clone());
    let attempt = tokio::spawn(async move { apply(&tagged_url, &name, &next_facts, &directives, &ack).await });

    // Observe the actual target waiting behind this exact reader before the 2s lock timeout.
    let waiting = tokio::time::timeout(Duration::from_millis(1500), async {
        loop {
            if let Some(row) = db.query_opt("SELECT pid FROM pg_stat_activity WHERE datname=current_database() AND application_name=$1 AND $2=ANY(pg_blocking_pids(pid)) AND wait_event_type='Lock'", &[&application, &reader_pid]).await.unwrap() {
                break Some(row.get::<_, i32>(0));
            }
            if attempt.is_finished() { break None; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.ok().flatten();
    let terminated = if let Some(pid) = waiting {
        // Recheck all ownership and lock predicates in the termination statement itself;
        // wait for actual exit, not just acknowledgement that a signal was sent.
        db.query_opt("SELECT pg_terminate_backend(pid,1000) FROM pg_stat_activity WHERE pid=$1 AND datname=current_database() AND application_name=$2 AND $3=ANY(pg_blocking_pids(pid)) AND wait_event_type='Lock'", &[&pid, &application, &reader_pid]).await.unwrap().is_some_and(|row| row.get::<_, bool>(0))
    } else {
        false
    };
    let outcome = tokio::time::timeout(Duration::from_secs(6), attempt).await;
    reader.batch_execute("ROLLBACK").await.unwrap();
    assert!(
        terminated,
        "the explicitly marked migration backend was not terminated while blocked; ordinary lock timeout is not interruption evidence"
    );
    let error = outcome.expect("interrupted migration did not return").unwrap().unwrap_err();
    assert_eq!(error["code"], "DB_LOCK", "the managed-table lock transaction was interrupted: {error}");
    let remaining_backend: i64 = db
        .query_one("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND application_name=$1", &[&application])
        .await
        .unwrap()
        .get(0);
    assert_eq!(remaining_backend, 0, "the terminated connection cannot keep its transaction or locks");
    let columns: i64 = db
        .query_one(
            "SELECT count(*) FROM information_schema.columns WHERE table_schema=$1 AND table_name='member' AND column_name='score'",
            &[&schema.0],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(columns, 0, "no partial DDL survives the interrupted transaction");
    let actual_rows =
        db.query(&snapshot_sql, &[]).await.unwrap().into_iter().map(|row| (row.get(0), row.get(1))).collect::<Vec<(i64, Option<String>)>>();
    assert_eq!(actual_rows, before_rows, "no row/value changes survive interruption");
    let marker = db.query_one(&marker_sql, &[]).await.unwrap();
    assert_eq!((marker.get::<_, String>(0), marker.get::<_, String>(1)), old_marker);
    assert_eq!(db.query_one(&journal_sql, &[]).await.unwrap().get::<_, i64>(0), journal_before);
    preflight(DB, &schema.0, &before).await.unwrap();

    // The old schema is still usable after the interrupted connection. An independent write
    // must survive the fresh acknowledged-plan retry, rather than being overwritten or lost.
    db.batch_execute(&format!("INSERT INTO {}.member(id,note) VALUES(3,'after interruption')", schema.0)).await.unwrap();
    assert_eq!(plan(DB, &schema.0, &after, &migration).await.unwrap()["digest"], digest);
    let retried = apply(DB, &schema.0, &after, &migration, &digest).await.unwrap();
    assert_eq!(retried["ok"], true);
    let expected_rows = vec![(1_i64, Some("first".to_owned()), 7_i64), (2, None, 7), (3, Some("after interruption".to_owned()), 7)];
    let actual = db
        .query(&format!("SELECT id,note,score FROM {}.member ORDER BY id", schema.0), &[])
        .await
        .unwrap()
        .into_iter()
        .map(|row| (row.get(0), row.get(1), row.get(2)))
        .collect::<Vec<(i64, Option<String>, i64)>>();
    assert_eq!(actual, expected_rows, "fresh retry preserves every original value and independent old-schema write");
    preflight(DB, &schema.0, &after).await.unwrap();
    assert_eq!(db.query_one(&journal_sql, &[]).await.unwrap().get::<_, i64>(0), journal_before + 1);
    assert_eq!(apply(DB, &schema.0, &after, &migration, &digest).await.unwrap()["alreadyApplied"], true, "another retry replays the committed plan");
    assert_eq!(db.query_one(&journal_sql, &[]).await.unwrap().get::<_, i64>(0), journal_before + 1, "journal replay creates no duplicate entry");
    // Current contract drops the temporary backfill default. This is not proof of an old/new
    // writer compatibility window: after commit an old writer without score must fail.
    assert!(db.execute(&format!("INSERT INTO {}.member(id,note) VALUES(4,'old writer')", schema.0), &[]).await.is_err());
}
