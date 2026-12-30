//! Explicit native-only OPS-03 transaction interruption after a real ALTER TABLE rewrite.
//! The test-only ddl_command_end hook is reached after PostgreSQL has rewritten the table,
//! but before the ALTER returns or the migration transaction commits. This is not a claim
//! of interruption midway through physical copying or resumable/chunked migration.
use aip_migrate::{apply, init, plan, preflight};
use serde_json::json;
use spike_v1_fixture::{Form, load_str};
use std::time::Duration;

const DB: &str = aip_test_support::test_database_url!();
const ROWS: i64 = 2_000_000;
const LOCK_NAMESPACE: i32 = 1364286788;

struct Fixture {
    schema: String,
    hook_schema: String,
    trigger: String,
}
impl Fixture {
    fn new() -> Self {
        let id = std::process::id();
        Self { schema: format!("aip_midddl_{id}"), hook_schema: format!("aip_midddl_hook_{id}"), trigger: format!("aip_midddl_event_{id}") }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let sql = format!(
            "DROP EVENT TRIGGER IF EXISTS {}; DROP SCHEMA IF EXISTS {} CASCADE; DROP SCHEMA IF EXISTS {} CASCADE",
            self.trigger, self.hook_schema, self.schema
        );
        let _ = std::thread::spawn(move || {
            let _ = std::process::Command::new("psql").args(["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", DB, "-c", &sql]).output();
        })
        .join();
    }
}

async fn client() -> tokio_postgres::Client {
    let (client, connection) = tokio_postgres::connect(DB, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(async move {
        let _ = connection.await;
    });
    client
}

async fn intact_rows(db: &tokio_postgres::Client, schema: &str, n: i64) {
    let row = db
        .query_one(
            &format!("SELECT count(*), min(id), max(id), count(*) FILTER (WHERE score::text IS DISTINCT FROM id::text) FROM {schema}.member"),
            &[],
        )
        .await
        .unwrap();
    assert_eq!(
        (row.get::<_, i64>(0), row.get::<_, i64>(1), row.get::<_, i64>(2), row.get::<_, i64>(3)),
        (n, 1, n, 0),
        "full original IDs and values must survive"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "explicit isolated PostgreSQL superuser fixture; deterministic real 2m-row DDL rewrite interruption"]
async fn terminate_exact_migration_while_rewritten_ddl_is_still_active_then_retry() {
    // Both strict fixture DSN and loopback/admin safety guard, before any event trigger or termination.
    aip_test_support::validate_admin_url(DB).expect("interruption requires a dedicated loopback fixture");
    let fixture = Fixture::new();
    let db = client().await;
    let endpoint = db.query_one("SELECT host(inet_server_addr()), inet_server_port(), current_database()::text", &[]).await.unwrap();
    aip_test_support::server_endpoint_is_dedicated_fixture(endpoint.get::<_, Option<String>>(0).as_deref(), endpoint.get::<_, i32>(1), DB)
        .expect("the connection must reach the dedicated fixture");
    assert_eq!(endpoint.get::<_, String>(2), "aip_test_ops03_midddl", "only the explicitly named disposable database may install this event trigger");
    let schema = &fixture.schema;
    let mut before = load_str(include_str!("../../../product/examples/default-starter/app.aip"), Form::A).unwrap().execution;
    before["resources"]["Member"]["fields"]["score"] = json!({"ty":"Text?"});
    init(DB, schema, &before).await.unwrap();
    db.execute(&format!("INSERT INTO {schema}.member(id,score) SELECT g,g::text FROM generate_series(1,{ROWS}) g"), &[]).await.unwrap();
    intact_rows(&db, schema, ROWS).await;
    let relation = format!("{schema}.member");
    let catalog_sql = "SELECT c.oid,pg_relation_filenode(c.oid),format_type(a.atttypid,a.atttypmod) FROM pg_class c JOIN pg_attribute a ON a.attrelid=c.oid WHERE c.oid=to_regclass($1) AND a.attname='score' AND NOT a.attisdropped";
    let old = db.query_one(catalog_sql, &[&relation]).await.unwrap();
    let (oid, old_file, old_type) = (old.get::<_, u32>(0), old.get::<_, u32>(1), old.get::<_, String>(2));
    assert_eq!(old_type, "text");
    let marker_sql = format!("SELECT facts_digest,structure_digest FROM {schema}.aip_migrate_meta WHERE singleton=true");
    let old = db.query_one(&marker_sql, &[]).await.unwrap();
    let old_marker = (old.get::<_, String>(0), old.get::<_, String>(1));
    let journal_sql = format!("SELECT count(*) FROM {schema}.aip_migrate_journal");
    let journal_before = db.query_one(&journal_sql, &[]).await.unwrap().get::<_, i64>(0);
    let mut after = before.clone();
    after["resources"]["Member"]["fields"]["score"] = json!({"ty":"Int?"});
    let conversion = Some(json!({"convert":[{"resource":"Member","field":"score","to":"Int?"}]}));
    let report = plan(DB, schema, &after, &conversion).await.unwrap();
    let ack = report["digest"].as_str().unwrap().to_owned();
    // Identifier quoting is an implementation detail of the planner. Select exactly the
    // expected conversion step (only normalized for this identification), then retain the
    // actual acknowledged SQL bytes for both pg_stat_activity and termination checks.
    let expected_sql = format!("ALTER TABLE {schema}.member ALTER COLUMN score TYPE bigint USING (score::text::bigint)");
    let matching = report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|step| step["sql"].as_str())
        .filter(|sql| sql.replace('"', "") == expected_sql)
        .collect::<Vec<_>>();
    assert_eq!(matching.len(), 1, "expected one exact acknowledged ALTER conversion: {}", report["steps"]);
    let sql = matching[0].to_owned();

    // Database-wide event hook is intentionally scoped to this disposable DB, unique tagged
    // application, and exact relation/object. It is outside the managed schema. The check
    // is inside the migration backend's transaction: new type and changed physical file
    // must both already exist before it can take the fixture lock. No production hook.
    let application = format!("{schema}_interrupt");
    let hook = &fixture.hook_schema;
    let event = &fixture.trigger;
    db.batch_execute(&format!(r#"
      CREATE SCHEMA {hook};
      CREATE FUNCTION {hook}.hold_rewritten_ddl() RETURNS event_trigger
      LANGUAGE plpgsql SET search_path=pg_catalog AS $func$
      DECLARE new_type text; new_file oid;
      BEGIN
        IF current_setting('application_name') <> '{application}' THEN RETURN; END IF;
        IF NOT EXISTS (SELECT 1 FROM pg_event_trigger_ddl_commands() WHERE classid='pg_class'::regclass AND objid={oid}::oid AND command_tag='ALTER TABLE') THEN RETURN; END IF;
        SELECT format_type(a.atttypid,a.atttypmod),pg_relation_filenode(a.attrelid)
          INTO new_type,new_file FROM pg_attribute a WHERE a.attrelid={oid}::oid AND a.attname='score' AND NOT a.attisdropped;
        IF new_type IS DISTINCT FROM 'bigint' OR new_file IS NULL OR new_file={old_file}::oid THEN
          RAISE EXCEPTION 'expected rewritten catalog and changed relfilenode';
        END IF;
        RAISE LOG 'OPS03 fixture proved rewritten DDL: schema=% pid=% type=% old_filenode=% new_filenode=%', '{schema}', pg_backend_pid(), new_type, {old_file}, new_file;
        PERFORM pg_advisory_xact_lock({LOCK_NAMESPACE},hashtext('{schema}'));
      END
      $func$;
      CREATE EVENT TRIGGER {event} ON ddl_command_end WHEN TAG IN ('ALTER TABLE') EXECUTE FUNCTION {hook}.hold_rewritten_ddl();
    "#)).await.unwrap();
    let blocker = client().await;
    let blocker_pid = blocker.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get::<_, i32>(0);
    blocker.query_one("SELECT pg_advisory_lock($1,hashtext($2))", &[&LOCK_NAMESPACE, &schema]).await.unwrap();
    let tagged = aip_test_support::database_url_with_option(DB, "application_name", &application);
    let (s, next, dir, ack_attempt) = (schema.clone(), after.clone(), conversion.clone(), ack.clone());
    let attempt = tokio::spawn(async move { apply(&tagged, &s, &next, &dir, &ack_attempt).await });

    // Real active ALTER query, granted AccessExclusive on exact relation, and exact
    // advisory blocker MUST coexist. An ordinary lock timeout or before-DDL block
    // cannot satisfy this predicate. Recheck all predicates in termination SQL itself.
    let waiting=tokio::time::timeout(Duration::from_secs(19),async {
        loop {
            let row=db.query_opt("SELECT a.pid,a.query,a.wait_event FROM pg_stat_activity a WHERE a.datname=current_database() AND a.application_name=$1 AND a.query=$2 AND a.state='active' AND a.wait_event_type='Lock' AND a.wait_event='advisory' AND $3=ANY(pg_blocking_pids(a.pid)) AND EXISTS (SELECT 1 FROM pg_locks l WHERE l.pid=a.pid AND l.relation=$4 AND l.mode='AccessExclusiveLock' AND l.granted)",&[&application,&sql,&blocker_pid,&oid]).await.unwrap();
            if let Some(row)=row { break Some((row.get::<_,i32>(0),row.get::<_,String>(1),row.get::<_,String>(2))); }
            if attempt.is_finished(){break None;}
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.ok().flatten();
    let terminated = if let Some((pid, query, wait)) = waiting {
        println!(
            "observed active rewritten ALTER pid={pid}, query={query}, wait={wait}, granted AccessExclusive relation={oid}, exact blocker={blocker_pid}"
        );
        db.query_opt("SELECT pg_terminate_backend(a.pid,1000) FROM pg_stat_activity a WHERE a.pid=$1 AND a.datname=current_database() AND a.application_name=$2 AND a.query=$3 AND a.state='active' AND a.wait_event_type='Lock' AND a.wait_event='advisory' AND $4=ANY(pg_blocking_pids(a.pid)) AND EXISTS (SELECT 1 FROM pg_locks l WHERE l.pid=a.pid AND l.relation=$5 AND l.mode='AccessExclusiveLock' AND l.granted)",&[&pid,&application,&sql,&blocker_pid,&oid]).await.unwrap().is_some_and(|row|row.get::<_,bool>(0))
    } else {
        false
    };
    let outcome = tokio::time::timeout(Duration::from_secs(6), attempt).await;
    let released = blocker.query_one("SELECT pg_advisory_unlock($1,hashtext($2))", &[&LOCK_NAMESPACE, &schema]).await.unwrap().get::<_, bool>(0);
    assert!(released, "fixture advisory lock released");
    assert!(terminated, "must terminate exact backend while rewritten DDL is blocked inside the end hook");
    let error = outcome.expect("terminated migration must return").unwrap().unwrap_err();
    assert_eq!(error["code"], "MIGRATION_FAILED", "actual DDL connection interruption: {error}");
    assert_eq!(
        db.query_one("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND application_name=$1", &[&application])
            .await
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    db.batch_execute(&format!("DROP EVENT TRIGGER {event}; DROP SCHEMA {hook} CASCADE")).await.unwrap();
    let old = db.query_one(catalog_sql, &[&relation]).await.unwrap();
    assert_eq!(
        (old.get::<_, u32>(0), old.get::<_, u32>(1), old.get::<_, String>(2)),
        (oid, old_file, "text".to_owned()),
        "rollback restores old catalog and exact original physical relation"
    );
    intact_rows(&db, schema, ROWS).await;
    let marker = db.query_one(&marker_sql, &[]).await.unwrap();
    assert_eq!((marker.get::<_, String>(0), marker.get::<_, String>(1)), old_marker);
    assert_eq!(db.query_one(&journal_sql, &[]).await.unwrap().get::<_, i64>(0), journal_before);
    preflight(DB, schema, &before).await.unwrap();
    // An independent old-schema write is possible after rollback and must survive same-ack retry.
    db.execute(&format!("INSERT INTO {schema}.member(id,score) VALUES($1,$2)"), &[&(ROWS + 1), &(ROWS + 1).to_string()]).await.unwrap();
    assert_eq!(plan(DB, schema, &after, &conversion).await.unwrap()["digest"], ack);
    assert_eq!(apply(DB, schema, &after, &conversion, &ack).await.unwrap()["ok"], true);
    let new = db.query_one(catalog_sql, &[&relation]).await.unwrap();
    assert_eq!(new.get::<_, u32>(0), oid);
    assert_ne!(new.get::<_, u32>(1), old_file);
    assert_eq!(new.get::<_, String>(2), "bigint");
    intact_rows(&db, schema, ROWS + 1).await;
    preflight(DB, schema, &after).await.unwrap();
    let marker = db.query_one(&marker_sql, &[]).await.unwrap();
    assert_eq!(marker.get::<_, String>(0), report["newDigest"].as_str().unwrap());
    assert_eq!(db.query_one(&journal_sql, &[]).await.unwrap().get::<_, i64>(0), journal_before + 1);
    let stored = db
        .query_one(&format!("SELECT plan_digest FROM {schema}.aip_migrate_journal ORDER BY id DESC LIMIT 1"), &[])
        .await
        .unwrap()
        .get::<_, String>(0);
    assert_eq!(stored, ack);
    assert_eq!(apply(DB, schema, &after, &conversion, &ack).await.unwrap()["alreadyApplied"], true);
    assert_eq!(db.query_one(&journal_sql, &[]).await.unwrap().get::<_, i64>(0), journal_before + 1);
    println!(
        "actual interrupted rewritten DDL rolled back to text/filenode {old_file}; all {ROWS} original values intact; same ack retried, bigint and {} rows, one journal entry",
        ROWS + 1
    );
}
