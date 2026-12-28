# BIZ-01 / BIZ-03: ordinary condition and shared-rule capability boundary (non-normative)

Stage: 247a34d659b44eefe9e54d813e21eb6288102adc. Status: evidence of existing compiler capability; design decision proposed; neither row nor release gate passed.

## Existing verified capability

A fresh two-domain definition (SupplyBin and WorkshopSession) compiles using existing typed predicates, post-write checks, transition from conditions, and keyed native Bool read projections. Both read projections and both transition preconditions reference the same named scalar availability rule through a typed row wrapper. Both post-write checks use a separate shared capacity-invariant rule. The read operation facts explicitly require no worker implementation. Replacing the scalar availability rule once changes that predicate fact and the execution digest; retaining the old predicate fact reproduces the entire original execution document, including four existing call sites. This proves compiler composition only, not runtime branch/error handling or database parity.

## Concrete public-contract boundary

- The language permits typed comparisons in predicates, but attempting to compute an ordinary prospective increment inside a predicate is rejected with DEF.ARITH_NOT_ALLOWED. Existing arithmetic is defined for transition assignment/effect values, not general predicate operands.
- The workflow grammar and emitted plan support typed bindings/results, dependency outcomes, durable wait and bounded fan-out. They have no ordinary boolean-result branch selector. A workflow step must target an operation job, with its own implementation; direct execution of a native resource transition or native read inside a step is not an existing declared surface.
- Existing named predicates can be reused as documented in check/from/projection. Static membership in a job's allow is not equivalent to shared business-rule validation: authorization failure and ordinary business rejection must remain distinct. Native checks currently report platform check failure; typed application rejection is an extension/worker contract. A single stable typed business rule rejection declaration reusable across read/write/job is not established.
- Consequently ordinary conditional intermediate-result orchestration and reusable typed result/rejection still require application glue or worker extensions. Do not disguise those as native completion.

## Proposed product-level decision, requiring contract review

Choose a narrowly bounded additive internal/server-native business expression and conditional execution layer. Keep business conditions separate from authorization; evaluate only existing typed, validated values at the already-authorized execution boundary. Consider arithmetic of existing bounded numeric values only where precise overflow/null/Decimal behavior is specified. Define typed failure vs normal false result separately; do not repurpose permission denials as business outcomes. Allow conditional branch selection only over typed, durably recorded prior results and bounded graphs, with explicit no-match/skip/result/failure rules; initially support existing ordinary native actions only through their existing checked transaction boundaries. Preserve current workflow behavior when no new declaration is present. No extension, provider, or authorization expansion is implied by this proposal.

Acceptance: independent two-domain native scenarios, each with positive and ordinary business-negative outcomes, one changed source rule with all declared consumers re-evaluated, deterministic typed result/error parity, no app callback for ordinary decisions, exact existing behavior/digests when new features omitted, explicit invalid type/overflow/null and skipped dependency checks; complete positive PostgreSQL and MySQL runtime proof, read/write/job response contract and SDK parity, restart/duplicate behavior for durable branches, independent review of unchanged authorization and transaction boundaries. Record real native execution separately from compiler evidence and worker-extension controls. Do not promote BIZ-01/03 on these compiler tests alone.

Evidence: exact Rust1.98.1 compiler source compiled with cached serde_json/sha2; independent test executable 2/2. Current source-only audit; no DB, no network server, no new grammar or policy changes, no official release.
