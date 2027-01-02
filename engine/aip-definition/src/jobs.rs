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

/// The historical application DDL and migration classifier use the presence of
/// a message access key as a storage-shape marker, even for non-job or false
/// entries. This is deliberately not a runtime capability/authorization check.
pub fn declares_message_storage(facts: &Value) -> bool {
    facts["operations"].as_object().is_some_and(|operations| {
        operations
            .values()
            .any(|operation| operation["access"].as_object().is_some_and(|access| access.keys().any(|name| name.starts_with("messages."))))
    })
}

/// The existing storage shape treats any non-null workflow facts as a marker.
/// Whether the durable schema is emitted still depends on declares_jobs.
pub fn declares_workflow_storage(facts: &Value) -> bool {
    facts["operations"]
        .as_object()
        .is_some_and(|operations| operations.values().any(|operation| operation.get("workflow").is_some_and(|w| !w.is_null())))
}

/// FLOW-02: some workflow step declares a compensation (`operations.*.workflow.steps[*].compensate`). Only then does the
/// deployment get the compensation table; every other definition keeps its previous storage shape.
pub fn declares_compensation_storage(facts: &Value) -> bool {
    facts["operations"].as_object().is_some_and(|operations| {
        operations.values().any(|operation| {
            operation["workflow"]["steps"]
                .as_array()
                .is_some_and(|steps| steps.iter().any(|step| step.get("compensate").is_some_and(|c| !c.is_null())))
        })
    })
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
    fn storage_shape_is_not_a_capability_grant() {
        let message = json!({"operations": {"sync": {"kind": "read", "access": {"messages.queue": false}}}});
        assert!(declares_message_storage(&message));
        assert!(!declares_jobs(&message) && !job_holds_domain(&message, "messages."));
        assert!(!declares_workflow_storage(&message));
        let workflow = json!({"operations": {"shape": {"kind": "job", "workflow": {}}}});
        assert!(declares_workflow_storage(&workflow));
        assert!(!declares_message_storage(&workflow));
        assert!(!declares_workflow_storage(&json!({"operations": {"shape": {"workflow": null}}})));
    }

    #[test]
    fn compensation_storage_is_declared_only_by_a_step_that_uses_it() {
        let step = |extra: Value| json!({"operations": {"place": {"kind": "job", "workflow": {"steps": [{"name": "a", "operation": "x"}, extra]}}}});
        assert!(declares_compensation_storage(&step(json!({"name": "b", "operation": "y", "compensate": {"operation": "undo", "with": {}}}))));
        assert!(!declares_compensation_storage(&step(json!({"name": "b", "operation": "y"}))));
        assert!(!declares_compensation_storage(&step(json!({"name": "b", "operation": "y", "compensate": null}))));
        assert!(!declares_compensation_storage(&json!({"operations": {"place": {"kind": "job", "workflow": null}}})));
        assert!(!declares_compensation_storage(&json!({"operations": {"place": {"kind": "job"}}})));
        assert!(!declares_compensation_storage(&json!({})));
    }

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
