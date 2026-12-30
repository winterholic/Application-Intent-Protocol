# DX-08 native author CLI and shipped-flow acceptance — 2026-12-25

## Exact source, environment and binary
- Actual clean Git worktree at `c1842e1eb3a760b59dafb8f6823f57d5fd7610f3`, tree `b75cdba422a6c1020154b7f4747801a9c306a3e2`; source clean before and after native runs.
- Actual locked native `aip-cli` build succeeded. Initial offline dependency cache miss resolved through the normal official locked Cargo dependency fetch. No isolation change, external worker or provider.
- Rust/Cargo 1.98.1; real synthetic PostgreSQL 17.12, fresh isolated loopback database; stopped cleanly.
- Built AIP CLI 1.0.0 embedded the exact source SHA. Binary SHA256: `98492f325cfaa497c63759baec1257aaa1972aa356495e4c68c45e9fb607428c`.

## Actual results
- Native documentation/author test suite: 7/7 passed. All 11 complete DSL documentation examples were executed by the real CLI; decimal and safe check, catalog, explain, diff, generation exercised. Two explicitly partial fragments are not counted as complete executable definitions.
- Three independent shipped/documented flows: Getting Started, event-checkin, folder-notes (UUID) — 3/3 passed on the final run. Real check/init, TypeScript/Python generation and readiness fingerprints, owner/other/anonymous reads, contract and unexposed-field refusals, owner write, same-key replay, outsider denial, exact SQL resulting rows and actual generated Python source client against loopback HTTP.
- Initial folder fixture never reached HTTP because the test harness seed SQL inserted two UUID values into one column row. Corrected only the independent harness, then the fully repeated 3/3 passed. No product defect or source change inferred from the harness error.

The actual raw native evidence and recipe archive SHA256 is `13e02a63a41cf915522d11864034645ae864fec17cfa7878631e537025c8fc16` (16,046 bytes); no JWT or private key in the receipt.

**Partial DX-08 acceptance.** Fresh exact checkout and agent-executed docs/sample stale detection are now real evidence. Independent human trial, installed SDK/package full outside-checkout release flow, DX-07 multi-agent measurement and the full release gate are not established. No WBS DONE promotion, release publish, production database, external provider, or direct CI claim.
