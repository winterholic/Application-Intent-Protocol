# CLEAN-02: Independent installation and principal-retention fixture

Scope: replaces two application-specific CLI verification selectors in the existing required parity and worker lanes with an independently constructed ordinary metrology shop. No product executable change or release decision.

## Acceptance mapping

- Actual transactional install of benches and gauges, then authenticated correction; deleting a missing bench and its dependent gauges simulates incomplete installation. First INSERT of a missing bench succeeds within the transaction, next duplicate fails, and the entire committed state remains identical: no repair, no overwrite.
- Generated ApplyContract includes all three explicit transitions; native read returns every installed gauge. Separate manifest fixture continues to exercise SDK-based reconciliation and permission checks.
- Planned nullable field addition is Safe; wrong digest is refused without changes; exact digest applies and the new nullable field is verified while every old row/column value remains unchanged.
- Existing prefix search is explicitly narrowed to exact badge by the caller. Unknown name and missing ID do not delete; a prefix shared by different technicians is not an exact badge.
- Physical removal of an unbound technician retains exactly one audit row with correct actor, transition, via, prior badge and null after-value. Ordinary and inactive accounts cannot retire the technician.
- A bound referenced principal blocks deletion with REFERENCE_CONFLICT / never; revocation disables, but preserves the principal row and the same refusal. Audit remains empty and target remains readable. Restart preserves bindings, deletion and the idempotent replay receipt.
- Both current ID representations are verified. Native fixture uses the official TypeScript SDK with actual generated contract and HTTP, not a mock database. It does not claim original source parity, generic import, or a new principal deletion policy.

## Actual test evidence

Linked product executable from 52b2b85efa15c44936c76ec05143c0e5eee55e22, SHA-256 9406b263b1519e84367952ffc78d6c4f21df3d9b78c392fa8b44afdf742e1a43 (subsequent cursor source adjusts generated Python optional wrapper; declaration and CLI runtime exercised unchanged). Node 24.24.0, PostgreSQL 17.12, disposable test schema per test. node --test product/tests/ordinary-metrology-registry-native.test.mjs: **4/4**, zero left-over test schemas; native log SHA256 b18aad2efb8bca22ec76a2250af44acf89ed482bb24ee35355c90ac8775fbe37. Official SDK rerun after retirement: 4/4, zero leftover schemas; log SHA256 d2e7cf9de2c44ccc2c48ca48e072d7cce9bc86f45fb701074e29d6fce23ea552. Earlier test-harness mistakes in read envelope and replay-marker assertion were corrected; not product failures.
Original install source, product CLI tests, native post-order/ORM/import and worker gates remain. No hosted CI/full RC claim; original source equivalence and release remain unverified. Git history 9b1d8dc preserves retired tests.

## Current canonical corpus and gate checks

Repository generator produced all three pin sets with 159 → 161 entries; the only additions are kiln dispatch and metrology registry (ordinary independent fixtures). All 159 previously pinned values are identical. Actual unblessed golden checks on the integrated metadata architecture (13f9c226) passed 4/4, no allowances or golden relaxation. Required RC workflow policy 54/54; plan docs 178/0; 24 AIP examples checked with zero findings. The two legacy test file paths no longer appear in active source/workflow references.

Exact post-architecture linked product binary from 13f9c22662dcaaee9a9e299f2d1fb768105c2199 SHA256 1c291f0bf234f87920f033202ce6f55026664fd1a4fc910c7769fa793814e5cf. Re-run same official SDK native suite after retirement against this exact linked binary: 4/4 passed; zero leftover test schemas; log SHA256 ac4ac98e8cc5000d86557af8a77ee5138abc64d05ca3361228ae6f1f14e00a54.
