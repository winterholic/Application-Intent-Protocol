# SEC-07 / SEC-14 / BIZ-04 — native composition operator-authority convergence candidate

Exact source baseline `1b4794fba237bc511c9d709d3dac29e5b8a33e71`. Source-only, PostgreSQL actual **NOT_RUN** here. No public DSL, API, fingerprint, configuration authority, auth issuance, MySQL delegation, or release decision changed.

## Causal source defect

Approved SEC-07 explicitly promises /apply transitions, creates, atomic bundles and compose: every executed transition must satisfy its exact delegated grant (or operator delegation-required marker), use the grantee's own policy, record grant/actor/subject and recheck used grants before commit. The approved subsequent row-owner binding applies to changed and unchanged rows. SEC-14 explicitly requires per-operation actor consent inside the write transaction, after the delegation gate and before judgement, not a policy substitution. An already committed idempotency-key replay without new grant check is expressly documented as an exception; no new effect executes on replay.

Native ordinary apply and scalar compose patch call execute_prepared_apply, and compose create calls create_row_with_conflict. Legacy parameterless compose Step::Tr (including on:self and a compose inside an atomic bundle) instead called judge/effects/update directly, skipping the delegation gate, consent gate and delegated owner checks. The transport does not replace that missed guard: /apply accepts the subject header, scopes the DelegationCtx, and rechecks only the grant IDs actually used before commit. An unguarded legacy step could thus mutate with a missing/revoked/expired grant or delegation-required marker, an owner mismatch, missing/withdrawn/wrong-version consent, or write an audit row lacking its grant ID, even though an identical ordinary apply is correctly gated.

## Scope of correction

Share the ordinary transition delegation+consent admission and exact named/selected ownership check helpers with Step::Tr. Apply the operation grant/required-marker gate to every selected compose operation before its root visibility lookup, including nested compose before the bundle pre-lock pass, so missing grants fail before querying business rows. Do not precheck a future step's owner from stale pre-composition state: owner is checked on the actual explicitly selected or resolved self row before its judgement, then on changed and unchanged selections after. Consent remains before the actual transition judgement/self lookup. The existing create path still owns its create value/consent enforcement. A live grant is not a replacement for the grantee's row visibility, transition policy or sameScope; compose-only declarations, legacy compose bulk vs direct apply limits, target shape, step sequencing, effects, current public write/receipt semantics and the founder's old-key replay exemption are unchanged. The existing used-grant map and commit recheck now actually receive the legacy compose operation grant. No new targetAccess or direct exposeApply restrictions are imposed on legacy compose.

CL-WP4 may own separate refusal code in this file; the candidate modifies only authorization setup, pre-lock admission for nested compose, and Step::Tr gate/owner call sites. No change to judge, effects, business refusal, parser/defaults or local accounts.

## Required actual proof

New two independent formal integration targets, PostgreSQL real wire server (worker-free, actual persisted principal lookup plus recheck through a test-only authenticated-subject fixture, not IdP issuance). `cargo test --manifest-path engine/aip-transport/Cargo.toml --test compose_authority_safe --test compose_authority_decimal` with owned explicit test DB. Before-fix runtime against same tests should demonstrate real missing grant accepted; retain raw baseline. Final both SafeNumber/DecimalString cases assert:
- standalone and nested compose no grant/required marker/expired/revoked/owner mismatch incl unchanged and resolved self, valid grant with hidden root still refused;
- ordinary legacy compose bulk preserved, valid delegated audit actor+subject+grant, self semantics, sequential change-of-owner before next gated operation succeeds;
- per-step policy and sameScope still decide after grant; actual preceding apply/compose update rolls back on later denied transition, no committed business/audit/idempotency data;
- consent absent/another account/wrong version/withdrawn/delegated refuses, own v2 allows and requirement removal restores behavior; denied cases exact unchanged full business snapshot and zero key settlement/audit rows;
- same committed key replay after grant revoke unchanged, fresh key denied (existing documented exemption).

Retain relevant existing native delegation/owner and consent tests, existing compose/bundle tests; use formal actual local compile+format and no test weakening. Existing MySQL fail-closed delegation and privacy adapter limits unchanged, no live MySQL claim. No new claim about external provider, account issuance, or old replay disclosure. Canonical acceptance remains partial.
