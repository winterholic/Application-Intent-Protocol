# Isolate historical workflow planner from normal product builds (2026-12-29)

Base promoted stage `89520d468c01b8603867816381c3586fbd18c47e`. The managed workflow runtime is `aip-execution/src/workflow.rs`. The separate `workflow_plan.rs` explicitly describes an internal candidate planner with no persistence, authorization, execution, or public DSL. It was available in normal product library builds despite no normal product callsites.

Exact active-source audit at `db5af701e654a852e3122849e65e2d4093afd4a7`, tree `652eec1d856a6abb338803bc75d302c2794a09cd`: 1,091 formal Rust/manifests, product/docs/spec, scripts/CI and relevant workflow-history documents scanned (325 local files matched byte-exact Git blob SHA, 766 exact Git source reads, zero failures). The only code references were the library declaration and the active native integration test `crates/aip-execution/tests/jobs.rs` (`observed_job_chain_reconstruction_blocks_failed_or_cancelled_dependencies_and_reuses_step_keys`). Existing historical receipts identify it as a candidate, not runtime. All 22 crate manifests inspected: direct execution dependents migrate/read/service/transport/write; none imports the planner. Base-to-current compare is five disjoint SDK/evidence paths, none refers to this module. No current public SDK/product specification reference found in the scanned scope. External source consumers are unknown, not asserted absent.

## Boundary and compatibility

Normal `aip-execution` (unpublished crate) no longer compiles this candidate planner. Internal Rust consumers that deliberately use the experimental hidden module must opt in: dependency feature `experimental-workflow-plan`; existing `aip_execution::workflow_plan` module path and API remain when enabled. The self dev-dependency enables that feature for existing test builds, using the established workspace pattern. The native jobs test and all 11 planner inline tests are unchanged. The candidate planner is not the managed runtime and its results do not count as managed workflow acceptance. No public DSL, SDK, wire, runtime or mandatory verification changes, no release status change.

## Verification status

Implementation candidate only at this checkpoint. Actual normal feature graph and absence of experimental export, opt-in/test compile, inline planner suite and jobs integration test compile must be executed. Preserve the historical native jobs test gate. No live DB result unless actually run on an isolated fixture. Do not promote ARCH-02/05 or JOB completeness from this isolation alone.
