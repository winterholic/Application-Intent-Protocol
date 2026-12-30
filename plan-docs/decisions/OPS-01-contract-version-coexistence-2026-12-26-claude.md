# OPS-01 contract version coexistence: operator-approved shared reads between adjacent versions

2026-12-26. Authority: founder approval of new contracts for the OPS gap items (`opsgap` brief); the remaining choices were decided here without asking. This file does not change any ledger status.

## Problem

During a rolling upgrade, an SDK generated from version N talks to a service running N+1 (or the reverse). The contract fingerprint gate (`x-aip-contract`) refuses every such request, including reads that both versions define identically, so a deployment cannot be upgraded without a flag day for its clients. The offline pair check (`additive_operation_pair`) and the operator manifest type (`CompatibilityAdmission`) and both SDK clients (`connectCompatibilityReads`, `connect_compatibility_reads`) existed, but no service route consumed them. Acceptance: versioned opt-in routing in both directions on real managed routes, breaking changes rejected, no policy downgrade.

## Design gate (docs/PRINCIPLES.md section 4)

1. Principles served: 2 (the server decides; the client names a pinned contract) and 4 (explicit authority). Tension with 1 (less backend work): none; the application definition is unchanged.
2. Caller expressiveness: none added to the default client. The explicit opt-in client (already shipped, read-only, two methods) now works against a live service.
3. Application developer burden: none. No DSL syntax, no fact or fingerprint change. One operator command and one config key.
4. Server authority: the operator approves one pair and the list of shared reads, offline, with `aip service compat-plan`. Neither fingerprints nor the manifest authenticate a request.
5. TS/Python ergonomics: `connectCompatibilityReads(base, token, binding, {serverFingerprint, serverFactsDigest, allowedOperations})` and `connect_compatibility_reads(...)`, both unchanged. The values come from the plan output.
6. One way to express it: one manifest, one config key, one explicit client.
7. No means treated as an end: the shared read is authorized by the answering server's current policy like any other call.
8. No Open decision of `docs/DECISIONS.md` is decided here.

## Chosen design

### What is allowed

Only a pair (old, new) of one definition in the Code DSL where every fact except `operations` is identical, every existing operation is byte-identical (so policies, `allow`, deadlines, dependencies and implementations cannot differ), and the newer version only adds synchronous effect-none reads, with a changed fingerprint. The operator lists the shared synchronous reads that either version may answer for the other (1 to 128 names, each shared by both). Everything else keeps the exact gate:

- `/read`, `/apply`, `/status`, `/extension`, `/operation/stream`, `/jobs/*`, files, events, messages, RAG, objects and websockets are not touched;
- an operation that exists in only one version, a job, a stream, a write, an operation outside the list, an unknown fingerprint, a missing pin, a malformed discovery request: refused with the existing codes.

### Operator flow

`aip service compat-plan --old old.aip --new new.aip --wire decimal --allow-read existing --out manifest.json` runs the offline eligibility check, computes the facts digests and fingerprints, and writes the manifest (`aip-operation-compatibility/1`, definitions embedded, pins included). The service config gets `"compatibility": {"manifest": "manifest.json"}` on both deployments (the same file). At start the service builds the admission from its own successful preflight receipt (the database marker for this schema must equal the digest of the facts it runs), re-derives the pair from the embedded definitions, and refuses to start if a pin differs (edited fingerprint or digest), the deployed definition is in neither side of the pair, a listed read is not shared, a peer is duplicated, a member is unknown, or the file exceeds 2 MiB.

### Request path

`POST /capabilities {"compatibility":"aip-operation-compatibility/1"}` with `x-aip-contract: <client fingerprint>`: after authentication, only if the manifest names exactly this peer, and after the deployment fence has confirmed the stored marker equals the running facts digest, the service answers the catalog of the approved shared reads (descriptors identical to the client's local ones), `idWire`, the client's own fingerprint as `contractFingerprint`, and `compatibility: {version, serverFingerprint, serverFactsDigest}`. Otherwise `WIRE.CONTRACT_MISMATCH` (or, with no manifest configured, the same `WIRE.BAD_REQUEST` an unknown projection already gets).

`POST /operation` with a fingerprint that is not the service's own: the early contract check asks the admission for a candidate (exact peer, listed shared read, exactly `{operation, input}`, current schema, fingerprint and wire, no `x-aip-on-behalf-of`). A candidate proceeds through the unchanged path: session, rate admission, rollout gate, input validation against the service's own facts, deployment fence (which must pass or the request is refused as `WIRE.DEPLOYMENT_CHANGED` and the like), delegation admission, execution under the caller and the service's current policy, principal recheck. The success reply names the pinned peer contract in `contractFingerprint`, adds `idWire` and the `compatibility` identity, which the SDK compares exactly.

### No policy downgrade

1. Eligibility requires the shared operations to be identical, including `allow`: a pair whose policy differs is refused by `compat-plan` and by the service at start.
2. Execution never uses a legacy policy: the answering service always runs its own current facts. There is no code path that loads the peer's definition for execution.
3. The manifest's embedded definitions are used only to derive and compare pins.
4. A listed operation is not a permission: tested with a listed `allow false` operation, which is refused with the same code as for the service's own clients.
5. A marker that no longer matches (a migration landed under a running process) refuses both discovery and calls.

### Alternatives considered

- Server-side translation between versions: needs a semantic mapping language; out of scope and risky.
- Accepting a client-supplied list of compatible fingerprints: the client would grant itself access. Rejected; the operator manifest is the only source.
- Extending the default `connect` client to retry with a peer pin: hides a contract difference behind a default. Rejected; the opt-in client stays separate.
- Allowing writes and jobs: replay and idempotency journals are keyed by contract; a cross-contract replay is not provably safe. Left out.
- Three or more versions: a manifest holds up to 8 pairs, each with a distinct peer, so a service can approve several older peers; transitive compatibility is not inferred.

## Compatibility

Absent `compatibility` in the service config nothing changes. No generated file, fact, digest or fingerprint changes. MySQL: the shared-read route depends on the PostgreSQL deployment marker and fence; a relational adapter never selects a compatibility candidate. Residual stated in the evidence file. Authoring forms: the pair check reads the Code DSL, so definitions authored as TypeScript, Python or H forms must be exported to `.aip` for planning; adding a syntax is not part of this change.

## Security

- Fingerprints and the manifest are inputs, never credentials: authentication, rate admission, policy and the deployment fence all run.
- The selection compares exact strings against operator-pinned values derived from definitions the service re-parses at start; a forged fingerprint selects nothing.
- Discovery reveals only descriptors of the listed shared reads to an authenticated caller; no definition text, digest list or policy is returned other than the two identity pins the operator already holds.
- Refusal messages are constant text.
