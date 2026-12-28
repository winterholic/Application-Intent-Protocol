# DX-06 — verified bounded projection reuse (2026-12-24)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Baseline: `027da49bbb7a34e68d7685a61c9664d869aea949`; staged changes in this checkpoint. This is fixture source + deterministic mocked-context execution evidence, not an AIP service/adapter acceptance or release decision.

## Actual source comparison

The two cases from [developer tooling review](dx-author-tooling-review-2026-12-08.md) were revisited against the pinned source.

| Application | Existing implementation | Decision |
|---|---|---|
| historical application evidence (retired; not current proof) | Request `slice13d_recommend._active_videos` and durable job `slice14a_pool._videos` both read identical Video columns in ascending ID order, cursor-page them, and shape video/like map. | Reuse the already-loaded request module's projection helper with explicit caller cap; 5000 request vs 15000 job still different. Keep caller's original context, pool math, Redis effects and journal keys. |
| historical application evidence (retired; not current proof) | [historical source retired] reads then authorizes both forums before no-op, relocates and refreshes projections in one transaction. | Negative control: mixed-effect orchestration is **not** a safe projection replacement. Do not collapse authorization, branch or effects into a generic helper. |

The source-only `audit-extension-projections.py` is explicitly a bounded Python AST candidate report. It considers top-level async helpers with literal read/select/sort, explicit cap, cursor paging and no observed direct mixed/unknown `ctx` call. It preserves scope, cap and sort expression labels rather than declaring equivalence; indirect effects, cross-language analysis, runtime policy and arbitrary dynamic queries are outside scope. It does not execute workers or suggest a safe rewrite.

## Measured evidence

At baseline, audit of the two historical application evidence (retired; not current proof) files and one historical application evidence (retired; not current proof) file found **2 bounded projection call sites**, **1 repeated structural projection group**, and excluded `moveToForum` (observed `ctx.data.apply`). After extraction: **1 projection call site**, **0 repeated groups**, same historical application evidence (retired; not current proof) exclusion. This is the measured reduction of duplicated projection code; no reduction in runtime context calls or app-wide duplication is claimed.

From repository root:

> Historical application-specific example retired; current verification must use an independent fixture.

Executed Python 3.12.16: audit unit tests **4/4**, fixture behavior regressions **8/8**. The actual projection helpers execute over test context adapter; exact selected columns, ID cursor progression (205 rows => 3 reads), result shape, empty case, 5001-row read refusal vs successful job, 15001-row job refusal, and denial before any downstream effect are verified. Actual historical application evidence (retired; not current proof) worker function checks no-op authorization, denied destination before relocation and ordered authorization/relocate/refresh calls.

Original historical application evidence (retired; not current proof) oracle (requires independent pinned original checkout), historical application evidence (retired; not current proof) PostgreSQL oracle, live configured runtime, JS/TS generalized duplicate detection and aggregate adapter parity were **NOT RUN**. No compiler/runtime/supported feature change, no release or stakeholder acceptance. DX-06 stays IN_PROGRESS pending remaining existing acceptance criteria; this is not evidence for all DX items.
