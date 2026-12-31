//! The operator's redrivable flag must agree with the current Store policy.
//! Native fixture only: no worker, service or production credentials.
use aip_execution::{
    NewRun, Redrive, Store, ddl,
    workflow::{self, Finish, Spec, State},
};
use serde_json::json;
use tokio_postgres::NoTls;

const DB: &str = aip_test_support::test_database_url!();
const OWNER: &str = "fixture-owner";
const DEPLOYMENT: &str = "fixture-deployment";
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
        contract: "fixture-contract".into(),
        deployment: DEPLOYMENT.into(),
        implementation: "fixture-implementation".into(),
        input: json!({"approver":18}),
        key: key.into(),
        timeout_ms: 30_000,
        max_attempts: 1,
        ttl_ms: 60_000,
        delay_ms: 0,
        trace_id: None,
    }
}

#[tokio::test]
async fn native_operator_redrive_eligibility_matches_ordinary_and_workflow_store_policy() {
    let schema = format!("aip_redrive_eligibility_{}", std::process::id());
    let (db, connection) = tokio_postgres::connect(DB, NoTls).await.unwrap();
    tokio::spawn(async move {
        let _ = connection.await;
    });
    db.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
    db.batch_execute(&ddl(&schema).unwrap()).await.unwrap();
    db.batch_execute(&workflow::ddl(&schema).unwrap()).await.unwrap();
    let jobs = Store::new(&schema).unwrap();
    let wf = workflow::Store::new(&schema).unwrap();
    let facts = spike_v1_fixture::load_str(SOURCE, spike_v1_fixture::Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    let spec = Spec::from_facts(&facts["operations"]["review"]).unwrap();

    // Ordinary real leased worker-job rows and real workflow parent rows,
    // settled using their existing stores instead of hand-built failure rows.
    let ordinary = jobs.enqueue(&db, new_run("normal", "normalize")).await.unwrap();
    let lease = jobs.claim(&db, "fixture-worker").await.unwrap().unwrap();
    assert_eq!(lease.run_id.to_string(), ordinary.id);
    assert!(jobs.fail(&db, &lease, "WIRE.JOB_FAILED").await.unwrap());
    let expired = jobs.enqueue(&db, new_run("expired", "normalize")).await.unwrap();
    let lease = jobs.claim(&db, "fixture-worker").await.unwrap().unwrap();
    assert_eq!(lease.run_id.to_string(), expired.id);
    assert!(jobs.fail(&db, &lease, "WIRE.JOB_FAILED").await.unwrap());

    let mut parents = vec![];
    for key in ["flow", "flow-expired"] {
        let parent = wf.start(&db, new_run(key, "review"), &spec).await.unwrap();
        wf.open_wait(&db, &parent.id, "waitApproval", 5_000).await.unwrap();
        wf.set_state(&db, &parent.id, "waitApproval", 0, State::Failed, None, None, Some("WIRE.DEADLINE_EXCEEDED")).await.unwrap();
        wf.finish(&db, &parent.id, &Finish::Failed("WIRE.DEADLINE_EXCEEDED".into())).await.unwrap();
        parents.push(parent.id);
    }
    db.execute(
        &format!("UPDATE {schema}.aip_jobs SET result_expires_at=clock_timestamp()-interval '1 second' WHERE id IN ($1::text::uuid,$2::text::uuid)"),
        &[&expired.id, &parents[1]],
    )
    .await
    .unwrap();
    // A cancelled ordinary job remains ineligible, too.
    let cancelled = jobs.enqueue(&db, new_run("cancelled", "normalize")).await.unwrap();
    assert_eq!(jobs.cancel(&db, &cancelled.id, OWNER).await.unwrap().unwrap().state, "CANCELLED");

    let all = jobs.list(&db, None, None, 20).await.unwrap();
    let flags = all.iter().map(|r| (r.id.as_str(), r.redrivable)).collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(flags.len(), 5);
    assert!(flags[ordinary.id.as_str()]);
    assert!(!flags[expired.id.as_str()]);
    assert!(!flags[cancelled.id.as_str()]);
    assert!(!flags[parents[1].as_str()]);
    let incorrect = flags[parents[0].as_str()];
    let filtered = jobs.list(&db, Some("FAILED"), Some("review"), 20).await.unwrap();
    assert_eq!(filtered.len(), 2);
    assert_eq!(filtered.iter().find(|r| r.id == parents[0]).unwrap().redrivable, incorrect);

    // Match the real eligibility decision. Refused workflow redrives leave
    // both parent and step records exactly as they were before the call.
    for id in &parents {
        let before = jobs.status(&db, id, OWNER).await.unwrap().unwrap();
        let steps = wf.steps(&db, id, OWNER).await.unwrap().unwrap();
        assert_eq!(before.state, "FAILED");
        assert_eq!(before.error.as_deref(), Some("WIRE.DEADLINE_EXCEEDED"));
        assert_eq!(jobs.redrive(&db, id, DEPLOYMENT).await.unwrap(), Redrive::NotFailed);
        assert_eq!(jobs.status(&db, id, OWNER).await.unwrap().unwrap(), before);
        let after = wf.steps(&db, id, OWNER).await.unwrap().unwrap();
        assert_eq!(
            after.iter().map(|s| (&s.step, s.idx, &s.state, &s.error)).collect::<Vec<_>>(),
            steps.iter().map(|s| (&s.step, s.idx, &s.state, &s.error)).collect::<Vec<_>>()
        );
    }
    assert_eq!(jobs.redrive(&db, &expired.id, DEPLOYMENT).await.unwrap(), Redrive::Expired);
    assert_eq!(jobs.redrive(&db, &cancelled.id, DEPLOYMENT).await.unwrap(), Redrive::NotFailed);
    assert_eq!(jobs.redrive(&db, &ordinary.id, DEPLOYMENT).await.unwrap(), Redrive::Queued);
    assert_eq!(jobs.status(&db, &ordinary.id, OWNER).await.unwrap().unwrap().state, "QUEUED");
    assert!(!jobs.list(&db, Some("QUEUED"), Some("normalize"), 20).await.unwrap()[0].redrivable);
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    assert!(!incorrect, "operator advertised a failed workflow parent as redrivable, although actual Store::redrive refused it");
}
