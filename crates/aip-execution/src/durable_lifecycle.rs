//! Backend-independent decisions over persisted durable execution facts.
//! Adapters still own database-clock checks, locking, fencing and atomic writes.
use crate::durable_admission::{JOB_MAX_ATTEMPTS, JOB_MAX_TIMEOUT_MS, run_budget_ms};
use crate::workflow::{IMPLEMENTATION, SignalOutcome};
use crate::{Error, JOB_STATE_QUEUED, Lease, NewRun, Redrive, messages};

/// SQL predicate for an unsettled effect of a job, with fixed aliases e (effect) and j (owning job). It lives here so the store's
/// own redrive guard and the operator CLI read the same definition. Expired terminal receipts may have been legitimately pruned;
/// they cannot be redriven. Only exact terminal states qualify for that exception; unrecognized states remain unresolved even after expiry.
pub const PG_UNSETTLED_EFFECT: &str = "(e.state IS NULL OR e.state NOT IN ('SUCCEEDED','FAILED') OR ((j.result_expires_at IS NULL OR j.result_expires_at>clock_timestamp()) AND (e.state='SUCCEEDED' AND e.result IS NULL OR e.state='FAILED' AND (e.result IS NULL OR jsonb_typeof(e.result->'code') IS DISTINCT FROM 'string' OR length(e.result->>'code')=0 OR e.result->>'code' IN ('WIRE.EFFECT_UNKNOWN','WIRE.COMMIT_UNKNOWN','WIRE.CANCELLATION_UNCONFIRMED')))))";

/// The same predicate for a saga compensation decision. The result window of the job does not decide here: a journal row whose
/// recorded outcome is of the unknown class (`WIRE.EFFECT_UNKNOWN`, `WIRE.COMMIT_UNKNOWN`, `WIRE.CANCELLATION_UNCONFIRMED`) stays
/// unresolved after the window, because an undo must never be decided on an outcome nobody observed. Only the exemption for
/// receipts that were legitimately pruned (no result at all after the window) is kept, as in [`PG_UNSETTLED_EFFECT`]. Aliases as
/// there: e (effect), j (owning job).
pub const PG_UNSETTLED_EFFECT_FOR_COMPENSATION: &str = "(e.state IS NULL OR e.state NOT IN ('SUCCEEDED','FAILED') OR ((j.result_expires_at IS NULL OR j.result_expires_at>clock_timestamp()) AND (e.state='SUCCEEDED' AND e.result IS NULL OR e.state='FAILED' AND (e.result IS NULL OR jsonb_typeof(e.result->'code') IS DISTINCT FROM 'string' OR length(e.result->>'code')=0))) OR (e.state='FAILED' AND e.result->>'code' IN ('WIRE.EFFECT_UNKNOWN','WIRE.COMMIT_UNKNOWN','WIRE.CANCELLATION_UNCONFIRMED')))";

pub const JOB_STATES: [&str; 6] = [JOB_STATE_QUEUED, "RUNNING", "CANCEL_REQUESTED", "SUCCEEDED", "FAILED", "CANCELLED"];

/// Decoded request fields from an existing job row. Missing/malformed fields
/// cannot authorize a replay. Retry policy, refreshed grants and tracing are
/// deliberately not part of the original request identity.
pub struct RunReplay {
    pub input_digest: Option<String>,
    pub implementation: Option<String>,
    pub actor: Option<i64>,
    pub timeout_ms: Option<i64>,
    pub ttl_ms: Option<i64>,
    pub delay_ms: Option<i64>,
}

impl RunReplay {
    fn matches(&self, new: &NewRun, digest: &str, implementation: &str, timeout_ms: i64) -> bool {
        self.input_digest.as_deref() == Some(digest)
            && self.implementation.as_deref() == Some(implementation)
            && self.actor == Some(new.actor)
            && self.timeout_ms == Some(timeout_ms)
            && self.ttl_ms == Some(new.ttl_ms)
    }

    pub fn matches_job(&self, new: &NewRun, digest: &str) -> bool {
        self.matches(new, digest, &new.implementation, new.timeout_ms) && self.delay_ms == Some(new.delay_ms)
    }

    pub fn matches_workflow(&self, new: &NewRun, digest: &str, expiry_ms: i64) -> bool {
        self.matches(new, digest, IMPLEMENTATION, expiry_ms) && self.delay_ms == Some(new.delay_ms)
    }
}

/// Exact equality remains mandatory when the adapter uses a digest or a
/// collation-sensitive index to locate a candidate. This does not change
/// the existing persisted key encoding.
pub fn matches_run_scope(new: &NewRun, stored: [Option<&str>; 5]) -> bool {
    stored
        == [
            Some(new.owner.as_str()),
            Some(new.operation.as_str()),
            Some(new.contract.as_str()),
            Some(new.deployment.as_str()),
            Some(new.key.as_str()),
        ]
}

pub fn matches_message_replay(new: &messages::NewMessage, digest: &str, stored_digest: &str, owner: &str, queue: &str, key: &str) -> bool {
    stored_digest == digest && owner == new.owner && queue == new.queue && key == new.key
}

pub fn validate_job_status(state: &str, attempt: i32) -> Result<(), Error> {
    if !JOB_STATES.contains(&state) || !(0..=JOB_MAX_ATTEMPTS).contains(&attempt) {
        return Err(Error::Database("invalid persisted job lifecycle".into()));
    }
    Ok(())
}

pub fn validate_job_lease(lease: &Lease) -> Result<(), Error> {
    if lease.epoch <= 0
        || lease.actor <= 0
        || !(1..=JOB_MAX_ATTEMPTS).contains(&lease.attempt)
        || [&lease.worker, &lease.owner, &lease.operation, &lease.contract, &lease.deployment, &lease.implementation, &lease.run_deadline]
            .iter()
            .any(|value| value.is_empty())
    {
        return Err(Error::Database("invalid persisted job lease".into()));
    }
    Ok(())
}

/// Return the same refusal ordering on both backends. Retention is observed
/// from the database clock; an eligible observation is not a committed redrive.
pub fn redrive_refusal(
    state: &str,
    implementation: &str,
    retained: bool,
    stored_deployment: &str,
    deployment: &str,
) -> Result<Option<Redrive>, Error> {
    if !JOB_STATES.contains(&state) {
        return Err(Error::Database("invalid redrive state".into()));
    }
    if implementation.is_empty() {
        return Err(Error::Database("invalid redrive implementation".into()));
    }
    if state != "FAILED" || implementation == IMPLEMENTATION {
        return Ok(Some(Redrive::NotFailed));
    }
    if !retained {
        return Ok(Some(Redrive::Expired));
    }
    if stored_deployment.is_empty() {
        return Err(Error::Database("invalid redrive deployment".into()));
    }
    if stored_deployment != deployment {
        return Ok(Some(Redrive::DeploymentChanged));
    }
    Ok(None)
}

pub fn redrive_budget(timeout_ms: i64, attempts: i32) -> Result<i64, Error> {
    if !(1..=JOB_MAX_TIMEOUT_MS).contains(&timeout_ms) || !(1..=JOB_MAX_ATTEMPTS).contains(&attempts) {
        return Err(Error::Database("invalid persisted job retry policy".into()));
    }
    Ok(run_budget_ms(timeout_ms, attempts, 0))
}

pub fn signal_replay(stored_key: &str, stored_digest: &str, key: &str, digest: &str) -> SignalOutcome {
    match (stored_key == key, stored_digest == digest) {
        (true, true) => SignalOutcome::Replayed,
        (true, false) => SignalOutcome::KeyMismatch,
        (false, _) => SignalOutcome::AlreadySignalled,
    }
}

/// Only invoked after the adapter's conditional wait update failed.
pub fn signal_not_accepted(state: Option<&str>) -> SignalOutcome {
    match state {
        Some("PENDING") => SignalOutcome::NotOpen,
        _ => SignalOutcome::Closed,
    }
}

#[cfg(test)]
mod tests;
