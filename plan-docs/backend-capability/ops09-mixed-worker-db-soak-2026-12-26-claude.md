# OPS-09 bounded mixed managed-worker and database soak (2026-12-26, claude)

Scope: in-process `aip` transport server (the same code the `aip service` path runs) over PostgreSQL 17 with a Node worker. A repeatable harness, not a service-level claim. No WBS or DONE change.

## Harness
`spikes/spike-v6-transport/tests/ops09_mixed_soak.rs`, `#[ignore]` (manual): `AIP_SOAK_SECONDS` (default 60, hard cap 300), `AIP_SOAK_LANES` (default 4, cap 8). Each lane loops durable jobs (`count`: pure worker job; every fifth `report`: nested job step plus managed file put and event publish, then file get/delete and event read) and waits for SUCCEEDED, so a sample is the end-to-end enqueue-to-result latency including status polling. At 40 percent of the run every idle backend of the test database is terminated once (`pg_terminate_backend`). It prints one `OPS09_SOAK` JSON line and asserts only structure: progress, no failure before the fault window (opens 1 s early because a request holding a connection when the fault lands fails with the retryable `WIRE.DB_UNAVAILABLE`), no failure after a 5 s recovery window, failures during the fault at most 5 percent, no worker child process, no unsettled job, connections at most 40, RSS below 4x start plus 200 MB.

Finding while building it: the managed file store caps a principal at 100 files; the first harness version failed every `report` after 100 cycles with the quota error. That is the quota working, and the harness now deletes the job's output after reading it.

## Measured runs (loopback, shared developer Mac, 4 lanes; numbers are one machine's, no SLA)
Run on this machine's own PostgreSQL 17 (port 55615), final harness, 150 s:
- completed 1206, failed 0, throughput 8.0 jobs/s, 5 idle backends terminated once.
- `count` p50/p95/p99 ms: before 383.6/607.1/696.2, fault window 376.6/544.8/614.4, after 462.7/770.7/877.8.
- `report` p50/p95/p99 ms: before 671.6/915.7/975.0, fault window 616.6/1226.5/1226.5 (11 samples), after 678.4/1049.6/1435.5.
- RSS of the test process (server and harness) KiB: start 18176, mid 23376, end 23056. Worker children after quiesce 0, unsettled jobs 0, database connections left 7.
Earlier runs of the previous harness revision on the same cluster: 180 s completed 1785 and 240 s completed 2115, each with exactly one failed request, a `count` that held a connection when the fault landed (`WIRE.DB_UNAVAILABLE`, `retry:"later"`) and was classified as "before" because the old window opened at the fault instant; every request after it succeeded. Runs of an earlier revision (30 s, 200 s and 240 s) were executed against another agent's PostgreSQL cluster because a shared scratch env file was overwritten; their numbers are not used here (see the report note about terminated backends in that cluster).

## Not covered
Not the native `aip service serve` binary with JWT/JWKS, no memory-profiler heap or leak proof (RSS sampling only), no pool-size sweep, no worker crash injection in this harness, no sustained overload past the default limiter, no multi-instance run, no cgroup limits. OPS-09 stays IN_PROGRESS.
