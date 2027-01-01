# Ordinary backend product gaps: existing contract decisions and next implementation boundary

Current standard: 103 canonical acceptance items; this is a scoped residual map,
not a new checklist, release approval or DONE promotion. Current integrated
main observed d7d2179bbbe733ba715ce1f220e3a116173dc59a, tree
8286941216bf9f81be0a7c161b45e94fd26fcf46. Actual linked runtime underlying
the static and ordinary native probes: e4e52cea8b205733cfffb2bc7ea037571f4a277d0e48e2ea24d449c7fd325684,
source checkpoint 4701a7feb7def3c2d567596d07fed3a8b0c89a8e
(tree ddf024410ed536b10985183a3b83a1452590da58). No new code is proposed
for immediate integration merely by listing a decision.

## Typed storage: actual compatibility boundary, not hypothetical

Actual local CLI, manual probe `product/tests/manual/ordinary-storage-model-baseline.py`
blob 8f0bb16b71b51dd69c33daf83843e7fab4436040, binary pinned by SHA256.
8/8 assertions: four stored declarations (`Int64`, `Float`, `List(Int,4)`,
`Record(value:Text)`) refuse with DEF.INVALID_DEFINITION / DEF.UNKNOWN_TYPE;
both ID wire canonical catalogs preserve accepted resource `Int64` and
enum `Float` references as resource identity and enum, respectively.
The separately accepted operation DTO catalogs expose all four structured
types with current descriptors (Int64 decimal string, Float finite binary64,
bounded List and Record), in both wires. Raw log SHA256
24061f264b15d144525119c0bfbfba9de6f65ba332970124973645171b787b1e.
No DB or persisted-type operation is inferred from a DTO catalog.

This is a substantive DATA-01 gap: adding bare reserved scalar names
could reinterpret existing successful definitions. Existing `type_of` /
`field_tt` use ordinary names as enum/resource references, whereas the
structured operation `params_with_lists` explicitly preserves collisions.
Do not simply copy the DTO scalar match into field type resolution.

Recommended next product-design package (requires deliberate language/wire
decision before implementation):

1. Explicit unambiguous new stored-type declaration or version selection;
   retain existing resource/enum names and all existing definition
   digests, canonical/public catalogs, generated default bytes and ABI.
2. Choose Int64 signed decimal-string input/output (independent of ID wire);
   exact PostgreSQL bigint and adapter parity, safe boundary and negative
   canonical text validation without conflating identity or ordinary Int.
3. Choose Float finite binary64 contract and explicitly define -0,
   NaN/infinity refusal, rounding and DB mapping. Do not treat financial
   Decimal as Float. Specify typed list bound, record shape/missing/null,
   physical JSON/storage, equality/order/patch/aggregate subset and
   migrations before accepting fields.
4. Implement as one coherent parser/facts → migration/profile → write/read/
   query → SDK/catalog → validation package, not an extension workaround.
   Prove old corpus and name-collision fixture unchanged, then new native
   managed/adopted actual PG and applicable MySQL/wire/installed SDK
   roundtrips, wrong stored/domain values, rollback and migration.
   No new storage feature accepted just because DTO descriptors exist.

## Other open decisions

| Standard | Existing verified boundary | Decision / next gate |
|---|---|---|
| BIZ-01 | [Input-driven effect guard](BIZ-input-driven-effect-guard-2027-01-01.md): established scope excludes transition input from effect when. | [Explicit decision](../../decisions/BIZ-input-driven-effect-guard-2027-01-01.md); design typed conditions as deliberate feature, not accidental scope expansion. Current correction was diagnostic only. |
| BIZ-01/04 | [Actual conditional match state](BIZ-conditional-effect-match-state-2027-01-01.md): guard/RHS pre-state, target where post-parent update; successful writes differ from broad legacy description. | [Explicit compatibility decision](../../decisions/BIZ-conditional-effect-match-state-2027-01-01.md), versioned/explicit resolution, no silent redirect of successful operations. |
| DEFAULT-01/04, SDK-01 | [Typed direct-create sidecar](SDK-DEFAULT-ordinary-write-sidecar-2026-12-31.md) supports omitted declared DB defaults and Time/Url without changing frozen generator signatures; invalid DB-owned default authority remains open. | Establish omission vs null/authority/version semantics and exact generated ABI/fingerprint migration first. Sidecar is not complete standard. |
| DATA-01/06 | [Current literal fidelity correction](DATA-01-06-ordinary-external-unbounded-text-literal-2027-01-01.md) fixes qualifying ordinary direct adopted unbounded Text→varchar, both wires; retained 17/17. No broadened adoption or CHAR behavior. | Other dynamic/internal unbounded Text physical width not claimed. Fixed-width CHAR lexical padding/equality and pre-allow physical errors remain compatibility/authority decisions, not silently normalized or converted. |
| DATA-01/SDK-02 | [Default-off unsafe JSON integer guard](SDK-02-opaque-json-unsafe-integer-opt-in-2026-12-31.md) rejects unsafe parsed JS integer reads only when selected; default preserved. | Full lexical numeric fidelity, fractional precision and equality input representation require a deliberate public JSON wire decision; safe-integer guard is not a lossless parser. |
| DATA-02/03 | Existing relation/keyset/aggregate/window behavior verified in bounded representative PG paths; aggregate sort with cursor is intentionally refused in current planner. | New aggregate keyset semantics must specify canonical aggregate boundary values, null/order/tie and compatible query contract. No unsupported combination silently opened. |
| BIZ-04/FLOW/JOB/RC | Actual ordinary transaction receipts, [deferred FK commit proof](BIZ-04-ordinary-deferred-fk-commit-receipt-2027-01-01.md), [cross-profile capacity](BIZ-04-ordinary-handoff-and-cross-profile-capacity-2026-12-31.md). | True Worker/cross-adapter/uncertain external effects, restart and formal hosted RC require actual applicable environments. No external extension or mocked provider alone replaces first-party product acceptance. |

Continue concrete already-supported ordinary defects independently of these
decisions. This map is not a request to stop development; it prevents
unapproved semantic changes and avoids mistaking repeated positive fixtures
for completing major missing product capability.
