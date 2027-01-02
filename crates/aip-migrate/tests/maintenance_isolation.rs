//! Ordinary approved operator actions must see the state published by the
//! previous holder of the maintenance lock, even with a RR DSN default.
use aip_migrate::{
    adopt, apply,
    backfill_chunks::{self as chunk, Request},
    bind_wire, creation,
    external::{Mapping, adopt_external, introspect, plan_external, snapshot},
    init, plan, preflight,
};
use serde_json::{Value, json};
use spike_v1_fixture::{Form, load_str};
use std::{
    future::Future,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

const DB: &str = aip_test_support::test_database_url!();
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    schema: String,
    claimed: Vec<String>,
    owned: Vec<(String, u32)>,
}
impl Fixture {
    async fn new() -> Self {
        aip_test_support::validate_database_url(DB).expect("requires explicit dedicated test database");
        let db = client(DB).await;
        let random: String = db.query_one("SELECT replace(gen_random_uuid()::text, '-', '')", &[]).await.unwrap().get(0);
        assert!(random.len() == 32 && random.bytes().all(|b| b.is_ascii_hexdigit()));
        let schema = format!("aip_maint_{random}");
        let mut fixture = Self { schema: schema.clone(), claimed: vec![], owned: vec![] };
        fixture.claim(&db, &schema).await;
        fixture
    }
    async fn claim(&mut self, db: &tokio_postgres::Client, name: &str) {
        assert!(name.starts_with("aip_") && name.len() <= 63 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
        assert!(!self.claimed.iter().any(|n| n == name));
        let absent: bool = db.query_one("SELECT to_regnamespace($1) IS NULL", &[&name]).await.unwrap().get(0);
        assert!(absent, "refusing pre-existing test namespace: {name}");
        self.claimed.push(name.to_string());
    }
    async fn record_created(&mut self, db: &tokio_postgres::Client, name: &str) {
        // Call only after the fixture's create/init/adoption/provision succeeded.
        assert!(self.claimed.iter().any(|n| n == name));
        assert!(!self.owned.iter().any(|(n, _)| n == name));
        let oid: u32 = db
            .query_one("SELECT oid FROM pg_namespace WHERE nspname=$1 AND nspowner=(SELECT oid FROM pg_roles WHERE rolname=current_user)", &[&name])
            .await
            .unwrap()
            .get(0);
        self.owned.push((name.to_string(), oid));
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let mut names = self.owned.clone();
        names.reverse();
        // A failed or ambiguous creation is not an owned object. Refuse to
        // remove a namespace that has since been replaced or changed owner.
        let ddl = names.iter().map(|(n,oid)| format!(
            "DO $$ BEGIN IF EXISTS (SELECT 1 FROM pg_namespace WHERE nspname='{n}' AND oid={oid}::oid AND nspowner=(SELECT oid FROM pg_roles WHERE rolname=current_user)) THEN EXECUTE 'DROP SCHEMA {n} CASCADE'; END IF; END $$"
        )).collect::<Vec<_>>().join("; ");
        if ddl.is_empty() {
            return;
        }
        let _ = std::thread::spawn(move || {
            let _ = std::process::Command::new("psql").args(["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", DB, "-c", &ddl]).output();
        })
        .join();
    }
}

fn facts() -> Value {
    load_str(
        "actor Member\nresource Member { fields { id: Id; note: Text?; score: Int? } rows read when id = actor expose read { select id,note,score; budget { rows 20; depth 1; deadline 1s; cost 100 } } }",
        Form::A,
    ).unwrap().execution
}
fn request() -> Request {
    Request { resource: "Member".into(), field: "score".into(), value: 7, max_rows: 2 }
}
fn acknowledgment(v: &Value) -> String {
    v["digest"].as_str().unwrap().to_owned()
}
async fn client(url: &str) -> tokio_postgres::Client {
    let (db, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(async move {
        let _ = connection.await;
    });
    db
}
fn rr_url(app: &str) -> String {
    let url = aip_test_support::database_url_with_option(DB, "options", r"-c default_transaction_isolation=repeatable\ read");
    aip_test_support::database_url_with_option(&url, "application_name", app)
}

// Both genuine product invocations reach the held database advisory key.
// Releasing it only after pg_stat_activity/pg_blocking_pids prove the wait
// makes the old snapshot deterministic; polling delay is not causal proof.
struct PairResult {
    observed: bool,
    results: [Result<Value, Value>; 2],
}
impl PairResult {
    fn any_created(&self, replay_flag: &str) -> bool {
        self.results.iter().any(|v| v.as_ref().is_ok_and(|v| v["ok"] == true && v[replay_flag] != true))
    }
    fn verified(self) -> [Value; 2] {
        assert!(self.observed, "both admitted operator invocations must actually wait on the held advisory lock");
        let [first, second] = self.results;
        [first.expect("first approved action"), second.expect("second approved action")]
    }
}
async fn pair<F, Fut>(schema: &str, action: F) -> PairResult
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<Value, Value>> + Send + 'static,
{
    let mut blocker = client(DB).await;
    let watch = client(DB).await;
    let prefix = format!("aip_maint_pair_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let apps = vec![format!("{prefix}_a"), format!("{prefix}_b")];
    let urls = [rr_url(&apps[0]), rr_url(&apps[1])];
    for (url, app) in urls.iter().zip(&apps) {
        let check = client(url).await;
        assert_eq!(check.query_one("SHOW application_name", &[]).await.unwrap().get::<_, String>(0), *app);
        assert_eq!(check.query_one("SHOW default_transaction_isolation", &[]).await.unwrap().get::<_, String>(0), "repeatable read");
        assert_eq!(check.query_one("SHOW transaction_isolation", &[]).await.unwrap().get::<_, String>(0), "repeatable read");
    }
    let blocker_pid: i32 = blocker.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
    let hold = blocker.transaction().await.unwrap();
    hold.execute("SELECT pg_advisory_xact_lock(1095323725, hashtext($1))", &[&schema]).await.unwrap();
    let a = tokio::spawn(action(urls[0].clone()));
    let b = tokio::spawn(action(urls[1].clone()));
    let observed = tokio::time::timeout(Duration::from_millis(1100), async {
        loop {
            let waiters: i64 = watch.query_one(
                "SELECT count(*) FROM pg_stat_activity WHERE application_name = ANY($1) AND wait_event_type='Lock' AND wait_event='advisory' AND $2=ANY(pg_blocking_pids(pid))",
                &[&apps, &blocker_pid],
            ).await.unwrap().get(0);
            if waiters == 2 { return; }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }).await;
    hold.commit().await.unwrap();
    let first = a.await.unwrap();
    let second = b.await.unwrap();
    PairResult { observed: observed.is_ok(), results: [first, second] }
}
fn one_replay(pair: &[Value; 2], field: &str) {
    assert!(pair.iter().all(|v| v["ok"] == true), "{pair:?}");
    assert_eq!(pair.iter().filter(|v| v[field] == true).count(), 1, "{field}: {pair:?}");
}
async fn count(db: &tokio_postgres::Client, table: &str) -> i64 {
    db.query_one(&format!("SELECT count(*) FROM {table}"), &[]).await.unwrap().get(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approved_migration_and_wire_binding_replay_follow_the_lock() {
    let mut fixture = Fixture::new().await;
    let schema = fixture.schema.clone();
    let schema = &schema;
    let old = facts();
    let db = client(DB).await;
    init(DB, schema, &old).await.unwrap();
    fixture.record_created(&db, schema).await;
    let binding = pair(schema, |url| {
        let schema = schema.clone();
        async move { bind_wire(&url, &schema, "decimal").await }
    })
    .await
    .verified();
    one_replay(&binding, "alreadyBound");
    assert_eq!(bind_wire(DB, schema, "safe").await.unwrap_err()["code"], "WIRE_MODE_MISMATCH");
    db.execute(&format!("INSERT INTO {schema}.member(id,note) VALUES(1,'preserved')"), &[]).await.unwrap();
    let mut new = old.clone();
    new["resources"]["Member"]["fields"]["extra"] = json!({"ty":"Text?"});
    let ack = acknowledgment(&plan(DB, schema, &new, &None).await.unwrap());
    let mut competing = old.clone();
    competing["resources"]["Member"]["fields"]["alternative"] = json!({"ty":"Text?"});
    let stale_ack = acknowledgment(&plan(DB, schema, &competing, &None).await.unwrap());
    let results = pair(schema, |url| {
        let (schema, new, ack) = (schema.clone(), new.clone(), ack.clone());
        async move { apply(&url, &schema, &new, &None, &ack).await }
    })
    .await
    .verified();
    one_replay(&results, "alreadyApplied");
    assert_eq!(count(&db, &format!("{schema}.aip_migrate_journal")).await, 2);
    assert_eq!(db.query_one(&format!("SELECT note FROM {schema}.member WHERE id=1"), &[]).await.unwrap().get::<_, String>(0), "preserved");
    preflight(DB, schema, &new).await.unwrap();
    assert_eq!(apply(DB, schema, &competing, &None, &stale_ack).await.unwrap_err()["code"], "PLAN_CHANGED");
    assert_eq!(count(&db, &format!("{schema}.aip_migrate_journal")).await, 2);
    // The documented repeated rollout remains valid when the original catalog is restored.
    let newer_ack = acknowledgment(&plan(DB, schema, &old, &None).await.unwrap());
    apply(DB, schema, &old, &None, &newer_ack).await.unwrap();
    assert_eq!(apply(DB, schema, &new, &None, &ack).await.unwrap()["ok"], true);
    // A -> B -> A -> B is explicitly legal, and uses the same plan digest.
    assert_eq!(count(&db, &format!("{schema}.aip_migrate_journal")).await, 4);
    preflight(DB, schema, &new).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn external_adoption_replays_without_business_ddl_or_extra_journal() {
    let mut fixture = Fixture::new().await;
    let schema = fixture.schema.clone();
    let source = format!("{schema}_src");
    let db = client(DB).await;
    fixture.claim(&db, &source).await;
    db.batch_execute(&format!(
        "CREATE SCHEMA {source}; CREATE TABLE {source}.sample(id bigint PRIMARY KEY, note text); INSERT INTO {source}.sample VALUES(1,'preserved')"
    ))
    .await
    .unwrap();
    fixture.record_created(&db, &source).await;
    let before = snapshot(&db, &source).await.unwrap();
    let draft = introspect(DB, &source).await.unwrap();
    let facts = load_str(draft["definition"].as_str().unwrap(), Form::A).unwrap().execution;
    let mapping: Mapping = serde_json::from_value(draft["mapping"].clone()).unwrap();
    let ack = acknowledgment(&plan_external(DB, &schema, &facts, &mapping, "decimal").await.unwrap());
    let result = pair(&schema, |url| {
        let (schema, facts, mapping, ack) = (schema.clone(), facts.clone(), mapping.clone(), ack.clone());
        async move { adopt_external(&url, &schema, &facts, &mapping, "decimal", &ack).await }
    })
    .await;
    if result.any_created("alreadyApplied") {
        fixture.record_created(&db, &schema).await;
    }
    let result = result.verified();
    one_replay(&result, "alreadyApplied");
    assert!(result.iter().filter(|v| v["alreadyApplied"] != true).all(|v| v["businessDDL"] == json!([])));
    assert_eq!(snapshot(&db, &source).await.unwrap(), before);
    assert_eq!(count(&db, &format!("{schema}.aip_migrate_journal")).await, 1);
    assert_eq!(db.query_one(&format!("SELECT note FROM {source}.sample WHERE id=1"), &[]).await.unwrap().get::<_, String>(0), "preserved");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prototype_marker_adoption_replays_without_losing_idempotency() {
    let mut fixture = Fixture::new().await;
    let schema = fixture.schema.clone();
    let schema = &schema;
    let facts = facts();
    let mut db = client(DB).await;
    let tx = db.transaction().await.unwrap();
    let (mut statements, _) = creation(schema, &facts).unwrap();
    statements.push(format!("CREATE TABLE {schema}.aip_idem (principal text NOT NULL, key text, request text NOT NULL, result jsonb NOT NULL, PRIMARY KEY (principal, key))"));
    for sql in &statements {
        tx.batch_execute(sql).await.unwrap();
    }
    tx.batch_execute(&format!("CREATE TABLE {schema}.aip_proto_meta (singleton boolean PRIMARY KEY CHECK(singleton),ddl_digest text NOT NULL,structure_digest text NOT NULL)")).await.unwrap();
    tx.batch_execute("SET LOCAL search_path TO pg_catalog").await.unwrap();
    let catalog: Value = serde_json::from_str(&spike_v2_read::catalog::relations_v1_text(&tx, schema).await.unwrap()).unwrap();
    let ddl = spike_v1_fixture::digest(&json!(statements));
    let structure = spike_v1_fixture::digest(&json!({"format":"prototype-catalog-v1","catalog":catalog}));
    tx.execute(&format!("INSERT INTO {schema}.aip_proto_meta VALUES(true,$1,$2)"), &[&ddl, &structure]).await.unwrap();
    tx.batch_execute(&format!("INSERT INTO {schema}.member(id,note) VALUES(42,'preserved'); INSERT INTO {schema}.aip_idem VALUES('actor:42:ids:decimal-string-v13','saved','request','{{\"saved\":true}}')")).await.unwrap();
    tx.commit().await.unwrap();
    fixture.record_created(&db, schema).await;
    let ack = acknowledgment(&adopt::plan_with_wire(DB, schema, &facts, "decimal").await.unwrap());
    let result = pair(schema, |url| {
        let (schema, facts, ack) = (schema.clone(), facts.clone(), ack.clone());
        async move { adopt::apply_with_wire(&url, &schema, &facts, &ack, "decimal").await }
    })
    .await
    .verified();
    one_replay(&result, "alreadyApplied");
    assert_eq!(count(&db, &format!("{schema}.aip_migrate_journal")).await, 1);
    assert_eq!(
        db.query_one(&format!("SELECT result FROM {schema}.aip_idem WHERE key='saved'"), &[]).await.unwrap().get::<_, Value>(0),
        json!({"saved":true})
    );
    assert_eq!(db.query_one(&format!("SELECT note FROM {schema}.member WHERE id=42"), &[]).await.unwrap().get::<_, String>(0), "preserved");
    preflight(DB, schema, &facts).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_backfill_provision_start_and_step_replay_follow_the_lock() {
    let mut fixture = Fixture::new().await;
    let schema = fixture.schema.clone();
    let facts = facts();
    let db = client(DB).await;
    init(DB, &schema, &facts).await.unwrap();
    fixture.record_created(&db, &schema).await;
    db.batch_execute(&format!("INSERT INTO {schema}.member(id,note) VALUES(1,'a'),(2,'b'),(3,'c')")).await.unwrap();
    let plan = chunk::plan(DB, &schema, &facts, &request()).await.unwrap();
    let sidecar = plan["descriptor"]["progressSchema"].as_str().unwrap().to_owned();
    fixture.claim(&db, &sidecar).await;
    let provision_ack = acknowledgment(&plan);
    let provision = pair(&schema, |url| {
        let (schema, facts, ack) = (schema.clone(), facts.clone(), provision_ack.clone());
        async move { chunk::start(&url, &schema, &facts, &request(), &ack).await }
    })
    .await;
    if provision.any_created("alreadyProvisioned") {
        fixture.record_created(&db, &sidecar).await;
    }
    let provision = provision.verified();
    one_replay(&provision, "alreadyProvisioned");
    let ack = acknowledgment(&chunk::plan(DB, &schema, &facts, &request()).await.unwrap());
    let starts = pair(&schema, |url| {
        let (schema, facts, ack) = (schema.clone(), facts.clone(), ack.clone());
        async move { chunk::start(&url, &schema, &facts, &request(), &ack).await }
    })
    .await
    .verified();
    one_replay(&starts, "alreadyStarted");
    let steps = pair(&schema, |url| {
        let (schema, facts, ack) = (schema.clone(), facts.clone(), ack.clone());
        async move { chunk::step(&url, &schema, &facts, &ack, "same-step", None).await }
    })
    .await
    .verified();
    assert_eq!(steps[0], steps[1]);
    assert_eq!(steps[0]["updatedRows"], 2);
    assert_eq!(steps[0]["totalUpdatedRows"], "2");
    assert_eq!(steps[0]["completionCertified"], false);
    assert_eq!(count(&db, &format!("{sidecar}.jobs")).await, 1);
    assert_eq!(count(&db, &format!("{sidecar}.receipts")).await, 1);
    assert_eq!(db.query_one(&format!("SELECT count(*) FROM {schema}.member WHERE score=7"), &[]).await.unwrap().get::<_, i64>(0), 2);
    assert_eq!(chunk::step(DB, &schema, &facts, &ack, "same-step", Some(1)).await.unwrap_err()["code"], "BACKFILL_KEY_MISMATCH");
    let second = chunk::step(DB, &schema, &facts, &ack, "next-step", None).await.unwrap();
    assert_eq!(second["updatedRows"], 1);
    assert_eq!(second["totalUpdatedRows"], "3");
    assert_eq!(second["completionCertified"], false);
    assert_eq!(count(&db, &format!("{sidecar}.receipts")).await, 2);
    preflight(DB, &schema, &facts).await.unwrap();
}
