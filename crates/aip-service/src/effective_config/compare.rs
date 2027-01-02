//! Compare the existing safe static projection, not arbitrary configuration
//! values. Input documents go through the exact bounded typed config loader.
//! Hidden values are neither emitted nor compared (including their hashes).
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

type Entries = BTreeMap<String, Value>;

fn pointer(parent: &str, key: &str) -> String {
    format!("{parent}/{}", key.replace('~', "~0").replace('/', "~1"))
}

fn projection_failure() -> Value {
    super::super::error("CONFIG_DIFF_PROJECTION", "Unexpected static effective configuration projection")
}

// A report entry is already a redacted typed value plus a fixed provenance
// label. Do not recursively compare its inner JSON or raw Config.
fn safe_value(value: &Value, path: &str) -> bool {
    value.is_null()
        || value.is_number()
        || value.is_boolean()
        || value.as_str().is_some_and(|s| matches!(s, "decimal" | "safe" | "local" | "s3" | "gcs_hmac" | "explicit-pools" | "all-queues"))
        || (path.starts_with("/jobPolicy/overrides/") && path.ends_with("/backoff/jitter") && value.as_str().is_some_and(|s| matches!(s, "none" | "full")))
}

fn collect(value: &Value, path: &str, out: &mut Entries) -> Result<(), Value> {
    match value {
        Value::Object(map) if map.contains_key("source") => {
            if map.len() != if map.contains_key("value") { 2 } else { 1 }
                || !map["source"].as_str().is_some_and(|s| matches!(s, "default" | "explicit" | "explicit-null" | "derived"))
                || map.get("value").is_some_and(|v| !safe_value(v, path))
            {
                return Err(projection_failure());
            }
            out.insert(path.to_owned(), value.clone());
        }
        Value::Object(map) => {
            for (key, child) in map {
                // The existing workload report has fixed metadata; array
                // positions are positional, never identified by hidden names.
                if matches!(key.as_str(), "schema" | "scope" | "readinessChecked" | "index") {
                    continue;
                }
                if key == "targetCount" {
                    if child.as_u64().is_none() {
                        return Err(projection_failure());
                    }
                    out.insert(pointer(path, key), json!({"value":child,"source":"derived"}));
                } else {
                    collect(child, &pointer(path, key), out)?;
                }
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                collect(item, &pointer(path, &index.to_string()), out)?;
            }
        }
        _ => return Err(projection_failure()),
    }
    Ok(())
}

fn entries(report: &Value) -> Result<Entries, Value> {
    if report["schema"] != "aip-effective-config/1" || report["scope"] != "static-config-only" {
        return Err(projection_failure());
    }
    let mut output = Entries::new();
    for section in ["fields", "sections", "derived", "jobPolicy", "workloadBudgets"] {
        if let Some(value) = report.get(section) {
            collect(value, &pointer("", section), &mut output)?;
        }
    }
    Ok(output)
}

fn side(entry: Option<&Value>) -> Value {
    match entry {
        Some(entry) => json!({"present":true,"entry":entry}),
        None => json!({"present":false}),
    }
}

fn compare(before: &Value, after: &Value) -> Result<Value, Value> {
    let before = entries(before)?;
    let after = entries(after)?;
    let paths: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let mut changes = Vec::new();
    for path in paths {
        let old = before.get(path);
        let new = after.get(path);
        if old == new {
            continue;
        }
        let kind = match (old, new) {
            (None, Some(_)) => "added",
            (Some(_), None) => "removed",
            (Some(old), Some(new)) => match (old.get("value") != new.get("value"), old.get("source") != new.get("source")) {
                (true, true) => "value-and-source-changed",
                (true, false) => "value-changed",
                (false, true) => "source-changed",
                (false, false) => return Err(projection_failure()),
            },
            (None, None) => return Err(projection_failure()),
        };
        changes.push(json!({"path":path,"kind":kind,"before":side(old),"after":side(new)}));
    }
    Ok(json!({
        "schema":"aip-effective-config-diff/1",
        "scope":"static-redacted-projection-only",
        "projectionEqual":changes.is_empty(),
        "arrayIdentity":"ordinal-only",
        "unprojectedSettingsCompared":false,
        "readinessChecked":false,
        "deploymentAuthorized":false,
        "changes":changes
    }))
}

pub(crate) fn diff(before: &Path, after: &Path) -> Result<Value, Value> {
    // The loader can return detailed diagnostics useful to preflight. This
    // command deliberately hides their messages, paths and underlying values.
    let (_, before) = super::load(before).map_err(|_| super::super::error("CONFIG_DIFF_BEFORE", "Before configuration rejected"))?;
    let (_, after) = super::load(after).map_err(|_| super::super::error("CONFIG_DIFF_AFTER", "After configuration rejected"))?;
    compare(&before, &after)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_job_backoff_diff_preserves_typed_values_and_never_reports_targets() {
        let report = |backoff: Value| {
            let original = json!({"schema":"aip_defaults_test","auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
                "job_policies":[{"operation":"private_job","backoff":backoff}]}).to_string();
            let config = crate::parse_configuration(&original).unwrap();
            super::super::report(&config,&original).unwrap()
        };
        let old=report(json!({}));
        let new=report(json!({"initial_ms":200,"jitter":"full"}));
        let diff=compare(&old,&new).unwrap();
        let serialized=diff.to_string();
        assert!(serialized.contains("/jobPolicy/overrides/0/backoff/initial_ms"));
        assert!(serialized.contains("/jobPolicy/overrides/0/backoff/jitter"));
        assert!(!serialized.contains("private_job"));
        assert!(compare(&old,&old).is_ok());
        let invalid=json!({"schema":"aip-effective-config/1","scope":"static-config-only","fields":{"unexpected":{"value":"full","source":"explicit"}}});
        assert_eq!(compare(&invalid,&invalid).unwrap_err()["code"],"CONFIG_DIFF_PROJECTION");
    }

    #[test]
    fn unexpected_unredacted_value_refused() {
        let example = json!({"schema":"aip-effective-config/1","scope":"static-config-only","fields":{"unexpected":{"value":"UNRECOGNIZED_SECRET","source":"explicit"}}});
        let err = compare(&example, &example).unwrap_err();
        assert_eq!(err["code"], "CONFIG_DIFF_PROJECTION");
        assert!(!err.to_string().contains("UNRECOGNIZED_SECRET"));
    }
}
