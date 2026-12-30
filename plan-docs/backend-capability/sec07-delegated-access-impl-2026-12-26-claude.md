# SEC-07 delegated access: implementation evidence (2026-12-26)

Design: [decision record](../decisions/SEC-07-delegated-access-2026-12-26-claude.md). Source SHA: `3114aa0f`; MySQL refusal assertion in `cc03553c`.

Layers changed: `spike-v3-write` (`delegation.rs`, audit columns `subject_id`/`delegation_id`, gate in apply/create, recheck before commit), `spike-v4-worker` write extensions (audience `extension`), `spike-v6-transport` (header parsing, read/extension/write/job admission, durable job binding and lease re-check, server start), `aip-service` (`aip service delegation`, `audit --subject`), TS `onBehalfOf` and Python `on_behalf_of`, `product/OPERATIONS.md`. Grants add no permission: requests run under the grantee's own policies. MySQL refuses the header with `WIRE.FORBIDDEN`.

Executed verification (local PostgreSQL 17):
- `spike-v3-write --test delegation`: ok (exact grant, wrong audience/operation/subject, revoked, expired, not-yet-valid, audit row names both identities).
- `spike-v6-transport --test delegation_http`: `1 passed` (read/apply/extension/job over HTTP, revoke before commit, revoked grant fails a queued job with zero effects, duplicate and malformed header).
- `aip-service --test delegation_cli --test audit_cli`: ok. v3 full suite 55 binaries ok; v6 full suite 96 binaries with only the unrelated environment failures (no `tsc`, Mongo/Redis, load timing).
- `product/tests/sdk-on-behalf-of.test.ts` 2 pass; `python_sdk_on_behalf_of_test` 3 tests OK.
- MySQL: `mysql_read_http -- --ignored` asserts `x-aip-on-behalf-of` gets `WIRE.FORBIDDEN`.

Documented limit: the subject is not matched against row ownership (the grant is a precondition and an audit attribution, not a data filter). 

Linux CI (GitHub Actions, all dispatched with `gh workflow run ... --ref main`):
- `worker-jobs-linux.yml` run 51942391006 at `357f217d`: step "SEC-07 delegated access, SEC-13 verification and SEC-14 consent/erase on PostgreSQL" concluded success (v3 `delegation`, `audit_create`; v6 `delegation_http`, `privacy_http`, `audit`, `audit_scope`, `wire_codes`, `client_codes`; aip-service `delegation_cli`, `privacy_cli`, `audit_cli`). An earlier run 51940366330 at `9f42bcbe` ran the same step and failed only in `wire_codes` because of fixture literals from another worker's `job_spans.rs` tests; fixed in `357f217d` (allow-list entry, no check weakened).
- `focused-recovery.yml` runs 51936466834 (`6a4873ea`) and 51936806584 (`cc03553c`): success, including the TS/Python SDK tests for on-behalf-of and privacy.
- `database-contracts.yml` run 51938520933 (`c55504cc`): success, includes `mysql_read_http` with the SEC-01 default count and the SEC-07 header refusal on MySQL 8.4.
- `verify.yml` (51937786895, 51938515174) and `sdk-semantic-e2e.yml` (51938518106) failed at clippy steps in code owned by other workers (`aip-execution` settle arguments, `spike-v1-fixture/src/sema.rs:3518` manual range contains, `aip-execution/tests/integrations_stream.rs:361` type complexity). My crates passed their clippy stages in those runs (spike-v3-write, spike-v6-transport, aip-service); the verify script stops before its test stages once a clippy stage fails, so those suites were not run there.
