# Product capability batch — 2027-01-02

## Outcome and exact scope

The first product-throughput batch enables actual native application work, not only validation tooling. Verified candidate `f38ca7844b230c7a8053d5d14ee6099ac389f77e`, tree `69bdcd90d31eba496f4a28ca5f3b3fc1f5611ca2`, based on main `7b3a358b128ea9ee2626fe0e634bcd42808b0e76`. Final integration differs only by a pinned mechanical formatting change in the test fixture (blob `53e2d44f4a1d0d5eab31e991f1a2069a35f5d9c6`) and acceptance/evidence/queue documentation. Production source and assertions are unchanged from the verified candidate.

- Declared compose partial values enable relabel → derive/copy a related record → clear a nullable field → close selected rows in one atomic call. Reuses normal apply bounds, typed validation, visibility/policy, scope, locking, transaction and replay rules. Actual managed/adopted PostgreSQL, both ID wires, rollback/replay, ordinary no-op behavior and resulting SQL/audit/key counts confirmed. Explicit MySQL unsupported for patch-bearing compose; no parity claim.
- Local typed compose sidecar permits omission of exposed fields explicitly declared `default database`; the actual adopted DB chooses values, not the generated client. Normal binding and fingerprint remain frozen. Actual omitted priority/memo became 3/factory, explicit 0/null remained 0/null, omitted priority plus explicit null became 3/null. No separate client default computation or business DDL.
- Workflow parent enqueue now accepts existing bounded delayMs, preserves acceptance-based expiry, durable replay identity, early cancellation and due selection, fences failed pass rollback/backoff and preserves existing failFast/maintenance error behavior. Actual PostgreSQL workflow store and service admission exercised. MySQL corresponding source and feature compilation are present; its live database parity is still NOT_RUN.
- Native opt-in REST fixed route aliases map declared public keyed reads, creates and transitions onto existing canonical execution gates. No application-specific REST server or handler is needed for this supported subset. Real HTTP/PG both wires confirmed method/path/query/JSON admission, strict contract, authentication/tenant/operation policy, CORS/rate limit, idempotency and canonical positive/error response parity. General REST mapping, sync webhook, multipart and OpenAPI remain open beyond this slice.
- Existing AI author kit was previously integrated at `7b3a358b`. One developer command coordinates the 19 existing compiler invocations in the representative example, with exact report/binding assets, both wire forms, request diagnostics and bounded input. No latency/token savings measured, no authority, deployment or workload execution claim.

## Actual verification

Pinned Rust/Cargo 1.101.0, locked offline CLI incremental build PASS (36.91s). Immutable CLI SHA256 `159f67d62925b835bbb483e8d8cd63e14203207328045167a0baac97cf3a21d7`. Archive SHA256 `aeb3fb1636b6fe7d527f779eca55d761df5fbaed164a0af4cfbdb01efea1b36a`, private verification archive `libfile_28c6ebc9ded8819187b6934fd0ac8c8c`. Build log `libfile_8aac33289ea481918ee19f6653586b6f`, exit0 `libfile_4400745efefc81918a26f074e458fcd7`, source/toolchain pins `libfile_f5aec74bb8308191a544b04782936673`.

Actual exact subset focused group, 15/15 PASS, zero fail/skip on all requested tests:
| Area | Result | Raw receipt |
| --- | --- | --- |
| Real PostgreSQL workflow admission and recovery (injected DB failure handled) | 1/1 | `libfile_25b0beddd67c8191baec61cd4f1d1629` |
| Real managed/adopted compose and DB-default omission, both ID wires | 6/6 | `libfile_a70c309030508191a55fce7facf05305` |
| Generated normal compose SDK strict typing/dispatch, both wires | 2/2 | `libfile_bc6aa9b1e2708191ab49d61455dc72f1` |
| Real CLI author-kit/direct report and generator byte comparison | 4/4 | `libfile_e0345f00b60c81919310c2d1c5034fcb` |
| Native REST loopback HTTP/PostgreSQL, both ID wires | 2/2 | `libfile_d9dc842a932481919c1c3e743346f6ef` |

Overall exits all 0 `libfile_ea80f9bfa33c8191b05d9ab9ebcd2fc0`. Final disposable PostgreSQL residue zero `libfile_6e6e06817728819197c56bbf0ef4fe3f`, clean stop `libfile_65f48f8086448191b19f994d164e234e`. Prior failed fixture residue was identified as one exclusively owned test schema, removed and zero baseline reconfirmed before the successful run. No production DB or provider contacted.

Retained source-equivalent grouped actual checks from format tree `f8768b9e0e3fb17d9e04d253e300879d18095b75`: compiler compose 2/2, writer 3/3, workflow-store 8/8, MySQL-feature explicit compose refusal planner 1/1, REST module 2/2 and service configuration 1/1, generated sidecar and SDK 9/9 with baseline no-default bytes unchanged. Installed npm package SHA256 `e5a57cdd401a840d152022d8ed0ae6cf340608991884db681aff0387cf833d41` and Python wheel `58cf6d73a7405b098c025442aa35a32bb929a644441a7ebb7826e6101385d399` actually built and installed; SDK source diff to exact subset zero. These are not full RC or multi-platform package evidence.

Initial failures were retained: author-kit source syntax corrected; SDK mock session actor ID must be a string in both wires, test-only correction; workflow replay flag deliberately never on wire, corrected fixture asserts same exact returned run and a single durable key/row; official REST test registration added without removing tests/lock changes. Actual existing isolated worker startup probe fails on this host (required bubblewrap NETLINK_ROUTE denied), independently of the new worker command. Worker dev commands **excluded** from this integration and remain private, not validated on a supported host. No security or isolation downgrade.

## Acceptance boundary

Related canonical items DEFAULT-01, DATA-06, BIZ-04, FLOW-01, JOB-01/02, HTTP-01/02/03, AI-01/02 and DX-04 have actual partial product evidence and enter IN_PROGRESS. None is declared DONE by this batch: full item-level UX, compatibility, diverse-domain coverage, prerequisite decisions, live MySQL where applicable, independent model benchmark, full regression/hosted RC and release gates remain open. Preserve 103 items and 73 P0s. **RELEASE_BLOCKED**; no release/tag/package publication.
