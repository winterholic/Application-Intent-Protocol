#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Native PostgreSQL acceptance of the actual bounded product chunk path.
use aip_migrate::{
    apply,
    backfill_chunks::{self as chunk, Request},
    init, plan, preflight,
};
use serde_json::{Value, json};
use spike_v1_fixture::{Form, load_str};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

const DB: &str = aip_test_support::test_database_url!();
const ADMIN: &str = aip_test_support::test_admin_database_url!();
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    schema: String,
    sidecar: Option<String>,
    role: Option<String>,
}
impl Fixture {
    fn new() -> Self {
        Self { schema: format!("aip_chunk_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)), sidecar: None, role: None }
    }
    fn remember(&mut self, report: &Value) -> String {
        let sidecar = report["descriptor"]["progressSchema"].as_str().unwrap().to_owned();
        assert!(sidecar.starts_with("aip_backfill_") && sidecar.len() == 61 && sidecar.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
        self.sidecar = Some(sidecar.clone());
        sidecar
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let mut ddl = format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema);
        if let Some(s) = &self.sidecar {
            ddl += &format!("; DROP SCHEMA IF EXISTS {s} CASCADE");
        }
        let role = self.role.clone();
        let _ = std::thread::spawn(move || {
            let _ = std::process::Command::new("psql").args(["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", DB, "-c", &ddl]).output();
            if let Some(role) = role {
                let _ = std::process::Command::new("psql")
                    .args(["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", ADMIN, "-c", &format!("DROP ROLE IF EXISTS {role}")])
                    .output();
            }
        })
        .join();
    }
}
fn facts(ty: &str) -> Value {
    load_str(&format!("actor Member\nresource Member {{ fields {{ id: Id; note: Text?; score: {ty} }} rows read when id = actor expose read {{ select id,note,score; budget {{ rows 20; depth 1; deadline 1s; cost 100 }} }} }}"),Form::A).unwrap().execution
}
fn request() -> Request {
    Request { resource: "Member".into(), field: "score".into(), value: 7, max_rows: 2 }
}
async fn client(url: &str) -> tokio_postgres::Client {
    let (client, c) = tokio_postgres::connect(url, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(async move {
        let _ = c.await;
    });
    client
}
async fn journal(db: &tokio_postgres::Client, schema: &str) -> Value {
    db.query_one(&format!("SELECT jsonb_agg(to_jsonb(j) ORDER BY id) FROM {schema}.aip_migrate_journal j"), &[]).await.unwrap().get(0)
}
async fn rows(db: &tokio_postgres::Client, schema: &str) -> Value {
    db.query_one(&format!("SELECT jsonb_agg(jsonb_build_array(id,note,score) ORDER BY id) FROM {schema}.member"), &[]).await.unwrap().get(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_approval_and_identity_prevent_collision_and_unprivileged_progress_access() {
    aip_test_support::validate_database_url(DB).expect("ACL fixture requires dedicated explicit test DB");
    aip_test_support::validate_admin_url(DB).expect("ACL fixture requires loopback DB endpoint");
    aip_test_support::validate_admin_url(ADMIN).expect("ACL fixture requires dedicated explicit admin DB");
    assert_eq!(aip_test_support::endpoint(DB).unwrap(), aip_test_support::endpoint(ADMIN).unwrap());
    let mut fixture = Fixture::new();
    let schema = fixture.schema.clone();
    let facts = facts("Int?");
    let db = client(DB).await;
    init(DB, &schema, &facts).await.unwrap();
    db.batch_execute(&format!("INSERT INTO {schema}.member(id,note) VALUES(1,'original')")).await.unwrap();
    let before = journal(&db, &schema).await;
    let report = chunk::plan(DB, &schema, &facts, &request()).await.unwrap();
    let sidecar = fixture.remember(&report);
    let ack = report["digest"].as_str().unwrap();
    assert_eq!(report["requiresProvision"], true);
    assert_eq!(report["descriptor"]["approvedInfrastructureDdl"].as_array().unwrap().len(), 6);
    assert!(db.query_one("SELECT to_regnamespace($1) IS NULL", &[&sidecar]).await.unwrap().get::<_, bool>(0));
    let mut invalid = request();
    invalid.max_rows = 1001;
    assert_eq!(chunk::plan(DB, &schema, &facts, &invalid).await.unwrap_err()["code"], "BAD_BACKFILL");
    invalid = request();
    invalid.value = i64::MAX;
    assert_eq!(chunk::plan(DB, &schema, &facts, &invalid).await.unwrap_err()["code"], "BAD_BACKFILL");
    invalid = request();
    invalid.field = "note".into();
    assert_eq!(chunk::plan(DB, &schema, &facts, &invalid).await.unwrap_err()["code"], "BACKFILL_UNSUPPORTED");
    assert_eq!(chunk::start(DB, &schema, &facts, &request(), &"0".repeat(64)).await.unwrap_err()["code"], "PLAN_CHANGED");
    assert_eq!(chunk::step(DB, &schema, &facts, ack, "not-started", None).await.unwrap_err()["code"], "BACKFILL_NOT_STARTED");
    assert!(db.query_one("SELECT to_regnamespace($1) IS NULL", &[&sidecar]).await.unwrap().get::<_, bool>(0));
    db.batch_execute(&format!("CREATE SCHEMA {sidecar}; CREATE TABLE {sidecar}.sentinel(n bigint); INSERT INTO {sidecar}.sentinel VALUES(42)"))
        .await
        .unwrap();
    assert_eq!(chunk::plan(DB, &schema, &facts, &request()).await.unwrap_err()["code"], "BACKFILL_METADATA_MISMATCH");
    assert_eq!(chunk::start(DB, &schema, &facts, &request(), ack).await.unwrap_err()["code"], "BACKFILL_METADATA_MISMATCH");
    assert_eq!(db.query_one(&format!("SELECT n FROM {sidecar}.sentinel"), &[]).await.unwrap().get::<_, i64>(0), 42);
    db.batch_execute(&format!("DROP SCHEMA {sidecar} CASCADE")).await.unwrap();
    let provision = chunk::start(DB, &schema, &facts, &request(), ack).await.unwrap();
    assert_eq!(provision["alreadyProvisioned"], false);
    assert_eq!(provision["requiresExecutionPlan"], true);
    assert_eq!(chunk::start(DB, &schema, &facts, &request(), ack).await.unwrap()["alreadyProvisioned"], true);
    assert_eq!(chunk::step(DB, &schema, &facts, ack, "not-started", None).await.unwrap_err()["code"], "BACKFILL_NOT_STARTED");
    let rereview = chunk::plan(DB, &schema, &facts, &request()).await.unwrap();
    assert_ne!(rereview["digest"], ack);
    assert_eq!(rereview["requiresProvision"], false);
    assert_eq!(rereview["phase"], "execution");
    let ack = rereview["digest"].as_str().unwrap();
    assert_eq!(chunk::start(DB, &schema, &facts, &request(), ack).await.unwrap()["alreadyStarted"], false);
    assert_eq!(chunk::start(DB, &schema, &facts, &request(), ack).await.unwrap()["alreadyStarted"], true);
    let mut another = request();
    another.value = 8;
    assert_eq!(chunk::plan(DB, &schema, &facts, &another).await.unwrap_err()["code"], "BACKFILL_PLAN_CONFLICT");
    let role = format!("{}_reader", schema);
    let admin = client(ADMIN).await;
    // PostgreSQL supplies a fresh synthetic credential for the restricted test role.
    // UUID text is safe in a quoted SQL literal; never print or retain the credential.
    let password: String = admin.query_one("SELECT pg_catalog.gen_random_uuid()::text", &[]).await.unwrap().get(0);
    assert!(password.len() == 36 && password.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'));
    admin.batch_execute(&format!("CREATE ROLE {role} LOGIN NOSUPERUSER NOCREATEROLE NOCREATEDB PASSWORD '{password}'")).await.unwrap();
    fixture.role = Some(role.clone());
    db.batch_execute(&format!(
        "GRANT USAGE ON SCHEMA {schema} TO {role}; GRANT SELECT ON ALL TABLES IN SCHEMA {schema} TO {role}; GRANT UPDATE ON {schema}.member TO {role}"
    ))
    .await
    .unwrap();
    let nonowner = aip_test_support::database_url_for_user_with_password(DB, &role, &password);
    let outsider = client(&nonowner).await;
    let identity = outsider
        .query_one(
            "SELECT current_user::text, session_user::text, rolsuper, rolcreaterole, rolcreatedb FROM pg_roles WHERE rolname = current_user",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(identity.get::<_, String>(0), role);
    assert_eq!(identity.get::<_, String>(1), role);
    assert!(!identity.get::<_, bool>(2));
    assert!(!identity.get::<_, bool>(3));
    assert!(!identity.get::<_, bool>(4));
    assert_eq!(chunk::plan(&nonowner, &schema, &facts, &request()).await.unwrap_err()["code"], "BACKFILL_OWNER_REQUIRED");
    assert_eq!(chunk::status(&nonowner, &schema, &facts, ack, Some("first")).await.unwrap_err()["code"], "BACKFILL_OWNER_REQUIRED");
    assert_eq!(chunk::step(&nonowner, &schema, &facts, ack, "first", None).await.unwrap_err()["code"], "BACKFILL_OWNER_REQUIRED");
    assert_eq!(chunk::start(&nonowner, &schema, &facts, &request(), ack).await.unwrap_err()["code"], "BACKFILL_OWNER_REQUIRED");
    assert!(outsider.query_one(&format!("SELECT * FROM {sidecar}.jobs LIMIT 1"), &[]).await.is_err());
    assert!(outsider.batch_execute(&format!("INSERT INTO {sidecar}.jobs VALUES('forged','{{}}',0)")).await.is_err());
    assert!(outsider.batch_execute(&format!("UPDATE {sidecar}.jobs SET updated_rows=99")).await.is_err());
    assert_eq!(outsider.query_one(&format!("SELECT note FROM {schema}.member WHERE id=1"), &[]).await.unwrap().get::<_, String>(0), "original");
    assert_eq!(chunk::step(DB, &schema, &facts, ack, "wide", Some(3)).await.unwrap_err()["code"], "BAD_BACKFILL");
    db.batch_execute(&format!("GRANT USAGE ON SCHEMA {sidecar} TO {role}")).await.unwrap();
    assert_eq!(chunk::step(DB, &schema, &facts, ack, "drift", None).await.unwrap_err()["code"], "BACKFILL_METADATA_MISMATCH");
    db.batch_execute(&format!("REVOKE USAGE ON SCHEMA {sidecar} FROM {role}")).await.unwrap();
    db.batch_execute(&format!("ALTER TABLE {sidecar}.jobs ADD COLUMN drift bigint")).await.unwrap();
    assert_eq!(chunk::step(DB, &schema, &facts, ack, "catalog-drift", None).await.unwrap_err()["code"], "BACKFILL_METADATA_MISMATCH");
    assert_eq!(rows(&db, &schema).await, json!([[1, "original", null]]));
    assert_eq!(journal(&db, &schema).await, before);
    preflight(DB, &schema, &facts).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn indirect_compiled_policy_dependency_is_not_an_eligible_backfill() {
    let fixture = Fixture::new();
    let schema = fixture.schema.clone();
    let facts=load_str("actor Member\npredicate eligible(m: Member) = m.score != null\nresource Member { fields { id: Id; note: Text?; score: Int? } rows read when eligible(this) expose read { select id,note,score; budget { rows 20; depth 1; deadline 1s; cost 100 } } }",Form::A).unwrap().execution;
    assert!(facts["predicates"]["eligible"].is_object());
    init(DB, &schema, &facts).await.unwrap();
    let db = client(DB).await;
    db.batch_execute(&format!("INSERT INTO {schema}.member(id,note) VALUES(1,'would change visibility')")).await.unwrap();
    let before = journal(&db, &schema).await;
    assert_eq!(chunk::plan(DB, &schema, &facts, &request()).await.unwrap_err()["code"], "BACKFILL_UNSUPPORTED");
    assert_eq!(rows(&db, &schema).await, json!([[1, "would change visibility", null]]));
    assert_eq!(journal(&db, &schema).await, before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_chunks_preserve_existing_values_skip_locks_and_replay_same_key() {
    let mut fixture = Fixture::new();
    let schema = fixture.schema.clone();
    let expanded = facts("Int?");
    let contracted = facts("Int");
    init(DB, &schema, &expanded).await.unwrap();
    let db = client(DB).await;
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id,note,score) VALUES(1,'locked',NULL),(2,'two',NULL),(3,'three',NULL),(4,'existing',41),(5,'five',NULL)"
    ))
    .await
    .unwrap();
    let initial_journal = journal(&db, &schema).await;
    let report = chunk::plan(DB, &schema, &expanded, &request()).await.unwrap();
    fixture.remember(&report);
    let bootstrap = report["digest"].as_str().unwrap();
    chunk::start(DB, &schema, &expanded, &request(), bootstrap).await.unwrap();
    let execution = chunk::plan(DB, &schema, &expanded, &request()).await.unwrap();
    let ack = execution["digest"].as_str().unwrap().to_owned();
    chunk::start(DB, &schema, &expanded, &request(), &ack).await.unwrap();
    let migration = client(DB).await;
    migration.batch_execute(&format!("BEGIN; SELECT pg_advisory_xact_lock(1095323725,hashtext('{schema}'))")).await.unwrap();
    let started = std::time::Instant::now();
    assert_eq!(chunk::step(DB, &schema, &expanded, &ack, "excluded-by-migration", None).await.unwrap_err()["code"], "DB_LOCK");
    assert!(started.elapsed() < Duration::from_secs(6), "existing migration lock wait must be bounded");
    migration.batch_execute("ROLLBACK").await.unwrap();
    assert_eq!(chunk::status(DB, &schema, &expanded, &ack, Some("excluded-by-migration")).await.unwrap()["receipt"], Value::Null);
    let writer = client(DB).await;
    writer
        .batch_execute(&format!(
            "BEGIN; SELECT pg_advisory_xact_lock_shared(1095323725,hashtext('{schema}')); UPDATE {schema}.member SET score=99 WHERE id=1"
        ))
        .await
        .unwrap();
    let first = chunk::step(DB, &schema, &expanded, &ack, "first", None).await.unwrap();
    assert_eq!(first["updatedRows"], 2);
    assert_eq!(first["remainingNullsObserved"], Value::Null);
    assert_eq!(rows(&db, &schema).await, json!([[1, "locked", null], [2, "two", 7], [3, "three", 7], [4, "existing", 41], [5, "five", null]]));
    assert_eq!(chunk::step(DB, &schema, &expanded, &ack, "first", Some(2)).await.unwrap(), first);
    assert_eq!(chunk::step(DB, &schema, &expanded, &ack, "first", Some(1)).await.unwrap_err()["code"], "BACKFILL_KEY_MISMATCH");
    let (a, b) =
        tokio::join!(chunk::step(DB, &schema, &expanded, &ack, "concurrent", None), chunk::step(DB, &schema, &expanded, &ack, "concurrent", None));
    let a = a.unwrap();
    assert_eq!(b.unwrap(), a);
    assert_eq!(a["updatedRows"], 1);
    assert_eq!(a["totalUpdatedRows"], "3");
    assert_eq!(a["remainingNullsObserved"], true);
    let zero_locked = chunk::step(DB, &schema, &expanded, &ack, "locked-zero", None).await.unwrap();
    assert_eq!(zero_locked["updatedRows"], 0);
    assert_eq!(zero_locked["remainingNullsObserved"], true);
    assert_eq!(zero_locked["completionCertified"], false);
    writer.batch_execute("COMMIT").await.unwrap();
    let empty = chunk::step(DB, &schema, &expanded, &ack, "empty", None).await.unwrap();
    assert_eq!(empty["updatedRows"], 0);
    assert_eq!(empty["remainingNullsObserved"], false);
    assert_eq!(empty["completionCertified"], false);
    db.batch_execute(&format!("INSERT INTO {schema}.member(id,note) VALUES(6,'late-null')")).await.unwrap();
    assert_eq!(plan(DB, &schema, &contracted, &None).await.unwrap()["blocked"], true);
    assert_eq!(chunk::step(DB, &schema, &expanded, &ack, "empty", None).await.unwrap(), empty, "same step must never fill a new row");
    let catchup = chunk::step(DB, &schema, &expanded, &ack, "catchup", Some(1)).await.unwrap();
    assert_eq!(catchup["updatedRows"], 1);
    assert_eq!(catchup["totalUpdatedRows"], "4");
    assert_eq!(journal(&db, &schema).await, initial_journal, "progress never mutates migration journal");
    preflight(DB, &schema, &expanded).await.unwrap();
    let contraction = plan(DB, &schema, &contracted, &None).await.unwrap();
    assert_eq!(contraction["blocked"], false, "{contraction}");
    apply(DB, &schema, &contracted, &None, contraction["digest"].as_str().unwrap()).await.unwrap();
    assert!(preflight(DB, &schema, &expanded).await.is_err(), "old runtime must remain fenced by the current definition");
    preflight(DB, &schema, &contracted).await.unwrap();
    let stored = chunk::status(DB, &schema, &contracted, &ack, Some("catchup")).await.unwrap();
    assert_eq!(stored["currentDeployment"], false);
    assert_eq!(stored["receipt"], catchup);
    assert_eq!(chunk::step(DB, &schema, &contracted, &ack, "catchup", Some(1)).await.unwrap(), catchup);
    assert_eq!(chunk::step(DB, &schema, &contracted, &ack, "catchup", Some(2)).await.unwrap_err()["code"], "BACKFILL_KEY_MISMATCH");
    assert_eq!(chunk::step(DB, &schema, &contracted, &ack, "new-after-contract", None).await.unwrap_err()["code"], "PLAN_CHANGED");
    assert!(db.batch_execute(&format!("INSERT INTO {schema}.member(id,note) VALUES(7,'old writer')")).await.is_err());
    assert_eq!(
        rows(&db, &schema).await,
        json!([[1, "locked", 99], [2, "two", 7], [3, "three", 7], [4, "existing", 41], [5, "five", 7], [6, "late-null", 7]])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lost_progress_sidecar_cannot_reuse_an_old_execution_approval_or_step_key() {
    let mut fixture = Fixture::new();
    let schema = fixture.schema.clone();
    let facts = facts("Int?");
    init(DB, &schema, &facts).await.unwrap();
    let db = client(DB).await;
    db.batch_execute(&format!("INSERT INTO {schema}.member(id,note) VALUES(1,'one'),(2,'two')")).await.unwrap();
    let mut request = request();
    request.max_rows = 1;
    let bootstrap = chunk::plan(DB, &schema, &facts, &request).await.unwrap();
    let name = fixture.remember(&bootstrap);
    let provision = bootstrap["digest"].as_str().unwrap();
    chunk::start(DB, &schema, &facts, &request, provision).await.unwrap();
    let review = chunk::plan(DB, &schema, &facts, &request).await.unwrap();
    let ack = review["digest"].as_str().unwrap();
    let generation = review["descriptor"]["progressBinding"]["generation"].clone();
    chunk::start(DB, &schema, &facts, &request, ack).await.unwrap();
    let committed = chunk::step(DB, &schema, &facts, ack, "same-key", None).await.unwrap();
    assert_eq!(committed["updatedRows"], 1);
    let original = rows(&db, &schema).await;
    db.batch_execute(&format!("UPDATE {name}.binding SET generation=pg_catalog.gen_random_uuid()::text")).await.unwrap();
    assert_eq!(chunk::step(DB, &schema, &facts, ack, "same-key", None).await.unwrap_err()["code"], "BACKFILL_METADATA_MISMATCH");
    assert_eq!(rows(&db, &schema).await, original);
    db.execute(&format!("UPDATE {name}.binding SET generation=$1"), &[&generation.as_str().unwrap()]).await.unwrap();
    assert_eq!(chunk::step(DB, &schema, &facts, ack, "same-key", None).await.unwrap(), committed);
    db.batch_execute(&format!("DROP SCHEMA {name} CASCADE")).await.unwrap();
    assert_eq!(chunk::start(DB, &schema, &facts, &request, ack).await.unwrap_err()["code"], "PLAN_CHANGED");
    assert_eq!(chunk::step(DB, &schema, &facts, ack, "same-key", None).await.unwrap_err()["code"], "BACKFILL_NOT_STARTED");
    assert_eq!(chunk::status(DB, &schema, &facts, ack, Some("same-key")).await.unwrap_err()["code"], "BACKFILL_NOT_STARTED");
    assert!(db.query_one("SELECT to_regnamespace($1) IS NULL", &[&name]).await.unwrap().get::<_, bool>(0));
    let new_provision = chunk::plan(DB, &schema, &facts, &request).await.unwrap();
    assert_eq!(new_provision["phase"], "provision");
    chunk::start(DB, &schema, &facts, &request, new_provision["digest"].as_str().unwrap()).await.unwrap();
    let new_review = chunk::plan(DB, &schema, &facts, &request).await.unwrap();
    assert_ne!(new_review["descriptor"]["progressBinding"]["generation"], generation);
    assert_ne!(new_review["digest"], ack);
    assert_eq!(chunk::start(DB, &schema, &facts, &request, ack).await.unwrap_err()["code"], "PLAN_CHANGED");
    assert_eq!(chunk::step(DB, &schema, &facts, ack, "same-key", None).await.unwrap_err()["code"], "BACKFILL_NOT_STARTED");
    assert_eq!(
        chunk::step(DB, &schema, &facts, new_review["digest"].as_str().unwrap(), "same-key", None).await.unwrap_err()["code"],
        "BACKFILL_NOT_STARTED"
    );
    assert_eq!(db.query_one(&format!("SELECT count(*) FROM {name}.jobs"), &[]).await.unwrap().get::<_, i64>(0), 0);
    assert_eq!(rows(&db, &schema).await, original, "lost receipts must not re-run a previously committed step");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn receipt_requires_canonical_decimal_string_and_keeps_committed_rows() {
    let mut fixture = Fixture::new();
    let schema = fixture.schema.clone();
    let facts = facts("Int?");
    init(DB, &schema, &facts).await.unwrap();
    let db = client(DB).await;
    db.batch_execute(&format!("INSERT INTO {schema}.member(id,note) VALUES(1,'one'),(2,'two')")).await.unwrap();
    let mut req = request();
    req.max_rows = 1;
    let provision = chunk::plan(DB, &schema, &facts, &req).await.unwrap();
    let sidecar = fixture.remember(&provision);
    chunk::start(DB, &schema, &facts, &req, provision["digest"].as_str().unwrap()).await.unwrap();
    let execution = chunk::plan(DB, &schema, &facts, &req).await.unwrap();
    let ack = execution["digest"].as_str().unwrap();
    chunk::start(DB, &schema, &facts, &req, ack).await.unwrap();
    let committed = chunk::step(DB, &schema, &facts, ack, "one", None).await.unwrap();
    assert_eq!(committed["totalUpdatedRows"], "1");
    let original_rows = rows(&db, &schema).await;
    let original_journal = journal(&db, &schema).await;
    for malformed in [json!("01"), json!("+1"), json!("1 "), json!(1)] {
        db.execute(
            &format!(
                "UPDATE {sidecar}.receipts SET result=jsonb_set(result, '{{totalUpdatedRows}}', $1::jsonb) WHERE plan_digest=$2 AND step_key='one'"
            ),
            &[&malformed, &ack],
        )
        .await
        .unwrap();
        assert_eq!(chunk::status(DB, &schema, &facts, ack, Some("one")).await.unwrap_err()["code"], "BACKFILL_METADATA_MISMATCH");
        assert_eq!(chunk::step(DB, &schema, &facts, ack, "one", None).await.unwrap_err()["code"], "BACKFILL_METADATA_MISMATCH");
        assert_eq!(rows(&db, &schema).await, original_rows);
        assert_eq!(journal(&db, &schema).await, original_journal);
        assert_eq!(db.query_one(&format!("SELECT updated_rows FROM {sidecar}.jobs WHERE digest=$1"), &[&ack]).await.unwrap().get::<_, i64>(0), 1);
    }
    db.execute(&format!("UPDATE {sidecar}.receipts SET result=$1 WHERE plan_digest=$2 AND step_key='one'"), &[&committed, &ack]).await.unwrap();
    assert_eq!(chunk::status(DB, &schema, &facts, ack, Some("one")).await.unwrap()["receipt"], committed);
    assert_eq!(chunk::step(DB, &schema, &facts, ack, "one", None).await.unwrap(), committed);
    assert_eq!(rows(&db, &schema).await, original_rows);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_backend_interruption_rolls_back_rows_job_and_receipt_then_same_key_retries() {
    aip_test_support::validate_admin_url(DB).expect("termination requires dedicated explicit loopback test DB");
    let mut fixture = Fixture::new();
    let schema = fixture.schema.clone();
    let facts = facts("Int?");
    init(DB, &schema, &facts).await.unwrap();
    let db = client(DB).await;
    let endpoint = db.query_one("SELECT host(inet_server_addr()),inet_server_port(),current_database()::text", &[]).await.unwrap();
    aip_test_support::server_endpoint_is_dedicated_fixture(endpoint.get::<_, Option<String>>(0).as_deref(), endpoint.get::<_, i32>(1), DB)
        .expect("the connection must reach the dedicated fixture");
    assert!(endpoint.get::<_, String>(2).starts_with("aip_test_"));
    db.batch_execute(&format!("INSERT INTO {schema}.member(id,note) VALUES(1,'one'),(2,'two'),(3,'three')")).await.unwrap();
    let original = rows(&db, &schema).await;
    let report = chunk::plan(DB, &schema, &facts, &request()).await.unwrap();
    let name = fixture.remember(&report);
    let bootstrap = report["digest"].as_str().unwrap();
    chunk::start(DB, &schema, &facts, &request(), bootstrap).await.unwrap();
    let execution = chunk::plan(DB, &schema, &facts, &request()).await.unwrap();
    let ack = execution["digest"].as_str().unwrap().to_owned();
    chunk::start(DB, &schema, &facts, &request(), &ack).await.unwrap();
    let holder = client(DB).await;
    // Compatible with the step's ACCESS SHARE metadata lock; blocks only its receipt insertion.
    holder.batch_execute(&format!("BEGIN; LOCK TABLE {name}.receipts IN SHARE MODE")).await.unwrap();
    let blocker: i32 = holder.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
    let tag = format!("{schema}_kill");
    let url = aip_test_support::database_url_with_option(DB, "application_name", &tag);
    let (s, f, a) = (schema.clone(), facts.clone(), ack.clone());
    let runner = tokio::spawn(async move { chunk::step(&url, &s, &f, &a, "retry-me", None).await });
    let waiting=tokio::time::timeout(Duration::from_millis(1500),async {
        loop {
            if let Some(row)=db.query_opt("SELECT pid,query FROM pg_stat_activity WHERE datname=current_database() AND application_name=$1 AND $2=ANY(pg_blocking_pids(pid)) AND wait_event_type='Lock'",&[&tag,&blocker]).await.unwrap() {
                let query:String=row.get(1);
                if query.starts_with(&format!("INSERT INTO {name}.receipts")) { break row.get::<_,i32>(0); }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await;
    if let Ok(pid) = &waiting {
        assert_eq!(rows(&db, &schema).await, original, "uncommitted business changes are not visible");
        assert!(db.query_one("SELECT pg_terminate_backend($1)", &[pid]).await.unwrap().get::<_, bool>(0));
    }
    holder.batch_execute("ROLLBACK").await.unwrap();
    assert!(waiting.is_ok(), "exact tagged step must wait at receipt insertion after DML");
    assert!(runner.await.unwrap().is_err(), "terminated transaction cannot report committed progress");
    assert_eq!(rows(&db, &schema).await, original);
    let status = chunk::status(DB, &schema, &facts, &ack, Some("retry-me")).await.unwrap();
    assert_eq!(status["totalUpdatedRows"], "0");
    assert_eq!(status["receipt"], Value::Null);
    let retried = chunk::step(DB, &schema, &facts, &ack, "retry-me", None).await.unwrap();
    assert_eq!(retried["updatedRows"], 2);
    assert_eq!(retried["totalUpdatedRows"], "2");
    assert_eq!(chunk::step(DB, &schema, &facts, &ack, "retry-me", None).await.unwrap(), retried);
    assert_eq!(rows(&db, &schema).await, json!([[1, "one", 7], [2, "two", 7], [3, "three", null]]));
}
