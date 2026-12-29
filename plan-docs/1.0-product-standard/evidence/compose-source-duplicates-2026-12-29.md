# Compose declaration uniqueness — exact definition compiler receipt (2026-12-29)

## Scope and defect
- Stage base: `b37c51b00b212f8260f336513ed4538c4d84fdc4`, tree `404a2cc416d50fb0706a7ea60aa9db540896be4a`.
- Tested candidate: `32fe9efca1212f6cebc4c94ffdebdf70da997a30`, tree `2efd89b39cfab78f71412255125b07ea6e1c51ec`.
- Changed source: `crates/aip-definition/src/sema.rs`, baseline blob `abf3a5cab02f4216666db1eb7d29076df1abc6e7`, candidate blob `0b42abd5e50a56bef32969a9bb0af9af22ccf769`.
- New test: `crates/aip-definition/tests/compose_source_duplicates.rs`, blob `b82f189a9b155c5490241eceb69fae882d41030b`.

A/E compose declarations could repeat a create target and silently replace its earlier source list at semantic map insertion; H already rejected identical raw object keys. Compose source lists could also contain repeated canonical paths (including equivalent field aliases or current resource identity aliases). This violates ordinary declaration uniqueness/no-last-wins intent (F09). Reject repeated target and canonical identical source path with existing `DEF.DUPLICATE`, preserving valid order, facts, path identity, and independent targets sharing a source. No change to grammar, transition/field list deduplication, access policy, runtime or provider semantics.

## Actual execution
Root reconstructed the isolated definition crate from exact Git source and used cached Rust 1.98.1, offline Cargo, stage lock-pinned dependencies. Same original compiler source with the new integration regression establishes the baseline. Candidate uses exact changed source and new regression.

| Run | Result | Raw log SHA-256 |
| --- | --- | --- |
| Original compiler + current regression | FAIL: 2/5 passed, 3 failed, exit 101 | ce081405ea1fa2e5c28756ccccd436e6fa1d13bbbff143390a5dbc81e0718760 |
| Candidate expanded definition suite | PASS: 88/88, no failures/skips | 36b5bc45d39a440f24f590acee85cb930b91e9b14f7c1e7415e5aa4418f200ab |

Baseline reproduced repeated resource, exact source duplication, and canonical alias duplication. Unique declarations and H raw duplicate-key rejection passed baseline. Candidate checks five authoring forms, canonical facts/digest parity and source ordering for valid neutral WorkItem/Slip/Artifact declarations; repeated target rejection in A/E; H's existing duplicate-key rejection; exact and alias duplicates across the authoring forms. Expanded run includes 12 definition unit tests and 76 selected integration cases, including previous physical-newline and constant-range regressions.

This receipt is compiler-only. Native database, HTTP, SDK execution, provider behavior, full workspace, pinned release toolchain, hosted verification and RC are NOT_RUN here. No canonical checklist completion, release promotion, mandatory gate changes or production claim. Test-only formatting and old-main candidate validation are separate follow-up checks.
