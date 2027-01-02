//! Service configuration for schedules and inbound webhooks.
//!
//! Both run as an operator-bound principal named by `principal` (the subject registered with
//! `aip service principal bind`) under the configured token issuer. Secrets come only from the named
//! process environment variable.
use serde::Deserialize;
use serde_json::Value;
use spike_v6_transport::triggers::{
    JobPolicy, MAX_MISFIRE_GRACE, MIN_MISFIRE_GRACE, MessageHandler, OutboxHandler, Schedule, ServicePrincipal, Signature, Triggers, Webhook,
    decode_secret,
};
use std::time::Duration;

fn default_grace_ms() -> u64 {
    60_000
}
fn default_catch_up_limit() -> usize {
    1
}
fn default_timezone() -> String {
    "UTC".into()
}
fn default_body() -> usize {
    256 * 1024
}
fn default_tolerance() -> u64 {
    300
}
fn empty_input() -> Value {
    Value::Object(Default::default())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleConfig {
    pub name: String,
    pub operation: String,
    pub cron: String,
    #[serde(default = "default_timezone")]
    pub timezone: String,
    #[serde(default = "empty_input")]
    pub input: Value,
    pub principal: String,
    /// Tenant the trigger acts for (SEC-02). Required with `tenancy`, refused without it.
    #[serde(default)]
    pub tenant: Option<String>,
    #[serde(default = "default_grace_ms")]
    pub misfire_grace_ms: u64,
    /// One (default) coalesces missed slots. An explicit bounded maximum
    /// retains the newest slots within the configured grace window.
    #[serde(default = "default_catch_up_limit")]
    pub catch_up_limit: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutboxHandlerConfig {
    pub topic: String,
    pub operation: String,
    pub principal: String,
    /// Tenant the trigger acts for (SEC-02). Required with `tenancy`, refused without it.
    #[serde(default)]
    pub tenant: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageHandlerConfig {
    pub queue: String,
    pub operation: String,
    pub principal: String,
    /// Tenant the trigger acts for (SEC-02). Required with `tenancy`, refused without it.
    #[serde(default)]
    pub tenant: Option<String>,
    /// Owner key of the consumed scope; defaults to the service principal's own messages.
    #[serde(default)]
    pub owner: Option<String>,
}

pub fn build_message_handlers(configs: &[MessageHandlerConfig], issuer: &str) -> Vec<MessageHandler> {
    configs
        .iter()
        .map(|config| MessageHandler {
            queue: config.queue.clone(),
            operation: config.operation.clone(),
            principal: ServicePrincipal { issuer: issuer.to_string(), subject: config.principal.clone(), tenant: config.tenant.clone() },
            owner: config.owner.clone(),
        })
        .collect()
}

/// A policy can target one operation or an explicit group. Conflicts are
/// refused, never merged or silently overridden.
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum JobPolicyConfig {
    Single {
        operation: String,
        #[serde(default = "default_job_max_attempts")]
        max_attempts: i32,
        #[serde(default = "default_job_retry_uncaught")]
        retry_uncaught_errors: bool,
        #[serde(default, deserialize_with = "non_null_job_backoff")]
        backoff: Option<JobBackoffConfig>,
    },
    Group {
        operations: Vec<String>,
        #[serde(default = "default_job_max_attempts")]
        max_attempts: i32,
        #[serde(default = "default_job_retry_uncaught")]
        retry_uncaught_errors: bool,
        #[serde(default, deserialize_with = "non_null_job_backoff")]
        backoff: Option<JobBackoffConfig>,
    },
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct JobBackoffConfig {
    initial_ms: i64,
    max_ms: i64,
    multiplier: u32,
    jitter: aip_execution::job_backoff::Jitter,
}

impl Default for JobBackoffConfig {
    fn default() -> Self {
        let policy = aip_execution::job_backoff::BackoffPolicy::default();
        Self { initial_ms: policy.initial_ms(), max_ms: policy.max_ms(), multiplier: policy.multiplier(), jitter: policy.jitter() }
    }
}

fn non_null_job_backoff<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<JobBackoffConfig>, D::Error> {
    JobBackoffConfig::deserialize(deserializer).map(Some)
}

fn default_job_max_attempts() -> i32 {
    JobPolicy::default().max_attempts
}

fn default_job_retry_uncaught() -> bool {
    JobPolicy::default().retry_uncaught
}

impl JobPolicyConfig {
    pub(super) fn targets(&self) -> &[String] {
        match self {
            Self::Single { operation, .. } => std::slice::from_ref(operation),
            Self::Group { operations, .. } => operations,
        }
    }

    pub(super) fn runtime_backoff(&self) -> Result<Option<aip_execution::job_backoff::BackoffPolicy>, &'static str> {
        let configured = match self {
            Self::Single { backoff, .. } | Self::Group { backoff, .. } => backoff,
        };
        configured
            .as_ref()
            .map(|backoff| aip_execution::job_backoff::BackoffPolicy::new(backoff.initial_ms, backoff.max_ms, backoff.multiplier, backoff.jitter))
            .transpose()
    }

    pub(super) fn runtime(&self) -> JobPolicy {
        match self {
            Self::Single { max_attempts, retry_uncaught_errors, .. } | Self::Group { max_attempts, retry_uncaught_errors, .. } => {
                JobPolicy { max_attempts: *max_attempts, retry_uncaught: *retry_uncaught_errors }
            }
        }
    }
}

/// Both backends and preflight consume the same expanded policy map.
pub fn build_job_policies(configs: &[JobPolicyConfig]) -> Result<std::collections::HashMap<String, JobPolicy>, &'static str> {
    let mut policies = std::collections::HashMap::new();
    for config in configs {
        let operations = config.targets();
        if operations.is_empty() || operations.iter().any(|operation| operation.is_empty()) {
            return Err("job_policies must name at least one non-empty operation");
        }
        config.runtime_backoff()?; // fail startup for invalid explicit timing, even when only the legacy map is requested
        let policy = config.runtime();
        for operation in operations {
            if policies.insert(operation.clone(), policy).is_some() {
                return Err("job_policies must name each operation once");
            }
        }
    }
    Ok(policies)
}

/// The optional timing map deliberately does not alter the existing JobPolicy
/// struct or old configuration output. Both adapters consume this same map.
pub fn build_job_backoffs(
    configs: &[JobPolicyConfig],
) -> Result<std::collections::HashMap<String, aip_execution::job_backoff::BackoffPolicy>, &'static str> {
    build_job_policies(configs)?;
    let mut backoffs = std::collections::HashMap::new();
    for config in configs {
        if let Some(policy) = config.runtime_backoff()? {
            for operation in config.targets() {
                backoffs.insert(operation.clone(), policy);
            }
        }
    }
    Ok(backoffs)
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum SignatureConfig {
    HmacSha256 {
        header: String,
        #[serde(default)]
        prefix: String,
        #[serde(default)]
        base64: bool,
    },
    Stripe {
        #[serde(default = "default_tolerance")]
        tolerance_seconds: u64,
    },
    StandardWebhooks {
        #[serde(default = "default_tolerance")]
        tolerance_seconds: u64,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebhookConfig {
    pub name: String,
    pub path: String,
    pub operation: String,
    pub principal: String,
    /// Tenant the trigger acts for (SEC-02). Required with `tenancy`, refused without it.
    #[serde(default)]
    pub tenant: Option<String>,
    pub secret_env: String,
    /// Retired secrets that still authenticate during a provider-side rotation (at most 2). Each name must resolve, so a typo
    /// fails startup instead of silently dropping the old secret. Remove the entry to retire the secret.
    #[serde(default)]
    pub previous_secret_envs: Vec<String>,
    pub signature: SignatureConfig,
    #[serde(default = "default_body")]
    pub max_body_bytes: usize,
}

fn header_name(name: &str) -> Option<String> {
    let name = name.to_ascii_lowercase();
    (!name.is_empty() && name.len() <= 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')).then_some(name)
}

pub fn build(
    schedules: &[ScheduleConfig],
    webhooks: &[WebhookConfig],
    outbox: &[OutboxHandlerConfig],
    issuer: &str,
    environment: &dyn Fn(&str) -> Option<String>,
) -> Result<Triggers, &'static str> {
    let principal = |subject: &str, tenant: &Option<String>| ServicePrincipal {
        issuer: issuer.to_string(),
        subject: subject.to_string(),
        tenant: tenant.clone(),
    };
    let mut triggers = Triggers::default();
    for schedule in schedules {
        let misfire_grace = Duration::from_millis(schedule.misfire_grace_ms);
        if misfire_grace < MIN_MISFIRE_GRACE || misfire_grace > MAX_MISFIRE_GRACE {
            return Err("schedule misfire_grace_ms must be between 10 seconds and 24 hours");
        }
        triggers.schedules.push(Schedule {
            name: schedule.name.clone(),
            operation: schedule.operation.clone(),
            cron: spike_v6_transport::schedule::Cron::parse(&schedule.cron, &schedule.timezone)
                .map_err(|_| "schedule cron or timezone is invalid or never fires")?
                .with_catch_up_limit(schedule.catch_up_limit)?,
            input: schedule.input.clone(),
            principal: principal(&schedule.principal, &schedule.tenant),
            misfire_grace,
        });
    }
    for webhook in webhooks {
        let signature = match &webhook.signature {
            SignatureConfig::HmacSha256 { header, prefix, base64 } => Signature::HmacSha256 {
                header: header_name(header).ok_or("webhook signature header is invalid")?,
                prefix: prefix.clone(),
                base64: *base64,
            },
            SignatureConfig::Stripe { tolerance_seconds } => Signature::Stripe { tolerance: Duration::from_secs(*tolerance_seconds) },
            SignatureConfig::StandardWebhooks { tolerance_seconds } => {
                Signature::StandardWebhooks { tolerance: Duration::from_secs(*tolerance_seconds) }
            }
        };
        let raw = environment(&webhook.secret_env).ok_or("webhook secret environment variable is missing")?;
        let secret = decode_secret(&signature, &raw).ok_or("webhook secret has the wrong format")?;
        let mut previous_secrets = Vec::new();
        for name in &webhook.previous_secret_envs {
            let old = environment(name).ok_or("webhook previous secret environment variable is missing")?;
            previous_secrets.push(decode_secret(&signature, &old).ok_or("webhook previous secret has the wrong format")?);
        }
        triggers.webhooks.push(Webhook {
            name: webhook.name.clone(),
            path: webhook.path.clone(),
            operation: webhook.operation.clone(),
            principal: principal(&webhook.principal, &webhook.tenant),
            secret,
            previous_secrets,
            signature,
            max_body_bytes: webhook.max_body_bytes,
        });
    }
    for handler in outbox {
        triggers.outbox.push(OutboxHandler {
            topic: handler.topic.clone(),
            operation: handler.operation.clone(),
            principal: principal(&handler.principal, &handler.tenant),
        });
    }
    Ok(triggers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_handlers_bind_the_configured_issuer_and_reject_unknown_fields() {
        let configs: Vec<MessageHandlerConfig> =
            serde_json::from_value(serde_json::json!([{"queue":"orders","operation":"handle","principal":"svc"}])).expect("config");
        let handlers = build_message_handlers(&configs, "https://issuer.example");
        assert_eq!((handlers[0].principal.issuer.as_str(), handlers[0].owner.as_ref()), ("https://issuer.example", None));
        assert!(
            serde_json::from_value::<Vec<MessageHandlerConfig>>(serde_json::json!([{"queue":"q","operation":"o","principal":"p","ack":"early"}]))
                .is_err()
        );
    }

    #[test]
    fn explicit_job_backoff_is_partial_grouped_and_strict() {
        use aip_execution::job_backoff::{BackoffPolicy, Jitter};
        let parse = |value| serde_json::from_value::<Vec<JobPolicyConfig>>(value);
        let config = parse(serde_json::json!([
            {"operation":"plain"},
            {"operations":["sync","notify"],"max_attempts":5,"backoff":{"initial_ms":200,"jitter":"full"}},
            {"operation":"steady","backoff":{"multiplier":1,"max_ms":5000}}
        ]))
        .unwrap();
        let timings = build_job_backoffs(&config).unwrap();
        assert_eq!(timings.len(), 3);
        assert_eq!(timings["sync"], BackoffPolicy::new(200, 30000, 2, Jitter::Full).unwrap());
        assert_eq!(timings["notify"], timings["sync"]);
        assert_eq!(timings["steady"], BackoffPolicy::new(1000, 5000, 1, Jitter::None).unwrap());
        assert_eq!(build_job_policies(&config).unwrap()["sync"].max_attempts, 5);
        for backoff in
            [serde_json::json!(null), serde_json::json!({"initial_ms":null}), serde_json::json!({"jitter":"random"}), serde_json::json!({"extra":1})]
        {
            assert!(parse(serde_json::json!([{"operation":"x","backoff":backoff}])).is_err());
        }
        for backoff in [serde_json::json!({"initial_ms":99}), serde_json::json!({"max_ms":999}), serde_json::json!({"multiplier":0})] {
            let parsed = parse(serde_json::json!([{"operation":"x","backoff":backoff}])).unwrap();
            assert!(build_job_policies(&parsed).is_err());
        }
    }

    #[test]
    fn job_policies_name_each_operation_once_and_default_to_retrying_only_on_request() {
        let configs: Vec<JobPolicyConfig> = serde_json::from_value(serde_json::json!([{"operation":"sync","max_attempts":5}])).expect("config");
        assert_eq!(build_job_policies(&configs).expect("policy")["sync"], JobPolicy { max_attempts: 5, retry_uncaught: false });
        let partial: Vec<JobPolicyConfig> = serde_json::from_value(serde_json::json!([
            {"operation":"sync","retry_uncaught_errors":true},
            {"operation":"notify"},
        ]))
        .expect("partial policies");
        let partial = build_job_policies(&partial).expect("policy");
        assert_eq!(partial["sync"], JobPolicy { retry_uncaught: true, ..JobPolicy::default() });
        assert_eq!(partial["notify"], JobPolicy::default());
        assert!(serde_json::from_value::<Vec<JobPolicyConfig>>(serde_json::json!([{"operation":"sync","max_attempts":null}])).is_err());
        let twice: Vec<JobPolicyConfig> =
            serde_json::from_value(serde_json::json!([{"operation":"sync","max_attempts":5},{"operation":"sync","max_attempts":2}])).expect("config");
        assert!(build_job_policies(&twice).is_err());
        assert!(serde_json::from_value::<Vec<JobPolicyConfig>>(serde_json::json!([{"operation":"sync","max_attempts":2,"backoff":1}])).is_err());
    }

    #[test]
    fn shared_job_policies_expand_without_implicit_override() {
        let parse = |value| serde_json::from_value::<Vec<JobPolicyConfig>>(value).unwrap();
        let policies = build_job_policies(&parse(serde_json::json!([
            {"operations":["syncOrders","syncInvoices"],"max_attempts":6},
            {"operation":"reindex"},
            {"operation":"notify","retry_uncaught_errors":true}
        ])))
        .unwrap();
        assert_eq!(policies["syncOrders"], JobPolicy { max_attempts: 6, retry_uncaught: false });
        assert_eq!(policies["syncInvoices"], policies["syncOrders"]);
        assert_eq!(policies["reindex"], JobPolicy::default());
        assert_eq!(policies["notify"], JobPolicy { max_attempts: JobPolicy::default().max_attempts, retry_uncaught: true });
        for invalid in [
            serde_json::json!([{"operations":[]}]),
            serde_json::json!([{"operations":[""]}]),
            serde_json::json!([{"operations":["sync","sync"]}]),
            serde_json::json!([{"operations":["sync","notify"]},{"operation":"sync","max_attempts":1}]),
            serde_json::json!([{"operation":"sync"},{"operations":["sync"]}]),
        ] {
            assert!(build_job_policies(&parse(invalid)).is_err());
        }
        for invalid in [
            serde_json::json!([{"operation":"sync","operations":["notify"]}]),
            serde_json::json!([{"operation":null,"operations":["notify"]}]),
            serde_json::json!([{"operations":["sync"],"max_attempts":null}]),
            serde_json::json!([{"operations":["sync"],"retry_uncaught_errors":null}]),
            serde_json::json!([{"operations":["sync"],"retry":true}]),
            serde_json::json!([{"max_attempts":3}]),
        ] {
            assert!(serde_json::from_value::<Vec<JobPolicyConfig>>(invalid).is_err());
        }
    }

    #[test]
    fn grouped_job_policies_use_existing_definition_and_attempt_validation() {
        let facts = serde_json::json!({"operations":{"sync":{"kind":"job"},"notify":{"kind":"job"},"list":{"kind":"read"}}});
        let build = |value| {
            let configs: Vec<JobPolicyConfig> = serde_json::from_value(value).unwrap();
            build_job_policies(&configs).unwrap()
        };
        use spike_v6_transport::triggers::validate_job_policies;
        assert!(validate_job_policies(&build(serde_json::json!([{"operations":["sync","notify"],"max_attempts":4}])), &facts).is_ok());
        for value in [
            serde_json::json!([{"operations":["sync","missing"]}]),
            serde_json::json!([{"operations":["sync","list"]}]),
            serde_json::json!([{"operations":["sync","notify"],"max_attempts":0}]),
            serde_json::json!([{"operations":["sync","notify"],"max_attempts":11}]),
        ] {
            assert!(validate_job_policies(&build(value), &facts).is_err());
        }
    }

    #[test]
    fn reads_secrets_only_from_the_named_variable_and_rejects_bad_values() {
        let webhooks: Vec<WebhookConfig> = serde_json::from_value(serde_json::json!([{
            "name":"github","path":"/hooks/github","operation":"receive","principal":"svc","secret_env":"HOOK_SECRET",
            "signature":{"kind":"hmac-sha256","header":"X-Hub-Signature-256","prefix":"sha256="}
        }]))
        .expect("config");
        let env = |name: &str| (name == "HOOK_SECRET").then(|| "0123456789abcdef0123".to_string());
        let built = build(&[], &webhooks, &[], "issuer", &env).expect("triggers");
        assert_eq!(built.webhooks[0].secret, b"0123456789abcdef0123");
        assert!(matches!(&built.webhooks[0].signature, Signature::HmacSha256 { header, .. } if header == "x-hub-signature-256"));
        assert!(build(&[], &webhooks, &[], "issuer", &|_| None).is_err());

        let standard: Vec<WebhookConfig> = serde_json::from_value(serde_json::json!([{
            "name":"svix","path":"/hooks/svix","operation":"receive","principal":"svc","secret_env":"S",
            "signature":{"kind":"standard-webhooks"}
        }]))
        .expect("config");
        assert!(build(&[], &standard, &[], "issuer", &|_| Some("not-whsec".into())).is_err());

        let schedules: Vec<ScheduleConfig> = serde_json::from_value(serde_json::json!([
            {"name":"nightly","operation":"sweep","cron":"0 3 * * *","timezone":"Asia/Seoul","principal":"svc"}
        ]))
        .expect("config");
        assert_eq!(build(&schedules, &[], &[], "issuer", &|_| None).expect("schedule").schedules[0].misfire_grace, Duration::from_secs(60));
        let bad: Vec<ScheduleConfig> =
            serde_json::from_value(serde_json::json!([{"name":"x","operation":"sweep","cron":"0 3 * *","principal":"svc"}])).expect("config");
        assert!(build(&bad, &[], &[], "issuer", &|_| None).is_err());
        assert!(
            serde_json::from_value::<Vec<ScheduleConfig>>(
                serde_json::json!([{"name":"x","operation":"y","cron":"@daily","principal":"p","extra":1}])
            )
            .is_err()
        );
    }

    #[test]
    fn every_trigger_kind_carries_the_tenant_it_acts_for_into_its_service_principal() {
        // SEC-02: the tenant is the trigger's configuration; whether it is required is decided at start, against the deployment.
        let schedules: Vec<ScheduleConfig> = serde_json::from_value(serde_json::json!([
            {"name":"a","operation":"sweep","cron":"0 3 * * *","principal":"svc","tenant":"7"},
            {"name":"b","operation":"sweep","cron":"0 4 * * *","principal":"svc"}
        ]))
        .expect("config");
        let webhooks: Vec<WebhookConfig> = serde_json::from_value(serde_json::json!([{
            "name":"w","path":"/hooks/w","operation":"receive","principal":"svc","tenant":"8","secret_env":"S",
            "signature":{"kind":"hmac-sha256","header":"X-Sig","prefix":"sha256="}
        }]))
        .expect("config");
        let outbox: Vec<OutboxHandlerConfig> =
            serde_json::from_value(serde_json::json!([{"topic":"t","operation":"o","principal":"svc","tenant":"9"}])).expect("config");
        let built = build(&schedules, &webhooks, &outbox, "issuer", &|_| Some("0123456789abcdef0123".into())).expect("triggers");
        let tenants = (
            built.schedules.iter().map(|s| s.principal.tenant.clone()).collect::<Vec<_>>(),
            built.webhooks[0].principal.tenant.clone(),
            built.outbox[0].principal.tenant.clone(),
        );
        assert_eq!(tenants, (vec![Some("7".to_string()), None], Some("8".to_string()), Some("9".to_string())));
        let messages: Vec<MessageHandlerConfig> =
            serde_json::from_value(serde_json::json!([{"queue":"q","operation":"o","principal":"svc","tenant":"10"}])).expect("config");
        assert_eq!(build_message_handlers(&messages, "issuer")[0].principal.tenant.as_deref(), Some("10"));
        // A misspelt key is refused, not ignored: a trigger that silently loses its tenant would be refused at start anyway, but late.
        assert!(
            serde_json::from_value::<Vec<MessageHandlerConfig>>(serde_json::json!([{"queue":"q","operation":"o","principal":"p","tennant":"1"}]))
                .is_err()
        );
    }

    #[test]
    fn previous_secrets_are_read_from_their_own_variables_and_a_missing_one_fails_startup() {
        let webhooks: Vec<WebhookConfig> = serde_json::from_value(serde_json::json!([{
            "name":"github","path":"/hooks/github","operation":"receive","principal":"svc","secret_env":"HOOK_NEW",
            "previous_secret_envs":["HOOK_OLD"],
            "signature":{"kind":"hmac-sha256","header":"X-Hub-Signature-256","prefix":"sha256="}
        }]))
        .expect("config");
        let env = |name: &str| match name {
            "HOOK_NEW" => Some("new-secret-0123456789".to_string()),
            "HOOK_OLD" => Some("old-secret-0123456789".to_string()),
            _ => None,
        };
        let built = build(&[], &webhooks, &[], "issuer", &env).expect("triggers");
        assert_eq!(
            (built.webhooks[0].secret.as_slice(), built.webhooks[0].previous_secrets.as_slice()),
            (&b"new-secret-0123456789"[..], &[b"old-secret-0123456789".to_vec()][..])
        );
        // A typo in the retired variable must not silently drop the old secret: that would reject deliveries mid-rotation.
        let only_new = |name: &str| (name == "HOOK_NEW").then(|| "new-secret-0123456789".to_string());
        assert!(build(&[], &webhooks, &[], "issuer", &only_new).is_err());
        // Absent entry means no retired secrets, the existing behaviour.
        let plain: Vec<WebhookConfig> = serde_json::from_value(serde_json::json!([{
            "name":"github","path":"/hooks/github","operation":"receive","principal":"svc","secret_env":"HOOK_NEW",
            "signature":{"kind":"hmac-sha256","header":"X-Hub-Signature-256"}
        }]))
        .expect("config");
        assert!(build(&[], &plain, &[], "issuer", &env).expect("triggers").webhooks[0].previous_secrets.is_empty());
    }
    #[test]
    fn schedule_catch_up_defaults_to_coalesced_and_rejects_out_of_bounds() {
        let source = serde_json::json!({"name":"collection","operation":"collectWindow","cron":"* * * * *","principal":"collector"});
        let omitted: ScheduleConfig = serde_json::from_value(source.clone()).unwrap();
        assert_eq!(omitted.catch_up_limit, 1);
        assert_eq!(build(&[omitted], &[], &[], "issuer", &|_| None).unwrap().schedules[0].cron.catch_up_limit(), 1);
        let mut selected = source.clone();
        selected["catch_up_limit"] = serde_json::json!(3);
        let selected: ScheduleConfig = serde_json::from_value(selected).unwrap();
        let built = build(&[selected], &[], &[], "issuer", &|_| None).unwrap();
        assert_eq!(built.schedules[0].cron.catch_up_limit(), 3);
        assert_eq!(built.schedules[0].misfire_grace, Duration::from_secs(60));
        for invalid in [0, 17] {
            let mut bad = source.clone();
            bad["catch_up_limit"] = serde_json::json!(invalid);
            let bad: ScheduleConfig = serde_json::from_value(bad).unwrap();
            assert!(build(&[bad], &[], &[], "issuer", &|_| None).is_err());
        }
        for invalid in [serde_json::json!(-1), serde_json::json!(1.5), Value::Null] {
            let mut bad = source.clone();
            bad["catch_up_limit"] = invalid;
            assert!(serde_json::from_value::<ScheduleConfig>(bad).is_err());
        }
    }
}
