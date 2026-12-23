# APP-09..11 — productivity baseline and integration evidence review

This is a provisional review, not the final product coverage verdict or release authorization. Source baseline 845ec6f973a42dd5067d24a5f3bc28810bd3d4de.

## APP-09: freeze comparison units

Reuse the existing independent consumer test harness (verification/1.0-consumers/run.py, historical provenance and 30 checks in plan-docs/stabilization-20261122/track-c.md) and the expression app scenarios, not a new toy that omits authorization, errors or DB effects.

For each matched business unit, record an identical request, actor/tenant, initial DB state, expected output and resulting DB state, error and retry semantics, concurrency or provider oracle where relevant. Freeze the framework versions and app scope before measuring. Count nonblank source lines including comments consistently; record definition, backend routing/auth/validation/transaction glue, app algorithms, extension, DTO duplication, generated code, client integration, configuration/migration and tests separately. Shared framework/library code is not counted as handwritten app code. Include separately deployed adapter/server requirements. For mixed L1-L4 classify by the highest necessary level; mark unsupported independently, and do not count fixture/source inspection as a validated unit.

### Current measured source inventory

At the pinned baseline, counted nonblank lines (including comments) from exact GitHub file contents under product/tests/fixtures/expr-apps. Scenario count is literal named scenario(...) call sites, not passed cases or unique business requirements across languages.

| App | Definition | TS scenario source | Python scenario source | Selected extension source | Named TS/Python scenarios |
|---|---:|---:|---:|---:|---:|
| SaaS | 88 | 188 | 109 | not counted | 16/7 |
| Community | 63 | 168 | 72 | not counted | 11/3 |
| Teamdocs | 77 | 178 | not counted | not counted | 8/— |
| Storefront | 84 | 272 | not counted | 64 | 13/— |
| Total of selected files | 312 | 806 | 181 | 64 | 48/10 |

Files: saas/workspace.aip, community/community.aip, teamdocs/teamdocs.aip, storefront/storefront.aip; each selected scenario.ts/scenario.py; storefront/extensions/storefront.mjs. This deliberately excludes generated bindings, runner, seed.sql and shared fixtures. Not total backend LOC. Existing framework-specific source apps (Merrivoo, FaceReview, Stock-gosu, Ttakkari) have different scopes, so their raw LOC cannot be the denominator for an AIP savings claim. No matched Spring/Django/FastAPI/Nest implementation or author timing was executed here. Next benchmark must compare the same acceptance fixtures, including failures; no percentage reduction or productivity claim.

## APP-10: regression evidence integrity

Prior expression runner left spawned server alive when readiness failed and waited indefinitely on SIGTERM; output could accumulate. 85fabd3e/a5c6876b separate lifecycle helper, bound startup output/stderr tail, drain remaining stdout, reject spawn/readiness failures, terminate and escalate to SIGKILL with a bounded wait, clean runner-owned PostgreSQL container on failed readiness and attempt schema cleanup even after a service cleanup error. This is direct child lifecycle, not a proof of complete worker process-tree isolation. Remaining harness gaps: cleanup result verification, full stderr/SQL error redaction, exact expected scenario enumeration, binary-source correspondence and independent reviewer. Existing test DSN guard stays enabled.

Local Node v22.16.0, node --test service-process.test.mjs: 4/4 passed on Linux, including actual process cleanup after malformed/oversized readiness and timeout, SIGTERM ignored and missing executable. Source blobs verified against main: service-process.mjs 46129599073e64f2333d60f33633c2a2049d1394; service-process.test.mjs 871d8a4c7e68071bea11b3c02794a9ad85607b8b (532fc91d).

CI 845ec6f9 completed 2 successful (Concurrency contracts, Linux cgroup v2) and 14 cancelled after later pushes. This is not a successful product baseline. Latest combined Rust/PG/SDK workflows not executed locally. No new independent agent review completed. Prior dependency and worker ownership blockers remain until actual passing evidence.

## APP-11: map the two denominators

[Crosswalk](capability-crosswalk-2026-12-08.md) cd8efbfe maps all original 105 matrix IDs to current backlog tasks. 105 distinct current task IDs are referenced, leaving 21 additional or cross-cutting tasks visible, not discarded. This does not claim 105 supported capabilities. b087e572 adds check-crosswalk.mjs, a6a6755b adds the four negative/positive tests; local Node v22.16.0 4/4 pass (validator blob 7f1ef083a76615d95fdc60b4f5538e5ae2649b59; test b0fa4a328f539c69835530f8072adb54eaf5d15e). Independently applied the same ID/uniqueness/referential checks to current GitHub document contents: 105/105 historical IDs, 126 unique current IDs, 105 linked current IDs, no missing or dangling references. Semantic mapping remains reviewable and does not establish implementation coverage.

Current major unresolved boundaries remain: real payment/provider outcome reconciliation, automatic tenant scoping and durable approval, online migrations and restore, cross-version contract routing, room ACL/realtime fanout, streaming and conversion, resource-free definition proof, encryption activation, security dependency remediation and actual CI. Historical support statement and feature-only/PoC support are distinct from current main product guarantees. No final classification or release approval yet.

APP-09 source inventory and comparison protocol only; APP-10 partial harness code and focused tests; APP-11 crosswalk and structural validation only. No DONE promotion. Remaining G-03/04/06/07, SEC-07/09/13, EXEC-10/12 require separate work and then actual acceptance verification for the partially implemented tasks.

### 2026-12-14 — required scenario and cleanup evidence

The expression-app runner now pins 80 named scenario invocations across nine execution units (SaaS TS 16/Python 7, Community TS 11/Python 3, Orders current 8/target A 8/target B 6, Teamdocs 8, Storefront 13). The independent manifest is `product/tests/fixtures/expr-apps/lib/required-scenarios.mjs`. Missing, skipped, duplicate or unexpected scenario results fail the unit; the existing process exit and no-executed-evidence checks remain. A schema DROP failure is a failed result, not an ignored successful cleanup. The optional JSON report records selected required cases and `aip --version --verbose` alongside the checkout revision, dirty flag and binary hash. This records build metadata but does not enforce binary-source identity. The manifest counts invocation names, not distinct cross-language business requirements or successful runs. Some scenarios intentionally reproduce a known limitation (for example client-supplied price forgery on the old orders path); PASS means the asserted behavior matched, not that the limitation was eliminated.

Run the PG-free evidence-parser and fixture coverage tests with `node --test product/tests/fixtures/expr-apps/lib/results.test.mjs` (already in tools/verify.sh). Full application evidence still requires the real runner with disposable PostgreSQL, built product CLI, and SDK toolchain. This change does not claim any live scenario ran, full secret redaction, worker-tree cleanup, independent review, or a support promotion.

### 2026-12-14 — binary provenance and runner diagnostics

Use `node product/tests/fixtures/expr-apps/run.mjs --require-clean-build --json /tmp/aip-expr-report.json` for evidence collection. Before connecting to PostgreSQL this requires a clean Git checkout and a full commit in the binary's existing verbose version report matching HEAD. The default remains usable for dirty/stale diagnostic runs but marks them ineligible in the JSON `evidence` object. This checks reported metadata, not signed build provenance, and cannot prove that a binary was built from an unmodified tree. Unknown/repeated/missing runner options fail before DB startup. Diagnostic output no longer embeds subprocess argument lists and raw output on generic failure; known full test DSN and fixture JWTs are replaced in unit result names/details and verbose logs. This is exact-value redaction, not a guarantee against encoded, partial or arbitrary secret disclosure; keep the test environment isolated. Runner-owned container cleanup failure also returns nonzero. The helper tests run with `node --test product/tests/fixtures/expr-apps/lib/evidence.test.mjs` and are included in the full gate.

### 2026-12-23 — business-row oracles and moderation coverage

At this checkpoint, the nine fixture sources and the independently pinned manifest contain **83 named invocations**, not 83 executed passes: SaaS 16 TS/7 Python; Community 12 TS/3 Python; Orders 8 current/8 target A/6 target B; Teamdocs 8 TS; Storefront 15 TS. The prior live manifest had 81 before the two new scenarios (the 2026-12-14 count of 80 is historical). Direct source/manifest comparison confirmed matching order and no duplicate names for all nine units. Storefront now compares full deterministic JSONB snapshots of order, line, payment and product rows instead of just counts, checks exact input-rejection codes where specified, and adds cancelled-order late-payment and replay rollback/tenant visibility assertions. The new Community scenario exercises public and authenticated direct comments, nested traversal on an author-visible hidden post, rejected new comments during moderation, and restoration without un-hiding previously moderated comments. Both are new live regression **sources**, not executed PostgreSQL evidence. Payment is a gateway-role test double, not actual provider refunds, reconciliation or delivery.

The scenario evidence parser rejects malformed RESULT markers and malformed required names, including when all expected PASS lines are present. Local Node 22.16.0 executed four isolated parser regression tests against the exact results.mjs blob `320e41df7437ee52bfdf07a8408eb01877aaf643`; 4/4 pass. The local test file extracts the four relevant tests from results.test.mjs; the full repository test file, generated TypeScript bindings, live app runner, Rust/DB and manual CI were not executed in this environment. Use `node product/tests/fixtures/expr-apps/run.mjs --app storefront --require-clean-build --json /tmp/aip-storefront-evidence.json` and the equivalent community filter at a capable clean checkout with matching binary. APP-01/03/10 acceptance remains open; no productivity savings or broader support claim.
