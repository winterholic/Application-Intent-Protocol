# SEC-01 count visibility: implementation evidence (2026-12-26)

Design: [decision record](../decisions/SEC-01-public-count-visibility-2026-12-26-claude.md). Source SHA of the change: `0e3ecb9b`; MySQL live assertion added in `cc03553c`.

Layers changed: parser/sema/codes/policy_advice/syntax_card (`spike-v1-fixture`), the `measure` planner in `spike-v2-read` (a default count is `COUNT` over the source `rows read` policy, `release count public` keeps the old shape), the five authoring forms and fixtures, goldens, `product/SDK.md`, `product/SUPPORT.md`, `CHANGELOG.md`, `COMPATIBILITY.md`. A default `release count` is a compatibility change (it is now fail-closed); `release count public` is the explicit opt-in and the only form that records `"countScope":"public"` in facts. Facts and digests of definitions that use neither form are unchanged.

Executed verification (local, PostgreSQL 17, MySQL 8.4 container `aip-claude-secimpl-mysql`):
- `spike-v1-fixture` full suite: 313 passed; `spike-v11-dev-checks`: 22 passed; `spike-v2-read`: 193 passed; `aip-cli` `service_flow`/`extensions`/`service`: ok.
- MySQL: `AIP_TEST_MYSQL_URL=mysql://root:...@127.0.0.1:34591/aip_test_admin cargo test -p aip-service --features mysql --test mysql_read_http -- --ignored` -> `test mysql_read_path_serves_policy_reads_and_fences_ddl ... ok`. It now reads `Apply.approvedCount` (default count) and gets `"rows":[2]`, a club the caller does not manage and an anonymous caller are refused. `mysql_write_http`, `mysql_window_read`, `mysql_upsert_http`: ok.
- Not executed: `mysql_facereview_auth` (needs a MongoDB `AIP_TEST_MONGO_URL`, unavailable here). The facereview fixture was changed to `release count public` where it counts rows the caller cannot read.

Linux CI: see the final report of the delegated session for run ids.
