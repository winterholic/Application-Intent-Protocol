use super::*;
use serde_json::json;

fn request() -> NewRun {
    NewRun {
        owner: "tenant:1".into(),
        actor: 7,
        grant: json!({"role":"member"}),
        operation: "report".into(),
        contract: "contract".into(),
        deployment: "deployment".into(),
        implementation: "impl".into(),
        input: json!({"n":1}),
        key: "key".into(),
        timeout_ms: 1000,
        max_attempts: 3,
        ttl_ms: 60000,
        delay_ms: 0,
        trace_id: None,
    }
}

fn snapshot(new: &NewRun) -> RunReplay {
    RunReplay {
        input_digest: Some("digest".into()),
        implementation: Some(new.implementation.clone()),
        actor: Some(new.actor),
        timeout_ms: Some(new.timeout_ms),
        ttl_ms: Some(new.ttl_ms),
        delay_ms: Some(new.delay_ms),
    }
}

#[test]
fn job_replay_excludes_retry_policy_grant_refresh_and_trace() {
    let mut new = request();
    let stored = snapshot(&new);
    new.max_attempts = 8;
    new.grant = json!({"role":"refreshed"});
    new.trace_id = Some("new-trace".into());
    assert!(stored.matches_job(&new, "digest"));
    for edit in [
        (|r: &mut NewRun| r.actor += 1) as fn(&mut NewRun),
        |r| r.implementation.push('x'),
        |r| r.timeout_ms += 1,
        |r| r.ttl_ms += 1,
        |r| r.delay_ms += 1,
    ] {
        let mut changed = request();
        edit(&mut changed);
        assert!(!stored.matches_job(&changed, "digest"));
    }
    assert!(!stored.matches_job(&new, "different"));
}

#[test]
fn absent_or_invalid_stored_fields_cannot_be_replayed() {
    let new = request();
    let edits: [fn(&mut RunReplay); 6] = [
        |s| s.input_digest = None,
        |s| s.implementation = None,
        |s| s.actor = None,
        |s| s.timeout_ms = None,
        |s| s.ttl_ms = None,
        |s| s.delay_ms = None,
    ];
    for edit in edits {
        let mut stored = snapshot(&new);
        edit(&mut stored);
        assert!(!stored.matches_job(&new, "digest"));
    }
}

#[test]
fn workflow_replay_compares_compiled_parent_expiry_not_job_retry_fields() {
    let mut new = request();
    let mut stored = snapshot(&new);
    stored.implementation = Some(IMPLEMENTATION.into());
    stored.timeout_ms = Some(60000);
    stored.delay_ms = Some(0);
    new.timeout_ms = 5;
    new.max_attempts = 1;
    assert!(stored.matches_workflow(&new, "digest", 60000));
    stored.delay_ms = None;
    assert!(!stored.matches_workflow(&new, "digest", 60000));
    stored.delay_ms = Some(1);
    assert!(!stored.matches_workflow(&new, "digest", 60000));
    new.delay_ms = 1;
    assert!(stored.matches_workflow(&new, "digest", 60000));
    assert!(!stored.matches_workflow(&new, "digest", 60001));
    assert!(!stored.matches_job(&new, "digest"));
    stored.implementation = Some("impl".into());
    assert!(!stored.matches_workflow(&new, "digest", 60000));
}

#[test]
fn exact_scope_matches_every_field_not_only_digest_or_collation() {
    let new = request();
    let same = [Some("tenant:1"), Some("report"), Some("contract"), Some("deployment"), Some("key")];
    assert!(matches_run_scope(&new, same));
    for i in 0..same.len() {
        let mut changed = same;
        changed[i] = Some("different");
        assert!(!matches_run_scope(&new, changed));
        changed[i] = None;
        assert!(!matches_run_scope(&new, changed));
    }
    assert!(!matches_run_scope(&new, [same[0], same[1], same[2], same[3], Some("key ")]));
}

#[test]
fn message_replay_is_exact_and_excludes_delivery_policy() {
    let new = messages::NewMessage {
        owner: "owner".into(),
        queue: "queue".into(),
        key: "key".into(),
        payload: json!({}),
        max_deliveries: 2,
        ttl_ms: 1000,
        delay_ms: 0,
    };
    assert!(matches_message_replay(&new, "digest", "digest", "owner", "queue", "key"));
    assert!(!matches_message_replay(&new, "digest", "other", "owner", "queue", "key"));
    assert!(!matches_message_replay(&new, "digest", "digest", "owner ", "queue", "key"));
    assert!(!matches_message_replay(&new, "digest", "digest", "owner", "QUEUE", "key"));
    assert!(!matches_message_replay(&new, "digest", "digest", "owner", "queue", "key "));
}

#[test]
fn redrive_refusal_order_is_stable_and_workflow_parents_are_excluded() {
    for state in JOB_STATES {
        let expected = if state == "FAILED" { Redrive::Expired } else { Redrive::NotFailed };
        assert_eq!(redrive_refusal(state, "impl", false, "old", "new").unwrap(), Some(expected));
    }
    assert_eq!(redrive_refusal("FAILED", IMPLEMENTATION, true, "new", "new").unwrap(), Some(Redrive::NotFailed));
    assert_eq!(redrive_refusal("FAILED", "impl", true, "old", "new").unwrap(), Some(Redrive::DeploymentChanged));
    assert_eq!(redrive_refusal("FAILED", "impl", true, "new", "new").unwrap(), None);
    assert!(redrive_refusal("failed", "impl", true, "new", "new").is_err());
    assert!(redrive_refusal("FAILED", "", true, "new", "new").is_err());
    assert!(redrive_refusal("FAILED", "impl", true, "", "new").is_err());
}

#[test]
fn redrive_validates_policy_before_calculating_budget() {
    assert_eq!(redrive_budget(1000, 3), Ok(6000));
    for (timeout, attempts) in [(0, 3), (-1, 3), (JOB_MAX_TIMEOUT_MS + 1, 3), (1000, 0), (1000, JOB_MAX_ATTEMPTS + 1)] {
        assert!(redrive_budget(timeout, attempts).is_err());
    }
}

#[test]
fn persisted_job_state_and_attempt_have_exact_bounds() {
    for state in JOB_STATES {
        assert!(validate_job_status(state, 0).is_ok());
        assert!(validate_job_status(state, JOB_MAX_ATTEMPTS).is_ok());
    }
    assert!(validate_job_status("queued", 0).is_err());
    assert!(validate_job_status("QUEUED", -1).is_err());
    assert!(validate_job_status("FAILED", JOB_MAX_ATTEMPTS + 1).is_err());
}

#[test]
fn lease_decoder_refuses_missing_identity_and_invalid_counters() {
    let new = request();
    let lease = Lease {
        run_id: uuid::Uuid::nil(),
        epoch: 1,
        worker: "worker".into(),
        owner: new.owner,
        actor: new.actor,
        grant: new.grant,
        operation: new.operation,
        contract: new.contract,
        deployment: new.deployment,
        implementation: new.implementation,
        input: new.input,
        attempt: 1,
        run_deadline: "2026-12-30T00:00:00Z".into(),
        trace_id: None,
        reclaimed: false,
    };
    assert!(validate_job_lease(&lease).is_ok());
    let edits: [fn(&mut Lease); 11] = [
        |l| l.epoch = 0,
        |l| l.actor = 0,
        |l| l.attempt = 0,
        |l| l.attempt = JOB_MAX_ATTEMPTS + 1,
        |l| l.worker.clear(),
        |l| l.owner.clear(),
        |l| l.operation.clear(),
        |l| l.contract.clear(),
        |l| l.deployment.clear(),
        |l| l.implementation.clear(),
        |l| l.run_deadline.clear(),
    ];
    for edit in edits {
        let mut changed = lease.clone();
        edit(&mut changed);
        assert!(validate_job_lease(&changed).is_err());
    }
}

#[test]
fn signal_decisions_cover_replay_mismatch_and_closed_wait() {
    assert_eq!(signal_replay("key", "digest", "key", "digest"), SignalOutcome::Replayed);
    assert_eq!(signal_replay("key", "digest", "key", "other"), SignalOutcome::KeyMismatch);
    assert_eq!(signal_replay("key", "digest", "new", "digest"), SignalOutcome::AlreadySignalled);
    assert_eq!(signal_replay("key", "digest", "new", "other"), SignalOutcome::AlreadySignalled);
    assert_eq!(signal_not_accepted(Some("PENDING")), SignalOutcome::NotOpen);
    for state in [None, Some("WAITING"), Some("SUCCEEDED"), Some("FAILED"), Some("CANCELLED"), Some("SKIPPED")] {
        assert_eq!(signal_not_accepted(state), SignalOutcome::Closed);
    }
}
