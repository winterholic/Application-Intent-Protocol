# Existing main definition path: constant assignment ranges — scoped E1 (LANG-02 / DATA-06 / BIZ-04)

Status: **actual exact old-main-compatible compiler proof, not release, hosted CI or checklist completion**.

## Backport and contract

Main base `618d705ba93b74ca06121a9eff7da592a819a501`; code candidate `cab23550d6776b20a8f85cc97437dfa1c9417b7c`, tree `32d9c9ccefdc8f2c3de6f281a98505376dca959c`. Old main still imports its standalone existing definition package. The old-main baseline sema is byte-identical to stage baseline `c95e0a1e0a94a63949eef9ec8a85a48a4577d244`; no promoted-path assumptions or package/lock edits.

- `spikes/spike-v1-fixture/src/sema.rs` blob `abf3a5cab02f4216666db1eb7d29076df1abc6e7` is the identical original stage candidate source.
- `spikes/spike-v1-fixture/tests/constant_assignment_ranges.rs` original test blob `a6a0239720b5230cc1e33fd58700dc13b0a7ce51` differs from the stage regression only in import of the existing crate `spike_v1_fixture`.
- Existing manifest and standalone lock untouched.

Existing direct Int constant range checking and runtime storage constraints are the contract. The missing direct Text / fixed create and update effect checks let an impossible fixed assignment reach execution. This repair moves only already invalid constants to the existing `DEF.BAD_RANGE` diagnosis. Existing Int diagnostic, type errors, dynamic values, match/filter behavior, nullable values and encrypted Text remain unchanged. Unicode code-point length matches the existing ordinary scalar/SQL range contract. No new grammar, data/wire type, valid facts or authorization change, no DDL rewrite. UX0 removes a runtime-only discovery/precheck need; no new capability or checklist acceptance is implied. The independent source review of the existing adopted Text regression confirms it tests dynamic values; prior native tests were not modified and are not represented as rerun.

## Actual independent old-main execution (not inferred from stage)

Exact old main module closure and its current active include files and exact existing standalone lock materialized; recovered Rust 1.98.1 offline, serde_json 1.0.157 + sha2 0.10.9. Actual original baseline sema with the new test, `cargo test --offline --locked --test constant_assignment_ranges`: **3/6 passed, 3 failed, exit101** (direct out-of-range Text, create effect invalid constant, update effect invalid constant accepted). Raw SHA256 `525672bd7c5e181f88363a41d47fb2d4fc17222177419029d230300d735aa3e7`.

Actual exact original candidate **83/83 passed, zero failures/skips, exit0**: 12 library unit, 6 new fixed-range integration tests, plus signed_int_ranges5, bounded_update_effects3, latest_effect_values7, physical_line_endings4, string_literals7, string_host_parity1, host_constraint_parity2, host_read_parity3, host_write_parity2, general_update3, expr_arith26, bounded_update_parent_id1, database_defaults1. Raw SHA256 `55ad731993d75d16b308392b5f5eaaccb7e0d7fe6e6952f1dc7411723e02b7ea`.

Actual positive baseline→candidate facts digests, separate temporary print-only harness restored exact repository test after comparison. Both old-main and stage produced the same two hashes in the same order for valid constant and dynamic control variants:
- `b775294b4f2552888da13e638153bcc40f39a7fd88074e3077c77d1c6132be5b`
- `da57fc54bf83ad1a22708a9d0a86e8c1319b89a7d804141f8dc40d85b6fb8a06`
Old-main baseline/candidate temporary digest log SHA256 respectively `6530db7dd5a86af462aae4a0cbea03cbfa26da27da9be4c76b2a9ef08cea879a` and `8e5f0fe06b63a939993270a67df2903a46474c80491895925f1c3b42f2ad0be8`. This directly verifies the selected positive facts controls, not a full golden/fingerprint regeneration claim.

New test file only formatted by rustfmt1.9, targeted check PASS; exact formatted old-main test blob `e9707aa0c4883a711ebc1b19a5534891391362e5` reran **6/6 PASS**, zero fail/skip. Raw SHA256 `f48a46d7bb5e8f86121578a985fb899d4455acc8b54559cc190d15134c91fe9b`. Compiler source unchanged; no existing whole-file sema formatting. The integration reviewer will overlay the exact formatted test blob on this evidence checkpoint before main proposal.

Raw archive for actual stage and old-main baseline/candidate/differential/format runs: Library `libfile_f701067754908191bfeb77508f0e0828`, ZIP SHA256 `b802180b15d688bb581cb492fd9b372d7d685a35a7770d8c2ff6b27ef15012c4`.

No full workspace, all compiler/native integration suites, pinned Rust1.101, live PostgreSQL/MySQL/provider/HTTP/SDK, hosted CI or RC was established. Existing mandatory gates and canonical checklist statuses unchanged; RELEASE_BLOCKED.
