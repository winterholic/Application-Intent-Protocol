# JOB-02 / OPS-05: MySQL operator COMMIT fault regression candidate (2026-12-31)

Baseline: 203bdb3c7f01a9d2274f232efb81ba359c9a9fc4. Prior verified redrive implementation: e028970; evidence: [JOB-02 native regression](JOB-02-mysql-operator-redrive-atomicity-2026-12-31.md).

Status: **regression source only, UNVERIFIED (E0)**. No production code, DSL, migration, public contract or support changes. No current acceptance result. RELEASE_BLOCKED unchanged.

The existing operator maps uncertain retry COMMIT to JOBS_UNSETTLED and settlement COMMIT to EFFECTS_UNSETTLED. The new source exercises four independent cases in the existing disposable MySQL 8.4 integration fixture: retry / settlement x COMMIT withheld / server OK observed and withheld. The one-shot proxy is loopback only and refuses the TLS or shared/default-port fixture; this is not TLS or MariaDB coverage.

For each case the fault must actually fire, the command must report uncertainty, and a direct fixture connection must observe the expected committed/uncommitted state. A repeated operator command must either refuse an already completed transition or complete the rolled-back transition. The retry retains exactly one run ID, the public operator listing exposes the reconciled state/eligibility, and replaying the original admission key converges on that run; settlement must retain exactly one ledger entry, matching the same effect key and receipt, without changing job FAILED state. No automatic retry or claim of exactly-once external effects.

Required commands on a capable worker:
- cargo fmt --all -- --check
- cargo test --locked -p aip-service --features mysql --test mysql_effects_cli only_the_complete_commit_command_and_ok_are_recognized
- With a run-owned MySQL 8.4 fixture (scripts/mysql-live-fixture.sh up; eval "$(scripts/mysql-live-fixture.sh env mysql)"): cargo test --locked -p aip-service --features mysql --test mysql_effects_cli -- --ignored --test-threads=1
- cargo test --locked -p aip-migrate --features mysql --test mysql_jobs --test mysql_workflows --test mysql_workflow_redrive_eligibility -- --ignored --test-threads=1

This session has no Rust toolchain, MySQL, Docker, or network clone access. None of the Rust/DB commands was executed. Keep on a verification branch until compile, formatting and actual disposable DB regression pass; record exact candidate SHA, server version, raw results, and independent review before promoting. No hosted CI dispatch or release.

UX: existing UX0 runtime safety, existing operator reconciliation workflow; no new app-authored work removed, no override or composition change, no new UX0–UX5 attainment claimed. Full runtime data-commit ambiguity, actual HTTP/SDK parity, MariaDB and full fixed-SHA RC remain separate open acceptance.
