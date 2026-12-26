# JOB-12: fair claim between owners and declared priority (2026-12-26, claude)

Status: implemented on PostgreSQL and MySQL 8.4 (MariaDB 11.4 store). Founder approved the recommended minimal design of memo `job01-03-12-managed-nested-recovery-multi-instance-2026-12-26-claude.md` on 2026-12-26.

## Problem
Claim order was `next_run_at, created_at`: one principal with a deep backlog delayed every other principal's job for as long as the backlog lasted, and an operator could not say that a payment webhook outranks a nightly report.

## Chosen design
Claim order is (1) declared priority, strictly (`priority low|normal|high` on a worker-run operation; `low` 0, `normal` 1 and default, `high` 2; compile-time only on `operation job`), (2) within a level the owner with the fewest currently leased jobs first, (3) oldest first. "Currently leased" is `RUNNING`/`CANCEL_REQUESTED` with a live lease and attempt deadline, excluding workflow parents (marker lease owner). The ordering is computed in the claim statement itself (a join over the grouped lease counts), so no state is stored and no scheduler process exists. It is a scheduling preference, not a fence: two instances that claim at the same instant may pick the same owner. The row lock (`SKIP LOCKED`) and the lease epoch remain the correctness fences. The claim path passes the declared priorities from the facts (`claim_priorities`) to `Store::claim_with_priorities` / `MysqlJobStore::claim_with_priorities`.

A lower level runs only when no higher level is claimable; a job that cannot run before its deadline ends `deadline_exceeded` as before. With one worker slot there is no occupancy signal and the order is arrival order; fair share needs at least two slots.

## Alternatives
- A rank-based round robin over owners (rejected: needs per-owner cursors or a ranking window over the whole queue on every claim).
- Weighted priorities or aging (rejected: tuning surface without evidence; strict levels with fair share inside a level are explainable).
- Per-owner concurrency caps or queue routing / worker pools (rejected for this slice: operator configuration and capacity policy, a separate decision).
- Store a virtual-time per owner (rejected: write amplification on every claim and a new place for drift).

## Compatibility
Without `priority`, behaviour changes only by the fair-share tie-break between owners; single-owner deployments see arrival order. Facts add `operations[op].priority` only when declared, so existing digests are unchanged. No schema change.

## Security
Fair share reduces one principal's ability to starve another's jobs; it changes no authorization. Priority is declared in the definition by the application author, not chosen by callers, so a caller cannot promote its own job.

## Evidence
`plan-docs/backend-capability/job12-fair-claim-impl-2026-12-26-claude.md`.
