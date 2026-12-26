# SEC-07 delegated access: implementation evidence (2026-12-26)

Design: [decision record](../decisions/SEC-07-delegated-access-2026-12-26-claude.md). Source SHA: `3114aa0f`; MySQL refusal assertion in `cc03553c`.

Layers changed: `spike-v3-write` (`delegation.rs`, audit columns `subject_id`/`delegation_id`, gate in apply/create, recheck before commit), `spike-v4-worker` write extensions (audience `extension`), `spike-v6-transport` (header parsing, read/extension/write/job admission, durable job binding and lease re-check, server start), `aip-service` (`aip service delegation`, `audit --subject`), TS `onBehalfOf` and Python `on_behalf_of`, `product/OPERATIONS.md`. Grants add no permission: requests run under the grantee's own policies. MySQL refuses the header with `WIRE.FORBIDDEN`.

Executed verification (local PostgreSQL 17):
- `spike-v3-write --test delegation`: ok (exact grant, wrong audience/operation/subject, revoked, expired, not-yet-valid, audit row names both identities).
- `spike-v6-transport --test delegation_http`: `1 passed` (read/apply/extension/job over HTTP, revoke before commit, revoked grant fails a queued job with zero effects, duplicate and malformed header).
- `aip-service --test delegation_cli --test audit_cli`: ok. v3 full suite 55 binaries ok; v6 full suite 96 binaries with only the unrelated environment failures (no `tsc`, Mongo/Redis, load timing).
- `product/tests/sdk-on-behalf-of.test.ts` 2 pass; `python_sdk_on_behalf_of_test` 3 tests OK.
- MySQL: `mysql_read_http -- --ignored` asserts `x-aip-on-behalf-of` gets `WIRE.FORBIDDEN`.

Documented limit: the subject is not matched against row ownership (the grant is a precondition and an audit attribution, not a data filter). Linux CI: see the final report.
