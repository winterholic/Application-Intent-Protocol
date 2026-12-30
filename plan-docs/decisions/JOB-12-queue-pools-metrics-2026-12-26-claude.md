# JOB-12 named queues, per-queue worker pools and queue metrics

Date: 2026-12-27 (decided under the founder's approval of the res3 contracts). Builds on `JOB-12-fair-claim-priority-2026-12-26-claude.md`.

## Problem

Priority and per-owner fairness exist, but the remaining JOB-12 acceptance asked for three more things: operators could not see how deep a queue is or whether instances fight over leases (no queue-depth or lease-contention metrics), there was no way to name a queue on a job and send it to selected workers, and an instance had one global concurrency number, so a slow queue could occupy every slot a fast queue needed.

## Chosen design

1. Definition. `queue <name>` on `operation job`, one contract in all five authoring forms (fact `operations.<op>.queue`). Name grammar `[a-z][a-z0-9_]{0,31}`. `default` is refused: an operation that declares nothing is in `default`, and there is one way to say it. Job only; not on reads, streams or workflow parents (the step jobs carry their own queue). The fact is emitted only when declared, so existing definitions keep their facts and digest. The name is not part of the public declaration projection; the feature ids `operation.queue` and `jobs.queue-pools` are in the registry.
2. Routing without storage. A run's queue is derived from its operation name and the facts at claim time. No column, no migration, and queued runs follow a changed declaration. The store takes a `QueueScope` (`All`, `Only(ops)`, `Except(ops)`); a named queue is `Only` its operations, the default queue is `Except` every operation that declares a queue. The scope is applied to the candidate and to the per-owner leased counts in the same statement, so priority and fairness hold inside a queue. PostgreSQL binds a mode and a text array; MySQL builds a byte-wise `IN`/`NOT IN` list. Both stores keep `claim_with_priorities` as `claim_scoped(All)`.
3. Worker pools. Service configuration `job_pools: {"<queue>": cap}`. Without it one pool serves everything with `limits.jobs` slots (unchanged). With it the instance runs one claim loop per listed queue, each bounded by its own cap, so one queue cannot take another queue's slots. Caps 1..=32 and a sum of at most 32 (the existing per-instance bound). A pool for an unknown queue, a malformed name or an invalid cap stops the server at start. A queue no instance serves waits as `QUEUED` and shows up in the metrics.
4. Metrics (both backends, `/metrics`): `aip_job_queue_depth{queue,state}`, `aip_job_queue_oldest_ready_seconds{queue}` from a 2 second sample of the jobs table; `aip_job_claims_total{pool,outcome}` with `claimed|empty|contended|error`; `aip_job_lease_events_total{queue,event}` with `reclaimed|lost`; `aip_job_pool_running` and `aip_job_pool_capacity`; `aip_job_queue_sample_errors_total`. Contention means a claim round saw runnable work and lost every candidate to a concurrent claimant (PostgreSQL: the claim returned nothing while an unlocked existence check still sees runnable rows; MySQL: candidates were visible but every `FOR UPDATE SKIP LOCKED` missed). `reclaimed` is read from the claim itself (the taken run was `RUNNING` with a lapsed lease); `lost` is counted where a worker finds its lease gone at settlement.

## Alternatives rejected

- A stored `queue` column on runs: needs a migration of every deployment and a backfill, and a changed declaration would not apply to queued runs. Deriving from the operation is exact because an operation name maps to one declaration.
- Per-queue weights in one shared loop: harder to bound and to explain than separate caps, and does not give the isolation the pool is for.
- Allowing a pool name `all` or routing by tenant: no requirement; tenant fairness is already the owner share.
- Public exposure of the queue name: it reveals deployment topology; the feature id is enough for clients.
- A `lost` counter at each heartbeat: one counted event per lost run at settlement is what an operator can alert on without a rate that depends on the heartbeat period.

## Compatibility

Additive. No `queue`, no `job_pools`: same facts, same digest, same behaviour. A new `Lease.reclaimed` field and `Claimed` result do not change stored data. `aip_audit` and other tables are untouched. A deployment that adds `job_pools` must list every queue it wants served; unlisted queues are not served by that instance.

## Security

Queue names reaching metric labels and SQL parameters are validated names (the definition's grammar, enforced again for configuration); SQL values are always bound parameters. Labels contain no caller input, so series count is bounded by the definition and configuration. Pools restrict only what an instance claims; authorization, grants, deadline and lease fencing are untouched. A misconfigured pool fails closed at start rather than leaving work unserved silently.

## Evidence

`spikes/spike-v1-fixture/tests/job_queue.rs`, `crates/aip-execution/tests/job_fairness.rs`, `crates/aip-migrate/tests/mysql_jobs.rs`, `spikes/spike-v6-transport/tests/job_queues.rs`, `crates/aip-cli/tests/mysql_managed_jobs.rs`, unit tests in `spikes/spike-v6-transport/src/job_pools.rs`. See `plan-docs/backend-capability/res3-gaps-2026-12-27-claude.md`.
