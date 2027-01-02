use serde_json::json;
use spike_v1_fixture::{Form, load_str};

#[test]
fn job_declarations_add_managed_storage_without_changing_sync_schemas() {
    let src = r#"actor principal operation read count { input {} output { count: Int }
       allow actor != null effect none deadline 1s implementation "compute.count" }"#;
    let sync = load_str(src, Form::A).unwrap().execution;
    let job = load_str(&src.replace("operation read", "operation job"), Form::A).unwrap().execution;
    let (sync_ddl, _) = aip_migrate::creation("aip_execution_schema", &sync).unwrap();
    let (ddl, _) = aip_migrate::creation("aip_execution_schema", &job).unwrap();
    assert!(!sync_ddl.join("\n").contains("aip_jobs"));
    for table in ["aip_jobs", "aip_files", "aip_events", "aip_effects"] {
        assert!(ddl.iter().any(|sql| sql.starts_with(&format!("CREATE TABLE aip_execution_schema.{table} "))), "{table}: {}", json!(ddl));
    }
}

// From the actual pre-refactor native DDL probe (ordered JSON source SHA-256
// cd6ce11c7e39f49d06cbbeea959b894a64c36b0603807ac17ac488ae160d5ce2).
// These are storage-shape controls, not valid declarations of a message grant
// or workflow: the historical predicate is presence-only, including false.
#[test]
fn execution_owned_ddl_preserves_order_errors_and_historical_schema_bytes() {
    use sha2::{Digest, Sha256};
    use spike_v2_read::sqlgen::{create_ddl_before_shared_primary_key, create_ddl_in};

    let source = r#"actor principal operation read count { input {} output { count: Int } allow actor != null effect none deadline 1s implementation "compute.count" }"#;
    let digest = |ddl: &Vec<String>| format!("{:x}", Sha256::digest(serde_json::to_vec(ddl).unwrap()));
    for jobs in [false, true] {
        for messages in [false, true] {
            for workflows in [false, true] {
                let src = if jobs { source.replace("operation read", "operation job") } else { source.to_owned() };
                let mut facts = load_str(&src, Form::A).unwrap().execution;
                if messages {
                    facts["operations"]["count"]["access"] = json!({"messages.sample":false});
                }
                if workflows {
                    facts["operations"]["count"]["workflow"] = json!({});
                }
                let expected = match (jobs, messages, workflows) {
                    (false, _, _) => "058b6ab6526b054c0c0a6b53881aab838c04b74cd17e6cc76e316a396b0f7eac",
                    (true, false, false) => "ff29c4a57f62b342e3f6021dca1ea1874bfb180fb8546d5e0488791db0b9a208",
                    (true, false, true) => "f9320dcb948223a280580e6ad6c0db4c8b8e28b110664124369ee64ac41eba97",
                    (true, true, false) => "c46326cc0395ff72237620b65af793173bbca080d02c747b24e249d92f30c926",
                    (true, true, true) => "232c2ec45769b836397d7dbc7cbf55380755bb2d338d1c078df41aa9f7095ea9",
                };
                let current = create_ddl_in("aip_arch_schema", &facts).unwrap();
                let legacy = create_ddl_before_shared_primary_key("aip_arch_schema", &facts).unwrap();
                assert_eq!(digest(&current), expected, "current: {jobs} {messages} {workflows}");
                assert_eq!(digest(&legacy), expected, "legacy: {jobs} {messages} {workflows}");
                for name in ["ordinary", "aip_", "Upper", ""] {
                    let result = create_ddl_in(name, &facts);
                    if matches!(name, "Upper" | "") {
                        assert_eq!(result.unwrap_err(), "잘못된 schema 식별자");
                    } else if jobs {
                        assert_eq!(result.unwrap_err(), "execution schema");
                    } else {
                        assert!(result.is_ok());
                    }
                }
            }
        }
    }
}

// FLOW-02: declaring a compensation adds exactly its own table and indexes to the historical workflow schema. The statements
// that existed before (same bytes as the historical digest above) stay in the same order; a definition that does not declare
// it never gets the table.
#[test]
fn a_compensation_declaration_adds_only_the_compensation_table_to_the_workflow_schema() {
    use sha2::{Digest, Sha256};
    use spike_v2_read::sqlgen::create_ddl_in;

    let source = r#"actor principal operation job count { input {} output { count: Int } allow actor != null effect none deadline 1s implementation "compute.count" }"#;
    let digest = |ddl: &Vec<String>| format!("{:x}", Sha256::digest(serde_json::to_vec(ddl).unwrap()));
    let mut facts = load_str(source, Form::A).unwrap().execution;
    facts["operations"]["count"]["workflow"] = json!({});
    let historical = create_ddl_in("aip_arch_schema", &facts).unwrap();
    assert_eq!(digest(&historical), "f9320dcb948223a280580e6ad6c0db4c8b8e28b110664124369ee64ac41eba97");
    // A workflow with steps that use no compensation (or an explicit null) keeps the historical bytes.
    facts["operations"]["count"]["workflow"] = json!({"steps": [{"name": "a", "operation": "x", "compensate": null}]});
    assert_eq!(create_ddl_in("aip_arch_schema", &facts).unwrap(), historical);
    facts["operations"]["count"]["workflow"] = json!({"steps": [{"name": "a", "operation": "x", "compensate": {"operation": "undo", "with": {}}}]});
    let with = create_ddl_in("aip_arch_schema", &facts).unwrap();
    let (added, kept): (Vec<_>, Vec<_>) = with.iter().cloned().partition(|sql| sql.contains("aip_workflow_compensations"));
    assert_eq!(kept, historical, "every historical statement is unchanged and in its place");
    assert_eq!(added.len(), 4, "{added:?}");
    assert!(added[0].starts_with("CREATE TABLE aip_arch_schema.aip_workflow_compensations ("));
    let first = with.iter().position(|sql| sql.contains("aip_workflow_compensations")).unwrap();
    assert!(with[first - 1].starts_with("CREATE INDEX aip_workflow_steps_job_idx "), "right after the workflow tables, before the effect journal");
    // The flag means nothing without the workflow tables it references.
    let mut no_workflow = load_str(source, Form::A).unwrap().execution;
    no_workflow["operations"]["count"]["workflow"] = json!(null);
    assert!(create_ddl_in("aip_arch_schema", &no_workflow).unwrap().iter().all(|sql| !sql.contains("compensations")));
}
