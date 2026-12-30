# JOB-02 / JOB-03: managed workflow graph with fan-out and fan-in (2026-12-26, claude)

Status: implemented on PostgreSQL and MySQL 8.4. Founder approved the recommended design of memo `job01-03-12-managed-nested-recovery-multi-instance-2026-12-26-claude.md` (a graph of independent durable jobs) on 2026-12-26; the open choices below were decided in the implementing session.

## Problem
A managed job is one run. An application that needs "fetch N pages, then merge, then wait for approval" had to put the whole sequence in one worker invocation (`ctx.jobs.run` nests children inside the parent's attempt) or orchestrate outside the product. Nested children share the parent's deadline and fate, a crashed parent re-drives the whole chain, and nothing is visible between steps. PRINCIPLES gate: 4 (verifiable: the graph is a fact of the contract, not code), 5 (the server owns durability, the author owns business logic), 7 (official extensions keep control); it adds author-written syntax, which DD-04 requires in every authoring form.

## Chosen design
**Declaration.** An `operation job` may carry `workflow { expire 3 days; failure failFast|collect; step NAME { after a, b; operation OP; with { f: source }; each input.list as v max N; wait SIGNAL timeout D; payload { ... }; allow ... } result { out: source } }`. Sources are `input.x`, `step.field`, an `each` variable or a literal. All five forms (`.aip`, `.e.ts`, `.e.py`, `.h.ts`, `.h.py`) produce identical facts (`spikes/spike-v1-fixture/tests/workflow.rs`). Facts are additive (`operations[op].workflow`, `implementation: ""`): a definition without a workflow keeps its facts digest. Limits: 32 steps, 256 instances, `each ... max` 1..16, `expire` at most 7 days (default 1), a fan-out source is a declared `List` of at most 64 scalars.

**Persistence.** Infra tables (not app tables): `aip_workflows` (instance, pinned contract and deployment digests, state, `next_check_at`), `aip_workflow_steps` (one row per static step or fan-out item: state, child job id, copied output, error, wait bound) and `aip_workflow_signals`. PostgreSQL creates them only when the definition declares a workflow (`sqlgen`); MySQL creates them with the other meta tables and additively on re-adoption. The workflow parent is an ordinary `aip_jobs` row inserted `RUNNING` under the marker lease owner `aip-workflow`, `implementation_digest = 'workflow'`, every deadline at the workflow expiry, `attempt = max_attempts = 1`: no worker can claim it, the claim expiry sweep ends it at expiry, `/jobs/status|cancel|result` and the idempotency key work unchanged, and redrive treats it as not failed.

**Dispatch.** Each child is an independent durable job, created by the orchestrator under the reserved key `wf:<run>:<step>:<idx>` (the `wf:` prefix joins `RESERVED_KEY_PREFIXES`), with the parent's owner, actor and grant and the instance's pinned contract and deployment. A step starts only when every `after` step is settled; a fan-out step expands to its items first. At most 16 children of one workflow run at a time. Typed results reach dependents as copies of the child output in step rows (64 KiB each); a fan-out step exposes each output field as the list of successful items in index order plus `failed` and `succeeded` counts.

**Orchestrator.** The decisions are a pure function (`aip_execution::workflow::plan`, `stop_plan`) over the instance rows; the hosts only move rows (`aip_execution::workflow::Store`, `aip_migrate::mysql_workflows::MysqlWorkflowStore`). A maintenance lane `workflow` (500 ms tick, at most 16 passes) locks one due instance (`FOR UPDATE SKIP LOCKED`), applies expansions and marks, re-plans (at most 8 rounds), then cancels, dispatches, opens waits and finishes, in one transaction. A failed pass rolls back and backs the instance off by 5 s. Crash and restart recovery needs nothing else: state is in the tables and the child key makes dispatch idempotent.

**Failure policy.** `failFast`: the first failed, cancelled or unknown instance cancels running children, skips the rest and fails the workflow with that code. `collect`: failed items are dropped from fan-in lists and counted. A failed single step skips its dependents under both policies. A child that ended `FAILED`/`CANCELLED` with an unsettled effect is `UNKNOWN`: its dependents never run and the workflow ends `WIRE.EFFECT_UNKNOWN`.

**Authorization.** Before creating a child the orchestrator runs the child's own checks under the parent's grant: input contract (`validate_job`), the child's `allow` (`plan_operation_authorization_in`), trigger-only operations refused, workflow children refused (no nesting), and the grant's principal still enabled and not past its revocation floor (`check_grant`/`guard`). The parent's `allow` never substitutes for the child's. A refusal fails that instance with the refusal code and creates no job. A revoked principal ends the workflow `WIRE.UNAUTHENTICATED` and starts nothing.

**Cancel, expiry, redeploy.** Cancel marks the parent `CANCEL_REQUESTED` and wakes the lane; children are cancelled and the parent becomes `CANCELLED` only after they settle. Expiry fails the parent `deadline_exceeded` and cancels children. An instance whose pinned contract or deployment differs from the running one holds: running children settle and are recorded, nothing new starts, cancel and expiry still work, and the pass retries every 5 s.

## Alternatives
- Nested `ctx.jobs.run` DAG inside one worker run (rejected: shared deadline and fate, replays the whole chain, nothing durable between steps).
- A separate workflow engine or tables per app (rejected: second store to operate, second authorization path).
- Keep the parent claimable and let a worker drive it (rejected: a worker is a long-lived process per workflow and the lease would pin a slot while waiting).
- Per-child quota through the 100-active-job owner limit (rejected: a legal fan-out would starve itself; children are bounded by the definition and by 16 concurrent instead).
- Allow workflow steps to call workflows (rejected for this slice: unbounded depth; the plain-job restriction is checked at compile time and again at dispatch).
- Re-run a failed workflow with redrive (rejected: a redrive of the parent would repeat effects of settled children; a new key starts a new workflow).

## Compatibility
Facts, contract fingerprint and digests of definitions that do not use `priority` or `workflow` are unchanged (regression test in `workflow.rs`). New wire: none for enqueue/status/cancel/result (a workflow is a job id); `/jobs/signal` is JOB-04. New reserved key prefix `wf:` (user keys with that prefix get `WIRE.BAD_VALUE`). PostgreSQL deployments adopt the tables on the next migrate that sees a workflow in the definition; MySQL gains three meta tables. Metrics: lane label `workflow` (series 40 to 48).

## Security
Children never run with more authority than the parent principal: same owner and grant, child policy evaluated at dispatch time, trigger operations unreachable, revocation re-checked before every dispatch round. Owner isolation: steps and children are read only through the owner-scoped status/result routes; `steps()` is owner-filtered. Deterministic child keys cannot be forged by a user (reserved prefix) and a replayed orchestrator pass converges on the same child. Unknown effects stop dependents rather than guess.

## Evidence
`plan-docs/backend-capability/job02-03-workflow-impl-2026-12-26-claude.md`.
