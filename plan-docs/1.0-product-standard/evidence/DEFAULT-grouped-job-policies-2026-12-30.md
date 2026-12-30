# Shared job policy composition — 2026-12-30

Base 6dfd7e905be884a39559f925d7edcb23822f41d5; implementation ac2aa53ff1624b8d2d48f5dfa0632745ae478fff; verified tree 6c6438d30709f64949706188410b6c89afa84e8a. This extends, rather than replaces, the concurrently landed typed default/effective-config implementation recorded in DEFAULT-effective-config-2026-12-30.md.

## Product behavior
- Job retry policies accept either the existing single operation or an explicit operations list. Both forms inherit the exact common JobPolicy defaults for omitted fields. Shared policies expand to the same operation-policy map used by both backend startup paths and preflight; duplicate targets (including overlap across groups/single declarations), empty targets, both target keys, null and unknown fields refuse. Existing definition validation still rejects nonexistent/non-job targets and attempt counts outside 1..10.
- Existing effectiveConfig shape and provenance retained. Indexed job-policy override entries add targetCount, without exposing arbitrary operation names. Product guide documents grouping and conflict behavior.
- No last-wins merge, wildcard targeting, stored schema, fingerprint, authentication or release change. Existing persisted job retry snapshots retain their original policy.

## Executed evidence
Disposable sandbox, Rust 1.101.0 and locked dependencies. Clean checkout of ac2aa53ff1624b8d2d48f5dfa0632745ae478fff, matching tree. AIP_TEST_NO_DB=1 cargo test --locked -p aip-service --features mysql --lib effective_config::tests: 12/12; triggers::tests: 7/7. Three new tests cover group expansion and conflicts, existing facts/attempt validation, and redacted grouped provenance. cargo check --locked -p aip-cli --features mysql passed in 6.02s. Pinned rustfmt check on all three changed Rust files passed (zero diff). Earlier overlapping candidate tests are not counted as final evidence.

## Reconciliation and remaining
Main advanced independently during development; overlapping defaults/report work was intentionally discarded instead of force-updating or replacing the existing report. Only complementary grouped policies were reapplied and verified against the newer main. No live DB, full release suite, generalized cross-resource named-policy inheritance, default-version migration or authorization activation change. Checklist and RELEASE_BLOCKED unchanged.
