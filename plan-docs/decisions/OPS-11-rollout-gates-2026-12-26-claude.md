# OPS-11 rollout gates: versioned, restrict-only feature switches with immutable history

2026-12-26. Authority: founder approval of new contracts for the OPS gap items (`opsgap` brief); the remaining choices were decided here without asking. This file does not change any ledger status.

## Problem

OPS-11 (config and feature flags) had a runbook rule (a flag must never bypass authentication, the schema fence or the contract fingerprint) and static configuration, but no mechanism: no versioned or authorized flag and cohort model, no immutable configuration identity, no bounded rollout and rollback, no multi-instance convergence or stale refusal, no proof that a flag cannot change policy, and no auditable history. Acceptance: those six properties, shown by tests.

## Design gate (docs/PRINCIPLES.md section 4)

1. Principles served: 2 (the server decides; the client only receives an outcome) and 4 (explicit, machine-checkable authority). Tension with 1 (less backend work): none for application authors, the application definition is unchanged.
2. Caller expressiveness: none added. A caller sees one more refusal code on a target the operator gated.
3. Application developer burden: none. No DSL syntax, fact or fingerprint change, so every existing app keeps its facts, digest and contract fingerprint. Because a gate does not alter the contract, SDKs need no regeneration.
4. Server authority: gates are written only by the operator with the migration role (`aip service rollout`). No wire route reads or writes a flag.
5. TS/Python ergonomics: unchanged; `WIRE.FEATURE_DISABLED` and `WIRE.ROLLOUT_UNAVAILABLE` surface as the ordinary error code both SDKs already carry through (`retry` comes from the registry).
6. One way to express it: one JSON document (`aip-rollout/1`) per generation.
7. No means treated as an end: a gate is a precondition, never a permission source.
8. No Open decision of `docs/DECISIONS.md` is decided here.

## Chosen design

### Model

A document has `flags` and `gates`. A flag is `{enabled, percent 0..100, allow[], deny[]}` over actor ids. A gate maps `operation:<name>` or `extension:<Resource.name>` to a flag. Evaluation order, fixed: not enabled (kill switch) refuses; `deny` refuses; `allow` admits; otherwise the caller is admitted when `sha256(flag NUL actorId) mod 100 < percent`. An undefined flag, or a caller without an actor id, is off. Everything the document does not gate is untouched.

### Restrict-only (policy invariance)

The gate runs after the contract check and authentication and before any journal replay, job enqueue or worker call, on `/operation`, `/operation/stream`, `/extension`, the write-extension form of `/apply`, and `/jobs/enqueue`. It can only answer `WIRE.FEATURE_DISABLED` or `WIRE.ROLLOUT_UNAVAILABLE`; when it lets a request through, every later check (principal, row policy, `allow`, deployment fence, schema digest, input validation, rate limit) still runs unchanged. There is no flag value that admits what those checks refuse. A flag also cannot add authentication: an allow-listed actor without a valid token is refused by authentication first. Direct `/read` and `/apply` transitions are not gateable (a gate names an operation or extension), so a flag cannot hide a read from one caller while a sibling route still returns it.

### State

Infrastructure schema, created by `aip service rollout enable` (migration role):

- `aip_rollout_generation(generation bigint PK, created_at, actor, note, doc jsonb, digest, parent)`. Append-only: a trigger refuses `UPDATE`, `DELETE` and `TRUNCATE` for every role including the owner. A generation is `max + 1` computed under a `SHARE ROW EXCLUSIVE` table lock, so numbers are contiguous and monotonic. `--expect-generation N` refuses the write when another operator appended first (optimistic concurrency).
- `aip_rollout_instances(instance, generation, seen_at)`: heartbeat written by each server (best effort; a missing privilege never affects serving).

The digest is SHA-256 of the canonical serialization (sorted maps and sets), so two textually different but equal documents have one identity, and a rollback repeats a document with the same digest as the original.

Rollback is `aip service rollout rollback --to N`: it appends a new generation with `parent = N` and the same document. History is never edited.

### Operator validation

`apply` parses strictly (unknown members, out-of-range values, malformed names, dangling flag references, more than 128 flags, 256 gates or 256 actors per list, more than 64 KiB are refused) and checks every gate target against the deployed definition (`aip_migrate_meta` facts): a typo is an error, not a silent no-op. Nothing malformed becomes a generation, so no server can observe one.

### Runtime convergence and failure behaviour

A server configured with `rollout` (`refresh_secs`, `max_staleness_secs`; defaults 5 and 60; staleness at least twice the refresh) requires the tables and a valid newest generation at start, or it does not start. It then polls the newest row every `refresh_secs` and swaps the applied document atomically. In-flight requests are decided once at admission, so a generation change never splits one request; a job is decided at enqueue and the queued job is not revoked by a later generation (this is a start gate, stated in the docs).

Fail closed, for gated targets only:

- not able to read the table for `max_staleness_secs`: `WIRE.ROLLOUT_UNAVAILABLE`;
- the newest row fails validation or its digest (tampering behind the append-only guard): `WIRE.ROLLOUT_UNAVAILABLE` until a valid newer generation arrives;
- the newest generation is lower than what the process applied (restored copy, lagging replica, deleted row): the process never moves back and the read does not count as fresh, so it goes stale;
- the same generation number with a different digest (forked history): treated as broken.

Ungated targets are never affected by any of these. A newest generation that adds a gate cannot be read while it is broken, so its new gates are not enforced until it is repaired; this is reported by `aip_rollout_broken` and by the stale refusals of previously gated targets, and the operator repairs by appending a valid generation.

`/metrics` (token protected, as before) exposes `aip_rollout_generation`, `aip_rollout_broken`, `aip_rollout_refresh_failures_total`, `aip_rollout_denied_total{reason}`. `aip service rollout status` lists instances that reported within a window and whether all run the newest generation.

### Codes

`WIRE.FEATURE_DISABLED` (authorization, retry never): the operator turned the target off for this caller. `WIRE.ROLLOUT_UNAVAILABLE` (availability, retry later): this instance cannot prove a current valid generation. Both registered in the wire code registry and `spec/wire-errors.md`. Messages name no flag, cohort or percentage, so a caller cannot probe the cohort definition.

## Alternatives considered

- Flags in the service config file: no history, no authorization boundary, restart to change, no convergence view. Rejected.
- Flags as a wire-readable endpoint for SDKs: invites client-side branching on server flags and leaks cohorts. Rejected; the server decides.
- Flags that can also open things (kill and enable switches for policy): violates principle 4, a flag would become a second authorization system. Rejected; restrict-only.
- Mutable current-pointer table with an audit trigger: the pointer could be rewritten without a trace. The append-only generation table makes the history itself the state.
- Gating `/read` and `/apply` transitions: they are not operations or extensions, and hiding a read from a cohort while another route returns it would be a false guarantee. Left out and documented.
- Percent by random draw per request: unstable cohorts. The stable hash keeps a caller in or out across requests and instances.

## Compatibility

Absent `rollout` in the service config nothing changes: no table is read and no gate evaluated. The new code set is additive. Existing facts, digests and fingerprints are unchanged (no generated file changes). MySQL: a gate depends on the PostgreSQL infrastructure schema; the MySQL adapter does not serve it (a server with `rollout` and a relational adapter refuses to start). Residual stated in the evidence file.

## Security

- Writes need the migration role; the runtime role needs `SELECT` on the generation table and `INSERT, UPDATE` on the instance table only (tested with a restricted role: read and refresh succeed, append fails and writes nothing).
- Documents contain actor ids and flag names, no secrets. Refusal messages are constant text; nothing derived from the document is logged.
- Injection: table names come from the validated infrastructure schema; every value is a bind parameter; the document is parsed into a closed type before it is stored.
- Denial of service: bounded document size, flag, gate and list counts; one small query per `refresh_secs` per instance.
