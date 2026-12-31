# Existing default-only internal create: test-first MySQL parity checkpoint (2026-12-31)

Status: **NOT_RUN** native. This branch is not a merge candidate. No product adapter, grammar, SDK contract, or checklist state changed.

Base d5dd3ae5b91dbed90b5aaa667ac0ee4f0b8fbfb5. Existing PostgreSQL writer supports a zero-column create effect and one row per changed parent. Source review of MySQL writer found an unconditional INSERT ... SELECT column-list construction that may not represent empty numeric-ID effect values. This is a source-level suspected parity gap; not a measured native baseline failure. The Rust HTTP test exercises both ID wires, omitted database defaults and nullable fields, generated IDs, repeat and idempotency, rollback, and existing direct numeric input composition. Test source preserved; not compiled or executed.

Environment: official MySQL Community 8.4.13.1 packages obtained from signed Oracle trixie release; key fingerprint BCA43417C3B485DD128EC6D4B7B3B788A8D3785C; package index SHA256 1a73acb1fb13e1f722ddf35338585013125caf407404d7c653d3c3e783babfe6. Signed package digests verified. Extracted server/client version 8.4.13 and successful fresh disposable InnoDB initialization. Normal server startup, local loopback only, fails with `MY-010269 Can't start server: UNIX Socket : Operation not permitted`. Actual binary help supports socket path, not socket-disable/TCP-only flag. No sandbox workaround, no SQL/native test results. Resume on a supported MySQL startup environment; compile and reproduce baseline before runtime correction, then run complete native both-wire SQL/HTTP/generated SDK regression and independent review.

## Separate decision boundary

Bounded Text transition input is BLOCKED_DECISION: existing published transition input grammar accepts Int/Decimal only. Prototype 7072a5201d0f7a0857e08d8b380694e2d29e925a is an exploratory additive public-language proposal, not an approved candidate. No silent widening or generic native acceptance claim. Existing staged field workaround remains UX debt. Resume only after explicit product contract decision.
