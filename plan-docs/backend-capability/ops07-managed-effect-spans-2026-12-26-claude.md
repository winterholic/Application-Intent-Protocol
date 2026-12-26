# OPS-07 managed effect spans under the job step (2026-12-26, claude)

Scope: product path `aip service` (PostgreSQL durable jobs, Node and Python workers). No WBS or DONE change.

## Gap closed
The earlier evidence (`ops07-trace-otlp-direct-native-2026-12-25.md`) states that the worker external effect and job span tree was unverified. Jobs and nested job steps already had `JOB <operation>` spans. The managed effects a worker requests inside a step (files, events, messages, http, apply, create, read, aggregate) had none, so a slow or failed effect could not be tied to one request and one run in a trace.

## Change
- `spikes/spike-v6-transport/src/durable.rs`: `JobHost::call` times every non-`jobs` dispatch and exports an `EFFECT <kind>` span. The parent is the active step span (job run or nested step), the trace id is the job's, status is OK or ERROR with the stable AIP code only.
- Bounds: `aip.effect.kind` comes from a fixed list of eight, anything else is `other`; `aip.effect.name` is attached only when the definition declared the capability; idempotency keys, inputs, results, file and event names, and provider text are never attached; labels are `job.id`, `job.depth`, `aip.effect.kind`, `aip.effect.name`, `aip.code`.
- Failure correlation in logs: the job-scoped operator events `job_settlement_abandoned`, `job_cancel_update_rejected` and `job_outcome_commit_unknown` now carry `traceId` (the stored trace id, or 32 zeros when missing or malformed; unit test `job_log_lines_carry_only_a_well_formed_stored_trace_id`), so an abandoned or commit-unknown settlement can be joined to the request and job spans.
- Docs: `product/INFRASTRUCTURE.md` and `product/OPERATIONS.md` (span sources and label list).

## Verification (commands run, local macOS, own PostgreSQL 17 on 127.0.0.1:55615)
- `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --test otlp -- --test-threads=1`: 10 passed (new: `managed_effects_of_a_job_are_child_spans_without_payload_or_key_labels`, Node and Python; asserts `EFFECT files` and `EFFECT events` are children of `JOB report`, nested `JOB length` is a sibling child, status OK, `job.id` matches, and the payload, key, file name and event name canaries never reach the collector).
- Mutation check: disabling the export made that test fail (`missing effect spans`), restored.
- Unit: `durable::safety_tests::effect_spans_are_children_of_the_active_step_and_carry_only_bounded_labels` (worker-chosen kind becomes `EFFECT other`, undeclared names are dropped).
- `cargo clippy ... --all-targets -D warnings` clean.
- Linux (GitHub Actions, workflow `Linux worker jobs`, run 51920987120, SHA 0504c93242ffc392b3f5e23c9416d8d1a403b0da): success; the log shows `managed_effects_of_a_job_are_child_spans...` ok.

## Still open
Mongo and Redis effects of the MySQL feature path and outbound HTTP provider spans are not separate spans (the http effect span covers the whole host call). No real external collector, no sampling policy, no PII scan beyond the fixed canaries. OPS-07 stays IN_PROGRESS.
