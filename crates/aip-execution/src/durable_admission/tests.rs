use super::*;
use serde_json::json;

fn run() -> NewRun {
    NewRun {
        owner: "tenant:1".into(),
        actor: 1,
        grant: json!({"role":"member"}),
        operation: "measure".into(),
        contract: "contract".into(),
        deployment: "deployment".into(),
        implementation: "impl".into(),
        input: json!({"values":[1,null,"한글"],"amount":"1.25"}),
        key: "request-1".into(),
        timeout_ms: 1000,
        max_attempts: 3,
        ttl_ms: 60_000,
        delay_ms: 0,
        trace_id: Some("trace".into()),
    }
}

fn message() -> messages::NewMessage {
    messages::NewMessage {
        owner: "tenant:1".into(),
        queue: "reports.daily".into(),
        key: "request-1".into(),
        payload: run().input,
        max_deliveries: 3,
        ttl_ms: 60_000,
        delay_ms: 0,
    }
}

#[test]
fn normal_request_preserves_existing_json_bytes_and_digest() {
    let r = run();
    let expected = serde_json::to_vec(&r.input).unwrap();
    for prepared in [prepare_job(&r).unwrap(), prepare_workflow(&r).unwrap()] {
        assert_eq!(prepared.text.as_bytes(), expected);
        assert_eq!(prepared.digest, format!("{:x}", Sha256::digest(&expected)));
    }
    for limit in [MessageOwnerLimit::Postgres, MessageOwnerLimit::Mysql] {
        let prepared = prepare_message(&message(), limit).unwrap();
        assert_eq!(prepared.text.as_bytes(), expected);
        assert_eq!(prepared.digest, format!("{:x}", Sha256::digest(&expected)));
    }
}

#[test]
fn invalid_run_identity_is_rejected_for_jobs_and_workflows() {
    let edits: [fn(&mut NewRun); 12] = [
        |r| r.actor = 0,
        |r| r.owner.clear(),
        |r| r.operation.clear(),
        |r| r.contract.clear(),
        |r| r.deployment.clear(),
        |r| r.key.clear(),
        |r| r.key = "x".repeat(257),
        |r| r.ttl_ms = 0,
        |r| r.key = "bad\0key".into(),
        |r| r.trace_id = Some("bad\0trace".into()),
        |r| r.grant = json!({"nested":{"bad\0key":true}}),
        |r| r.input = json!({"nested":["bad\0value"]}),
    ];
    for edit in edits {
        let mut r = run();
        edit(&mut r);
        assert!(matches!(prepare_job(&r), Err(Error::InvalidRun)));
        assert!(matches!(prepare_workflow(&r), Err(Error::InvalidRun)));
    }
}

#[test]
fn jobs_and_workflows_preserve_distinct_policy() {
    let mut r = run();
    r.implementation.clear();
    r.timeout_ms = 0;
    r.max_attempts = 0;
    assert!(prepare_workflow(&r).is_ok());
    assert!(matches!(prepare_job(&r), Err(Error::InvalidRun)));
    let mut r = run();
    r.delay_ms = 1;
    assert!(prepare_job(&r).is_ok());
    assert!(prepare_workflow(&r).is_ok());
    assert!(validate_workflow_delay(r.delay_ms, 2).is_ok());
    assert!(matches!(validate_workflow_delay(r.delay_ms, 1), Err(Error::InvalidRun)));
    assert!(matches!(validate_workflow_delay(-1, 100), Err(Error::InvalidRun)));
    assert!(matches!(validate_workflow_delay(JOB_MAX_TIMEOUT_MS + 1, JOB_MAX_TIMEOUT_MS + 2), Err(Error::InvalidRun)));
    assert!(validate_workflow_delay(JOB_MAX_TIMEOUT_MS, JOB_MAX_TIMEOUT_MS + 1).is_ok());
    r.delay_ms = JOB_MAX_TIMEOUT_MS;
    r.timeout_ms = JOB_MAX_TIMEOUT_MS;
    r.max_attempts = JOB_MAX_ATTEMPTS;
    r.key = "x".repeat(256);
    assert!(prepare_job(&r).is_ok());
    r.max_attempts += 1;
    assert!(prepare_job(&r).is_err());
}

#[test]
fn payload_boundary_counts_serialized_utf8_bytes() {
    let exact = json!("x".repeat(JOB_MAX_PAYLOAD_BYTES - 2));
    let over = json!("x".repeat(JOB_MAX_PAYLOAD_BYTES - 1));
    assert_eq!(prepare_job_output(&exact).unwrap().len(), JOB_MAX_PAYLOAD_BYTES);
    assert_eq!(prepare_job_output(&over), Err(Error::PayloadTooLarge));
    let mut r = run();
    r.input = over;
    assert!(matches!(prepare_job(&r), Err(Error::PayloadTooLarge)));
    assert!(matches!(prepare_workflow(&r), Err(Error::PayloadTooLarge)));
    let mut m = message();
    m.payload = json!("é".repeat((MESSAGE_MAX_PAYLOAD_BYTES - 2) / 2));
    assert_eq!(prepare_message(&m, MessageOwnerLimit::Mysql).unwrap().text.len(), MESSAGE_MAX_PAYLOAD_BYTES);
    m.payload = json!("é".repeat(MESSAGE_MAX_PAYLOAD_BYTES / 2));
    assert!(matches!(prepare_message(&m, MessageOwnerLimit::Postgres), Err(messages::Error::PayloadTooLarge)));
}

#[test]
fn deterministic_output_refusal_is_terminal_not_database_error() {
    for value in [json!({"x":"bad\0"}), json!([{"bad\0key":null}])] {
        assert_eq!(prepare_job_output(&value).unwrap_err().output_failure_code(), Some("WIRE.OUTPUT_INVALID"));
    }
    assert_eq!(prepare_job_output(&json!("x".repeat(JOB_MAX_PAYLOAD_BYTES))).unwrap_err().output_failure_code(), Some("WIRE.OUTPUT_TOO_LARGE"));
    assert_eq!(Error::Database("connection lost".into()).output_failure_code(), None);
    assert!(prepare_job_output(&json!({"literal":"\\u0000"})).is_ok());
}

#[test]
fn claim_refuses_invalid_priorities_scope_and_worker() {
    assert!(validate_claim("worker", &[("measure".into(), 2)], &QueueScope::All).is_ok());
    assert!(validate_claim("worker\0", &[], &QueueScope::All).is_err());
    assert!(validate_claim("worker", &[("measure\0".into(), 1)], &QueueScope::All).is_err());
    assert!(validate_claim("worker", &[("measure".into(), 3)], &QueueScope::All).is_err());
    assert!(validate_claim("worker", &[], &QueueScope::Only(vec!["".into()])).is_err());
    assert!(validate_claim("worker", &[], &QueueScope::Only(vec!["measure".into(); 1025])).is_err());
}

#[test]
fn message_common_validation_and_explicit_storage_limits() {
    for limit in [MessageOwnerLimit::Postgres, MessageOwnerLimit::Mysql] {
        let edits: [fn(&mut messages::NewMessage); 7] = [
            |m| m.queue = "bad queue".into(),
            |m| m.key = "bad\nkey".into(),
            |m| m.max_deliveries = 0,
            |m| m.max_deliveries = MESSAGE_MAX_DELIVERIES + 1,
            |m| m.ttl_ms = MESSAGE_MAX_TTL_MS + 1,
            |m| m.delay_ms = MESSAGE_MAX_DELAY_MS + 1,
            |m| m.payload = json!({"nested":["bad\0"]}),
        ];
        for edit in edits {
            let mut m = message();
            edit(&mut m);
            assert!(matches!(prepare_message(&m, limit), Err(messages::Error::InvalidMessage)));
        }
    }
    let mut m = message();
    m.owner = "x".repeat(256);
    assert!(prepare_message(&m, MessageOwnerLimit::Postgres).is_ok());
    assert!(matches!(prepare_message(&m, MessageOwnerLimit::Mysql), Err(messages::Error::InvalidMessage)));
    m.owner = "é".repeat(127);
    assert!(prepare_message(&m, MessageOwnerLimit::Mysql).is_ok());
    m.owner.push('é');
    assert!(prepare_message(&m, MessageOwnerLimit::Mysql).is_err());
}

#[test]
fn message_claim_and_nack_bounds_and_error_codes() {
    assert!(validate_message_claim("worker", MESSAGE_MIN_LEASE_MS).is_ok());
    assert!(validate_message_claim("worker", MESSAGE_MAX_LEASE_MS).is_ok());
    assert_eq!(validate_message_claim("worker", MESSAGE_MIN_LEASE_MS - 1), Err(messages::Error::InvalidLease));
    assert_eq!(validate_message_claim("worker", MESSAGE_MAX_LEASE_MS + 1), Err(messages::Error::InvalidLease));
    assert!(validate_message_nack("retry", Some(0)).is_ok());
    assert!(validate_message_nack("retry", Some(MESSAGE_MAX_DELAY_MS)).is_ok());
    assert!(validate_message_nack("retry", Some(-1)).is_err());
    assert!(validate_message_nack("retry", Some(MESSAGE_MAX_DELAY_MS + 1)).is_err());
    assert!(validate_message_nack("bad\0error", None).is_err());
}

#[test]
fn retry_budget_matches_existing_schedule_and_saturates() {
    assert_eq!(run_budget_ms(1000, 1, 0), 1000);
    assert_eq!(run_budget_ms(1000, 3, 500), 6500);
    assert_eq!(run_budget_ms(1000, 10, 0), 161_000);
    assert_eq!(run_budget_ms(i64::MAX, 10, 1), i64::MAX);
}
