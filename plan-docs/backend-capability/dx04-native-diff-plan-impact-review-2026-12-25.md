# DX-04 actual CLI definition diff and native PostgreSQL migration plan comparison — 2026-12-25

Exact reviewed main `ae3251ebfecc010a7f7aa6ffd557ed3d04047343`, tree `4442deb302c1541e6b360f97508e4145571ea404`; actual native CLI embedded source `66a1fd8fca3a5ae901dbaee1f34e253ab1387ce5`, intervening commits only test/evidence docs and relevant source pins unchanged. Fourteen exact source pins. Genuine populated isolated PostgreSQL 17 UTF8. The following are actual read-only planning comparisons, never migration applies:

| Change | Actual native plan comparison |
|---|---|
| Identical | No steps |
| Hidden nullable field | Safe, one step; same public fingerprint |
| Public nullable field | Safe + SecurityReview, one step; changed fingerprint |
| Public required field on existing rows | Blocked + SecurityReview, zero steps |
| Same required field with explicit typed backfill | SecurityReview, two unblocked parameterized ADD / DROP DEFAULT steps |
| Remove memo | Breaking + Destructive + SecurityReview, one DROP |
| Unexpose memo | Breaking, zero steps |
| Policy-only change | SecurityReview, zero steps; same public fingerprint and policy body redacted |

All eight actual snapshots preserved exact original rows, catalog, migration metadata and journal (no migration apply). Actual generated TypeScript/Python fingerprints, member descriptor, optional/required shapes and definition diff execution digests matched plan; no TypeScript typecheck or old-client network compatibility claim. Synthetic PostgreSQL stopped cleanly.

**Observed gap:** the current offline definition diff emits `identical-definition` or `requires-review` only, with `compatibilityAssessed=false` and `migrationAssessed=false`; real PostgreSQL plan classes do not by themselves establish SDK/client or authorization compatibility. Redacted policy change can keep the same public fingerprint, so a changed declaration is not automatically safe.

Evidence archive 45,836 bytes SHA256 `349affa7191fded78644a079a083bf32daca52bdf262f1d1562ecb3a5e0f7e3f`. Actual CLI and migration-plan cases, exact source pins and raw outcomes preserved.

**Pending design boundary:** maintain current API and explicit unknown, or design a versioned multi-axis additive/breaking/unknown author report that separately represents native DDL plan classes, SDK/old-client impact and unknown permission effect with real safety tests. Do not assume no plan steps mean no authorization change or infer compatibility from `Safe` alone. No public report contract or migration semantics changed. DX-04 remains partial, no WBS completion or release/production operation.
