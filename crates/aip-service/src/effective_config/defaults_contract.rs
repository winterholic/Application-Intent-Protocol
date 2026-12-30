//! Frozen 1.0 operational-default reference. This is a comparison contract,
//! not a second source of runtime defaults or an authorization-policy version.
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

const ID: &str = "aip-service-defaults/1";
const REFERENCE: &str = include_str!("service-defaults-v1.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    schema: String,
    profiles: Vec<Profile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    id: String,
    config: Map<String, Value>,
    expected: BTreeMap<String, Value>,
    absent: Vec<String>,
}

fn evaluate(profile: &Profile) -> Result<Value, Value> {
    // Fixed synthetic input; never consult the user's configuration, environment,
    // database, credentials or provider. Compare the same typed projection.
    let mut document = json!({
        "schema":"aip_default_reference",
        "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}
    });
    document.as_object_mut().expect("fixed object").extend(profile.config.clone());
    let original = document.to_string();
    let config = crate::parse_configuration(&original)?;
    super::report(&config, &original)
}

fn compare(reference: &Reference, evaluate: impl Fn(&Profile) -> Result<Value, Value>) -> Value {
    if reference.schema != ID || reference.profiles.is_empty() {
        return json!({"schema":ID,"status":"unavailable","reason":"invalid-reference"});
    }
    let mut differences = Vec::new();
    for profile in &reference.profiles {
        let Ok(actual) = evaluate(profile) else {
            differences.push(json!({"profile":profile.id,"reason":"reference-rejected"}));
            continue;
        };
        for (path, expected) in &profile.expected {
            if actual.pointer(path) != Some(expected) {
                differences.push(json!({"profile":profile.id,"path":path,"reason":"value-changed"}));
            }
        }
        for path in &profile.absent {
            if actual.pointer(path).is_some() {
                differences.push(json!({"profile":profile.id,"path":path,"reason":"unexpected-value"}));
            }
        }
    }
    // Only reference-owned names and static reasons leave the comparison.
    // Never print arbitrary actual values or parser diagnostics.
    json!({
        "schema": ID,
        "status": if differences.is_empty() { "compatible" } else { "drift" },
        "profilesChecked": reference.profiles.len(),
        "differences": differences,
    })
}

pub(super) fn report() -> Value {
    match serde_json::from_str::<Reference>(REFERENCE) {
        Ok(reference) => compare(&reference, evaluate),
        Err(_) => json!({"schema":ID,"status":"unavailable","reason":"invalid-reference"}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_default_contract_matches_the_product() {
        let report = report();
        assert_eq!(report["status"], "compatible", "{report}");
        assert_eq!(report["profilesChecked"], 4);
        assert_eq!(report["differences"], json!([]));
    }

    #[test]
    fn drift_is_reported_by_fixed_path_without_echoing_actual_values() {
        let reference: Reference = serde_json::from_str(REFERENCE).unwrap();
        let result = compare(&reference, |profile| {
            let mut actual = evaluate(profile)?;
            if profile.id == "omitted" {
                actual["fields"]["rate_limit.limit"]["value"] = json!("PRIVATE_ACTUAL");
            }
            if profile.id == "explicit-null" {
                actual["fields"]["rate_limit.limit"] = json!({"value":600});
            }
            Ok(actual)
        });
        assert_eq!(result["status"], "drift");
        assert_eq!(result["differences"].as_array().unwrap().len(), 2);
        assert!(result.to_string().contains("/fields/rate_limit.limit/value"));
        assert!(!result.to_string().contains("PRIVATE_ACTUAL"));
    }

    #[test]
    fn rejected_reference_and_invalid_version_do_not_claim_compatibility() {
        let mut reference: Reference = serde_json::from_str(REFERENCE).unwrap();
        let result = compare(&reference, |_| Err(json!({"secret":"PRIVATE_ACTUAL"})));
        assert_eq!(result["status"], "drift");
        assert_eq!(result["differences"].as_array().unwrap().len(), 4);
        assert!(!result.to_string().contains("PRIVATE_ACTUAL"));
        reference.schema = "future".into();
        assert_eq!(compare(&reference, evaluate)["status"], "unavailable");
    }

    #[test]
    fn explicitly_pinned_defaults_match_omission_in_the_runtime() {
        let reference: Reference = serde_json::from_str(REFERENCE).unwrap();
        let omitted = evaluate(&reference.profiles[0]).unwrap();
        let pinned = Profile {
            id: "explicit-pinned".into(),
            config: json!({
                "db_pool":{"max_size":16,"acquire_timeout_ms":2000,"idle_timeout_ms":60000},
                "limits":{"connections":64,"workers":4,"jobs":2,"job_calls":64,"write_calls":20,"jobs_retained":10000,
                    "uploads":4,"per_principal_realtime":4,"per_principal_workers":2,"per_principal_uploads":2,"shutdown_grace_ms":15000},
                "realtime":{"enabled":true,"max_connections":32,"max_lifetime_ms":900000,"heartbeat_ms":15000,"poll_ms":250,"query_poll_ms":5000},
                "messaging":{"enabled":false,"client_publish":false,"client_consume":false},
                "retention":{"outbox_dispatched_days":30,"outbox_unhandled_days":null,"events_days":null},
                "rate_limit":{"limit":600,"window_ms":60000},"socketio":null,"job_pools":null,
                "wire":"decimal","object_transfer_lifetime_ms":900000,"developer_diagnostics":false
            }).as_object().unwrap().clone(),
            expected: BTreeMap::new(),
            absent: vec![],
        };
        let explicit = evaluate(&pinned).unwrap();
        for (key, value) in omitted["fields"].as_object().unwrap() {
            assert_eq!(explicit["fields"][key]["value"], value["value"], "{key}");
        }
        assert_eq!(explicit["derived"], omitted["derived"]);
        assert_eq!(explicit["jobPolicy"]["default"], omitted["jobPolicy"]["default"]);
    }
}
