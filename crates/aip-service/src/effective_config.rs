//! Safe, bounded provenance for existing service configuration.
//! Parse the original typed document first: a Value roundtrip must never
//! bypass serde's unknown-field, duplicate-field or null checks.
use super::{CONFIG_BYTES, Config, Gate, configuration_from_source, read_bounded};
use serde_json::{Value, json};
use std::path::Path;

pub(super) fn load(path: &Path) -> Result<(Config, Value), Value> {
    let source = read_bounded(path, CONFIG_BYTES, "CONFIG_IO")?;
    let config = configuration_from_source(&source, path, Gate::Preflight)?;
    let mut effective = report(&config, &source)?;
    effective["defaultsContract"] = defaults_contract::report();
    effective["interpretation"] = interpretation::report(&source);
    Ok((config, effective))
}

fn source(raw: Option<&Value>) -> &'static str {
    match raw {
        None => "default",
        Some(Value::Null) => "explicit-null",
        Some(_) => "explicit",
    }
}

fn entry(value: Value, origin: &'static str) -> Value {
    json!({"value": value, "source": origin})
}

fn field(raw: &Value, section: &str, key: &str, value: Value) -> Value {
    let origin = match raw.get(section) {
        Some(Value::Null) => "explicit-null",
        Some(section) => source(section.get(key)),
        None => "default",
    };
    entry(value, origin)
}

fn top(raw: &Value, key: &str, value: Value) -> Value {
    entry(value, source(raw.get(key)))
}

/// Intentionally NOT a serialization of Config, Infrastructure or raw JSON.
/// New fields need an explicit safety review. All emitted strings are fixed
/// labels, and no environment variables, paths, secrets or arbitrary names
/// are copied. This report describes static interpretation, not readiness.
fn report(config: &Config, original: &str) -> Result<Value, Value> {
    let raw: Value = serde_json::from_str(original).map_err(|_| super::error("BAD_CONFIG", "설정 출처를 읽을 수 없음"))?;
    let (limits, grace) = super::infrastructure::effective_resource_limits(config);
    let realtime = config.realtime.runtime();
    let rate = config.rate_limit.as_ref();
    let socketio = config.socketio.as_ref().and_then(|socket| socket.build());
    let job_slots = config.job_pools.as_ref().map_or(limits.jobs, |pools| pools.values().fold(0usize, |sum, cap| sum.saturating_add(*cap)));
    let mut fields = serde_json::Map::new();
    let mut add = |section: &str, key: &str, value: Value| {
        fields.insert(format!("{section}.{key}"), field(&raw, section, key, value));
    };
    add("db_pool", "max_size", json!(config.db_pool.max_size));
    add("db_pool", "acquire_timeout_ms", json!(config.db_pool.acquire_timeout_ms));
    add("db_pool", "idle_timeout_ms", json!(config.db_pool.idle_timeout_ms));
    add("limits", "connections", json!(limits.connections));
    add("limits", "workers", json!(limits.workers));
    add("limits", "jobs", json!(limits.jobs));
    add("limits", "job_calls", json!(limits.job_calls));
    add("limits", "write_calls", json!(limits.write_calls));
    add("limits", "jobs_retained", json!(limits.jobs_retained));
    add("limits", "uploads", json!(limits.uploads));
    add("limits", "per_principal_realtime", json!(limits.per_principal_realtime));
    add("limits", "per_principal_workers", json!(limits.per_principal_workers));
    add("limits", "per_principal_uploads", json!(limits.per_principal_uploads));
    add("limits", "shutdown_grace_ms", json!(grace.as_millis() as u64));
    add("realtime", "enabled", json!(realtime.enabled));
    add("realtime", "max_connections", json!(realtime.max_connections));
    add("realtime", "max_lifetime_ms", json!(realtime.max_lifetime.as_millis() as u64));
    add("realtime", "heartbeat_ms", json!(realtime.heartbeat_interval.as_millis() as u64));
    add("realtime", "poll_ms", json!(realtime.poll_interval.as_millis() as u64));
    add("realtime", "query_poll_ms", json!(realtime.query_poll_interval.as_millis() as u64));
    add("messaging", "enabled", json!(config.messaging.enabled));
    add("messaging", "client_publish", json!(config.messaging.client_publish));
    add("messaging", "client_consume", json!(config.messaging.client_consume));
    add("retention", "outbox_dispatched_days", json!(config.retention.outbox_dispatched_days));
    add("retention", "outbox_unhandled_days", json!(config.retention.outbox_unhandled_days));
    add("retention", "events_days", json!(config.retention.events_days));
    if let Some(rate) = rate {
        add("rate_limit", "limit", json!(rate.limit));
        add("rate_limit", "window_ms", json!(rate.window_ms));
    }
    // Report only the fixed provider label and its existing scalar quotas.
    // Never copy directory, endpoint, bucket, region, key/env or CA names.
    if let Some(objects) = &config.objects {
        use super::infrastructure::ObjectsConfig;
        let (kind, local_max, total, count) = match objects {
            ObjectsConfig::Local { max_bytes, max_total_bytes, max_objects, .. } => ("local", Some(*max_bytes), *max_total_bytes, *max_objects),
            ObjectsConfig::S3 { max_total_bytes, max_objects, .. } => ("s3", None, *max_total_bytes, *max_objects),
            ObjectsConfig::GcsHmac { max_total_bytes, max_objects, .. } => ("gcs_hmac", None, *max_total_bytes, *max_objects),
        };
        add("objects", "kind", json!(kind));
        if let Some(max_bytes) = local_max {
            add("objects", "max_bytes", json!(max_bytes));
        }
        add("objects", "max_total_bytes", json!(total));
        add("objects", "max_objects", json!(count));
    }
    if let Some(socket) = &socketio {
        add("socketio", "max_packet_bytes", json!(socket.max_packet_bytes));
        add("socketio", "ping_interval_ms", json!(socket.ping_interval.as_millis() as u64));
        add("socketio", "ping_timeout_ms", json!(socket.ping_timeout.as_millis() as u64));
        add("socketio", "connect_timeout_ms", json!(socket.connect_timeout.as_millis() as u64));
        add("socketio", "max_lifetime_ms", json!(socket.max_lifetime.as_millis() as u64));
    }
    // Only boolean policy switches and numeric lifetime/length limits are
    // exposed. No issuer, claims, resource names, key material or paths.
    let provisioning = &config.auth.provisioning;
    let raw_provisioning = raw.get("auth").and_then(|auth| auth.get("provisioning"));
    let raw_fixed = raw_provisioning.and_then(|p| p.get("fixed_defaults"));
    for (name, value, origin) in [
        ("auth.provisioning.enabled", json!(provisioning.enabled), source(raw_provisioning.and_then(|p| p.get("enabled")))),
        (
            "auth.provisioning.require_email_verified",
            json!(provisioning.require_email_verified),
            source(raw_provisioning.and_then(|p| p.get("require_email_verified"))),
        ),
        (
            "auth.provisioning.fixed_defaults.activated",
            json!(provisioning.fixed_defaults.activated),
            source(raw_fixed.and_then(|p| p.get("activated"))),
        ),
    ] {
        fields.insert(name.into(), entry(value, origin));
    }
    fields.insert("credentials.enabled".into(), top(&raw, "credentials", json!(config.credentials.is_some())));
    if let Some(credentials) = &config.credentials {
        let raw_credentials = raw.get("credentials");
        for (key, value) in [
            ("access_ttl_secs", json!(credentials.access_ttl_secs)),
            ("refresh_idle_days", json!(credentials.refresh_idle_days)),
            ("refresh_absolute_days", json!(credentials.refresh_absolute_days)),
            ("cookie_secure", json!(credentials.cookie_secure)),
            ("password_min_chars", json!(credentials.password_min_chars)),
            ("password_max_chars", json!(credentials.password_max_chars)),
            ("name_min_chars", json!(credentials.name_min_chars)),
            ("name_max_chars", json!(credentials.name_max_chars)),
        ] {
            fields.insert(format!("credentials.{key}"), field(&raw, "credentials", key, value));
        }
        fields
            .insert("credentials.mail.enabled".into(), entry(json!(credentials.mail.is_some()), source(raw_credentials.and_then(|c| c.get("mail")))));
        if let Some(mail) = &credentials.mail {
            let raw_mail = raw_credentials.and_then(|c| c.get("mail"));
            for (key, value) in [
                ("code_ttl_secs", json!(mail.code_ttl_secs)),
                ("reset_ttl_secs", json!(mail.reset_ttl_secs)),
                ("max_attempts", json!(mail.max_attempts)),
            ] {
                fields.insert(format!("credentials.mail.{key}"), entry(value, source(raw_mail.and_then(|m| m.get(key)))));
            }
        }
    }
    super::accounts_config::effective_fields(config, &raw, &mut fields);
    super::idp_config::effective_fields(config, &mut fields);
    fields.insert("rate_limit.enabled".into(), top(&raw, "rate_limit", json!(rate.is_some())));
    fields.insert("objects.enabled".into(), top(&raw, "objects", json!(config.objects.is_some())));
    fields.insert(
        "socketio.enabled".into(),
        entry(
            json!(socketio.is_some()),
            match raw.get("socketio") {
                Some(Value::Object(section)) => source(section.get("enabled")),
                other => source(other),
            },
        ),
    );
    fields.insert("wire".into(), top(&raw, "wire", json!(config.wire.deployment_label())));
    fields.insert("object_transfer_lifetime_ms".into(), top(&raw, "object_transfer_lifetime_ms", json!(config.object_transfer_lifetime_ms)));
    fields.insert("developer_diagnostics".into(), top(&raw, "developer_diagnostics", json!(config.developer_diagnostics)));
    let mut sections = serde_json::Map::new();
    for key in ["db_pool", "limits", "realtime", "messaging", "retention", "rate_limit", "socketio", "job_pools", "objects"] {
        sections.insert(key.into(), json!({"source": source(raw.get(key))}));
    }
    let capacity = if realtime.enabled { limits.realtime_capacity(realtime.max_connections) } else { 0 };
    let pool_count = config.job_pools.as_ref().map_or(1, |pools| pools.len());
    let default_job_policy = spike_v6_transport::triggers::JobPolicy::default();
    let job_overrides: Vec<Value> = config.job_policies.iter().enumerate().map(|(index, policy)| -> Result<Value, Value> {
        let raw_policy = raw.get("job_policies").and_then(|policies| policies.get(index));
        let runtime = policy.runtime();
        let mut item = json!({
            "index": index,
            "targetCount": policy.targets().len(),
            "max_attempts": entry(json!(runtime.max_attempts), source(raw_policy.and_then(|policy| policy.get("max_attempts")))),
            "retry_uncaught_errors": entry(json!(runtime.retry_uncaught), source(raw_policy.and_then(|policy| policy.get("retry_uncaught_errors")))),
        });
        if let Some(backoff) = policy.runtime_backoff().map_err(|message| super::error("JOB_POLICY_CONFIG", message))? {
            let raw_backoff = raw_policy.and_then(|policy| policy.get("backoff"));
            let from = |key| source(raw_backoff.and_then(|value| value.get(key)));
            item["backoff"] = json!({
                "initial_ms": entry(json!(backoff.initial_ms()), from("initial_ms")),
                "max_ms": entry(json!(backoff.max_ms()), from("max_ms")),
                "multiplier": entry(json!(backoff.multiplier()), from("multiplier")),
                "jitter": entry(json!(backoff.jitter().as_str()), from("jitter")),
            });
        }
        Ok(item)
    }).collect::<Result<Vec<_>,_>>()?;
    let mut report = json!({
        "schema": "aip-effective-config/1",
        "scope": "static-config-only",
        "fields": fields,
        "sections": sections,
        "jobPolicy": {
            "default": {
                "max_attempts": entry(json!(default_job_policy.max_attempts), "default"),
                "retry_uncaught_errors": entry(json!(default_job_policy.retry_uncaught), "default")
            },
            "overrides": job_overrides
        },
        "derived": {
            "realtime_slots": entry(json!(capacity), "derived"),
            "job_slots": entry(json!(job_slots), "derived"),
            "job_pool_count": entry(json!(pool_count), "derived"),
            "job_pool_mode": entry(json!(if config.job_pools.is_some() { "explicit-pools" } else { "all-queues" }), "derived")
        }
    });
    if let Some(workers)=config.workers.as_ref() {
        let mut retries=Vec::new();
        let mut has_policy=false;
        for (index,integration) in workers.integrations.iter().enumerate() {
            if let Some(retry)=integration.retry.as_ref() {
                has_policy=true;
                let policy=retry.runtime().map_err(|message| super::error("INTEGRATION_CONFIG",message))?;
                let raw_retry=raw.get("workers").and_then(|w|w.get("integrations")).and_then(|v|v.get(index)).and_then(|v|v.get("retry"));
                retries.push(json!({
                    "index":index,
                    "statuses":policy.statuses().iter().map(|status|entry(json!(status),"explicit")).collect::<Vec<_>>(),
                    "honor_retry_after":entry(json!(policy.honor_retry_after()),source(raw_retry.and_then(|v|v.get("honor_retry_after"))))
                }));
            } else {
                // Preserve actual array position without revealing the endpoint name.
                retries.push(json!({"index":index}));
            }
        }
        if has_policy { report["integrationRetryPolicies"]=json!(retries); }
    }
    if let Some(budgets) = workload_budgets::report(config, &raw) {
        report["workloadBudgets"] = budgets;
    }
    Ok(report)
}

mod compare;
mod defaults_contract;
mod interpretation;
mod workload_budgets;

pub(super) use compare::diff;

#[cfg(test)]
mod tests;
