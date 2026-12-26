# JOB-12 fair claim and priority: implementation evidence (2026-12-26)

Design: [decision record](../decisions/JOB-12-fair-claim-priority-2026-12-26-claude.md). Product text: `product/MANAGED-EXECUTION.md` ("우선순위와 공정 claim"), `spec/definition-syntax.md` (`priority`).

Source SHAs on main: `630081db` (claim ordering on PostgreSQL and MySQL stores, store tests), `ba43e37b` (`priority` syntax and facts in all five forms), `65a44a84` (service claim path passes declared priorities, `job_claim_order.rs`), `d35b802a` (MySQL service path), `1bbf0be3` (CI).

Executed locally:
- `cargo test -p aip-execution --locked --test job_fairness` -> `4 passed` (real PostgreSQL): a deep backlog from one owner does not delay another owner, strict priority order, fair share inside a level, workflow parents not counted as leases.
- `spikes/spike-v6-transport` `--test job_claim_order` -> `2 passed` (service level, real workers): a declared high job overtakes older normal jobs, owners alternate. The blockers were lengthened to avoid a timing flake seen once under heavy host load.
- `cargo test -p aip-migrate --features mysql --locked --test mysql_jobs --test mysql_workflows -- --ignored --test-threads=1` on MySQL 8.4 after the final change -> `13 passed` and `3 passed`; on MariaDB 11.4 the same suites passed earlier.

Limits: the order is advisory under races (two instances claiming at once can pick the same owner); with one worker slot there is no occupancy signal; strict priority can delay low jobs into `deadline_exceeded`. No weighted or aging policy, no per-owner caps.

Acceptance: ledger decision; this file records implementation and executed verification only.
