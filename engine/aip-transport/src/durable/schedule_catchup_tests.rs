//! Actual managed schedule submission, with no listener or worker launch.
//! Independent neutral fixture: existing configured principal and product
//! admission/authorization/store, actual DB clock, bounded UTC selection.
use super::*;
use crate::auth::{AuthError, Authenticator, Session};
use crate::server::{DeploymentFence, ReadExtensions, ServerOptions, WorkerLang};
use crate::triggers::{Schedule, ServicePrincipal};
use std::{future::Future, path::PathBuf, pin::Pin};
use tokio_postgres::Transaction;

const DB: &str = aip_test_support::test_database_url!();
const SOURCE: &str = r#"
actor principal
operation job collectWindow {
  input { window: Text(1..20) }
  output { count: Int }
  allow actor != null
  effect none
  deadline 5s
  implementation "worker.collect"
}
"#;
struct Cleanup {
    schema: String,
    dir: PathBuf,
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ =
            std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema)]).output();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
struct FixtureAuth {
    schema: String,
}
impl Authenticator for FixtureAuth {
    fn verify_session<'a>(&'a self, _token: &'a str) -> Pin<Box<dyn Future<Output = std::result::Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async { Err(AuthError::BadSignature) })
    }
    fn verify_durable_in<'a>(
        &'a self,
        grant: &'a DurablePrincipal,
        tx: &'a Transaction<'_>,
    ) -> Pin<Box<dyn Future<Output = std::result::Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let row = tx
                .query_opt(
                    &format!("SELECT enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 AND actor_id=$3", self.schema),
                    &[&grant.issuer, &grant.subject, &grant.actor_id],
                )
                .await
                .map_err(|_| AuthError::Unavailable)?;
            if row.is_some_and(|r| r.get::<_, bool>(0) && r.get::<_, i64>(1) == grant.min_iat && grant.issued_at >= grant.min_iat) {
                Ok(())
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}
#[tokio::test]
async fn native_postgres_schedule_catches_up_bounded_slots_via_existing_service_admission() {
    let schema = format!("aip_schedule_catchup_{}", std::process::id());
    let dir = std::env::temp_dir().join(format!("aip-scheduled-collection-{}", std::process::id()));
    let _cleanup = Cleanup { schema: schema.clone(), dir: dir.clone() };
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("worker.mjs"), "export async function collect(input) { return {count:input.window.length}; }\n").unwrap();
    let facts = spike_v1_fixture::load_str(SOURCE, spike_v1_fixture::Form::A).unwrap().execution;
    let wire = IdWire::SafeNumber;
    aip_migrate::init_with_wire(DB, &schema, &facts, "safe").await.unwrap();
    let mut db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.aip_actors VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','collector',1)"
    ))
    .await
    .unwrap();
    let deployment = spike_v1_fixture::digest(&facts);
    let extensions = ReadExtensions { lang: WorkerLang::Node, dir }.validate(&facts, wire).unwrap();
    let principal = ServicePrincipal { issuer: "test".into(), subject: "collector".into(), tenant: None };
    let mut infrastructure = crate::infrastructure::Infrastructure::default();
    std::sync::Arc::get_mut(&mut infrastructure.triggers).expect("unshared fixture triggers").schedules.push(Schedule {
        name: "collection".into(),
        operation: "collectWindow".into(),
        cron: crate::schedule::Cron::parse("* * * * *", "UTC").unwrap().with_catch_up_limit(3).unwrap(),
        input: json!({"window":"recent"}),
        principal: principal.clone(),
        misfire_grace: Duration::from_secs(180),
    });
    let rt = Runtime {
        infrastructure,
        db_pool: Some(Arc::new(crate::pool::ConnectionPool::new(DB, crate::pool::PoolOptions::default()).unwrap())),
        admission: None,
        realtime_slots: tokio::sync::Semaphore::new(1),
        realtime_preauth: tokio::sync::Semaphore::new(1),
        object_slots: tokio::sync::Semaphore::new(1),
        db_url: DB.into(),
        broker: None,
        enable_file_uploads: false,
        fault_injection: false,
        extensions: Some(extensions),
        write_extensions: false,
        extension_slots: tokio::sync::Semaphore::new(1),
        principal_slots: crate::slots::PrincipalSlotSet::unlimited(),
        options: ServerOptions::default(),
        authenticator: Some(Arc::new(FixtureAuth { schema: schema.clone() })),
        deployment: Some(DeploymentFence::new(schema.clone(), deployment).unwrap()),
        otlp: None,
    };
    // No user can forge a configured schedule's protected input.
    let grant = service_grant(&*db, &schema, &principal).await.unwrap();
    let refused = handle(
        &mut *db,
        &rt,
        &facts,
        wire,
        "/jobs/enqueue",
        &json!({"operation":"collectWindow","input":{"window":"recent"},"key":"own-key","delayMs":0}),
        &grant,
    )
    .await;
    assert_eq!(refused["code"], "WIRE.ACCESS_DENIED");
    let first_before = rt.infrastructure.triggers.schedules[0].due_slots();
    assert_eq!(first_before.len(), 3);
    fire_schedules(&rt, &facts, wire, 0).await.unwrap();
    let first_after = rt.infrastructure.triggers.schedules[0].due_slots();
    // A real minute boundary can occur between observing and submitting.
    // The actual first sweep must contain exactly one chronological triple,
    // and that triple must be one of the two observed legitimate sets.
    let read_keys = || async {
        db.query(
            &format!(
                "SELECT idempotency_key FROM {schema}.aip_jobs WHERE idempotency_key LIKE 'schedule:collection:%' ORDER BY created_at,idempotency_key"
            ),
            &[],
        )
        .await
        .unwrap()
        .iter()
        .map(|r| r.get::<_, String>(0))
        .collect::<Vec<_>>()
    };
    let first = read_keys().await;
    let keys = |slots: &[i64]| slots.iter().map(|slot| crate::triggers::schedule_key("collection", *slot)).collect::<Vec<_>>();
    assert!(first == keys(&first_before) || first == keys(&first_after), "{first:?}");
    let (a, b) = tokio::join!(fire_schedules(&rt, &facts, wire, 0), fire_schedules(&rt, &facts, wire, 0));
    a.unwrap();
    b.unwrap();
    let final_keys = read_keys().await;
    assert!(final_keys.starts_with(&first));
    assert_eq!(final_keys.iter().collect::<std::collections::BTreeSet<_>>().len(), final_keys.len());
    assert!((3..=4).contains(&final_keys.len()), "{final_keys:?}");
    assert!(
        final_keys
            .windows(2)
            .all(|w| w[0].rsplit(':').next().unwrap().parse::<i64>().unwrap() < w[1].rsplit(':').next().unwrap().parse::<i64>().unwrap())
    );
    let counts =
        db.query_one(&format!("SELECT count(*),count(DISTINCT id),count(*) FILTER(WHERE state='QUEUED') FROM {schema}.aip_jobs"), &[]).await.unwrap();
    for i in 0..3 {
        assert_eq!(counts.get::<_, i64>(i), final_keys.len() as i64);
    }
    println!("actual bounded schedule slots {final_keys:?}; no worker launch");
}
