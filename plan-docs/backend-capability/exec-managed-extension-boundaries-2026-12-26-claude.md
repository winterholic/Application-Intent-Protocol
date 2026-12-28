# EXEC-03/06/08/09/11/12 managed extension execution boundaries, product path on PostgreSQL (2026-12-26)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Scope: canonical rows EXEC-03, EXEC-06, EXEC-08, EXEC-09, EXEC-11, EXEC-12 (EXEC-01 reviewed, no change). All rows stay IN_PROGRESS; no ledger, DONE count, support claim, release or production state changed. Tests only plus one documentation paragraph; no product behavior change.

Source SHAs: tests landed in f7838bb4, cdae6ad6, 1e74c62b, c8794ede, a3562285, 92b00b93 (main). Doc paragraph 7b239d0e. Environment: macOS arm64, Rust 1.98.1, PostgreSQL 17.11 disposable cluster (own data dir, port 55612, removed at the end), Node 26.9, default worker isolation (Seatbelt `MacSandbox`). Linux Bubblewrap evidence comes from the "Linux worker jobs" workflow dispatched on main (see below).

## Overlap check
PR #24 (EXEC-08 read HTTP refusal) was a draft with the native gate unrun. Its fixtures and assertions were applied cleanly to main (f7838bb4) after the native test passed; the PR received a comment and can be closed. EXEC-06 planner parity (7eaa628e, af9e93fd, same day) and EXEC-01/EXEC-08 worker protocol work (bdd755ce, c59334fe, 2026-12-25) were not repeated.

## What was added (all against a real PostgreSQL, real Node and Python workers, through `listen_with_managed`)
| Test (spikes/spike-v6-transport/tests) | IDs | What it proves |
| --- | --- | --- |
| `read_extensions.rs` (PR #24 content) | EXEC-08 | A declared read extension's business refusal, malformed refusal metadata, uncaught private exception and abrupt worker exit are separate envelopes (`EXTENSION_REJECTED` with appCode, `EXTENSION_ERROR`, `WORKER_FAILED` retry later), with requestId, exact key set, no private marker/path/traceback, and a later read still succeeds. 2 wires x 2 languages. |
| `job_ctx_capabilities.rs` | EXEC-03, EXEC-06 | See next section. |
| `shared_extension_module_two_apps.rs` | EXEC-09 | One module directory (top-level module plus a nested helper, Node and Python) serves two different app contracts; app A's grant lets it read (caller's rows only), app B's access list ends the run with `ACCESS_NOT_DECLARED` and no effect. A copy missing the nested dependency fails closed as `EXTENSION_ERROR`, one attempt, and the public status/result contain no path, file name or loader text. |
| `job_special_algorithm_isolation.rs` | EXEC-11, EXEC-12 | See below. |

### job_ctx_capabilities (EXEC-03 and EXEC-06)
- Offset pages and keyset (`after`) pages through `ctx.data.read` return the same visible rows in the declared order; the other owner's rows never appear. `ctx.data.aggregate` resolves to `{value}` (sum 915; null on an empty population). The aggregate, the read policy and the transition all apply the job principal's rules. Field policy (`WIRE.FIELD_NOT_EXPOSED`) and budget (`WIRE.ROWS_EXCEEDED`, limit 4 > rows 3) are catchable by the extension; one granted transition commits exactly one journal receipt, reads leave none.
- Host-owned refusals end the whole run regardless of `catch`: undeclared resource read `WIRE.ACCESS_NOT_DECLARED`; aggregate smuggled into a read grant and an over-long write key `WIRE.BAD_VALUE`. No effect rows are written. (Both are in `fatal_job_host_error`; documented in MANAGED-EXECUTION.md by 7b239d0e.)
- One named predicate `working` (body defined once, asserted from the source text) guards: row reads, a public transition, a standalone aggregate `sourceAccess`, a synchronous operation `allow`, and a durable job `allow`. A suspended actor gets zero rows, `ACCESS_DENIED` (aggregate, operation, enqueue) and `MISSING_TARGET` (apply) with no data change; flipping the one database column admits the same actor on all five paths and flipping back refuses all five again. Mutation check: changing the job `allow` to `actor != null` makes the test fail.
- A declared `check` refuses a direct `/apply` and a job `ctx.data.apply` with the same code, writes nothing, the job (which catches it) still succeeds, and a legal value commits through both paths.

### job_special_algorithm_isolation (EXEC-11 and EXEC-12, representative pure numeric kernel)
- The same deterministic kernel (MINSTD, 100000 rounds) gives the identical value in Node and Python and equals an independent Rust computation.
- Escape attempts judged from the host side: the host secret file outside the extension directory is not read (`leaked` empty), no connection reaches a host listener (accepted count 0), and the file the worker tried to write does not exist on the host. Under Seatbelt the worker's own write also fails; under Bubblewrap it writes a private scratch that never reaches the host (first CI run, a3562285, showed `wrote:true` with an empty host, so the test no longer treats the worker's claim as an oracle).
- Six runaway (`for(;;){}` / `while True`) runs queued beyond the worker slots all reach FAILED (`attempts_exhausted` or the run-level `deadline_exceeded`, at most 3 attempts), outputs null, no host path in the public status; afterwards a normal run succeeds, and after server shutdown `pgrep -f <unique extension dir>` finds no worker process.

## Commands and raw results (local, macOS, final tree a3562285)
```
export PATH="$HOME/.cargo/bin:$PATH" CARGO_TARGET_DIR=/Volumes/Backup/projects/aip/aip-target CARGO_INCREMENTAL=0
export AIP_TEST_DATABASE_URL="host=127.0.0.1 port=55612 dbname=aip_test_ci user=runner" AIP_TEST_ADMIN_URL="host=127.0.0.1 port=55612 dbname=postgres user=runner"
cargo test --locked --test job_ctx_capabilities --test shared_extension_module_two_apps --test job_special_algorithm_isolation --test read_extensions --test write_extension_dx_http --test job_data   (in spikes/spike-v6-transport)
test job_ctx_data_obeys_grants_budgets_and_the_shared_named_rule ... ok            test result: ok. 1 passed ... finished in 4.70s
test a_numeric_algorithm_job_stays_inside_its_sandbox_and_a_runaway_loop_is_ended_cleanly ... ok   finished in 19.56s
test read_extensions_cross_http_auth_contract_wire_and_worker_boundaries ... ok    finished in 14.91s
test one_extension_module_serves_two_apps_with_each_apps_own_grants ... ok         finished in 2.14s
test string_key_causes_and_business_rejection_over_http ... ok (write_extension_dx_http 3/3)
test durable_jobs_read_and_apply_business_data_with_principal_policies_and_atomic_journal ... ok (job_data 2/2, unchanged)
cargo clippy --locked --test <each new test> -- -D warnings   -> Finished (no warnings)
rustfmt --edition 2021 --check on the new tests -> clean
```
Linux Bubblewrap, GitHub Actions "Linux worker jobs", workflow_dispatch on main:
- Run 51920493445 at 65bbf4b0: conclusion success. In that run `job_ctx_capabilities` (first version), `read_extensions` (PR #24 content) and `write_extension_dx_http` passed under Bubblewrap (`test job_ctx_data_obeys_grants_budgets_and_the_shared_named_rule ... ok`, `test read_extensions_cross_http_auth_contract_wire_and_worker_boundaries ... ok`, `test string_key_causes_and_business_rejection_over_http ... ok`).
- Run 51921313066 at a3562285: step "Run extension capability, shared-module and failure-shape tests under Bubblewrap": job_ctx_capabilities (with the check case), read_extensions, shared_extension_module_two_apps and write_extension_dx_http `ok`; job_special_algorithm_isolation FAILED on the worker-claim assertion `wrote == false` (`{"connected":false,"kernel":50071907,"leaked":"","wrote":true}`), a test-oracle defect, not a sandbox escape (leak empty, connection refused). Fixed in 92b00b93 by judging writes from the host only.
- Run 51922797555 at 92b00b93: the step "Run extension capability, shared-module and failure-shape tests under Bubblewrap" passed completely: job_ctx_capabilities 1/1 (3.51s), job_special_algorithm_isolation 1/1 (19.06s), read_extensions 1/1 (9.98s), shared_extension_module_two_apps 1/1 (1.58s), write_extension_dx_http 3/3 (1.35s). The run as a whole concluded failure only at the unrelated step "Revalidate historical application evidence (retired; not current proof) core, CLI and search consistency on main" (not part of this package, not investigated).
- Run 51923080446 (Linux cgroup v2) at 92b00b93: success; `delegated_cgroup_v2_applies_limits_and_contains_a_worker_when_configured ... ok` and `delegated_cgroup_v2_enforces_limits_and_drop_cleans_descendants ... ok` (unchanged worker-level tests, recorded for EXEC-11 context).

## Findings and decision memos (no new public DSL, wire, fingerprint, ABI or authorization model was introduced)
1. Nested module files are not pinned (EXEC-09). `durable::bundle` (and the MySQL twin in `crates/aip-service/src/mysql_jobs.rs`) hashes only top-level `*.mjs`/`*.py`. A change to a nested helper (`lib/math.mjs`, `pylib/mathx.py`) is not reported as `WIRE.IMPLEMENTATION_CHANGED`, so a retry can run different bytes than the attempt that was enqueued. Options: (a) document and keep (today); (b) hash files below the extension directory recursively with the existing 32 MiB bound and bump the salt `aip-managed-execution/1` to `/2`; (c) require a lock manifest. Recommendation: (b). Impact: the implementation digest value changes once, so in-flight durable jobs at the upgrade moment fail once with `IMPLEMENTATION_CHANGED`; that needs an owner decision because it touches stored lease data and a fingerprint-like value. I did not change it. Test pins nothing about this limit.
2. Python siblings cannot be imported normally (EXEC-09). The worker runs with `-P`, so `from pkg import x` fails (observed `EXTENSION_ERROR`); the historical application evidence (retired; not current proof) extensions load siblings by file path with `importlib.util.spec_from_file_location`, which the new fixture also uses. Options: keep the documented pattern and add it to MANAGED-EXECUTION.md, or add the extension directory to `sys.path` in `worker.py`. The second changes the ABI surface and the worker digest, so it is an owner decision. Recommendation: document first, decide on `sys.path` together with item 1.
3. ABI negotiation (EXEC-01) stays under OI-X2. `worker_abi_digest()` already folds the whole Node and Python worker source into the implementation digest, so any ABI-visible edit is detected for in-flight jobs. A versioned ABI field is a new public surface; not introduced.
4. `ctx.data.read` pagination (EXEC-03). The response carries only `rows`; the test shows offset and keyset paging work without a continuation envelope, deriving `after` from the last row. Recommendation: document (done) and do not add an envelope or streaming API unless a real app needs more than the declared budget per page.
5. Host-fatal codes (EXEC-08). A job cannot catch `ACCESS_NOT_DECLARED` or `BAD_VALUE` from the host. This is existing, documented-now behavior; it differs from field-policy and budget refusals, which are catchable. No change proposed.
6. EXEC-12 packages: a representative pure-stdlib kernel was run. A real third-party package (numpy, onnx, image libraries) needs its site-packages visible read-only inside Seatbelt/Bubblewrap (`worker_launch.read_only_paths`, `runtime_executable`) and an integrity story (item 1 plus the EXEC-09 lock checks). Not exercised here: no such package is installed on this machine and the Linux CI image was not extended.

## Not verified (stays open)
- MySQL/MariaDB parity of every case above (`mysql_jobs.rs` shares the converters; no MySQL available here).
- Real cgroup memory/CPU/pids limits with a memory-bomb algorithm (delegated cgroup v2 unit tests exist in `spike-v4-worker`; `cgroup.yml` was not re-dispatched by this work), network egress allow-list for a package that legitimately needs it, and committed-outcome recovery with a worker killed mid-commit (JOB/RUN evidence owns that).
- Managed write-extension (sync) variants of the shared-rule and shared-module cases; only job, read, aggregate, operation and public apply paths were run.
- Nothing here changes acceptance status; EXEC-01/03/06/08/09/11/12 remain IN_PROGRESS.
