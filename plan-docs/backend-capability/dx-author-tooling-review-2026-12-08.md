# Developer experience review (DX-01..08) — 2026-12-08

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Source implementation and review, not runtime certification.

- DX-01/02: local definition catalog now exposes the existing generated read descriptor projector and separates full/read-only binding fingerprints. These additions do not change generated binding content or HTTP /capabilities. Runtime exposure, caller authorization, and product SDK parity remain separate acceptance checks.
- DX-03/05: explain-operation reuses the named operation descriptor (input/output, range, effect, lifetime, dependencies, deadline). Explicitly marks execution, authorization, deployment, input validation and cost measurement false. Existing explain-read plans a hypothetical request, not a live SQL execution. Static write/compose/job request validation and execution estimates remain open; never allow this tooling to bypass required runtime checks.
- DX-04: local diff includes both binding scope fingerprints, field-policy and exposure changes, and an identical-definition/requires-review impact label. It does not classify changed definitions as compatible or authorize migration. Actual migration plan/DDL and breaking/additive semantic assessment are separate follow-up.

## DX-06: source comparison in two existing apps

historical application evidence (retired; not current proof): [historical source retired] and `slice14a_pool.py` duplicate the same Video projection, ID ordering, row-to-video transformation and likeCount mapping in `_active_videos` and `_videos`. The latter deliberately has a higher cap (15000 vs 5000) and durable context/effect behavior. The former already uses declared read and public likeCount aggregation; ranking math, Mongo distribution joins, personalization and cache order are application-specific. Candidate: extract shared bounded projection/shape helper with explicit cap and then measure call count and parity against the pinned oracle. Do not merge read and durable write authority or silently replace ranking with SQL. Existing pool builder is already shared. No source refactor or measured improvement claimed.

historical application evidence (retired; not current proof): [historical source retired] moveToForum reads the topic, authorizes source/destination, handles a no-op, calls relocate and refreshes both forum projections. [historical source retired] already declares authorizeTopicMove, relocate and refreshTopicMoveProjection. This is a potential L3 reusable orchestration pattern, but merely replacing it with a generic update/bundle would lose ordered checks, branching and transactional semantics. Compare against existing topic-move oracle and preserve internal grant boundaries. No DSL expansion proposed without evidence.

These are two actual source reviews, not a quantitative duplicate-elimination result. The reusable patterns are bounded data retrieval/projection and ordered transactional orchestration; do not generalize application math or authorization.

## DX-07/08

See [developer workflow](../../product/DEVELOPER-WORKFLOW.md) for local check/catalog/explain/gen/diff/diagnostics and controlled agent comparison. Agent success rate, token usage, fresh-checkout install and sample execution remain unmeasured. Prefer existing fixture and smoke infrastructure over a new separate runtime.

## Validation

Previous OPS head bbb833c1 failed service semantic conformance at formatting check (job 147257605318); 7d6257bb applies the two exact OTLP rustfmt diffs. Concurrency contracts passed at that head; remaining jobs were pending when inspected. No compiler or runtime evidence for new DX changes; no release promotion.
