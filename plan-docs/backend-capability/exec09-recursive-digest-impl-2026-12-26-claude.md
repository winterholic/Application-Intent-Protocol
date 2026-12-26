# EXEC-09 recursive extension digest: implementation evidence (2026-12-26, claude)

Decision: `plan-docs/decisions/EXEC-09-recursive-extension-digest-2026-12-26-claude.md`. Source: `f8d2eba2` (pushed to main).

Implemented: `relational_jobs::extension_file_digests` (recursive, bounded, symlink-safe), shared by `durable::bundle` and `MysqlJobs::bundle`; salts `aip-managed-execution/2` and `aip-mysql-managed-execution/2`; `product/MANAGED-EXECUTION.md` documents the one-time `WIRE.IMPLEMENTATION_CHANGED` for in-flight jobs (resubmit under a new idempotency key) and the Python `importlib.util.spec_from_file_location` sibling pattern under `-P`.

Executed locally (macOS arm64, PostgreSQL 17, MySQL 8.4.11):
- `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --lib extension_bundle` -> `test result: ok. 3 passed`.
- `cargo test ... --test job_nested_module_pin` (Node and Python workers) -> `test result: ok. 1 passed; ... finished in 3.85s`. Mutation: disabling the recursion makes it fail (`left: "SUCCEEDED" right: "FAILED"`).
- Regression after the digest change: `job_effect_faults` (1 passed), `job_breaker` (2 passed), `durable_nested_recovery` (7 passed), `shared_extension_module_two_apps` (1 passed), `triggers` (3 passed).
- MySQL: `mysql_jobs::tests::mysql_job_http_and_effect_journal_preserve_owner_lease_and_transaction_boundaries` and `mysql_http_effects_are_journaled_and_an_unknown_outcome_is_never_repeated` (`-- --ignored --exact`, `AIP_TEST_MYSQL_URL` = run-owned mysql:8.4) -> both `ok`. They compute the MySQL bundle digest through the shared function. There is no MySQL-specific nested-module pin test; the function is shared and the PostgreSQL pin test exercises it.

Not proven: a MySQL end-to-end nested-helper edit between acceptance and claim; Windows path separators (relative paths are normalized to `/` in code, unexercised).
