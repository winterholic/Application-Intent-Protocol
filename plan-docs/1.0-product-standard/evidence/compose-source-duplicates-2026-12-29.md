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

This receipt is compiler-only. Native database, HTTP, SDK execution, provider behavior, full workspace, pinned release toolchain, hosted verification and RC are NOT_RUN here. No canonical checklist completion, release promotion, mandatory gate changes or production claim. The old-main layout was independently executed; see its separate receipt.

## Additional actual controls and archive
- The valid unique declaration digest, measured with a temporary print-only control and then restored, was identical baseline → candidate in both layouts: `617d2ee30aa365a77717990d6b625242f02bbc13b480ba3eda794546e2650143`.
- Complete raw outputs (both layouts, baseline/candidate and formatting checks): Library `libfile_87eb1e92020c8191871ff40acaaa5a9a`, zip SHA-256 `1f99a76cb3632a1a339f2dcc2c17cfcb6dfcec328db717232006354f5d4490cb`.
- The exact source sema remains unchanged. Root formatted only the new test; final formatting-only test blob, below, will be overlaid by root's integration commit. The new test rustfmt check passed and its formatted version actually passed 5/5.
- Stage formatted test blob `95810f593094e3844024f6ea3bdcd6d8e893e923`, actual 5/5 log SHA-256 `df82c410d4b626370bbcef7615ff88d05a1be857b619b2438dbddacc9aea0677`.
