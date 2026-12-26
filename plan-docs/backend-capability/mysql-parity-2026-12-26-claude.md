# MySQL parity for today's PostgreSQL-only audit and job regressions (2026-12-26, claude)

Scope: product/SUPPORT.md keeps MySQL/MariaDB outside the 1.0 support range. The MySQL 8.4 feature path (adopted business DB, `aip-migrate` `mysql_write.rs`, `aip-service` `mysql_jobs.rs`) is a source path with live tests in `database-contracts.yml`; MariaDB has catalog/fence and job/auth store tests only and refuses business reads and writes, so no MariaDB write coverage was added. No ledger, status count or support classification is changed here. No new DSL, wire, auth model or schema migration.

## Gap 1: create audit on MySQL (SEC-11), closed
- Code `0b499094` (`crates/aip-migrate/src/mysql_write.rs`): `create_row` ends with `audit_created`. The audit row is `transition = "$create"` (`spike_v3_write::AUDIT_CREATE_TRANSITION`), `before` JSON null, `after` the stored row read back through the same snapshot the update audit uses (so database defaults and normalized values appear). It is written after the INSERT and after the stored-row `allow` check, in the same transaction, so a refused create, a bundle that rolls back later, a job effect rolled back to its savepoint, and an extension session that is dropped leave neither the row nor an audit row. Encrypted cells are never read into the audit row: only a `$encrypted` marker (`keyVersion` is `null`; MySQL has no sealed-key format to parse). Every create path (apply bundle, compose, `ctx.data.create` of an extension, job `ctx.data.create`) goes through `create_row`, so all are covered.
- Not applicable on MySQL: an internal upsert insert (no MySQL upsert path exists; `UpsertSpec` is used only by the PostgreSQL transport). Creates by a transition's declared `create` effect are not audited, as on PostgreSQL (OPERATIONS.md states this); MySQL `update`/`delete` effects keep their existing `<transition>:update|delete` audit rows. A create on a resource without an `id` column is not audited (not creatable on the MySQL path either: it needs a single-column primary key).
- Regression `mysql_created_rows_are_audited_and_refused_or_rolled_back_creates_are_not` (`crates/aip-service/tests/mysql_write_http.rs`, mirrors `spike-v3-write` `audit_create`): direct create with its key, denied create, foreign-owner create, a bundle whose second create is refused, idempotent replay, composed create, `ctx.data.create` committed (`via = extension`, key of the /apply) and a poisoned/dropped extension session. Expected: exactly three audit rows and no row for any refused case. Mutation check: with the `audit_created` call disabled the test fails (`one audit row per row actually created: []`).
- `product/OPERATIONS.md` documents the MySQL behaviour instead of "not audited yet".

## Gap 2: other PostgreSQL-only regressions reviewed
| Evidence | MySQL relevance | Result |
|---|---|---|
| EXEC-06 declared `check` identical for direct apply and job ctx apply (`a3562285`) | MySQL job `ctx.data.apply` runs `apply_job_effect_in`, which runs checks | Added `mysql_job_ctx_writes_obey_declared_checks_and_audit_created_rows` (`f7572056`): the job path is refused with the direct path's code, writes nothing, a legal value commits through both. Library level (the fenced job transaction and savepoint as `MysqlJobs` runs it), no worker subprocess. |
| SEC-11 job `ctx.data.create` audit | MANAGED-EXECUTION.md lists job create for PostgreSQL and MySQL | Same test: `via = job`, key `<run>:<effect>`, `$create`, nothing for a refused create. |
| SEC-10 Debug redaction of tokens and leases | `mysql_auth_sessions::Issued` is the MySQL type | Already covered by the author's `-p aip-migrate --features mysql --lib debug_redaction`; nothing to add. |
| SEC-11 extension audit rows carry the /apply key | MySQL already passed the key | Covered in the MySQL create test above (`k-ext`). |
| JOB-01/03/12 nested recovery and two-instance sharing | MySQL job host has the same nested journal logic (`nested_retry_marker`, shared `relational_jobs`) | Not added. Existing real-MySQL tests already seed terminal nested outcomes (replay without a worker, key/digest mismatch, FAILED replay), and `aip-migrate` `mysql_jobs` covers expired-lease reclaim and concurrent claims on MySQL and MariaDB. The PostgreSQL tests of today need real worker subprocesses (fresh launch failure, PENDING resume with a running child, COMMIT ACK loss with a fault proxy, fan-out), and the harness (`spikes/spike-v6-transport/tests/nested_support`) is PostgreSQL-specific. A MySQL equivalent needs a MySQL job harness with Node/Python workers behind `aip service serve`; that is a separate package, not done here. |
| EXEC-03 ctx.data read paging/aggregate, named rule over five paths, host-fatal codes | MySQL job host shares the converters; the planner and sqlgen differ per dialect | Not added: same MySQL harness gap (needs a job with a worker). MySQL reads/aggregates/policies are covered separately by `mysql_read_http`. |
| OPS-07 `JOB`/`EFFECT`/`HTTP provider` spans | MySQL job path exports no spans at all (spans are built only in `spike-v6-transport` `durable.rs`) | Not a regression to mirror but an absent feature; implementing it would be new support. Documented the limit in OPERATIONS.md and INFRASTRUCTURE.md (`a1ef535d`). |
| RT-12 Redis/Mongo faults, HTTP-11, JOB-07 provider fault modes | Capabilities and `Broker` are adapter independent; MySQL job host journals through the same classification | No MySQL-specific code to test beyond the existing `mysql_http_effects_are_journaled_and_an_unknown_outcome_is_never_repeated` and Redis/Mongo journal tests. |

## Verification
Local macOS, Docker `mysql:8.4` (container `aip-claude-mysql-84`, loopback random port, tmpfs data dir, removed), own PostgreSQL 17 only for the build-time env requirement:
```
cargo test -p aip-service --features mysql --test mysql_read_http --test mysql_write_http -- --include-ignored --test-threads=1
test result: ok. 22 passed; 0 failed; 0 ignored ... finished in 7.82s     (baseline before the change: 20 passed)
cargo test -p aip-cli --features mysql --test mysql_adoption_flow -- --ignored --test-threads=1
test result: ok. 3 passed; 0 failed
cargo clippy -p aip-migrate -p aip-service --features aip-migrate/mysql,aip-service/mysql --tests   -> no warnings
```
Linux, GitHub Actions `database-contracts.yml` (workflow_dispatch on main), run `51930578171`, head `a1ef535d8d4c7979964a9fbc2cac98501846fded` (contains `0b499094`, `f7572056`): conclusion success, jobs `mysql-and-mariadb-fences` and `postgres-runtime-role` success. In the step "Verify MySQL policy reads, scalar types and atomic writes over HTTP" (mysql:8.4 service): `test mysql_created_rows_are_audited_and_refused_or_rolled_back_creates_are_not ... ok`, `test mysql_job_ctx_writes_obey_declared_checks_and_audit_created_rows ... ok`, `test result: ok. 22 passed`.

## Remaining
- MySQL nested-job recovery, two-instance sharing and ctx.data capability matrix with real workers (harness above).
- Encrypted-field audit marker on MySQL has no live test: no MySQL deployment path with encrypted fields was found, so the branch is source only.
- `keyVersion` is null for MySQL encrypted markers until a MySQL sealing format exists.
