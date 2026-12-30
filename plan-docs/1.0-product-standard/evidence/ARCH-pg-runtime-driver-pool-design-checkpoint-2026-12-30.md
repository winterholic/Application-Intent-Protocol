# AIP ARCH actionable design checkpoint: runtime PG driver/pool responsibility

Status: DESIGN ONLY; no implementation claim or acceptance promotion. Current reviewed source sequence: principal owner b05a81c; PG pool telemetry candidate e455977. Preserve the existing release gates.

## Observed dependency map

- aip-auth imports transport Authenticator/Session, Pool/PooledConnection and reexported principal/error contract. It also calls read-owned PostgreSQL connection functions and read-owned identity/naming facilities. Authenticated provider verification is separate.
- The principal/error values have been moved byte-exact to execution and transport reexports preserve source imports. Session and experimental historical Keyring remain together, due to a private construction boundary. Do not expose a new unchecked constructor or alter established behavior as a side effect.
- Transport pool originally imported general HTTP metric counters; the telemetry package assigns the exact fixed-cardinality pool metrics to execution. Pool still uses the exact request budget task-local, fixed server connect deadline, tenancy connection setup and read-owned driver.
- TenantContext already has one lower writer-owned task-local source; transport tenancy applies session preparation to every leased connection. Do not duplicate or shadow this context.
- Read engine owns PostgreSQL TLS policy, process-wide additive CA singleton, public connect functions, driver lifecycle and OwnedConnection. Multiple auth/service/migrate/transport consumers rely on this exact owner. Existing aip-pg crate is a compiler/planning owner, not the runtime driver.

## Implementation sequence when resources support actual native proof

1. Design a formal PG runtime-driver boundary, not a rename of the PoC compiler. Keep old read imports as same-type reexports. One CA singleton and one verified connector remain; do not create a second trust store or change policy. Preserve public signatures, drop/owned driver lifecycle, actual cancellation behavior and error distinctions. No change in network or credential policy. Audit all Cargo graphs and exact source manifests before moving; new crate/path/lock scope only after review.
2. Extract pool request-budget participation without duplicating task-local state or changing ingress rules. The pool's acquisition/release remains under the exact shared request budget. The transport's route-specific declared timeout and reply margin remain transport policy. Do not expose a general purpose unbounded alternate path. A pure design is not evidence; test with actual scoped request tasks before changing implementation.
3. Formal pool owner may rely on the lower driver, fixed telemetry owner, exact tenant-context setup and shared budget. Preserve exact public transport reexports. Only after actual pool and provider regression may the auth trait move and auth->transport edge be removed. Do not flatten distinct provider errors.

## Existing native acceptance and invariants to preserve

- pool_options_have_bounded_defaults; checkout_completion_gate_rejects_elapsed_budget_and_closed_pool; closed_pool_and_expired_deadline_reject_checkout.
- pool_outcomes_distinguish_deadline_closure_and_cancelled_wait; pool_outcomes_count_successful_return_and_unreleased_lease; exact renderer/labels/counts/buckets.
- release_reuses_connection_and_clears_session_state; checkout_is_bounded_by_pool_capacity_and_acquire_deadline; concurrent_checkouts_use_distinct_bounded_connections.
- new_connections_use_the_url_the_source_answers_at_that_moment_and_no_answer_closes_the_pool; dropping_lease_discards_connection_instead_of_reusing_it; checkout_discards_an_idle_connection_known_to_be_closed; idle_timeout_evicts_old_connection_on_checkout; failed_connect_does_not_consume_pool_capacity.
- tenant_context_on_a_reused_connection_respects_the_checkout_deadline; tenant_context_on_a_new_connection_respects_the_checkout_deadline; canceled_query_lease_is_discarded. Retain original mandatory selectors and actual live PG/driver-policy tests. No success based on static source alone.
- Actual full current native TLS/read and pool/cancellation/tenant/provider test execution plus complete default+alternate feature builds needed before final extraction. Existing limited capacity prevents claiming those gates now.

Decision: no speculative move until resources and native evidence. Continue independent formal product architecture work meanwhile.
