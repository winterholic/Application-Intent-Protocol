# Service-owned durable transaction retry — 2026-12-31 KST

Baseline cd2bd20b5c02cf43f675ded3e5dd6d257c7b473f; implementation main 9b846b14d36ccd2808a1360a1e9a4d5b83f1cd98.

MySQL service request retry now requires structured server error evidence (1213 or 1020) and explicit successful rollback by the owner of the transaction. Restrict to /jobs/enqueue, /jobs/cancel, /messages/enqueue; each attempt reruns the fence and authorization. Existing five-retry cap and jitter retained. No retry of unknown commit, lock wait timeout, arbitrary diagnostic strings, unconfirmed rollback, other routes, or other failures. Durable store errors retain exact redacted errno compatibility. This does not add PostgreSQL service retries or automatic replay to caller-owned transactions, workers, provider calls, or MariaDB service support. No isolation change.

Actual isolated MySQL 8.4.13 sandbox with pinned Rust 1.101.0 and locked dependencies. Service library compilation passed. Final scoped library test: 152 passed, 16 ignored, one filtered out (optional_adapter_combinations_are_reported_by_discovery_and_listening_output requires native Mongo fixture, absent; unrestricted run exposed that prerequisite, not a pass). Log SHA256 f5827efc8a481dcc7e97399fd15b23a23a21c7d27547e42a0d8aabc4c0ca4733. The new non-live tests cover retry allowlist, cap, unsupported errors, no rollback proof, and unstructured diagnostics.

Five individually executed real-MySQL service tests all passed:
- mysql_owned_request_retry_recovers_actual_deadlock: 80d3327b27790bad0d41667cf06d9e32b4f8114fd20d79d966f2ad16e55d3710. Actual InnoDB 1213 via two transactions acquiring two rows in reverse order; three attempts, two successful commits, exact final row values.
- mysql_owned_request_retry_rolls_back_before_replaying: 577c242d29103aea6d46a3c7101141711561908f808c53031bd171f558873701. Inject classified pre-commit conflict after a real DB mutation; verify only successful attempt persists.
- mysql_job_runtime_requires_exact_grant_lease_and_replay_identity: 89d9359e9cf451f4e0d04888b3b9a5ba3cc4a736865115733a61af2dd3340046.
- mysql_job_status_keeps_uncertainty_after_expiry_and_id_normalization: 9945204022d940d97b0239f07ef50015452ff1f15bf11860363ddfb842e1b6aa.
- mysql_message_queues_publish_from_jobs_and_serve_the_client_routes: 20b920ffd1586b30458bd287b8ed04bb3910a4788ac78b769e21531ef9b39a77.

Total 157 distinct passing scoped tests. Running both new live tests in one process hits the existing single-schema fixture guard, so reran each in its own process as required; added both exact separate invocations to database-contracts.yml. Hosted CI not triggered; Rust formatting and git diff --check pass. All three changed blobs matched the verified sandbox before CAS main update. No claim of full release gate. RELEASE_BLOCKED unchanged.
