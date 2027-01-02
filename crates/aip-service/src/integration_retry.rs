//! `workers.integrations[].retry` (D-8b): the provider statuses a durable job retries for one integration.
//!
//! Without it an answer such as 429 or 503 is a successful call whose status the extension reads, and the effect journal replays
//! it on every later attempt. With it the server journals a retryable failure instead (same digest, so the next attempt resends
//! under the same provider idempotency key) and the job attempt ends as `WIRE.INTEGRATION_RETRY_STATUS`, retried by the job policy
//! (`job_policies[].max_attempts`, `backoff`). The provider's `Retry-After` can only lengthen the wait. PostgreSQL only.
use aip_execution::integrations::{RETRYABLE_STATUSES, StatusRetry};
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntegrationRetryConfig {
    /// Distinct statuses out of 425, 429, 503 (the statuses that say the request was not processed). Only an answer that arrived can match; a lost response stays
    /// an unknown effect.
    pub statuses: Vec<u16>,
    /// Lengthens the wait before the next attempt to the provider's `Retry-After` (delta-seconds or HTTP-date), cut to 300 seconds,
    /// when that is longer than the job's backoff. `false` keeps the job's backoff alone.
    #[serde(default = "default_honor_retry_after")]
    pub honor_retry_after: bool,
}

fn default_honor_retry_after() -> bool {
    true
}

impl IntegrationRetryConfig {
    /// The first rule broken, in words, for the integration `name`.
    pub(crate) fn problem(&self, name: &str) -> Option<String> {
        StatusRetry::new(&self.statuses, self.honor_retry_after).err().map(|_| {
            let allowed = RETRYABLE_STATUSES.iter().map(u16::to_string).collect::<Vec<_>>().join("·");
            format!("'{name}': retry.statuses는 {allowed} 중 서로 다른 값 1개 이상이어야 함(받은 값 {:?})", self.statuses)
        })
    }

    pub(crate) fn rule(&self) -> Option<StatusRetry> {
        StatusRetry::new(&self.statuses, self.honor_retry_after).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(value: serde_json::Value) -> Result<IntegrationRetryConfig, serde_json::Error> {
        serde_json::from_value(value)
    }

    #[test]
    fn honouring_is_the_default_and_unknown_keys_are_refused() {
        let config = parse(json!({"statuses":[429,503]})).unwrap();
        assert!(config.honor_retry_after && config.problem("crm").is_none() && config.rule().is_some());
        assert!(!parse(json!({"statuses":[429],"honor_retry_after":false})).unwrap().honor_retry_after);
        for bad in
            [json!({}), json!({"statuses":[429],"max_wait_ms":5}), json!({"statuses":"429"}), json!({"statuses":[429],"honor_retry_after":null})]
        {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
    }

    fn integration(extra: serde_json::Value) -> crate::IntegrationConfig {
        let mut config = json!({"name":"crm","url":"http://127.0.0.1:9/hook","method":"POST","timeout_ms":1000,"max_request_bytes":1024,
            "max_response_bytes":1024,"allow_loopback":true});
        config.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        serde_json::from_value(config).unwrap()
    }

    fn refusal(extra: serde_json::Value) -> Option<String> {
        crate::validate_integrations_shape(&[integration(extra)]).err().map(|value| {
            assert_eq!(value["code"], "INTEGRATION_CONFIG", "{value}");
            value["message"].as_str().unwrap_or_default().to_owned()
        })
    }

    #[test]
    fn the_integration_config_accepts_a_declaration_and_refuses_bad_ones_with_the_existing_code() {
        assert!(refusal(json!({})).is_none());
        assert!(refusal(json!({"retry":{"statuses":[429,503],"honor_retry_after":true}})).is_none());
        assert!(refusal(json!({"retry":{"statuses":[425,429,503],"honor_retry_after":false}})).is_none());
        for bad in [
            json!([]),
            json!([429, 429]),
            json!([200]),
            json!([404]),
            json!([501]),
            json!([408]),
            json!([500]),
            json!([502]),
            json!([504]),
            json!([429, 418]),
        ] {
            let message = refusal(json!({"retry":{"statuses":bad}})).unwrap_or_else(|| panic!("accepted {bad}"));
            assert!(message.contains("retry.statuses") && message.contains("'crm'") && !message.contains("127.0.0.1"), "{bad}: {message}");
        }
        let stream = refusal(json!({"retry":{"statuses":[503]},"stream":{"format":"sse","max_frame_bytes":1024,"max_frames":10,"timeout_ms":1000}}));
        assert!(stream.is_some_and(|message| message.contains("stream endpoint")));
        // A status of the wrong type or a misspelt key is refused when the file is read, like every other integration setting.
        let parse = |extra: serde_json::Value| {
            let mut config = json!({"name":"crm","url":"u","method":"POST","timeout_ms":1,"max_request_bytes":1,"max_response_bytes":1});
            config.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            serde_json::from_value::<crate::IntegrationConfig>(config)
        };
        for bad in [json!({"retry":{"statuses":["429"]}}), json!({"retry":{"statuses":[429],"max_wait":5}}), json!({"retry":{}})] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
        // An explicit null is the same as leaving it out: nothing is declared.
        assert!(parse(json!({"retry":null})).unwrap().retry.is_none());
    }

    #[tokio::test]
    async fn the_declaration_reaches_only_its_endpoint_and_leaves_the_fingerprint_alone() {
        let plain = crate::build_broker(&[integration(json!({}))]).await.unwrap().unwrap();
        let declared = crate::build_broker(&[integration(json!({"retry":{"statuses":[429,503]}}))]).await.unwrap().unwrap();
        assert!(!plain.has_status_retry("crm") && declared.has_status_retry("crm"));
        // It changes what happens after an answer, not what a call means, so job digests and the deployment fence keep their values.
        assert_eq!(plain.fingerprint(), declared.fingerprint());
    }

    #[test]
    fn only_documented_distinct_statuses_pass() {
        for bad in [
            json!([]),
            json!([429, 429]),
            json!([200]),
            json!([404]),
            json!([501]),
            json!([408]),
            json!([500]),
            json!([502]),
            json!([504]),
            json!([429, 418]),
            json!([0]),
            json!([65535]),
        ] {
            let config = parse(json!({"statuses":bad})).unwrap();
            assert!(config.problem("crm").is_some_and(|text| text.contains("'crm'")), "{bad}");
            assert!(config.rule().is_none(), "{bad}");
        }
        assert!(parse(json!({"statuses":[-1]})).is_err());
        assert!(parse(json!({"statuses":[65536]})).is_err());
        let all = parse(json!({"statuses":RETRYABLE_STATUSES})).unwrap();
        assert!(all.problem("crm").is_none());
        // The documented ceiling (product/MANAGED-EXECUTION.md) is the constant the broker applies.
        assert_eq!(aip_execution::integrations::MAX_HONORED_RETRY_AFTER.as_secs(), 300);
    }
}
