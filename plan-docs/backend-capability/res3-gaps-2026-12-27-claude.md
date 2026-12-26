# res3 gaps: SEC-11, SEC-13 and JOB-12 residuals (2026-12-27)

Source SHAs: SEC-11 `5c25ce59`, JOB-12 `828dc5f9`, SEC-13 `d64e794c` (main). The ledgers are not edited here; this file is the evidence they can cite.

Linux CI, all dispatched on main at `d64e794c` (which contains all three commits):

| workflow | run id | conclusion |
|---|---|---|
| Linux worker jobs (PostgreSQL job and `mysql-managed-workers` job) | 52025037837 | success |
| Database contracts (MySQL `mysql_write_http`) | 52025040428 | success |
| SDK semantic end-to-end (docs, FEATURE-CATALOG, templates) | 52025074642 | success |
| Focused recovery evidence (spike-v5-sdk tests, formatting) | 52025077742 | success |

`Verify` has been red for a long time before this work and is not used as evidence.

## SEC-11 audit trace id and operator audit

Decision: `plan-docs/decisions/SEC-11-audit-trace-operator-2026-12-26-claude.md`. Docs: `product/OPERATIONS.md` (audit table, `--trace-id`, operator maintenance audit).

| criterion | status | evidence |
|---|---|---|
| Audit rows carry a trace id column (PostgreSQL) populated from the request or job trace (W3C `traceparent` when valid, generated otherwise) | met | `spikes/spike-v6-transport/tests/audit_trace.rs`: caller traceparent recorded and the OTLP span of the request has the same trace id; generated trace; invalid and doubled `traceparent` not trusted; extension and job rows carry the right trace |
| Trace id correlates with OTLP spans | met | same test (collector receives the span with the audited trace id) |
| The column cannot be rewritten (append-only/redaction trigger) | met | `audit_trace`: update of `trace_id` rejected with 42501 |
| Old audit tables upgrade in place, idempotently, old rows keep NULL | met | `audit_trace` (old-shape table), `aip-migrate` upgrade statements |
| MySQL audit rows carry the trace id | met | `crates/aip-service/tests/mysql_write_http.rs::mysql_audit_rows_carry_the_trace_of_the_request_that_wrote_them`; `crates/aip-migrate/tests/mysql_jobs.rs::mysql_audit_table_made_before_the_trace_column_gains_it_on_adopt` |
| Operator maintenance writes are audited with an operator actor: `rekey` (begin/end pairs, also on failure, index rotation) and `backfill` (provision/start/step) | met (PostgreSQL) | `crates/aip-cli/tests/operator_audit_cli.rs` (2 tests: rows with `TRACEPARENT` and `AIP_OPERATOR`; an old-shape audit table makes backfill-start fail closed with `AUDIT_FAILED` and rolls the provisioning back); `product/tests/encryption-served.test.mjs` key lifecycle (7 begin/end pairs, `traceId`, `dbRole`, `audit list --via operator --trace-id`); `aip_execution::operator_audit` unit tests |
| CLI filter by trace id and by operator | met | `audit list --trace-id`, `--via operator` (`crates/aip-service/tests/audit_cli.rs` still green) |

Commands (local, then CI): `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --test audit_trace` (2 passed); `cargo test -p aip-cli --test operator_audit_cli` (2 passed); `cargo test -p aip-service --features mysql --test mysql_write_http -- --ignored --test-threads=1` (21 passed, MySQL 8.4). CI: worker-jobs-linux steps "SEC-07 delegated access, SEC-13 verification and SEC-14 consent/erase on PostgreSQL" (run 52025037837, success) and the MySQL steps of the same run; Database contracts run 52025040428 (success).

Residuals (unmet or not claimed):
- MySQL has no operator-written audit rows: `rekey` and `backfill` are PostgreSQL-only commands, so there is nothing to audit there. Operator maintenance of MySQL is not a gap of audit, it is not offered.
- `rekey` against a deployment with no audit table runs and reports `audited:false`; the operator can see it in the command output. It does not refuse, to keep a deployment that never enabled audit usable.
- The operator name is a declaration (`AIP_OPERATOR`, else the OS user): the database role (`dbRole`) next to it is the verified identity.

## SEC-13 timing channel and delivery

Decision: `plan-docs/decisions/SEC-13-timing-delivery-2026-12-26-claude.md`. Docs: `product/OPERATIONS.md` (privacy section).

| criterion | status | evidence |
|---|---|---|
| Enumeration timing measurement runs in Linux CI as a dedicated step | met | step "SEC-13 enumeration timing measurement with slowed control, and delivery through a signed gateway and SMTP into Mailpit" in `worker-jobs-linux.yml`, run 52025037837, success; the rest of `privacy_http` skips these tests so the measurement runs alone |
| Statistical tolerance | met | median difference band `max(12 ms, 35% of slowest)` and a 99% bootstrap interval (2000 resamples, fixed seed) of every pairwise median difference inside the same band, enforced from 100 rounds; CI uses 200 rounds (`AIP_TIMING_ROUNDS`) |
| Slowed negative control on the real stack | met | `a_slowed_real_path_is_flagged_by_the_same_measurement_and_clears_when_the_slowdown_is_removed`: a deferred constraint trigger sleeps 80 ms only for the request that commits a delivery; the measurement fails, the slowdown sits on the fresh path (>= 60 ms above both others), and passes again after the trigger is dropped. The synthetic control `the_latency_comparison_detects_a_slower_path` is kept |
| Recorded | met | artifact `sec13-timing-evidence-52025037837` (JSON per measurement) and the step summary table; `tools/sec13_timing_summary.py` fails if no evidence was written |
| Delivery proven with the strongest local substitute | met | `a_verification_code_reaches_a_mailbox_over_smtp_and_confirms_and_a_refusing_relay_is_not_a_delivery`: signed webhook, reference gateway verifies the signature and sends over SMTP to Mailpit, the test reads the mail through Mailpit's HTTP API, the code equals the issued one, `/verify/confirm` succeeds with it; a refusing relay leaves the delivery `UNKNOWN`, nothing reaches the mailbox, the start answer is unchanged. CI sets `AIP_REQUIRE_MAILPIT=1`, so a missing Mailpit fails instead of skipping |

CI numbers (run 52025037837, ubuntu-24.04, 200 rounds, medians in ms, same host for server and database):

| measurement | paths (median / p90) | largest pairwise median difference, 99% interval |
|---|---|---|
| start | fresh 11.23 / 12.19, taken 11.31 / 12.15, throttled 11.21 / 12.11 | 0.10, [-0.12, 0.35] |
| confirm | wrong 10.30 / 11.18, locked 10.16 / 10.96, absent 10.15 / 11.02 | 0.15, [-0.03, 0.34] |
| control, 80 ms injected on the fresh path (60 rounds) | fresh 92.86, taken 11.56, throttled 11.45 | 81.42, [80.97, 81.78]: flagged |
| control, trigger removed (60 rounds) | fresh 11.47, taken 11.36, throttled 11.36 | 0.11, [-0.35, 0.44]: passes |

Local dry run (macOS, 120 rounds): start differences within 0.1 ms; control flagged at 79 to 82 ms.

Commands: `AIP_TIMING_ROUNDS=200 AIP_TIMING_EVIDENCE_DIR=<dir> AIP_MAILPIT_URL=<http> AIP_MAILPIT_SMTP=<host:port> AIP_REQUIRE_MAILPIT=1 cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --test privacy_http -- --test-threads=1 verification_paths_take_the_same_time verification_answers_never_come_back a_slowed_real_path the_latency_comparison a_verification_code_reaches`. Local full file: `privacy_http` 13 passed, 1 ignored.

Residuals (unmet or not claimed):
- No real SMS or e-mail provider was exercised (forbidden: no external or billed accounts). Provider latency, rate limits, deduplication on `webhook-id` and bounces are not proven; the webhook contract (signature, 2xx/4xx/5xx classification, `UNKNOWN` plus operator retry) is.
- The timing evidence is same-host. It shows the server's paths take the same time to within a fraction of a millisecond; it does not measure what a remote caller can resolve through network jitter. `min_response_ms` (default 150) remains the production mitigation.

## JOB-12 queue metrics, named queues, worker pools

Decision: `plan-docs/decisions/JOB-12-queue-pools-metrics-2026-12-26-claude.md`. Docs: `product/MANAGED-EXECUTION.md` ("queue와 worker pool"), `product/OPERATIONS.md` (metrics table and "job queue metrics"), `product/INFRASTRUCTURE.md` (`job_pools`), `spec/definition-syntax.md` (regenerated), `product/FEATURE-CATALOG.md` (`operation.queue`, `jobs.queue-pools`, regenerated).

| criterion | status | evidence |
|---|---|---|
| `queue` declared on job operations, one contract in all five authoring forms | met | `spikes/spike-v1-fixture/tests/job_queue.rs` (`queue_has_one_contract_in_all_five_forms`, digest/facts unchanged without it, malformed declarations refused) |
| Public catalog and feature registry | met | `spikes/spike-v5-sdk/tests/public_catalog.rs`, `spikes/spike-v6-transport/tests/capabilities_declarations.rs`, `tools/feature_catalog_doc.py` and `node product/tools/templates.mjs check` (SDK semantic e2e run 52025074642) |
| Workers/instances restrictable to queues through service config, with per-queue caps | met | service `job_pools`; `job_queues.rs::pools_confine_each_instance_to_its_queue_and_cap_and_the_metrics_say_so` (PostgreSQL, two instances, peak per pool equals its cap and never exceeds it, each queue served by exactly one instance) and the MySQL twin in `crates/aip-cli/tests/mysql_managed_jobs.rs`; `a_pool_for_an_undeclared_queue_or_an_oversized_total_refuses_to_start`, `job_pools` unit tests |
| Fairness and priority preserved inside a queue | met | `job_fairness.rs::a_queue_claim_sees_only_its_operations_and_fairness_counts_only_its_own_leases`, `priority_holds_inside_a_queue`; MySQL `mysql_job_store_claims_inside_a_queue_with_fairness_priority_and_contention_signals` |
| Prometheus queue depth | met | `aip_job_queue_depth{queue,state}`, `aip_job_queue_oldest_ready_seconds{queue}`; both service tests wait until a scrape shows 3 running, a ready backlog and an aging head, then an empty queue as 0; `a_queue_without_a_pool_waits_and_its_age_is_visible` |
| Prometheus lease-contention metrics | met | `aip_job_claims_total{pool,outcome=contended}` (store tests `contended_claims_and_reclaimed_leases_are_reported` on PostgreSQL, MySQL twin with a held row lock), `aip_job_lease_events_total{queue,event=reclaimed|lost}` (`a_lapsed_lease_is_counted_as_lost_for_the_worker_and_reclaimed_by_the_next_claim`, MySQL twin) |
| PostgreSQL and MySQL | met | all of the above have both twins; MySQL 8.4 in CI (`mysql-managed-workers` job) |
| Multi-instance tests | met | two instances with disjoint pools on one schema (PostgreSQL in-process servers, MySQL real `aip service serve` processes); existing `durable_multi_instance.rs` and `mysql_managed_jobs.rs` multi-instance tests still green with the queue-declaring fixture |

Commands (local, then CI): `cargo test --manifest-path spikes/spike-v1-fixture/Cargo.toml --test job_queue` (3 passed); `cargo test -p aip-execution --test job_fairness` (7 passed); `cargo test -p aip-migrate --features mysql --test mysql_jobs -- --ignored --test-threads=1 mysql_job_store_claims` (2 passed); `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --test job_queues -- --test-threads=1` (4 passed); `cargo test -p aip-cli --features mysql --test mysql_managed_jobs -- --ignored --test-threads=1 pools_confine a_lapsed` (2 passed). CI: worker-jobs-linux steps "Run durable worker, retry, schedule, webhook and outbox jobs" (`--test job_queues`), "Run managed workflows ... claim fairness and priority" (`job_queue`, `job_fairness`, `job_pools` unit tests), "Verify MySQL nested job recovery and two service instances" and "Verify MySQL managed workflows" (run 52025037837, success).

Residuals (unmet or not claimed):
- Queue depth is a sampled gauge (every 2 s, one grouped read of the active jobs rows), not an event stream. Every instance samples the same table, so dashboards aggregate with `max`.
- `contended` is a heuristic by construction: a round that saw runnable work and obtained none. It does not count individual skipped rows, and on PostgreSQL the "runnable work still visible" check is a second statement after an empty claim.
- A queue that no instance serves waits indefinitely by design; the metrics expose it, no alert threshold is shipped (thresholds need load measurement first).
- Pool configuration is per instance. There is no cluster-wide cap for a queue other than the sum of the caps of the instances that list it.
- No weights or preemption between queues inside one pool; isolation between queues is by separate caps.

## Cleanup

Local PostgreSQL cluster, MySQL container, Mailpit container and scratch files created for this work are removed at the end (see the final report).
