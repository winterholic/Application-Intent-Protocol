# DX-02 / OPS-06 / RT-01 — Typed selection validation on empty successful results

Reviewed base: 54e414803ac15d04a0bf30fcb912a6248a9b721c (tree 13ace8f77fe18d402cb2a6833b0c2800a7a5d22a). All 75 source/test pins fetched through GitHub and individually verified using git hash-object before editing. This report concerns two TS source/test paths only; no overlap with Python SDK or previous HTTP fix.

Existing typed read validation checks root selector metadata and then loops over returned rows. The actual field/relationship projection validation was bypassed when there were no rows. A matching-fingerprint success envelope could therefore attest invalid or undeclared selection despite populated results failing the same agreement. Local synthetic HTTP server responding with successful empty rows reproduced the first read accepted, second accepted from cache, cache size 1, server read calls 1. The same product SDK's real SSE reader yielded a malformed empty snapshot.

## Actual results

- Node 24.24.0, before patch: target suite 5/9 pass, 4 failures (three actual distinct failed cases plus parent test aggregate). Twelve malformed projections all accepted by old client. Actual loopback JSON false cache and SSE false snapshot independently confirmed.
- New structural projection check runs once before any row checks and validates root scalar presence, duplicate keys, relation allowlists, depth, target descriptors, and root-only bounded collection scalar selections. No existing row data checks removed. Empty to-one visibility-only selection is intentionally preserved; valid empty root/to-many returned data retained.
- Exact final candidate target: 9/9 pass. Actual loopback rejects bad response twice with CLIENT.PROTOCOL_ERROR, cache size 0, two server reads; malformed SSE snapshot rejected before yield. Valid empty JSON stores/cache hits and valid SSE emits zero-row snapshot.
- 22 portable TS suites, final 256/256 pass (includes the 9 focused tests, not additive), zero fail/skip. Native process/database integration suites excluded, no claim full product native worker/DB or external-provider test. Standalone tsc unavailable; Node strip-types actual test execution only. The separate node --check attempt cannot parse type-only import syntax; not treated as a pass.
- Original path Git blobs: typed.ts ccfeca9e2fe8f8e9e9477ed90953b5a382ea1abd and traverse-many.test.ts 7ad224db76d04ef400b59b9b13744b986a4f28be.
- Candidate path Git blobs: typed.ts 8d4fd0c720bc424e2a0478b835e3fc326cda8637 and traverse-many.test.ts 775622deb1acc71d8baa29d8375b1e0c4dd7da00.

This is client response-contract hardening, not a server authorization bypass demonstration; real product server independently validates request. No WBS change, no release or remote edits. 

Raw archive 48,896 bytes SHA256 `6cec40feea105a18736081785543be1be4b0f8817740fc9a946e2fd2d9e94387`.
