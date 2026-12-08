# Operations and compatibility review (OPS-01..06) — 2026-12-08

Partial implementation and source review. No policy downgrade, deployment activation or release approval.

## OPS-01 — coexisting contract versions

The production transport uses the exact generated fingerprint and deployment fence. A PoC compatibility report is not authorization to accept an old fingerprint. Python discovery without a pinned contract can adopt the current server fingerprint, but must not retarget unsettled writes; the SDK now refuses a changed fingerprint while such writes remain.

Options:
1. Coordinated binding regeneration and deployment, with old clients failing closed. Current baseline, simplest operationally.
2. Explicit version routing with separate immutable bindings and server validation; a compatibility manifest lists operations, fields, policy and storage dependencies for each version. Both versions must authorize against the current applicable policy. Never let an old version restore revoked access.
3. Blind fingerprint aliases based on a shape diff: reject. The same result shape says nothing about changed permissions, defaults, idempotency and deployment state.

Prefer explicit routing only if rolling adoption requires it. Require old/new SDK and server pairs, policy tightening, removed exposure, pending writes across migration, and rejection of unknown fingerprints.

## OPS-02 — syntax, IR, ABI

The existing `aip diff` compatibility comparer analyzes described PoC queries, commands, subscriptions, types and policies. It now reports object/list result cardinality changes even when the row descriptor is identical. It is not a complete product wire, worker ABI or normalized facts compatibility proof. Keep historical fixtures, deterministic normalized facts and generated bindings as separate checks; compare semantic equivalent inputs and deliberate breaking examples. A compatibility warning cannot automatically permit a different fingerprint.

## OPS-03 — online migrations

Current PostgreSQL apply derives an approved plan under a transaction, lock timeout and advisory lock; it locks managed tables in ACCESS EXCLUSIVE mode and revalidates the plan. This is atomic, not online. Do not weaken locks without a new concurrency proof.

Compare a bounded maintenance-window migration with expand/backfill/contract (add compatible columns, dual-compatible writes, stable chunk checkpoint, validated constraints, final contract). The second requires persistent progress, explicit old/new write semantics, conflict/restart handling, backfill budgets and a final fence. Avoid holding database locks across remote effects. Test real concurrent writes, interruption, resume, no data loss and lock time. No online implementation in this batch.

## OPS-04 — rollback and recovery

Current journal/facts/structure fingerprints and acknowledged plan distinguish confirmed apply, replay and unknown commit; an unknown outcome calls for marker/journal inspection, not a blind new mutation. Reverse migration is not equivalent to restoring deleted values. Compare reviewed inverse plans for provably reversible operations with snapshot/PITR restoration for destructive or external-effect changes. Record backup scope, recovery-point and recovery-time objectives, verify isolated restore, and retain external-provider reconciliation. No automatic rollback, backup or production drill performed.

## OPS-05 — existing database adoption

PostgreSQL external adoption uses security-invoker views, source catalog digest, mapping and infrastructure schema; no business DDL. Added total deadline wrappers (12s planning, 25s applying) matching managed migration, with uncertain-commit classification for the apply timeout. Source tables are locked once in physical-name order. These changes do not prove live DDL or concurrent source writes safe for all mappings. MySQL adopted schemas use their own engine and fence. Require actual source row preservation, shared PK/UUID, mapping collisions, catalog drift, existing privileges, and commit-recovery tests. Do not apply any DDL without a reviewed plan.

## OPS-06 — SDK parity

The TS product binding supplies typed read/write validation and fixed fingerprints; Python supports read/apply/bundle/compose/operations/jobs/files/events and discovered operation output validation. Python now bounds real urllib response bodies to 32 MiB, checks JSON content types and rejects malformed fingerprint strings; injected transport remains responsible for its own byte limits. Both SDKs preserve unsettled keys. File return shapes differ intentionally (TS metadata+bytes, Python bytes). TS has typed query SSE and event helpers; Python SSE/WebSocket, RAG and infrastructure API parity are not established by these changes. Verify against the same generated contract, error codes, responses, cancellation and pending recovery. No thread-safety promise for the Python SDK.

## Existing CI evidence

At 2c0aace5, 13/16 workflows passed, including Object storage, Database contracts and SDK semantic end-to-end. Dependencies, Verify and release gate failed. Verify job 147238366786 reported seven unwrap-used lints in the JWKS regression; these are replaced with explicit fixture expectations without changing assertions. Its isolated worker timeout probe also reported missing leader ownership observation (unavailable /proc sample); no weakening of that assertion. At 22754fc3, Concurrency contracts passed and 15 workflows were cancelled, so it is not a successful baseline. New tests need a completed head run.

No item promoted to DONE.
