# SEC-05 bounded native receipt revocation race — 2026-12-25

## Exact scope

Native runtime built at `66a1fd8fca3a5ae901dbaee1f34e253ab1387ce5`; reviewed main `0c3dfd233620aba511a70ff77fe3f419f25a2dde`, tree `fe393cac30426fd5617c524831b7e377b71fdbff`. The following twelve source/document Git blob pins match the tested and reviewed revisions, independently verified against the exact reviewed main tree:

```text
cdf697795b0500b92fbb2b2470a3c726f6d04c58 Cargo.lock
009c50521b6ce7b1d029883575fcb6726e0b4d29 crates/aip-service/src/lib.rs
f7b3ac14f0e298094f4564d1d5cad488f7fedacf crates/aip-auth/src/lib.rs
a4f999416fd86eb4f76fb84e8a31c05896ef3445 spikes/spike-v6-transport/src/lib.rs
03f7eddb4fb84db16e6a667ccaa184aff18f38a3 spikes/spike-v6-transport/src/server.rs
a2d9002fa1a8f91e2e1d907f605bd4335ee80d0b spikes/spike-v6-transport/tests/deployment_fence.rs
c7e58123a897308e1c6cd95ef0cbb56416343e1a product/examples/folder-notes/app.aip
fc79ec7f0807dcc9dfadf42e4c30f0f6c3f07bb4 product/test-support/postgres-guard.mjs
4cd33d2686c225a33f4bf91fb9b3102079b43d25 product/tests/fixtures/expr-apps/lib/service-process.mjs
b03347c4a7bbafd27c9397f62ee158ab5931e051 product/tools/dev-jwt.mjs
2df97bd678e0057dd3d500bd562bfaef71d13914 product/OPERATIONS.md
9cb94d9d57b4ccc9ace733135ad437d237def4f6 plan-docs/backend-capability/framework-completeness-checklist-2026-12-06.md
```

Actual local isolated UTF-8 PostgreSQL 17, signed synthetic JWTs and explicit loopback PostgreSQL URL; archived `receipt-revoke-race.mjs` driven by the native CLI (`service init`, `principal bind`, `service serve`, `principal revoke`). Three baseline commits with receipt status and same-key replay established real durable database idempotency before each run.

## Actual observations

| Completed receipt path | Fresh fixture A | Fresh fixture B |
|---|---|---|
| Concurrent principal revoke during /status receipt lookup | PASS: WIRE.UNAUTHENTICATED | PASS: WIRE.UNAUTHENTICATED |
| Concurrent principal revoke during same-key /apply completed replay | PASS: WIRE.UNAUTHENTICATED | PASS: WIRE.UNAUTHENTICATED |

An owned synthetic relation lock on `aip_idem` held the actual receipt SELECT (request, result::text). PostgreSQL pg_stat_activity reported Lock/relation and pg_blocking_pids independently identified the owned blocker. CLI principal revoke committed through another connection (enabled=false, min_iat>0); the same blocked backend and query were confirmed again before releasing the lock. Both requests denied on revalidation, instructing reauthentication without returning receipt fields. Subsequent revoked requests denied; exact business rows, durable receipts and outbox unchanged; an unrevoked independent control received its own receipt. Two fresh databases independently repeated both cases with the valid connection URL; both stopped cleanly. The proof does not depend on a timed sleep.

Raw archived harness, per-run receipt and database evidence: 12,867 bytes, SHA256 `95f89358ea7133dc92866c1a4f5a891759e56a7503e145d2ebf311e49dc9c036`.

## Limits

**Partial SEC-05 evidence only.** Existing completed-receipt revalidation is demonstrated; no equivalent atomic guarantee is established for newly executing /apply writes, generic /read, worker/adapter effects, policy or deployment changes, or revocation after the final check. No undo semantics, actual production access, security contract expansion, WBS promotion, release or runtime source changes.
