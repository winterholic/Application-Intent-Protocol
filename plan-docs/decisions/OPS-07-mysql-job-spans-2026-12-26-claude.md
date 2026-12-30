# OPS-07 follow-up: job, effect and native-store spans on the MySQL path (decision, 2026-12-26)

Status: decided and implemented by the follow-up agent `fu2` under the founder's approval of the recommended designs of the 2026-12-26 memos.

## Finding

The earlier memo said the MySQL feature path has no OTLP export at all. That is only half true. `otlp` is accepted by the MySQL service and the shared listener starts the exporter, so the `HTTP <route>` request spans were already exported. What was missing was the durable job side: the MySQL job adapter (`mysql_jobs.rs`) is built before the listener, so it never held the exporter, and it had no span code. Nothing architectural prevents job, effect and native-store spans there.

## Decision

1. One owner of the span shapes. `spikes/spike-v6-transport/src/job_spans.rs` holds `effect_span_data`, `provider_span_data`, `job_span_data`, `store_span_data` and `declared_effect_name`. The PostgreSQL job path (`durable.rs`) now builds its spans through the same functions, so the two adapters cannot drift. The PostgreSQL output is unchanged except that the fixed effect kind list gained `mongo` and `redis` (a PostgreSQL worker asking for either is refused before this point, so no new PostgreSQL span exists).
2. The exporter reaches the adapter through a new default method `RelationalJobs::install_otlp`, called by the listener right after it starts the exporter. The MySQL adapter keeps it in a `OnceLock`. No exporter means no span code runs beyond one `Option` check, and a job never behaves differently because of tracing.
3. MySQL jobs export `JOB <operation>`, `EFFECT <kind>` per managed effect (children of the job span, which now has its own span id like the PostgreSQL run span), `HTTP provider` for http effects, and `STORE redis` / `STORE mongo` (CLIENT children of their effect) around the driver call only.
4. Bounded labels. Kinds come from a fixed list (anything else is `other`, the store word is one of two). A capability name is attached only when the definition declared it: the exact grant, or for Redis the declared prefix pattern that covered the key (never the key). Keys, filters, documents, command arguments, effect keys, addresses and driver error text never reach a span. Failure is the stable AIP code.
5. A call refused at the worker boundary (undeclared key) never reaches the host, so it has no effect or store span; the job span carries the code. Documented, not worked around, because naming the refused call would put worker-controlled text in a label.

## Not done

- Nested job steps on the MySQL path do not yet open their own `JOB` span with a parent link; their effects hang under the calling job's span. The PostgreSQL path has this tree.
- The job span reports the attempt's outcome (or `UNSETTLED` plus the settlement code), not a decided queue state such as `CANCELLED`.
- `traceparent` propagation to providers is still not sent (decision elsewhere).

## Verification

`mysql_job_native_spans` (live MySQL 8.4, Redis, MongoDB, Python worker, mock collector, real `aip` binary) positive and negative; PostgreSQL `otlp` suite unchanged; unit tests of the shared builders. Evidence file: `plan-docs/backend-capability/followups2-2026-12-26-claude.md`.
