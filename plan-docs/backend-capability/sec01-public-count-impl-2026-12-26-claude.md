# SEC-01 count visibility: implementation evidence (2026-12-26)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Design: [decision record](../decisions/SEC-01-public-count-visibility-2026-12-26-claude.md). Source SHA of the change: `0e3ecb9b`; MySQL live assertion added in `cc03553c`.

Layers changed: parser/sema/codes/policy_advice/syntax_card (`spike-v1-fixture`), the `measure` planner in `spike-v2-read` (a default count is `COUNT` over the source `rows read` policy, `release count public` keeps the old shape), the five authoring forms and fixtures, goldens, `product/SDK.md`, `product/SUPPORT.md`, `CHANGELOG.md`, `COMPATIBILITY.md`. A default `release count` is a compatibility change (it is now fail-closed); `release count public` is the explicit opt-in and the only form that records `"countScope":"public"` in facts. Facts and digests of definitions that use neither form are unchanged.

Executed verification (local, PostgreSQL 17, MySQL 8.4 container `aip-claude-secimpl-mysql`):
- `spike-v1-fixture` full suite: 313 passed; `spike-v11-dev-checks`: 22 passed; `spike-v2-read`: 193 passed; `aip-cli` `service_flow`/`extensions`/`service`: ok.
- MySQL: `AIP_TEST_MYSQL_URL=mysql://root:...@127.0.0.1:34591/aip_test_admin cargo test -p aip-service --features mysql --test mysql_read_http -- --ignored` -> `test mysql_read_path_serves_policy_reads_and_fences_ddl ... ok`. It now reads `Apply.approvedCount` (default count) and gets `"rows":[2]`, a club the caller does not manage and an anonymous caller are refused. `mysql_write_http`, `mysql_window_read`, `mysql_upsert_http`: ok.
- Not executed: [historical source retired] (needs a MongoDB `AIP_TEST_MONGO_URL`, unavailable here). The historical application evidence (retired; not current proof) fixture was changed to `release count public` where it counts rows the caller cannot read.

Linux CI (GitHub Actions, all dispatched with `gh workflow run ... --ref main`):
- `worker-jobs-linux.yml` run 51942391006 at `357f217d`: step "SEC-07 delegated access, SEC-13 verification and SEC-14 consent/erase on PostgreSQL" concluded success (v3 `delegation`, `audit_create`; v6 `delegation_http`, `privacy_http`, `audit`, `audit_scope`, `wire_codes`, `client_codes`; aip-service `delegation_cli`, `privacy_cli`, `audit_cli`). An earlier run 51940366330 at `9f42bcbe` ran the same step and failed only in `wire_codes` because of fixture literals from another worker's `job_spans.rs` tests; fixed in `357f217d` (allow-list entry, no check weakened).
- `focused-recovery.yml` runs 51936466834 (`6a4873ea`) and 51936806584 (`cc03553c`): success, including the TS/Python SDK tests for on-behalf-of and privacy.
- `database-contracts.yml` run 51938520933 (`c55504cc`): success, includes `mysql_read_http` with the SEC-01 default count and the SEC-07 header refusal on MySQL 8.4.
- `verify.yml` (51937786895, 51938515174) and `sdk-semantic-e2e.yml` (51938518106) failed at clippy steps in code owned by other workers (`aip-execution` settle arguments, `spike-v1-fixture/src/sema.rs:3518` manual range contains, `aip-execution/tests/integrations_stream.rs:361` type complexity). My crates passed their clippy stages in those runs (spike-v3-write, spike-v6-transport, aip-service); the verify script stops before its test stages once a clippy stage fails, so those suites were not run there.
