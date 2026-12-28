# APP-01/02 — community and historical application evidence (retired; not current proof) case review (2026-12-08)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Source inspection and targeted historical application evidence (retired; not current proof) bridge hardening. Not a migration of historical application evidence (retired; not current proof), not a full parity claim.

## APP-01 historical application evidence (retired; not current proof)

Source baseline: [historical source retired] f4d9340ba6c8c1df8617380e58c7b61ea3d70fdc, src/server/repo.ts and tests/e2e/flows.spec.ts. Actual backend uses PostgreSQL through the postgres package, Next.js and Supabase auth. Keep original repo unchanged. Classification below is a candidate, not a measured coverage score.

| Source business unit | Candidate AIP mapping | Required evidence / remaining gap |
|---|---|---|
| getOwnerUniverse, deleteUniverse, setSharing, setVisibility | L1 read / L2 exposed owner-scoped transition | Actor binding, owner-only writes, season scope, cascading deletes |
| getPublicUniverse / getPublicVisit | L2 row/field policy and declared projection | Public slug, sharing, visible visits, private message and secret exclusions; guest identity semantics |
| treeRanking / myRankedTree | L2 filter/sort/aggregate plus L3 if a reusable rank contract exists | Public-only, deterministic gift_total/gift_count/created_at/id tie order, count ahead and rare_count; snapshot parity not assumed |
| treeSummaries / visitSummaries | L2 bounded multi-ID read, with client projection if necessary | Unshared/deleted exclusions, guest or owner access and ordering |
| createUniverse | L2/L4 atomic create/replace plus deterministic catalog generator | request-id replay, nickname uniqueness, existing season conflict, rollback of replace and secret creation; first-create race |
| addVisit | L2/L4 owner-row serialized transaction plus score/rarity/abuse logic | same-ticket concurrent replay, cap 500, guest day limit, hidden/visible distinction, HMAC rarity, IP quota effect, exact contribution count |
| refreshTree, setVisitHidden, deleteVisit | L4 placement algorithm plus declared data access and atomic projection updates | ranking sums, stable placement, visible/hidden restoration, delete count, wrong-owner denial, no partial commit |
| hit | Existing rate limiting is a candidate, not drop-in equivalent | per-bucket window, atomic increment, expiration, trusted bucket derivation |

Preserve public guest flow: a port cannot silently require a signed user for every visit or grant unrestricted access to owner secrets. Guest tickets, deterministic catalog scoring and transactional recomputation are app behavior, not generic CRUD. Do not replace them with raw SQL escapes. The original uses a transaction lock on the universe, a second nonce check after the lock, visible-only layout and counted gifts for totals; a port must preserve those behaviors. Original source uses separate queries for ranking rows/count and public universe/visits, so any stronger snapshot semantics must be explicitly tested rather than attributed to the original.

Acceptance fixture design: same owner/other owner/guest, shared public vs link-only vs stopped sharing, visible/hidden/private message; repeated and concurrent nonce, cap boundary, daily limit, owner self-gift, duplicate guest contribution, flagged message, rank ties, replacement failure. Compare normalized DB state, HTTP outcome and user-visible result against the source. No fixture execution or L1-L4 line count in this review.

## APP-02 historical application evidence (retired; not current proof)

Existing AIP evidence is extensive but slice-specific: product/VERIFICATION.md, [historical source retired], [historical source retired] The historical real MySQL watch-detail gate at 71b0bbdb and trending job at 58e1fdb are not evidence for current main or all member/admin journeys. Keep guest/auth, profile, watch, summary, recommendations, ranking, moderation and source DB migration as distinct units.

Current bridge encodes structured legacy responses into scalar JSON text. Syntactically valid JSON is not enough to validate that shape. 6369d4dc checks object/list containers, page scalars, nested category list, recent list, emotion summary and timeline root. It retains intentional null/missing-to-empty behavior for the original recent videos and null categories, and does not perform full field/schema validation. It does not attach malformed raw text to the protocol error. d2862e27 adds malformed container and page metadata regressions, including no view write on invalid detail. The existing documented difference (view count write failure returns detail with warning) is unchanged. This is app adapter validation, not a new wire/DSL capability or full UI parity.

## Acceptance evidence

APP-01 source inspection only. APP-02 source change and test source; execute the existing UI overlay tests and real MySQL HTTP fixture at the new SHA. Compare original and port behavior; do not count mock tests as real DB parity. APP-03..11 remain separate work. No source app mutation, deployment, release, or completed checkbox.
