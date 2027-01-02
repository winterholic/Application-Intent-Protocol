//! Explicit answered-status retry policy. No transport resend is performed
//! here; only the existing durable effect journal may reopen a confirmed
//! response under the same provider idempotency key.
use serde_json::{Value, json};
pub const MAX_RETRY_STATUSES: usize = 32;
pub const MAX_RETRY_HINT_MS: i64 = 3_600_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusRetryPolicy {
    statuses: Vec<u16>,
    honor_retry_after: bool,
}

impl StatusRetryPolicy {
    pub fn new(mut statuses: Vec<u16>, honor_retry_after: bool) -> Result<Self, &'static str> {
        if statuses.is_empty() || statuses.len() > MAX_RETRY_STATUSES || statuses.iter().any(|status| !(400..=599).contains(status)) {
            return Err("retry.statuses must contain 1..32 distinct HTTP 4xx/5xx statuses");
        }
        statuses.sort_unstable();
        if statuses.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err("retry.statuses must not contain duplicates");
        }
        Ok(Self { statuses, honor_retry_after })
    }
    pub fn statuses(&self) -> &[u16] { &self.statuses }
    pub fn honor_retry_after(&self) -> bool { self.honor_retry_after }

    pub fn answered(&self, response: &super::IntegrationResponse) -> Option<AnsweredRetry> {
        if self.statuses.binary_search(&response.status).is_err() { return None; }
        let after_ms = if self.honor_retry_after {
            response.retry_after_seconds.and_then(|seconds| seconds.checked_mul(1000)).and_then(|ms| i64::try_from(ms).ok()).filter(|ms| (0..=MAX_RETRY_HINT_MS).contains(ms))
        } else { None };
        Some(AnsweredRetry { status: response.status, after_ms })
    }

    pub fn permits_marker(&self, marker: &Value) -> bool {
        AnsweredRetry::from_marker(marker).is_some_and(|retry| self.statuses.binary_search(&retry.status).is_ok() && (self.honor_retry_after || retry.after_ms.is_none()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnsweredRetry {
    status: u16,
    after_ms: Option<i64>,
}

impl AnsweredRetry {
    pub fn status(self) -> u16 { self.status }
    pub fn after_ms(self) -> Option<i64> { self.after_ms }

    /// Exact confirmed response marker, never a provider body, URL, token,
    /// raw idempotency key or caller-controlled status.
    pub fn marker(self) -> Value {
        json!({"code":"WIRE.RETRY_LATER","retryableHttp":true,"answeredStatus":self.status,"afterMs":self.after_ms})
    }

    pub fn from_marker(marker: &Value) -> Option<Self> {
        let status = u16::try_from(marker["answeredStatus"].as_u64()?).ok()?;
        if !(400..=599).contains(&status) { return None; }
        let after_ms = match marker.get("afterMs")? {
            Value::Null => None,
            value => Some(value.as_i64().filter(|ms| (0..=MAX_RETRY_HINT_MS).contains(ms))?),
        };
        let retry = Self { status, after_ms };
        (marker == &retry.marker()).then_some(retry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_completed_response_is_the_only_exact_reopen_marker() {
        let policy = StatusRetryPolicy::new(vec![503,429],true).unwrap();
        assert_eq!(policy.statuses(),&[429,503]);
        assert!(StatusRetryPolicy::new(vec![429,429],true).is_err());
        assert!(StatusRetryPolicy::new(vec![200],false).is_err());
        let response = super::super::IntegrationResponse { status:429,body:json!({"opaque":"discarded"}),retry_after_seconds:Some(2) };
        let retry=policy.answered(&response).unwrap();
        assert_eq!(retry.after_ms(),Some(2000));
        let marker=retry.marker();assert!(policy.permits_marker(&marker));
        assert!(!marker.to_string().contains("opaque"));
        assert!(!StatusRetryPolicy::new(vec![429],false).unwrap().permits_marker(&marker));
        for bad in [json!({"code":"WIRE.RETRY_LATER","retryableHttp":true}),json!({"code":"WIRE.RETRY_LATER","retryableHttp":true,"answeredStatus":429,"afterMs":3600001}),json!({"code":"WIRE.RETRY_LATER","retryableHttp":true,"answeredStatus":500,"afterMs":null}),json!({"code":"WIRE.RETRY_LATER","retryableHttp":true,"answeredStatus":429,"afterMs":null,"extra":true})] {
            assert!(!policy.permits_marker(&bad));
        }
    }
}
