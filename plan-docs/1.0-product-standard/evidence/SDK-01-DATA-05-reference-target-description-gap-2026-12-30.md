# SDK-01 / DATA-05 reference equality target description gap (2026-12-30)

**OPEN, actual discrepancy; no acceptance promotion.** The current ordinary read filter for a declared relation equality is supported, while existing ordinary apply-target equality explicitly refuses a reference field. Generated newer-wire apply target descriptors nevertheless advertise that reference equality, unlike the existing legacy TypeScript/canonical renderer. This is a contract-description mismatch, not authorization failure in the server. Keep the safe existing refusal; no source, authorization, descriptor, fingerprint, pin or runtime change in this checkpoint.

## Exact neutral proof

Opt-in diagnostic `product/tests/diagnostics/ordinary-reference-target-contract.mjs` (blob f9d5709367e5fbf59da9f922f8890c384f819658) uses only synthetic local Curator/Category/Exhibit rows and current signed fixture test clients. It is explicitly not a required normal selector or passing product capability assertion: it checks the currently observed gap so a future correction can revise the assertion. Actual declaration SHA256 ff305e34383c1d568aefd8c5b582907b6f7c15db51a8b6afeb9506ef5624c7d0, actual `service check --for-postgres-init` execution digest 71e119575f593199d03d53830fa84a8450a5e45f5b1e244b900a5c739e1df0ff, no Worker. Actual linked native CLI SHA256 897b2ffc69b06feb3c0a1b49bb0d5678255d03e5ac1a8beaa1f7500e4d60c9bb, disposable PostgreSQL17, both newer modes actual diagnostic 2/2 (reproduces mismatch), final log SHA256 cac922f2de4e332de893fad9c5d4a50925fd3f65ce79be919772bced46f05461.

| Actual mode | Canonical whereFields.category | Generated TS where category | Generated Python where category | Native ordinary apply reference equality |
| --- | --- | --- | --- | --- |
| decimal-string-v13 | filterable:true, category ID string | Id<"Category"> | CategoryId | WIRE.FILTER_NOT_ALLOWED raw + TS + Python |
| safe-number-v13 | filterable:true, category ID integer | Id<"Category"> | CategoryId | WIRE.FILTER_NOT_ALLOWED raw + TS + Python |
| legacy renderer only | filterable:false | never | not verified | NOT_RUN legacy HTTP |

Actual newer pinned binding fingerprints 632868bc2c13ece0837bd82bc5a1c6d361d687631ec2dd12ea6eec22b78bc6c0 / afb0b681027368b8d77dde82117b1c6ab4e42db1221d6b427a8c5a0853e77726. Actual scoped legacy direct renderer (coherent candidate codegen rlib4bbe61f1..., exact current source) emitted filterable:false and category:never, legacy fingerprint62421824574da22e10543db42726d35094652f43aba7185a251e0f9adcf0c1f8. Legacy renderer native executable SHA256 9b48a7f2d8aa1e284b8edf4a70d9156b52cf36d480da17e628ed9ca2b197ce4f; output log SHA256 e0975b8e398c0e96e2f81db8cb9969654c0b6e33d968a828665d7810b3a3fdab. No legacy live service claim.

Actual normal reference equality read returns each actor's own visible row; all refused write target requests leave independent SQL state unchanged. Applying the known already-visible explicit ID through existing authorization succeeds only for the actor's own row. This is an existing supported ID action, **not** equivalent to an atomic reference-filter selection and not a new proposed bypass. No hidden reference lookup, policy weakening, external tenant or production data tested.

## Decision options for the product standard

1. **Recommended contract correction before 1.0:** accurately mark reference apply-target equality unsupported across canonical model and generated TS/Python, keeping actual server refusal, ordinary reference reads and explicit ID authorization unchanged. This changes advertised public contract/legacy fingerprints; requires an explicit compatible upgrade/regeneration decision and actual full corpus/SDK/client coexistence proof, not a silent type-only fix.
2. If first-class reference-filtered writes are genuinely required, design an independently authorized, policy-preserving declarative contract and review its behavior against every applicable adapter and visibility boundary before implementation. Do not interpret current generated metadata as permission or relax existing refusal to match it. An actual semantic/compatibility decision and independent native positive/negative validation are required.
3. Retain current runtime refusal and disclose the description mismatch while decision is pending; this documentation is not completion of the product-standard DATA-05/SDK-01 requirement.

Reproduce using the normal fixture helper and actual CLI on a dedicated local test DB: `node --test product/tests/diagnostics/ordinary-reference-target-contract.mjs`. Full RC, live MySQL, Worker and new feature acceptance remain NOT_RUN here.
