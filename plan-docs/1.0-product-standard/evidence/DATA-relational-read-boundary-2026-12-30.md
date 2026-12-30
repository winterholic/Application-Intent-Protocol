# Shared relational read boundary and aggregate/relationship descriptor validation — 2026-12-30

DATA-01/02/03 and ARCH-03 incremental checkpoint. Base e43fa6427609ecf6741c5cd7d30411e97eff2584. Implementation fdda08e11345e606ac5a91521de63bd074265b6d; test correction 9994d60e5e314c95dc2cefd49caa74cadc620d29; final candidate 6c326c2786721ff3f71e96bae29e24524c374d0e, exact verified tree 73f5ed88037e38156d1357538f0d6ccfa345ae1c.

## Actual changes

- A single relational result-row decoder owns raw byte accounting (existing 1 MiB cap), SQL NULL denial distinction, JSON parsing and MySQL result normalization. PostgreSQL now uses fallible cell decoding instead of get/JSON unwrap; MySQL ordinary reads and transactional worker reads use the same decoder. Malformed results return bounded diagnostics without raw data. Existing output descriptors and wire encodings are preserved.
- Shared typed input descriptor checks for operation authorization and standalone aggregates reject malformed or duplicate compiler-owned bindings. Standalone aggregates require the declared callerFilter mode, valid source and argument descriptors. Both standalone and per-row grouped aggregates use one guard binding routine with exact argument count and no duplicate parameter overwrite.
- To-one/to-many relationship planning checks target, field/selection metadata and source/via identity consistency. Grouped aggregates check source/group-key identity and output descriptors. Existing valid empty to-one selection is preserved; no new standalone nullable extrema, SQL dialect support, DSL feature, authorization policy or wire contract is introduced.
- Seven new unit tests cover decoding, byte bounds, malformed results, SQL NULL vs JSON null, normalized nested results, aggregate and relationship descriptors and grouped guard validation (existing tests remain).

## Executed verification

Disposable Linux sandbox, pinned Rust 1.101.0, locked dependencies, C toolchain.
- Initial cargo check --locked -p aip-cli --features mysql passed. Initial direct engine manifest test could not run with --locked because that ownership-only directory has no separate committed lock. Used the historical spike-v2-read manifest whose lib path points to the canonical engine source, without generating a lock or weakening the database test guard.
- Intermediate candidate 9994d60: AIP_TEST_NO_DB=1 cargo test --locked --manifest-path spikes/spike-v2-read/Cargo.toml --lib passed 25/25.
- Final candidate 6c326c2786721ff3f71e96bae29e24524c374d0e, exact tree 73f5ed88037e38156d1357538f0d6ccfa345ae1c, clean checkout: same complete library test command passed 26/26; cargo check --locked -p aip-cli --features mysql passed. Existing aggregate_extended::new_measures_validate_output_and_hidden_fields and aggregate_measures::value_revealing_aggregates_are_checked_at_definition_time each passed. Total 28 distinct scoped tests on final candidate. git diff --check against base passed.
- Actual compiled definition and planner checks cover existing aggregate exposure and hidden-field refusals; live database tests in those integration files were not selected. No assertion of live SQL equivalence, full workspace lint or RC acceptance.

## Remaining

This is data-engine correctness and common boundary work, not acceptance of DATA-01–08. Multihop relational expressiveness, additional declared calculation/aggregation, atomic composite writes, bulk behavior and live cross-adapter oracle testing remain. No release/checklist promotion or CI trigger changes. Existing repository formatting debt was not swept.
