# CL-JOBFIX: job follow-ups, real-Worker backoff proof, stalled outbox visibility (2027-01-02)

Branch `cl-jobfix` (rebased on origin/main `e6a1cbf7`). Not pushed. No checklist state changed. Own PG17 cluster, port 55811, removed at the end.

## What was kept, what was dropped

| Item | Result |
|---|---|
| Follow-ups (a)-(d) | **Kept**, commit `44869a85`. |
| D-7 A configurable backoff | **Dropped my implementation.** Dot shipped it first (`13e787f4`, `job_backoff.rs`, `job_backoffs` map). Their keys and shapes are the contract. I kept only the missing **real Node and Python Worker proof** (`spikes/spike-v6-transport/tests/job_backoff.rs`, commit `8d4a0d67`); the candidate evidence recorded Worker as NOT_RUN. My version is preserved on local branch `cl-jobfix-mine-d7d8` (backup, not part of the result). |
| D-8 A `effects list --lookup` | **Dropped my implementation.** Dot shipped it first (same commit). Nothing of mine kept. |
| D-8b declarative status retry | **Not implemented** (see "Remaining"). |
| D-9 B stalled topic visibility | **Done**, commit `29d9bb99`. |

## Choices

1. **failFast root cause.** The run error is the failed instance's code. `failure_code` looks for FAILED first, then CANCELLED, so a lower-index sibling cancelled by the stop no longer hides the cause. `EFFECT_UNKNOWN` still comes first; `JOB_FAILED` only when there are only cancels. Two tests that pinned `WIRE.JOB_FAILED` for a denied child were updated (`workflows_admission_tests.rs`, `workflow_failfast_admission.rs`); they asserted the old behaviour.
2. **Redrive guard.** `Store::redrive` refuses with the new `Redrive::UnresolvedEffect` when the journal has an unresolved effect. The predicate `PG_UNSETTLED_EFFECT` moved into `aip-execution::durable_lifecycle` so the CLI, the transport and the store read one definition (`relational_jobs::PG_UNSETTLED_EFFECT` is an alias). The check runs after the eligibility refusals, under the row lock the redrive already holds, and maps to the existing `WIRE.EFFECT_UNKNOWN`. PostgreSQL store only; the MySQL store does not have it (it still relies on the operator command check). Two tests that pinned "store redrive of an UNKNOWN effect → Queued" now assert `UnresolvedEffect` (`job_retry_matrix` retry_reclaim, `job_unknown_guarantee_cli` forced redrive, which now requeues by SQL to keep the replay-never-resends proof). New table-driven test compares the store with the operator command over 10 journal shapes.
3. **EFFECT_TARGET_MISSING** text (and `spec/wire-errors.md`) now also names two parents of one batch updating the same single-row target.
4. **afterMs doc.** Negative, non-integer and over 2^53-1 values are dropped at the worker boundary, so the default backoff applies; the Store API clamps a negative value to 1 s for direct callers only. Verified at transport level for both runtimes (`spikes/spike-v4-worker/tests/python_frame_limit.py`, `retry_negative` fixture).
5. **D-9 B.** No delivery change, no schema change, no dead marker.
   - Metric `aip_outbox_route_failures_total{topic,code}`: counts relay ticks in which a topic could not turn its rows into jobs. Labels are the configured topic (bounded, sanitized) and a known wire code only. Counted on both PostgreSQL and MySQL relays.
   - CLI `aip service jobs --config <f> outbox [--stalled-after-seconds 300]`, read-only (`READ ONLY` transaction): per configured handler the rows with no dispatch record (the relay's own predicate), the oldest age, `stalled` when the oldest waiting row is at least the threshold (1..2592000). Topics with no handler are not reported (kept by design). `OUTBOX_UNAVAILABLE` when handlers are configured but the dispatch table is missing (not a misleading zero). MySQL refuses with `OUTBOX_UNSUPPORTED` and points at the metric; I did not ship an unverified MySQL query.
   - Placed in the `jobs` command group next to `list`, `retry` and `effects`; new logic in the new file `crates/aip-service/src/outbox_status.rs`.

## Hot-file edits (exact places)

- `crates/aip-service/src/lib.rs`: `enum Jobs` (+`Outbox` variant), `mod outbox_status;`, one dispatch arm in the command `match`, one placeholder arm in `jobs()`, one arm in the `Jobs::Retry` result mapping (`UnresolvedEffect`, commit 1).
- `engine/aip-transport/src/durable.rs`: one line in `relay_outbox` (counts the failed route).
- `engine/aip-transport/src/relational_jobs.rs`: `PG_UNSETTLED_EFFECT` alias (commit 1), `observe_outbox_route_failure`.
- `engine/aip-transport/src/metrics.rs`: counter, `render()` block, unit test.
- `crates/aip-service/src/mysql_jobs.rs`: one line in the outbox relay; `mysql_effects.rs`: `Jobs::Outbox` refusal, `Redrive::UnresolvedEffect` arm.
- `crates/aip-cli/src/operator_codes.rs`: 4 explained codes (`BAD_OUTBOX_QUERY`, `OUTBOX_STATUS_FAILED`, `OUTBOX_UNAVAILABLE`, `OUTBOX_UNSUPPORTED`).

## Verification (all with `-j 2`, own PG17 cluster 55811, user `runner`)

Commands are `cargo test -j 2 ...` with `CARGO_TARGET_DIR=/Volumes/Backup/projects/aip/cl/target-jobnet`, `AIP_TEST_DATABASE_URL="host=127.0.0.1 port=55811 dbname=aip_test_jobnet user=runner"`.

After the final rebase on `e6a1cbf7`:

| Command | Result |
|---|---|
| `-p aip-service --test jobs_cli --test job_effects_cli --test job_unknown_guarantee_cli --test jobs_outbox_cli` | 1 + 3 + 5 + 2 passed |
| `-p aip-execution --test job_retry_matrix --test workflow_each_store --test job_backoff_policy --test job_redrive_eligibility` | 8 + 8 + 3 + 1 passed |
| `-p aip-cli --test error_codes --test codes --test preflight --test contract_golden --test reference_docs` | 6 + 11 + 15 + 4 + 1 passed |

Before the final rebase (same code, base `1c00de00`):

| Command | Result |
|---|---|
| `-p aip-execution` (whole package) | every target ok, 0 failed (lib 202) |
| spike-v6 `--lib --test job_retry --test workflow_jobs --test job_backoff --test workflow_failfast_admission --test outbox --test outbox_stalled --test metrics` | lib 276, job_retry 1, workflow_jobs 6, job_backoff 1, failfast 1, outbox 1, outbox_stalled 1, metrics ok; 0 failed. Real Node and Python Workers ran. |
| `python3 -I` `WorkerJsonParityTest` of `python_frame_limit.py` | passed (afterMs negative, both runtimes) |
| `cargo check -p aip-cli --features mysql` | ok (MySQL compile only) |
| clippy on touched crates, rustfmt on new and touched files | no new warnings in my files; rustfmt clean for my hunks (`metrics.rs` has 3 older diffs outside my lines) |

Mutation checks (each restored): removing the backoff map from the Worker test fails it (`three attempts took 3.74 s`); removing the `observe_outbox_route_failure` call fails `outbox_stalled`.

## Tests that pinned old behaviour (updated, recorded)

`workflows_admission_tests.rs` and `workflow_failfast_admission.rs` (`JOB_FAILED` → `WIRE.ACCESS_DENIED`), `job_retry_matrix` retry_reclaim and `job_unknown_guarantee_cli` forced redrive (store redrive of an UNKNOWN effect).

## NOT_RUN

- Live MySQL: the MySQL relay metric line, the `Jobs::Outbox` refusal and the MySQL side of every item (compile only).
- MySQL `Store::redrive` unresolved-effect guard: not implemented.
- The spike-v6 target list above was not re-run after the last rebase onto `e6a1cbf7` (only the regression set in the first table was).
- Whole `python_frame_limit.py` (only the parity class was run).
- No full workspace test, no release gate.

## Remaining: D-8b declarative status retry (design ready, not started)

Why it is not small: a provider answer such as 429 or 503 is today journaled as SUCCEEDED and replayed forever (`job_breaker` pins this), so a job cannot retry the provider call even if the extension throws `retryLater`. D-8b needs a shared classifier change, a new journal marker and a retry-wait hint in both adapters.

Recommended design (service config placement, additive, default off):
1. `workers.integrations[].retry {statuses: [..], honor_retry_after: bool}` in `IntegrationConfig` (new file for the struct and validation; statuses limited to 408, 425, 429, 500, 502, 503, 504; at most 8, distinct). Delivered to the broker through a `Broker::with_status_retry` builder like `with_egress_limits`, so no `EndpointConfig` literal changes. Not part of the integration fingerprint.
2. In both `http` effect branches (`durable.rs` and `mysql_jobs.rs`): when the provider responded with a declared status, journal `FAILED {"code":"WIRE.INTEGRATION_RETRY_STATUS","retryableHttp":true}` (same digest, so a later attempt resends under the same idempotency key) instead of SUCCEEDED, return that code to the extension, and add it to `retryable_http_journal_result` and the wire-code table. Lost responses stay UNKNOWN, as today.
3. The job retries because `retryable()` gains the code; the wait is the provider `Retry-After` carried by a host-side hint (not through the Workers, which only forward `afterMs` from `retryLater`), bounded by the existing 1 s to 1 h clamp and the run deadline.
4. Tests: controlled provider stub (429 + Retry-After retried with the provider wait; 503 on a non-declared integration untouched; lost response stays UNKNOWN; same idempotency key each attempt); interpretation-registry rows and docs.

Other open points: MySQL parity of the redrive guard and of `jobs outbox`; the redrive budget (`redrive_budget`) in Dot's backoff path was not changed by me.

## Pre-existing notes

Before `8f3e4d75` `aip-cli --test error_codes` failed for codes without explanations; it passes on the current base.
