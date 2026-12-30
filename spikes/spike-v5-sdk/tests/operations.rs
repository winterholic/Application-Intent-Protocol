use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::{contract_fingerprint_with_all_extensions, contract_module_with_all_extensions};

#[test]
fn operation_contracts_are_typed_discoverable_and_exclude_private_policy_and_implementation() {
    let facts = load_str(include_str!("../../spike-v6-transport/tests/fixtures/operations.aip"), Form::A).unwrap().execution;
    for wire in [IdWire::SafeNumber, IdWire::DecimalString] {
        let generated = contract_module_with_all_extensions(&facts, "@aip/client", wire);
        assert!(generated.contains("export interface OperationContract"), "{generated}");
        assert!(generated.contains("operationDescriptors"));
        assert!(generated.contains("operations: operationDescriptors"));
        assert!(!generated.contains("compute.length"));
        assert!(!generated.contains("actor"));
        assert!(generated.contains("deadlineMs"));
        let mut changed = facts.clone();
        changed["operations"]["length"]["output"][0][1] = serde_json::json!("Text");
        assert_ne!(contract_fingerprint_with_all_extensions(&facts, wire), contract_fingerprint_with_all_extensions(&changed, wire));
        changed = facts.clone();
        changed["operations"]["length"]["implementation"] = serde_json::json!("internal.different");
        assert_eq!(contract_fingerprint_with_all_extensions(&facts, wire), contract_fingerprint_with_all_extensions(&changed, wire));
    }
}

/// The values a client sees in `JobRun.state`. They are fixed here on purpose: the server's compiled `STATES` arrays are pinned to this
/// same list by unit tests in `crates/aip-execution/src/jobs.rs` and `crates/aip-migrate/src/mysql_jobs.rs`, so the generated Python
/// type, this list and both servers cannot drift apart without one of those tests failing. Nothing here parses Rust source text.
const WIRE_JOB_STATES: [&str; 6] = ["QUEUED", "RUNNING", "CANCEL_REQUESTED", "SUCCEEDED", "FAILED", "CANCELLED"];

#[test]
fn python_job_states_match_the_fixed_wire_values() {
    let facts = load_str(include_str!("../../spike-v6-transport/tests/fixtures/operations.aip"), Form::A).unwrap().execution;
    let python_code = spike_v5_sdk::contract_module_python(&facts, IdWire::DecimalString);
    // The state type is defined once, in the SDK runtime; the generated module re-exports it, so a binding never carries its own copy.
    assert!(python_code.contains("JobState as JobState"), "generated Python must re-export JobState:\n{python_code}");
    assert!(!python_code.contains("JobState = Literal["), "the generated module must not redefine JobState");
    let runtime = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../product/python/aip_sdk/__init__.py")).unwrap();

    let declaration = runtime.lines().find(|line| line.starts_with("JobState = Literal[")).expect("the Python SDK must declare JobState");
    let members = declaration.strip_prefix("JobState = Literal[").and_then(|rest| rest.strip_suffix(']')).expect("JobState is a Literal[...]");
    let generated: Vec<&str> = members.split(", ").map(|member| member.trim_matches('"')).collect();

    let generated_set: std::collections::BTreeSet<&str> = generated.iter().copied().collect();
    assert_eq!(generated_set.len(), generated.len(), "JobState must not repeat a state: {declaration}");
    assert_eq!(generated_set, WIRE_JOB_STATES.into_iter().collect(), "generated Python JobState differs from the wire states: {declaration}");
    assert_eq!(generated, WIRE_JOB_STATES, "state order is part of the generated text");
    // The server stores a queued job as the plain string QUEUED; a constant name must never reach the wire.
    assert!(generated.contains(&"QUEUED") && generated.iter().all(|state| !state.starts_with("JOB_STATE_")), "{declaration}");
}

#[test]
fn python_codegen_handles_principal_id_and_generates_principal_id_newtype() {
    let facts = load_str(include_str!("../../spike-v6-transport/tests/fixtures/operations.aip"), Form::A).unwrap().execution;
    let code = spike_v5_sdk::contract_module_python(&facts, IdWire::DecimalString);
    assert!(code.contains("principalId = NewType(\"principalId\", str)"), "Must define principalId NewType:\n{code}");
    assert!(code.contains("\"owner\": principalId"), "LengthOperationInput must reference principalId:\n{code}");
}

#[test]
#[should_panic(expected = "unsupported or unknown type")]
fn python_codegen_panics_on_unknown_type() {
    let mut facts = load_str(include_str!("../../spike-v6-transport/tests/fixtures/operations.aip"), Form::A).unwrap().execution;
    facts["operations"]["length"]["input"][0][1] = serde_json::json!("UnknownCustomType");
    let _ = spike_v5_sdk::contract_module_python(&facts, IdWire::DecimalString);
}

#[test]
#[should_panic(expected = "unsupported or unknown resource reference")]
fn python_codegen_panics_on_unknown_resource_ref() {
    let mut facts = load_str(include_str!("../../spike-v6-transport/tests/fixtures/operations.aip"), Form::A).unwrap().execution;
    facts["operations"]["length"]["input"][0][1] = serde_json::json!("Id<NonExistentResource>");
    let _ = spike_v5_sdk::contract_module_python(&facts, IdWire::DecimalString);
}

#[test]
fn operation_bindings_preserve_uuid_identity_metadata_in_both_scopes() {
    // The operation fixture uses actor principal and has no resources by
    // design. Add an independent resource before exercising mixed facts.
    let source = format!("{}\nresource Widget {{ fields {{ id: Id }} }}\n", include_str!("../../spike-v6-transport/tests/fixtures/operations.aip"));
    let mut facts = load_str(&source, Form::A).unwrap().execution;
    let resource = "Widget";
    facts["resources"][resource]["idKind"] = serde_json::json!("uuid");
    for wire in [IdWire::SafeNumber, IdWire::DecimalString] {
        for module in [
            spike_v5_sdk::contract_module_with_extensions(&facts, "@aip/client", wire),
            contract_module_with_all_extensions(&facts, "@aip/client", wire),
        ] {
            assert!(module.contains("operations: operationDescriptors"));
            assert!(module.contains(&format!("\"{resource}\":\"uuid\"")));
            assert_eq!(module.matches("identityKinds:").count(), 1);
        }
    }
}

#[test]
fn python_operation_helpers_distinguish_nullable_inputs_and_durable_submission() {
    let source = format!(
        "{}\noperation job deferred {{ input {{ text: Text? }} output {{ length: Int }} allow actor != null effect none deadline 2s implementation \"compute.length\" }}",
        include_str!("../../spike-v6-transport/tests/fixtures/operations.aip")
    );
    let facts = load_str(&source, Form::A).unwrap().execution;
    for wire in [IdWire::Legacy, IdWire::DecimalString, IdWire::SafeNumber] {
        let generated = spike_v5_sdk::contract_module_python(&facts, wire);
        assert!(generated.contains("\"optional\": Optional[int],"));
        assert!(!generated.contains("\"optional\": NotRequired[Optional[int]]"));
        assert!(generated.contains("\"text\": Optional[str],"));
        assert!(generated.contains("def call_length(client: Client, input: LengthOperationInput) -> LengthOperationOutput:"));
        assert!(generated.contains("def enqueue_deferred(client: Client, input: DeferredOperationInput, *, key: str, delay_ms: int = 0) -> JobRun:"));
        assert!(generated.contains("client.jobs.enqueue(\"deferred\", _generated_input_object(input), key=key, delay_ms=delay_ms)"));
        assert!(!generated.contains("def call_deferred("));
        assert!(generated.contains(&contract_fingerprint_with_all_extensions(&facts, wire)));
    }
}
