# Follow-ups 2 (2026-12-26, agent fu2): HTTP-11, RT-12, OPS-07 on the MySQL path

Founder-approved designs of `followups-2026-12-26-claude.md` implemented as new public contracts. This file indexes the evidence; each item has its own file and decision memo.

| Item | Decision memo | Evidence | Source SHAs on main |
| --- | --- | --- | --- |
| HTTP-11 per-endpoint outbound rate limit | `plan-docs/decisions/HTTP-11-outbound-rate-limit-2026-12-26-claude.md` | `http11-outbound-rate-limit-impl-2026-12-26-claude.md` | `8eeebe5a`, `e626c30f` |
| RT-12 Redis TLS | `plan-docs/decisions/RT-12-redis-tls-2026-12-26-claude.md` | `rt12-redis-tls-impl-2026-12-26-claude.md` | `9c14eb9e`, `8b5d3db6` |
| MySQL job, effect and Redis/Mongo store spans | `plan-docs/decisions/OPS-07-mysql-job-spans-2026-12-26-claude.md` | `ops07-mysql-job-spans-impl-2026-12-26-claude.md` | `f2725f7f` |

## Linux CI (manual dispatch on main)

| Run | Workflow | SHA | Conclusion | What it covers |
| --- | --- | --- | --- | --- |
| `51936650681` | Database contracts | `e626c30f` | success | HTTP-11 MySQL limiter tests (`mysql_egress`, throttled job effects) |
| `51937365107` | Native store hardening | `8b5d3db6` | success | RT-12: `redis_tls` (TLS-only Redis, throwaway CA) and the service adapter tests |
| `51939461579` | Linux worker jobs | `f2725f7f` | job `mysql-managed-workers` success (includes the new OPS-07 end-to-end step: `mysql_jobs_export_bounded_redis_and_mongo_spans_only_when_otlp_is_configured ... ok`); job `worker-jobs` failure | In `worker-jobs` the durable-jobs step passed (`egress_limit` 5 passed, `otlp` included). The single failing step is `Run workflow signal SDK tests with Node and Python` (`AssertionError: Python codegen verification requires mypy or uv`), the SDK tests of another change set, not touched by these items. |
| `51936648226` | Linux worker jobs | `e626c30f` | cancelled (not a result; superseded by the run above) | |

Note: a push of `9c14eb9e` made GitHub reject `native-store-hardening.yml` (run `51937301214`, no jobs) because `runner.temp` is not valid in job `env`; fixed in `8b5d3db6`.

## Not achievable or deliberately left open

- Nested MySQL job steps are not separate `JOB` spans (flat under the caller); no `traceparent` to providers.
- Redis mutual TLS, Sentinel/Cluster TLS and Mongo TLS options are not part of RT-12.
- The HTTP-11 limit is a fixed window per scope, shared across instances through the database; webhook senders are not limited.
- Clippy `-D warnings` is red on main in files outside these items (`aip-execution` `model_usage.rs`, `stream_effects.rs`, `workflow.rs`; `spike-v6-transport` `privacy.rs`, `durable/workflows.rs`); the files touched here add no warning.
