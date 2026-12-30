# JOB-02 / JOB-03 managed workflow graph: implementation evidence (2026-12-26)

Design: [decision record](../decisions/JOB-02-03-workflow-graph-2026-12-26-claude.md). Product text: `product/MANAGED-EXECUTION.md` ("워크플로").

Source SHAs on main: `ba43e37b` (compiler, five authoring forms, goldens), `65a44a84` (PostgreSQL store, orchestrator, planner/sqlgen, fixtures, service wiring), `8f7c23e4` (SDK, shared with JOB-04), `d35b802a` (MySQL store, orchestrator, e2e), `1bbf0be3` (Linux CI wiring), later clippy/CI follow-ups through `68ba12bc`.

Layers changed: compiler (`ast/parser/hmap/sema/codes/syntax_card`, facts `operations[op].workflow`), pure decision logic `crates/aip-execution/src/workflow.rs`, PostgreSQL `Store` workflow tables and operations, `spike-v6-transport` `durable/workflows.rs` (orchestrator) and server/metrics/triggers, MySQL `aip-migrate::mysql_workflows`, `aip-service::mysql_jobs::workflows`, `aip-migrate` meta tables, claim exclusion of workflow parents and redrive refusal on both stores, `worker_extensions` skipping workflow operations.

Executed locally (PostgreSQL 17 cluster on port 55631; MySQL 8.4 and MariaDB 11.4 in Docker):
- `cargo test --manifest-path spikes/spike-v1-fixture/Cargo.toml --locked --test workflow` -> `4 passed` (identical facts in all five forms, additive/unchanged digests, refusal cases with reasons). Full spike-v1 suite passed after rebase with regenerated goldens.
- `cargo test -p aip-execution --locked --lib workflow::` -> 11 passed (plan, stop_plan, settle_child, failFast/collect, expansion, UNKNOWN propagation); `--test workflow_store` -> `3 passed` (real PostgreSQL: start/idempotency, step transitions, owner filtering, GC).
- `spikes/spike-v6-transport` `--test workflow_jobs` -> `6 passed` (real Node and Python workers: fan-out/fan-in with typed results, concurrency cap, collect vs failFast, per-child ACCESS_DENIED without escalation, cancel propagation, restart mid-run without duplicate child effects, owner isolation, expiry). Lib suite 200 passed; `durable` 5 passed.
- `cargo test -p aip-migrate --features mysql --locked --test mysql_workflows -- --ignored` -> `3 passed` on MySQL 8.4 and on MariaDB 11.4.
- `cargo test -p aip-cli --features mysql --locked --test mysql_workflow_e2e -- --ignored --nocapture` -> `test result: ok. 1 passed; 0 failed ... finished in 31.35s` (real `aip service serve` on MySQL 8.4, Node then Python workers: collect pipeline, failFast with skipped merge and no job, per-child ACCESS_DENIED, cancel propagation, restart, revocation).
- Existing MySQL managed suite after the change: `cargo test -p aip-cli --features mysql --locked --test mysql_managed_jobs -- --ignored --test-threads=1` -> `10 passed` locally (jobimpl-mysql-managed.log).
- clippy `-D warnings` clean for the commands in `tools/verify.sh` that I ran (workspace lib/bins, aip-auth/migrate/service all-targets, MySQL feature set, spike-v1/v2/v3/v4/v5/v6/v11).

Linux CI: see the "CI runs" section of the delegated session's final report; the run ids on the final main SHA are recorded there.

Not executed or limits:
- `tsc` is not installed locally, so spike-v6 tests that type-check generated SDKs (v12 to v16) were not run here; they are covered by the Linux workflows.
- MySQL service e2e runs on MySQL 8.4 only (the product service rejects other servers); MariaDB 11.4 covers the store contract only.
- The revocation e2e on MySQL passes through the child failing `WIRE.UNAUTHENTICATED`; the dispatch-time `Mode::Revoked` path is covered by the pure-logic and PostgreSQL tests but has no dedicated MySQL e2e.
- Mutation checks: no dedicated mutation run beyond the negative tests above.
- The pre-existing `mysql_managed_jobs::nested_launch_failure_...` test fails on the Linux runner with "Linux worker cannot mount a broad host directory: /tmp" (harness of another change, same failure on run 51937666113 for SHA `1b91f099`); not caused by this work.

Acceptance: JOB-02/JOB-03 acceptance is a ledger decision; this file records implementation and executed verification only.
