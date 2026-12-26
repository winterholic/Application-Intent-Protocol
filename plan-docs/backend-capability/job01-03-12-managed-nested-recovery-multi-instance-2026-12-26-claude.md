# JOB-01 / JOB-03 / JOB-12 managed-runtime regressions and JOB-02 / JOB-04 / JOB-12 decision memo

Date 2026-12-26. Source SHA of the regressions: `199964eeb818c3c8e4c0dc541474a22c9aa7c7eb` (tests f521e8ee, 199964ee, both on main). No product source (`src/`) changed; the work is regression source, fixtures and the Linux workflow step list. No ledger, status count or support classification is changed here. All four IDs below stay IN_PROGRESS.

## What was added

- `spikes/spike-v6-transport/tests/durable_nested_recovery.rs` (7 tests, Node and Python workers each, real PostgreSQL, real child worker processes).
- `spikes/spike-v6-transport/tests/durable_multi_instance.rs` (2 tests, Node and Python).
- `spikes/spike-v6-transport/tests/nested_support/mod.rs` (shared harness), `tests/fixtures/nested-recovery.aip`, `tests/fixtures/nested-recovery/nested.{mjs,py}`.
- `.github/workflows/worker-jobs-linux.yml`: both suites added to the existing "durable worker, retry, schedule, webhook and outbox jobs" step.

## JOB-01 nested recovery (acceptance: fresh launch failure, pending resume, key mismatch, COMMIT ACK loss)

| Test | Observed contract, now asserted |
|---|---|
| `fresh_nested_launch_failure_is_retried_once_under_the_same_journal_entry` | Child spawn fails while the parent runs: the child journal row becomes `FAILED {"code":"WIRE.WORKER_FAILED","retryableBeforeInvoke":true}`; job retries (attempt 2), the same journal row is reopened (still one row) and the child body runs exactly once (`leaf-run-2` only). |
| `crashed_managed_child_is_not_executed_again_by_later_attempts` | Child publishes an effect then its worker exits: row is `FAILED {"code":"WIRE.WORKER_FAILED"}` with no retry marker; every later attempt replays that failure, so the child body and its effect run once while the job exhausts its attempts and ends `FAILED WIRE.WORKER_FAILED`. |
| `pending_nested_intent_resumes_after_host_restart_without_repeating_child_effects` | Server task aborted while the child intent is `PENDING`; after lease lapse a new server reclaims (attempt 2), the same effect key and request digest are kept, the child's stable-key effect replays (one event), row ends `SUCCEEDED`. |
| `reused_nested_key_with_changed_input_is_refused_without_running_the_child` | Same nested key, different input on the retry: job ends `FAILED WIRE.IDEMPOTENCY_MISMATCH` (not catchable by the worker, not retried further), the child never runs for the new input, the original journal row is untouched. |
| `nested_child_ends_commit_unknown_when_its_journal_commit_ack_is_lost` / `..._never_reaches_postgres` | Fault proxy on the child's journal settlement UPDATE: job ends `FAILED WIRE.COMMIT_UNKNOWN`, attempt 1 (not retried); child row is `SUCCEEDED` when the ACK was dropped and `PENDING` when COMMIT never arrived; the child body runs once. |

JOB-03 piece: `nested_fan_out_collects_ordered_results_and_replays_them_without_rerunning_children` runs five children concurrently (`Promise.all` / `asyncio.gather`) in one lease, one refused. Output in declared index order (`0,10,WIRE.EXTENSION_REJECTED,30,40`, total 80, failed 1); the job is then retried and the second attempt replays all five recorded outcomes (the refusal as a `FAILED` row) with no child body re-run. The partial-failure policy here is the parent's own code, not a platform feature.

## JOB-12 two-instance lease sharing

- `two_instances_share_one_queue_within_their_summed_job_caps`: two servers on one schema, six 2.5 s jobs. Peak `RUNNING` rows is 3 or 4 (above one instance's cap of 2, never above the summed cap 4), both lease owners appear, every job is attempt 1 and ran once.
- `surviving_instance_reclaims_jobs_leased_by_a_dead_instance`: instance A holds two jobs and is dropped; B holds two others. A's leases are lapsed with an SQL update (waiting out the lease TTL is not what is under test); B reclaims A's jobs as attempt 2 / epoch 2, B's own jobs stay attempt 1 / epoch 1, journaled effects do not repeat.

## Executed verification

Local, macOS (Seatbelt worker isolation, not the supported Linux runtime), disposable PostgreSQL 17 on port 55611, at 199964ee:
```
cargo test --locked --test durable_nested_recovery --test durable_multi_instance
test result: ok. 2 passed; 0 failed; ... finished in 25.43s
test result: ok. 7 passed; 0 failed; ... finished in 36.10s
```
Linux, GitHub Actions `worker-jobs-linux.yml` (ubuntu-24.04, Bubblewrap, postgres:17 service), `gh workflow run ... --ref main`, run `51920576876`, head SHA `199964eeb818c3c8e4c0dc541474a22c9aa7c7eb`, conclusion success (an earlier run `51920057110` at f521e8ee was cancelled by me in favour of this one):
```
test two_instances_share_one_queue_within_their_summed_job_caps ... ok
test surviving_instance_reclaims_jobs_leased_by_a_dead_instance ... ok
test result: ok. 2 passed; 0 failed; ... finished in 27.19s
test fresh_nested_launch_failure_is_retried_once_under_the_same_journal_entry ... ok
test nested_fan_out_collects_ordered_results_and_replays_them_without_rerunning_children ... ok
test result: ok. 7 passed; 0 failed; ... finished in 30.91s
```
The `Prove Linux worker sandbox boundaries with Bubblewrap` step (22 passed) ran in the same job, so the Node/Python workers in these tests ran under Bubblewrap.

## Deliberate limits of this evidence

- The launch-failure test runs with `Isolation::None` and a removable runtime symlink. Under Bubblewrap or Seatbelt a missing runtime is an early exit of the wrapper, not a spawn error; the host cannot prove "before invoke" and (correctly) leaves the row non-retryable. That conservative branch was observed (journal row `{"code":"WIRE.WORKER_FAILED"}` without the marker) while developing the test but is not a separate committed regression. The OS sandbox is not what the test exercises.
- Host death is simulated by aborting the in-process server and shortening `lease_until`; no kill -9 of a separate OS process, no real TTL wait.
- The two-instance tests run both instances in one test process against one PostgreSQL. This is not separate machines, not a load measurement and not a metrics scrape (the metrics registry is process-wide, so per-instance counters cannot be separated in this setup).
- PostgreSQL only. MySQL/MariaDB nested and multi-instance paths are not covered.
- JOB-01 still lacks: nested child journal replay for the other combinations of language mix (Node parent with Python child; the host spawns children with the root's language only), and a real `kill -9` crash between the child PENDING commit and worker launch.

## Decision memo: what cannot be advanced without an owner decision

### JOB-02 job DAG / JOB-03 managed fan-out as independent durable jobs
- Gate answers (PRINCIPLES 4): realises principles 1, 4 and 6; tensions with 2 (server owns execution authority) and 6-of-gate (same intent expressible by nested calls, by app-owned state plus jobs, and by a graph). Widens what callers can express only if the graph is declared server-side; adds a declaration for application developers; server authority must be preserved by re-authorizing every dispatch.
- Options, from `workflow-contract-review-2026-12-08.md` (unchanged): A existing nested calls / app-owned state; B opt-in server-owned static graph with workflow-instance and step tables, children as ordinary jobs; C dynamic graph, rejected.
- Recommendation: stay on A for 1.0 and treat the nested form as the supported fan-out/fan-in (this file proves its ordering, partial-failure and replay behaviour on a real lease). Implement B only after an owner decision, because it needs a new declaration syntax, new tables (a schema migration), a new fingerprint component and a transactionally fenced admission. The internal `workflow_plan.rs` planner has no call site and is sufficient for B's unit layer.
- Impact of B: public DSL + wire + fingerprint + migration. Not started.

### JOB-04 durable wait / signal
- Options as in the same review: A app-owned approval resource + scheduled expiry + event-driven job; B persisted wait state and signal API; C sleeping worker (rejected).
- Recommendation: A until two applications repeat the coordination code. Product evidence for A exists (`tests/outbox.rs` restart scenario, JOB-09 schedule store, 24 h `delayMs` bound, <= 1 h attempt deadline preserved). B needs a new wire (signal), a persisted wait state, an authorization contract for signers and an expiry race rule. Not started; no multi-day run is simulated.

### JOB-12 priority, queue routing, tenant fairness
- Current claim order is global `next_run_at, created_at, id` with `SKIP LOCKED`; there is no priority, queue or owner key in claim selection (also noted in the 2026-12-25 JOB-12 evidence). Horizontal scaling by more instances is now regression-covered (above).
- Options: (1) leave FIFO and document it; (2) per-owner round-robin claim, internal ordering change only but a visible behaviour change and a fairness definition (equal share, weighted?) that is a product decision; (3) declared `priority` / `queue` on an operation (new `.aip` syntax, wire/fingerprint, possibly a column, i.e. migration), with worker pools bound to queues in service config.
- Recommendation: (1) now, then (2) behind an explicit owner decision on the fairness definition; (3) only if a concrete application needs isolation of a slow class of jobs. Not started.
