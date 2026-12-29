# Compose declaration uniqueness — exact definition compiler receipt (2026-12-29)

## Scope and defect
- Main base: `c8f5254cb3c56b2c236854e885be6292d39cb0f3`, tree `f5d4349c039a1bdd53ababc00b9f8c9f17061089`.
- Tested candidate: `96a76b0d458eaaedc2bcd3923d022e1c901bcc0c`, tree `290ec52665700e40ea99a13e3622d5069264585b`.
- Changed source: `spikes/spike-v1-fixture/src/sema.rs`, baseline blob `abf3a5cab02f4216666db1eb7d29076df1abc6e7`, candidate blob `0b42abd5e50a56bef32969a9bb0af9af22ccf769`.
- New test: `spikes/spike-v1-fixture/tests/compose_source_duplicates.rs`, blob `45116169f503b4983f2c5459cfd0e16350860104`.

A/E compose declarations could repeat a create target and silently replace its earlier source list at semantic map insertion; H already rejected identical raw object keys. Compose source lists could also contain repeated canonical paths (including equivalent field aliases or current resource identity aliases). This violates ordinary declaration uniqueness/no-last-wins intent (F09). Reject repeated target and canonical identical source path with existing `DEF.DUPLICATE`, preserving valid order, facts, path identity, and independent targets sharing a source. No change to grammar, transition/field list deduplication, access policy, runtime or provider semantics.

## Actual execution
Root reconstructed the isolated definition crate from exact Git source and used cached Rust 1.98.1, offline Cargo, old main lock-pinned dependencies. Same original compiler source with the new integration regression establishes the baseline. Candidate uses exact changed source and new regression.

| Run | Result | Raw log SHA-256 |
| --- | --- | --- |
| Original compiler + current regression | FAIL: 2/5 passed, 3 failed, exit 101 | 787bb216fb341fa57262b4dee9d8f5bdf50d05f15bcce9e7494732414139b2a9 |
| Candidate expanded definition suite | PASS: 88/88, no failures/skips | 783809d0d18523c58e6e4c91d4e54b645284102e8de4b46d3a9c4d23b6cf98e4 |

Baseline reproduced repeated resource, exact source duplication, and canonical alias duplication. Unique declarations and H raw duplicate-key rejection passed baseline. Candidate checks five authoring forms, canonical facts/digest parity and source ordering for valid neutral WorkItem/Slip/Artifact declarations; repeated target rejection in A/E; H's existing duplicate-key rejection; exact and alias duplicates across the authoring forms. Expanded run includes 12 definition unit tests and 76 selected integration cases, including previous physical-newline and constant-range regressions.

This receipt is compiler-only. Native database, HTTP, SDK execution, provider behavior, full workspace, pinned release toolchain, hosted verification and RC are NOT_RUN here. No canonical checklist completion, release promotion, mandatory gate changes or production claim. The old-main test preserves the existing crate import; the source patch is identical to the promoted stage layout.

## Additional actual controls and archive
- The valid unique declaration digest, measured with a temporary print-only control and then restored, was identical baseline → candidate in both layouts: `617d2ee30aa365a77717990d6b625242f02bbc13b480ba3eda794546e2650143`.
- Complete raw outputs (both layouts, baseline/candidate and formatting checks): Library `libfile_87eb1e92020c8191871ff40acaaa5a9a`, zip SHA-256 `1f99a76cb3632a1a339f2dcc2c17cfcb6dfcec328db717232006354f5d4490cb`.
- The exact source sema remains unchanged. Root formatted only the new test; final formatting-only test blob, below, will be overlaid by root's integration commit. The new test rustfmt check passed and its formatted version actually passed 5/5.
- Main formatted test blob `ae1b49be962f2790b871dd7a00916e3776ae5a18`, actual 5/5 log SHA-256 `9ab080c49698f4c0969ec0de0443fc0699ca51768922ef376af71a8b3e36f59f`.
