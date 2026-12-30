# Durable snapshot-conflict recovery — 2026-12-31 KST

Baseline 3745475601f45369f8c71f5e96b60afd97e973e2; implementation main 60d14ad10628ec828e1273457be98dc2e0a81a87.

Shared job and message Rust store error contract now distinguishes SnapshotConflict from generic database failure and idempotency mismatch. PostgreSQL SQLSTATE 40001 and MySQL-family server error 1020 map to that typed conflict; job, message and workflow adapters reuse the same MySQL classifier. A caller owning a transaction must roll back the whole transaction before retrying; no statement-level retry in an old snapshot, no inferred success, no change to isolation, no automatic retry of uncertain commits. The HTTP wire classification remains WIRE.DB_UNAVAILABLE; existing deadlock retry policy is unchanged. This is a caller-controlled recovery contract, not a claim of transparent service retry. Additive Rust enum variant requires exhaustive consumers to handle it.

Actual Linux disposable test fixture with Rust 1.101.0 and locked dependencies. MariaDB 11.8.6 (innodb_snapshot_isolation ON), MySQL 8.4.13, PostgreSQL 18.7, three independent local databases. No production DB.

- Baseline MariaDB: jobs 17/19, workflows 4/5; all three failures reproduce errno 1020 in old snapshot duplicate/replay cases. Log SHA256 ade524a0a2bb4a70ded4f3374f2c5739c58081ab81c4390653f04aaab283a0ab.
- Candidate MariaDB: jobs 19/19, workflows 5/5; strict snapshot tests explicitly assert the typed conflict, rollback, then use a fresh transaction to check changed request refusal and matching-request replay. Snapshot isolation remains ON; no tests skipped. Log 1a4a3b456c4c364fcc43a25c2df18032b6eae25fa89924f56eb6f79b46482c14. MySQL-only eligibility fixture remains out of MariaDB scope.
- Candidate MySQL: jobs 19/19, workflows 5/5, workflow redrive eligibility 1/1. Original current-locking-read replay semantics remain required when strict snapshot mode is absent. Log 51162fccea82282b567f503f1348208ad4ca48c5812b14dba2e65be1a19db232.
- Candidate PostgreSQL: execution unit tests 168/168, jobs 32/32, messages 24/24. Two new live tests prove snapshot conflict, explicit rollback, fresh transaction identity check and exactly one stored row. Log c27214e8726e9878b6ccb43f5a9e2e6e0c6379b6075da216065736d3fffdb0e1.
- cargo check --locked -p aip-cli --features mysql passed; log f045673f9a35c45627f8a88af5f3afe85098cf83bc7a672c16e72e2776761a94. Rust formatting and git diff --check passed; all 12 source/test blobs matched tested hashes before CAS main update. Exact main checkout clean. All three DBs stopped.

Total 273 executed candidate tests across these suites (168 unit + 105 live DB). No claim of a complete release gate, deployed service behavior, MariaDB 11.4 or PostgreSQL 17 matrix coverage. Transparent whole-transaction retry in service, broader transaction error classification, and full RC remain unverified/not implemented in this increment. RELEASE_BLOCKED unchanged.
