# Durable workflow contract review — 2026-12-08

Status: internal planning candidate, not a public product contract. The existing job and journal remain authoritative. See [checklist](framework-completeness-checklist-2026-12-06.md).

## Existing implementation and gaps

The [durable host](../../spikes/spike-v6-transport/src/durable.rs) executes nested calls with one lease, stable effect keys, input digest verification, maximum depth 8 and shared 64-call budget, and reauthorizes each nested call. It is not a durable multi-job DAG; holding a worker during multi-day approval is not acceptable. The [job store](../../crates/aip-execution/src/jobs.rs) already provides lease fencing, retry, cancel, result TTL and redrive. The [internal graph planner](../../crates/aip-execution/src/workflow_plan.rs) now validates acyclic graphs and calculates deterministic ready/blocked steps from a complete snapshot. It does not claim, persist, invoke or authorize anything. The internal snapshot inspection additionally distinguishes ready, capacity-deferred, ordinary dependency waits, transitive unknown waits, blocked descendants, running and unknown nodes. Graph quiescence means only that no unresolved or eligible node remains in the supplied snapshot; it is not a durable completion receipt, claim fence, or permission to retry/compensate. Unknown outcomes remain unresolved even if a different branch fails.

## JOB-02/03 — dependency graphs and fan-out

| Alternative | Benefit | Limitation |
|---|---|---|
| A: existing nested job calls or app resource + separate jobs | No public contract or schema change; effects use existing journal | App coordinates the join; nested calls are not independent durable jobs |
| B: opt-in server-owned static graph, separate workflow-instance/step storage, normal child jobs | Resumable steps, bounded concurrency, stable keys, typed join | New deployment/migration/fingerprint and cancellation contracts; transactionally fenced admission needed |
| C: arbitrary dynamic graph from worker/request | Highly flexible | Unbounded expansion, ambiguous authority, unstable retry identity; reject as default |

Recommend A where sufficient; evaluate B for order fulfillment (reserve inventory and validate delivery, then capture only if both succeed) and report export (independent bounded partitions, deterministic merge). Graph planner candidate limits 64 nodes, 256 edges, 16 running steps; these are internal evaluation bounds, not promised public quotas. It accepts only known dependencies, rejects cycles and duplicate nodes, treats unknown outcome as unresolved, and never starts a dependent until every predecessor is confirmed successful. Independent work may proceed on another branch. Output binding, cancellation of running siblings and policy for partial success are not implemented.

Required persistence design: store immutable definition version, actor/principal and deployment digests; step claim and enqueue in one DB transaction under workflow-row or equivalent CAS fence, use workflow/step/attempt identity with stable replay key, recheck authorization before every dispatch and effect, reject stale completion epochs, and preserve original result TTL. A workflow cannot gain access by a child declaring broader grants. Unknown effect is not a compensation or retry authorization. Validate same graph with two coordinators, crash between claim/enqueue, failed and cancelled branches, stale worker settlement, changed input, result type mismatch, and deployment/identity revocation. No schema or wire change approved here.

## JOB-04/05 — long waits and approvals

A: app-owned approval resource, authorized state transitions, scheduled expiration and event-driven jobs. Existing product primitives can implement multi-day waiting without a held worker. B: opt-in durable workflow wait/signal with an explicit persisted wait state, signal idempotency, expiry and authorization contract. C: sleeping extension process — reject; ties up execution slots and breaks restart/deployment.

Use purchase approval (manager approval and finance approval, timeout and refusal) and account onboarding (verified invitation and expiration). Recommend A until the repeated coordination cost justifies B. For B, no lease while waiting; signal must bind workflow instance, step, expected version, actor and decision; validate quorum distinctness, reject duplicated/unauthorized/stale signal, audit committed state, race cancellation with deadline, test multi-day restart. No new approval grant or job state added.

## JOB-06 — Saga

A: explicit app transition/compensating job using stable effect keys. B: declared compensation per confirmed completed step with durable compensation status and reverse dependency ordering. C: generic rollback of external effects — impossible without provider semantics.

Cases: payment capture succeeds but fulfillment fails; stock reservation succeeds but payment is declined. Unknown capture outcome requires provider reconciliation before refund; compensation may fail or be irreversible, must be separately journaled and retried only when safe. Never mark original effects undone based on an attempted compensation. Recommend A now; B requires evidence from two concrete apps and an explicit owner decision on irreversible failure, authorization, retry, and cancellation. No automatic compensation implemented.

## EXEC linkage

EXEC-04/05: keep atomic bundle/compose separate from long-lived workflows. Atomic relational transactions must not wait on remote jobs or people. Typed result references for persisted graphs require schema validation and authorization at dispatch, not only graph shape. EXEC-06/07: reuse state transitions and predicates; do not expose arbitrary transaction controls. EXEC-09: versioned extension bundle and immutable deployment identity are prerequisites for a reusable module but not a new module registry.

Acceptance: planner unit tests, then database race/fault tests, then cross-language SDK and real product cases. No public workflow API, persistence migration, provider action or release performed in this batch.

### Existing-primitives restart scenario (2026-12-22)

The PostgreSQL `tests/outbox.rs` order fixture now stops both coordinators while a service-principal-disabled topic remains pending, restores the principal while no server is running, restarts both, and checks the resumed transition settles once while the previously completed transition retains the same dispatch run ID. Both Node and Python variants are covered by the regression source. This exercises the existing event-driven continuation mechanism without a waiting worker; it is not proof of a multi-day approval/quorum/signal contract or automated saga. Rust/database execution remains outstanding.

### Internal batch and cancellation preconditions (2026-12-23)

The planner now checks a proposed nonempty, duplicate-free batch against the ready subset of a fresh complete snapshot; a previously ready step that became running, unknown or capacity-deferred is refused. A cancellation preview separates all pending steps, running steps and unknown outcomes; already terminal steps are omitted and the snapshot is unchanged. This is deliberately a read-only candidate: it does not reserve capacity, cancel workers, authorize reconciliation, advance a revision, or persist a workflow. Actual dispatch requires a transactional claim against the same revision and current authorization. A cancellation request must not mark an unknown effect or an unobserved worker stop as settled. No new workflow state, public DSL, schema or wire contract is approved by these helpers.

Existing PostgreSQL/MySQL schedule supervisors now preserve the first failed submission as a failed local sweep observation while continuing the remaining routes. A later successful route cannot hide the earlier failure. This is operational telemetry, not a job delivery or commit receipt; slot identity, grace, coalescing and retry policy are unchanged. The MySQL live fixture source asserts disabled-principal rejection before re-enable and bounds the replay convergence check. Compilation and live integration execution remain outstanding.
