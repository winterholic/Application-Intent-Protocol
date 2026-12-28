# DATA / SEC decision review (2026-12-08)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Status: recommendation and code audit, not an approval or evidence of execution. Base: 84cce2d4. Canonical tracking: [framework checklist](framework-completeness-checklist-2026-12-06.md). Do not duplicate the existing engine or change the default protocol.

## DATA-14/15 — reporting, window functions, correlated queries

Existing product path: [grouped report planner](../../spikes/spike-v2-read/src/plan/grouped_report.rs) exposes a server-declared 1–3-dimensional report, count and optional Decimal sum, UTC date buckets, minCount, order and bounded limit through /read; [read planner](../../spikes/spike-v2-read/src/plan.rs) already generates correlated scalar measures, explicitly exposed relation filters/sorts and policy subqueries. These cover simple top-N and many ordinary correlated queries; not a generic window or CTE engine. The planner's estimate bounds returned groups, not scanned input rows.

| Case | Existing route | Remaining need / oracle |
|---|---|---|
| historical application evidence (retired; not current proof) daily trading value ranking by market | Grouped sum with descending sort can return one global top-N report | Top-N *per market*, equal totals with dense rank, deterministic secondary order; independent PostgreSQL oracle over only readable records |
| historical application evidence (retired; not current proof) seven-day moving average | Date bucket sums plus bounded SDK/extension postprocessing | Exact calendar-day versus seven observations, missing dates, no lookahead, Decimal scale; compare bounded history to explicit window oracle |
| Commerce seller monthly paid revenue | Server report with permitted source fields and row policy | Multiple measures, explicit filtered population and partitioning; hidden seller rows must not affect result |
| Approval inbox with visible outstanding child requests | Correlated measure or declared relation path | Arbitrary to-many existence predicates and multi-stage filtering are not automatically authorized; compare visible child row predicate with SQL EXISTS oracle |

Alternative A: keep bounded reports and typed extension postprocessing for fixed-size datasets; low contract risk, but cannot claim exact DB-side windows or safe arbitrary large history. Alternative B: one opt-in, server-declared window report with fixed partition/order/measure/frame and bounded output; no caller SQL, no generic CTE. Place policy filtering before aggregation/window evaluation; explicitly define tie behavior and calendar semantics. Need input-cost model, time bounds, null/overflow, five forms, facts, SDK output validation, and real PG tests before public support. Alternative C: arbitrary SQL/CTE is rejected as a product escape hatch because authorization and cost cannot be reliably inherited. Recommend A for already covered workloads, B for demonstrated recurring needs. No grammar or wire changes in this review. DATA-14/15 remain in progress.

## DATA-20/21 — atomic write and upsert

Existing engine: [bundle/compose](../../spikes/spike-v3-write/src/lib.rs), with 20 operations, 1,000 target rows and 10 compose steps from [write limits](../../spikes/spike-v2-read/src/lib.rs). Existing create, exposed transitions, idempotency and SQL unique constraints do not by themselves implement atomic upsert.

Cases: a merchant synchronizes inventory by (tenant, SKU); a collector stores observations keyed by (source, external_id). Retrying the same idempotency key is not equivalent to resolving a natural-key conflict from a different request. A hidden conflicting row must never become a readable/updateable row merely because a caller can create.

A. Separate create/transition, with a trusted extension retrying on known visible conflict: retains current wire and policies but has extra round trips and may not be atomic across different request keys.
B. Explicit opt-in upsert referencing a declared ordered unique key, with *both* create and existing-row update authorization, no caller-selected target or raw SET clause. Require safe unique-conflict handling under concurrency, avoid leaking hidden conflicts beyond existing create semantics, preserve idempotency journal and transaction checks, define null and encrypted key behavior, and reject unsupported adapters. For test cases use concurrent distinct keys and same-key replay; two tenants sharing SKU; forbidden update of existing row; unique conflict on a different constraint; failed authorization rollback and lost COMMIT acknowledgement.
C. Generic ON CONFLICT DO UPDATE without policy gate is unacceptable. Recommend B only after the public semantics are decided. Partial-success bulk is a separate contract; current atomic bundle stays atomic.

## SEC-01/02/03 — count, tenant and reusable policies

[Existing count contract](../../product/SDK.md#public-count-contract-공개-count-계약) and [support table](../../product/SUPPORT.md) intentionally preserve public scalar count. Current compiler rejects unsafe callerFilter read where it cannot prove the declared population implies row policy. Grouped reports have a different, visible-row-only contract. Do not unify these silently.

SEC-01 options already documented: preserve the existing explicit advisory and callerFilter restriction, or introduce opt-in explicit public semantics in a new contract version (default visible-only would shrink historical application evidence (retired; not current proof) watch/like/comment counts and recruitment bookmark counts). Require hidden-row addition and caller-filter noninterference tests for both contracts. No default change without owner decision.

SEC-02: existing explicit row/field/transition predicates and [managed authorization](../../spikes/spike-v6-transport/src/durable.rs) are not automatic tenant isolation. A declared tenant membership model could reduce repeated policy (opt-in, active tenant resolved server-side, ownership derived from verified identity rather than caller JSON); injecting a global filter into every existing query would be breaking and would miss indirect effects. Require a two-tenant same-natural-key fixture for read/relation/report, create and reference injection, apply/atomic/compose, nested job/extension, events/files, revocation mid-run. Distinguish global public resources and service principals; no tenant claim is trusted without membership check. Existing policy semantics remain unchanged.

SEC-03: reuse existing named predicates and access declarations before adding a separate role engine. Role/membership revocation, field-read policy and delegated access need the same transaction boundary tests. A role engine or cached permission snapshot requires a new decision; no automatic grant expansion.

## SEC-04–14 — source-based triage, not support promotion

| ID | Existing evidence / remaining work |
|---|---|
| SEC-04 | V3 reference readability checks and bundle-created IDs; delegated Item sources intentionally distinct; compare with existing SEC-11/13 stabilization record. |
| SEC-05 | Durable guard, lease and nested authorization recheck in durable.rs; read snapshot versus policy-change atomicity remains unproven. |
| SEC-06 | [Credential adapter](../../spikes/spike-v6-transport/src/credential_auth.rs) provides fixed password routes, not a general API-key issuer. Prefer external IdP machine credentials where principal mapping and scopes can be verified; native keys require separate rotation/revocation/scoping and storage contract. |
| SEC-07 | DurablePrincipal has issuer/subject/actor mapping, not a general delegated actor grant. Keep operator and target distinct; approval required for new grant model. |
| SEC-08 | [Authenticator](../../crates/aip-auth/src/lib.rs) verifies RS256 access tokens, audience/issuer, TTL, principal and JWKS; 496c6ceb tightens malformed/private JWKS input; live provider and rotation outage verification pending. |
| SEC-09 | Existing encryption paths and migration fence, not permission to enable unverified encrypted storage. Validate key rotation, backup, query and adapter compatibility before support. |
| SEC-10 | Configured certificate/environment secrets and provider integration exist in specific paths. No generic Vault/KMS assertion. Audit worker/log boundaries and rotation. |
| SEC-11 | V3 transaction audit and durable effect records cover different classes. Trace/key/actor correlation and redaction coverage still requires tests. |
| SEC-12 | [Admission](../../spikes/spike-v6-transport/src/admission.rs) fixed-window DB-backed route/principal quota and concurrent regression source; not a per-tenant dynamic quota or general credential-route limiter. |
| SEC-13 | Fixed credential adapter verification/signup/password routes; adapter owns credential store, checks and minting. No built-in generic one-time-code service claim. |
| SEC-14 | Explicit authorization, managed jobs/files and expiry primitives can support an app-owned lifecycle; no automatic export/erase or legal compliance guarantee. |

All SEC entries need concrete product tests; this audit does not mark them DONE. Follow [stabilization record](../enhancement-20261206.md) instead of duplicating previous SEC/RUN work. No new production DDL, release or external provider mutation.

### DATA-21 implementation boundary (2026-12-11)

The V3 `conflict::conflict_values` helper preflights a server-selected declared ordered unique key against supplied create values. Initial slice excludes nullable/encrypted keys and limits types to Text, Int and Ref; no missing/defaulted key inference. This helper is not a route and grants no permission. The next execution slice must bind the same key to an explicitly exposed transition; resolve only within a transaction under existing row/field/reference and create/update authorization, with the physical constraint as a concurrency oracle. A different unique-constraint violation must not trigger the update branch. Preserve normal error/rollback/idempotency behavior and document adapter limitations. Do not wire historical command-language Upsert directly into the service.
