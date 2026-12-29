# Constant assignment range validation (LANG-02 / DATA-06 / BIZ-04) — scoped E1

Status: **actual compiler correctness repair, no checklist promotion or release claim**.

## Existing domain and defect

Int and Text storage fields already carry a declared inclusive range in facts. Historical `6526d308586db0d614d6ab7f17ab60eea15925b6` deliberately preserves schema compatibility by enforcing Int constant assignments in sema and the runtime write path rather than adding a new DDL constraint. Current exact source anchors:

- `crates/aip-definition/src/sema.rs` baseline blob `c95e0a1e0a94a63949eef9ec8a85a48a4577d244`: direct constant Int assignment already emitted `DEF.BAD_RANGE`, but Text literals and fixed create/update effect literals were not checked.
- `crates/aip-read/src/scalar.rs` blob `4c50184bb7613908734078e30d98aa9934644a62`: ordinary runtime field validation measures Text by Unicode code-point count and Int by signed value.
- `crates/aip-read/src/sqlgen.rs` blob `5f0a0b47b7895f44341136c0313e05cd7b9cdb62`: managed ordinary Text ranges produce a `char_length` CHECK; Int compatibility intentionally relies on write guards. `crates/aip-write/src/lib.rs` blob `79ef6ab745e244ce7feb4e12725445f81e1295b0` checks ranged assignment results including effect creates/updates and adopted ordinary Text.
- The prior native adopted-Text regression `product/tests/ordinary-external-text-range.test.mjs` blob `7b65e2dab11ed3bbb3d9722822b266bea1bfc30e` exercises dynamic `rawLabel` copies on direct/create/update, not an impossible constant. The existing runtime subcases remain reachable and unchanged. Existing inspected `conditional_update_effect`, `expr_arith`, `general_update`, `expr_refs` and `expr_compose_bundle` source tests use dynamic arithmetic/patches or in-range fixed Text. This is scoped source review, not a full runtime test run.

The compiler now detects impossible constant writes using the existing declared bounds and emits the existing diagnostic before execution. The existing direct Int diagnostic/order is preserved; typed create/update effect assignments share the helper. Dynamic expressions, comparison/filter/match values, nullable null behavior, encrypted Text's separate validation path, type mismatch behavior, public grammar, facts of valid definitions, wire/authorization and DDL are unchanged. A previously accepted definition that contains an out-of-range fixed assignment is now rejected instead of relying on runtime refusal. No valid successful write under the existing bound is excluded. Reviewers must not infer deployment or adapter verification from this repair.

UX0: ordinary invalid literal values are caught in the definition, so no extra app-specific precheck, extension or runtime-only discovery is required. Other UX levels, partial overrides, workflow composition and managed-provider capabilities are not added.

## Exact source and actual validation

Stage base `55bb98c869de7e859b1480bd17d4475f4bdceb39`; exact original candidate `29ccdd0389fe56a3a103ddaf7197d39addef526b` tree `9001ebe71d6b3ada14666320ce254470bf55ea24`.

- `crates/aip-definition/src/sema.rs` blob `abf3a5cab02f4216666db1eb7d29076df1abc6e7`.
- `crates/aip-definition/tests/constant_assignment_ranges.rs` blob `6a2adbe861ba237988073ec531710753230ad664`.
- Neutral Batch/Ledger independently designed definition. Controls include in-range Korean/astral/combining character sequences, both Int bounds, nullable direct null, dynamic field copies, out-of-bound comparison value (not assignment), and wrong literal type. The six new tests exercise five forms and check definition facts/digest equality across forms for valid variants. Negative cases include below/above Text lengths and Int bounds for effect create/update, plus the historical direct Int diagnostic.

Independent integration reviewer materialized exact current source closure and reused recovered Rust1.98.1 with offline pinned serde_json 1.0.157 + sha2 0.10.9. Original exact sema plus new test, actual baseline `cargo test --offline --test constant_assignment_ranges`: **3/6 passed, 3 failed, exit101**. Direct out-of-range Text accepted, create effect invalid constant accepted and update effect invalid constant accepted. Raw SHA256 `20cb1662a85ba25957858189c70c6b0afa9a9d8d7449a29227ef8ece486cef96`.

Original exact candidate expanded focused actual test execution: **52/52 passed, zero failures/skips, exit0**: 12 library unit, 6 new constant-range tests, signed_int_ranges5, bounded_update_effects3, latest_effect_values7, physical_line_endings4, string_literals7, string_host_parity1, host_constraint_parity2, host_read_parity3, host_write_parity2. Raw SHA256 `57bd53fa6c0ca2e50faba28d8b87dd6380084908b75d33722381b6bf399b08be`.

Additional independent existing compiler targets, actual **31/31 passed** on the same candidate source: general_update3, expr_arith26, bounded_update_parent_id1, database_defaults1. Extra raw SHA256 `4997d3d632cda5a493a6a1a63a4a3884b5e0eff3d8384149c7b712d500d724f5`. Total distinct scope **83/83** (52+31 actual executions).

Actual separate print-only positive-control harness (restored, not a repository test change) compared baseline and candidate valid and dynamic facts digests. Both stage and old-main source produced exactly the same two hashes, in the same order:
- `b775294b4f2552888da13e638153bcc40f39a7fd88074e3077c77d1c6132be5b`
- `da57fc54bf83ad1a22708a9d0a86e8c1319b89a7d804141f8dc40d85b6fb8a06`
Stage temporary baseline/candidate raw SHA256 respectively `6841bca893ee0c80958fdf33e601383614463b6d2a9fedb3f893023f3333a13d` and `fb3b6ff9f95804c67440ea79c0893778ca9f7c458e36b1d837f0816284747b46`. This is measured positive facts parity, not a new/generated SDK fingerprint claim.

Rustfmt (recovered 1.9) was applied to the new test file only; no entire existing sema reformat. Targeted rustfmt check passed and exact formatted test blob `6d1042964862359dbdff4675c81f6a3f46d63681` passed all 6/6 regression tests, no fail/skip, raw SHA256 `761aa4127d71bcb4084c5b4bb176aef5a66e3b8eb7affa9746473ba85ce80368`. Compiler source blob `abf3a5cab02f4216666db1eb7d29076df1abc6e7` unchanged. The evidence checkpoint retains the original code/test; the integration reviewer will overlay only this exact verified formatting-only test blob before updating the integration stage.

Raw evidence archive (both source paths, baseline, candidate, positive digests, formatted tests): Library `libfile_f701067754908191bfeb77508f0e0828`, ZIP SHA256 `b802180b15d688bb581cb492fd9b372d7d685a35a7770d8c2ff6b27ef15012c4`.

This is actual scoped compiler/source verification, not the full workspace, all native/compiler integration targets, pinned Rust1.101, live PostgreSQL/MySQL/HTTP/SDK/provider, hosted CI or RC. No checklist row upgraded; RELEASE_BLOCKED remains. Old-main-path compatibility is independently validated in its own receipt.
