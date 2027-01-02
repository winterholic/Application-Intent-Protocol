# CL-JOBNET J0 + B0: retry matrix and batch boundary matrix (2027-01-02)

Decision-free verification packages **J0** (JOB-02 regression net) and **B0** (BIZ-02 boundary / concurrency / failure-injection
matrix) from [design-next-areas](../../../../cl/design-next-areas.md) sections 0, 2, 4, 6, 9. Tests only: no new syntax, config key,
CLI command, wire code or behaviour, and no product source file was changed. No checklist state is changed and RELEASE_BLOCKED is
unchanged. Partial acceptance evidence.

Host: macOS (Darwin), Rust 1.101.0, disposable PostgreSQL 17 on port 55811 (own cluster, deleted afterwards), `-j 2`.
Branch `cl-jobnet` from origin/main `dfe616f4`.

## 0. Summary

| Package | New tests | Result | Mutation check (test fails when the guarded behaviour is broken) |
|---|---|---|---|
| J0 store level | `crates/aip-execution/tests/job_retry_matrix.rs`, 7 | 7/7 | backoff cap 30 s -> 20 s: 2 tests fail |
| J0 service level | `crates/aip-service/tests/job_unknown_guarantee_cli.rs`, 5 | 5/5 | `settlement_result` neutralised in `engine/aip-transport/src/durable.rs`: pre-spawn test fails |
| B0 sync bulk apply | `crates/aip-cli/tests/pg_bulk_bounds_http.rs`, 7 | 7/7 | bulk limit `>` -> `>=` in `engine/aip-write/src/lib.rs`: 5 of 7 fail |
| B0 workflow `each` | `crates/aip-execution/tests/workflow_each_store.rs`, 8 | 8/8 | `active >= each.max` -> `>`: 6 of 8 fail; `settle_child` unknown branch disabled: 1 fails |

All mutations were reverted with `git checkout` of the mutated file (`git status` afterwards showed only the four new test files).

Two findings are listed in section 6 (neither is a defect against documented behaviour, neither was changed).

## 1. Correction of an audit assumption: the Worker path runs on this host

The audit marks Worker-isolated paths NOT_RUN on this host. Observed here: the existing Worker-based tests **ran and passed** on
macOS (Node and Python workers start under the macOS sandbox):

- `cargo test -p aip-service --test job_effects_cli`: 1 passed (Node + Python worker, real settle/lookup sequence). It needs the DSN user
  `runner`; with another user the restricted-role assertion fails, which is a fixture assumption, not a product problem.
- `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --test job_retry --test workflow_jobs`: `job_retry` 1 passed (both languages in one test), `workflow_jobs` 6 passed.

My own new tests deliberately avoid the Worker except one (`an_unknown_effect_is_not_resent_...`, Node only). The Python worker is not exercised by my tests.

## 2. J0: existing JOB-02 guarantees on real PostgreSQL

### 2.1 Retry matrix (error class x behaviour)

The transport decides "retry or fail" in the private `retryable()` of `engine/aip-transport/src/durable.rs`; there is no public seam, so
rows are labelled by how they were observed. "Observed" means an assertion in a test that passed in this run.

| Error class (code) | Behaviour | Evidence | Source of evidence |
|---|---|---|---|
| Extension `ctx.retryLater()` / `WIRE.RETRY_LATER` | retried within `max_attempts`; wait = default curve or extension `afterMs` (1 s..1 h); after the last attempt FAILED with `WIRE.RETRY_LATER` | observed (3 attempts, final code, 3 s requested wait measured 2..3 s + second attempt >= 2.5 s) | existing `spikes/spike-v6-transport/tests/job_retry.rs` (Node and Python) |
| `WIRE.EXTENSION_ERROR` (uncaught) | FAILED at attempt 1 unless the operation opts in `retry_uncaught`; with opt-in retried (succeeded on attempt 2) | observed | same |
| `WIRE.EXTENSION_REJECTED` (`ctx.reject`) | FAILED at attempt 1, business reason kept, private detail never in the result | observed | same |
| Rejection with invalid code/message | FAILED `WIRE.EXTENSION_ERROR` at attempt 1 without the rejection | observed | same |
| `WIRE.WORKER_FAILED`, `WIRE.DB_UNAVAILABLE` | always retried | **source read only** (`retryable`); the spawn-failure path was not forced | `durable.rs` |
| Any other code (e.g. `WIRE.DEADLINE_EXCEEDED`, validation) | not retried, FAILED | source read only for codes not listed above | `durable.rs` |
| Lease expired (worker/instance crash) | counts as an attempt; reclaimed run has `reclaimed=true`, new epoch; last attempt -> FAILED `attempts_exhausted` | observed | `job_retry_matrix` test 5 |
| `WIRE.IMPLEMENTATION_CHANGED` / `WIRE.DEPLOYMENT_CHANGED` (decided before any Worker starts) | never retried: FAILED at attempt 1, Worker never spawned, provider saw 0 requests | observed (8 cases, table 2.4) | `job_unknown_guarantee_cli` test 4 |
| Any result while an unresolved effect exists | replaced by `WIRE.EFFECT_UNKNOWN`, never retried automatically | observed (table 2.4 and 2.5) | `job_unknown_guarantee_cli` tests 1, 4, 5; mutation check |

### 2.2 Attempt counting, limits and the backoff curve (store level, exact bounds from the database clock)

| Case | Asserted |
|---|---|
| `max_attempts` 0, 11, -1, `i32::MAX` | refused (`InvalidRun`); accepted range is 1..10 |
| `max_attempts` 1, 2, 3, 10 | attempt counted at claim starting at 1, lease epoch grows on every claim; the last attempt's failure/retry ends FAILED with the last code; a stale lease can no longer retry/finish/fail; a FAILED run is never reclaimed |
| Default wait after attempt 1..9 | 1, 2, 4, 8, 16, 30, 30, 30, 30 s; asserted as `before+wait <= next_run_at <= after+wait` on the database clock (no sleeps); `run_deadline` unchanged by the default curve; a run is not claimable before its time |
| Extension `afterMs` 7000 | wait 7 s replaces the default for that decision only; `run_deadline` extended by exactly 6 s (wait minus default); next attempt without request returns to the curve |
| `afterMs` below default / 200 ms / `i64::MAX` / negative | never extends the deadline / floored to 1 s / capped at 1 h and extends by 3570 s / 1 s at store level |
| Run budget | `delay + attempts x timeout + sum of backoff` recomputed independently for max 1..10 (timeout 20 s, delay 3 s) and equals the stored `run_budget` |

### 2.3 FAILED listing and existing redrive

`list` refuses limit 0 and 501 and a state other than the failed state; filters work; the listing carries counts only (no payload).
A redrive keeps the run id and key, resets attempts, grows the lease epoch, gives a fresh attempt budget, and is refused
for another deployment (`DeploymentChanged`). CLI level: `BAD_JOBS_QUERY` for limit 0/501/-3, `WIRE.DEPLOYMENT_CHANGED`, `JOB_NOT_FAILED`,
`JOB_NOT_FOUND`, `WIRE.EFFECT_UNKNOWN`, attempts reset, epoch kept by redrive.

### 2.4 Effect journal state x retry (CLI `jobs retry`, one FAILED run per row, result window open / over)

| Journal row | unresolved (window open) | unresolved (window over) | `jobs retry` open | `jobs retry` over |
|---|---|---|---|---|
| PENDING, no receipt | yes | yes | EFFECT_UNKNOWN | EFFECT_UNKNOWN |
| UNKNOWN, no receipt / with a result | yes | yes | EFFECT_UNKNOWN | EFFECT_UNKNOWN |
| SUCCEEDED without receipt | yes | no | EFFECT_UNKNOWN | JOB_EXPIRED |
| FAILED without receipt / empty code / code not text | yes | no | EFFECT_UNKNOWN | JOB_EXPIRED |
| FAILED, receipt EFFECT_UNKNOWN / COMMIT_UNKNOWN / CANCELLATION_UNCONFIRMED | yes | no | EFFECT_UNKNOWN | JOB_EXPIRED |
| SUCCEEDED with receipt | no | no | QUEUED | JOB_EXPIRED |
| FAILED, certain not sent (`CIRCUIT_OPEN`, retryableHttp) | no | no | QUEUED | JOB_EXPIRED |
| FAILED, provider auth refused | no | no | QUEUED | JOB_EXPIRED |

13 rows x 2 windows. The refusal leaves the run FAILED; the journal is never edited by the command.

### 2.5 Pre-spawn admission x journal (real server, run made due with a stale digest)

| Change | Journal | Run ends with | Attempts | Worker/provider |
|---|---|---|---|---|
| implementation changed | none | IMPLEMENTATION_CHANGED | 1 | none |
| implementation changed | UNKNOWN | **EFFECT_UNKNOWN** | 1 | none |
| implementation changed | PENDING | **EFFECT_UNKNOWN** | 1 | none |
| implementation changed | SUCCEEDED, corrupt (no receipt) | **EFFECT_UNKNOWN** | 1 | none |
| implementation changed | SUCCEEDED, receipt | IMPLEMENTATION_CHANGED | 1 | none |
| implementation changed | FAILED, certain not sent | IMPLEMENTATION_CHANGED | 1 | none |
| deployment changed | none | DEPLOYMENT_CHANGED | 1 | none |
| deployment changed | UNKNOWN | **EFFECT_UNKNOWN** | 1 | none |

Journal unchanged in every case; the provider stub saw 0 POST.

### 2.6 Unknown outcome is never sent again (the crucial guarantee)

- Operator sequence (`the_operator_sequence_settles_each_unknown_effect_explicitly_and_the_platform_sends_nothing`): a lookup that is inconclusive leaves
  the effect UNKNOWN; a conclusive lookup settles APPLIED; a 404 settles NOT_APPLIED with receipt `{"code":"WIRE.DELIVERY_FAILED","retryableHttp":true}`;
  the settlement ledger is append-only; `jobs retry` succeeds only after **every** effect is settled; the provider stub saw 0 POST and >= 2 GET during the whole sequence.
- Crash/restart/redrive (`an_unknown_effect_is_not_resent_by_recovery_...`, real Node Worker): the Worker produced UNKNOWN after exactly 1 POST. The server was stopped; the
  run was forced to RUNNING with an expired lease (a crash); a restarted server reclaimed it (attempt 2, epoch grew) and it ended FAILED `WIRE.EFFECT_UNKNOWN` with
  **still 1 POST**; `Store::redrive` called directly (bypassing the CLI guard) again ended FAILED EFFECT_UNKNOWN at attempt 1 with **still 1 POST**; another restart left it as it was;
  `effects list` still showed UNKNOWN.
- Store bookkeeping (`retry_reclaim_failure_and_redrive_bookkeeping_never_resolve_or_drop_an_unknown_effect`): the journal snapshot is identical after retry, reclaim, fail, redrive and `expire_payloads`.

Defence in depth observed: the guard against retrying an unresolved effect is in the CLI (`Store::redrive` itself does not look at the journal), and the
transport still turns any later result into EFFECT_UNKNOWN (`settlement_result`), and the Worker journal replay does not resend. Disabling only `settlement_result`
fails the pre-spawn test but not the recovery test, because the Worker replay alone also yields UNKNOWN.

## 3. B0: synchronous bulk apply (`expose apply ... bulk maxRows N`), real `aip service serve`, PostgreSQL

Two unrelated domains: **invoice approval** (`approve` creates a receipt, updates the invoice's own ledger counter and notifies the owner; `maxRows 4`; `target id, where`)
and **seat booking** (`book`: per-seat slot counter with range 0..1 and `update many Pass maxRows 3`; `plain`: shared show counter with range 0..20; `maxRows 3` / `5`).
"No residue" below means a row-for-row equality of the domain tables, receipts, counters, `aip_outbox` and `aip_idem` before and after.

### 3.1 Limit edges, shapes and bad items (invoice domain, `maxRows 4`)

| Request | Answer | Residue |
|---|---|---|
| 3 ids / 4 ids (maxRows-1 / maxRows) | success, all rows + receipts + counters + outbox | n/a |
| 5 ids (maxRows+1) | `WIRE.BULK_LIMIT` | none |
| empty `ids` | `WIRE.BAD_REQUEST` | none |
| duplicate id (2 ids / at the limit) | `WIRE.DUPLICATE_TARGET` | none |
| duplicate inside an over-limit list | `WIRE.BULK_LIMIT` (limit is checked first) | none |
| unknown id first / middle / last | `WIRE.MISSING_TARGET` | none |
| non-numeric id, scalar instead of array | refused (not success) | none |
| already-approved invoice at position 0..3 of a 4-item batch | `WIRE.INVALID_STATE` (same code at every position) | none |
| other owner's invoice at position 0..3 | `WIRE.FORBIDDEN` | none |
| unknown id at position 0..3 | `WIRE.MISSING_TARGET` | none |
| caller who owns none of the items | `WIRE.FORBIDDEN` | none |
| `target where`: 0 matches | success, nothing changed (only the idempotency journal entry of that successful request) | only `aip_idem` |
| `target where`: exactly 4 matches | success, 4 changed | n/a |
| `target where`: 5 matches | `WIRE.BULK_LIMIT` | none |
| two invoices of one batch pointing at the same ledger row | `WIRE.EFFECT_TARGET_MISSING` (recorded fact, see finding 6.2) | none; the same invoices one at a time succeed and the shared counter is their sum |

### 3.2 Injected failure at item k (DB trigger refuses the update of invoice 21/22/23/24 in a batch of 21..24)

| Failing item | Answer | Residue |
|---|---|---|
| 1st, 2nd, 3rd, 4th of 4 | `WIRE.INTERNAL` (trigger `RAISE EXCEPTION` is an unclassified database error) | none: no invoice, receipt, counter, outbox or idempotency row |

After the trigger is dropped the same key and same request succeeds (a failed request leaves no idempotency entry). Replay of the same key and request answers
again with no second set of effects; the same key with other targets answers `WIRE.IDEMPOTENCY_MISMATCH` and changes nothing.

### 3.3 Seat domain: bounded `update many` and range failure

| Request | Answer | Residue |
|---|---|---|
| 4 seats (`maxRows 3`) | `WIRE.BULK_LIMIT` | none |
| seat whose slot is full at position 1/2/3 of 3 | `WIRE.BAD_VALUE` | none: earlier seats and their passes are rolled back |
| 2 seats, slots free, 2 passes total | success, slots filled, exactly those passes used | n/a |
| 1 seat with exactly 3 passes (`update many maxRows 3`) | success | n/a |
| 1 seat with 4 passes | `WIRE.EFFECT_TARGET_MISSING` | none |
| 2 seats with 2 + 2 passes (sum 4 > 3) | `WIRE.EFFECT_TARGET_MISSING` | none (both seats cancelled) |
| the same two seats one request each | success | n/a |
| 3 seats with no passes | success (zero rows is success) | n/a |
| seat of another holder | `WIRE.FORBIDDEN` | none |
| 2 seats of the same show (shared counter row) in one batch | `WIRE.EFFECT_TARGET_MISSING` | none |
| 2 seats of different shows | success; counters 19 and 1 | n/a |
| last seat of a show, then one more | second: `WIRE.BAD_VALUE`, no residue | none |

### 3.4 Concurrent overlapping bulk requests (`tokio::join!` over real HTTP, fresh rows per round)

| Scenario | Rounds | Observed |
|---|---|---|
| invoices A = [a,b,c] vs B = [e,d,c] (one shared row, opposite order) | 10 | exactly one whole winner per round (winners A/B 3/7), loser `WIRE.INVALID_STATE`, never a mixed result, no deadlock, receipts/outbox/counters equal 3 per round |
| disjoint batches in parallel | 1 | both succeed |
| six clients, same four ids | 1 | one winner, five `WIRE.INVALID_STATE`, effects applied once |
| seats A vs B overlapping on one seat, `update many` effects | 8 | exactly one winner per round, loser `WIRE.INVALID_STATE`, slots and passes follow the booked seats exactly |

## 4. B0: workflow `each` (store level, test-local coordinator loop)

`engine/aip-transport/src/durable/workflows.rs::advance` is private. `workflow_each_store.rs` contains a test-local copy of its decision loop over the same public
pieces (`snapshot`, `settle_child`, `plan`, `expand`, `set_state`, `finish`, `Spec::child_key`, `jobs::Store::{enqueue, cancel}`); children are played through the ordinary job store. It proves
plan + persisted step rows + child job rows + idempotent child keys; it does **not** prove the transport wiring (authorization of children, grant guard, `schedule_next`), which the Worker-based
`spikes/spike-v6-transport/tests/workflow_jobs.rs` covers (6/6 passed here).

| Area | Case | Observed |
|---|---|---|
| Declaration caps | `max` 1..16, bound 1..64: (1,1) and (16,64) accepted; max 0/17/-1 and bound 0/65 refused; 4 x 64 = 256 instances accepted, 257 refused, 255+1 accepted; 32 steps accepted, 33 and 0 refused |
| List edges | empty list | step settled at once without a child; without a dependent the run succeeds `{"ok":0,"failed":0}`; with a dependent the dependent starts with `lengths: []` |
| | 1 item / exactly the bound | accepted; one row per item; at most `max` children start |
| | bound+1, a string, an object, null, missing field | step FAILED `WIRE.BAD_VALUE`, 0 children, dependent SKIPPED, run FAILED `WIRE.BAD_VALUE` |
| Caps | `max` 1 over 7, `max` 3 over 7, `max` 16 over 64 | running children never exceed `max`, the whole allowance is used, every item runs exactly once, result `{ok:n, failed:0}` |
| | two fan-outs of max 16 (32 possible) | global cap 16 (`MAX_PARALLEL`); one finishing lets exactly one more start |
| failFast | item 1 fails while 0 and 2 run | two cancel requests, nothing new starts, run not finished until the workers confirmed; items 3..5 SKIPPED and **never enqueued** (3 child jobs total); dependent SKIPPED; then run FAILED |
| | queued siblings | cancelled at once, run ends on the next pass |
| collect | item 1 of 5 fails | remaining items run; dependent gets only successes in item order `[100,102,103,104]`; result `{ok:4, failed:1, total:99}` |
| | all items fail | fan-out still done; dependent gets `[]`; run SUCCEEDED with `failed:3` |
| | dependent step fails | run FAILED with the **first failed item's code** (finding 6.1) |
| Unknown outcome | item FAILED while its effect journal row is UNKNOWN | instance UNKNOWN, step broken in **both** policies, dependent SKIPPED, run FAILED `WIRE.EFFECT_UNKNOWN`, no second child enqueued for that item, journal row still UNKNOWN; collect lets the other items finish first, failFast skips the unstarted ones |
| Restart mid-`each` | restarted coordinator, nothing finished | no child enqueued, no row changed (3 passes) |
| | a child finished while down | next pass settles it and starts exactly the next item; still <= `max` running |
| | crash between "child enqueued" and "instance marked dispatched" | next pass finds the same child by its deterministic key (`replayed`), no second child |
| | crash after expand, before dispatch; expand twice | same 4 rows, dispatch continues |
| | driven to the end through repeated restarts | every item exactly once, 5 child jobs for 5 items |
| Cancel / deadline | owner cancel mid-fan-out | running children get cancel requests, unstarted items SKIPPED, run CANCELLED only after the workers confirmed |
| | run deadline passed | same stop, run FAILED `deadline_exceeded` |

## 5. Commands and results

All with `. scratch-jobnet/env.sh` (PATH, `CARGO_TARGET_DIR=/Volumes/Backup/projects/aip/cl/target-jobnet`, `CARGO_INCREMENTAL=0`, `TMPDIR=/Volumes/Backup/projects/aip/cl/tmp/jobnet`, DSN `host=127.0.0.1 port=55811 dbname=aip_test_jobnet user=runner`), `-j 2`:

| Command | Result |
|---|---|
| `cargo test -j 2 -p aip-execution` | exit 0; lib 183 passed; integration files all ok incl. `job_retry_matrix` 7, `workflow_each_store` 8, `jobs` 32, `workflow_store` 8, `job_redrive_eligibility` 1, `job_fairness` 7; ignored tests are live-provider tests (MinIO, brokers) |
| `cargo test -j 2 -p aip-service --test jobs_cli --test job_effects_cli --test job_unknown_guarantee_cli` | exit 0; 1 + 1 + 5 passed |
| `cargo test -j 2 -p aip-cli --test pg_effect_guard_http --test pg_bulk_bounds_http` | exit 0; 5 + 7 passed |
| `cargo test -j 2 --manifest-path spikes/spike-v6-transport/Cargo.toml --test job_retry --test workflow_jobs` | exit 0; 1 + 6 passed |
| `rustfmt --edition 2024 --check` on the four new files (repo `rustfmt.toml`) | clean after formatting |

(The three first logs were written by two overlapping launches of the same command, so lines are interleaved; every test binary printed `ok` and every command `exit=0`. The new test binaries were re-run on their own after formatting: 7, 8, 7, 5 passed.)

## 6. Findings and open decisions (nothing changed)

1. **failFast reports a generic code when a lower-index sibling was cancelled by the stop.** `failure_code` (`crates/aip-execution/src/workflow.rs`) returns the first FAILED-or-CANCELLED
   instance in declared order. With item 1 failing `WIRE.RULE_REFUSED` and sibling 0 cancelled because of it, the run ends `WIRE.JOB_FAILED`; the cause stays only on the failed
   step row. When the failed item has the lowest index, the run reports its own code. The documentation says only "fails" and does not name the code, so this is not a defect against documented behaviour;
   the test records the observation (accepts either code) and asserts the lowest-index case. Decision for the owner: whether the run code should prefer a FAILED instance over a CANCELLED one.
2. **One single-row `update` effect cannot be shared by two parents of one batch** (two invoices of one ledger, two seats of one show): the whole batch is refused `WIRE.EFFECT_TARGET_MISSING`.
   `spec/wire-errors.md` documents that code only for "more rows than `maxRows`" and `effect_child_parents` (code) also rejects a row claimed by two parents. The behaviour is safe
   (all-or-nothing, nothing left behind) and is recorded as a fact; it limits batch-approval designs that keep a shared counter. Decision for the owner: document it, or allow aggregation.
3. `Store::redrive` does not check the effect journal; the guard is in the CLI (`jobs retry`) plus `settlement_result` and Worker replay. Safe today (proved by the forced-redrive test); a future
   caller of `Store::redrive` other than the CLI would have to repeat the check.
4. An unclassified database error raised inside a bulk transaction (trigger) answers `WIRE.INTERNAL`; the batch is fully rolled back and the key stays reusable. Recorded, not judged.
5. Documentation says a negative or non-integer `afterMs` is ignored; at store level a negative value is clamped to 1 s (the transport decides before the store). Transport-level behaviour for negative values was not exercised (unverified).

## 7. NOT_RUN

- MySQL live for any case above; UUID wire for the bulk tests (decimal wire only).
- Python worker in my own service-level test (it ran only inside the existing `job_effects_cli` and `job_retry`).
- The transport's own coordinator for `each` (only the test-local copy here; the Worker-based `workflow_jobs` spike covers the real one for the cases it contains, not the edges above: list bound+1, max 1, global cap 16, restart between enqueue and mark, UNKNOWN child).
- Forcing `WIRE.WORKER_FAILED` (spawn failure) and `WIRE.DB_UNAVAILABLE` to observe the automatic retry; those two rows are source-read only.
- Multi-instance concurrency of two real coordinators on the same `each` run.
- Full workspace test, release gate, browser, live external providers.
