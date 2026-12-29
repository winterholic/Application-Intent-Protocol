//! Positive ordinary calibration-stream lifecycle using real PostgreSQL, a
//! freshly restarted transport and fresh SDK consumer processes. Event writes
//! use the actual store in a caller transaction, not a managed worker job.
use aip_definition::{digest, load_str, Form};
use aip_execution::events::Store as EventStore;
use aip_read::{id_wire::IdWire, sqlgen};
use aip_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, Server, ServerOptions, WorkerLang},
};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

const DB: &str = aip_test_support::test_database_url!();
const APP: &str = include_str!("fixtures/ordinary-event-watermark/calibration.aip");
const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ordinary-event-watermark");
const STREAM: &str = "calibration_updates";
const ISSUER: &str = "calibration-fixture";
const SUBJECT: &str = "operator";
const LANGUAGES: [&str; 2] = ["ts", "py"];

struct FixtureAuth {
    schema: String,
    issued_at: i64,
}

impl Authenticator for FixtureAuth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            if token != SUBJECT {
                return Err(AuthError::BadSignature);
            }
            let grant = DurablePrincipal {
                issuer: ISSUER.into(),
                subject: SUBJECT.into(),
                actor_id: 1,
                issued_at: self.issued_at,
                min_iat: 0,
            };
            self.verify_durable(&grant).await?;
            Session::new_durable(grant, self.issued_at + 600)
        })
    }

    fn verify_durable<'a>(
        &'a self,
        grant: &'a DurablePrincipal,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = aip_read::connect_owned_with_url(DB).await.map_err(|_| AuthError::Unavailable)?;
            let row = db
                .query_opt(
                    &format!("SELECT enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 AND actor_id=$3", self.schema),
                    &[&grant.issuer, &grant.subject, &grant.actor_id],
                )
                .await
                .map_err(|_| AuthError::Unavailable)?;
            if row.is_some_and(|row| row.get::<_, bool>(0) && row.get::<_, i64>(1) == grant.min_iat) {
                Ok(())
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}

struct Cleanup {
    schema: String,
    checkpoints: PathBuf,
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        let schema = self.schema.clone();
        let cleanup = std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = aip_read::connect_owned_with_url(DB).await {
                    let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                }
            });
        });
        let _ = cleanup.join();
        let _ = fs::remove_dir_all(&self.checkpoints);
    }
}

async fn serve(facts: &Value, schema: &str, issued_at: i64) -> Server {
    listen_with_infrastructure(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        DB.into(),
        Some(ReadExtensions { lang: WorkerLang::Node, dir: FIXTURE.into() }),
        ServerOptions::default(),
        false,
        Arc::new(FixtureAuth { schema: schema.into(), issued_at }),
        Some(DeploymentFence::new(schema.into(), digest(facts)).unwrap()),
        None,
        false,
        Infrastructure::default(),
    )
    .await
    .unwrap()
}

async fn stop(server: Server) {
    tokio::time::timeout(Duration::from_secs(30), server.shutdown()).await.expect("service shutdown deadline").unwrap();
}

fn payload(revision: i64, marker: &str) -> Value {
    json!({"instrument":"spectrometer","revision":revision,"marker":marker})
}

async fn commit_calibration(db: &mut tokio_postgres::Client, schema: &str, owner: &str, revision: i64, marker: &str) {
    let tx = db.transaction().await.unwrap();
    assert_eq!(
        tx.execute(&format!("UPDATE {schema}.instrument SET revision=$1,marker=$2 WHERE id=31"), &[&revision, &marker]).await.unwrap(),
        1
    );
    let cursor = EventStore::new(schema)
        .unwrap()
        .publish_in(&tx, owner, STREAM, &format!("calibration-{revision}"), payload(revision, marker))
        .await
        .unwrap();
    assert_eq!(cursor, revision.to_string());
    tx.commit().await.unwrap();
}

fn checkpoint(dir: &Path, lang: &str) -> PathBuf {
    dir.join(format!("{lang}.cursor"))
}

async fn consumer(lang: &str, server: &Server, binding: &Value, dir: &Path, action: &str, limit: u64) -> Value {
    let root = checkpoint(dir, lang);
    let mut command = if lang == "ts" {
        let mut c = Command::new("node");
        c.arg(format!("{FIXTURE}/consumer.mjs"));
        c
    } else {
        let mut c = Command::new("python3");
        c.args(["-I", &format!("{FIXTURE}/consumer.py")]);
        c
    };
    command
        .env("AIP_BASE", format!("http://{}", server.address))
        .env("AIP_TOKEN", SUBJECT)
        .env("AIP_BINDING", binding.to_string())
        .env("AIP_CHECKPOINT", root)
        .env("AIP_ACTION", action)
        .env("AIP_LIMIT", limit.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    tokio::task::spawn_blocking(move || {
        let mut child = command.spawn().expect("start SDK consumer");
        for _ in 0..200 {
            if child.try_wait().expect("poll SDK consumer").is_some() {
                let output = child.wait_with_output().expect("collect SDK consumer");
                assert!(output.status.success(), "SDK consumer process failed: {}", String::from_utf8_lossy(&output.stderr));
                return serde_json::from_slice::<Value>(&output.stdout).expect("SDK consumer JSON receipt");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = child.kill();
        let _ = child.wait();
        panic!("SDK consumer process exceeded 20s");
    })
    .await
    .unwrap()
}

fn page(after: &str, next: &str, revision: i64, marker: &str) -> Value {
    json!({"after":after,"cursor":next,"events":[{"cursor":next,"payload":payload(revision,marker)}]})
}

fn empty(cursor: &str) -> Value {
    json!({"after":cursor,"cursor":cursor,"events":[]})
}

fn state(revision: i64, marker: &str) -> Value {
    json!({"rows":[{"id":31,"revision":revision,"marker":marker}]})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ordinary_checkpoint_resumes_after_real_transport_restart_and_resyncs_without_skipping() {
    let schema = format!("aip_calibration_watermark_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let dir = std::env::temp_dir().join(format!("{schema}_{}", uuid::Uuid::new_v4()));
    fs::create_dir(&dir).unwrap();
    let _cleanup = Cleanup { schema: schema.clone(), checkpoints: dir.clone() };
    let facts = load_str(APP, Form::A).unwrap().execution;
    aip_migrate::init_with_wire(DB, &schema, &facts, "safe").await.unwrap();
    let mut db = aip_read::connect_owned_with_url(DB).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.aip_actors VALUES(1); INSERT INTO {schema}.instrument(id,revision,marker) VALUES(31,0,'unmeasured')"
    ))
    .await
    .unwrap();
    db.execute(
        &format!("INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES($1,$2,1)"),
        &[&ISSUER, &SUBJECT],
    )
    .await
    .unwrap();
    let issued_at: i64 = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let owner = digest(&json!([ISSUER, SUBJECT, 1, 0]));
    // Use the exact native descriptor builders, not hand-invented SDK metadata.
    let binding = json!({
        "fingerprint":aip_sdk_gen::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber),
        "idWire":"safe-number-v13","readDescriptors":aip_sdk_gen::read_descriptors(&facts),
        "operations":aip_sdk_gen::operation_descriptors(&facts)
    });
    let first = serve(&facts, &schema, issued_at).await;
    for lang in LANGUAGES {
        assert_eq!(consumer(lang, &first, &binding, &dir, "head", 1).await, json!({"cursor":"0"}), "{lang}");
        assert_eq!(consumer(lang, &first, &binding, &dir, "page", 1).await, empty("0"), "{lang}");
    }
    commit_calibration(&mut db, &schema, &owner, 1, "zeroed").await;
    commit_calibration(&mut db, &schema, &owner, 2, "aligned").await;
    for lang in LANGUAGES {
        assert_eq!(consumer(lang, &first, &binding, &dir, "page", 1).await, page("0", "1", 1, "zeroed"), "{lang}");
        assert_eq!(fs::read_to_string(checkpoint(&dir, lang)).unwrap(), "1");
    }
    stop(first).await;
    drop(db);

    // Real service shutdown, independently reopened database client and new
    // transport instance. A fresh SDK process has only its prior cursor file.
    let mut db = aip_read::connect_owned_with_url(DB).await.unwrap();
    commit_calibration(&mut db, &schema, &owner, 3, "verified").await;
    let second = serve(&facts, &schema, issued_at).await;
    for lang in LANGUAGES {
        assert_eq!(consumer(lang, &second, &binding, &dir, "page", 1).await, page("1", "2", 2, "aligned"), "{lang}");
        assert_eq!(consumer(lang, &second, &binding, &dir, "page", 1).await, page("2", "3", 3, "verified"), "{lang}");
        assert_eq!(consumer(lang, &second, &binding, &dir, "page", 1).await, empty("3"), "{lang}");
        assert_eq!(consumer(lang, &second, &binding, &dir, "state", 1).await, state(3, "verified"), "{lang}");
    }
    let store = EventStore::new(&schema).unwrap();
    assert_eq!(store.publish(&mut db, &owner, STREAM, "calibration-2", payload(2, "aligned")).await.unwrap(), "2");
    assert_eq!(store.head(&*db, &owner, STREAM).await.unwrap(), "3");
    commit_calibration(&mut db, &schema, &owner, 4, "rechecked").await;
    store.prune(&mut db, &owner, STREAM, "4").await.unwrap();

    // Retention overtakes a caller. The old checkpoint remains unchanged on
    // refusal; head (before state reread) is the explicit next checkpoint.
    for lang in LANGUAGES {
        assert_eq!(consumer(lang, &second, &binding, &dir, "page", 1).await, json!({"error":"WIRE.CURSOR_EXPIRED"}), "{lang}");
        assert_eq!(fs::read_to_string(checkpoint(&dir, lang)).unwrap(), "3");
        assert_eq!(consumer(lang, &second, &binding, &dir, "head", 1).await, json!({"cursor":"4"}), "{lang}");
    }
    commit_calibration(&mut db, &schema, &owner, 5, "accepted").await;
    for lang in LANGUAGES {
        assert_eq!(consumer(lang, &second, &binding, &dir, "state", 1).await, state(5, "accepted"), "{lang}");
        // Persist the head observed BEFORE the state refresh. The event
        // received during that refresh is intentionally replayed, not skipped.
        fs::write(checkpoint(&dir, lang), "4").unwrap();
        assert_eq!(consumer(lang, &second, &binding, &dir, "page", 1).await, page("4", "5", 5, "accepted"), "{lang}");
    }
    commit_calibration(&mut db, &schema, &owner, 6, "certified").await;
    for lang in LANGUAGES {
        assert_eq!(consumer(lang, &second, &binding, &dir, "page", 1).await, page("5", "6", 6, "certified"), "{lang}");
        assert_eq!(consumer(lang, &second, &binding, &dir, "page", 1).await, empty("6"), "{lang}");
        assert_eq!(fs::read_to_string(checkpoint(&dir, lang)).unwrap(), "6");
        assert_eq!(consumer(lang, &second, &binding, &dir, "state", 1).await, state(6, "certified"), "{lang}");
    }
    assert_eq!(store.head(&*db, &owner, STREAM).await.unwrap(), "6");
    let retained = store.scan(&*db, &owner, STREAM, "4", 10).await.unwrap();
    assert_eq!(retained.events.iter().map(|e| e.cursor.as_str()).collect::<Vec<_>>(), ["5", "6"]);
    assert_eq!(retained.next_cursor, "6");
    stop(second).await;
}
