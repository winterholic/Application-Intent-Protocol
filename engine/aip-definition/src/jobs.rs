//! Questions about the durable jobs a definition's facts declare. Every runtime asked these on its own (the PostgreSQL server, the MySQL
//! adapter, the generated schema, the trigger and message checks, the pre-flight), so a change to how a job holds a capability had to
//! be found in a dozen places. The checker writes a job's `access` as `{ "<domain>.<name>": true }`, one entry per capability, which
//! is what these read.
use serde_json::Value;

fn jobs(facts: &Value) -> impl Iterator<Item = &Value> {
    facts["operations"].as_object().into_iter().flatten().map(|(_, operation)| operation).filter(|operation| operation["kind"] == "job")
}

/// The definition declares at least one durable job, so job storage and the job routes are part of the deployment.
pub fn declares_jobs(facts: &Value) -> bool {
    jobs(facts).next().is_some()
}

/// Some job holds exactly this capability (`files.uploads`, `messages.orders`, `events.audit`, `http.billing`).
pub fn job_holds(facts: &Value, capability: &str) -> bool {
    jobs(facts).any(|job| job["access"][capability] == true)
}

/// Some job holds a capability of this domain (`prefix` is `files.`, `events.`, `messages.`), whichever name it is.
pub fn job_holds_domain(facts: &Value, prefix: &str) -> bool {
    jobs(facts).any(|job| job["access"].as_object().is_some_and(|access| access.iter().any(|(name, held)| name.starts_with(prefix) && *held == true)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_job_can_hold_a_capability() {
        let facts = json!({"operations": {
            "read": {"kind": "read", "access": {"files.a": true, "messages.q": true}},
            "send": {"kind": "job", "access": {"messages.orders": true, "files.uploads": true}},
            "idle": {"kind": "job", "access": {}},
        }});
        assert!(declares_jobs(&facts));
        assert!(job_holds(&facts, "messages.orders") && job_holds(&facts, "files.uploads"));
        assert!(!job_holds(&facts, "files.a"), "a read operation's grant is not a job's");
        assert!(!job_holds(&facts, "messages.missing"));
        assert!(job_holds_domain(&facts, "messages.") && job_holds_domain(&facts, "files."));
        assert!(!job_holds_domain(&facts, "events."));
        assert!(!job_holds_domain(&json!({"operations": {"send": {"kind": "job", "access": {"events.x": false}}}}), "events."));
        for none in [json!({}), json!({"operations": null}), json!({"operations": []}), json!({"operations": {"r": {"kind": "read"}}})] {
            assert!(!declares_jobs(&none) && !job_holds(&none, "files.a") && !job_holds_domain(&none, "files."), "{none}");
        }
    }
}
