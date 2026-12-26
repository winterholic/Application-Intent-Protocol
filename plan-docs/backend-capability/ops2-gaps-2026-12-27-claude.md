# OPS gap closure, second pass: OPS-01, OPS-09, OPS-11 (2026-12-27)

Scope: the "Unmet remainder" of `opsgap-gaps-2026-12-27-claude.md` for OPS-01 (writes, jobs, five forms, MySQL), OPS-11 (MySQL) and OPS-09 (MySQL, network partition). This file records evidence only and changes no ledger. Decisions: `plan-docs/decisions/OPS-01-writes-jobs-coexistence-2026-12-27-claude.md`, `plan-docs/decisions/OPS-11-rollout-gates-mysql-2026-12-27-claude.md`. Operator docs: `product/OPERATIONS.md`.

Commits (all on main): `0ed8c003` (OPS-11 MySQL), `04e4772e`, `d11236d6`, `85b135b5` (OPS-09 MySQL and a feature-gate build fix), `a85da085` (OPS-09 PostgreSQL partition), `fce61d0d` (CI for those), `7f54c108` (OPS-01 writes, jobs, five forms, MySQL; includes a clippy fix in `mysql_ops09_resilience.rs`), `400ed7d1` (decisions and docs), `376c0777` (rustfmt of two files that other work left unformatted, needed by the CI format step).

## OPS-11 rollout gates on MySQL

Criterion: configuration and rollout switches with auditable change history, restrict-only, validated, convergent across instances, on MySQL with the same semantics as PostgreSQL.

Met.
- Rollout state machine and gate evaluation are shared; storage is behind `RolloutStore` (PostgreSQL moved behind it unchanged, MySQL in `crates/aip-service/src/mysql_rollout.rs`). Append-only history by triggers, compare-and-set append under `GET_LOCK`.
- Test: `crates/aip-cli/tests/mysql_rollout_gates.rs::gates_converge_across_instances_restrict_only_and_fail_closed_on_mysql` (two instances, cohort percent, kill switch for operation, extension and job, restrict-only against policy, stale/tamper/shrink/fork fail closed, append-only, restricted runtime role).
- Command: `cargo test -p aip-cli --features mysql --test mysql_rollout_gates -- --ignored --nocapture --test-threads=1` gave `test result: ok. 1 passed; 0 failed; ... finished in 12.52s`.
- Limit: TRUNCATE and DROP cannot be blocked by a trigger in MySQL; they are denied to the runtime role by grants, and a migration-role holder can empty the table (instances that saw a generation then fail closed as "shrunk").

## OPS-09 MySQL resilience and PostgreSQL network partition

Criterion: documented behavior under pool pressure, overload, a killed worker, loss of an instance and a database network fault, measured.

Met.
- MySQL test `crates/aip-cli/tests/mysql_ops09_resilience.rs::the_managed_path_survives_pool_pressure_overload_a_killed_worker_and_a_lost_instance_on_mysql`. Last local run (`... --test mysql_ops09_resilience -- --ignored --nocapture --test-threads=1`): `ok. 1 passed ... finished in 34.61s`.
  - Pool sweep (8 clients, 480 requests): pool_max 1 gives 129.8 req/s (peak connections 1), 4 gives 304.8 req/s, 16 gives 368.0 req/s (peak 10). Earlier run: 127, 299, 395.
  - Overload: 24 sent, 1 admitted, 20 `WIRE.WORKER_BUSY`, 3 typed retryable `WIRE.CONFLICT` (`extension_slots` is fixed at 4); finding: concurrent independent write-extension transactions on MySQL may surface retryable `WIRE.CONFLICT`.
  - Killed worker: the job ends `SUCCEEDED` on attempt 2.
  - Lost instance: 2 instances, 32 jobs, 4 taken over, no duplicate effects.
  - Memory: 1200 requests, RSS 43632 KiB warm to 44432 KiB end (growth 800 KiB).
- PostgreSQL partition test `product/tests/ops09-network-partition.test.mjs` (toxiproxy 2.12.0 between service and PostgreSQL): blackhole (slowest about 5 s), reset and closed connection all return typed `WIRE.DB_UNAVAILABLE`; after removing the fault, a replay of the in-flight write with the same key is applied exactly once.

## OPS-01 contract version coexistence for writes and jobs, five forms, MySQL

Criterion: coexistence extends to writes and durable job enqueue where compatibility of input and effect is proven, refuses otherwise with a typed code; manifests from all five authoring forms; MySQL.

Met for the surface below; the not-supported surface is listed and refused.
- Proof of compatibility: only pairs with identical non-operation facts, byte-identical existing operations, and additions limited to effect-none reads or durable jobs (`additive_operation_pair_scoped`). Unit tests: `cargo test --manifest-path spikes/spike-v5-sdk/Cargo.toml --lib compatibility` printed `13 passed`.
- Typed refusal `WIRE.COMPAT_UNSUPPORTED` (registered in `wire_codes.rs`, `spec/wire-errors.md`, both SDKs). `cargo test --test wire_codes` in `spikes/spike-v6-transport`: `11 passed`.
- Five forms: `product/tests/compat-coexistence.test.mjs` test 1 plans all 25 (old form, new form) combinations of `.aip`, `.e.ts`, `.e.py`, `.h.ts`, `.h.py` and gets one fingerprint pair; a read-only plan of two `.aip` files still writes manifest version 1.
- PostgreSQL live services, both directions (test 2): catalog, resource read, apply with replay across versions, status, idempotency mismatch, create plus bundle, write extension replay, row policy parity for a second principal, job enqueue/status/result; refusals (unlisted transition, partial bundle, unlisted job, `/extension`, stream) are typed with no side effect; anonymous, unknown fingerprint, missing pin and delegated calls keep `CONTRACT_MISMATCH` or `CONTRACT_REQUIRED`; the deployment fence still answers `DEPLOYMENT_CHANGED`.
- SDKs (test 3): `connectCompatibility` and `connect_compatibility` against live services, with local refusal of unlisted calls (`WIRE.NOT_EXPOSED`). Test 4: a version 1 manifest still refuses writes and jobs with the ordinary mismatch.
- Mutation control: weakening the bundle check from "all steps listed" to "any step listed" made the partial-bundle assertion fail; the check was restored.
- MySQL live test `crates/aip-cli/tests/mysql_compat_coexistence.rs::adjacent_versions_answer_writes_and_jobs_on_mysql_only_as_listed`: old as `.aip`, new as `.e.ts`, two instances of the new version, both directions, replay across instances, a scope mismatch and a different pair refuse to start (`COMPAT_CONFIG`). Last local run: `ok. 1 passed ... finished in 9.95s`.
- Commands (local, PostgreSQL 17 on port 55650, MySQL 8.4): `AIP_BIN=<built aip> node --test --test-concurrency=1 product/tests/compat-routing.test.mjs product/tests/compat-coexistence.test.mjs` gave 7 passing tests, 0 failing; `node --test product/tests/sdk-parity-matrix.test.mjs` 6 pass; Python `python_sdk_compatibility_reads_test.py` OK.

Not supported (refused, documented): `/extension`, `/operation/stream`, files, events, messages, RAG, objects and websockets between versions; MySQL has no `/operation` route so MySQL manifests cover resource reads, writes, write extensions and jobs; a job added by the newer version cannot be approved; `scope` must equal what the deployment serves.

## Linux CI

Workflow `.github/workflows/ops-gaps.yml` (manual dispatch) gained: `service-mysql-84` job (`mysql_rollout_gates`, `mysql_compat_coexistence`, `mysql_ops09_resilience`), the toxiproxy partition step and `compat-coexistence.test.mjs` in `service-postgres-17`.

| Run | Head | Result |
| --- | --- | --- |
| 52010123710 | `fce61d0d` | `service-mysql-84` success (OPS-11, OPS-09 MySQL); `service-postgres-17` failed at the format/clippy step on a clippy finding in `write_sealer.rs` (another change, fixed upstream by `8faac223`) |
| 52013858394 | `366bbde8` | `service-mysql-84` success, `sdk-parity` success; `service-postgres-17` failed at the format step on two unformatted files from other work (fixed in `376c0777`); `platform ubuntu-24.04` failed at the engine upgrade drill with `WIRE.SCHEMA_MISMATCH` "실제 DB 구조가 journal 구조와 다름", the same error that `Database contracts` run 52012915294 showed at `c238987f` (the encryption/quarantine work of another change), not in a path this work touches |
| 52014163319 | `376c0777` | `service-postgres-17` success (all steps: format and clippy, rollout transport and CLI tests, OPS-01 unit tests, `compat-routing` + `compat-coexistence` + `rollout-gates` node tests, OPS-09 resilience, native soak, toxiproxy partition), `service-mysql-84` success (all three MySQL steps), `sdk-parity` success, `platform ubuntu-24.04`, `ubuntu-24.04-arm`, `macos-15-intel` success; `platform macos-15` stayed queued (no runner picked it up; an earlier run had it cancelled), so the run as a whole has no conclusion yet and macOS ARM is not proven by it |

Local verification of the final tree, in addition to CI: `cargo fmt --all -- --check` clean, `cargo clippy --locked --lib --bins --no-deps -p aip-cli -p aip-service -p aip-execution -- -D warnings` clean. One pre-existing local failure unrelated to this work: `spikes/spike-v5-sdk` test `expr_arith_codegen` needs `tsc`, which is not installed on this machine.
