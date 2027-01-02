use super::*;

fn document(extra: Value) -> Value {
    let mut raw = json!({
        "schema":"aip_defaults_test",
        "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}
    });
    raw.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    raw
}

fn resolved(extra: Value) -> (Config, Value) {
    let original = document(extra).to_string();
    let config = super::super::parse_configuration(&original).unwrap();
    let effective = report(&config, &original).unwrap();
    (config, effective)
}

#[test]
fn omitted_empty_and_partial_settings_keep_shared_defaults() {
    let (_, baseline) = resolved(json!({}));
    let (_, empty) = resolved(json!({"db_pool":{},"limits":{},"realtime":{},"rate_limit":{}}));
    for (key, field) in baseline["fields"].as_object().unwrap() {
        assert_eq!(field["value"], empty["fields"][key]["value"], "{key}");
    }
    assert_eq!(empty["sections"]["rate_limit"]["source"], "explicit");
    let (_, partial) =
        resolved(json!({"db_pool":{"max_size":8},"limits":{"workers":7},"realtime":{"query_poll_ms":1234},"rate_limit":{"limit":1200}}));
    assert_eq!(partial["fields"]["db_pool.max_size"], json!({"value":8,"source":"explicit"}));
    assert_eq!(partial["fields"]["db_pool.idle_timeout_ms"], baseline["fields"]["db_pool.idle_timeout_ms"]);
    assert_eq!(partial["fields"]["limits.workers"]["value"], 7);
    assert_eq!(partial["fields"]["limits.jobs"], baseline["fields"]["limits.jobs"]);
    assert_eq!(partial["fields"]["realtime.query_poll_ms"]["value"], 1234);
    assert_eq!(partial["fields"]["rate_limit.limit"]["value"], 1200);
    assert_eq!(partial["fields"]["rate_limit.window_ms"], json!({"value":60000,"source":"default"}));
}

#[test]
fn explicit_null_preserves_section_specific_meanings() {
    let (config, effective) = resolved(json!({"rate_limit":null,"limits":null,"socketio":null,"job_pools":null,"retention":{"events_days":null}}));
    assert!(config.rate_limit.is_none());
    assert!(config.limits.is_none());
    assert_eq!(effective["fields"]["rate_limit.enabled"], json!({"value":false,"source":"explicit-null"}));
    assert!(effective["fields"].get("rate_limit.limit").is_none());
    assert_eq!(effective["fields"]["limits.jobs"]["source"], "explicit-null");
    assert_eq!(effective["fields"]["socketio.enabled"]["value"], false);
    assert_eq!(effective["fields"]["retention.events_days"], json!({"value":null,"source":"explicit-null"}));
    assert_eq!(effective["derived"]["job_pool_mode"]["value"], "all-queues");
}

#[test]
fn socketio_is_opt_in_and_explicit_false_stays_disabled() {
    let (_, omitted) = resolved(json!({}));
    let (_, enabled) = resolved(json!({"socketio":{}}));
    let (_, disabled) = resolved(json!({"socketio":{"enabled":false}}));
    assert_eq!(omitted["fields"]["socketio.enabled"], json!({"value":false,"source":"default"}));
    assert_eq!(enabled["fields"]["socketio.enabled"]["value"], true);
    assert_eq!(enabled["fields"]["socketio.max_packet_bytes"]["value"], 512 * 1024);
    assert_eq!(disabled["fields"]["socketio.enabled"], json!({"value":false,"source":"explicit"}));
    assert!(disabled["fields"].get("socketio.max_packet_bytes").is_none());
}

#[test]
fn effective_capacity_and_pool_replacement_follow_runtime() {
    let (config, effective) =
        resolved(json!({"limits":{"connections":3,"jobs":9},"realtime":{"max_connections":32},"job_pools":{"payments":4,"default":2}}));
    let runtime = super::super::infrastructure::build(&config).unwrap();
    assert_eq!(effective["derived"]["realtime_slots"]["value"], runtime.resource_limits.realtime_capacity(runtime.realtime.max_connections));
    assert_eq!(effective["derived"]["job_slots"]["value"], 6);
    assert_eq!(effective["derived"]["job_pool_count"]["value"], 2);
    assert_eq!(effective["derived"]["job_pool_mode"]["value"], "explicit-pools");
    assert_eq!(runtime.job_pools.unwrap().values().sum::<usize>(), 6);
    let (_, disabled) = resolved(json!({"realtime":{"enabled":false},"limits":{"jobs":9}}));
    assert_eq!(disabled["derived"]["realtime_slots"]["value"], 0);
    assert_eq!(disabled["derived"]["job_slots"]["value"], 9);
}

#[test]
fn report_never_serializes_raw_strings_or_arbitrary_map_keys() {
    let marker = "private-sentinel";
    let mut raw =
        document(json!({"database_url_env":"PRIVATE_DSN","job_pools":{"private_sentinel":1},"allowed_origins":["https://private-sentinel.example"]}));
    raw["auth"]["issuer"] = json!(marker);
    raw["auth"]["jwks"]["path"] = json!(marker);
    let original = raw.to_string();
    let config = super::super::parse_configuration(&original).unwrap();
    let shown = report(&config, &original).unwrap().to_string();
    for forbidden in [marker, "PRIVATE_DSN", "private_sentinel", "issuer", "jwks"] {
        assert!(!shown.contains(forbidden), "{forbidden}");
    }
}

#[test]
fn typed_parser_still_rejects_unknown_duplicate_and_wrong_null() {
    for extra in [
        json!({"rate_limit":{"typo":1}}),
        json!({"rate_limit":{"limit":null}}),
        json!({"limits":{"jobs":null}}),
        json!({"db_pool":null}),
        json!({"realtime":null}),
    ] {
        assert!(super::super::parse_configuration(&document(extra).to_string()).is_err());
    }
    let duplicate = document(json!({})).to_string().replacen('{', r#"{"rate_limit":{"limit":1,"limit":2},"#, 1);
    assert!(super::super::parse_configuration(&duplicate).is_err());
}

#[test]
fn invalid_rate_bounds_remain_runtime_refusals() {
    for rate in [json!({"limit":0}), json!({"window_ms":0})] {
        let (config, effective) = resolved(json!({"rate_limit":rate}));
        assert_eq!(effective["scope"], "static-config-only");
        assert!(super::super::infrastructure::build(&config).is_err());
    }
}

#[test]
fn reported_limits_match_runtime_and_baseline_values() {
    let (config, effective) = resolved(json!({}));
    let runtime = super::super::infrastructure::build(&config).unwrap();
    assert_eq!(runtime.db_pool.max_size, 16);
    assert_eq!(runtime.resource_limits.jobs, 2);
    assert_eq!(runtime.realtime.query_poll_interval.as_millis(), 5000);
    assert_eq!(effective["fields"]["limits.jobs"]["value"], runtime.resource_limits.jobs);
    assert_eq!(effective["fields"]["rate_limit.limit"]["value"], runtime.rate_limit.unwrap().limit);
    assert_eq!(effective["fields"]["db_pool.max_size"]["value"], runtime.db_pool.max_size);
}

#[test]
fn answered_status_retry_provenance_preserves_positions_and_redaction() {
    let fixed=|name:&str,retry:Option<Value>| {
        let mut entry=json!({"name":name,"url":"https://provider.example","method":"POST","timeout_ms":1000,"max_request_bytes":1024,"max_response_bytes":1024});
        if let Some(retry)=retry { entry["retry"]=retry; }
        entry
    };
    let (_,omitted)=resolved(json!({"workers":{"directory":"./private-work","language":"node","integrations":[fixed("private_first",None),fixed("private_second",None)]}}));
    assert!(omitted.get("integrationRetryPolicies").is_none());
    let (_,selected)=resolved(json!({"workers":{"directory":"./private-work","language":"node","integrations":[fixed("private_first",None),fixed("private_second",Some(json!({"statuses":[503,429]})))]}}));
    assert_eq!(selected["integrationRetryPolicies"],json!([{"index":0},{"index":1,"statuses":[{"value":429,"source":"explicit"},{"value":503,"source":"explicit"}],"honor_retry_after":{"value":false,"source":"default"}}]));
    let serialized=selected.to_string();
    for hidden in ["private_first","private_second","private-work","provider.example"] { assert!(!serialized.contains(hidden)); }
}

#[test]
fn explicit_job_backoff_reports_only_selected_timing_with_partial_provenance() {
    let (_, effective) =
        resolved(json!({"job_policies":[{"operation":"private_a"},{"operation":"private_b","backoff":{"initial_ms":200,"jitter":"full"}}]}));
    let old = &effective["jobPolicy"]["overrides"][0];
    assert!(old.get("backoff").is_none());
    let selected = &effective["jobPolicy"]["overrides"][1]["backoff"];
    assert_eq!(
        selected,
        &json!({
            "initial_ms":{"value":200,"source":"explicit"},
            "max_ms":{"value":30000,"source":"default"},
            "multiplier":{"value":2,"source":"default"},
            "jitter":{"value":"full","source":"explicit"}
        })
    );
    assert!(!effective.to_string().contains("private_a"));
    assert!(!effective.to_string().contains("private_b"));
}

#[test]
fn partial_job_policy_uses_shared_defaults_without_merging_duplicate_operations() {
    let (config, effective) =
        resolved(json!({"job_policies":[{"operation":"private_job","retry_uncaught_errors":true},{"operation":"second","max_attempts":1}]}));
    let runtime = super::super::triggers::build_job_policies(&config.job_policies).unwrap();
    assert_eq!(effective["jobPolicy"]["default"]["max_attempts"]["value"], 3);
    assert_eq!(effective["jobPolicy"]["overrides"][0]["max_attempts"], json!({"value":runtime["private_job"].max_attempts,"source":"default"}));
    assert_eq!(effective["jobPolicy"]["overrides"][0]["retry_uncaught_errors"], json!({"value":true,"source":"explicit"}));
    assert_eq!(effective["jobPolicy"]["overrides"][1]["retry_uncaught_errors"]["value"], false);
    assert!(!effective.to_string().contains("private_job"));
    let (config, _) = resolved(json!({"job_policies":[{"operation":"duplicate"},{"operation":"duplicate","max_attempts":2}]}));
    assert!(super::super::triggers::build_job_policies(&config.job_policies).is_err());
}

#[test]
fn job_policy_required_identity_and_strict_null_checks_are_preserved() {
    for extra in [
        json!({"job_policies":[{"max_attempts":2}]}),
        json!({"job_policies":[{"operation":"notify","max_attempts":null}]}),
        json!({"job_policies":[{"operation":"notify","retry_uncaught_errors":null}]}),
        json!({"job_policies":[{"operation":"notify","retries":3}]}),
        json!({"job_policies":null}),
    ] {
        assert!(super::super::parse_configuration(&document(extra).to_string()).is_err());
    }
    let (config, _) = resolved(json!({"job_policies":[{"operation":"notify","max_attempts":0}]}));
    let policies = super::super::triggers::build_job_policies(&config.job_policies).unwrap();
    assert!(spike_v6_transport::triggers::validate_job_policies(&policies, &json!({"operations":{"notify":{"kind":"job"}}})).is_err());
}

#[tokio::test]
async fn preflight_includes_provenance_only_for_successfully_loaded_config() {
    struct Temp(std::path::PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir = Temp(std::env::temp_dir().join(format!("aip-effective-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir(&dir.0).unwrap();
    let definition = dir.0.join("app.aip");
    let path = dir.0.join("service.json");
    std::fs::write(&definition, "actor principal\nresource Item { fields { id: Id; name: Text } rows read when true }\n").unwrap();
    let mut raw = document(json!({"rate_limit":{"limit":1200},"limits":{"workers":6}}));
    raw["auth"]["jwks"]["path"] = json!("private-path-marker.json");
    std::fs::write(&path, raw.to_string()).unwrap();
    let request = |config| super::super::preflight::Request { file: definition.clone(), config, adapter: None, live: false };
    let report = super::super::preflight::run(request(Some(path.clone()))).await.unwrap_or_else(|error| error);
    assert_eq!(report["schema"], "aip-preflight/1");
    assert_eq!(report["target"]["configChecked"], true, "{report}");
    assert_eq!(report["effectiveConfig"]["defaultsContract"]["schema"], "aip-service-defaults/1");
    assert_eq!(report["effectiveConfig"]["defaultsContract"]["status"], "compatible");
    assert_eq!(report["effectiveConfig"]["fields"]["rate_limit.limit"], json!({"value":1200,"source":"explicit"}));
    assert_eq!(report["effectiveConfig"]["fields"]["limits.workers"]["value"], 6);
    assert!(!report["effectiveConfig"].to_string().contains("private-path-marker"));
    let report = super::super::preflight::run(request(None)).await.unwrap_or_else(|error| error);
    assert!(report.get("effectiveConfig").is_none());
    std::fs::write(&path, raw.to_string().replacen('{', r#"{"rate_limit":{"limit":0},"#, 1)).unwrap();
    let report = super::super::preflight::run(request(Some(path))).await.unwrap_or_else(|error| error);
    assert_eq!(report["target"]["configChecked"], false);
    assert!(report.get("effectiveConfig").is_none());
}

#[test]
fn grouped_policy_projection_is_redacted_and_matches_expanded_policy() {
    let (config, effective) = resolved(json!({"job_policies":[{"operations":["private_first","private_second"],"max_attempts":4}]}));
    let expanded = super::super::triggers::build_job_policies(&config.job_policies).unwrap();
    assert_eq!(expanded.len(), 2);
    assert_eq!(expanded["private_first"], expanded["private_second"]);
    let entry = &effective["jobPolicy"]["overrides"][0];
    assert_eq!(entry["targetCount"], 2);
    assert_eq!(entry["max_attempts"], json!({"value":4,"source":"explicit"}));
    assert_eq!(entry["retry_uncaught_errors"], json!({"value":false,"source":"default"}));
    assert!(!effective.to_string().contains("private_first"));
    assert!(!effective.to_string().contains("private_second"));
}

#[test]
fn auth_policy_provenance_preserves_defaults_without_identity_details() {
    let (_, omitted) = resolved(json!({}));
    let mut raw = document(json!({}));
    raw["auth"]["provisioning"] = json!({"enabled":true,"fixed_defaults":{"activated":false},"username_claim":"private-claim"});
    raw["credentials"] = json!({
        "resource":"PrivateAccount","secret_column":"private_hash","identifier_field":"private_email",
        "name_field":"name","role_field":"role","active_field":"disabled","default_role":"PrivateRole",
        "verify_operation":"Verify","hash_operation":"Hash","signing_key_file":"private-key-path","kid":"private-kid",
        "refresh_idle_days":2,"mail":{"integration":"private-mail","verified_field":"verified","max_attempts":3}
    });
    let original = raw.to_string();
    let config = super::super::parse_configuration(&original).unwrap();
    let actual = report(&config, &original).unwrap();
    assert_eq!(omitted["fields"]["auth.provisioning.enabled"], json!({"value":false,"source":"default"}));
    assert_eq!(actual["fields"]["auth.provisioning.enabled"], json!({"value":true,"source":"explicit"}));
    assert_eq!(actual["fields"]["auth.provisioning.require_email_verified"], json!({"value":true,"source":"default"}));
    assert_eq!(actual["fields"]["auth.provisioning.fixed_defaults.activated"], json!({"value":false,"source":"explicit"}));
    assert_eq!(actual["fields"]["credentials.refresh_idle_days"], json!({"value":2,"source":"explicit"}));
    assert_eq!(actual["fields"]["credentials.refresh_absolute_days"], json!({"value":30,"source":"default"}));
    assert_eq!(actual["fields"]["credentials.access_ttl_secs"], json!({"value":600,"source":"default"}));
    assert_eq!(actual["fields"]["credentials.mail.max_attempts"], json!({"value":3,"source":"explicit"}));
    assert_eq!(actual["fields"]["credentials.mail.code_ttl_secs"], json!({"value":300,"source":"default"}));
    for secret in
        ["private-claim", "PrivateAccount", "private_hash", "private_email", "PrivateRole", "private-key-path", "private-kid", "private-mail"]
    {
        assert!(!actual.to_string().contains(secret), "{secret}");
    }
}

#[test]
fn auth_preflight_is_static_and_does_not_require_a_key_file() {
    let (valid, _) = resolved(json!({}));
    assert!(super::super::preflight::auth_shape_problem(&valid).is_none());
    let mut invalid = valid;
    invalid.auth.audience.clear();
    assert!(super::super::preflight::auth_shape_problem(&invalid).is_some());
}
