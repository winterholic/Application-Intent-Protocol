//! Real PostgreSQL logical backup/restore of the native encryption candidate boundary.
//! Explicitly opt in: requires sibling disposable DBs and the real pg_dump/pg_restore tools.
//! This is not the public service activation gate, a provider/DR certification, or a PoC lookup test.
use aip_crypto::{cell::parse_header, provider::LocalProvider};
use aip_execution::encryption::{DekStore, Scope};
use aip_execution::{read_opener::StoreOpener, write_sealer::StoreSealer};
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{
    connect_with_url,
    opened::execute_opened,
    plan::{plan_read, Caller, Reject},
    sqlgen,
};
use spike_v3_write::{apply, bundle, Knobs};
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::Arc,
};
use tokio_postgres::Client;

const SOURCE_DB: &str = "aip_test_encryption_backup_src";
const RESTORE_DB: &str = "aip_test_encryption_backup_restore";
const OLD: &str = "fixture-old:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";
const NEW: &str = "fixture-new:CAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAg=";
const A: &str = "backup-canary-old-ref-9f2c";
const B: &str = "backup-canary-old-service-77d0";
const C: &str = "backup-canary-rotated-ref-41ab";
const D: &str = "backup-canary-rotated-service-c3e9";
const AFTER: &str = "backup-canary-post-restore-write";
const SOURCE: &str = r#"
resource Member { fields { id: Id } rows read when true }
actor Member
resource Project { fields { id: Id } rows read when true }
resource Secret {
  fields {
    id: Id
    owner: Member
    project: Project
    value: Text(1..100) encrypted(scope: project)
    note: Text(1..100)? encrypted(scope: service)
  }
  rows read when owner = actor
  field note read when owner = actor
  expose read {
    select id, value, note
    filter id.eq
    sort id
    budget { rows 10; depth 1; deadline 2s; cost 1000 }
  }
  expose create { allow owner = actor; fields owner, project, value, note }
  transition change { from true; allow owner = actor; patch value, note }
  expose apply change { target id; bulk maxRows 1 }
}
resource Label {
  fields { id: Id; tag: Text(1..100)? encrypted(scope: service, lookup: eq) }
  rows read when true
  expose create { allow actor != null; fields tag }
}
resource Profile {
  fields { id: Id; owner: Member; bio: Text(1..100) encrypted(scope: owner) }
  rows read when true
  expose create { allow actor != null; fields owner, bio }
}
"#;

fn old() -> LocalProvider {
    LocalProvider::from_spec(OLD, "fixture-old").unwrap()
}
fn new() -> LocalProvider {
    LocalProvider::from_spec(NEW, "fixture-new").unwrap()
}
fn retained() -> LocalProvider {
    LocalProvider::from_spec(&format!("{OLD},{NEW}"), "fixture-new").unwrap()
}
fn caller(actor_id: Option<i64>) -> Caller {
    Caller { actor_id, now: "2026-12-25T00:00:00Z".into() }
}

async fn guarded_connection(url: &str, expected: &str) -> Client {
    aip_test_support::validate_database_url(url).expect("isolated test DB DSN");
    let db = connect_with_url(url).await.expect("isolated PostgreSQL connection");
    let actual: String = db.query_one("SELECT current_database()", &[]).await.unwrap().get(0);
    assert_eq!(actual, expected, "must use the exact disposable fixture database");
    db
}

async fn assert_fresh(db: &Client) {
    let count: i64 = db
        .query_one("SELECT count(*)::bigint FROM pg_namespace WHERE nspname NOT LIKE 'pg_%' AND nspname NOT IN ('public','information_schema')", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(count, 0, "fixture database must start without user schemas");
    let count: i64 = db.query_one(
        "SELECT count(*)::bigint FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public' AND c.relkind IN ('r','p','v','m','S','f')",
        &[],
    ).await.unwrap().get(0);
    assert_eq!(count, 0, "fixture database must start without public objects");
}

async fn create(db: &mut Client, facts: &Value, knobs: &Knobs, id: &str, value: &str, note: &str) {
    let result = bundle(
        db,
        facts,
        &json!({"atomic":[{"create":"Secret","values":{"id":id,"owner":"1","project":"1","value":value,"note":note}}]}),
        &caller(Some(1)),
        knobs,
    )
    .await
    .unwrap();
    assert_eq!(result.created, 1);
}

fn read_query(id: Option<i64>) -> Value {
    let mut query = json!({"read":"Secret","select":["id","value","note"],"sort":[{"field":"id"}]});
    if let Some(id) = id {
        query["filter"] = json!([{"field":"id","op":"eq","value":id}]);
    }
    query
}

async fn read(
    db: &mut Client,
    facts: &Value,
    store: &DekStore,
    provider: LocalProvider,
    who: Option<i64>,
    id: Option<i64>,
) -> Result<Vec<Value>, Reject> {
    let plan = plan_read(facts, &read_query(id), &caller(who)).unwrap();
    execute_opened(db, &plan, &StoreOpener::new(store.clone(), provider)).await
}

async fn frames(db: &Client, deployment: &str) -> Vec<(i64, String, String)> {
    db.query(&format!("SELECT id,value,note FROM {deployment}.secret ORDER BY id"), &[])
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect()
}

async fn metadata(db: &Client, store: &DekStore) -> Vec<String> {
    let infra = store.infrastructure_schema();
    let mut out: Vec<String> = db
        .query(&format!("SELECT row_to_json(d)::text FROM {infra}.aip_encryption_deks d ORDER BY scope_kind,scope_id,version"), &[])
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.get(0))
        .collect();
    out.extend(
        db.query(&format!("SELECT row_to_json(s)::text FROM {infra}.aip_encryption_scopes s ORDER BY scope_kind,scope_id"), &[])
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.get::<_, String>(0)),
    );
    out
}

async fn assert_reads(db: &mut Client, facts: &Value, store: &DekStore, provider: LocalProvider) {
    let rows = read(db, facts, store, provider, Some(1), None).await.unwrap();
    assert_eq!(rows, vec![json!({"id":100,"value":A,"note":B}), json!({"id":101,"value":C,"note":D})]);
    for row in &rows {
        assert!(row.get("__aip_id").is_none() && row.get("__aip_scope").is_none());
    }
}

// Read the custom archive through the actual pg_restore (no database connection when producing SQL).
// A separate pipe writer avoids deadlock if the emitted SQL exceeds the OS pipe buffer.
// No dump or credentials are printed; the archive is held only in memory.
fn restore(args: &[&str], archive: &[u8]) -> Vec<u8> {
    let mut child = Command::new("pg_restore")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("real pg_restore required");
    let mut input = child.stdin.take().expect("archive input pipe");
    let bytes = archive.to_vec();
    let writer = std::thread::spawn(move || input.write_all(&bytes));
    let output = child.wait_with_output().expect("pg_restore exit");
    let sent = writer.join().expect("archive pipe writer");
    assert!(output.status.success(), "pg_restore failed (fixture-only output suppressed)");
    sent.expect("complete archive transfer");
    output.stdout
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "explicit native fixture: requires pg_dump/pg_restore and two fresh dedicated PostgreSQL databases"]
async fn encrypted_backup_restores_mixed_key_generations_and_policy_scope() {
    let dsn = aip_test_support::database_url();
    let restore_dsn = aip_test_support::database_url_for(RESTORE_DB);
    assert_ne!(dsn, restore_dsn, "the restore must not overwrite the original database");
    let mut source = guarded_connection(dsn, SOURCE_DB).await;
    let mut restored = guarded_connection(&restore_dsn, RESTORE_DB).await;
    assert_fresh(&source).await;
    assert_fresh(&restored).await;

    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    assert_eq!(spike_v1_fixture::sema::require_supported_runtime(&facts).unwrap_err().code, "DEF.ENCRYPTION_RUNTIME_UNAVAILABLE");
    let deployment = format!("aip_encbackup_{}", std::process::id());
    sqlgen::set_schema(&deployment);
    let store = DekStore::new(&deployment).unwrap();
    for statement in sqlgen::ddl(&facts).unwrap() {
        source.batch_execute(&statement).await.unwrap();
    }
    source.batch_execute(&store.ddl()).await.unwrap();
    source
        .batch_execute(&format!("INSERT INTO {deployment}.member(id) VALUES(1),(2); INSERT INTO {deployment}.project(id) VALUES(1)"))
        .await
        .unwrap();
    let service = Scope::service();
    let project = Scope::reference("Project", "1").unwrap();
    let tx = source.transaction().await.unwrap();
    let old_service = store.ensure_active_in(&tx, &service, &old()).await.unwrap();
    let old_project = store.ensure_active_in(&tx, &project, &old()).await.unwrap();
    tx.commit().await.unwrap();

    let old_knobs =
        Knobs { seal: Some(Arc::new(StoreSealer::new(store.clone(), old(), guarded_connection(dsn, SOURCE_DB).await))), ..Knobs::default() };
    create(&mut source, &facts, &old_knobs, "100", A, B).await;
    drop(old_knobs);

    // Move both scopes to a new DEK generation wrapped by a different KEK.
    let tx = source.transaction().await.unwrap();
    let new_service = store.promote_in(&tx, &service, 1, &new()).await.unwrap();
    let new_project = store.promote_in(&tx, &project, 1, &new()).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(new_service.epoch(), 2);
    assert_eq!(new_project.epoch(), 2);
    assert_eq!(old_service.version(), 1);
    assert_eq!(old_project.version(), 1);
    assert_eq!(new_service.dek().version(), 2);
    assert_eq!(new_project.dek().version(), 2);
    let new_knobs =
        Knobs { seal: Some(Arc::new(StoreSealer::new(store.clone(), new(), guarded_connection(dsn, SOURCE_DB).await))), ..Knobs::default() };
    create(&mut source, &facts, &new_knobs, "101", C, D).await;
    drop(new_knobs);
    assert_reads(&mut source, &facts, &store, retained()).await;

    let saved_frames = frames(&source, &deployment).await;
    assert_eq!(saved_frames.len(), 2);
    for (row, expected_ref, expected_service) in
        [(&saved_frames[0], &old_project, &old_service), (&saved_frames[1], new_project.dek(), new_service.dek())]
    {
        let ref_header = parse_header(&row.1).unwrap();
        let svc_header = parse_header(&row.2).unwrap();
        assert_eq!((ref_header.dek_id, ref_header.version), (expected_ref.id(), expected_ref.version()));
        assert_eq!((svc_header.dek_id, svc_header.version), (expected_service.id(), expected_service.version()));
        for canary in [A, B, C, D] {
            assert!(!row.1.contains(canary) && !row.2.contains(canary));
        }
    }
    let saved_metadata = metadata(&source, &store).await;
    assert_eq!(saved_metadata.len(), 6, "four DEKs and two scope epochs");
    let output = Command::new("pg_dump")
        .args([
            "--format=custom",
            "--no-owner",
            "--no-privileges",
            "--lock-wait-timeout=5s",
            "--schema",
            &deployment,
            "--schema",
            store.infrastructure_schema(),
            "--dbname",
            dsn,
        ])
        .stderr(Stdio::null())
        .output()
        .expect("real pg_dump required");
    assert!(output.status.success(), "pg_dump failed (fixture-only output suppressed)");
    let archive = output.stdout;
    assert!(archive.starts_with(b"PGDMP") && archive.len() > 1000, "actual nonempty PostgreSQL custom dump");
    let sql = restore(&["--file=-", "--no-owner", "--no-privileges"], &archive);
    let sql = std::str::from_utf8(&sql).expect("pg_restore emitted SQL");
    for canary in [A, B, C, D, OLD.split_once(':').unwrap().1, NEW.split_once(':').unwrap().1] {
        assert!(!sql.contains(canary), "backup emitted plaintext or a raw KEK");
    }
    assert!(sql.contains("aip_encryption_deks") && sql.contains("aip_encryption_scopes"));

    // Live KEK-only rewrap after the backup preserves all old cell bytes but permits a new-only ring.
    let tx = source.transaction().await.unwrap();
    store.rewrap_in(&tx, &service, old_service.id(), old_service.version(), &old(), &new()).await.unwrap();
    store.rewrap_in(&tx, &project, old_project.id(), old_project.version(), &old(), &new()).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(frames(&source, &deployment).await, saved_frames);
    assert_reads(&mut source, &facts, &store, new()).await;

    // Restore into a different real DB but preserve the original deployment and infrastructure schema names (AAD).
    restore(&["--exit-on-error", "--single-transaction", "--no-owner", "--no-privileges", "--dbname", &restore_dsn], &archive);
    assert_eq!(frames(&restored, &deployment).await, saved_frames);
    assert_eq!(metadata(&restored, &store).await, saved_metadata);
    assert_ne!(metadata(&source, &store).await, saved_metadata, "independent pre-rewrap backup");
    assert_reads(&mut restored, &facts, &store, retained()).await;
    // Plain unencrypted ID search locates each row, but only the right retained KEK can open it.
    assert_eq!(read(&mut restored, &facts, &store, old(), Some(1), Some(100)).await.unwrap()[0]["value"], json!(A));
    assert_eq!(read(&mut restored, &facts, &store, new(), Some(1), Some(101)).await.unwrap()[0]["value"], json!(C));
    assert_eq!(read(&mut restored, &facts, &store, new(), Some(1), Some(100)).await.unwrap_err().code, "WIRE.ENCRYPTION_CORRUPTED");
    assert_eq!(read(&mut restored, &facts, &store, old(), Some(1), Some(101)).await.unwrap_err().code, "WIRE.ENCRYPTION_CORRUPTED");
    // Row authorization happens before attempting decryption, even if the caller lacks the required old KEK.
    for actor in [Some(2), None] {
        assert!(read(&mut restored, &facts, &store, new(), actor, None).await.unwrap().is_empty());
    }
    let blocked_filter = json!({"read":"Secret","select":["id"],"filter":[{"field":"value","op":"eq","value":A}]});
    assert_eq!(
        plan_read(&facts, &blocked_filter, &caller(Some(1))).err().expect("encrypted search is not enabled").code,
        "WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE"
    );
    let blocked_sort = json!({"read":"Secret","select":["id"],"sort":[{"field":"value"}]});
    assert_eq!(
        plan_read(&facts, &blocked_sort, &caller(Some(1))).err().expect("encrypted sort is not enabled").code,
        "WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE"
    );

    // Supported existing native mutation path on restored rows; outsider denied with zero effect.
    let restored_knobs = Knobs {
        seal: Some(Arc::new(StoreSealer::new(store.clone(), retained(), guarded_connection(&restore_dsn, RESTORE_DB).await))),
        ..Knobs::default()
    };
    let request = json!({"apply":"Secret.change","target":{"ids":["100"]},"values":{"value":AFTER}});
    assert!(apply(&mut restored, &facts, &request, &caller(Some(2)), &restored_knobs).await.is_err());
    assert_eq!(frames(&restored, &deployment).await, saved_frames);
    let changed = apply(&mut restored, &facts, &request, &caller(Some(1)), &restored_knobs).await.unwrap();
    assert_eq!(changed.changed.len(), 1);
    let after = read(&mut restored, &facts, &store, retained(), Some(1), Some(100)).await.unwrap();
    assert_eq!(after[0]["value"], json!(AFTER));
    assert_eq!(after[0]["note"], json!(B));
    let current = frames(&restored, &deployment).await;
    let header = parse_header(&current[0].1).unwrap();
    assert_eq!((header.dek_id, header.version), (new_project.dek().id(), new_project.dek().version()));
    assert_eq!(current[1], saved_frames[1]);
    for request in [
        json!({"atomic":[{"create":"Label","values":{"id":"1","tag":"lookup-disabled"}}]}),
        json!({"atomic":[{"create":"Profile","values":{"id":"1","owner":"1","bio":"owner-scope-disabled"}}]}),
    ] {
        assert_eq!(
            bundle(&mut restored, &facts, &request, &caller(Some(1)), &restored_knobs).await.unwrap_err().code,
            "WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE"
        );
    }
    assert_eq!(frames(&source, &deployment).await, saved_frames, "restoring and writing other DB left source untouched");
    assert_eq!(spike_v1_fixture::sema::require_supported_runtime(&facts).unwrap_err().code, "DEF.ENCRYPTION_RUNTIME_UNAVAILABLE");
    println!(
        "actual logical backup bytes={}, restored 2 encrypted rows / 4 DEKs / 2 scopes, authorized ID-filter read and wrong-key refusal verified; encrypted-value lookup refused",
        archive.len()
    );
    // Harness owns and discards the two pre-created dedicated databases, never another database.
}
