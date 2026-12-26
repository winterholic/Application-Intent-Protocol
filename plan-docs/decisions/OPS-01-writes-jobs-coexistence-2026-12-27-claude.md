# OPS-01 coexistence for writes and jobs, five authoring forms, MySQL

2026-12-27. Authority: founder approval of new public contracts for the OPS gap items (`ops2` brief); open choices were decided here without asking. Extends `OPS-01-contract-version-coexistence-2026-12-26-claude.md` (shared reads, PostgreSQL, Code DSL). This file does not change any ledger status.

## Problem

The first OPS-01 slice let an SDK built for version N call a service running N+1 only for shared synchronous reads through `/operation`. A rolling upgrade also needs writes (`/apply` transitions, create, upsert, compose, bundles, public write extensions), `/read` of resources, and durable job enqueue (with the job lifecycle routes) to work across the two versions, definitions authored in any of the five forms must be plannable, and MySQL deployments must be able to do the same.

## Design gate (docs/PRINCIPLES.md section 4)

1. Principles: 2 (the server decides; the client names a pinned contract) and 4 (explicit authority). Tension with 1: none, the application definition and its DSL are unchanged.
2. Caller expressiveness: none added to the default client. A new explicit opt-in client (`connectCompatibility`, `connect_compatibility`) exposes the approved calls.
3. Developer burden: none. No DSL syntax, no fact or fingerprint change for any existing definition. Operators add flags to the existing `compat-plan` command.
4. Server authority: the operator approves one pair and a list per call family, offline. A fingerprint or a manifest entry never authenticates or authorizes a request; the answering server's own policy, validation, rollout gates, idempotency journal and deployment fence decide every listed call.
5. TS/Python ergonomics: one factory per language with the same list names. Both reject unlisted calls before sending.
6. One way to express it: one manifest format (version 2), one config key, one explicit client.
7. No means treated as an end: a listed write is authorized by the server's current policy like any other call.
8. No Open decision of `docs/DECISIONS.md` is decided here.

## Chosen design

### Proof of input and effect compatibility

`additive_operation_pair_scoped` (spike-v5-sdk) is the only way to obtain an eligible pair. It requires every fact except the operation map to be identical in the two normalized definitions (resources, row policies, field policies, transitions, create/upsert/compose exposure, extensions, tenancy, limits, enums), every old operation to be byte-identical in the new one, and the only additions to be effect-none synchronous reads or durable `job` operations (a stream or anything else is `NonReadOperationAdded`). The fingerprint of the chosen contract scope must change, otherwise the pair is pointless (`FingerprintUnchanged`). Because the declarations are identical, a transition, create, bundle step, write extension or job that exists in both versions means exactly the same thing to both: same input shape, same policy, same effect. That identity of normalized facts is the compatibility proof for inputs and effects; there is no weaker "similar shape" path. A job added by the newer version is unknown to the older one, so it cannot be approved. Candidates are computed by the pair (`shared_writes`, `shared_write_extensions`, `shared_jobs`), never typed in.

### Manifest version 2

`aip-operation-compatibility/2` keeps every version 1 field and adds optional per-pair fields: `oldForm`/`newForm` (`aip`, `e.ts`, `e.py`, `h.ts`, `h.py`), `scope` (`apply`, `extensions`, `all-extensions`), `allowResourceReads`, `allowWrites`, `allowWriteExtensions`, `allowJobs`. Every entry must be a shared declaration, listed once; at least one list must be non-empty; version 1 manifests reject all version 2 fields. `scope` must equal the contract surface the deployment serves, so the pinned fingerprints are the ones its clients send (PostgreSQL always `all-extensions`; MySQL `all-extensions` with worker writes or jobs, `extensions` with workers only, else `apply`). Pairs are matched against the digest of the definition the service loaded; the database marker is still verified against the deployed facts (these differ only when an external mapping adds storage facts, always the case on MySQL). At startup the pair's fingerprint must equal the fingerprint the process serves, otherwise `COMPAT_CONFIG`: a manifest that could never match a client is a startup error, not a silent no-op.

### Request path

After authentication, a request whose `x-aip-contract` is not the server's own is classified (`Admission::Allowed | Unsupported | NotPeer`) by exact peer fingerprint, method, current schema/marker/fingerprint/wire, and the body's callable:

- `/operation`: exactly `{operation, input}` with a listed shared read (unchanged).
- `/read`: `query.read` (or `query.aggregate`) in `allowResourceReads`.
- `/apply`, `/status`: every action of the request (one per bundle step, up to 256, spelled `Resource.transition`, `Resource.$create`, `$upsert`, `$compose`, or the write extension) in `allowWrites` plus `allowWriteExtensions`. One unlisted step refuses the whole bundle.
- `/jobs/enqueue`: `operation` in `allowJobs`; `/jobs/status|result|cancel|signal` when any job is approved (the run is owner-scoped like for the server's own client).
- Everything else (`/extension`, `/operation/stream`, files, events, messages, RAG, objects, websockets): `Unsupported`.

`Allowed` replaces only the fingerprint comparison. Authentication, tenant resolution, admission, rollout gates, delegation checks, validation, the deployment fence (PostgreSQL per request, MySQL per statement through its catalog fence) and the idempotency journal run unchanged. Delegated (`x-aip-on-behalf-of`) calls are never compat calls. A successful reply echoes `contractFingerprint` (the caller's pin), `idWire` and `compatibility {version, serverFingerprint, serverFactsDigest}`.

### Typed refusal

`WIRE.COMPAT_UNSUPPORTED` (class contract, retry never): the caller is the approved peer of a version 2 manifest and the manifest does not approve the call; nothing was executed. It is only produced after authentication and only for an exact approved peer, so an unauthenticated caller or an unapproved fingerprint still sees `WIRE.CONTRACT_MISMATCH` and learns nothing about the manifest. Version 1 manifests keep `WIRE.CONTRACT_MISMATCH` exactly as before (regression-tested). Registered in `wire_codes.rs`, `spec/wire-errors.md`, and both SDKs' not-executed code lists.

### Idempotency across versions

The journal key is `(principal, key)` and the stored request is the request body; neither contains a contract fingerprint. A write sent by the old client through the new service and then re-sent by the new client (or the reverse) is the same write: `replayed: true`, no second effect; a different body under the same key is `WIRE.IDEMPOTENCY_MISMATCH`. Job runs are journaled with the answering server's own contract, and the same key returns the same run. Both are asserted on PostgreSQL and MySQL.

### Five authoring forms

`compat-plan` loads each definition with the same path as `aip service check` (form from the file suffix, wrong-language diagnostics) so `.aip`, `.e.ts`, `.e.py`, `.h.ts`, `.h.py` are all accepted, in any combination; the manifest records the forms. A definition has one execution digest and one fingerprint regardless of form (checked by the test for all 25 combinations, plus `aip service check` digests of the five forms).

### MySQL

`mysql_service::serve` builds the same admission from the marker `mysql_adopt::deployment` verified. The transport's relational branch uses the same classification: `/read`, `/apply`, `/status`, write extensions and `/jobs/*` are handled as above and echo the identity; the capability catalog does the adapter readiness check instead of the PostgreSQL fence. `/operation` is not served by MySQL at all, so MySQL manifests approve resources, writes, write extensions and jobs.

## Alternatives rejected

- Per-callable "shape similarity" checks instead of whole-fact identity: they would let a policy or transition body differ between versions and make the answer depend on which version runs. Rejected.
- Letting the client pick the manifest or fingerprint set: the operator's list is the only source.
- A single `allowCalls` list: it hides which family a name belongs to and makes the planner unable to prove each family against the right shared set.
- Silently ignoring a manifest whose pair cannot produce the served fingerprint: rejected for a startup error.

## Limits (honest)

- A job lifecycle route is admitted when any job is approved; the run it addresses is the caller's own (owner-scoped), but it may be a run of a job outside the approved list that the same actor enqueued through the server's own client.
- Cross-version caches: the compat client does not use read-dependency caches (`deps`, `maxAgeMs` are returned but not used).
- `/operation/stream`, read extensions (`/extension`), files, events, messages, RAG, objects, websockets stay exact-contract only.
- A new job is not callable by the older client (it does not know it); an added read operation is not shared either. Approvals are intersections.
