# Physical line-ending parity on current main's definition path (LANG-01, E1)

Status: verified exact old-main-compatible source and scoped tests; **not release, hosted CI or checklist completion**.

## Backport boundary

Main base `feb95f2f93d40769ac576711d5033452bcabcdd8`; exact source candidate `6330d77a2d3f22c0af1852baac7496802fa5d0ed`, tree `4cd54430e7f2400c387e432efafdeb18c07e94e6`. Current main still consumes the existing `spikes/spike-v1-fixture` package; the staged product promotion is a separate integration decision. The old main baseline library was byte-identical to the staged baseline `ea44c2faf5a54646bcda097e0cbc69e05625ffdf`, so this patch preserves the exact stage candidate library at its original main path:

- `spikes/spike-v1-fixture/src/lib.rs`: candidate blob `07402c2afb1af41d2ac50853be3ff5aad454f108`.
- `spikes/spike-v1-fixture/tests/physical_line_endings.rs`: candidate blob `7b872e9824580a56dd7b340a50e854cf6f0dc0e4` differs from stage test only in the import of the existing crate `spike_v1_fixture`.
- Existing standalone package manifest `2c5aa2fee14ca086113f461faa26e68f26ed9ecd` and lock `42812a98fdd0c05900d600659241899da72a1ed8` remain unchanged.

The direct A source had an existing divergent physical-CR behavior: line comments consumed the following resource or unknown declaration (the actor alone could compile), while E/H host forms already normalized physical line endings. Common loading now reuses the existing normalizer after the original raw-byte ceiling; actual physical line breaks in A strings consistently reject, but explicitly escaped CR metadata stays intact. No new grammar, public type/range, wire, fingerprint definition or authorization behavior. Canonical LF, CRLF and CR now agree for the neutral inventory/read example across all five forms. UX0 avoids app code/preprocessing, not a new UX1–UX5, default/override or composition feature.

## Actual old-main independent verification (not inferred from stage)

The reviewer materialized exact old-main library modules and current active include files, including test-only `tenant_model.rs`. Six surrounding source modules differ from the staged paths; this result uses the old-main sources. Recovered Rust 1.98.1, exact standalone existing manifest and lock (serde_json 1.0.157, sha2 0.10.9), no network. Relevant scope:

- Baseline with original library and new test, actual `cargo test --offline --locked --test physical_line_endings`: **1/4 passed, 3 failed, exit 101**. Missing resource, swallowed unknown declaration and accepted physical CR in a quoted string reproduced. Raw SHA256 `7d200b74626baf4115048bae85237df31859d309f2170469d67c879a74b89d31`.
- Exact candidate, actual `cargo test --offline --locked --lib --test physical_line_endings`: **12/12 library unit + 4/4 focused integration tests, zero failure/skip, exit 0**. Raw SHA256 `78df032577bf88e3c924bab00b630286249c83135a7df2805f78f1f7d7faeffc`.
- Raw retained evidence archive: Library `libfile_4cf03514a2e48191bdee3ed008babfce`, ZIP SHA256 `3247ecd81292ee4c530edfc75a3bc0811e7556c1003a8adcce2c4033599c1523`.

The recovered rustfmt 1.9 check also found existing unrelated library formatting and wrapping needed in the new test file. Preserve the preexisting library format; a final formatting-only new-test checkpoint and exact targeted rerun will be recorded separately by the integration reviewer. This receipt remains evidence for the original candidate hashes above, not a claim about a later unseen commit.

No broader language integration suite, full workspace build, pinned Rust1.101, generated SDK/DB/HTTP/provider, hosted CI or RC evidence. The LANG-01 acceptance remains IN_PROGRESS and RELEASE_BLOCKED. No old gate retired.


## Final test-only formatting checkpoint

Recovered rustfmt 1.9.0 formatted only the new integration test; existing lib.rs unrelated original formatting is preserved. Actual rustfmt --check on the new test passed. Exact formatted test Git blob `353ab33389d12fda16feeef0e74570c1a59a8ae3` was independently executed with the same offline Rust 1.98.1 and original dependencies: 4/4 passed, 0 failed or ignored, exit 0. Raw formatted test report SHA-256 `f5e6f3419342cd66077036d45c9e34db0a8440a1760da8c44aaa097e75c6398c`. No product source change from the earlier actual 12/12 library and 4/4 integration proof. Full workspace/RC remains NOT_RUN.
