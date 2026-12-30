# JOB-04: durable wait and signal (2026-12-26, claude)

Status: implemented on PostgreSQL and MySQL 8.4. Founder approved the recommended design of memo `job01-03-12-managed-nested-recovery-multi-instance-2026-12-26-claude.md` on 2026-12-26; open choices decided in the implementing session.

## Problem
A job cannot wait for an external decision (approval, callback, upload finished) without holding a worker slot or polling. Applications built their own tables and cron checks, outside the product's authorization and recovery model.

## Chosen design
A workflow step `wait SIGNAL timeout D` with `payload { fields }` and a mandatory signer `allow` expression. When its dependencies settle the orchestrator opens the wait: the row becomes `WAITING` with a database-clock bound `wait_until = now + timeout` (never beyond the workflow expiry). No worker, no lease: the state is one row and survives any restart or redeploy of service instances.

**Wire.** `POST /jobs/signal {id, signal, key, payload}` (SDK `client.jobs.signal(id, name, payload, {key})`, Python `client.jobs.signal(id, name, payload, key=)`). Success: `{"ok":true,"accepted":true,"replayed":bool}`. `key` is required and follows the job key grammar; it makes a retry safe.

**Signer authorization (fail closed).** The caller is any authenticated principal, not necessarily the workflow owner. The wait step's `allow` is evaluated with `actor` = the caller and `input.*` = the workflow input merged with the typed payload fields (a payload field may not shadow an input field: `BAD_VALUE`). The check runs in the same SQL planner as operation `allow` (`plan_operation_authorization_for`, PostgreSQL and MySQL dialects). A definition without a signer `allow` is a compile error. Every refusal that happens before acceptance (denied signer, unknown id, unknown signal name, a finished workflow) answers `WIRE.NOT_FOUND`, so the endpoint is not an existence oracle. Payload shape errors are `WIRE.BAD_VALUE`; deployment mismatch is `WIRE.DEPLOYMENT_CHANGED` and is decided before authorization because the signer policy of the pinned definition is not available (the run id is an unguessable UUID; only existence is exposed).

**Acceptance.** Under the instance row lock the signal either settles the wait (step `SUCCEEDED`, output = payload, one signal row with key, payload digest and signer actor, instance woken) or reports: same key and payload `replayed:true`; same key, other payload `WIRE.IDEMPOTENCY_MISMATCH`; other key after a signal, or a closed wait `WIRE.CONFLICT`; a step that has not opened `WIRE.JOB_NOT_READY`. The bound is compared in the database clock inside the same statement, so a signal and the timeout never both win.

**Timeout and expiry.** The sweeper fails an expired wait with `WIRE.DEADLINE_EXCEEDED`; the failure policy then applies. Workflow expiry ends the instance and everything under it. Signal payloads and step outputs are cleared when the result window ends (24 h), like job payloads.

**Redeploy and restart.** The wait is pinned to the accepted contract and deployment. While a different deployment runs, the instance holds: no wait times out and no step starts, signals answer `WIRE.DEPLOYMENT_CHANGED`, and only cancel or the workflow expiry still end it. When the matching deployment runs again the next sweep continues, and a wait whose bound passed meanwhile times out then. After a plain restart nothing is kept in process memory: the continuation is the next sweep.

## Alternatives
- Signals authorized by workflow ownership only (rejected: the approver is rarely the requester; a generic "owner can signal" would be the wrong default and an implicit tenancy rule).
- A separate per-wait capability token (rejected: new secret to mint, store and rotate; the principal model already authenticates and the `allow` expression is the declared policy).
- Return `FORBIDDEN` for a denied signer (rejected: reveals that the run exists and is waiting).
- Poll-based waits in worker code (rejected: holds slots, no durable state, no authorization).
- Unbounded waits (rejected: every wait has a timeout inside the workflow expiry, at most 7 days).

## Compatibility
Additive: new route, new facts under `operations[op].workflow.steps[].{wait,payload,signal}`, SDK methods. Existing SDKs that never call `signal` behave as before. Older servers answer `WIRE.NOT_FOUND` for the route, which the SDK reports as a normal error.

## Security
Fail-closed signer policy in the declaration, one oracle-free error for every pre-acceptance refusal, payload typed and bounded (scalars only), replay safe by key, bound decided by one clock under one lock, signer actor recorded with the signal. A signal cannot start work: it only completes a wait the definition declared.

## Evidence
`plan-docs/backend-capability/job04-wait-signal-impl-2026-12-26-claude.md`.
