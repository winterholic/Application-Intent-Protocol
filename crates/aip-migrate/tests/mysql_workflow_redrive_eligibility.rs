#![cfg(feature = "mysql")]
//! Native existing MySQL workflow-parent listing must agree with actual redrive.
//! Run only against the same disposable live fixture used by mysql_jobs.
use aip_execution::{
    NewRun, Redrive,
    workflow::{Finish, Spec, State},
};
use aip_migrate::mysql_driver::{MysqlDriver, mysql_async::prelude::Queryable};
use aip_migrate::mysql_jobs::MysqlJobStore;
use aip_migrate::mysql_workflows::MysqlWorkflowStore;
use serde_json::json;
use spike_v1_fixture::{Form, load_str};

const OWNER: &str = "fixture-owner";
const DEPLOYMENT: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const FACTS: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const SOURCE: &str = r#"
actor principal
operation job review {
  input { approver: principal.Id }
  output { approved: Bool }
  allow actor != null
  effect none
  workflow {
    expire 30s
    step waitApproval {
      wait approve timeout 5s
      payload { approved: Bool }
      allow actor != null and actor.id = input.approver
    }
    result { approved: waitApproval.approved }
  }
}
"#;

fn new_run(key: &str, operation: &str) -> NewRun {
    NewRun {
        owner: OWNER.into(),
        actor: 17,
        grant: json!({"fixture":"retained-grant"}),
        operation: operation.into(),
        contract: "c".repeat(64),
        deployment: DEPLOYMENT.into(),
        implementation: "i".repeat(64),
        input: json!({"approver":18}),
        key: key.into(),
        timeout_ms: 30_000,
        max_attempts: 1,
        ttl_ms: 60_000,
        delay_ms: 0,
        trace_id: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: requires the run-owned MySQL 8.4 fixture (AIP_TEST_MYSQL_URL or AIP_TEST_JOBS_URL)"]
async fn mysql_operator_redrive_eligibility_matches_ordinary_and_workflow_store_policy() {
    let var = if std::env::var("AIP_TEST_JOBS_URL").is_ok() { "AIP_TEST_JOBS_URL" } else { "AIP_TEST_MYSQL_URL" };
    let url = std::env::var(var).unwrap_or_else(|_| panic!("set {var} to a run-owned MySQL 8.4 fixture"));
    aip_test_support::validate_mysql_admin_url(&url).unwrap_or_else(|reason| panic!("{var} is unsafe: {reason}"));
    assert!(url.starts_with("mysql://"), "this scoped proof is MySQL only");
    let driver = MysqlDriver::connect(&url).await.unwrap();
    aip_migrate::mysql_backend::check_job_store_profile(&driver).await.unwrap();
    let meta = format!("aip_t_redrive_meta_{}", std::process::id());
    let source = format!("aip_t_redrive_src_{}", std::process::id());
    let mut db = driver.pool().get_conn().await.unwrap();
    let existing: Option<u64> =
        db.exec_first("SELECT count(*) FROM information_schema.schemata WHERE schema_name IN (?,?)", (&meta, &source)).await.unwrap();
    assert_eq!(existing, Some(0), "fixture schema names must be fresh");
    db.query_drop(format!("CREATE DATABASE `{source}`")).await.unwrap();
    db.query_drop(format!("CREATE TABLE `{source}`.`t` (id INT PRIMARY KEY) ENGINE=InnoDB")).await.unwrap();
    driver.ensure_meta_schema_bootstrap(&meta, &source, FACTS).await.unwrap();
    let jobs = MysqlJobStore::new(&meta).unwrap();
    let wf = MysqlWorkflowStore::new(&meta).unwrap();
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    let spec = Spec::from_facts(&facts["operations"]["review"]).unwrap();

    // Settle ordinary queued worker-job rows with their real existing store.
    let ordinary = jobs.enqueue(&mut db, new_run("normal", "normalize")).await.unwrap();
    let lease = jobs.claim(&mut db, "fixture-worker").await.unwrap().unwrap();
    assert_eq!(lease.run_id.to_string(), ordinary.id);
    assert!(jobs.fail(&mut db, &lease, "WIRE.JOB_FAILED").await.unwrap());
    let expired = jobs.enqueue(&mut db, new_run("expired", "normalize")).await.unwrap();
    let lease = jobs.claim(&mut db, "fixture-worker").await.unwrap().unwrap();
    assert_eq!(lease.run_id.to_string(), expired.id);
    assert!(jobs.fail(&mut db, &lease, "WIRE.JOB_FAILED").await.unwrap());

    // Use actual compiler facts and durable workflow Store, not hand-built job
    // flags. No worker is executed: both fixture waits end by their existing
    // failed settlement path.
    let mut parents = vec![];
    for key in ["flow", "flow-expired"] {
        let parent = wf.start(&mut db, new_run(key, "review"), &spec).await.unwrap();
        wf.open_wait(&mut db, &parent.id, "waitApproval", 5_000).await.unwrap();
        wf.set_state(&mut db, &parent.id, "waitApproval", 0, State::Failed, None, None, Some("WIRE.DEADLINE_EXCEEDED")).await.unwrap();
        wf.finish(&mut db, &parent.id, &Finish::Failed("WIRE.DEADLINE_EXCEEDED".into())).await.unwrap();
        parents.push(parent.id);
    }
    db.exec_drop(
        format!("UPDATE `{meta}`.`aip_jobs` SET result_expires_at=DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE id IN (?,?)"),
        (&expired.id, &parents[1]),
    )
    .await
    .unwrap();
    let cancelled = jobs.enqueue(&mut db, new_run("cancelled", "normalize")).await.unwrap();
    assert_eq!(jobs.cancel(&mut db, &cancelled.id, OWNER).await.unwrap().unwrap().state, "CANCELLED");

    let all = jobs.list(&mut db, None, None, 20).await.unwrap();
    let flags = all.iter().map(|r| (r.id.as_str(), r.redrivable)).collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(flags.len(), 5);
    assert!(flags[ordinary.id.as_str()]);
    assert!(!flags[expired.id.as_str()]);
    assert!(!flags[cancelled.id.as_str()]);
    assert!(!flags[parents[1].as_str()]);
    let incorrect = flags[parents[0].as_str()];
    let filtered = jobs.list(&mut db, Some("FAILED"), Some("review"), 20).await.unwrap();
    assert_eq!(filtered.len(), 2);
    assert_eq!(filtered.iter().find(|r| r.id == parents[0]).unwrap().redrivable, incorrect);

    // Existing actual eligibility refuses workflow parents and retains exactly
    // the same parent and step rows. No authority or cancellation changes.
    for id in &parents {
        let before = jobs.status(&mut db, id, OWNER).await.unwrap().unwrap();
        let steps = wf.steps(&mut db, id, OWNER).await.unwrap().unwrap();
        assert_eq!(before.state, "FAILED");
        assert_eq!(before.error.as_deref(), Some("WIRE.DEADLINE_EXCEEDED"));
        assert_eq!(jobs.redrive(&mut db, id, DEPLOYMENT).await.unwrap(), Redrive::NotFailed);
        assert_eq!(jobs.status(&mut db, id, OWNER).await.unwrap().unwrap(), before);
        let after = wf.steps(&mut db, id, OWNER).await.unwrap().unwrap();
        assert_eq!(
            after.iter().map(|s| (&s.step, s.idx, &s.state, &s.job_id, &s.error)).collect::<Vec<_>>(),
            steps.iter().map(|s| (&s.step, s.idx, &s.state, &s.job_id, &s.error)).collect::<Vec<_>>()
        );
    }
    assert_eq!(jobs.redrive(&mut db, &expired.id, DEPLOYMENT).await.unwrap(), Redrive::Expired);
    assert_eq!(jobs.redrive(&mut db, &cancelled.id, DEPLOYMENT).await.unwrap(), Redrive::NotFailed);
    assert_eq!(jobs.redrive(&mut db, &ordinary.id, DEPLOYMENT).await.unwrap(), Redrive::Queued);
    assert_eq!(jobs.status(&mut db, &ordinary.id, OWNER).await.unwrap().unwrap().state, "QUEUED");
    assert!(!jobs.list(&mut db, Some("QUEUED"), Some("normalize"), 20).await.unwrap()[0].redrivable);
    db.query_drop(format!("DROP DATABASE `{meta}`")).await.unwrap();
    db.query_drop(format!("DROP DATABASE `{source}`")).await.unwrap();
    assert!(!incorrect, "operator advertised a failed workflow parent as redrivable, although actual MySQL Store::redrive refused it");
}
