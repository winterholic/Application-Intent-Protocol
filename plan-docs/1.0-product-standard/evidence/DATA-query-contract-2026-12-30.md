# Common query contract and pagination validation — 2026-12-30

DATA-02/07 and ARCH-03 incremental checkpoint. Base 2b092f79d500fc89f077ea42ce7d88098583f987; final tested candidate 2e38c017423100e7d45900443e1beebdfa606095, tree 9864ab8a64db624af073be34011bdfeba9eb1046. No release acceptance or checklist promotion.

- The common query_contract module validates positive row/cost/deadline budgets for ordinary reads, grouped reports and window projections. Ordinary and window reads share limit handling; offset validation preserves declared opt-in and bounds. Malformed budget descriptors return internal errors rather than panic. Sort directions must be omitted, asc or desc, not explicit null or other types.
- Common nullable keyset boundary construction and lexicographic predicate assembly preserve PostgreSQL-compatible NULL placement on both adapters. The ID tie breaker is added only when no explicit ID sort is present. Existing cursor opt-in and relation/field policy checks remain.
- Root and relation text searches share Unicode-character limits, Text type validation and literal contains/prefix expressions. LIKE preserves native wildcard semantics, fullText remains PostgreSQL-only, and native collation differences are not silently altered.
- Tests exercise equivalent offset-bearing timestamps and exact MySQL temporal precision using the existing scalar and parameter binding implementations; no new timestamp wire domain or rounding rules.

## Executed verification

Disposable Linux sandbox with Rust 1.101.0, C toolchain, locked dependencies, AIP_TEST_NO_DB=1 for offline tests. Final clean checkout at candidate and tree above:
- cargo test --locked --manifest-path spikes/spike-v2-read/Cargo.toml --lib: 31/31, including five new query contract tests. Initial two fixture failures were corrected to use the declared offset grammar; final entire suite passed.
- cargo check --locked -p aip-cli --features mysql: passed.
- Existing keyset_cursor integration binary, skipping the database walk: 6/6.
- Existing nullable_cursor integration binary, selecting nullable_cursor_is_explicit_and_rejects_bad_boundaries: 1/1.
- Total 38 distinct scoped tests. git diff --check passed.

No live database pagination walk, comprehensive SQL equivalence, full workspace formatting/lint or RC run. Existing adapter capabilities, API shape and fingerprints retained; no claim of completed DATA-07 or generalized relation support. Checklist/release status unchanged.
