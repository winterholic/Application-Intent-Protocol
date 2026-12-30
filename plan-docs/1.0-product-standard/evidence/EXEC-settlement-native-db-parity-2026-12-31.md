# Shared durable effect settlement and native execution regression — 2026-12-31 KST

Scope: existing durable execution and operator settlement contract (JOB-07, execution/operations). No release acceptance or checklist promotion. Baseline 9815ddba0f6ed558158d4cbf556d439ea2283451; implementation main 3cf0ab286e09a4a19c74fb915b9876246078c7d1.

## Implementation
- Shared receipt preparation and unresolved-state classification for PostgreSQL and MySQL; preserve outcome/state/receipt shapes, existing database locking, caller-owned transactions, retry and audit semantics. No new replay action or authorization change.
- Both receipt body and optional evidence use the existing portable JSON predicate. Evidence independently uses the same serialized 1 MiB limit already applied to receipt body. Invalid document errors identify only the field; no SQL or database-specific refusal is needed for these invalid inputs. Explicit JSON null remains distinct from absent stored result.
- Added two native unit tests for boundary validation and common receipt decisions, plus a live PostgreSQL settlement regression in the existing jobs suite. The live case verifies deterministic invalid-input refusal, usable transaction, absence of a ledger record before successful settlement, matching stored receipt and ledger evidence after commit, and refusal of duplicate settlement.

## Executed evidence
Actual disposable Linux Vercel sandbox; pinned Rust 1.101.0; locked Cargo dependencies; actual isolated PostgreSQL 18.7 loopback fixture, not the designated PostgreSQL 17 release matrix. No production database or provider access.
- Baseline durable lifecycle unit tests 10/10; new settlement portability test fails on unmodified implementation (log SHA256 7bd8113cd11a21e637126afeba1251ef8e5dad090e764e0f702c5c9dd331db44).
- Candidate `AIP_TEST_NO_DB=1 cargo test --locked -p aip-execution --lib`: 168/168, zero ignored/filtered (log aafefb1ce857fe36e6805e6cea8f720376feb65b113663f3d66906df0e506dd2).
- Live `cargo test --locked -p aip-execution --test jobs --test job_fairness --test job_redrive_eligibility -- --test-threads=1`: jobs 31/31 (including new settlement regression), fairness 7/7, redrive eligibility 1/1 (log 84fe88239b974f5b52594e0d4737df80485ea2aa667edd157bf0a8356ef4fe18).
- Live `cargo test --locked -p aip-execution --test messages --test workflow_admission --test workflow_store --test events -- --test-threads=1`: messages 23/23, workflow admission 4/4, workflow store 4/4, events 18/18 (log 52142dda383ed95e911362be857c150f6dd9b3dce68eebe892b1f7c554d40b71). Total live PG tests 88/88, no skips. Independent schema inventory after the run found zero remaining fixture schemas.
- `cargo check --locked -p aip-service --features mysql` passed (log 462792cbe189edbfd6633faab2c9a160d23933da19722701e161bce08d81b85c); `AIP_TEST_NO_DB=1 cargo check --locked -p aip-cli --features mysql` passed (log c7470ab6a07efa1ba80bb86ae559d75d00c78c8c61f5c208540b006fa02e54b5). These are compilation/type checking, not native MySQL execution or linked CLI release proof.
- Changed Rust files pass pinned rustfmt check and git diff --check. All three changed source/test blobs matched tested sandbox hashes before main CAS update; clean checkout of resulting main SHA confirmed.

Remaining: native MySQL/MariaDB settlement integration, supported PostgreSQL 17 release matrix, worker/service/provider integration and full hosted RC are NOT_RUN in this increment. No DSL/fingerprint/migration/release status changes. RELEASE_BLOCKED remains.
