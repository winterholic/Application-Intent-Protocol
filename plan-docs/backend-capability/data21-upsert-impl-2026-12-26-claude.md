# DATA-21 natural-key upsert: implementation evidence (2026-12-26)

Design: [decision record](../decisions/DATA-21-composite-upsert-2026-12-26-claude.md).

Layers: compiler (`ast/parser/hmap/sema/codes/syntax_card`, five forms), `spike-v3-write` (`parse_public_upsert`,
`write_needs_serializable`), PostgreSQL transport (`run_public_upsert`, preflight/explain), MySQL write adapter
(`Session::upsert`, `create_row_inner` conflict signal, candidate authorization, visible-conflict lookup), `aip-service`
catalog and diff, TS and Python SDKs, goldens (`spec/definition-syntax.md`).

Tests:
- `spikes/spike-v1-fixture/tests/upsert.rs`: identical facts and digest in all five forms, unchanged facts without upsert,
  18 refusal cases.
- `spikes/spike-v6-transport/tests/upsert_public.rs` (PostgreSQL, three id wires): create then update, replay, idempotency
  mismatch, six simultaneous requests on separate connections (exactly one `created`), two actors with the same code,
  cross-tenant global key (generic `ALREADY_EXISTS`, row unchanged, no `id` or `outcome`), forged owner, anonymous, conflict
  on a different unique constraint, two tenants racing for one key, transition refusal with journal rollback, create
  `allow` refusal, caller-supplied key/transition/target refused. `internal_upsert_journal.rs` still passes.
- `crates/aip-service/tests/mysql_upsert_http.rs` (MySQL 8.4, adopted schema, `--ignored`): the same scenarios over real
  `/apply` HTTP including the concurrent cases.
- `spikes/spike-v5-sdk/tests/upsert_codegen.rs`, `spikes/spike-v6-transport/client/upsert.test.ts`,
  `product/tests/python_sdk_test.py` (`ExtensionAndTokenTest.test_*upsert*`): generated types (tsc positive/negative), receipt
  validation, delegation.
- `aip-service` unit test `local_upsert_explanation_and_catalog_follow_the_declaration`.

CI wiring: `focused-recovery.yml`, `database-contracts.yml` (MySQL step), `tools/verify.sh`.
Linux CI run ids are listed in the final report of the delegated session.
