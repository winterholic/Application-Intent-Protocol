# Physical line-ending parity (LANG-01) — scoped E1

Status: **verified narrow compiler correctness repair; no checklist promotion and no release claim**.

## Defect and scope

The existing E/H authoring readers normalize physical LF, CRLF and CR before tokenization. Direct A authoring passed the physical source unnormalized to its lexer: a line comment only terminated at LF, so an A file with `actor principal` followed by a comment on CR-delimited lines could silently compile with its following resource declaration missing. Unknown declarations could disappear in the same way. An actual physical CR in a directly quoted A string could also be accepted although physical newlines are already rejected and host forms normalize them.

The common `load_str` entry now uses the existing `host::normalized_source` after the original byte-ceiling check. Escapes written explicitly as data, such as a CR escape in a docs summary, remain unchanged. Existing LF/CRLF semantics, BOM behavior, limit, public types/wire and authorization remain unchanged. No new grammar, Int range or field semantics. The direct public CLI-flow entry is exercised through the actual definition crate, not by a mocked parser. Direct lower-level parser APIs were not changed.

UX0: ordinary files from different editors now preserve the same read exposure and declaration facts without application code or a separate preprocessing step. No new UX1–UX5, partial-override or composition semantics; this repair does not establish provider or backend support.

## Exact source and actual verification

Stage base `e29b3da2f7f606d99cc4e32fcfa3c9ba1bb659e3` (source `ea44c2faf5a54646bcda097e0cbc69e05625ffdf`); candidate `8685a0606359700208f8f53dfc25a3bfb3501534`, tree `f41625a60f66bc50caecb878942151a64866cd16`.

- `crates/aip-definition/src/lib.rs` candidate blob `07402c2afb1af41d2ac50853be3ff5aad454f108`.
- `crates/aip-definition/tests/physical_line_endings.rs` blob `6cf7e9b5798a8811b5d3ef197300dff83cc76c78`.
- Neutral fixture declares `actor principal`, an inventory resource and bounded ordinary read. It compares actual facts and digest for all five literal authoring surfaces × LF/CRLF/CR (15 cases) and exact escaped-CR metadata. The malformed-line / literal controls and byte ceiling are independent negative cases.

Independent integration reviewer materialized exact definition source closure (the 19 library modules, existing active include fixtures, test and manifest), used cached Rust 1.98.1 and offline standalone crate manifest with the current stage lock versions serde_json 1.0.157 and sha2 0.10.9. Actual baseline `cargo test --offline --test physical_line_endings` with the newly added test and original library: **1 passed, 3 failed, exit 101** (silent missing resource, swallowed unknown declaration, accepted physical CR in a quoted literal). Baseline raw log SHA256 `45b90f9d12bda3bbd6ee10c0e9beed5ce7d5f5dbb3b5fc476c66f743806631f1`.

Actual exact candidate: **12/12 library unit tests + 4/4 focused integration tests, 0 failures/skips, exit 0**, with `cargo test --offline --lib --test physical_line_endings`. Candidate full scoped raw log SHA256 `95f40c3297c64ed257d9de0073f5b34c021bc9c6d13e5494b3c91dd031f37e41`. The initial combined unit-test attempt was incomplete because the isolated harness omitted the `cfg(test)` source `tenant_model.rs` and failed to compile (raw SHA256 `9ca202791946cd73ca927cd161478b3cb21fbecd531a85004881d28c695867f7`); exact blob `0cc3ca6f5264b9716d09422ea06a2aab32dece5d` was materialized and the full scoped retry passed without changing candidate code.

Raw baseline/candidate/harness evidence archive retained in Library: `libfile_a155ab8e39208191935973afd8a9c54f`, ZIP SHA256 `0fac325547cda66a44a5b6e567a652ef94687437cb5196555a96b0594c83c9c3`.

This is actual source execution of the definition crate on the recovered local compiler. It is **not** the full workspace, pinned Rust 1.101, all integration suites, generated SDKs, DB/HTTP/provider tests, hosted CI, RC or release evidence. The language checklist remains IN_PROGRESS and RELEASE_BLOCKED. Main-old-path validation is separate and is not inferred from this result.


## Final test-only formatting checkpoint

Recovered rustfmt 1.9.0 formatted only the new integration test; existing lib.rs unrelated original formatting is preserved. Actual rustfmt --check on the new test passed. Exact formatted test Git blob `efda12c1334e588b9b3413d594c94f188e58921c` was independently executed with the same offline Rust 1.98.1 and original dependencies: 4/4 passed, 0 failed or ignored, exit 0. Raw formatted test report SHA-256 `6e4a3a7c01ede1e03df90db56701d7809c3b710093ac3b0e384306514d4a3806`. No product source change from the earlier actual 12/12 library and 4/4 integration proof. Full workspace/RC remains NOT_RUN.
