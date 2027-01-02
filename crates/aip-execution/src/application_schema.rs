//! Application-schema durable storage owned by the execution engine.
//! The definition layer supplies existing storage-shape flags (not authority),
//! and migration uses the same table ownership registry. Runtime infrastructure
//! tables remain separate; this is only the previously managed application DDL.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Features {
    pub jobs: bool,
    pub messages: bool,
    pub workflows: bool,
    /// FLOW-02: some workflow step declares a compensation. Only then does the deployment get the compensation table; it
    /// takes effect only together with `workflows`, whose tables it references.
    pub compensation: bool,
}

const EFFECTS_TABLE: &str = "aip_effects";
const APPLICATION_TABLES: &[&str] = &[
    crate::jobs::TABLE,
    crate::files::TABLE,
    crate::events::EVENTS,
    crate::events::STREAMS,
    crate::events::KEYS,
    EFFECTS_TABLE,
    crate::messages::TABLE,
    crate::workflow::WORKFLOWS_TABLE,
    crate::workflow::STEPS_TABLE,
    crate::workflow::SIGNALS_TABLE,
    crate::workflow_compensate::TABLE,
];

/// Classify only the existing application-schema durable tables. In particular,
/// this does not authorize alteration of infrastructure or arbitrary tables.
pub fn is_managed_table(name: &str) -> bool {
    APPLICATION_TABLES.contains(&name)
}

/// Ordered fresh-schema statements. Preserve the existing errors and exact
/// creation order: jobs, files, events, optional messages, optional workflows,
/// then optional compensation (only with workflows), then the effect journal. The job gate dominates the other flags.
pub fn ddl(namespace: &str, features: Features) -> Result<Vec<String>, &'static str> {
    if !features.jobs {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let jobs = crate::ddl(namespace).map_err(|_| "execution schema")?;
    let files = crate::files::Store::new(namespace).map_err(|_| "file schema")?.ddl();
    let events = crate::events::Store::new(namespace).map_err(|_| "event schema")?.ddl();
    for sql in [jobs, files, events] {
        out.extend(sql.split(';').map(str::trim).filter(|s| !s.is_empty()).map(|s| s.replace("CREATE TABLE IF NOT EXISTS ", "CREATE TABLE ")));
    }
    if features.messages {
        let messages = crate::messages::ddl(namespace).map_err(|_| "message schema")?;
        out.extend(messages.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned));
    }
    if features.workflows {
        let workflows = crate::workflow::ddl(namespace).map_err(|_| "workflow schema")?;
        out.extend(workflows.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned));
        if features.compensation {
            let compensation = crate::workflow_compensate::ddl(namespace).map_err(|_| "compensation schema")?;
            out.extend(compensation.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned));
        }
    }
    out.push(format!("CREATE TABLE {namespace}.{EFFECTS_TABLE} (run_id uuid NOT NULL REFERENCES {namespace}.{jobs_table}(id), effect_key text NOT NULL, request_digest text NOT NULL, state text NOT NULL CHECK(state IN ('PENDING','SUCCEEDED','UNKNOWN','FAILED')), result jsonb, PRIMARY KEY(run_id,effect_key))", jobs_table = crate::jobs::TABLE));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn registry_matches_actual_durable_table_statements() {
        let mut union = BTreeSet::new();
        for jobs in [false, true] {
            for messages in [false, true] {
                for workflows in [false, true] {
                    for compensation in [false, true] {
                        let features = Features { jobs, messages, workflows, compensation };
                        let statements = ddl("aip_schema_test", features).unwrap();
                        let names: Vec<_> = statements
                            .iter()
                            .filter_map(|sql| {
                                sql.strip_prefix("CREATE TABLE aip_schema_test.").and_then(|tail| tail.split_once(" (").map(|(name, _)| name))
                            })
                            .collect();
                        if !jobs {
                            assert!(statements.is_empty());
                            continue;
                        }
                        assert_eq!(names.len(), 6 + usize::from(messages) + usize::from(workflows) * 3 + usize::from(workflows && compensation));
                        assert_eq!(names.first().copied(), Some(crate::jobs::TABLE));
                        assert_eq!(names.last().copied(), Some(EFFECTS_TABLE));
                        assert!(names.iter().all(|name| is_managed_table(name)));
                        union.extend(names.into_iter().map(str::to_owned));
                    }
                }
            }
        }
        assert_eq!(union, APPLICATION_TABLES.iter().map(|name| name.to_string()).collect::<BTreeSet<_>>());
        for non_owner in ["", "aip_outbox", "aip_file_scans", "aip_auth_sessions", "aip_effect_settlements", "user_table"] {
            assert!(!is_managed_table(non_owner));
        }
    }

    /// A deployment that does not declare compensation keeps exactly the statements it had before the feature existed: the
    /// flag adds the compensation statements right after the workflow tables, only with workflows, and changes nothing else.
    #[test]
    fn the_compensation_flag_adds_only_its_own_statements_and_only_with_workflows() {
        for messages in [false, true] {
            for workflows in [false, true] {
                let base = ddl("aip_schema_test", Features { jobs: true, messages, workflows, compensation: false }).unwrap();
                let flagged = ddl("aip_schema_test", Features { jobs: true, messages, workflows, compensation: true }).unwrap();
                assert!(base.iter().all(|sql| !sql.contains("aip_workflow_compensations")), "no compensation object without the flag");
                if !workflows {
                    assert_eq!(base, flagged, "the flag alone (no workflows) changes nothing");
                    continue;
                }
                let at = base.iter().position(|sql| sql.starts_with("CREATE INDEX aip_workflow_steps_job_idx ")).unwrap() + 1;
                let extra = crate::workflow_compensate::ddl("aip_schema_test").unwrap();
                let extra: Vec<String> = extra.split(';').map(|sql| sql.trim().to_owned()).collect();
                let mut expected = base.clone();
                expected.splice(at..at, extra);
                assert_eq!(flagged, expected);
            }
        }
        let jobs_off = ddl("aip_schema_test", Features { jobs: false, messages: true, workflows: true, compensation: true }).unwrap();
        assert!(jobs_off.is_empty(), "the job gate still dominates");
    }
}
