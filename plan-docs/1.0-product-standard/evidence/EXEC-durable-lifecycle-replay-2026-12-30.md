# Durable lifecycle ownership, replay and recovery — 2026-12-30

Implementation checkpoint for common execution decisions and backend parity. No release acceptance or checklist promotion. Base 53827bbf3111dbd68c0535638a6cfec847c5b9b9. Implementation c6c07cf2fa072ce936fe892d63775164343e06b8; live regression additions 61661df246d76b0662d3648c8d72121cc4dea5a9; formatted and verified 1478b465272be2bec7a37a4958ef4295a6a9ec41 (tree b4e6e7b2029580366ba33faa286d943106767e42).

## Changes

- Shared durable_lifecycle owns job and workflow replay comparison, exact MySQL key scope and message replay comparison, job state/attempt and persisted lease validation, redrive refusal precedence and retry budget, and workflow signal outcome classification. Missing decoded replay fields cannot authorize convergence. Retry policy, refreshed grant and trace remain excluded as before; workflow expiry and marker implementation come from the compiled parent contract. The existing key hash and JSON digest encoding are unchanged.
- MySQL duplicate job/workflow lookup uses a current locking read; enqueue readback uses status_current, not an older repeatable-read snapshot. Normal status API keeps its previous read behavior. Added two real-database regressions with a pre-existing snapshot, concurrent committed request, mismatched actor refusal and correct replay. Job test also exercises old lease fencing after redrive.
- PG redrive recheck includes implementation marker and CAS excludes workflow parents; both adapters use the same refusal precedence and validated deadline budget. Persisted unknown state and malformed required lease metadata fail closed. MySQL status now rejects impossible attempt counts, consistent with PG. Operator list retains visibility of invalid retry policy. SQL clocks, transactions, lease fences and queue scheduling remain adapter-owned. No migration, wire fingerprint, DSL or release change.

## Executed evidence

Disposable Vercel sandbox with pinned Rust 1.101.0, C toolchain, locked dependencies and a dedicated MySQL 8.4.13 instance bound to loopback high port with private data directory and generated fixture credentials. No production DB or external services contacted for tests.
- c6c07cf: cargo check --locked -p aip-cli --features mysql passed (1m14s); AIP_TEST_NO_DB=1 cargo test --locked -p aip-execution --lib durable_lifecycle::tests passed 10/10.
- 61661df: linked both real MySQL test binaries and ran mysql_jobs (19/19) and mysql_workflows (5/5) against MySQL 8.4.13. This also executes the three MySQL portable admission regressions introduced in the preceding checkpoint, including invalid job output and message/workflow key preservation.
- Final 1478b465272be2bec7a37a4958ef4295a6a9ec41: exact clean checkout and matching Git tree. AIP_TEST_NO_DB=1 with explicit isolated MySQL URL: cargo test --locked -p aip-migrate --features mysql --test mysql_jobs --test mysql_workflows --test mysql_workflow_redrive_eligibility -- --ignored --test-threads=1 passed 19/19, 5/5, 1/1 respectively. 25 distinct real DB tests; no ignored tests in these runs. New unit tests 10/10 on final SHA. Ownership guard default/mysql/all-features 3/3. Changed files formatted with pinned rustfmt; staged diff whitespace check passed. Earlier reruns are not counted as additional tests.
- Initial package name mysql-server-core-8.4 did not exist in this Ubuntu repository; actual mysql-server-core/mysql-client-core installed successfully. Initial server startup failed because distribution default secure-file-priv path was missing; configured a private fixture directory and started successfully. No repo changes or database guard weakening to work around environment setup.

## Boundaries

No PostgreSQL 17 or MariaDB 11.4 live run in this increment. No claim of complete backend equivalence, all-feature native link, full workspace lint or release acceptance. Prior whole-workspace formatting debt and historical runtime asset ownership remain. Test database and sandbox are disposable. Checklist and release status remain unchanged (RELEASE_BLOCKED).
