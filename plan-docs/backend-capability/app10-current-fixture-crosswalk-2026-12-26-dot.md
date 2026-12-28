# APP-10 — pinned fixture crosswalk and independent source audit

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Audit SHA 11c56427d11bd42a42b9db86082aa46f64798c8f; read-only; no tests executed or remote/WBS mutations by this reviewer. APP-10 stays IN_PROGRESS. Source scope: manifest 74f13b15b9a06c70861243096400a7c23fdc5e9d at `product/tests/fixtures/expr-apps/lib/required-scenarios.mjs`, runner 7a88c3a62562b2b0979033a214672df9d805134d at `product/tests/fixtures/expr-apps/run.mjs`. Ordered, literal scenario call-site parser (`scenario("...")` with optional await) over nine pinned files found precisely 85/85 required calls, same order, no extra/duplicate names. Historical 83 count was valid before Teamdocs D9/D10; do not retroactively change that receipt. Source verification is not execution. An independent follow-up checked 23 manifest/runner/scenario/definition/seed blob pins unchanged at 6b3cf195; the subsequent source delta to 9618e588 is confined to separate privacy runtime and test paths, not these fixture files. This is not an assertion that the current service binary is identical. Every row below is CURRENT_EXPR_RUN_NOT_OBSERVED. A named case may contain several assertions and intentionally documents known limitations; passing a negative/control case does not certify broader behavior.

## 85 exact named cases

All paths below relative to product/tests/fixtures/expr-apps/; each unit uses a separate schema and serve process, definition and shared app seed. The APP and family labels are thematic crosswalks, not individually equivalent new application acceptance tests. "A–F" means historical six scenario families in plan-docs/backend-capability/scenarios.md.

### saas/ts (16) — APP-04; C SaaS
Scenario `saas/scenario.ts` blob 9859129462cbc51ae3f89a6c399f6502e31ddb19; definition `saas/workspace.aip` blob 6fb0b40cb5bbc85204293cbd31b1d78e93ca07a7; seed `saas/seed.sql` blob 9f87e3ae46e8aa133e9583eb9e617c55c5505d1d. Current expression execution: NOT OBSERVED.

- L25: `session-actor-binding`
- L30: `tenant-read-isolation`
- L41: `field-policy-email`
- L48: `admin-creates-project-member-cannot`
- L57: `member-creates-task-with-relations`
- L69: `partial-update-keeps-omitted-fields`
- L81: `optimistic-lock-conflict-then-retry`
- L91: `idempotent-replay-single-effect`
- L100: `state-transitions-and-role-guards`
- L114: `role-negatives`
- L130: `cross-tenant-negatives`
- L148: `one-to-many-traverse-and-aggregate-count`
- L160: `cursor-pagination-with-filter-and-sort`
- L183: `archive-cascade-and-state-guard`
- L192: `delete-transition-admin-only`
- L201: `stored-tenant-columns-consistent`

### saas/py (7) — APP-04; C SaaS
Scenario `saas/scenario.py` blob ad5aa1d2eb99fa5a00c706b6b87ed65e55ec356b; definition `saas/workspace.aip` blob 6fb0b40cb5bbc85204293cbd31b1d78e93ca07a7; seed `saas/seed.sql` blob 9f87e3ae46e8aa133e9583eb9e617c55c5505d1d. Current expression execution: NOT OBSERVED.

- L132: `tenant-read-isolation+field-policy`
- L133: `create-relations-and-role-guard`
- L134: `partial-update-optimistic-lock`
- L135: `idempotent-replay-single-effect`
- L136: `transitions-and-role-guards`
- L137: `cross-tenant-negatives`
- L138: `aggregate-cursor-delete-cascade`

### community/ts (12) — APP-01; E collaboration (data visibility only); no realtime
Scenario `community/scenario.ts` blob cb9d6f68184bd05ef94ab5cb34259c96fc6f11d6; definition `community/community.aip` blob 751c8d9351b6e88d75772f78d80a9934a0966a22; seed `community/seed.sql` blob 86a7d4d4f61834373bac8bb8d980466b4d5cd4df. Current expression execution: NOT OBSERVED.

- L23: `draft-visibility-author-only`
- L42: `draft-to-published-bulk-transition`
- L57: `moderation-hide-restore`
- L72: `edit-optimistic-lock-on-post`
- L80: `views-counter-replay`
- L89: `comments-relations-and-count`
- L109: `count-vs-sum-visibility-contract`
- L125: `filter-sort-cursor-feed`
- L152: `offset-pagination-on-comments`
- L166: `budget-and-cursor-guard-negatives`
- L171: `board-published-count-aggregate`
- L183: `moderation-revokes-public-comment-paths-and-restores-visible-only`

### community/py (3) — APP-01; E collaboration (data visibility only); no realtime
Scenario `community/scenario.py` blob 9c788d54ab1a977eaf92086a40de300c9df00de2; definition `community/community.aip` blob 751c8d9351b6e88d75772f78d80a9934a0966a22; seed `community/seed.sql` blob 86a7d4d4f61834373bac8bb8d980466b4d5cd4df. Current expression execution: NOT OBSERVED.

- L84: `draft-publish-hide-restore-lifecycle`
- L87: `views-counter-and-cursor-feed`
- L88: `comments-offset-aggregates-count-vs-sum`

### orders/ts (8) — APP-03; A commerce
Scenario `orders/scenario.current.ts` blob 1fc9a2a302ea218ecae9b3693390d4a0420977b5; definition `orders/orders.current.aip` blob 69289251ffcc398e1d95e6db0dcb6e693d1577b0; seed `orders/seed.sql` blob 7348f2634f2855421dda5a98a338c34f7c1846e7. Current expression execution: NOT OBSERVED.

- L28: `declarative-fixed-decrement-takeOne`
- L47: `workaround-place-order-and-lines-then-confirm`
- L55: `workaround-idempotent-replay-no-double-decrement`
- L70: `workaround-insufficient-stock-rolls-back-all-lines`
- L81: `workaround-empty-order-rejected-and-orphan-left`
- L88: `ownership-other-buyer-cannot-place`
- L97: `workaround-concurrent-orders-never-oversell`
- L118: `workaround-price-forgery-is-accepted`

### orders/target-a (8) — APP-03; A commerce
Scenario `orders/scenario.target-a.ts` blob d0bddb0612c70ab89703dbba05147763233f53b8; definition `orders/orders.target.aip` blob 280393b7c988a3a7f2439df29c4d7cb789f80c99; seed `orders/seed.sql` blob 7348f2634f2855421dda5a98a338c34f7c1846e7. Current expression execution: NOT OBSERVED.

- L15: `A1-bundle-refs-atomic-order-lines-and-input-take`
- L31: `A2-insufficient-stock-rolls-back-order-lines-and-earlier-take`
- L47: `A3-ref-to-missing-product-leaves-no-orphan-order`
- L58: `A4-replay-returns-created-ids-and-decrements-once`
- L80: `A5-input-validation-before-and-inside-transaction`
- L91: `A6-price-forgery-unit-price-blocked-total-still-client-asserted`
- L130: `A7a-concurrent-orders-lines-first-exact-success-count`
- L131: `A7b-concurrent-orders-take-first-exact-success-count`

### teamdocs/ts (10) — APP-04; B approval-related role/policy + C SaaS; E collaboration access only
Scenario `teamdocs/scenario.ts` blob c2e4e92a295bed3e39926b61644ae0b9b3649a61; definition `teamdocs/teamdocs.aip` blob 9fd5c875f444f7fb0212f055f1b25dfd3151c0ce; seed `teamdocs/seed.sql` blob 57d896b20fb02d58a5e1cb5f57ceb3c4a8fabf9a. Current expression execution: NOT OBSERVED.

- L28: `D1-orgs-visible-by-membership-not-by-actor-column`
- L36: `D2-membership-admin-adds-member-only-owner-promotes`
- L59: `D3-draft-visibility-owner-admin-only-published-to-members`
- L79: `D4-multi-org-user-role-is-per-org`
- L96: `D5-share-view-edit-revoke-and-no-cross-org-share`
- L133: `D6-field-restriction-note-and-email`
- L153: `D7-relation-read-and-aggregate-respect-visibility`
- L174: `D8-leave-and-remove-membership-revokes-access`
- L194: `D9-org-removal-revokes-grants-without-affecting-other-org-admin`
- L222: `D10-share-downgrade-removes-write-but-preserves-read`

### storefront/ts (15) — APP-03; A commerce
Scenario `storefront/scenario.ts` blob c41dfcf091fa7e8acdc92ffccdc27e07f2152468; definition `storefront/storefront.aip` blob 4b96eeaa5703dcc7210e8a8f664cda7eb82908d4; seed `storefront/seed.sql` blob 215edca9cedc96d1befcb3dd35f794078f6cf802. Current expression execution: NOT OBSERVED.

- L58: `S0-json-extension-input-round-trip`
- L74: `S1-checkout-multi-line-server-total-and-exact-stock`
- L85: `S2-input-validation-leaves-no-trace`
- L113: `S3-insufficient-stock-on-second-line-rolls-back-everything`
- L120: `S4-same-key-replay-decrements-once`
- L134: `S5-payment-double-confirm-amount-match-and-atomic-ledger`
- L162: `S6-state-machine-roles-and-visibility`
- L179: `S7-cancel-restores-stock-exactly-once-and-only-before-shipping`
- L219: `S8a-concurrent-checkouts-never-oversell`
- L234: `S8b-concurrent-double-cancel-restores-once`
- L245: `S8c-concurrent-duplicate-payment-callback-pays-once`
- L256: `S9-field-limits-and-staff-only-restock`
- L270: `S10-direct-create-cannot-forge-total-paid-state-or-lines`
- L296: `S11-unreserved-lines-cannot-mint-stock-and-zero-total-checkout-is-sealed`
- L332: `S12-cancelled-order-late-payment-is-atomic-and-private`

### orders/target-b (6) — APP-03; A commerce
Scenario `orders/scenario.target-b.ts` blob 6bc7d4e540db6d8f53f20c845a8e56564a4e83a2; definition `orders/orders.target-b.aip` blob 769c03bccc12c755abbad1b4d8c08e8e1d7ad70a; seed `orders/seed.sql` blob 7348f2634f2855421dda5a98a338c34f7c1846e7. Current expression execution: NOT OBSERVED.

- L15: `B1-server-priced-total-and-atomic-create-take`
- L25: `B2-insufficient-stock-rejected-nothing-left`
- L33: `B3-forgery-paths-closed`
- L54: `B4-replay-same-key-one-order`
- L79: `B5a-two-concurrent-extension-orders-invariants`
- L80: `B5b-six-concurrent-extension-orders-invariants`

## APP-01..08 reconciliation and historical families (separate denominator)

Canonical source: plan-docs/backend-capability/framework-completeness-checklist-2026-12-06.md, original six-family source scenarios.md and historical validation.md in same directory. Paths below relative to plan-docs/backend-capability except where explicit. The named expression units do not cover all application types; APP-01..07 DONE is representative bounded acceptance in existing WBS based on their own evidence; APP-08 and APP-10 IN_PROGRESS. Reported past execution is not claimed re-executed here or at current SHA.

| WBS | Expression overlap | Evidence/source path and proof boundary |
|---|---|---|
| APP-01 [historical source retired] | community TS/py (12+3) | app01-binary-like-reference/APP01-reconciliation.md. Historical/representative actual native canonical community 15/15, separate native binary Like/Unlike 113/113; additional raw comparisons listed in reconciliation. Not full source/auth/browser migration. |
| APP-02 historical application evidence (retired; not current proof) | none; community analogy only | app02-videolike-bookmark-reference/APP02-reconciliation.md; [historical source retired] and [historical source retired] Historical actual MySQL signup and MySQL/Mongo recommendation 41/41, native PG VideoLike/Bookmark, explicit reached/unreached including withdrawal browser failure. Current Verify real worker/UI steps pending; no current browser or full migration proof. |
| APP-03 commerce | orders TS/target-a/target-b 8+8+6, storefront TS 15 | app03-provider-reconcile-reference/APP03-reconciliation.md and corresponding expression definitions named above. Representative direct native atomic quote 45/45, actual local synthetic provider unknown/confirmation 62/62. Separate exact current SDK E2E covers commerce shared semantics, not expression named fixture executions/provider settlement. Managed Storefront parity remains unproven. |
| APP-04 SaaS/approval | saas TS/py 16+7, teamdocs TS 10 | app04-joined-role-approval-reference/README.md, bounded actual joined role/approval 144/144, independent 80/80; no generic managed workflow or real delivery/billing. Teamdocs D9/D10 are source-only for this audit. |
| APP-05 historical application evidence (retired; not current proof) | no named fixture; SaaS aggregations are related only | app05-large-series-reference/README.md actual 35/35, 60k readings/208 pages; app05-joined-job-collector-reference/README.md actual direct Store 21 and observer 27, independent29. Not market provider, managed collector or scheduler. |
| APP-06 historical application evidence (retired; not current proof) | no named fixture | app06-observed-stream-reference-2026-12-25.md 31/31, rt10-native-rag-http-provider-bounds-2026-12-25.md, app06-joined-session-rag-artifact-reference/README.md actual local non-AI stream + PG session/work/RAG/object lifecycle. No real model, provider cancellation, or managed historical application evidence (retired; not current proof) parity. |
| APP-07 realtime chat | no named fixture; Teamdocs E-related ACL only | rt04-declared-chat-option-a-native-2026-12-25.md and app07-external-presence-bounded-reference-2026-12-25.md actual two service PG query snapshots + external application-owned local SQLite presence gateway, not native presence/general broadcast. |
| APP-08 SQL-free | no named fixture | historical probes/run-sql-free-boundary.py + probes/sql-free-boundary.rs, compute.mjs/compute.py; historical T01 8 language/situation assertions at ecf3369. Actor-only compiler/descriptor source fixture recorded 1fbe3588; not resource-free service proof. Existing managed conversion/job file test names from previous worker CI are partial; no actual image/CSV/document codec/product-wide resource-free lifecycle, remains IN_PROGRESS. |

Historical six families: A commerce = APP03 (shop_e2e and product probe oss_product_variants; expression Orders/Storefront); B approval = APP04 (historical [historical source retired], current representative approval; Teamdocs role/permission overlap only); C SaaS = APP04 (historical saas_e2e; expression SaaS and Teamdocs); D external integration = APP05/06 with APP03 payment callback seam (historical outbound_e2e, local synthetic provider and worker named integration); E realtime collaboration = APP07 and ACL overlap with APP01/04 (historical subscribe_e2e, actual representative chat distinct); F SQL-free = APP08 plus APP06 file/job seam (historical actor Compute T01, [historical source retired] CSV job). Historical ecf3369 PoC totals 25 root tests across [historical source retired], plus four V1/V2/V3 product tests; do not treat them as current full product support or 85 fixture results. Family coverage is thematic, not a new execution denominator.

## CI observations and independent verification gate

Current Verify 51944037304, head-fast job160600872738 success; core160600873169 in progress, broad compiler/runtime/product/worker/transport/SDK step in_progress and "Run expressiveness consumer apps on PostgreSQL" pending at audit. Workflow .github/workflows/verify.yml calls `node product/tests/fixtures/expr-apps/run.mjs` in that step, with no strict receipt arguments. Current exact SDK E2E run51944039773/job160600880023 raw logs checkout 11c56427d11bd42a42b9db86082aa46f64798c8f, command `node --test --test-concurrency=1 product/tests/sdk-semantic-e2e.test.mjs product/tests/semantic-path-parity.test.mjs product/tests/semantic-definition-matrix.test.mjs product/tests/sdk-contract-semantics.test.mjs product/tests/semantic-chain.test.mjs product/tests/semantic-wire-measure.test.mjs`, actual 30 pass, 0 fail/cancelled/skipped. It exercises installed/generated SDK contract and business shared behavior, not the 85 expression scenario runner.

Previous run51942391006 both worker jobs160595666802 and160595667212 success; raw checkout SHA 357f217db2a396b0433a6a9b4a4006c346ebe50b, not current. Raw commands include spike-v6-transport job_retry/job_breaker/job_effect_faults/durable_nested_recovery/durable_multi_instance/triggers/outbox/job_convert; workflow_store/job_fairness/workflow_jobs/workflow_signals; operation_stream/integrations_stream; service-smoke.test.mjs; MySQL test mysql_workflows/mysql_jobs/mysql_workflow_e2e/mysql_job_ctx_capabilities. They are historical separate evidence for APP03/05/06/08, not 85 named expression or current-head worker proof.

Minimal independent reconciliation after current core finishes: fetch actual run/job step conclusions and raw log. Check exact checked-out SHA and command; extract runner PASS/FAIL/SKIP records keyed by (unit, name); verify each of the 85 named keys appears once with PASS and zero missing/extra/duplicate required keys, seven TS typecheck rows distinct, no harness/cleanup failure, PG17 version, all nine units, source and binary identity reported and runner exit success. Do not infer from aggregate test total or workflow-level success. A fully green runner normally produces 92 PASS rows (85 business + seven separate typechecks), if there are no additional harness rows. Because the CI invocation is not strict JSON evidence mode, do not assert final clean build receipt eligibility without actual receipt. For stronger independent same-SHA acceptance a later authorized clean build invocation `node product/tests/fixtures/expr-apps/run.mjs --require-clean-build --json <outside-checkout-path>` must use an isolated PostgreSQL 17 fixture and verify the runner receipt start/end revision, binary SHA/build metadata, cleanup, exitCode/success, actual PASS keys plus typechecks. NOT RUN by this review. Check historical application evidence (retired; not current proof) reached/unreached separately after core steps, and keep APP08 resource-free gap explicit; case pass does not certify real providers/production/release. WBS/107 scope/release gate unchanged.
