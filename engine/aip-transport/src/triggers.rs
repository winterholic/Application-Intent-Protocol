//! Server-configured triggers that start durable jobs without a caller session.
//!
//! Both schedules and inbound webhooks run as an operator-bound principal (`service principal bind`).
//! The job then passes the same deployment fence, principal check, operation `allow` and capability
//! limits as a job a user enqueued, so a trigger never widens what the server may execute.
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use spike_v2_read::id_wire::IdWire;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct ServicePrincipal {
    pub issuer: String,
    pub subject: String,
    /// SEC-02: the tenant this trigger acts for. A tenant-isolated deployment requires one (checked at start), and every firing runs
    /// inside that tenant's fence with the job owner bound to it, only while the principal holds an active membership of it.
    /// Without tenancy it must be `None`.
    pub tenant: Option<String>,
}

pub struct Schedule {
    pub name: String,
    pub operation: String,
    pub cron: crate::schedule::Cron,
    pub input: Value,
    pub principal: ServicePrincipal,
    /// Slots older than this are not caught up after downtime. The default
    /// cron selection coalesces to the latest slot; explicit catch-up is bounded.
    pub misfire_grace: Duration,
}

impl Schedule {
    /// Unix time of the slot to fire now: the latest slot at or before now, unless it is older than the misfire grace.
    /// Older missed slots are skipped by design (coalesced).
    pub fn due_slot(&self) -> Option<i64> {
        self.due_slot_at(chrono::Utc::now())
    }

    /// Eligible UTC slot keys for a single sweep, oldest retained first.
    /// Existing due_slot remains available for the latest-slot observer.
    pub fn due_slots(&self) -> Vec<i64> {
        self.due_slots_at(chrono::Utc::now())
    }

    fn due_slots_at(&self, now: chrono::DateTime<chrono::Utc>) -> Vec<i64> {
        if self.cron.catch_up_limit() == 1 {
            return self.due_slot_at(now).into_iter().collect();
        }
        let days = (self.misfire_grace.as_secs().min(MAX_MISFIRE_GRACE.as_secs()) / 86_400) as i64 + 3;
        self.cron
            .recent_with_lookback(now, days)
            .into_iter()
            .filter_map(|slot| ((now - slot).to_std().ok()? <= self.misfire_grace).then(|| slot.timestamp()))
            .collect()
    }

    fn due_slot_at(&self, now: chrono::DateTime<chrono::Utc>) -> Option<i64> {
        // Configured grace is at most one day. Allow extra local dates
        // for timezone offset changes, then enforce the exact UTC age.
        let days = (self.misfire_grace.as_secs().min(MAX_MISFIRE_GRACE.as_secs()) / 86_400) as i64 + 3;
        let slot = self.cron.latest_with_lookback(now, days).ok()?;
        ((now - slot).to_std().ok()? <= self.misfire_grace).then(|| slot.timestamp())
    }
}

pub enum Signature {
    /// Generic HMAC-SHA256 over the raw body, e.g. GitHub `x-hub-signature-256: sha256=<hex>` or Shopify base64.
    /// Only the body is signed, so the delivery identity is the body digest; unsigned headers never feed the key.
    HmacSha256 { header: String, prefix: String, base64: bool },
    /// Stripe `stripe-signature: t=<unix>,v1=<hex>` over `<t>.<body>`.
    Stripe { tolerance: Duration },
    /// Standard Webhooks (`webhook-id`, `webhook-timestamp`, `webhook-signature: v1,<base64>`) over `<id>.<t>.<body>`.
    StandardWebhooks { tolerance: Duration },
}

pub struct Webhook {
    pub name: String,
    pub path: String,
    pub operation: String,
    pub principal: ServicePrincipal,
    pub secret: Vec<u8>,
    /// Retired secrets that still authenticate while a provider finishes rotating (at most `MAX_PREVIOUS_SECRETS`). The current
    /// secret is always tried first. Removing an entry from configuration retires it; nothing here expires on its own.
    pub previous_secrets: Vec<Vec<u8>>,
    pub signature: Signature,
    pub max_body_bytes: usize,
}

pub const MAX_PREVIOUS_SECRETS: usize = 2;

impl Webhook {
    /// Current secret first, then retired ones, so an index of 0 means the provider already uses the new secret.
    fn keys(&self) -> impl Iterator<Item = &[u8]> {
        std::iter::once(self.secret.as_slice()).chain(self.previous_secrets.iter().map(Vec::as_slice))
    }
}

/// Delivers committed `notify` outbox rows of one topic to a durable job.
pub struct OutboxHandler {
    pub topic: String,
    pub operation: String,
    pub principal: ServicePrincipal,
}

/// Per-operation retry policy for durable jobs, set in service configuration like Celery `max_retries`
/// or Sidekiq `retry:`. Every retry replays the effect journal, so it never repeats a recorded effect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JobPolicy {
    /// Total attempts including the first, 1..=10.
    pub max_attempts: i32,
    /// Also retry an uncaught extension error (`WIRE.EXTENSION_ERROR`), not only `ctx.retryLater()`.
    pub retry_uncaught: bool,
}

impl Default for JobPolicy {
    fn default() -> Self {
        Self { max_attempts: 3, retry_uncaught: false }
    }
}

pub const MAX_JOB_ATTEMPTS: i32 = 10;

/// Rejects a policy for an operation that is not a declared job or an attempt count the store refuses.
pub fn validate_job_policies(policies: &std::collections::HashMap<String, JobPolicy>, facts: &Value) -> Result<(), &'static str> {
    for (operation, policy) in policies {
        if facts["operations"][operation]["kind"] != "job" {
            return Err("job policy operation must be a declared durable job");
        }
        if !(1..=MAX_JOB_ATTEMPTS).contains(&policy.max_attempts) {
            return Err("job policy max_attempts must be between 1 and 10");
        }
    }
    Ok(())
}

/// Consumes one managed message queue into durable jobs, like a Spring `@KafkaListener`,
/// `@RabbitListener` or a Celery consumer. Accepting the job and acking the message commit together.
pub struct MessageHandler {
    pub queue: String,
    pub operation: String,
    pub principal: ServicePrincipal,
    /// Message owner scope to consume. `None` consumes the service principal's own scope, which is
    /// where its jobs publish with `ctx.messages.publish`. Broker inbound routes name an explicit owner.
    pub owner: Option<String>,
}

#[derive(Default)]
pub struct Triggers {
    pub schedules: Vec<Schedule>,
    pub webhooks: Vec<Webhook>,
    pub outbox: Vec<OutboxHandler>,
    pub messages: Vec<MessageHandler>,
}

pub const MAX_WEBHOOK_BODY: usize = 1 << 20;
const MAX_TOLERANCE: Duration = Duration::from_secs(3600);
const MAX_SIGNATURE_HEADER_BYTES: usize = 8192;
const MAX_SIGNATURE_CANDIDATES: usize = 32;
pub const MAX_MISFIRE_GRACE: Duration = Duration::from_secs(86_400);
/// At least two schedule evaluation ticks, so a slot cannot fall between evaluations.
pub const MIN_MISFIRE_GRACE: Duration = Duration::from_secs(10);

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 40 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl Triggers {
    pub fn is_empty(&self) -> bool {
        self.schedules.is_empty() && self.webhooks.is_empty() && self.outbox.is_empty() && self.messages.is_empty()
    }

    /// Every service principal a trigger runs as, with the tenant it acts for.
    pub fn principals(&self) -> impl Iterator<Item = &ServicePrincipal> {
        self.schedules
            .iter()
            .map(|trigger| &trigger.principal)
            .chain(self.webhooks.iter().map(|trigger| &trigger.principal))
            .chain(self.outbox.iter().map(|trigger| &trigger.principal))
            .chain(self.messages.iter().map(|trigger| &trigger.principal))
    }

    /// Whether a configured trigger starts this operation. Such an operation takes its input from a source the server verified
    /// (signed webhook body, configured schedule input, committed outbox row, consumed message), so users may not enqueue it.
    pub fn targets_operation(&self, operation: &str) -> bool {
        self.schedules.iter().any(|trigger| trigger.operation == operation)
            || self.webhooks.iter().any(|trigger| trigger.operation == operation)
            || self.outbox.iter().any(|trigger| trigger.operation == operation)
            || self.messages.iter().any(|trigger| trigger.operation == operation)
    }

    /// Rejects configuration that could never run before the listener accepts traffic.
    pub fn validate(&self, facts: &Value, wire: IdWire, reserved: &[&str]) -> Result<(), &'static str> {
        let mut names = std::collections::HashSet::new();
        for schedule in &self.schedules {
            if !valid_name(&schedule.name) || !names.insert(format!("s:{}", schedule.name)) {
                return Err("schedule name must be a unique ASCII identifier of at most 40 bytes");
            }
            if spike_v4_worker::validate_job(facts, &schedule.operation, &schedule.input, wire).is_err() {
                return Err("schedule operation must be a declared job whose input matches the configured input");
            }
            if schedule.misfire_grace < MIN_MISFIRE_GRACE || schedule.misfire_grace > MAX_MISFIRE_GRACE {
                return Err("schedule misfire grace must be between 10 seconds and 24 hours");
            }
            if schedule.principal.subject.is_empty() || schedule.principal.subject.len() > 256 {
                return Err("schedule principal subject is invalid");
            }
        }
        let mut topics = std::collections::HashSet::new();
        for handler in &self.outbox {
            if handler.topic.is_empty()
                || handler.topic.len() > 200
                || handler.topic.chars().any(char::is_control)
                // One handler per topic, or one per tenant on a tenant-isolated deployment (each sees the rows its tenant's fence shows).
                || !topics.insert((handler.topic.clone(), handler.principal.tenant.clone()))
            {
                return Err("outbox handler topic must be unique, non-empty and at most 200 bytes");
            }
            if !declares_notify_topic(facts, &handler.topic) {
                return Err("outbox handler topic must be emitted by a declared notify effect");
            }
            if spike_v4_worker::validate_job(facts, &handler.operation, &json!({"event":"{}"}), wire).is_err() {
                return Err("outbox handler operation must be a declared job whose input is exactly { event: Text }");
            }
            if handler.principal.subject.is_empty() || handler.principal.subject.len() > 256 {
                return Err("outbox handler principal subject is invalid");
            }
        }
        let mut scopes = std::collections::HashSet::new();
        for handler in &self.messages {
            // An explicit owner identifies the consumed queue regardless of the
            // principal performing the job. Implicit owners use the full identity.
            let scope = match &handler.owner {
                Some(owner) => (handler.queue.as_str(), Some(owner.as_str()), None, handler.principal.tenant.as_deref()),
                None => (
                    handler.queue.as_str(),
                    None,
                    Some((handler.principal.issuer.as_str(), handler.principal.subject.as_str())),
                    handler.principal.tenant.as_deref(),
                ),
            };
            if !scopes.insert(scope) {
                return Err("message handler must consume each queue and owner scope once");
            }
            if !declares_message_queue(facts, &handler.queue) {
                return Err("message handler queue must be declared as messages.<queue> by a job");
            }
            if handler.owner.as_ref().is_some_and(|owner| owner.is_empty() || owner.len() > 256) {
                return Err("message handler owner must be 1 to 256 bytes");
            }
            if spike_v4_worker::validate_job(facts, &handler.operation, &json!({"message":"{}"}), wire).is_err() {
                return Err("message handler operation must be a declared job whose input is exactly { message: Text }");
            }
            if handler.principal.subject.is_empty() || handler.principal.subject.len() > 256 {
                return Err("message handler principal subject is invalid");
            }
        }
        let mut paths = std::collections::HashSet::new();
        for webhook in &self.webhooks {
            if webhook.previous_secrets.len() > MAX_PREVIOUS_SECRETS
                || webhook.previous_secrets.iter().any(|old| old.len() < 16)
                || webhook.keys().enumerate().any(|(i, key)| webhook.keys().skip(i + 1).any(|other| other == key))
            {
                return Err(
                    "webhook previous secrets must be at most 2, at least 16 bytes each, and distinct from the current secret and each other",
                );
            }
            if !valid_name(&webhook.name) || !names.insert(format!("w:{}", webhook.name)) {
                return Err("webhook name must be a unique ASCII identifier of at most 40 bytes");
            }
            let path_ok = webhook.path.starts_with('/')
                && webhook.path.len() <= 200
                && webhook.path[1..].split('/').all(valid_name)
                && !reserved.iter().any(|prefix| webhook.path == *prefix || webhook.path.starts_with(&format!("{prefix}/")));
            if !path_ok || !paths.insert(webhook.path.clone()) {
                return Err("webhook path must be a unique /segment path outside AIP routes and mounts");
            }
            if spike_v4_worker::validate_job(facts, &webhook.operation, &json!({"body":"{}"}), wire).is_err() {
                return Err("webhook operation must be a declared job whose input is exactly { body: Text }");
            }
            if webhook.secret.len() < 16 || webhook.max_body_bytes == 0 || webhook.max_body_bytes > MAX_WEBHOOK_BODY {
                return Err("webhook secret must be at least 16 bytes and body limit between 1 byte and 1 MiB");
            }
            if let Signature::Stripe { tolerance } | Signature::StandardWebhooks { tolerance } = &webhook.signature {
                if tolerance.is_zero() || *tolerance > MAX_TOLERANCE {
                    return Err("webhook timestamp tolerance must be between 1 second and 1 hour");
                }
            }
            if webhook.principal.subject.is_empty() || webhook.principal.subject.len() > 256 {
                return Err("webhook principal subject is invalid");
            }
        }
        Ok(())
    }
}

fn declares_notify_topic(facts: &Value, topic: &str) -> bool {
    facts["resources"].as_object().is_some_and(|resources| {
        resources.values().any(|resource| {
            resource["transitions"].as_object().is_some_and(|transitions| {
                transitions.values().any(|transition| {
                    transition["effects"].as_array().is_some_and(|effects| effects.iter().any(|effect| effect["notify"]["topic"] == topic))
                })
            })
        })
    })
}

/// Prefixes of the keys below. User-submitted jobs may not use them.
pub const RESERVED_KEY_PREFIXES: [&str; 5] = ["outbox:", "schedule:", "webhook:", "message:", "wf:"];

/// The job key for one managed message; a redelivery after a crash converges on the same job.
/// A legacy retry can change the delivery counter but not message identity or payload.
/// Expired/cleared job input cannot prove acceptance.
pub fn message_input_matches(input: &Value, lease: &aip_execution::messages::MessageLease) -> bool {
    if !input.as_object().is_some_and(|object| object.len() == 1) {
        return false;
    }
    let Some(mut message) = input["message"].as_str().and_then(|text| serde_json::from_str::<Value>(text).ok()) else {
        return false;
    };
    let Some(object) = message.as_object_mut() else { return false };
    if !object.remove("deliveries").and_then(|value| value.as_i64()).is_some_and(|count| count > 0 && count <= i64::from(lease.deliveries)) {
        return false;
    }
    message == json!({"id":lease.id,"queue":lease.queue,"payload":lease.payload})
}

pub fn message_key(id: &str) -> String {
    format!("message:{id}")
}

fn declares_message_queue(facts: &Value, queue: &str) -> bool {
    spike_v1_fixture::jobs::job_holds(facts, &format!("messages.{queue}"))
}

/// The job key for one committed outbox row; every instance derives the same key.
pub fn outbox_key(id: i64, created_micros: i64) -> String {
    format!("outbox:{id}:{created_micros}")
}

/// The job key for one schedule slot. Every instance derives the same key for the same slot.
pub fn schedule_key(name: &str, slot_unix: i64) -> String {
    format!("schedule:{name}:{slot_unix}")
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let mut found = headers.iter().filter(|(key, _)| key.eq_ignore_ascii_case(name));
    let first = found.next()?;
    // Duplicate signature headers are ambiguous; refuse rather than pick one.
    found.next().is_none().then_some(first.1.as_str())
}

fn mac(secret: &[u8], parts: &[&[u8]]) -> Hmac<Sha256> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret).expect("HMAC accepts any key length");
    for part in parts {
        mac.update(part);
    }
    mac
}

#[derive(Debug, PartialEq, Eq)]
pub enum Rejection {
    Signature,
    Stale,
}

/// Verifies the request signature and returns the delivery identity used for the job idempotency key.
/// `now_unix` comes from the server clock and bounds replay of captured requests for timestamped schemes.
pub fn verify(webhook: &Webhook, headers: &[(String, String)], body: &[u8], now_unix: i64) -> Result<String, Rejection> {
    verify_keyed(webhook, headers, body, now_unix).map(|(delivery, _)| delivery)
}

/// Like `verify`, also reporting which secret authenticated the request: 0 is the current secret, 1 and up the retired ones.
/// The delivery identity never depends on the secret, so a provider that switches secrets mid-retry still dedupes.
pub fn verify_keyed(webhook: &Webhook, headers: &[(String, String)], body: &[u8], now_unix: i64) -> Result<(String, usize), Rejection> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    if body.len() > webhook.max_body_bytes || webhook.max_body_bytes > MAX_WEBHOOK_BODY {
        return Err(Rejection::Signature);
    }
    let within = |timestamp: &str, tolerance: &Duration| -> Result<(), Rejection> {
        // Bound and validate the signed timestamp before numeric parsing.
        if timestamp.is_empty() || timestamp.len() > 19 || !timestamp.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(Rejection::Signature);
        }
        let t = timestamp.parse::<i64>().map_err(|_| Rejection::Signature)?;
        if now_unix.abs_diff(t) > tolerance.as_secs() {
            return Err(Rejection::Stale);
        }
        Ok(())
    };
    let body_digest = || hex(&Sha256::digest(body));
    match &webhook.signature {
        Signature::HmacSha256 { header: name, prefix, base64 } => {
            let value = header(headers, name).ok_or(Rejection::Signature)?;
            if value.len() > MAX_SIGNATURE_HEADER_BYTES {
                return Err(Rejection::Signature);
            }
            let encoded = value.strip_prefix(prefix.as_str()).ok_or(Rejection::Signature)?;
            let expected = if *base64 { STANDARD.decode(encoded).ok() } else { unhex(encoded) }.ok_or(Rejection::Signature)?;
            let key = webhook.keys().position(|key| mac(key, &[body]).verify_slice(&expected).is_ok()).ok_or(Rejection::Signature)?;
            Ok((body_digest(), key))
        }
        Signature::Stripe { tolerance } => {
            let value = header(headers, "stripe-signature").ok_or(Rejection::Signature)?;
            if value.len() > MAX_SIGNATURE_HEADER_BYTES {
                return Err(Rejection::Signature);
            }
            let mut timestamp = None;
            let mut candidates = Vec::new();
            for item in value.split(',') {
                match item.trim().split_once('=') {
                    Some(("t", t)) if timestamp.is_none() => timestamp = Some(t),
                    Some(("t", _)) => return Err(Rejection::Signature),
                    Some(("v1", signature)) if candidates.len() < MAX_SIGNATURE_CANDIDATES => candidates.push(signature),
                    Some(("v1", _)) => return Err(Rejection::Signature),
                    _ => {}
                }
            }
            let timestamp = timestamp.ok_or(Rejection::Signature)?;
            // Stripe sends one v1 per active secret during rotation; any match against any configured secret authenticates.
            let expected: Vec<Vec<u8>> = candidates.iter().filter_map(|c| unhex(c)).collect();
            let key = webhook
                .keys()
                .position(|key| {
                    let signed = mac(key, &[timestamp.as_bytes(), b".", body]);
                    expected.iter().any(|expected| signed.clone().verify_slice(expected).is_ok())
                })
                .ok_or(Rejection::Signature)?;
            within(timestamp, tolerance)?;
            Ok((body_digest(), key))
        }
        Signature::StandardWebhooks { tolerance } => {
            let id = header(headers, "webhook-id").ok_or(Rejection::Signature)?;
            let timestamp = header(headers, "webhook-timestamp").ok_or(Rejection::Signature)?;
            let value = header(headers, "webhook-signature").ok_or(Rejection::Signature)?;
            if !aip_execution::integrations::valid_webhook_id(id)
                || value.len() > MAX_SIGNATURE_HEADER_BYTES
                || value.split_whitespace().count() > MAX_SIGNATURE_CANDIDATES
            {
                return Err(Rejection::Signature);
            }
            let expected: Vec<Vec<u8>> =
                value.split(' ').filter_map(|item| item.strip_prefix("v1,")).filter_map(|encoded| STANDARD.decode(encoded).ok()).collect();
            let key = webhook
                .keys()
                .position(|key| {
                    let signed = mac(key, &[id.as_bytes(), b".", timestamp.as_bytes(), b".", body]);
                    expected.iter().any(|expected| signed.clone().verify_slice(expected).is_ok())
                })
                .ok_or(Rejection::Signature)?;
            within(timestamp, tolerance)?;
            Ok((hex(&Sha256::digest(id.as_bytes())), key))
        }
    }
}

/// Job key for one delivery. Truncated SHA-256 keeps the key inside the 100-byte job key limit.
pub fn webhook_key(name: &str, delivery: &str) -> String {
    format!("webhook:{name}:{}", &delivery[..40])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    // HMAC-SHA256 always has exactly 32 bytes. Rust integer parsing also
    // accepts a leading plus sign; that is not hexadecimal signature text.
    if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect()
}

/// Standard Webhooks secrets are distributed as `whsec_<base64>`; other schemes use the raw value.
pub fn decode_secret(signature: &Signature, raw: &str) -> Option<Vec<u8>> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    match signature {
        Signature::StandardWebhooks { .. } => STANDARD.decode(raw.strip_prefix("whsec_")?).ok(),
        _ => Some(raw.as_bytes().to_vec()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};

    fn webhook(signature: Signature) -> Webhook {
        Webhook {
            name: "hook".into(),
            path: "/hooks/test".into(),
            operation: "receive".into(),
            principal: ServicePrincipal { issuer: "i".into(), subject: "svc".into(), tenant: None },
            secret: b"0123456789abcdef-secret".to_vec(),
            previous_secrets: vec![],
            signature,
            max_body_bytes: 1024,
        }
    }
    fn sign(secret: &[u8], parts: &[&[u8]]) -> Vec<u8> {
        mac(secret, parts).finalize().into_bytes().to_vec()
    }
    fn headers(pairs: &[(&str, String)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    #[test]
    fn explicit_message_scope_cannot_have_multiple_consumers() {
        let facts = json!({"operations":{
            "consume":{"kind":"job","effect":"managed","input":[["message","Text"]],"access":{"messages.orders":true}}
        }});
        let handler = |issuer: &str, subject: &str, owner: Option<&str>| MessageHandler {
            queue: "orders".into(),
            operation: "consume".into(),
            principal: ServicePrincipal { issuer: issuer.into(), subject: subject.into(), tenant: None },
            owner: owner.map(str::to_owned),
        };
        let mut triggers = Triggers::default();
        triggers.messages.push(handler("i", "a", Some("shared")));
        triggers.messages.push(handler("i", "b", Some("shared")));
        assert!(triggers.validate(&facts, IdWire::Legacy, &[]).is_err());
        triggers.messages[1].owner = Some("other".into());
        assert!(triggers.validate(&facts, IdWire::Legacy, &[]).is_ok());
        triggers.messages = vec![handler("i", "a", None), handler("j", "a", None)];
        assert!(triggers.validate(&facts, IdWire::Legacy, &[]).is_ok());
        triggers.messages[1].principal.issuer = "i".into();
        assert!(triggers.validate(&facts, IdWire::Legacy, &[]).is_err());
        assert!(!declares_message_queue(&json!({"operations":{"read":{"kind":"read","access":{"messages.orders":true}}}}), "orders"));
    }

    #[test]
    fn generic_hmac_accepts_only_the_exact_body_and_keys_on_its_digest() {
        let hook = webhook(Signature::HmacSha256 { header: "x-hub-signature-256".into(), prefix: "sha256=".into(), base64: false });
        let body = br#"{"action":"opened"}"#;
        let good = format!("sha256={}", hex(&sign(&hook.secret, &[body])));
        // A spoofed delivery header cannot mint a new identity for a captured request.
        let ok = verify(&hook, &headers(&[("x-hub-signature-256", good.clone()), ("x-github-delivery", "d-1".into())]), body, 0).unwrap();
        let spoofed = verify(&hook, &headers(&[("x-hub-signature-256", good.clone()), ("x-github-delivery", "d-2".into())]), body, 0).unwrap();
        assert_eq!((ok.clone(), spoofed), (hex(&Sha256::digest(body)), ok));
        assert_eq!(verify(&hook, &headers(&[("x-hub-signature-256", good.clone())]), br#"{"action":"closed"}"#, 0), Err(Rejection::Signature));
        assert_eq!(verify(&hook, &headers(&[]), body, 0), Err(Rejection::Signature));
        let duplicated = headers(&[("x-hub-signature-256", good.clone()), ("x-hub-signature-256", good)]);
        assert_eq!(verify(&hook, &duplicated, body, 0), Err(Rejection::Signature));
    }

    #[test]
    fn hex_signatures_require_exact_sha256_encoding() {
        assert_eq!(unhex(&"aB".repeat(32)), Some(vec![0xab; 32]));
        for invalid in ["00".repeat(31), "00".repeat(33), format!("+1{}", "00".repeat(31)), format!("gg{}", "00".repeat(31))] {
            assert_eq!(unhex(&invalid), None);
        }
        let hook = webhook(Signature::HmacSha256 { header: "x-hub-signature-256".into(), prefix: "sha256=".into(), base64: false });
        let body = br#"{}"#;
        let signature = hex(&sign(&hook.secret, &[body]));
        assert!(verify(&hook, &headers(&[("x-hub-signature-256", format!("sha256={}", signature.to_uppercase()))]), body, 0).is_ok());
    }

    #[test]
    fn stripe_checks_signature_before_timestamp_and_accepts_rotated_secrets() {
        let hook = webhook(Signature::Stripe { tolerance: Duration::from_secs(300) });
        let body = br#"{"id":"evt_1"}"#;
        let signature = hex(&sign(&hook.secret, &[b"1000.", body]));
        let value = format!("t=1000,v1={},v1={signature}", "00".repeat(32));
        assert!(verify(&hook, &headers(&[("stripe-signature", value.clone())]), body, 1200).is_ok());
        assert_eq!(verify(&hook, &headers(&[("stripe-signature", value.clone())]), body, 1400), Err(Rejection::Stale));
        let forged = format!("t=1300,v1={signature}");
        assert_eq!(verify(&hook, &headers(&[("stripe-signature", forged)]), body, 1300), Err(Rejection::Signature));
    }

    #[test]
    fn legacy_message_recovery_requires_the_same_payload_and_identity() {
        let lease = aip_execution::messages::MessageLease {
            id: "id".into(),
            owner: "owner".into(),
            queue: "queue".into(),
            payload: json!({"value":1}),
            deliveries: 2,
            max_deliveries: 3,
            epoch: 2,
            token: "token".into(),
            worker: "worker".into(),
            lease_until: "later".into(),
        };
        let envelope = |message: Value| json!({"message":message.to_string()});
        assert!(message_input_matches(&envelope(json!({"id":"id","queue":"queue","payload":{"value":1},"deliveries":1})), &lease));
        for message in [
            json!({"id":"other","queue":"queue","payload":{"value":1},"deliveries":1}),
            json!({"id":"id","queue":"other","payload":{"value":1},"deliveries":1}),
            json!({"id":"id","queue":"queue","payload":{"value":2},"deliveries":1}),
            json!({"id":"id","queue":"queue","payload":{"value":1},"deliveries":3}),
            json!({"id":"id","queue":"queue","payload":{"value":1},"deliveries":0}),
        ] {
            assert!(!message_input_matches(&envelope(message), &lease));
        }
        assert!(!message_input_matches(&json!({}), &lease));
    }

    #[test]
    fn webhook_verification_rejects_excessive_candidates_and_empty_signed_ids() {
        let hook = webhook(Signature::StandardWebhooks { tolerance: Duration::from_secs(300) });
        let body = br#"{}"#;
        let signature = STANDARD.encode(sign(&hook.secret, &[b".1000.", body]));
        let empty = headers(&[("webhook-id", "".into()), ("webhook-timestamp", "1000".into()), ("webhook-signature", format!("v1,{signature}"))]);
        assert_eq!(verify(&hook, &empty, body, 1000), Err(Rejection::Signature));

        let signature = STANDARD.encode(sign(&hook.secret, &[b"msg.1000.", body]));
        let many = format!("{}v1,{signature}", "v1,bad ".repeat(MAX_SIGNATURE_CANDIDATES));
        let too_many = headers(&[("webhook-id", "msg".into()), ("webhook-timestamp", "1000".into()), ("webhook-signature", many)]);
        assert_eq!(verify(&hook, &too_many, body, 1000), Err(Rejection::Signature));

        let stripe = webhook(Signature::Stripe { tolerance: Duration::from_secs(300) });
        let signature = hex(&sign(&stripe.secret, &[b"1000.", body]));
        let many = format!("t=1000,{}v1={signature}", "v1=00,".repeat(MAX_SIGNATURE_CANDIDATES));
        assert_eq!(verify(&stripe, &headers(&[("stripe-signature", many)]), body, 1000), Err(Rejection::Signature));
    }

    #[test]
    fn signed_headers_are_case_insensitive_and_duplicates_are_rejected() {
        let hook = webhook(Signature::StandardWebhooks { tolerance: Duration::from_secs(300) });
        let body = br#"{}"#;
        let signature = STANDARD.encode(sign(&hook.secret, &[b"msg.1000.", body]));
        let mixed = headers(&[("Webhook-ID", "msg".into()), ("Webhook-Timestamp", "1000".into()), ("Webhook-Signature", format!("v1,{signature}"))]);
        assert_eq!(verify(&hook, &mixed, body, 1000).unwrap(), hex(&Sha256::digest(b"msg")));
        for (key, value) in [("webhook-id", "msg"), ("webhook-timestamp", "1000"), ("webhook-signature", "v1,bad")] {
            let mut duplicate = mixed.clone();
            duplicate.push((key.into(), value.into()));
            assert_eq!(verify(&hook, &duplicate, body, 1000), Err(Rejection::Signature));
        }
        for timestamp in ["+1000", "-1", "00000000000000001000"] {
            let message = format!("msg.{timestamp}.");
            let signature = STANDARD.encode(sign(&hook.secret, &[message.as_bytes(), body]));
            let signed =
                headers(&[("webhook-id", "msg".into()), ("webhook-timestamp", timestamp.into()), ("webhook-signature", format!("v1,{signature}"))]);
            assert_eq!(verify(&hook, &signed, body, 1000), Err(Rejection::Signature));
        }
    }

    #[test]
    fn schedule_misfire_uses_exact_utc_age_and_stable_slot_identity() {
        let schedule = Schedule {
            name: "daily".into(),
            operation: "job".into(),
            cron: crate::schedule::Cron::parse("0 0 * * *", "Asia/Seoul").unwrap(),
            input: json!({}),
            principal: ServicePrincipal { issuer: "issuer".into(), subject: "service".into(), tenant: None },
            misfire_grace: Duration::from_secs(60),
        };
        let at = |text: &str| chrono::DateTime::parse_from_rfc3339(text).unwrap().with_timezone(&chrono::Utc);
        let slot = at("2026-12-21T15:00:00Z").timestamp();
        assert_eq!(schedule.due_slot_at(at("2026-12-21T14:59:59Z")), None);
        assert_eq!(schedule.due_slot_at(at("2026-12-21T15:00:00Z")), Some(slot));
        assert_eq!(schedule.due_slot_at(at("2026-12-21T15:01:00Z")), Some(slot));
        assert_eq!(schedule.due_slot_at(at("2026-12-21T15:01:00.001Z")), None);
        assert_eq!(schedule_key(&schedule.name, slot), format!("schedule:daily:{slot}"));
    }

    #[test]
    fn collection_schedule_coalesces_missed_weekday_slots_with_stable_keys() {
        let schedule = Schedule {
            name: "collection".into(),
            operation: "collectWindow".into(),
            cron: crate::schedule::Cron::parse("*/15 9-15 * * mon-fri", "Asia/Seoul").unwrap(),
            input: json!({}),
            principal: ServicePrincipal { issuer: "issuer".into(), subject: "collector".into(), tenant: None },
            misfire_grace: Duration::from_secs(3600),
        };
        let at = |text: &str| chrono::DateTime::parse_from_rfc3339(text).unwrap().with_timezone(&chrono::Utc);
        // Wednesday, 09:47 KST: only the most recent slot (09:45), not all missed slots.
        let slot = at("2026-12-23T00:45:00Z").timestamp();
        assert_eq!(schedule.due_slot_at(at("2026-12-23T00:47:00Z")), Some(slot));
        assert_eq!(schedule.due_slot_at(at("2026-12-23T00:59:59Z")), Some(slot));
        assert_ne!(schedule_key(&schedule.name, slot), schedule_key(&schedule.name, slot - 900));
        assert_eq!(schedule_key(&schedule.name, slot), format!("schedule:collection:{slot}"));
        assert_eq!(schedule.due_slot_at(at("2026-12-26T00:47:00Z")), None);
        // Exactly one hour after Friday's final slot is still inside the grace boundary.
        let final_slot = at("2026-12-25T06:45:00Z").timestamp();
        assert_eq!(schedule.due_slot_at(at("2026-12-25T07:45:00Z")), Some(final_slot));
        assert_eq!(schedule.due_slot_at(at("2026-12-25T07:45:00.001Z")), None);
    }

    #[test]
    fn schedule_misfire_survives_a_local_date_rollback() {
        let schedule = Schedule {
            name: "expiry".into(),
            operation: "job".into(),
            cron: crate::schedule::Cron::parse("0 0 * * *", "America/Goose_Bay").unwrap(),
            input: json!({}),
            principal: ServicePrincipal { issuer: "issuer".into(), subject: "service".into(), tenant: None },
            misfire_grace: Duration::from_secs(300),
        };
        let at = |text: &str| chrono::DateTime::parse_from_rfc3339(text).unwrap().with_timezone(&chrono::Utc);
        let slot = at("2009-11-01T03:00:00Z").timestamp();
        assert_eq!(schedule.due_slot_at(at("2009-11-01T03:00:00Z")), Some(slot));
        assert_eq!(schedule.due_slot_at(at("2009-11-01T03:05:00Z")), Some(slot));
        assert_eq!(schedule.due_slot_at(at("2009-11-01T03:05:00.001Z")), None);
        assert_eq!(schedule_key(&schedule.name, slot), format!("schedule:expiry:{slot}"));
    }

    #[test]
    fn standard_webhooks_bind_id_timestamp_and_body() {
        let hook = webhook(Signature::StandardWebhooks { tolerance: Duration::from_secs(300) });
        let body = br#"{"type":"user.created"}"#;
        let signature = STANDARD.encode(sign(&hook.secret, &[b"msg_1.1000.", body]));
        let good =
            headers(&[("webhook-id", "msg_1".into()), ("webhook-timestamp", "1000".into()), ("webhook-signature", format!("v1,bad v1,{signature}"))]);
        assert_eq!(verify(&hook, &good, body, 1000).unwrap(), hex(&Sha256::digest(b"msg_1")));
        for invalid_id in [" msg", "msg ", " ", "msg\t1", "메시지", "msg\u{007f}"] {
            let signed_prefix = format!("{invalid_id}.1000.");
            let signature = STANDARD.encode(sign(&hook.secret, &[signed_prefix.as_bytes(), body]));
            let invalid =
                headers(&[("webhook-id", invalid_id.into()), ("webhook-timestamp", "1000".into()), ("webhook-signature", format!("v1,{signature}"))]);
            assert_eq!(verify(&hook, &invalid, body, 1000), Err(Rejection::Signature));
        }
        let other_id =
            headers(&[("webhook-id", "msg_2".into()), ("webhook-timestamp", "1000".into()), ("webhook-signature", format!("v1,{signature}"))]);
        assert_eq!(verify(&hook, &other_id, body, 1000), Err(Rejection::Signature));
        assert_eq!(decode_secret(&hook.signature, "whsec_MDEyMzQ1Njc4OWFiY2RlZg=="), Some(b"0123456789abcdef".to_vec()));
        assert_eq!(decode_secret(&hook.signature, "MDEy"), None);
        assert!(webhook_key("hook", &hex(&Sha256::digest(b"x"))).len() <= 100);
    }
    #[test]
    fn generic_hmac_matches_independent_hex_and_base64_vectors() {
        // A harmless fixed vector computed independently with Python's
        // hmac.new(..., hashlib.sha256). The exact raw trailing LF is signed.
        let body = b"{\"event\":\"fixture\"}\n";
        let expected_hex = "d38efe4283cc80bc9ba593a05c3ec9774f2ce59a8717392981b84732321bb331";
        let expected_b64 = "047+QoPMgLybpZOgXD7Jd08s5ZqHFzkpgbhHMjIbszE=";
        for (name, prefix, base64, signature) in
            [("x-hub-signature-256", "sha256=", false, expected_hex), ("x-shopify-hmac-sha256", "", true, expected_b64)]
        {
            let mut hook = webhook(Signature::HmacSha256 { header: name.into(), prefix: prefix.into(), base64 });
            hook.secret = b"fixture-webhook-old-key-01".to_vec();
            let signed = headers(&[(name, format!("{prefix}{signature}"))]);
            let delivery = verify(&hook, &signed, body, 1000).unwrap();
            assert_eq!(delivery, hex(&Sha256::digest(body)));
            // Unsigned delivery headers and server time cannot mint a new
            // identity for a timestamp-less signed body.
            let mut redelivery = signed.clone();
            redelivery.push(("x-fixture-delivery".into(), "different".into()));
            assert_eq!(verify(&hook, &redelivery, body, 2000).unwrap(), delivery);
            assert_eq!(verify(&hook, &signed, b"{\"event\":\"fixture\"}", 1000), Err(Rejection::Signature));
            let mut altered = hook.secret.clone();
            altered[0] ^= 1;
            hook.secret = altered;
            assert_eq!(verify(&hook, &signed, body, 1000), Err(Rejection::Signature));
        }
    }

    #[test]
    fn stripe_two_signing_keys_preserve_body_identity_across_provider_redelivery() {
        let mut old = webhook(Signature::Stripe { tolerance: Duration::from_secs(300) });
        let mut new = webhook(Signature::Stripe { tolerance: Duration::from_secs(300) });
        old.secret = b"fixture-webhook-old-key-01".to_vec();
        new.secret = b"fixture-webhook-new-key-02".to_vec();
        let body = br#"{"event":"fixture"}"#;
        let expected = hex(&Sha256::digest(body));
        for timestamp in [1000, 1100] {
            let prefix = format!("{timestamp}.");
            let old_sig = hex(&sign(&old.secret, &[prefix.as_bytes(), body]));
            let new_sig = hex(&sign(&new.secret, &[prefix.as_bytes(), body]));
            for (first, second) in [(&old_sig, &new_sig), (&new_sig, &old_sig)] {
                let signed = headers(&[("Stripe-Signature", format!("t={timestamp},v1={first},v1={second}"))]);
                for hook in [&old, &new] {
                    let delivery = verify(hook, &signed, body, 1200).unwrap();
                    assert_eq!(delivery, expected);
                    assert_eq!(webhook_key("fixture", &delivery), webhook_key("fixture", &expected));
                    assert!(verify(hook, &signed, body, timestamp + 300).is_ok());
                    assert!(verify(hook, &signed, body, timestamp - 300).is_ok());
                    assert_eq!(verify(hook, &signed, body, timestamp + 301), Err(Rejection::Stale));
                    assert_eq!(verify(hook, &signed, body, timestamp - 301), Err(Rejection::Stale));
                    assert_eq!(verify(hook, &signed, b"{}", timestamp), Err(Rejection::Signature));
                }
            }
            let old_only = headers(&[("stripe-signature", format!("t={timestamp},v1={old_sig}"))]);
            let new_only = headers(&[("stripe-signature", format!("t={timestamp},v1={new_sig}"))]);
            assert!(verify(&old, &old_only, body, timestamp).is_ok());
            assert!(verify(&new, &new_only, body, timestamp).is_ok());
            assert_eq!(verify(&new, &old_only, body, timestamp), Err(Rejection::Signature));
            assert_eq!(verify(&old, &new_only, body, timestamp), Err(Rejection::Signature));
        }
    }

    #[test]
    fn standard_webhook_outbound_signature_matches_inbound_rotation_and_delivery_key() {
        use aip_execution::integrations::standard_webhook_signature;
        let mut old = webhook(Signature::StandardWebhooks { tolerance: Duration::from_secs(300) });
        let mut new = webhook(Signature::StandardWebhooks { tolerance: Duration::from_secs(300) });
        old.secret = b"fixture-webhook-old-key-01".to_vec();
        new.secret = b"fixture-webhook-new-key-02".to_vec();
        let body = br#"{"event":"fixture"}"#;
        let id = "fixture-msg";
        let expected = hex(&Sha256::digest(id.as_bytes()));
        for timestamp in [1000, 1100] {
            let old_sig = standard_webhook_signature(&old.secret, id, timestamp as u64, body);
            let new_sig = standard_webhook_signature(&new.secret, id, timestamp as u64, body);
            let signed_headers =
                |signature| headers(&[("Webhook-ID", id.into()), ("Webhook-Timestamp", timestamp.to_string()), ("Webhook-Signature", signature)]);
            for (first, second) in [(&old_sig, &new_sig), (&new_sig, &old_sig)] {
                let signed = signed_headers(format!("v1,{first} v1,{second}"));
                for hook in [&old, &new] {
                    let delivery = verify(hook, &signed, body, 1200).unwrap();
                    assert_eq!(delivery, expected);
                    assert_eq!(webhook_key("fixture", &delivery), webhook_key("fixture", &expected));
                    assert!(verify(hook, &signed, body, timestamp + 300).is_ok());
                    assert!(verify(hook, &signed, body, timestamp - 300).is_ok());
                    assert_eq!(verify(hook, &signed, body, timestamp + 301), Err(Rejection::Stale));
                    assert_eq!(verify(hook, &signed, body, timestamp - 301), Err(Rejection::Stale));
                    assert_eq!(verify(hook, &signed, b"{}", timestamp), Err(Rejection::Signature));
                    let mut duplicate = signed.clone();
                    duplicate.push(("webhook-signature".into(), format!("v1,{first}")));
                    assert_eq!(verify(hook, &duplicate, body, timestamp), Err(Rejection::Signature));
                }
            }
            assert_eq!(verify(&new, &signed_headers(format!("v1,{old_sig}")), body, timestamp), Err(Rejection::Signature));
            assert_eq!(verify(&old, &signed_headers(format!("v1,{new_sig}")), body, timestamp), Err(Rejection::Signature));
        }
        // Distinct, newly signed body paired with same delivery ID still maps
        // to the same key. The caller's job journal, not this verifier, owns
        // the body-conflict decision (the documented 409).
        let changed = b"{}";
        let sig = standard_webhook_signature(&new.secret, id, 1200, changed);
        let signed = headers(&[("webhook-id", id.into()), ("webhook-timestamp", "1200".into()), ("webhook-signature", format!("v1,{sig}"))]);
        assert_eq!(verify(&new, &signed, changed, 1200).unwrap(), expected);
    }

    // Published vectors, not produced by this crate: they pin the exact byte layout the providers use.
    #[test]
    fn github_documented_vector_verifies_and_a_one_byte_change_does_not() {
        let mut hook = webhook(Signature::HmacSha256 { header: "x-hub-signature-256".into(), prefix: "sha256=".into(), base64: false });
        // GitHub docs, "Validating webhook deliveries".
        hook.secret = b"It's a Secret to Everybody".to_vec();
        let signed = headers(&[("X-Hub-Signature-256", "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17".into())]);
        assert!(verify(&hook, &signed, b"Hello, World!", 0).is_ok());
        assert_eq!(verify(&hook, &signed, b"Hello, World?", 0), Err(Rejection::Signature));
        assert_eq!(verify(&hook, &headers(&[("X-Hub-Signature-256", "sha1=757107ea".into())]), b"Hello, World!", 0), Err(Rejection::Signature));
    }

    #[test]
    fn standard_webhooks_reference_vector_matches_inbound_and_outbound() {
        use aip_execution::integrations::standard_webhook_signature;
        // The Standard Webhooks specification's reference test data (standard-webhooks repository, libraries tests).
        let mut hook = webhook(Signature::StandardWebhooks { tolerance: Duration::from_secs(300) });
        hook.secret = decode_secret(&hook.signature, "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw").unwrap();
        let (id, timestamp, body) = ("msg_p5jXN8AQM9LWM0D4loKWxJek", 1614265330, br#"{"test": 2432232314}"#.as_slice());
        let expected = "g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE=";
        assert_eq!(standard_webhook_signature(&hook.secret, id, timestamp, body), expected, "outbound signer");
        let signed =
            headers(&[("webhook-id", id.into()), ("webhook-timestamp", timestamp.to_string()), ("webhook-signature", format!("v1,{expected}"))]);
        assert!(verify(&hook, &signed, body, timestamp as i64).is_ok(), "inbound verifier");
        assert_eq!(verify(&hook, &signed, br#"{"test": 2432232315}"#, timestamp as i64), Err(Rejection::Signature));
    }

    #[test]
    fn a_retired_secret_still_authenticates_and_reports_which_key_matched() {
        let mut hook = webhook(Signature::HmacSha256 { header: "x-sig".into(), prefix: "sha256=".into(), base64: false });
        let (old, new, other) =
            (b"fixture-webhook-old-key-01".to_vec(), b"fixture-webhook-new-key-02".to_vec(), b"fixture-webhook-else-key3".to_vec());
        hook.secret = new.clone();
        hook.previous_secrets = vec![old.clone()];
        let body = br#"{"event":"fixture"}"#;
        let with = |key: &[u8]| headers(&[("x-sig", format!("sha256={}", hex(&sign(key, &[body]))))]);
        assert_eq!(verify_keyed(&hook, &with(&new), body, 0).map(|(_, key)| key), Ok(0));
        assert_eq!(verify_keyed(&hook, &with(&old), body, 0).map(|(_, key)| key), Ok(1));
        assert_eq!(verify_keyed(&hook, &with(&other), body, 0), Err(Rejection::Signature));
        // The job key does not depend on the secret, so a provider that flips secrets mid-retry still dedupes.
        assert_eq!(verify(&hook, &with(&new), body, 0), verify(&hook, &with(&old), body, 0));
        // Once the entry is removed the retired secret no longer authenticates.
        hook.previous_secrets.clear();
        assert_eq!(verify_keyed(&hook, &with(&old), body, 0), Err(Rejection::Signature));
    }

    #[test]
    fn rotation_works_for_stripe_and_standard_webhooks_schemes() {
        let (old, new) = (b"fixture-webhook-old-key-01".to_vec(), b"fixture-webhook-new-key-02".to_vec());
        let body = br#"{"event":"fixture"}"#;
        let mut stripe = webhook(Signature::Stripe { tolerance: Duration::from_secs(300) });
        stripe.secret = new.clone();
        stripe.previous_secrets = vec![old.clone()];
        let only_old = headers(&[("stripe-signature", format!("t=1000,v1={}", hex(&sign(&old, &[b"1000.", body]))))]);
        assert_eq!(verify_keyed(&stripe, &only_old, body, 1000).map(|(_, key)| key), Ok(1));
        let mut standard = webhook(Signature::StandardWebhooks { tolerance: Duration::from_secs(300) });
        standard.secret = new;
        standard.previous_secrets = vec![old.clone()];
        let sig = aip_execution::integrations::standard_webhook_signature(&old, "m1", 1000, body);
        let only_old = headers(&[("webhook-id", "m1".into()), ("webhook-timestamp", "1000".into()), ("webhook-signature", format!("v1,{sig}"))]);
        assert_eq!(verify_keyed(&standard, &only_old, body, 1000).map(|(_, key)| key), Ok(1));
    }

    #[test]
    fn previous_secret_limits_are_enforced_by_validation() {
        let facts = serde_json::json!({"operations":{}});
        let check = |previous: Vec<Vec<u8>>| {
            let mut hook = webhook(Signature::HmacSha256 { header: "x-sig".into(), prefix: String::new(), base64: false });
            hook.previous_secrets = previous;
            Triggers { webhooks: vec![hook], ..Default::default() }.validate(&facts, IdWire::SafeNumber, &[])
        };
        // The operation fixture is absent, so every outcome is an error; the previous-secret rule must be the one named.
        let message = |previous| check(previous).err().unwrap_or_default();
        let rule = "webhook previous secrets";
        assert!(message(vec![b"short".to_vec()]).starts_with(rule));
        assert!(message(vec![b"0123456789abcdef-secret".to_vec()]).starts_with(rule), "equal to the current secret");
        assert!(message(vec![b"fixture-webhook-old-key-01".to_vec(), b"fixture-webhook-old-key-01".to_vec()]).starts_with(rule));
        assert!(message(vec![vec![1; 16], vec![2; 16], vec![3; 16]]).starts_with(rule), "at most two");
        assert!(!message(vec![vec![1; 16], vec![2; 16]]).starts_with(rule));
    }
    #[test]
    fn schedule_bounded_catch_up_respects_exact_grace_and_oldest_first_keys() {
        let mut schedule = Schedule {
            name: "collection".into(),
            operation: "collectWindow".into(),
            cron: crate::schedule::Cron::parse("* * * * *", "UTC").unwrap(),
            input: json!({}),
            principal: ServicePrincipal { issuer: "issuer".into(), subject: "collector".into(), tenant: None },
            misfire_grace: Duration::from_secs(180),
        };
        let at = |text: &str| chrono::DateTime::parse_from_rfc3339(text).unwrap().with_timezone(&chrono::Utc);
        let now = at("2026-12-21T10:04:00Z");
        assert_eq!(schedule.due_slots_at(now), vec![schedule.due_slot_at(now).unwrap()]);
        schedule.cron = schedule.cron.clone().with_catch_up_limit(3).unwrap();
        let slots = schedule.due_slots_at(now);
        assert_eq!(
            slots,
            vec![at("2026-12-21T10:02:00Z").timestamp(), at("2026-12-21T10:03:00Z").timestamp(), at("2026-12-21T10:04:00Z").timestamp()]
        );
        assert_eq!(slots.iter().map(|slot| schedule_key(&schedule.name, *slot)).collect::<std::collections::BTreeSet<_>>().len(), 3);
        schedule.cron = schedule.cron.clone().with_catch_up_limit(16).unwrap();
        schedule.misfire_grace = Duration::from_secs(60);
        assert_eq!(schedule.due_slots_at(now), vec![at("2026-12-21T10:03:00Z").timestamp(), at("2026-12-21T10:04:00Z").timestamp()]);
        assert_eq!(schedule.due_slots_at(at("2026-12-21T10:04:00.001Z")), vec![at("2026-12-21T10:04:00Z").timestamp()]);
    }
}
