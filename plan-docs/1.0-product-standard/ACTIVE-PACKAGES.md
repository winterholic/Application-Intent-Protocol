# Active product packages — 2027-01-02 03:15 KST

This is the cross-session ownership and handoff map, not a second acceptance checklist. [103 canonical product standards](04-IMPLEMENTATION-CHECKLIST.md) remain authoritative. The first verified product group is based on the exact worker-excluded candidate `f38ca7844b230c7a8053d5d14ee6099ac389f77e` and [consolidated actual evidence](evidence/PRODUCT-capability-batch-2027-01-02.md): native compose patch/defaults, delayed workflow/recovery, and fixed opt-in native REST, with real CLI/SDK and exact subset focused verification. Author-kit was already integrated at `7b3a358b`. No full RC or final item acceptance claim.

## Next active package group

Combined private candidate `work/aip-native-product-capability-batch-2-0102@a42ca942e7b1ea313d8373a31511091d2e1707c2` (45 paths; all source-only, actual compilation/verification pending). The source owners re-applied their changes onto the first verified subset, preserving first-package formatting and corrections. Root integration coordinates shared module/CLI registrations and test selectors.

| Package / owner | Product outcome and standards | Owned paths and source checkpoint |
| --- | --- | --- |
| DECLARATIVE-COMPOSE / engine + SDK | Nested atomic bundle can compose against its own prior direct-created same-resource ID; LANG-03, DATA-06, BIZ-04, SDK-01/02 | Engine writer/composite and MySQL explicit boundary, typed TS/Python SDK existing handle and receipt path, exact merged `b8df0a15b3308fc4649ce81906387a10f2c283f2`. |
| SCHEDULER / durable backend | Opt-in bounded missed-slot catch-up; default coalescing stays unchanged, UTC/DST and existing per-slot idempotency; JOB-03 | Schedule module and disjoint durable/mailbox scheduler loops, PG/MySQL fixtures, exact `50c1cc6f057afb9b27b65282a79e381454f12c29`. |
| OPENAPI / native HTTP | Generate OpenAPI 3.1 from actual validated fixed REST route mapping and compiled facts; HTTP-06 | REST transport/OpenAPI modules, narrow server/static config and service CLI, exact `77fbb3db28a17f26225d624e9f53d73bb555b319`. |
| EFFECTIVE-CONFIG / AI-DX | Typed effective workload budgets/default-override provenance without secret/provider identity; DEFAULT-03, AI-01 | Existing effective_config hook and new workload_budgets module, paired samples/tests, exact `0a8b352c31aeda50ae34ec4bdf49bf054c15941c`. |
| COMPAT-INSPECT / SDK-DX | Discover public candidate compatibility actions without automatically generating/authorizing an allow-list; SDK-04, AI-03 | New compat_inspect module and service CLI registration, same exact `0a8b352c`. |
| LOCAL-WORKER / extension lifecycle | Pure developer-only isolated read and stream native launch, typed cases, lifecycle/cleanup | Separate private `cd4d638f` read and `418ca9c7` stream; actual current host Auto probe cannot create required namespace network socket. Do not merge or downgrade isolation; supported isolated runtime verification remains necessary. |

## Shared integration and next priorities

- Before touching code refresh main, inspect these pinned branches and current 103-item ledger. Choose disjoint product packages or coordinate shared files/hunks. Preserve concurrent sessions; never force-push, history rewrite or stale whole-file overwrite. Ownership reflects the current batch, not a permanent lock.
- Current next batch shared lib `637f3385` composes exact OpenAPI and compatibility CLI registrations, common `tools/verify.sh` `7a75de0d` retains complementary selectors and original file mode. Do not repeat install/build for each package; use a single locked retained build and focused native/SDK checks, then broader regression on a fixed candidate.
- Next high-value open capabilities: native stored Int64/Float and typed structured values (reserve explicit applicable compatibility decisions), reusable policy/default/partial changes, first-party session/API-key lifecycle, sync webhook/multipart/remaining HTTP, independent benchmark, platform support and RC. Existing purification and required historical verification remain tracked, not a prerequisite to every independent feature.
- Keep meaningful source commits durable and integrate verified compatible changes to main; distinguish actual tests vs source-only, partial item evidence vs DONE. Do not claim release or publish. Clean only own regenerable artifacts when no longer used; preserve active common caches/checkpoints.
- If environment/capacity interrupts, record exact source, proof and next executable action, resume when allowed. No intermediate user approval for ordinary reversible choices; explicit public contract, authorization, compatibility, release/production boundaries remain.

**RELEASE_BLOCKED**. First group adds partial actual evidence, not 1.0 completion. Next group has not been executed.
