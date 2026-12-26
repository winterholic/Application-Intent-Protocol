# JOB-07: audited operator settlement of unknown external effects (2026-12-26, claude)

Status: implemented on PostgreSQL and MySQL 8.4. Founder approved the recommended design of memo `http-job-communication-package-2026-12-26-claude.md` (JOB-07) on 2026-12-26, including the optional provider status lookup.

## Problem
A mutating HTTP call whose reply was lost leaves its journal row `UNKNOWN` (or a crash-stranded `PENDING`). The runtime never resends it, and `jobs retry` refuses (`WIRE.EFFECT_UNKNOWN`), so the job could not finish without direct SQL edits to `aip_effects`. PRINCIPLES gate: 4 (verifiable, nothing silent), 7 (the operator, not the extension, decides); a resend must not become a hidden default.

## Chosen design
- `aip service jobs effects list|history|settle`, `settle --outcome applied|not-applied` or `--lookup`, always with `--operator` and (manual) `--reason`. Authority is the DB role (`migrate_database_url_env`, else `database_url_env`); `--operator` is a claim recorded in the ledger, not an identity.
- One transaction: lock the job row (must be `FAILED`), lock the effect row (state `PENDING`/`UNKNOWN` with no result), guarded `UPDATE` of the journal, `INSERT` into the append-only ledger `aip_effect_settlements` (PostgreSQL: infrastructure schema, installed by `provision` or on first use by a role that may create it; MySQL: meta schema, UPDATE/DELETE-rejecting triggers). Either both rows commit or neither.
- `applied` writes `SUCCEEDED` with the receipt the operator supplied (`{"status","body","retryAfterSeconds":null}`); the job replays it. `not-applied` writes the marker the runtime itself uses for a certain not-sent outcome (`{"code":"WIRE.DELIVERY_FAILED","retryableHttp":true}`), so the next explicit `jobs retry` resends under the same provider `Idempotency-Key`.
- Nothing is replayed automatically. Settling does not redrive; `jobs retry` is a separate operator step and still refuses while any effect is unresolved.
- Optional `status_lookup` per integration (`endpoint`, `key_param`, `applied_statuses`, `applied_json_pointer`, `applied_values`, `not_applied_statuses`): the CLI asks the provider with the exact provider idempotency key. Only a conclusive answer settles (the answer becomes the receipt and is recorded as evidence with its body digest); overlapping rules, a pending state or a failed lookup are `LOOKUP_INCONCLUSIVE` and change nothing. The lookup runs before the transaction, so no row lock is held over the network.
- Scope guard: only HTTP effects. Outbound webhook effects (stable message id, safe to resend) and data/Mongo/Redis effects are refused (`EFFECT_NOT_SETTLEABLE`). PostgreSQL proves the kind from the readable key (`http.<name>:`). MySQL stores only a SHA-256 of the effect path, so `settle` takes `--endpoint`, `--effect-name` (and `--prefix`), recomputes the hash and refuses unless it equals `--key`; nothing new is stored in the journal.
- MySQL also gets `jobs retry` (the existing `MysqlJobStore::redrive`, same refusals as PostgreSQL). `jobs list` on MySQL stays unsupported and says so.

## Alternatives
- Direct SQL by operators (status quo): no authorization, no audit, no guard against settling the wrong row. Rejected.
- Automatic resend with the provider idempotency key after a timeout: converts an uncertain effect into a possible duplicate where providers do not honour keys, and hides it. Rejected; the operator can still choose `not-applied` after checking.
- Add a kind/endpoint column to the MySQL journal: more convenient listing, but a schema change to a table every deployment already has, plus a runtime change, for a recovery path. Rejected for now; the recompute proof is equivalent for safety.
- Operator authenticated through the service's JWT: the CLI has no token path and the DB role already is the privilege boundary used by `provision` and `migrate`.

## Compatibility
Additive. A new table, new CLI subcommands, new optional integration setting `status_lookup`. No wire, DSL or fingerprint change. Existing PostgreSQL `jobs list|retry` unchanged (`retry` messages now point at `effects settle`). `SettleEffect` gained three MySQL-only options which PostgreSQL rejects explicitly.

## Security
The ledger cannot be edited or deleted (trigger). A role without ledger privileges cannot settle (tested on both engines). Receipts are bounded (1 MiB), reasons and operators are bounded and control characters refused. No payload, owner or grant is listed. The status lookup goes through the existing broker (allowlisted destinations, pinned DNS) and cannot send the original request.

## Evidence
`plan-docs/backend-capability/job07-effect-settlement-impl-2026-12-26-claude.md`.
