# PostgreSQL service-owned durable request retry — 2026-12-31 KST

Baseline 3797dbf0141b163f946c784beec7c6ac09e81670; implementation d05a79d949f9fa1ed0dccb97a5c62697cae8c6fa.

Scope: job enqueue/cancel and message enqueue. Structured PostgreSQL SQLSTATE 40001 and 40P01, including typed durable store errors, can authorize retry only after explicit successful rollback of the owned transaction. All retries remain inside the original five-second request timeout, with at most five retries and jitter. Each attempt revalidates deployment and grant. Unknown/rejected COMMIT, untyped diagnostics, unconfirmed rollback, other routes and other errors cannot authorize retry. Existing transaction isolation remains unchanged. Added DeadlockConflict variants and matching MySQL service error translation; the latter is not independently rebuilt in this increment.

Actual isolated PostgreSQL 18.7 (Ubuntu packages), pinned Rust 1.101.0, locked historical transport test manifest pointing to canonical engine source. The root workspace package selection cannot test the excluded transport crate; the historical manifest supplies the correct dev-dependencies and lockfile. An initial async closure implementation failed Send inference and was replaced by an explicitly Send boxed callback before final tests.

Evidence:
- Actual PostgreSQL repeatable-read serialization conflict after a first successful mutation and a concurrent committed update: one rollback, one retry, expected final row values. Separate retry test verifies six-attempt bound, missing rollback refusal, and untyped diagnostic refusal. Both pass. Log SHA256 d6d1bc4d685e587a7f1b6d571c6017b88dd587eca1be84bab6f2484708361a3b.
- Transport durable safety tests: 33/33, log 1e1717d50b5f20eb69d362e50713630e262ba7163c591d67a1bfa97157d9475b.
- Messaging quota test: 1/1, log f5fbfa934662d8716cf14344352de71b8400db90e992f831059492a28533f701.
- Full transport library: cargo test --locked --manifest-path spikes/spike-v6-transport/Cargo.toml --lib -- --test-threads=1: 240 passed, 0 failed, 0 ignored, 0 filtered. Includes the preceding scoped tests; do not double count. Log 3445fe587c17a919cdb606707a54f934bcfa03db7d2fb27bb4fc75b6e260ba6e.
- Formatting and git diff --check passed. All five changed blobs matched tested sandbox hashes before compare-and-swap main update.

Limits: actual PostgreSQL deadlock reproduction, HTTP end-to-end conflict injection, PostgreSQL 17 release profile, MySQL rebuild after enum change and full release gate remain unverified in this increment. The real serialization test exercises the same retry and transaction completion helpers as the service, not the entire HTTP stack. RELEASE_BLOCKED unchanged.
