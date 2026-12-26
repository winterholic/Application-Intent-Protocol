# OPS-07 follow-up, MySQL job and Redis/Mongo spans: implementation evidence (2026-12-26, fu2)

Decision memo: `plan-docs/decisions/OPS-07-mysql-job-spans-2026-12-26-claude.md`. Source commit on main: `f2725f7f`.

## Finding and what exists

The MySQL service already exported `HTTP <route>` spans; only its durable job adapter had no exporter. Now, with `otlp` configured, a MySQL job exports `JOB <operation>`, `EFFECT <kind>` per managed effect, `HTTP provider` for http effects and `STORE redis` / `STORE mongo` (CLIENT, around the driver call) with the same bounded label sets as the PostgreSQL path (`spikes/spike-v6-transport/src/job_spans.rs`, shared by both adapters). Names are the declared capability or the declared Redis pattern; never keys, filters, values, effect keys or addresses.

## Executed verification

- Live end to end, real `aip` binary + MySQL 8.4 + Redis 7.4 + MongoDB 7 + Python worker + mock collector: `cargo test -p aip-cli --features mysql --test mysql_job_native_spans -- --ignored`: `test mysql_jobs_export_bounded_redis_and_mongo_spans_only_when_otlp_is_configured ... ok`. It asserts 2 EFFECT redis, 2 EFFECT mongo, 2 STORE redis, 2 STORE mongo and one JOB span in the caller's trace, effect parent = job span, store parent = effect, exact label key sets, declared names (`spans:*`, `video_distribution`, `youtube_watching_data`), read/write modes, and that none of 12 canaries (key, value, filter, effect keys, undeclared key, enqueue key, both store URLs, MySQL host) appear in any collector request.
- Negative: an undeclared key is refused at the worker boundary (no effect/store span, job span carries `WIRE.ACCESS_NOT_DECLARED`, state FAILED); a second server started without `otlp` runs the same job and the collector sees no request.
- Negative on the wiring: making the listener skip `install_otlp` made the test fail (`the collector never received the spans ... ["HTTP jobs"]`); restored.
- Unit tests of the shared builders (3 passed): fixed label sets, `other` for minted kinds, declared-name rules, job status mapping.
- PostgreSQL regression: spike-v6 `cargo test --test otlp -- --test-threads=1`: 11 passed. MySQL live job tests (`mysql_external_writes_*`, `mysql_http_effects_*`, `mysql_job_http_and_effect_*`, `mysql_throttled_*`) each passed on their own (they cannot share one process because the schema name is set once per process).

## Linux CI

The new step `Verify MySQL job trace export of Redis and MongoDB effects` is in `Linux worker jobs` (`mysql-managed-workers`). Conclusion: see `followups2-2026-12-26-claude.md`.

## Limits

Nested MySQL job steps are not separate `JOB` spans (flat under the caller); the job span reports the attempt outcome or `UNSETTLED`; no `traceparent` is sent to providers. Practical note for local runs: agents sharing one `CARGO_TARGET_DIR` overwrite `target/debug/aip`, so the e2e test used its own target directory.
