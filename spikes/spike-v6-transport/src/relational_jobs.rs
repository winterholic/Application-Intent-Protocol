//! Adapter-owned durable execution. The transport retains authentication, contract and request limits;
//! the provider owns its database transactions, leases and worker lifetime.
use crate::auth::DurablePrincipal;
use crate::triggers::ServicePrincipal;
use serde_json::Value;
use spike_v2_read::backend::BackendFuture;
use std::sync::Arc;

/// Adapter requests use the transport's key grammar, including Unicode and invisible-character rejection.
pub fn valid_key(key: &str) -> bool {
    crate::valid_key(key)
}

/// Replayed business rejections keep the same public code on every database adapter.
pub fn data_error(code: &str) -> &'static str {
    crate::durable::data_error(code)
}

/// Project a known nested worker failure consistently on first delivery and journal replay.
pub fn nested_error(code: &str) -> &'static str {
    crate::durable::nested_error(code)
}

/// Validate the nested call envelope, typed input, depth and non-amplifying grants
/// before claiming an effect key or replaying a stored result.
pub fn nested_job_capabilities(
    facts: &Value,
    name: &str,
    input: &Value,
    wire: spike_v2_read::id_wire::IdWire,
    parent_caps: &[String],
    depth: usize,
) -> Result<Vec<String>, &'static str> {
    crate::durable::nested_job_capabilities(facts, name, input, wire, parent_caps, depth)
}

/// Both relational adapters use the same retry marker grammar and evidence rules.
pub fn pure_nested_operation(operation: &Value) -> bool {
    crate::durable::pure_nested_operation(operation)
}

pub fn retryable_nested_journal_result(operation: &Value, result: &Value) -> bool {
    crate::durable::retryable_nested_journal_result(operation, result)
}

pub fn nested_retry_marker(operation: &Value, code: &str, failed_before_invoke: bool, prior_uncertain: bool) -> Option<Value> {
    crate::durable::nested_retry_marker(operation, code, failed_before_invoke, prior_uncertain)
}

/// An unresolved nested outcome must not become a terminal failure receipt.
pub fn nested_unresolved_code(code: &str) -> Option<&'static str> {
    crate::durable::nested_unresolved_code(code)
}

pub fn retryable_http_journal_result(result: &Value, webhook: bool, query: bool) -> bool {
    crate::durable::retryable_http_journal_result(result, webhook, query)
}

/// Preserve uncertainty when the direct worker exit or configured cgroup
/// cleanup could not be observed.
pub fn stopped_worker_outcome(result: Result<Value, &'static str>, stopped: bool) -> Result<Value, &'static str> {
    crate::durable::stopped_worker_outcome(result, stopped)
}

pub fn cancellation_can_be_confirmed(result: &Result<Value, &'static str>, pending: bool) -> bool {
    crate::durable::cancellation_can_be_confirmed(result, pending)
}

pub trait RelationalJobs: Send + Sync {
    fn handle<'a>(&'a self, path: &'a str, body: &'a Value, grant: &'a DurablePrincipal) -> BackendFuture<'a, Value>;
    /// Dropping this future must also stop its workers. The server owns and cancels it on shutdown.
    fn supervise(self: Arc<Self>) -> BackendFuture<'static, ()>;
    /// Accepts a job for a server trigger (inbound webhook) as the operator-bound service principal. The adapter reads the
    /// principal binding at submission time, so a revoked or disabled principal stops future triggers without a restart.
    fn submit_service<'a>(
        &'a self,
        principal: &'a ServicePrincipal,
        operation: &'a str,
        input: &'a Value,
        key: &'a str,
    ) -> BackendFuture<'a, Result<aip_execution::Run, &'static str>> {
        let _ = (principal, operation, input, key);
        Box::pin(async { Err("WIRE.NOT_AVAILABLE") })
    }
}
