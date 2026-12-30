# CLEAN-02 — independent survey priority validation

Status: independently authored replacement candidate, not overall acceptance.
Baseline: exact product main d349325ecf7a8db168ae10bbc9b50f31fed20e60.
No product implementation, public contract, release gate or existing test removed.

The synthetic ecological survey domain is newly authored: survey publication controls station visibility; risk/day are independent scheduling attributes; disclosed and verified observation flags control a correlated count. It does not use source-derived personal project implementation, fixture, API or data. It exercises ordinary worker-free reads.

| Technical condition to preserve | Independent evidence |
| --- | --- |
| Deterministic multi-key descending/ascending public order | Risk, verified finding count, observation day and ID, including tied risk/count/day, compared to an independently expressed PostgreSQL SQL oracle and literal expected order. |
| Filtered correlated count and public summary | Disclosed+verified findings only; a zero-finding station and empty released survey; separate survey count. SQL oracle and literal counts. |
| Hidden/private/other-group exclusions | Embargoed survey, unpublished station, undisclosed and unverified observations; equality filter on excluded group and hidden station returns empty. |
| Public results independent of authentication | Anonymous, two distinct fixture actors; full results and summary agree with SQL oracle for each. |
| Bounded pagination | Offsets 0, 2, 4, 6 and 30, page size 2; beyond end empty; oversized page rejected. |
| Count release is not source row release | Direct source-row query refused for every caller. |
| Persisted recomputation | Change fixture data directly in the disposable DB (not app-authored business code), restart service, verify changed ordering and summary counts. |
| ID wire consistency | Both decimal-string and safe-number modes; generated bindings and service contract fingerprint generated/checked in fixture startup (SDK runtime parity not claimed). |

Executed locally:
- Node v24.24.0, PostgreSQL 17.12 loopback disposable isolated database with fresh schema per test.
- Exact main CLI built by recovery worker under Rust 1.98.1; copied executable SHA-256 ee4ab36dab3b42f838cd8b01703005ad47d9d63dcec2eeb4dbb104fb4c5fc2fc.
- `aip service check product/tests/fixtures/independent-survey-priority/app.aip --for-postgres-init`: PASS; executionDigest 3a1305d42d4b56e5dc1b06f82419380b097ea5c9f64a36297898543be5aace70; workers.required false.
- `node --test product/tests/ordinary-survey-priority-native.test.mjs`: 2 tests PASS, zero failed/skipped; actual PostgreSQL service HTTP and SQL oracle, both wires. Initial test-only template placeholder typo corrected before final successful run; no product code changed. Cluster stopped.
- SDK semantic manual/release-call workflow includes the new test additively; hosted run NOT_RUN.

This is a prerequisite, not a full replacement for original application-specific source replay or private-row functionality. Historical APP-01 ranking documentation/fixtures and canonical, legacy and language fingerprint goldens remain unchanged until all technical assertions and deliberate exact regeneration/reconciliation are completed. CLEAN-02/CLEAN-03 status not promoted; RELEASE_BLOCKED unchanged.
