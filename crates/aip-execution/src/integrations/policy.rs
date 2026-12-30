//! Pure integration admission shared by operator configuration and the broker.
//! No transport, credential resolution, or dispatch occurs here.
use super::{MAX_BODY_BYTES, MAX_TIMEOUT, MAX_QUERY_PARAMS, MAX_STREAM_BYTES, MAX_STREAM_FRAMES, MAX_STREAM_TIMEOUT, valid_query_name};
use std::{collections::BTreeSet, time::Duration};

pub fn valid_endpoint_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 128
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

pub fn valid_endpoint_method(method: &str) -> bool {
    matches!(method, "GET" | "POST" | "PUT" | "PATCH" | "DELETE")
}

pub struct EndpointLimits {
    pub timeout: Duration,
    pub request_bytes: usize,
    pub response_bytes: usize,
}

impl EndpointLimits {
    pub fn problem(&self, streaming: bool) -> Option<&'static str> {
        let max_response = if streaming { MAX_STREAM_BYTES } else { MAX_BODY_BYTES };
        if self.timeout.is_zero() || self.timeout > MAX_TIMEOUT {
            Some("timeout_ms")
        } else if !(1..=MAX_BODY_BYTES).contains(&self.request_bytes) {
            Some("max_request_bytes")
        } else if !(1..=max_response).contains(&self.response_bytes) {
            Some("max_response_bytes")
        } else {
            None
        }
    }
}

pub struct StreamLimits {
    pub frame_bytes: usize,
    pub frames: usize,
    pub timeout: Duration,
}

impl StreamLimits {
    pub fn problem(&self, endpoint: &EndpointLimits) -> Option<&'static str> {
        if !(1..=endpoint.response_bytes).contains(&self.frame_bytes) {
            Some("stream.max_frame_bytes")
        } else if !(1..=MAX_STREAM_FRAMES).contains(&self.frames) {
            Some("stream.max_frames")
        } else if self.timeout.is_zero() || self.timeout < endpoint.timeout || self.timeout > MAX_STREAM_TIMEOUT {
            Some("stream.timeout_ms")
        } else {
            None
        }
    }
}

/// Validate only operator-declared query names. Runtime still checks
/// resolved credential values and the destination URL.
pub fn query_policy_problem(method: &str, allowed: &[String], secret: Option<&str>) -> Option<&'static str> {
    if allowed.is_empty() && secret.is_none() {
        return None;
    }
    if method != "GET" {
        return Some("query_params·secret_query_env (GET only)");
    }
    let names: BTreeSet<_> = allowed.iter().map(String::as_str).collect();
    if names.len() != allowed.len() || names.len() > MAX_QUERY_PARAMS || !names.iter().all(|name| valid_query_name(name)) {
        return Some("query_params");
    }
    if secret.is_some_and(|name| !valid_query_name(name) || names.contains(name)) {
        return Some("secret_query_env.name");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_and_stream_limits_share_the_same_request_bounds() {
        let mut limits = EndpointLimits { timeout: MAX_TIMEOUT, request_bytes: MAX_BODY_BYTES, response_bytes: MAX_BODY_BYTES };
        assert_eq!(limits.problem(false), None);
        limits.response_bytes = MAX_STREAM_BYTES;
        assert_eq!(limits.problem(false), Some("max_response_bytes"));
        assert_eq!(limits.problem(true), None);
        let mut stream = StreamLimits { frame_bytes: MAX_STREAM_BYTES, frames: MAX_STREAM_FRAMES, timeout: MAX_STREAM_TIMEOUT };
        assert_eq!(stream.problem(&limits), None);
        stream.timeout = Duration::from_millis(1);
        assert_eq!(stream.problem(&limits), Some("stream.timeout_ms"));
        limits.request_bytes += 1;
        assert_eq!(limits.problem(true), Some("max_request_bytes"));
    }

    #[test]
    fn operator_query_names_have_one_admission_contract() {
        assert_eq!(query_policy_problem("GET", &["page".into()], Some("key")), None);
        assert_eq!(query_policy_problem("GET", &["page".into(), "page".into()], None), Some("query_params"));
        assert_eq!(query_policy_problem("GET", &["page".into()], Some("page")), Some("secret_query_env.name"));
        assert!(query_policy_problem("POST", &["page".into()], None).is_some());
        assert!(query_policy_problem("GET", &["bad name".into()], None).is_some());
        assert!(valid_endpoint_method("PATCH"));
        assert!(!valid_endpoint_method("get"));
    }
}
