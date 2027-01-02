//! Direct native coordinator test: no listener, no Worker startup/probe bypass.
//! Only the exact private host advance/signal functions and real storage are exercised.
use super::*;
use crate::auth::{AuthError, Authenticator, Session};
use crate::server::{DeploymentFence, ReadExtensions, ServerOptions, WorkerLang};
use std::{future::Future, path::PathBuf, pin::Pin};
use tokio_postgres::Transaction;

const DB: &str = aip_test_support::test_database_url!();
const SOURCE: &str = include_str!("../../../../spikes/spike-v6-transport/tests/fixtures/workflow-failfast-admission.aip");
const WIRE: IdWire = IdWire::SafeNumber;
type Step = (String, i32, String, Option<String>, bool, bool);

struct FixtureAuth {
    schema: String,
}
impl Authenticator for FixtureAuth {
    fn verify_session<'a>(&'a self, _token: &'a str) -> Pin<Box<dyn Future<Output = std::result::Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async { Err(AuthError::BadSignature) })
    }
    fn verify_durable_in<'a>(
        &'a self,
        g: &'a DurablePrincipal,
        tx: &'a Transaction<'_>,
    ) -> Pin<Box<dyn Future<Output = std::result::Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let row = tx
                .query_opt(
                    &format!("SELECT enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 AND actor_id=$3", self.schema),
                    &[&g.issuer, &g.subject, &g.actor_id],
                )
                .await
                .map_err(|_| AuthError::Unavailable)?;
            if row.is_some_and(|r| r.get::<_, bool>(0) && r.get::<_, i64>(1) == g.min_iat && g.issued_at >= g.min_iat) {
                Ok(())
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}

struct Fixture {
    schema: String,
    facts: Value,
    rt: Runtime,
    db: spike_v2_read::OwnedConnection,
    grant: DurablePrincipal,
    approver: DurablePrincipal,
    contract: String,
    deployment: String,
}

impl Fixture {
    async fn new() -> Self {
        let schema = format!("aip_wf_admission_host_{}", std::process::id());
        let facts = spike_v1_fixture::load_str(SOURCE, spike_v1_fixture::Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
        aip_migrate::init_with_wire(DB, &schema, &facts, "safe").await.unwrap();
        let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
        db.batch_execute(&format!("INSERT INTO {schema}.aip_actors VALUES(1),(2); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1),('test','approver',2)")).await.unwrap();
        let issued: i64 = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
        let deployment = spike_v1_fixture::digest(&facts);
        let contract = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, WIRE);
        let grant = DurablePrincipal { issuer: "test".into(), subject: "owner".into(), actor_id: 1, issued_at: issued, min_iat: 0 };
        let approver = DurablePrincipal { issuer: "test".into(), subject: "approver".into(), actor_id: 2, issued_at: issued, min_iat: 0 };
        // Local module validation is the genuine declaration check. This is
        // not a Server: no listener, supervisor or Worker is constructed.
        // The one admitted prior child therefore stays durably QUEUED until
        // the exact coordinator cancels it. No production probe is skipped.
        let extensions = ReadExtensions {
            lang: WorkerLang::Node,
            dir: PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../spikes/spike-v6-transport/tests/fixtures/workflow")),
        }
        .validate(&facts, WIRE)
        .unwrap();
        let rt = Runtime {
            infrastructure: crate::infrastructure::Infrastructure::default(),
            db_pool: None,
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
            deployment: Some(DeploymentFence::new(schema.clone(), deployment.clone()).unwrap()),
            otlp: None,
        };
        Self { schema, facts, rt, db, grant, approver, contract, deployment }
    }
    async fn start(&mut self, operation: &str, input: Value, key: &str) -> String {
        let spec = spec_of(&self.facts, operation).unwrap();
        let store = wf::Store::new(&self.schema).unwrap();
        let tx = self.db.transaction().await.unwrap();
        guard(&tx, &self.rt, &self.grant).await.unwrap();
        authorize(&tx, &self.facts, operation, &input, self.grant.actor_id, WIRE).await.unwrap();
        let run = store
            .start(
                &tx,
                NewRun {
                    owner: owner(&self.grant),
                    actor: self.grant.actor_id,
                    grant: serde_json::to_value(&self.grant).unwrap(),
                    operation: operation.into(),
                    contract: self.contract.clone(),
                    deployment: self.deployment.clone(),
                    implementation: "workflow".into(),
                    input,
                    key: key.into(),
                    timeout_ms: spec.expire_ms,
                    max_attempts: 1,
                    ttl_ms: 86_400_000,
                    delay_ms: 0,
                    trace_id: None,
                },
                &spec,
            )
            .await
            .unwrap();
        tx.commit().await.unwrap();
        run.id
    }
    async fn pass(&mut self, id: &str) {
        let store = wf::Store::new(&self.schema).unwrap();
        let tx = self.db.transaction().await.unwrap();
        // Deterministically advance the same existing due row instead of
        // sleeping for polling time. This is the existing wake mechanism.
        store.wake(&tx, id).await.unwrap();
        let due = store.lock_due(&tx).await.unwrap().expect("workflow due");
        assert_eq!(due.run_id, id);
        advance(&tx, &self.rt, &self.facts, WIRE, &self.schema, &store, &due).await.unwrap();
        tx.commit().await.unwrap();
    }
    async fn signal(&mut self, id: &str, name: &str, key: &str, payload: Value) {
        let tx = self.db.transaction().await.unwrap();
        guard(&tx, &self.rt, &self.approver).await.unwrap();
        let r = signal(&tx, &self.rt, &self.facts, WIRE, &self.schema, &self.approver, &json!({"id":id,"signal":name,"key":key,"payload":payload}))
            .await
            .unwrap();
        assert_eq!(r["accepted"], true);
        tx.commit().await.unwrap();
    }
    async fn rows(&self, id: &str) -> Vec<Step> {
        self.db.query(&format!("SELECT step,idx,state,error,wait_until IS NOT NULL,job_id IS NOT NULL FROM {}.aip_workflow_steps WHERE run_id=$1::text::uuid ORDER BY step,idx",self.schema),&[&id])
          .await.unwrap().iter().map(|r|(r.get(0),r.get(1),r.get(2),r.get(3),r.get(4),r.get(5))).collect()
    }
    async fn jobs(&self, id: &str) -> Vec<(String, String)> {
        self.db
            .query(
                &format!("SELECT operation,state FROM {}.aip_jobs WHERE idempotency_key LIKE $1 ORDER BY idempotency_key", self.schema),
                &[&format!("wf:{id}:%")],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| (r.get(0), r.get(1)))
            .collect()
    }
    async fn terminal(&mut self, id: &str, expected_error: Option<&str>) {
        let store = Store::new(&self.schema).unwrap();
        for _ in 0..8 {
            let run = store.status(&*self.db, id, &owner(&self.grant)).await.unwrap().unwrap();
            if run.state == "FAILED" {
                if let Some(code) = expected_error {
                    assert_eq!(run.error.as_deref(), Some(code));
                }
                return;
            }
            assert_eq!(run.state, "RUNNING");
            self.pass(id).await;
        }
        panic!("workflow did not fail: {id}");
    }
}

fn step(name: &str, index: i32, state: &str, error: Option<&str>, opened: bool, job: bool) -> Step {
    (name.into(), index, state.into(), error.map(str::to_owned), opened, job)
}
fn denied(name: &str, index: i32) -> Step {
    step(name, index, "FAILED", Some("WIRE.ACCESS_DENIED"), false, false)
}
fn skipped(name: &str, index: i32) -> Step {
    step(name, index, "SKIPPED", None, false, false)
}
fn cancelled(name: &str) -> Step {
    step(name, 0, "CANCELLED", None, true, false)
}
fn success(name: &str) -> Step {
    step(name, 0, "SUCCEEDED", None, true, false)
}

#[tokio::test]
async fn native_host_replans_failfast_before_remaining_admissions() {
    let mut f = Fixture::new().await;
    let input = json!({"first":1,"later":2,"approver":2});
    let mut false_admissions = vec![];
    let collect = f.start("reviewCollect", input.clone(), "collect").await;
    f.pass(&collect).await;
    assert_eq!(f.rows(&collect).await, vec![denied("aFirst", 0), denied("bLater", 0), step("zWait", 0, "WAITING", None, true, false)]);
    f.signal(&collect, "approve", "collect-signal", json!({"approved":true})).await;
    f.terminal(&collect, Some("WIRE.ACCESS_DENIED")).await;
    assert_eq!(f.rows(&collect).await, vec![denied("aFirst", 0), denied("bLater", 0), success("zWait")]);
    assert!(f.jobs(&collect).await.is_empty());

    let fast = f.start("reviewFast", input.clone(), "fast").await;
    f.pass(&fast).await;
    f.terminal(&fast, Some("WIRE.ACCESS_DENIED")).await;
    let got = f.rows(&fast).await;
    if got != vec![denied("aFirst", 0), skipped("bLater", 0), skipped("zWait", 0)] {
        assert_eq!(got, vec![denied("aFirst", 0), denied("bLater", 0), cancelled("zWait")]);
        false_admissions.push("independent siblings");
    }
    assert!(f.jobs(&fast).await.is_empty());
    assert_eq!(f.start("reviewFast", input.clone(), "fast").await, fast);
    assert_eq!(f.rows(&fast).await, got);

    let prior = f.start("reviewPriorWait", input.clone(), "prior").await;
    f.pass(&prior).await;
    assert_eq!(
        f.rows(&prior).await,
        vec![
            step("aFirst", 0, "PENDING", None, false, false),
            step("bLater", 0, "PENDING", None, false, false),
            step("gate", 0, "WAITING", None, true, false),
            step("prior", 0, "WAITING", None, true, false),
            step("zWait", 0, "PENDING", None, false, false)
        ]
    );
    f.signal(&prior, "proceed", "gate", json!({"proceed":true})).await;
    f.pass(&prior).await;
    // The cancelled wait sits before the denied step in declared order; the run still reports the root cause, not a generic code.
    f.terminal(&prior, Some("WIRE.ACCESS_DENIED")).await;
    let got = f.rows(&prior).await;
    if got != vec![denied("aFirst", 0), skipped("bLater", 0), success("gate"), cancelled("prior"), skipped("zWait", 0)] {
        assert_eq!(got, vec![denied("aFirst", 0), denied("bLater", 0), success("gate"), cancelled("prior"), cancelled("zWait")]);
        false_admissions.push("after an existing wait");
    }
    assert!(f.jobs(&prior).await.is_empty());

    let fan = f.start("reviewFanFast", json!({"values":[1,2],"approver":2}), "fan").await;
    f.pass(&fan).await;
    f.terminal(&fan, Some("WIRE.ACCESS_DENIED")).await;
    let got = f.rows(&fan).await;
    if got != vec![denied("aFan", 0), skipped("aFan", 1), skipped("zWait", 0)] {
        assert_eq!(got, vec![denied("aFan", 0), denied("aFan", 1), cancelled("zWait")]);
        false_admissions.push("fan-out item");
    }
    assert!(f.jobs(&fan).await.is_empty());

    // A genuinely admitted prior job remains the responsibility of the
    // existing cancellation planner. With no worker/supervisor in this test,
    // it remains QUEUED and is cancelled by the actual host/store path.
    let prior_job = f.start("reviewPriorJob", json!({"prior":10,"first":1,"later":2,"approver":2}), "prior-job").await;
    f.pass(&prior_job).await;
    assert_eq!(f.jobs(&prior_job).await, vec![("reviewCheck".into(), "QUEUED".into())]);
    f.signal(&prior_job, "proceed", "job-gate", json!({"proceed":true})).await;
    f.pass(&prior_job).await;
    f.terminal(&prior_job, None).await;
    assert_eq!(f.jobs(&prior_job).await, vec![("reviewCheck".into(), "CANCELLED".into())]);
    let got = f.rows(&prior_job).await;
    let running = got.iter().find(|row| row.0 == "aRunning").unwrap();
    assert_eq!((running.2.as_str(), running.5), ("CANCELLED", true));
    assert!(got.contains(&denied("bFirst", 0)));
    if !got.contains(&skipped("cLater", 0)) || !got.contains(&skipped("zWait", 0)) {
        assert!(got.contains(&denied("cLater", 0)) && got.contains(&cancelled("zWait")));
        false_admissions.push("after an already admitted job");
    }
    assert_eq!(f.start("reviewPriorJob", json!({"prior":10,"first":1,"later":2,"approver":2}), "prior-job").await, prior_job);
    assert_eq!(f.jobs(&prior_job).await, vec![("reviewCheck".into(), "CANCELLED".into())]);
    // New first-party deferred workflow uses the real enqueue/cancel route
    // and the real pooled coordinator, not a test-only scheduler or Worker.
    f.rt.db_pool = Some(Arc::new(crate::pool::ConnectionPool::new(DB, crate::pool::PoolOptions::default()).unwrap()));
    let request = json!({"operation":"reviewFast","input":{"first":1,"later":10,"approver":2},"key":"deferred-native","delayMs":2000});
    let accepted = handle(&mut *f.db, &f.rt, &f.facts, WIRE, "/jobs/enqueue", &request, &f.grant).await;
    assert_eq!(accepted["ok"], true, "{accepted}");
    let id = accepted["run"]["id"].as_str().unwrap().to_owned();
    let replay = handle(&mut *f.db, &f.rt, &f.facts, WIRE, "/jobs/enqueue", &request, &f.grant).await;
    assert_eq!(replay["run"]["id"], id);
    assert_eq!(replay, accepted);
    assert!(replay["run"].get("replayed").is_none(), "internal trigger receipt is not a wire field");
    let admitted: i64 =
        f.db.query_one(&format!("SELECT count(*) FROM {}.aip_jobs WHERE idempotency_key=$1", f.schema), &[&"deferred-native"]).await.unwrap().get(0);
    assert_eq!(admitted, 1);
    let mut mismatch = request.clone();
    mismatch["delayMs"] = json!(2001);
    assert_eq!(handle(&mut *f.db, &f.rt, &f.facts, WIRE, "/jobs/enqueue", &mismatch, &f.grant).await["code"], "WIRE.IDEMPOTENCY_MISMATCH");
    let mut invalid = request.clone();
    invalid["key"] = json!("delay-expiry");
    invalid["delayMs"] = json!(3_600_000);
    assert_eq!(handle(&mut *f.db, &f.rt, &f.facts, WIRE, "/jobs/enqueue", &invalid, &f.grant).await["code"], "WIRE.BAD_VALUE");
    sweep(&f.rt, &f.facts, WIRE).await.unwrap();
    assert!(f.rows(&id).await.iter().all(|row| row.2 == "PENDING"));
    assert!(f.jobs(&id).await.is_empty());
    let early = handle(
        &mut *f.db,
        &f.rt,
        &f.facts,
        WIRE,
        "/jobs/signal",
        &json!({"id":id,"signal":"approve","key":"early","payload":{"approved":true}}),
        &f.approver,
    )
    .await;
    assert_eq!(early["code"], "WIRE.JOB_NOT_READY");
    tokio::time::sleep(Duration::from_millis(2_050)).await;
    sweep(&f.rt, &f.facts, WIRE).await.unwrap();
    assert_eq!(f.rows(&id).await, vec![denied("aFirst", 0), skipped("bLater", 0), skipped("zWait", 0)]);
    assert!(f.jobs(&id).await.is_empty());

    let mut cancel_request = request.clone();
    cancel_request["key"] = json!("deferred-cancel");
    cancel_request["delayMs"] = json!(60_000);
    let cancelled = handle(&mut *f.db, &f.rt, &f.facts, WIRE, "/jobs/enqueue", &cancel_request, &f.grant).await;
    assert_eq!(cancelled["ok"], true, "{cancelled}");
    let cancelled_id = cancelled["run"]["id"].as_str().unwrap().to_owned();
    let cancelled = handle(&mut *f.db, &f.rt, &f.facts, WIRE, "/jobs/cancel", &json!({"id":cancelled_id}), &f.grant).await;
    assert_eq!(cancelled["run"]["state"], "CANCEL_REQUESTED");
    sweep(&f.rt, &f.facts, WIRE).await.unwrap();
    let cancelled = handle(&mut *f.db, &f.rt, &f.facts, WIRE, "/jobs/status", &json!({"id":cancelled_id}), &f.grant).await;
    assert_eq!(cancelled["run"]["state"], "CANCELLED");
    assert!(f.jobs(&cancelled_id).await.is_empty());
    assert!(f.rows(&cancelled_id).await.iter().all(|row| !row.4 && !row.5));

    // Poison a fixture-owned grant after acceptance. A real failed pass
    // must roll its intermediate fan-out expansion back, defer under its
    // due lock, and continue the next admitted workflow in the same sweep.
    let poison = f.start("reviewFanFast", json!({"values":[1,2],"approver":2}), "poison").await;
    f.db.execute(&format!("UPDATE {}.aip_jobs SET grant_data='{{}}'::jsonb WHERE id=$1::text::uuid", f.schema), &[&poison]).await.unwrap();
    let healthy = f.start("reviewFast", json!({"first":1,"later":10,"approver":2}), "healthy-after-poison").await;
    assert_eq!(sweep(&f.rt, &f.facts, WIRE).await, Err("WIRE.DB_UNAVAILABLE"));
    let poison_rows = f.rows(&poison).await;
    assert_eq!(poison_rows, vec![step("aFan", 0, "PENDING", None, false, false), step("zWait", 0, "PENDING", None, false, false)]);
    assert!(f.jobs(&poison).await.is_empty());
    assert!(f
        .db
        .query_one(&format!("SELECT next_check_at>clock_timestamp() FROM {}.aip_workflows WHERE run_id=$1::text::uuid", f.schema), &[&poison])
        .await
        .unwrap()
        .get::<_, bool>(0));
    assert_eq!(f.rows(&healthy).await, vec![denied("aFirst", 0), skipped("bLater", 0), skipped("zWait", 0)]);
    f.db.execute(
        &format!("UPDATE {}.aip_jobs SET grant_data=$2 WHERE id=$1::text::uuid", f.schema),
        &[&poison, &serde_json::to_value(&f.grant).unwrap()],
    )
    .await
    .unwrap();
    wf::Store::new(&f.schema).unwrap().wake(&*f.db, &poison).await.unwrap();
    sweep(&f.rt, &f.facts, WIRE).await.unwrap();
    assert_eq!(f.rows(&poison).await, vec![denied("aFan", 0), skipped("aFan", 1), skipped("zWait", 0)]);
    assert!(f.jobs(&poison).await.is_empty());

    f.db.batch_execute(&format!("DROP SCHEMA {} CASCADE", f.schema)).await.unwrap();
    assert!(false_admissions.is_empty(), "native host admitted further work after failure: {false_admissions:?}");
}
