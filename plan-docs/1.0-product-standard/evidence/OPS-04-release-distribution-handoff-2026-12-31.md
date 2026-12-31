# OPS-04 / RC: read-only distribution verification at handoff (2026-12-31)

Baseline 2206438f7a9e4bde2837d8639786eaf1452cb227. Companion to the existing exact-inventory generator; no changes to public package names, owner approvals, supported targets, DSL, or publication policy.

The verifier rebuilds the expected inventory and hashes from the artifact bytes and caller-supplied tag and full SHA, and compares the canonical manifest and SHA256SUMS byte-for-byte without rewriting either. Missing, duplicated, or altered entries, stale metadata, wrong SHA, and unexpected files are rejected. The release workflow verifies after assembly and after each download before attestation, draft creation or package selection/publication. Fast local verification and the existing manual app-packages workflow include the regression tests. No new trigger or run dispatch.

Exact candidate blobs:
- scripts/verify-release-manifest.mjs: 9fe460c54c8c8e2b409574ca252e178373f98010
- product/tests/release-distribution-verify.test.mjs: 7738f25a7b526de3863d78fadcb8a30ec74af0a2
- Existing generator copied locally, matched blob 645efc56a85dc989d3f59fb0b69d94ed29550860.

Executed: Node 22.16.0, isolated file fixtures, substitute version-helper interface with current Cargo/protocol/IR constants. `node --test product/tests/release-distribution-verify.test.mjs`: 6/6 at 1.0.0; 6/6 at 1.0.0-rc.1 with npm/PyPI name overrides. Git blob hashes matched tested candidate bytes. Workflow integration checked structurally, not executed on Actions. This is E1 only. It proves consistency, not cryptographic authenticity of a wholly replaced bundle or actual archive contents; provenance/attestation, exact checkout, independent installed consumers and full RC remain required. Rust, DB, Docker and GitHub clone DNS unavailable in this session; no checklist acceptance promotion. No automatic CI, tagging, publishing or production change. UX: release operator integrity, no new app-authored work removed or partial override/composition attainment. RELEASE_BLOCKED unchanged.
