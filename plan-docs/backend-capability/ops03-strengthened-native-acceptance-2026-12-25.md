# OPS-03 strengthened native acceptance evidence — 2026-12-25

Exact candidate base `8a953bdff0d71f5e1689390d0c44863fa9453aed`, two test-only files changed (see patch and hashes); checked target/runtime/Cargo.lock Git blobs equal to previously tested `3734c5f`. Actual Rust/Cargo 1.98.1, PostgreSQL 17.12 Debian user-space from signed snapshot; fresh synthetic DB `aip_test_ops03` at 127.0.0.1:55435 created, queried and stopped. No worker/broker/external DB/release action during native test; no runtime/spec change.

| Locked actual command | Passed |
|---|---:|
| `cargo test -p aip-migrate --test online_backfill --locked -- --test-threads=1` | 4/4 |
| `cargo test -p aip-migrate --test migrate --locked invalid_conversion_rolls_back_ddl_and_journal -- --exact --test-threads=1` | 1/1 |
| `AIP_BACKFILL_ROWS=2000000 cargo test -p aip-migrate --test large_backfill --locked -- --ignored --nocapture --test-threads=1` | 2/2 |

New interruption test genuinely terminated only the marked synthetic migration connection while it was blocked by the fixture reader; PG server independently logged `FATAL: terminating connection due to administrator command`. Asserts actual backend exit, DB_LOCK refusal, unchanged catalog, original marker/structure, journal and original values, then independent old-schema insert, same acknowledged digest fresh retry, all values preserved and duplicate retry idempotent with one journal entry. Existing invalid conversion rollback passes separately. This is actual connection interruption before DDL under managed-lock contract, not mid-DDL process-crash/chunk-resume proof.

**Large fixture:** 2,000,000-row Text→Int conversion completed 7.986s, 0 value mismatches, full PK range/count and bigint actual catalog verified, matching committed marker/one journal/target facts preflight. Required constant backfill seeded 6.226s, plan 47.490ms, apply 430.429ms, concurrent point-read worst 381.825ms / 3 attempts / 0 failures, 0 null scores, exact all row ids/values and preflight. No artificial success by count-only measurement. The new test also explicitly shows the old writer omitting the required field fails after the default is removed.

**Partial acceptance only:** still no demonstrated mid-DDL interruption/chunk recovery, simultaneous writer during DDL, or expand/contract old+new post-commit compatibility window. No DONE promotion. Prior 107 real native test receipt (one distinct reproduced CAS failure) retained separately in this archive; the 7 here are focused repeat/strengthened tests, not 7 additional distinct WBS completions.

Exact tested changed source blobs:
- `crates/aip-migrate/tests/online_backfill.rs`: `f64371a34a1757a5b2eaa4f4cb893cbf985fd89c`
- `crates/aip-migrate/tests/large_backfill.rs`: `7f6f5286331bec7aab5fed0b6ce5854f908571b6`
