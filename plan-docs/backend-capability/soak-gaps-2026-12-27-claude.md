# OPS-09 long soak evidence (2026-12-27)

Scope: the residual of `ledger-reconcile-2026-12-27-claude.md` for OPS-09, "no multi-hour soak" (the longest earlier tests ran 30 to 150 s). This file records evidence only and changes no ledger. Status: harness built and validated, one full 190 minute run completed with findings (both fixed or adapted), a second full run is **in flight** and has no result yet.

## What was built

- `.github/workflows/long-soak.yml`: `workflow_dispatch` only, `ubuntu-24.04`, job timeout 345 min (soak step 320 min, load at most 270 min). Inputs `mode` (`self-test` 5 minutes, or `full`), `minutes` (default 190), `backend` (`both`, `postgres`, `mysql`). Jobs `harness-tests`, `soak-postgres-17` (docker `postgres:17`) and `soak-mysql-84` (docker `mysql:8.4`) run in parallel. Both go through a toxiproxy 2.12.0 container. Metrics and summary are uploaded as artifacts `long-soak-<backend>-<mode>` and the summary is written to the job summary.
- `product/tools/long-soak/soak.mjs` (harness), `backends.mjs` (PostgreSQL and MySQL provisioning through the real `aip service init` / `adopt-external` / `principal bind`), `lib.mjs` (statistics, error classification, the end-of-run verdict).
- `product/tests/long-soak-lib.test.mjs` (14 tests, run by the `harness-tests` job): the verdict logic with negative controls; a memory leak, a descriptor leak, a per-epoch growth, an unexpected code, a failure outside every fault window, an isolation breach, a duplicated effect, a missing event, an unsettled job, a latency regression and drift, leftover workers/processes/connections, a skipped fault type, short sampling and an undrained queue each must fail exactly the matching check.
- `product/OPERATIONS.md` (OPS-09 section) describes the soak.

### Design

- Two deployments on one database server, real `aip service serve`, wire `safe`, JWT: `N` with Node workers (instance A never restarted, instance B restarted by faults) and `P` with Python workers (instance C never restarted). A deployment has one worker language because the implementation digest binds it; a job accepted by an instance of the other language ends `WIRE.IMPLEMENTATION_CHANGED` (seen in the first local trial, by design), so Node and Python are separate deployments.
- Load: reads (own rows, and a second principal that must see only its own row), keyed `/apply` writes, keyed bundles (`atomic`: create + transition), event reads, and durable jobs at 2 per second over five principals (`count`, `hold` of 3 s, `stamp` = `ctx.data.create` + `ctx.events.publish`), a burst of 30 jobs every 20 minutes. Clients retry retryable outcomes on another instance with the same key.
- Faults every 5 minutes from minute 3, in a fixed cycle: worker SIGKILL (instances A, C, B), database backend termination (PostgreSQL `pg_terminate_backend`, MySQL `KILL CONNECTION`, idle and active), toxiproxy partition (blackhole 8 s, reset 6 s, closed 5 s), instance restart of B by SIGTERM and by SIGKILL of the process group. Each fault opens a window (plus grace); only inside a window may an attempt fail with a fault code or a transport error, outside only `WIRE.CONFLICT` is tolerated (bounded).
- Per minute: RSS, fds, worker children, DB connections of the runtime role, queue depth by state, p50 and p99 per kind, error counts by code (`metrics.jsonl`). End: leaks (workers at quiesce, fds against the idle baseline, connections, processes under the work dir after SIGTERM of all instances, connections after stop), memory growth of the never-restarted instances after a 20 minute warmup (bound 64 MiB) and per epoch of the restarted one (48 MiB), unexpected codes, latency p99 bounds and first-third/last-third drift, queue depth, and a journal check against the database: one `aip_jobs` row per key, all terminal, each succeeded `stamp` job has exactly one row and exactly one event, each acknowledged bundle exactly one row, no foreign rows, no PENDING/UNKNOWN effects.

## Runs

| Run | Head | Mode | Result |
| --- | --- | --- | --- |
| 52022496405 | `15b544d2` | self-test | PostgreSQL pass; MySQL failed only because a `KILL CONNECTION` of a connection the service had already closed failed the fault (harness defect, fixed in `d603520e`) |
| 52023943244 | `d603520e` | self-test | both pass |
| 52025307956 | `d64e794c` | **full, 190 min** | both ran the whole 11400 s load and the journal check, both **failed** (below) |
| 52048331092 | `d16c4b9a` | self-test | both failed `job_events_exactly_once`: events belong to the publishing principal and the tailing reader followed one stream (harness defect, fixed in `df441144`) |
| 52048342931 | `d16c4b9a` | full | cancelled by me, same harness defect |
| 52049888310 | `df441144` | self-test | both pass (PostgreSQL 17 and MySQL 8.4) |
| **52049899940** | `df441144` | **full, 190 min** | **in flight when this was written (dispatched 2026-12-27 03:20 UTC, expected end about 06:55 UTC); no result is claimed here** |

### Full run 52025307956 (190 min, 37 faults per backend, the only completed full run)

Measured values (one hosted runner each, not a service level):

| | PostgreSQL 17 | MySQL 8.4 |
| --- | --- | --- |
| read p50 / p99 ms | 18 / 46 (122k ops) | 33 / 70 (108k) |
| write p50 / p99 ms | 22 / 55 | 55 / 100 |
| bundle p50 / p99 ms | 23 / 58 | 59 / 107 |
| enqueue p50 / p99 ms | 35 / 252 | 46 / 309 |
| job enqueue to terminal p50 / p99 ms | 669 / 3923 | 733 / 3965 |
| RSS growth after warmup, instance A (Node) | -148 KiB over 172 samples, slope -0.6 KiB/min | +844 KiB, slope 3.2 KiB/min |
| RSS growth after warmup, instance C (Python) | -24 KiB | +636 KiB |
| fd growth A / C | -6 / 0 | 0 / 0 |
| restarted instance B, growth per epoch (9 epochs) | at most 352 KiB | within the bound |
| peak runtime DB connections, peak/median queue depth | 21, 13 / 1 | 18, 19 / 1 |
| failed attempts inside fault windows | 684 of 22478 (3.0%) | 683 of 19942 (3.4%) |
| workers, processes, connections left after stop | 0, 0, 0 | 0, 0, 0 |
| stamp rows / events / bundle rows duplicated or lost | 0 / 0 / 0 (7132 stamp jobs, 39853 acknowledged bundles) | 0 / 0 / 0 (7132, 35342) |
| unexpected error codes | `WIRE.QUOTA_EXCEEDED` x7073 on enqueue | `WIRE.QUOTA_EXCEEDED` x7071 on enqueue, `WIRE.INTERNAL` x3 on reads |

Findings:

1. `WIRE.QUOTA_EXCEEDED`: the service keeps at most 10,000 retained job rows per non-service principal (`spikes/spike-v6-transport/src/durable.rs`, `total >= 10_000`); one job principal hit it after about 80 minutes. This is designed behaviour, not a leak; the harness now spreads jobs over five principals (`d16c4b9a`). It also means a single principal cannot enqueue more than 10,000 jobs per result-retention period, which is worth an operator note.
2. `WIRE.INTERNAL` (3 reads, MySQL only, all inside a database-kill or partition window): the MySQL read path answered `INTERNAL` ("세션 설정 실패", "실행 실패(mysql errno 0)") when its connection was killed, while the write path and PostgreSQL report the retryable `WIRE.DB_UNAVAILABLE`. **Fixed in product code** in `d16c4b9a`-era commit "fix(mysql): a read whose connection is killed or cut reports DB_UNAVAILABLE, not INTERNAL" (`crates/aip-migrate/src/mysql_backend.rs`, `read_error`); unit tests `cargo test -p aip-migrate --features mysql --lib read_error` printed `test result: ok. 2 passed`. No live MySQL rerun of that fix beyond the self-test 52049888310 and the in-flight full run.
3. Memory: no growth trend on either backend for 172 post-warmup samples; no fd, process or connection leak; every acknowledged job settled exactly once, with its effect and event exactly once, across 37 injected faults (including worker SIGKILL mid-job, SIGKILL of a whole instance, partitions and connection kills).

That run did not pass overall (the two findings above); it is not claimed as a passing soak.

## Residuals (exact)

- No passing full run is recorded yet. Run `52049899940` (head `df441144`, includes the MySQL read fix and the principal spread) is the candidate; read its `summary.md` artifact (`long-soak-postgres-full`, `long-soak-mysql-full`) and the job conclusions before claiming OPS-09 closed. If it fails, the failing check names are in the job summary.
- Runner variance: latency bounds (read p99 1.5 s, write 2.5 s, bundle 3 s, enqueue 3 s, settle 45 s) and the 64 MiB memory bound were set before the run and are far above the observed values; they are bounds for this harness, not an SLO.
- Not covered: cgroup memory limits on the service process (see `cgroup.yml`), multi-node network topologies beyond one toxiproxy between all instances and the database, a release (optimised) build (the soak runs the debug build CI already uses), event retention past the 1,000 per stream cap (the harness follows the stream while running), more than one MySQL instance sharing one schema was not covered for the Python deployment (single instance).
- The orchestrator still has to record the passing run id and duration in the ledgers; this file does not edit them.

## Cleanup

Local database cluster, containers (`aip-claude-soak-mysql`, `aip-claude-soak-toxi`, toxiproxy image) and scratch files were removed; nothing long-running was started locally, the long runs were GitHub Actions only.
