# DATA-21 composite uniqueness and natural-key upsert: decision record (2026-12-26)

Status: decided by delegation of the founder, implemented in the same change set.

## Question 1: does the existing create/transition/idempotency path already cover it?

No. Evidence (2026-12-08 data-security review, re-checked against current main):

- `unique a, b` is declared, ordered and enforced by the database (managed DDL, and for MySQL adoption a matching full
  unique index is required). A plain `create` of an existing key fails with `WIRE.ALREADY_EXISTS`; it never updates.
- A transition needs a row id. A caller who only knows the natural key must first read, then write: two requests can both
  read "absent", one create wins, the other fails. Retrying the read is a client protocol, not a server guarantee.
- The idempotency key makes one request replay safely. It does not arbitrate two different requests for the same natural key.
- The PostgreSQL engine pieces existed only internally (`spike-v3-write/src/conflict.rs`, `handle_internal_upsert`, journal
  namespace `internal-upsert:`), with no definition syntax, no wire request, no SDK and nothing for MySQL.

## Chosen design

Definition (identical in `.aip`, `.e.ts`, `.e.py`, `.h.ts`, `.h.py`):

    resource Counter {
      unique owner, code
      expose create { allow owner = actor; fields owner, code, hits }
      transition bump { from true; allow owner = actor; to hits = hits + 1 }
      expose apply bump { target id; bulk maxRows 1 }
      expose upsert { key owner, code; onConflict bump }
    }

Compiler rules (reuse existing DEF codes, no new ones): `expose create` is required (insert path policy); `key` equals a
declared `unique` in the same order; key fields are non-null `Text`, `Int` or references, not encrypted, not hidden by a
field read policy, and listed in `expose create fields`; the resource has an unhidden `id`, no encrypted fields; the
`onConflict` transition exists, is publicly exposed with `target id`, is not `internal`, has no `delete`, no effects and
does not write a key field. Facts: `resources.R.exposeUpsert = {key, onConflict}`, absent when undeclared (digests of
existing definitions are unchanged, regression test).

Wire: `/apply` with `{"upsert":"R","values":{candidate},"update":{values?,expect?,input?}}`. Resource, key and transition
are read from the definition. A request that names `key`, `onConflict`, `target` or anything else is `WIRE.UNKNOWN_KEY`;
a resource without `expose upsert` is `WIRE.NOT_EXPOSED`. Response:
`{"ok":true,"outcome":"created","id","created","tags"}` or
`{"ok":true,"outcome":"updated","id","changed","unchanged","tags"}`. Same idempotency journal, deadline, bounded retries and
commit classification as other writes; `/status` works with the same key and request. The request kind always runs
SERIALIZABLE.

Semantics:
- Insert path: `expose create allow` is evaluated on the candidate row. PostgreSQL does this inside the arbitrating
  `INSERT .. ON CONFLICT (key) DO NOTHING` statement (candidate CTE); MySQL evaluates the same `allow` over the candidate
  row before the INSERT and refuses when `allow` reads a field the request omits (a database default cannot be decided yet).
- Conflict: only a row the caller can read (row read policy) is a conflict target. It is locked (`FOR UPDATE`) and the
  declared transition is applied with the transition's own `from`/`allow`/`expect`/input rules. A conflicting row the caller
  cannot read, and a conflict on a different unique constraint, are `WIRE.ALREADY_EXISTS`, exactly as for create: nothing is
  returned, nothing is changed.
- Concurrency: the unique index arbitrates. Of N simultaneous requests for an absent key exactly one reports `created`;
  the rest resolve to the same row and report `updated`. Under heavy contention a request may run out of its bounded server
  retries and answer `WIRE.CONFLICT` (retry: later); the SDK retries with the same key, which is safe.
- Rollback: any refusal after the INSERT or during the update rolls back the whole transaction including the journal claim.

Adapters: PostgreSQL managed, unencrypted storage; MySQL 8 adopted schemas only (that is the only create/write path the
MySQL adapter has). Others answer `WIRE.ADAPTER_UNSUPPORTED`.

SDK: TS `client.upsert({upsert, values, update})` typed from the create contract plus the conflict transition's input,
`upsert: { onConflict }` member in `CreateContract` only for declaring resources (contract fingerprint changes only for them);
Python `Client.upsert` and generated `upsert_<resource>`. Both validate the receipt shape before settling a pending key.

## Alternatives rejected

- Caller-supplied `ON CONFLICT` target or update expression: lets a caller pick the arbiter and write arbitrary columns.
- Treating any unique violation as "update the existing row": a conflict on another unique constraint or on a hidden row
  would update or reveal rows the caller must not touch.
- Insert-or-update by reading first: not atomic.
- Reusing `create` with an `onConflict` field: create is a bundle operation; mixing it with other operations would let one
  request update rows after a conflict inside a larger atomic group without a defined result shape.

## Compatibility and security

Additive syntax, request kind and response; existing facts, digests and fingerprints are unchanged for definitions without
`expose upsert`. Authorization of both paths is explicit and fail closed. The only information a caller gets about rows
they cannot read is the existing `ALREADY_EXISTS`. Encrypted/external storage and unknown adapters refuse. Worker/extension
grants cannot name an upsert.
