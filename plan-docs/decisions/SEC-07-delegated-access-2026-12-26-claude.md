# SEC-07 delegated administrator access: operator-created grants, grantee's own authority, both identities in the audit

2026-12-26. Authority: founder approval of the recommended design (option B-minimal) of the 2026-12-26 decision memo `plan-docs/backend-capability/sec-07-10-11-13-14-audit-secret-lifecycle-2026-12-26-claude.md`, with instruction to decide the remaining choices (subject on the wire, job re-resolution, audit columns) without asking. This file does not change any ledger status.

## Problem

An administrator who acts on a user's data (support, correction, impersonation-free assistance) had two bad options: an app-declared administrator transition with the administrator as actor and an explicit target (no record of whose request it served, no expiry, no revocation), or nothing. Forged `act`, `subject` or `on_behalf_of` claims are ignored on purpose, so there was also no server-owned way to say "this administrator may act for this subject until Friday". Acceptance: actor/subject distinction, no privilege escalation, expiry and traceability.

## Design gate (docs/PRINCIPLES.md section 4)

1. Principles served: 2 (the server decides and records; the client only names) and 4 (explicit, machine-checkable authority). Tension with 1 (less backend work): none, the app declares nothing.
2. Caller expressiveness: one optional request header; every existing request is unchanged.
3. Application developer burden: none. No DSL syntax was added (the memo recommended no DSL change in the first slice).
4. Server authority: grants are created only by the operator (`aip service delegation`, migration role). No wire route creates, extends or lists a grant, so the grantee cannot mint one and a delegated request cannot delegate again (non-transitive by construction).
5. TS/Python ergonomics: `onBehalfOf(subject, fetch)` and `Client(..., on_behalf_of=...)`.
6. One way to express the intent: the header. There is no body field and no second spelling.
7. No means treated as an end: the grant is an additional gate and an attribution, never a permission source.
8. No Open decision of `docs/DECISIONS.md` is decided here beyond the memo's approved recommendation.

## Chosen design

### Authority model: no actor substitution

The request keeps running as the authenticated administrator (the grantee), under the grantee's own `rows read`, `allow` and `from` policies. A grant can therefore never authorize more than the grantee can already do (anti-escalation by construction; test: a grantee with a grant on a row they cannot read is still refused by their own policy). What the grant adds is:

1. a server-side precondition: a request that names a subject needs one active grant for exactly (grantee, subject, audience, resource, operation);
2. an operator-controlled "delegation only" marker (`aip_delegation_required`) on a resource transition or create: a request that names no subject is refused for those operations;
3. audit attribution.

The subject is not matched against row ownership. The platform has no declared owner column per resource, so a grant scopes the administrator to an operation and names the subject for attribution and expiry; it does not restrict which of the grantee's visible rows the operation touches. A row-level subject binding would need a DSL declaration of ownership and is not part of this slice.

### Tables (infrastructure schema `aip_infra_<hash>`, created by `aip service delegation enable`)

- `aip_delegations(id, grantee_actor bigint, subject text, audience, resource, operation, not_before, expires_at, revoked_at, created_by, created_at)`. `audience` is `apply | read | extension | job`; `operation` is a transition or extension name, `$create`, `$read`, or the job operation name (resource `$job`). Checks: `expires_at > not_before`, subject differs from the grantee, audience in the list. The window is at most 30 days. Index on the lookup key.
- `aip_delegation_required(resource, operation)`.
- `aip_audit` gains `subject_id text` and `delegation_id bigint` (`ALTER TABLE ... ADD COLUMN IF NOT EXISTS`, and in the `CREATE TABLE` of new provisions). `actor_id` stays the original actor (the grantee). Both are `NULL` for an ordinary write. The existing append-only trigger is unchanged.

The server never creates these tables itself. At start it detects them; if they are absent delegation is off and a request naming a subject is refused (not ignored). If the delegation tables exist but the audit columns do not, start fails with the instruction to run `delegation enable`. The runtime role needs `SELECT` and the row lock on `aip_delegations`; creating, revoking and requiring need the migration role, so the runtime role of a deployed server cannot forge a grant.

### Wire

Request header `x-aip-on-behalf-of: <subject>`, subject `[A-Za-z0-9-]{1,64}` (an actor id or UUID). A malformed or repeated header is `WIRE.BAD_REQUEST`. It is honored on `/read`, `/apply` (transitions, creates, bundles, compose, write extensions), `/extension` and `/jobs/enqueue`; on every other route and on the MySQL adapter the header is refused with `WIRE.FORBIDDEN` (fail closed instead of silently dropping the attribution). It is not in the CORS allow-list: delegated calls are for backend or admin tools, not browser origins.

### Enforcement points

- Writes: `spike_v3_write::delegation::gate` runs inside the write transaction before each transition and create (`execute_prepared_apply`, `create_row_with_conflict`). It reads the grant `FOR SHARE`, so a concurrent revocation waits for the transaction and the next transaction sees it revoked (revocation is atomic with respect to a transaction that relies on the grant). The validity window is judged with `clock_timestamp()`. Before COMMIT the transaction re-checks that every grant it used is still unrevoked and unexpired (expiry race): `commit()` for the direct paths, `apply_attempt` for `/apply`, and the write-extension commit path.
- Reads, extension calls: admission before execution (`delegation::admission`), same refusal.
- Jobs: enqueue needs a `job` grant for the job operation; the grant id and subject are stored in the job's grant data (`delegation: {subject, grant}`; old rows have none, so nothing changes for them). Every lease execution re-resolves exactly that grant id `FOR SHARE` in the guard transaction and again inside each data effect: a revoked or expired grant stops a queued job before any effect (test: no effect row, error `WIRE.FORBIDDEN`). Audit rows of the job's effects carry the subject and the grant.
- Write extensions: the call needs an `extension` grant for the extension; each transition the extension performs through `ctx` needs an `extension` grant for that transition. A grant for the call does not amplify into its inner writes (confused deputy).
- Every failure (no grant, other subject, other operation or audience, expired, revoked, not yet valid, delegation not installed) returns the same `WIRE.FORBIDDEN` with the same message, so the subject set cannot be enumerated by differing errors. A `required` operation without a subject returns the same refusal.

### Operator CLI

`aip service delegation --config service.json enable | grant --grantee N --subject S --audience A --resource R --operation O --valid-for-secs T [--not-before-in-secs T] [--created-by NAME] | revoke --id N | require --resource R --operation O [--remove] | list [--limit N]`. `aip service audit list` shows `subjectId` and `delegationId` and filters with `--subject`.

## Alternatives rejected

- Actor substitution (the PoC `impersonate`): the request would run with the subject's policies and the grantee's authority would be unbounded by their own; rejected in the memo as too broad.
- Subject in the request body: every request shape (read, apply, extension, job, bundle) would need the field and validation; a header is one parse point and cannot collide with the app's input fields.
- A DSL form (`delegate ... to ...`): new syntax in all five authoring forms with no need yet; the operator-controlled marker gives the same "this transition is delegation-only" effect without it.
- Grants created over the wire by an administrator: makes chaining and self-grant possible; removed by making grant creation operator-only.
- Inherit the grant in a queued job without re-checking: a revoked grant would keep acting; the job re-resolves the grant id at every lease and effect.

## Compatibility

Opt-in. Without the tables or without the header nothing changes. `aip_audit` has two extra nullable columns; existing readers that name their columns are unaffected, and `aip service audit` handles tables without them. Job grant data gains an optional `delegation` key that old servers ignore and old rows lack. No fingerprint, facts or DSL change.

## Security notes and limits

- Threat model tested: grant chaining (no route creates a grant, header without grant refused), confused deputy (grant for X does not open Y, other audience, other subject, other grantee), stale grant in a queued job, expiry race at commit, differential errors (uniform message, equal for an unknown subject), grant created by the grantee (no such route; the runtime role cannot insert), audit with both identities, revocation atomicity (revoke waits for the transaction holding the grant).
- Not covered: an idempotent replay of an already committed `/apply` key returns the stored receipt without a new grant check (no new effect); two IdP subjects mapped to one actor remain indistinguishable in the audit (existing recorded limitation); the subject is not checked against row ownership (above); the MySQL adapter has no delegation (refused fail closed); SSE/WebSocket reads are not delegable.
