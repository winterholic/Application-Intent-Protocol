# RC-01 — post-integration portable and documentation verification (2027-01-01)

Exact clean tested source `2e224b9d90596303e93424631497547811d6d4e2`, tree `a8a3d1c7bfdc32d70d5cfea6fc17b033f81ce549`. This includes the first two Python async stream lifecycle corrections, neutral product manifest-gate separation, source documentation correction, and bounded conditional multi-row test/manual proof. It does not include later candidate changes.

The actual pinned Rust/Cargo1.101.0 linked CLI was built from owner source `f53e1c2fc0fefe4f1333fd83abd73886788bec4b` (tree `8b3a478eaea14c1eb6f1cb4a4d9fc12222e9cc70`), executable SHA256 `dd7ddb2efa00e9055409bc977b0415c45d934ff61148ad19e878f23d125a4597` independently checked again. Exact Git comparison of crates/engine/root Cargo manifests and lock/toolchain files from f53 to the tested source was empty. No new Cargo build; the prior exact f53 full local fast24/24 is a separate receipt, not automatically rerun here.

Commands actually run on the clean isolated checkout:

- `bash tools/verify.sh --portable`, pinned TypeScript7.0.2, Node24.24.0 and Python3.12.16: **816/816 PASS**, Node560 + Python8 +16 +232; no skip or failure. Includes integrated SDK source behavior, not an installed wheel or all native cases.
- `node --test product/tests/doc-aip-examples.test.mjs product/tests/doc-drift.test.mjs`, actual immutable CLI required: **13/13 PASS**, no skip. Historical untracked-path reference is now corrected; no fake package directory. Real complete examples and intentional fragments accounted for.
- `python3 tools/feature_catalog_doc.py`: actual current feature document PASS.
- `node --test product/tests/fixtures/ordinary-receipt-ledger/manifest.test.mjs product/tests/fixtures/ordinary-receipt-ledger/targeted-manifest.test.mjs product/tests/fixtures/calibration-reference/reference-designations.test.mjs product/tests/fixtures/ordinary-receipt-ledger/review-envelope.test.mjs`: actual **21/21 PASS**. These are the exact product Verify neutral selector replacements.
- `python3 -W error::ResourceWarning -m unittest product.tests.test_release_candidate_required product.tests.test_rust_lint_gate`: actual **75/75 PASS**, including fail-closed structural checks for the old required historical lane. No native or hosted legacy workflow execution is implied here; earlier independent old36/36 paired run is distinct.

| Raw log | SHA256 |
|---|---|
| portable.log | f24f54dcf107d6aa6bbd9be7ba6877cb0f06d49c7d47c3a97b6bb459e9cc6d69 |
| docs.log | 343fd83243dfcdc92fc8e6bdef93aa80f18dc14f6bb9aa2894d72615470f773d |
| features.log | 5275f2230d7035cc72e3ead3f2779db81f9046d50c1109dedf7637cf5dd1e80b |
| neutral.log | da6afa592d0fd05db893352d13a86c5d9f954cdf5d9d9fec880ddb62dcab3b4c |
| structure.log | 3d0bb5a42c44069bb70cd6e823da4950556d57759918aaec036add184f8c3ebe |

Private retained raw archive SHA256 `4c4d90a5673059c4b934da81f4ec7eb63380129f15f7f09284e6b5cedb9451ee` contains all five complete logs and exit statuses. All five actual commands exited zero. No new acceptance status; existing mandatory Python pyright failures, live Worker/host and full hosted RC remain unresolved. RELEASE_BLOCKED remains.
