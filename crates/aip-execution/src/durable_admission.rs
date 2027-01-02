//! Shared durable admission; adapters own transactions, SQL, and physical limits.
use crate::{Error, NewRun, QueueScope, messages};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const JOB_MAX_PAYLOAD_BYTES: usize = 1 << 20;
pub const JOB_MAX_TIMEOUT_MS: i64 = 24 * 60 * 60 * 1000;
pub const JOB_MAX_ATTEMPTS: i32 = 10;
pub const MESSAGE_MAX_PAYLOAD_BYTES: usize = 512 << 10;
pub const MESSAGE_MAX_TTL_MS: i64 = 365 * 24 * 60 * 60 * 1000;
pub const MESSAGE_MAX_DELAY_MS: i64 = 24 * 60 * 60 * 1000;
pub const MESSAGE_MAX_LEASE_MS: i64 = 24 * 60 * 60 * 1000;
pub const MESSAGE_MIN_LEASE_MS: i64 = 100;
pub const MESSAGE_MAX_DELIVERIES: i32 = 100;
pub const MESSAGE_MAX_PAGE_SIZE: i64 = 1_000;

#[derive(Debug)]
pub struct PreparedDocument {
    pub text: String,
    pub digest: String,
}

enum DocumentError {
    Invalid,
    TooLarge,
    Serialize(String),
}

fn document_text(value: &Value, max: usize) -> Result<String, DocumentError> {
    // PG jsonb cannot represent U+0000. Require the same portable input on both adapters.
    if !messages::valid_message_payload(value) {
        return Err(DocumentError::Invalid);
    }
    let text = serde_json::to_string(value).map_err(|error| DocumentError::Serialize(error.to_string()))?;
    if text.len() > max {
        return Err(DocumentError::TooLarge);
    }
    Ok(text)
}

fn document(text: String) -> PreparedDocument {
    let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
    PreparedDocument { text, digest }
}

fn run_error(error: DocumentError) -> Error {
    match error {
        DocumentError::Invalid => Error::InvalidRun,
        DocumentError::TooLarge => Error::PayloadTooLarge,
        DocumentError::Serialize(reason) => Error::Database(reason),
    }
}

fn message_error(error: DocumentError) -> messages::Error {
    match error {
        DocumentError::Invalid => messages::Error::InvalidMessage,
        DocumentError::TooLarge => messages::Error::PayloadTooLarge,
        DocumentError::Serialize(reason) => messages::Error::Database(reason),
    }
}

fn validate_run_identity(new: &NewRun) -> Result<(), Error> {
    if new.actor <= 0
        || new.key.len() > 256
        || new.ttl_ms <= 0
        || [&new.owner, &new.operation, &new.contract, &new.deployment, &new.key].iter().any(|value| value.is_empty() || value.contains('\0'))
        || new.trace_id.as_ref().is_some_and(|value| value.contains('\0'))
        || !messages::valid_message_payload(&new.grant)
    {
        return Err(Error::InvalidRun);
    }
    Ok(())
}

pub fn prepare_job(new: &NewRun) -> Result<PreparedDocument, Error> {
    validate_run_identity(new)?;
    if new.implementation.is_empty()
        || new.implementation.contains('\0')
        || !(1..=JOB_MAX_TIMEOUT_MS).contains(&new.timeout_ms)
        || !(1..=JOB_MAX_ATTEMPTS).contains(&new.max_attempts)
        || !(0..=JOB_MAX_TIMEOUT_MS).contains(&new.delay_ms)
    {
        return Err(Error::InvalidRun);
    }
    document_text(&new.input, JOB_MAX_PAYLOAD_BYTES).map(document).map_err(run_error)
}

/// Parent jobs take implementation and deadline from the compiled workflow Spec.
pub fn prepare_workflow(new: &NewRun) -> Result<PreparedDocument, Error> {
    validate_run_identity(new)?;
    if !(0..=JOB_MAX_TIMEOUT_MS).contains(&new.delay_ms) {
        return Err(Error::InvalidRun);
    }
    document_text(&new.input, JOB_MAX_PAYLOAD_BYTES).map(document).map_err(run_error)
}

/// A deferred workflow consumes its existing expiry budget from acceptance.
/// The delay uses the existing job envelope bound and cannot exhaust that budget.
pub fn validate_workflow_delay(delay_ms: i64, expiry_ms: i64) -> Result<(), Error> {
    if !(0..=JOB_MAX_TIMEOUT_MS).contains(&delay_ms) || delay_ms >= expiry_ms {
        return Err(Error::InvalidRun);
    }
    Ok(())
}

pub fn prepare_job_output(output: &Value) -> Result<String, Error> {
    document_text(output, JOB_MAX_PAYLOAD_BYTES).map_err(run_error)
}

pub fn validate_claim(worker: &str, priorities: &[(String, i32)], scope: &QueueScope) -> Result<(), Error> {
    let (operations, _) = scope.parts();
    if operations.len() > 1024
        || operations.iter().any(|operation| operation.is_empty() || operation.contains('\0'))
        || worker.is_empty()
        || worker.len() > 256
        || worker.contains('\0')
        || priorities.len() > 1024
        || priorities.iter().any(|(operation, level)| operation.contains('\0') || !(0..=2).contains(level))
    {
        return Err(Error::InvalidRun);
    }
    Ok(())
}

/// Existing deadline calculation for enqueue and redrive; SQL retry fencing is unchanged.
pub fn run_budget_ms(timeout_ms: i64, max_attempts: i32, initial_delay_ms: i64) -> i64 {
    let retry_budget = (1..max_attempts).map(|attempt| (1000_i64.saturating_mul(1_i64 << (attempt - 1).min(15))).min(30_000)).sum::<i64>();
    initial_delay_ms.saturating_add(timeout_ms.saturating_mul(i64::from(max_attempts))).saturating_add(retry_budget)
}

/// Admission snapshots attempts and the absolute budget, not mutable service
/// retry timing. A later config change cannot extend that absolute budget;
/// a custom retry that does not fit expires safely.
pub fn run_budget_ms_with_backoff(timeout_ms: i64, max_attempts: i32, initial_delay_ms: i64, policy: crate::job_backoff::BackoffPolicy) -> i64 {
    if policy == crate::job_backoff::BackoffPolicy::default() {
        return run_budget_ms(timeout_ms, max_attempts, initial_delay_ms);
    }
    let retry_budget = (1..max_attempts).map(|attempt| policy.wait_cap_ms(attempt)).sum::<i64>();
    initial_delay_ms.saturating_add(timeout_ms.saturating_mul(i64::from(max_attempts))).saturating_add(retry_budget)
}

/// Preserve the existing physical owner bounds; widening an indexed column requires a migration.
#[derive(Clone, Copy, Debug)]
pub enum MessageOwnerLimit {
    Postgres,
    Mysql,
}

impl MessageOwnerLimit {
    fn bytes(self) -> usize {
        match self {
            Self::Postgres => 512,
            Self::Mysql => 255,
        }
    }
}

fn bounded_text(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

pub fn validate_message_scope(owner: &str, queue: &str, limit: MessageOwnerLimit) -> Result<(), messages::Error> {
    if !bounded_text(owner, limit.bytes())
        || queue.is_empty()
        || queue.len() > 128
        || !queue.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(messages::Error::InvalidMessage);
    }
    Ok(())
}

pub fn prepare_message(new: &messages::NewMessage, limit: MessageOwnerLimit) -> Result<PreparedDocument, messages::Error> {
    validate_message_scope(&new.owner, &new.queue, limit)?;
    if !bounded_text(&new.key, 256)
        || !(1..=MESSAGE_MAX_DELIVERIES).contains(&new.max_deliveries)
        || !(1..=MESSAGE_MAX_TTL_MS).contains(&new.ttl_ms)
        || !(0..=MESSAGE_MAX_DELAY_MS).contains(&new.delay_ms)
    {
        return Err(messages::Error::InvalidMessage);
    }
    document_text(&new.payload, MESSAGE_MAX_PAYLOAD_BYTES).map(document).map_err(message_error)
}

pub fn validate_message_claim(worker: &str, lease_ms: i64) -> Result<(), messages::Error> {
    if !bounded_text(worker, 256) || !(MESSAGE_MIN_LEASE_MS..=MESSAGE_MAX_LEASE_MS).contains(&lease_ms) {
        return Err(messages::Error::InvalidLease);
    }
    Ok(())
}

pub fn validate_message_nack(error: &str, delay_ms: Option<i64>) -> Result<(), messages::Error> {
    if !bounded_text(error, 512) || delay_ms.is_some_and(|ms| !(0..=MESSAGE_MAX_DELAY_MS).contains(&ms)) {
        return Err(messages::Error::InvalidMessage);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
