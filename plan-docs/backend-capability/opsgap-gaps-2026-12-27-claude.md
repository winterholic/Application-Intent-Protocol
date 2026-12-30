# OPS gap closure evidence: OPS-01, OPS-06, OPS-09, OPS-10, OPS-11 (2026-12-27)

Scope: close every unmet acceptance criterion that could be closed for these five items. Design decisions are in `plan-docs/decisions/OPS-01-contract-version-coexistence-2026-12-26-claude.md`, `OPS-10-platform-matrix-2026-12-26-claude.md` and `OPS-11-rollout-gates-2026-12-26-claude.md`. No shared ledger is edited here. CI proof comes from the dispatch-only workflow `.github/workflows/ops-gaps.yml` (jobs `sdk-parity`, `service-postgres-17`, `platform-matrix`).

Commits (all on main): `40917be3`, `6b0433dd`, `34ff7f5e` (OPS-06); `4d15d927` (OPS-11); `b9b7fc5e` (OPS-01); `a6893e55` (OPS-09 and the `events.head` parity row); `47573bbd`, `7e0d29a1` (OPS-10); `d718ab64`, `e67ea5a2` (workflow and docs fixes).

Linux and macOS proof: run `51998798219` (head `7e0d29a1`) and, for the non-baseline jobs, run `51998009952` (head `e67ea5a2`). See the table at the end for per-job conclusions.

## OPS-06 TypeScript/Python SDK feature parity

Criterion: a machine-checked parity matrix covering every public API, including stream, upsert, privacy, `jobs.signal`, delegation.

Met.
- `product/tests/sdk-parity-matrix.json` has 43 rows (25 `wire-parity`, 8 `tested`, 5 `idiom`, 4 `ts-only` each with a written reason, 1 `generated`). `product/tests/sdk-parity-matrix.test.mjs` extracts the public surface of both SDKs (TypeScript exports and client members; Python `Client` members and module exports through `product/tests/sdk_parity_surface.py`) and fails when a public name has no row or a row names a missing member. It caught `client.events.head`, added by another worker after the matrix was written.
- `wire-parity` rows are executed against both real SDKs through one recorded route fixture (`product/tests/fixtures/sdk-parity-routes.json`, driver `sdk_parity_driver.py`, test `sdk-parity-wire.test.mjs`): the sequence of HTTP requests and the normalised results must be identical. Scenarios cover operation, stream, truncated stream, jobs (incl. signal), jobs.wait, files, events (read and head), oauth, privacy, rag, messages, objects, pending recovery and settlement, bundle, compose, write status, tenant and delegation.
- Gaps found and fixed by the matrix: Python lacked objects, messages, rag, extension, aggregate, discard_pending (`product/python/aip_sdk/_infrastructure.py`, `__init__.py`); TypeScript lacked `status` and `jobs.wait`; TypeScript `withTenant` tagged the managed `/jobs/status`, `/verify/status` and `/privacy/erase/status` routes that Python did not (`product/sdk/index.ts`).
- Local: `node --test product/tests/sdk-parity-matrix.test.mjs product/tests/sdk-parity-wire.test.mjs` printed `ℹ pass 40` `ℹ fail 0`; `python3 -W error::ResourceWarning -m unittest product.tests.python_sdk_infrastructure_test product.tests.python_sdk_test product.tests.python_sdk_contract_test` printed `Ran 170 tests` `OK`. Strict `tsc --noEmit --strict` of `product/sdk/index.ts` clean (workflow step).
- CI: job `sdk-parity` success in runs 51996719494, 51998009952 and 51998798219 (earlier runs 51991406707 and 51991699580 failed because new main APIs lacked rows or mypy was missing; both fixed).

Not covered: surface parity does not prove every error branch of every method is identical, only the scenarios above.

## OPS-11 configuration and feature flags

Criterion: configuration and rollout switches with auditable change history, restrict-only, validated, convergent across instances.

Met on PostgreSQL.
- Design: versioned `aip-rollout/1` document in an append-only PostgreSQL table (`aip_rollout_generation`, UPDATE/DELETE/TRUNCATE blocked by trigger, compare-and-set append). Per flag: `enabled`, `percent`, `allow`, `deny` actors. Targets `operation:<name>` and `extension:<name>`. A flag can only restrict (refuse with `WIRE.FEATURE_DISABLED`), never grant; authentication, policy and the deployment fence still run first. Instances poll, never regress a generation, treat a same-generation digest fork or a stale/unreadable store as `WIRE.ROLLOUT_UNAVAILABLE` for gated targets only. Operator CLI: `aip service rollout enable|apply|rollback|show|history|status`. Metrics `aip_rollout_*`.
- Tests: `spikes/spike-v6-transport/tests/rollout_http.rs` (2 tests: multi-instance convergence, cohorts, kill switch, jobs, restrict-only, stale/tamper/shrink/fork fail-closed, append-only, restricted DB role), `crates/aip-service/tests/rollout_cli.rs`, `product/tests/rollout-gates.test.mjs` (real `aip service serve` with JWTs plus the CLI), unit tests in `rollout.rs`, config test in `crates/aip-service/src/infrastructure.rs`. Mutation control: removing the kill-switch check made `rollout_http` fail.
- CI: job `service-postgres-17` success in runs 51998009952 and 51998798219 (includes `rollout_http`, `wire_codes`, `rollout_cli`, `rollout-gates.test.mjs`).

Unmet: MySQL. The managed rollout store is PostgreSQL only; `aip service serve` on a relational adapter refuses a `rollout` config key rather than ignoring it. Not changed.

## OPS-01 contract version coexistence

Criterion: versioned coexistence of adjacent contract versions on the real managed routes, breaking changes rejected, no policy downgrade.

Met on PostgreSQL for the approved scope; writes, jobs, streams and other routes are deliberately not coexisted.
- Design: operator manifest built offline by `aip service compat-plan`; a service configured with `compatibility.manifest` answers an approved peer fingerprint on `POST /capabilities {"compatibility":...}` (catalog of approved shared reads) and `POST /operation` for those reads, both directions, behind authentication, rate admission, rollout gates, input validation, the deployment fence and the answering server's own current policy. `x-aip-on-behalf-of` is refused on this path. Pair eligibility requires identical existing operations and global facts and only added synchronous effect-none reads.
- Tests: `product/tests/compat-routing.test.mjs` (3 tests: eligibility refusal matrix; old SDK to new service and new SDK to old service with real TS `connectCompatibilityReads` and Python `connect_compatibility_reads`, `allow false` still refused with the server's own policy code, unlisted/added/unknown/missing pin, `/read` `/status` `/apply` `/extension` `/operation/stream` `/jobs/enqueue` keep `WIRE.CONTRACT_MISMATCH`, marker tamper gives `WIRE.DEPLOYMENT_CHANGED`; edited pins, widened reads, wrong deployed definition, unknown member and bad JSON stop the service from starting), plus unit tests in `spikes/spike-v5-sdk/src/compatibility_manifest.rs`. Negative control: forcing `compatibility_candidate` to accept the client pin made the test fail.
- CI: `service-postgres-17` success in runs 51998009952 and 51998798219.

Unmet / limits: MySQL (the shared-read route depends on the PostgreSQL marker and fence; a relational adapter never selects a candidate); writes, durable jobs, streams and the managed file, event, message and RAG routes are not coexisted (replay and idempotency journals are keyed by contract); pair planning reads the Code DSL, so TS/Python/H-form definitions must be exported to `.aip` first.

## OPS-09 long-run load and resilience

Criterion: soak within CI limits with latency, throughput and resource measurements, fault recovery, no leaks.

Met within CI time limits; multi-hour soak is not claimed.
- `spikes/spike-v6-transport/tests/ops09_resilience.rs` (about 30 to 50 s): pool-size sweep (1, 4, 16 with 8 clients: all 480 requests complete, concurrent statements stay within the pool), overload past the worker limiter (24 concurrent requests, 2 admitted, 22 `WIRE.WORKER_BUSY`, none hangs, recovers), a SIGKILL of the worker process mid-job (run reaches `SUCCEEDED` on attempt 2, later jobs run), a lost instance with two instances sharing one schema (30 jobs, all succeed, 2 taken over after lease, no duplicate rows), memory growth after warm-up under 2000 requests, and nothing left behind (workers, unsettled jobs).
- `product/tests/ops09-native-soak.test.mjs`: real `aip service serve` with JWT, 4 lanes of worker-backed operations and direct reads, every idle DB backend terminated once at 40%; asserts zero failures before the fault and after the recovery window, at most 5% failures overall, load shed as `WIRE.WORKER_BUSY` counted separately, no worker or connection left behind, bounded server RSS growth after the fault.
- Measured (CI, Linux x86_64 PostgreSQL 17, run 51998009952): pool sweep throughput 88, 169 and 153 requests/s for pool 1, 4, 16 (p50 72, 43, 42 ms; p99 448, 233, 165 ms); memory growth 12 KiB over 2000 requests; native soak 30 s: 2614 completed, 3481 shed as `WIRE.WORKER_BUSY`, 2 `WIRE.DB_UNAVAILABLE` during the fault window only, 0 workers and 6 connections left. Local macOS arm64 numbers are higher; numbers describe the machine, not a service level.
- Finding: the first native soak design reported thousands of failures because a worker-backed operation per principal is limited to 2 concurrent workers by default; shedding is the designed behaviour, so the test counts it separately instead of raising the limit.
- CI: `service-postgres-17` success in runs 51998009952 and 51998798219. The older manual harness `ops09_mixed_soak.rs` is unchanged.

Unmet: multi-hour or multi-day soak; cgroup memory limits on the service process; multi-node network partitions; MySQL (the soak targets the PostgreSQL job store; the MySQL stores have their own earlier evidence).

## OPS-10 deployment and platforms

Criterion: fresh install, upgrade, sandbox and dependency matrix, support policy separation, across Linux/macOS architectures.

Met for the debug build on hosted runners.
- `product/platform-matrix.json` (single declared source) is checked against the release build matrix, the ops-gaps runner matrix, INSTALL.md and SUPPORT.md by `product/tests/platform-matrix.test.mjs`; the host must be a declared target with node, psql and a working sandbox (`bwrap` or `sandbox-exec`); a worker-enabled service with a PATH lacking the sandbox executable refuses to start. Windows has its own `unsupported` tier with reason and revisit condition, and no workflow has a Windows runner (SUPPORT.md updated).
- `product/tests/platform-install-upgrade.test.mjs`: fresh install (check, gen, init, principal bind, serve), authenticated write and read, upgrade of a definition by acknowledged digest (wrong digest refused with no change), data and idempotency preserved, old definition refused with `SCHEMA_MISMATCH`, restore from the pre-upgrade dump.
- `product/tools/upgrade-drill.mjs`: engine upgrade from the release gate's pinned baseline binary (`4c27040c`, with the one-file aarch64 portability fix `761a149b` cherry-picked because the baseline does not compile on aarch64 Linux) to the current build: schema upgrade, both rollbacks.
- Runner matrix `ubuntu-24.04` (x86_64), `ubuntu-24.04-arm` (aarch64), `macos-15` (arm64), `macos-15-intel` (x86_64). Results in the table below.
- Findings: the shared cargo target directory can be overwritten by another build at `target/debug/aip`, so local runs used a private target dir; the baseline does not build on aarch64 Linux; the hosted Ubuntu 24.04 apt client is PostgreSQL 16, so `pg_dump` against the PG17 server needs the PGDG client.

Unmet: a published previous release does not exist, so the baseline is a pinned commit; the release archive itself (glibc 2.34 floor, built in `rust:1.98.1-bookworm`) is proved by `release.yml`, not by this matrix (the debug binary built on the runner needs glibc 2.39); other Linux distributions and package-manager installs; container image beyond the existing `app-packages.yml`; Windows is unsupported by policy, not implemented.

## CI results

Workflow `ops-gaps.yml` (dispatch only). Jobs: `sdk-parity` (OPS-06), `service-postgres-17` (OPS-01, 09, 11), `platform ubuntu-24.04`, `ubuntu-24.04-arm`, `macos-15`, `macos-15-intel` (OPS-10).

| Run | Head | Result |
| --- | --- | --- |
| 52003982812 | `0f6a0986` | `service-postgres-17` success, `sdk-parity` success, `platform ubuntu-24.04` success, `platform ubuntu-24.04-arm` success, `platform macos-15-intel` success, `platform macos-15` cancelled while queued for a runner (the macOS arm64 pool was saturated); it succeeded in 52003308338, 51998798219 and 51998009952 |
| 52006102337 | `5f7088c6`+ (head `0f6a0986`) | `service-postgres-17`, `sdk-parity`, `platform ubuntu-24.04`, `ubuntu-24.04-arm`, `macos-15-intel` success; `platform macos-15` still queued for a runner when this file was written, so macOS arm64 proof at the final head is the earlier successes only |
| 52003308338 | `52de0605` | `sdk-parity` success, `service-postgres-17` success, `platform ubuntu-24.04` success, `platform ubuntu-24.04-arm` success, `platform macos-15` success, `platform macos-15-intel` failure (no `postgresql@17` bottle, no `libpq` upgrade bottle) |
| 51998798219, 51998009952 | `7e0d29a1`, `e67ea5a2` | all jobs but `macos-15-intel` (cancelled, same cause) success |
| 51996719494 | `47573bbd` | cancelled; showed the PostgreSQL 17 client, Bubblewrap policy and mypy needs |
| 51995799157 | `a6893e55` | failed: mypy missing for the Python SDK tests, and an unrelated unused import in another worker's `secrets_vault` test under clippy `--all-targets` (the job now runs clippy on `--lib --bins`) |
| 52002686047 | `45f85046` | `sdk-parity` failed: main had gained `client.oauth`, which the matrix flagged; the typed TypeScript client had left it under `client.jobs.oauth`, contradicting `product/MANAGED-EXECUTION.md` and Python. Fixed in `5f7088c6` (facade exposes `client.oauth`) with an `oauth` wire-parity row |

Intel macOS note: `postgresql@17` has no bottle for the Intel runner and a source build exceeded 30 minutes, so that runner uses the pinned, SHA-256 verified server binaries from `io.zonky.test.postgres:embedded-postgres-binaries-darwin-amd64:17.12.0` with the runner's preinstalled libpq clients. This is a CI fixture, not a supported install path.

## Per-item result

| Item | Result | Unmet remainder |
| --- | --- | --- |
| OPS-01 | Met on PostgreSQL for approved shared synchronous reads, both directions | MySQL; writes, jobs, streams and managed routes are not coexisted; pairs derive from Code DSL only |
| OPS-06 | Met: 43-row machine-checked matrix, 31 wire-parity scenario checks on both real SDKs, found and fixed four real divergences (tenant tags on managed routes, `client.oauth` nesting, missing Python and TypeScript APIs) | none beyond matrix scope |
| OPS-09 | Met within CI limits: pool sweep, overload, killed worker, lost instance, memory bound, native soak with a database fault | long-duration soak, cgroup limits, network partitions, MySQL |
| OPS-10 | Met for the debug build on four hosted runners: install, upgrade, restore, baseline-to-current engine upgrade, sandbox and dependency checks, Windows policy tier | published-release baseline (none exists), release archive on each runner, other distributions, Windows implementation |
| OPS-11 | Met on PostgreSQL | MySQL |
