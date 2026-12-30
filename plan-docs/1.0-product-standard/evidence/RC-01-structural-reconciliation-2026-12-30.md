# RC-01 structural reconciliation and recent evidence routing — 2026-12-30

Inspected immutable main 859ab46b294bce41eb0550b31c1bcfe31a9560d3, tree 8f61cdc800fb0cafc29419ac96aebc910008f9ef. This is a read-only structural audit and evidence lookup aid, not independent product acceptance. Existing checklist states, historical classifications and release gates are unchanged. UX0–UX5, app code removed, partial overrides and composition are not remeasured by this tooling.

## Actual structural results

- 126/126 historical matrix IDs and crosswalk rows, exact historical status/class matches; 103/103 current IDs and 103 dependency nodes, 183 dependency edges.
- All unmapped new IDs explicitly declared (10): CLEAN-01, CLEAN-04, ARCH-02, LANG-04, DEFAULT-04, AUTH-02, FLOW-04, INT-01, INT-05, DX-02.
- No unknown target, duplicate ID, cycle or P0-to-lower priority edge. The candidate graph remains a candidate, not a proof of semantic dependencies.
- Status at inspected SHA: {"DONE":3,"IN_PROGRESS":19,"BASELINE_REVIEW":81}. P0: {"DONE":3,"IN_PROGRESS":18,"BASELINE_REVIEW":52}. No DONE increment.
- Executed the exact pure JavaScript audit and 10 negative controls in a JS isolate using the three documents fetched at the above SHA; all passed. The repository Node entrypoint is not yet executed in a checkout; no Rust, DB, full RC or hosted CI performed.

Run locally: `node tools/audit-product-standard.mjs --self-test` or add `--json` for machine-readable IDs, historical links and unaccepted dependencies. A dependency not DONE is an acceptance constraint, not an implementation-start prohibition. Fixed 103/126 IDs and priorities require explicit reviewed changes if the founder changes scope.

## Recent evidence candidates (not DONE)

These receipts were read at the fixed SHA; original historical candidate SHA and execution boundaries remain in the linked receipt. Blob IDs identify the exact inspected document, not a validated current product binary. Connections are candidate routing only, not complete assertion crosswalk or new independent execution. Before reuse, confirm code/test/dependency diff, match specific assertions to current acceptance, and independently review.

| Receipt | New IDs | Supported fragment / remaining limitation | Receipt blob |
| --- | --- | --- | --- |
| [LANG-AI-five-form-authoring-repair-2026-12-29-main.md](LANG-AI-five-form-authoring-repair-2026-12-29-main.md) | LANG-01, LANG-03, LANG-04, AI-02 | five-form diagnostics and canonical facts; full runtime and partial-override acceptance pending | `03c804117fad87ed2fe62bc58ae7893ca9f71f6a` |
| [SDK-DATA-python-window-snapshot-2026-12-29-main.md](SDK-DATA-python-window-snapshot-2026-12-29-main.md) | SDK-02, DATA-02 | generated selection snapshot; pair with native receipt; live service pending | `755eaa01abe845e5dae667a546d8ef84ed6516cc` |
| [SDK-DX-python-local-distribution-frontend-2026-12-29-main.md](SDK-DX-python-local-distribution-frontend-2026-12-29-main.md) | DX-01, OPS-04 | offline real wheel/sdist and clean install; full release artifact/upgrade pending | `24d1ee02d16348ae3cd903a14deb171852629a32` |
| [SDK-04-compatibility-catalog-parity-2026-12-29-main.md](SDK-04-compatibility-catalog-parity-2026-12-29-main.md) | SDK-03, SDK-04 | controlled actual SDK HTTP fixture; real dual-version service and policy decision pending | `a1a5dddc41f7ec96fbf58bbeeb39ed764e227b71` |
| [email-semantic-migration-main-native-2026-12-29.md](email-semantic-migration-main-native-2026-12-29.md) | DATA-01, OPS-02 | actual isolated PostgreSQL migration; large interruption and other adapters pending | `9750f7a51c9a5c87fbb6ddef36298bffd7458c65` |
| [nullable-aggregate-inputs-main-native-2026-12-29.md](nullable-aggregate-inputs-main-native-2026-12-29.md) | DATA-03 | actual scoped PG aggregate input checks; full cross-adapter and composition scope pending | `e90074783f29a1b94022902e911295c24abdb5f1` |
| [generated-identity-create-policy-main-native-2026-12-29.md](generated-identity-create-policy-main-native-2026-12-29.md) | SEC-01, DATA-04 | actual PG candidate identity and unchanged policy; internal-only create acceptance remains separate | `2af413173020c7f6c46e69ac4d14d96e551167fa` |
| [workflow-failfast-admission-main-native-2026-12-29.md](workflow-failfast-admission-main-native-2026-12-29.md) | FLOW-01, JOB-01 | actual PG coordinator/store; public listener, worker and MySQL counterpart unverified | `ac5656e5ec1285acdec81ad1e55496b40a45909e` |
| [mysql-workflow-redrive-main-native-2026-12-29.md](mysql-workflow-redrive-main-native-2026-12-29.md) | JOB-02, ARCH-05 | direct MySQL store 20/20 each layout; worker, CLI and MariaDB not run | `ce27805ebb565416137baeab1dac81347f86f3b4` |
| [http-offline-openapi-uuid-bounded-list-main-2026-12-29.md](http-offline-openapi-uuid-bounded-list-main-2026-12-29.md) | HTTP-06, HTTP-02 | offline projection schema tests; four CLI skips, REST ingress not established | `a0f92eae016a1c5ddb601d69e070ab52471abf88` |
| [AI-DX-author-loop-fixture-cleanup-2026-12-29-main.md](AI-DX-author-loop-fixture-cleanup-2026-12-29-main.md) | AI-02, DX-02, BENCH-04 | controlled offline ledger failure handling; no native compiler/database or comparative measurement | `f5c02e581f596fe95e8bd4aa863b8e7ff63f2612` |
| [rc-formal-artifact-source-inventory-main-2026-12-29.md](rc-formal-artifact-source-inventory-main-2026-12-29.md) | ARCH-01, OPS-04, RC-04 | source inventory regression; full artifact/source correspondence and attestation pending | `7d394cacc5cbbd419e4ec9212d0f88b63f753c03` |
| [BENCH-preparation-and-exploratory-s04-2026-12-28.md](BENCH-preparation-and-exploratory-s04-2026-12-28.md) | BENCH-01, BENCH-02, BENCH-04 | pilot and comparator controls; approved comparative sample and remaining domains pending | `1f55839633f290dfc591e84032d432ee1f63a1a4` |
| [SDK-02-generated-python-typed-write-receipts-main-native-2026-12-29.md](SDK-02-generated-python-typed-write-receipts-main-native-2026-12-29.md) | SDK-01, SDK-02, DATA-06 | native generator/local HTTP receipt validation; actual DB atomic write acceptance pending | `0cf4a38f594f8c3aa822012ef327694ada62f70b` |

## Next execution

1. RC-01: expand candidate routing to remaining receipts and FINAL-01..18; compare exact source and assertion coverage, record stale/unexecuted items and independent review. The structural tool does not certify DONE evidence or semantic equivalence.
2. CLEAN/ARCH: complete assertion replacement inventory before deleting any legacy fixture; execute cargo tree and clean package closure in a capable environment. Keep existing workflows until replacements actually pass.
3. Execute focused existing native tests and independent product paths from the receipts above rather than reimplementing working functionality. Consolidate on a fixed candidate for full RC only after relevant scope is ready.

RELEASE_BLOCKED remains. No production, publication, CI trigger, DSL or authorization change.
