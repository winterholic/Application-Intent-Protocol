# DATA-14 window projections: implementation evidence (2026-12-26)

Design: [decision record](../decisions/DATA-14-window-projection-2026-12-26-claude.md).

Layers changed: compiler (`ast/parser/hmap/sema/codes/syntax_card`, five authoring forms), read planner
`spikes/spike-v2-read/src/plan/window.rs` (PostgreSQL and MySQL 8 SQL), error mapping (`rows_of`, MySQL
`mysql_backend.rs`), `wire_codes.rs`, TS/Python SDK generation and client, `aip-service` catalog and index
diagnostics, goldens (`spec/definition-syntax.md`, `spec/wire-errors.md`).

Tests (all executed locally on PostgreSQL 17 and MySQL 8.4 unless noted):
- `spikes/spike-v1-fixture/tests/window.rs`: identical facts and digest in all five forms, no change for
  definitions without windows, 20 refusal cases.
- `spikes/spike-v2-read/tests/window.rs` + `window_oracle/`: engine-independent oracle (exact scaled integer
  arithmetic) against live PostgreSQL for several actors including hidden decoy rows, partition narrowing,
  `rankAtMost`, limits, cost values, input-bound failure, ~20 rejection cases, injection string bound.
- `crates/aip-service/tests/mysql_window_read.rs`: same oracle against MySQL 8.4 through `MysqlBackend::read`.
- `spikes/spike-v6-transport/tests/window_read.rs`: `/read` handler, both id wires, anonymous caller.
- `spikes/spike-v5-sdk/tests/window_codegen.rs`: TS contract, Python helper, tsc type-level positive/negative
  cases, opt-in and fingerprint behavior; `spikes/spike-v6-transport/client/window.test.ts`: TS client.

CI wiring: `focused-recovery.yml`, `database-contracts.yml` (MySQL), `tools/verify.sh`.
Linux CI run ids are listed in the final report of the delegated session.
