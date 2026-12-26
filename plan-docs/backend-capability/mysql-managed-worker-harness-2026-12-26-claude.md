# MySQL managed-worker harness: nested recovery, two instances, job ctx.data (2026-12-26, claude)

Scope: closes the "Remaining" items of `mysql-parity-2026-12-26-claude.md` (MySQL nested-job recovery, two-instance sharing and the `ctx.data` matrix with real workers). `product/SUPPORT.md` still keeps MySQL outside the 1.0 support range (durable job: PostgreSQL job store only); nothing here changes a support classification, ledger or count. No new DSL, wire field or schema migration. One product fix (below) was found by the harness.

## Harness
`crates/aip-cli/tests/mysql_worker_harness/mod.rs`, used by two ignored live suites (`required-features = ["mysql"]`, run with `-- --ignored --test-threads=1` and `AIP_TEST_MYSQL_URL` pointing at a run-owned MySQL 8.4).

It is the product path, nothing in-process or scripted: `aip service adopt-external` (plan, then `--apply <digest>`), `principal bind`, then the real `aip service serve` process with a real Node or Python worker under the platform default isolation (Seatbelt on macOS, Bubblewrap on Linux), JWKS-verified bearer tokens, the contract fingerprint from the listening event.
- Host crash is a real SIGKILL of the service's process group (service and workers). Two instances are two processes on one meta schema.
- `FaultProxy` is a MySQL wire-protocol relay (`sslmode=disable`). It tracks prepared-statement ids per connection, waits until a connection executes the statement whose text contains a needle, then either drops the OK of the next `COMMIT` after the server committed (`DropAck`) or never forwards the `COMMIT` (`Withhold`). It fires once.
- Safety: only schemas and a DML-only runtime account that the harness itself created (names carry pid and counter); the admin URL must pass `validate_mysql_admin_url` (loopback, dedicated high port). The harness copies the `aip` binary into its temp dir, because a shared cargo target directory can be rebuilt without the `mysql` feature by another build while a suite runs (seen twice as `DB_ADAPTER_FEATURE_DISABLED` during development).

Definitions and worker files are the PostgreSQL suites' own (`spikes/spike-v6-transport/tests/fixtures/nested-recovery*`, `job-ctx*`), included by path, so both adapters run one contract. The only edit is `actor principal` to a mapped `Member` actor (adoption needs a mapped actor resource), and `"wire": "safe"` so ids stay numbers as in the PostgreSQL tests.

## What was ported
`crates/aip-cli/tests/mysql_managed_jobs.rs` (11 tests, Node and Python each):

| PostgreSQL test | MySQL result |
|---|---|
| `fresh_nested_launch_failure_is_retried_once_under_the_same_journal_entry` | `nested_launch_failure_is_retried_once_or_recorded_as_a_plain_failure_and_never_runs_twice`. The service config cannot turn the OS sandbox off, so the PostgreSQL suite's unwrapped spawn failure is not producible. Under the sandbox a vanished runtime is a wrapper exit, which cannot prove the worker never saw an invoke: macOS recorded a plain `{"code":"WIRE.WORKER_FAILED"}` (no retry marker), later attempts replay it and the child body never runs. The test asserts both safe outcomes in full (marker present: one retry, body once on attempt 2; absent: replayed failure, body never runs) and that the body never runs while the runtime is missing. Which branch Linux takes is stated in the CI section. |
| `crashed_managed_child_is_not_executed_again_by_later_attempts` | same assertions, passes |
| `pending_nested_intent_resumes_after_host_restart_without_repeating_child_effects` | same, with SIGKILL of the group instead of `drop(server)`; PENDING child row resumed under the same effect key and request digest, one effect |
| `reused_nested_key_with_changed_input_is_refused_without_running_the_child` | same |
| `nested_child_ends_commit_unknown_when_its_journal_commit_ack_is_lost` / `..._never_reaches_postgres` | `..._ack_is_lost` / `..._never_reaches_mysql` through `FaultProxy`: `WIRE.COMMIT_UNKNOWN`, attempt 1, child row SUCCEEDED (ack lost) or PENDING (COMMIT withheld), body ran once |
| `nested_fan_out_collects_ordered_results_and_replays_them_without_rerunning_children` | same (journal rows found by computed effect key: MySQL keys are digests, PostgreSQL's are readable paths) |
| `two_instances_share_one_queue_within_their_summed_job_caps` | same (`limits.jobs` 2 per instance, peak 3 or 4, both instances claim, attempt 1 each) |
| `surviving_instance_reclaims_jobs_leased_by_a_dead_instance` | same (SIGKILL of instance A, leases expired with `UTC_TIMESTAMP(6)`, new epoch 2, B's own jobs untouched) |
| new | `concurrent_first_effects_of_different_jobs_do_not_deadlock_on_the_journal` (the regression of the product fix) |

`crates/aip-cli/tests/mysql_job_ctx_capabilities.rs` (1 test, both languages), twin of `job_ctx_capabilities.rs`: offset and keyset paging over the caller's own rows in declared order, `openSeq` aggregate (915), the one granted `Ticket.close` and its single journal receipt, field-policy refusal `WIRE.FIELD_NOT_EXPOSED`, budget refusal `WIRE.ROWS_EXCEEDED`, host-fatal `peek`/`unkeyed` (`WIRE.ACCESS_NOT_DECLARED`, `WIRE.BAD_VALUE`, no journal row), the declared `check` refusing a direct `/apply` and the job's `ctx.data.apply` with the same code, a legal rename through both, and the named rule `working` flipped by the database over the paths below.
- Named rule on MySQL covers four paths: row read, standalone aggregate, `/apply`, and job enqueue. The fifth PostgreSQL path, the synchronous `operation read` over `/operation`, is refused by name for every caller with `WIRE.ADAPTER_UNSUPPORTED` (`spike-v6-transport/src/relational.rs`: only `/read`, `/apply`, `/status` are served). The test asserts that refusal and the absence of any output, in both rule states. The refusal is now written in `plan-docs/porting/MYSQL-ADAPTER-CONTRACT.md`.
- Not ported: PostgreSQL-only mechanics with no MySQL counterpart (OTLP spans of `JOB`/`EFFECT`, already documented as absent; the PostgreSQL fault proxy statement text).

## Product defect found and fixed
`crates/aip-service/src/mysql_jobs.rs`, `JobHost::dispatch`. Job effect transactions run at SERIALIZABLE (`begin_fenced_write_transaction(.., true)`). The journal read `SELECT ... FROM aip_effects WHERE run_id=? AND effect_key=?` of a missing key took a shared next-key lock on the gap (supremum), and the later `INSERT ... 'PENDING'` of two jobs at once each waited for the other's gap lock: `LATEST DETECTED DEADLOCK` named the two `INSERT INTO aip_effects` statements (`lock mode S` held on `supremum`, `X insert intention waiting`). MySQL rolled one back, the host mapped it to `WIRE.DB_UNAVAILABLE` and the job lost an attempt (`mysql_job_attempt_finished ... "code":"WIRE.DB_UNAVAILABLE"`, attempt 2). It showed as roughly one failure in six runs of the two-instance case, and it needs only two jobs journaling a first effect together (the default cap is two per instance).
Fix: insert the intent first and absorb only duplicate key (1062), then read the stored row as before. Insert-intention locks do not conflict with each other. Every other error still fails the call (this is not `INSERT IGNORE`, which the old comment rejected), the replay, mismatch and retry-marker branches are untouched, and the ordering relative to external effects is unchanged (the intent was already committed before any outbound call).
An earlier attempt with `ON DUPLICATE KEY UPDATE` was wrong and is not in the commit: `mysql_async` connects with `CLIENT_FOUND_ROWS`, so an unchanged duplicate reports one affected row like a real insert, and ten existing live tests failed with `WIRE.EFFECT_UNKNOWN`.
Mutation check: with the fix removed, `concurrent_first_effects_of_different_jobs_do_not_deadlock_on_the_journal` fails 2 of 2 (`job 1 lost an attempt to a journal deadlock ... "attempt":2`); with it, 3 of 3 pass.

## Verification
Local macOS (Seatbelt), Docker `mysql:8.4` (`aip-claude-mysqlwk-mysql`, loopback port 34636, tmpfs data dir, removed at the end), own PostgreSQL 17 only for the build script's required env:
```
cargo test -p aip-cli --features mysql --test mysql_managed_jobs --test mysql_job_ctx_capabilities -- --ignored --test-threads=1
test result: ok. 1 passed; 0 failed ...  (mysql_job_ctx_capabilities, 12.22s)
test result: ok. 10 passed; 0 failed ... (mysql_managed_jobs, 110.05s; the launch test was reworded afterwards and re-run alone: ok. 1 passed)
cargo test -p aip-service --features mysql --lib -- --ignored --exact <each of the 10 live mysql_jobs tests>
all 10: test result: ok. 1 passed (the database-contracts.yml list, run one process each as CI does)
cargo clippy -p aip-cli -p aip-service --features aip-cli/mysql,aip-service/mysql --tests -> no warnings; rustfmt clean
```
Two-instance case repeated after the fix: 6 of 6 valid runs passed (two further runs were invalid because another build had replaced the shared `aip` binary with a build without the `mysql` feature, which is why the harness now copies the binary).

## CI
Workflow `worker-jobs-linux.yml`, new job `mysql-managed-workers` (mysql:8.4 service on 127.0.0.1:34393, Node 26, Bubblewrap with the scoped AppArmor profile, one step per suite, step timeouts) and a `mysql_workers_only` dispatch input that skips the other jobs. All runs are `workflow_dispatch` on main.

| Run | Head | Result |
|---|---|---|
| `51934530745` | `697127ac` | cancelled by me after 22 minutes: the first test finished and the suite then hung. The shared `kill` helper used `/bin/kill -KILL -<pgid>` with an unbounded `wait`. The worker-jobs job of that run: success. |
| `51934554499` (`database-contracts.yml`) | `697127ac` | success (`mysql-and-mariadb-fences`, `postgres-runtime-role`; it contains the 10 live `mysql_jobs` tests that exercise the fixed journal path) |
| `51937666113` | `1b91f099` | failure: 9 of 10 passed on Linux; the launch-failure case could not start its server (`Linux worker cannot mount a broad host directory: /tmp`: Bubblewrap mounts the grandparent of a custom runtime) |
| `51938517953` | `c55504cc` | success: `test result: ok. 10 passed` (`mysql_managed_jobs`), `test result: ok. 1 passed` (`mysql_job_ctx_capabilities`) |

Linux behaviour of the launch-failure case under Bubblewrap, from the run log: attempts 1, 2 and 3 all end `WIRE.WORKER_FAILED` for both Node and Python, and the test's plain-failure branch passed, so on Linux too the child is a recorded plain failure that is replayed and never runs (the same as macOS). The runtime there is a copied `node` and a venv for Python under their own directory.
(Another agent's later commit added a managed-workflow step to this same job; it ran in the same job and passed in run `51938517953`. It is not part of this work.)

## Remaining
- The harness uses plaintext loopback MySQL (the proxy must read the protocol); TLS paths are covered by `mysql_fence_verification`, not here.
- Heartbeat/stall faults and cancellation of nested children on MySQL are not ported (the PostgreSQL suites that cover them are separate files: `durable_cancel_settlement`, `job_heartbeat`).
- Other S-lock-then-insert pairs on MySQL (events, messages, files) were not seen deadlocking under the burst test; no change made there.
