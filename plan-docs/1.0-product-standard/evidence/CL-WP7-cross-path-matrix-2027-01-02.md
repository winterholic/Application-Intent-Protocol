# CL-WP7 cross-path reuse matrix (2027-01-02)

Verification only. No new syntax, no engine change, no checklist state changed. Branch `cl-wp7` at origin/main `bcdf1c96`.

## What is proved

One declared item behaves the same on every ingress path that can reach it, on a real PostgreSQL 17 service started by `aip service serve`, in two unrelated domains. The five items are the ones on main:

| Item | Declared once as | Work package |
|---|---|---|
| named preset | `budget Standard { rows 5; ... }` used by every `expose read` of the domain (`budget Roster` in the clinic) | WP-1 |
| field `default` | `by: Picker default actor`, `at: Time default now`, `kind: Text default "manual"`, `boxes: Int default 0` (clinic: `issuer`, `issuedAt`, `currency default "KRW"`, `phase default DRAFT`) | WP-3 |
| declared error + `require ... else` | `error NOT_STAGED "..."` and one predicate `staged(w) = w >= 40` behind `require staged(...) else NOT_STAGED` on a transition, on a read operation and on a job (clinic: `fits(m) = m <= 60`, `TOO_LONG`) | WP-4 |
| effect `when` with input | `create Scan when input.boxes >= 10` and `update Bin when input.boxes < 10` (clinic: `create Invoice when input.billed >= 100`, `delete Reminder when input.billed < 100`) | WP-5 |
| workflow step `when` | `step scan { when input.express = true; ... }` (clinic: `step invoice { when input.billed >= 50; ... }`) | WP-6 |

The two domains are warehouse dispatch (`product/tests/fixtures/cross-path-matrix/warehouse.aip`) and clinic appointments (`.../clinic.aip`). They are new fixtures; the domains of `pg_effect_guard_http.rs` (fulfilment purchases, library loans) and of `ordinary-rule-refusal` (lots and members) are not reused. They differ in vocabulary, in the effect mix (warehouse: create + update, clinic: create + delete), in the predicate style and in the workflow condition (Bool equality vs Int comparison).

Paths driven: HTTP `/apply` and `/read`, REST alias (`rest_routes`), sync `/operation`, atomic bundle, compose, write extension (`/apply` extension, `ctx.data.apply`), durable job enqueue (`ctx.data.apply`, `ctx.data.create`, `ctx.data.read`, operation-level `require`), nested `ctx.jobs.run` child (caught and uncaught), workflow steps (step admission, transition inside a step job, skipped step, create inside a step job), TypeScript SDK (generated binding on `product/sdk/index.ts`) and Python SDK (`product/python/aip_sdk`).

## "Change in one place"

`runDomain(domain, edited)` starts a fresh service per run. The base run uses the definition as written. Each of five further runs changes exactly ONE token of exactly one item in the definition text (`w >= 40` to `w >= 20`, `rows 5` to `rows 3`, `default "manual"` to `default "auto"`, `create Scan when input.boxes >= 10` to `>= 20`, `when input.express = true` to `= false`; clinic analogously) and nothing else: requests, workers and seeds are byte-identical. The final test `one edit in one place moves every applicable path of that item` compares the base run with each single-token run and requires EVERY applicable cell of the edited item to have a different observation, so no path was left behind by the edit.

Result (from the run below): moved cells per edit, identical in both domains: `require` 16, `preset` 5, `default` 15, effect `when` 9, workflow `when` 3; cells of the edited item that did not move: 0. (Editing the effect `when` also moves 6 `default` cells because a create effect that no longer fires has no defaulted row to check; that is expected.)

## Environment and exact commands

- PostgreSQL 17.11 (Homebrew `/opt/homebrew/opt/postgresql@17/bin`), own cluster on port 55801, data under `/Volumes/Backup/projects/aip/cl/scratch-wp7/pg-wp7-55801`, database `aip_test_wp7`. Stopped and deleted at the end.
- Rust 1.101.0 pinned toolchain, `CARGO_TARGET_DIR=/Volumes/Backup/projects/aip/cl/target-wp7`, `CARGO_INCREMENTAL=0`, `-j 2`, `TMPDIR=/Volumes/Backup/projects/aip/cl/tmp/wp7`.
- Node v26.9.0 (runs the `.ts` SDK sources and the generated binding by type stripping), Python 3.14.7 (`python3 -I`, `product/python` on `sys.path`).

```
export AIP_TEST_DATABASE_URL="host=127.0.0.1 port=55801 dbname=aip_test_wp7 user=$USER"
export AIP_TEST_ADMIN_URL="host=127.0.0.1 port=55801 dbname=postgres user=$USER"
export AIP_BIN=/Volumes/Backup/projects/aip/cl/target-wp7/debug/aip      # cargo build -j 2 -p aip-cli --bin aip
AIP_MATRIX_OUT=<json> node --test product/tests/manual/cross-path-matrix-native.test.mjs
cargo test -j 2 -p aip-cli --test codes --test contract_golden --test reference_docs
cargo test -j 2 -p spike-v1-fixture
cargo test -j 2 --manifest-path spikes/spike-v1-fixture/Cargo.toml --locked --offline
```

| Command | Result |
|---|---|
| `node --test product/tests/manual/cross-path-matrix-native.test.mjs` | 13 tests, 13 pass, 0 fail, 335 s. 12 service runs (2 domains x (1 base + 5 single-token edits)) plus the delta test |
| matrix content of that run | 708 recorded cells: 576 PASS, 132 NOT_APPLICABLE, 0 FAIL; 1718 individual assertions (positive and negative) |
| base run per domain | 48 PASS cells + 11 N/A cells (90 positive and 53 negative checks) |
| control: same test with the base definition but the edited expectation | fails at the first cell (so the assertions can fail) |
| `cargo test -p aip-cli --test codes --test contract_golden --test reference_docs` | 11 + 4 + 1 passed, 0 failed |
| `cargo test -p spike-v1-fixture` (workspace package, `engine/aip-definition`) | 51 passed (lib) + 0 doc-tests |
| `cargo test --manifest-path spikes/spike-v1-fixture/Cargo.toml` (the full integration suite) | 71 test binaries, 410 passed, 0 failed |

## Matrix summary

`PASS xN` is the number of recorded cells (each cell holds 1 to 6 positive checks and 0 to 4 negative checks, asserted with `deepEqual`); `N/A` means the item cannot reach that path, with the reason in the cell table. The workflow `when` is started by a durable job enqueue, so the "workflow step" row is that path's cell (and the TypeScript/Python rows are the same workflow started by the SDK clients). Both domains have identical grids; the warehouse grid is shown first, the clinic grid second.

### Grid: warehouse

| Path \ item | preset (WP-1) | field default (WP-3) | `error`/`require` (WP-4) | effect `when` + input (WP-5) | workflow step `when` (WP-6) |
|---|---|---|---|---|---|
| HTTP /apply, /read | PASS x1 | PASS x2 | PASS x1 | PASS x1 | N/A |
| REST alias | N/A | PASS x2 | PASS x1 | PASS x1 | N/A |
| sync /operation | N/A | N/A | PASS x1 | N/A | N/A |
| atomic bundle | N/A | PASS x2 | PASS x2 | PASS x1 | N/A |
| compose | N/A | PASS x1 | PASS x1 | N/A | N/A |
| write extension (ctx.data.apply) | N/A | PASS x1 (+1 N/A) | PASS x1 | PASS x1 | N/A |
| durable job enqueue | PASS x1 | PASS x2 | PASS x2 | PASS x1 | N/A |
| nested ctx.jobs child | PASS x1 | PASS x1 | PASS x2 | PASS x1 | N/A |
| workflow step | N/A | PASS x1 | PASS x1 | PASS x1 | PASS x1 |
| TypeScript SDK | PASS x1 | PASS x2 | PASS x3 | PASS x1 | PASS x1 |
| Python SDK | PASS x1 | PASS x1 | PASS x1 | PASS x1 | PASS x1 |

### Grid: clinic

| Path \ item | preset (WP-1) | field default (WP-3) | `error`/`require` (WP-4) | effect `when` + input (WP-5) | workflow step `when` (WP-6) |
|---|---|---|---|---|---|
| HTTP /apply, /read | PASS x1 | PASS x2 | PASS x1 | PASS x1 | N/A |
| REST alias | N/A | PASS x2 | PASS x1 | PASS x1 | N/A |
| sync /operation | N/A | N/A | PASS x1 | N/A | N/A |
| atomic bundle | N/A | PASS x2 | PASS x2 | PASS x1 | N/A |
| compose | N/A | PASS x1 | PASS x1 | N/A | N/A |
| write extension (ctx.data.apply) | N/A | PASS x1 (+1 N/A) | PASS x1 | PASS x1 | N/A |
| durable job enqueue | PASS x1 | PASS x2 | PASS x2 | PASS x1 | N/A |
| nested ctx.jobs child | PASS x1 | PASS x1 | PASS x2 | PASS x1 | N/A |
| workflow step | N/A | PASS x1 | PASS x1 | PASS x1 | PASS x1 |
| TypeScript SDK | PASS x1 | PASS x2 | PASS x3 | PASS x1 | PASS x1 |
| Python SDK | PASS x1 | PASS x1 | PASS x1 | PASS x1 | PASS x1 |


## Reading the cells

Each PASS cell asserts expected = observed (`assert.deepEqual`) for its positive checks and for its negative checks, in the base run and in the edited run. The cell tables below show, for each cell, the first positive check whose observation differs between the two runs: the value in the base definition and the value after the one-token edit. Negative checks (count in the last column) are: a caller who is not allowed or cannot see the row gets no typed rule detail and leaves no state; out-of-range or unknown input is refused before any rule runs; a refused write leaves no row, no effect and no partial bundle.

Typed outcome per path for the same declared error (`E` = the declared name and text, observed in every domain and both runs):

| Path | Observed when the rule refuses |
|---|---|
| HTTP `/apply`, REST alias, atomic bundle, compose, sync `/operation`, job enqueue (operation `require`), TypeScript and Python SDK | `WIRE.RULE_REFUSED` with `appCode`=E.name and `msg`=E.text; SDK helpers `ruleRefusal` / `rule_refusal` return the same pair; nothing is written; an enqueue creates no run |
| write extension whose `ctx.data.apply` hits the transition `require` | `WIRE.EXTENSION_REJECTED` with the same `appCode` and `msg` (documented mapping) |
| durable job whose body hits the transition `require` | run `FAILED`, `error` `WIRE.EXTENSION_REJECTED`, `rejection` = the same `appCode` and text |
| nested child refused at admission (its own `require`) | a catching parent sees `err.code === "WIRE.RULE_REFUSED"`; an uncaught refusal ends the parent with `WIRE.EXTENSION_REJECTED` plus the same `rejection` |
| nested child refused inside its body (transition `require`) | a catching parent sees `WIRE.EXTENSION_REJECTED` without the `appCode`; an uncaught refusal ends the parent with `WIRE.EXTENSION_ERROR` and no `rejection` (see finding 1) |
| workflow step refused at admission | workflow run `FAILED` with `error` `WIRE.RULE_REFUSED`, step error `WIRE.RULE_REFUSED <NAME>`, no later step starts |
| any path, caller who fails `allow`, cannot see the row, or sends invalid input | never `WIRE.RULE_REFUSED`, never an `appCode` (`WIRE.ACCESS_DENIED`, `WIRE.MISSING_TARGET`, `WIRE.BAD_VALUE`, ...) |

## Findings

No engine defect was found and no engine file was changed. Observations a reader should know:

1. **Nested child body refusal loses the typed detail (decision, not fixed).** Worker code only ever receives the platform `code` of a failed host call (`engine/aip-worker/workers/worker.mjs`: a host error becomes `Object.assign(new Error(code), { code })`, and only `ctx.reject(...)` creates a trusted business refusal). So when a transition `require` refuses inside a child job's body, a catching parent sees `WIRE.EXTENSION_REJECTED` without `appCode`, and an uncaught one ends the parent with `WIRE.EXTENSION_ERROR`. The same refusal reached directly (job body) ends with `WIRE.EXTENSION_REJECTED` plus the `rejection` columns. The admission-level refusal of a child is fully typed (documented, `MANAGED-EXECUTION.md` "자식 admission"). This is conservative (no detail leaks) but it is the one path where the declared error does not surface as the declared pair. Whether the host should forward `appCode` for a refused child body is a product decision for the founder; it was not changed here.
2. A child job runs inside the parent's attempt under the parent's grants: a parent must list the child's own `access` (for example `access jobs.dispatchJob, Pallet.dispatch`); without it the parent run ends `WIRE.ACCESS_NOT_DECLARED`. Not a defect, but the first attempt of the fixture hit it.
3. REST `create` refuses an unlisted field with `WIRE.BAD_REQUEST` (adapter), while `/apply` create refuses it with `WIRE.FIELD_NOT_EXPOSED`. Both refuse, neither carries rule detail.
4. A request without a bearer token is not a transport-level 401 on `/read` and `/apply`: a read returns no rows and a create is refused by the target-visibility check. The anonymous `default actor` refusal is covered by `pg_field_defaults_http.rs`, not re-asserted here.
5. Budget refusals reach worker code as the platform code `WIRE.ROWS_EXCEEDED` (observed in the job and nested-child read cells), identical to the `/read` and SDK code.

## NOT_RUN and not covered (stated, not assumed)

- **MySQL live: NOT_RUN.** The Node service fixture is PostgreSQL-only and no MySQL instance was started. The MySQL writer/job paths for these items are covered only by the existing MySQL tests of each WP, not by this matrix.
- **`tsc` type-check: NOT_RUN.** No `node_modules` or `tsc` in the worktree (resource rule: no installs). The TypeScript SDK and the generated binding ran from source through Node type stripping, so TS behaviour is proven at run time, not type-checked; the `.d.ts`/typing claims of the SDK sidecars are not part of this matrix.
- Not exercised through the SDK clients: `client.bundle`, `client.compose`, `upsert`, `report`, `aggregate`, `subscribeRead` (SSE/WebSocket read budget). HTTP bundle and compose are covered on the wire.
- Not exercised: webhook 422 for an operation `require`, `operation stream`, wait-step workflows, `budget` name-list `expose apply a, b, c` (compile-time only; `preset_forms.rs` owns its five-form parity and was not re-run here).
- REST read aliases bind a native keyed read operation, which cannot carry `require` and has no `expose read` budget, so `require` and the preset have no REST read path (N/A by definition, not a gap).
- A compose transition cannot declare `input`, so effect `when` with input has no compose path; a workflow cannot be a `ctx.jobs` child (`access jobs.<workflow>` is refused statically with `DEF.UNKNOWN_SYMBOL`, asserted in the test), so workflow `when` has no nested path.
- A caller who can see the row but fails `allow` is covered only for operation-level `require` (sync `/operation`, enqueue, nested child, workflow step admission, SDKs). For transitions the row policy (`rows read when owner = actor`) hides the row first, so the tested caller gets `WIRE.MISSING_TARGET`; a transition whose row is visible to a caller who fails its `allow` while the `require` is false is not separated in this matrix.

## Files

- `product/tests/manual/cross-path-matrix-native.test.mjs`
- `product/tests/fixtures/cross-path-matrix/warehouse.aip`, `warehouse.mjs`, `clinic.aip`, `clinic.mjs`

## Cell tables (base run and single-token run)

### Cells: warehouse (base = declared rule as written; edited = the one token of that item changed)

| # | Item | Path | What moves (first check that differs; expected = observed in both runs) | Base | After the one-token edit | Neg. |
|---|---|---|---|---|---|---|
| 1 | require | HTTP /apply | boundary measure follows the one predicate | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"NOT_STAGED","msg":"Pallet is not staged for dispatch"}` | `{"ok":true}` | 2 |
| 2 | effect-when | HTTP /apply | mid input: create guard and delete/update guard | `{"outcome":{"ok":true},"done":true,"created":true,"second":false}` | `{"outcome":{"ok":true},"done":true,"created":false,"second":false}` | 2 |
| 3 | default | HTTP /apply (effect create) | a create effect that omits the fields gets the declared defaults | `{"lit":"manual","other":"0","actor":true,"now":true}` | `{"lit":"auto","other":"0","actor":true,"now":true}` | 0 |
| 4 | default | HTTP /apply (create) | omitted fields are filled by the server | `{"outcome":{"ok":true},"row":{"lit":"manual","other":"0","actor":true,"now":true}}` | `{"outcome":{"ok":true},"row":{"lit":"auto","other":"0","actor":true,"now":true}}` | 4 |
| 5 | preset | HTTP /read | limits at/below the preset pass, above it are refused | `[{"ok":true,"rows":3},{"ok":true,"rows":4},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"}]` | `[{"ok":true,"rows":3},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"}]` | 3 |
| 6 | require | REST alias POST apply | boundary measure follows the one predicate | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"NOT_STAGED","msg":"Pallet is not staged for dispatch"}` | `{"ok":true}` | 2 |
| 7 | effect-when | REST alias POST apply | mid input: create guard and delete/update guard | `{"outcome":{"ok":true},"done":true,"created":true,"second":false}` | `{"outcome":{"ok":true},"done":true,"created":false,"second":false}` | 2 |
| 8 | default | REST alias POST apply (effect create) | a create effect that omits the fields gets the declared defaults | `{"lit":"manual","other":"0","actor":true,"now":true}` | `{"lit":"auto","other":"0","actor":true,"now":true}` | 0 |
| 9 | default | REST alias POST create | omitted fields are filled by the server | `{"outcome":{"ok":true},"row":{"lit":"manual","other":"0","actor":true,"now":true}}` | `{"outcome":{"ok":true},"row":{"lit":"auto","other":"0","actor":true,"now":true}}` | 2 |
| 10 | preset | REST alias | N/A: REST read aliases bind a native keyed read operation, not an `expose read` budget; the alias has no preset to share | | | |
| 11 | require | sync /operation | boundary measure follows the one predicate | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"NOT_STAGED","msg":"Pallet is not staged for dispatch"}` | `{"ok":true}` | 2 |
| 12 | effect-when | sync /operation | N/A: a read operation writes nothing and has no row budget | | | |
| 13 | default | sync /operation | N/A: a read operation writes nothing and has no row budget | | | |
| 14 | preset | sync /operation | N/A: a read operation writes nothing and has no row budget | | | |
| 15 | require | atomic bundle | boundary measure follows the one predicate | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"NOT_STAGED","msg":"Pallet is not staged for dispatch"}` | `{"ok":true}` | 2 |
| 16 | effect-when | atomic bundle | mid input: create guard and delete/update guard | `{"outcome":{"ok":true},"done":true,"created":true,"second":false}` | `{"outcome":{"ok":true},"done":true,"created":false,"second":false}` | 2 |
| 17 | default | atomic bundle (effect create) | a create effect that omits the fields gets the declared defaults | `{"lit":"manual","other":"0","actor":true,"now":true}` | `{"lit":"auto","other":"0","actor":true,"now":true}` | 0 |
| 18 | require | atomic bundle (two steps) | the bundle is refused as a whole with the declared error, or accepted whole | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"NOT_STAGED","msg":"Pallet is not staged for dispatch"}` | `{"ok":true}` | 0 |
| 19 | default | atomic bundle (create + apply) | a create inside a bundle gets the same defaults | `{"outcome":{"ok":true},"row":{"lit":"manual","other":"0","actor":true,"now":true}}` | `{"outcome":{"ok":true},"row":{"lit":"auto","other":"0","actor":true,"now":true}}` | 0 |
| 20 | preset | atomic bundle | N/A: a bundle writes; reads do not take part | | | |
| 21 | require | compose | boundary measure follows the one predicate | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"NOT_STAGED","msg":"Pallet is not staged for dispatch"}` | `{"ok":true}` | 1 |
| 22 | default | compose (create step) | the created row of a compose step gets the defaults | `{"lit":"manual","other":"0","actor":true,"now":true}` | `{"lit":"auto","other":"0","actor":true,"now":true}` | 0 |
| 23 | effect-when | compose | N/A: a compose transition cannot declare `input`, so its effects cannot read one | | | |
| 24 | preset | compose | N/A: a compose writes; reads do not take part | | | |
| 25 | require | write extension /apply | boundary measure follows the one predicate | `{"ok":false,"code":"WIRE.EXTENSION_REJECTED","appCode":"NOT_STAGED","msg":"Pallet is not staged for dispatch"}` | `{"ok":true}` | 2 |
| 26 | effect-when | write extension /apply | mid input: create guard and delete/update guard | `{"outcome":{"ok":true},"done":true,"created":true,"second":false}` | `{"outcome":{"ok":true},"done":true,"created":false,"second":false}` | 2 |
| 27 | default | write extension /apply (effect create) | a create effect that omits the fields gets the declared defaults | `{"lit":"manual","other":"0","actor":true,"now":true}` | `{"lit":"auto","other":"0","actor":true,"now":true}` | 0 |
| 28 | default | write extension /apply | N/A: no extension-owned create: the created row of the transition effect is recorded above | | | |
| 29 | require | durable job (ctx.data.apply) | boundary measure follows the one predicate | `{"ok":false,"code":"WIRE.EXTENSION_REJECTED","appCode":"NOT_STAGED","msg":"Pallet is not staged for dispatch"}` | `{"ok":true}` | 2 |
| 30 | effect-when | durable job (ctx.data.apply) | mid input: create guard and delete/update guard | `{"outcome":{"ok":true},"done":true,"created":true,"second":false}` | `{"outcome":{"ok":true},"done":true,"created":false,"second":false}` | 2 |
| 31 | default | durable job (ctx.data.apply) (effect create) | a create effect that omits the fields gets the declared defaults | `{"lit":"manual","other":"0","actor":true,"now":true}` | `{"lit":"auto","other":"0","actor":true,"now":true}` | 0 |
| 32 | require | durable job enqueue (operation require) | boundary measure follows the one predicate at enqueue | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"NOT_STAGED","msg":"Pallet is not staged for dispatch"}` | `{"ok":true}` | 2 |
| 33 | default | durable job (ctx.data.create) | a create made by a job gets the defaults | `{"outcome":{"ok":true},"row":{"lit":"manual","other":"0","actor":true,"now":true}}` | `{"outcome":{"ok":true},"row":{"lit":"auto","other":"0","actor":true,"now":true}}` | 1 |
| 34 | preset | durable job (ctx.data.read) | limits at/below the preset read, above it are refused by the same budget | `[{"rows":3,"code":"OK"},{"rows":4,"code":"OK"},{"rows":0,"code":"WIRE.ROWS_EXCEEDED"}]` | `[{"rows":3,"code":"OK"},{"rows":0,"code":"WIRE.ROWS_EXCEEDED"},{"rows":0,"code":"WIRE.ROWS_EXCEEDED"}]` | 0 |
| 35 | require | nested ctx.jobs child (child admission) | catching parent: the child's require is decided by the one predicate | `{"ok":false,"code":"WIRE.RULE_REFUSED"}` | `{"ok":true,"code":"OK"}` | 1 |
| 36 | effect-when | nested ctx.jobs child (child body) | mid input: create guard and delete/update guard | `{"parent":{"ok":true,"code":"OK"},"done":true,"created":true,"second":false}` | `{"parent":{"ok":true,"code":"OK"},"done":true,"created":false,"second":false}` | 0 |
| 37 | require | nested ctx.jobs child (child body transition) | the transition's require inside the child's body is decided by the same predicate, state follows | `{"ok":false,"state":{"done":false,"created":false,"second":false}}` | `{"ok":true,"state":{"done":true,"created":true,"second":false}}` | 0 |
| 38 | default | nested ctx.jobs child (ctx.data.create) | a create made by a child gets the defaults | `{"parent":{"ok":true,"code":"OK"},"row":{"lit":"manual","other":"0","actor":true,"now":true}}` | `{"parent":{"ok":true,"code":"OK"},"row":{"lit":"auto","other":"0","actor":true,"now":true}}` | 0 |
| 39 | preset | nested ctx.jobs child (ctx.data.read) | limits at/below the preset read, above it are refused by the same budget | `[{"rows":3,"code":"OK"},{"rows":4,"code":"OK"},{"rows":0,"code":"WIRE.ROWS_EXCEEDED"}]` | `[{"rows":3,"code":"OK"},{"rows":0,"code":"WIRE.ROWS_EXCEEDED"},{"rows":0,"code":"WIRE.ROWS_EXCEEDED"}]` | 0 |
| 40 | require | workflow step (step admission) | the boundary measure follows the one predicate at step admission | `{"ok":false,"code":"WIRE.RULE_REFUSED"}` | `{"ok":true}` | 1 |
| 41 | effect-when | workflow step (transition inside a step job) | effects follow the same guards as every other path | `{"done":true,"created":true,"second":false}` | `{"done":true,"created":false,"second":false}` | 0 |
| 42 | workflow-when | workflow step | the guarded step runs or is SKIPPED by the one condition, later work is unaffected | `[{"outcome":{"ok":true},"step":"SUCCEEDED","created":true},{"outcome":{"ok":true},"step":"SKIPPED","created":false}]` | `[{"outcome":{"ok":true},"step":"SKIPPED","created":false},{"outcome":{"ok":true},"step":"SUCCEEDED","created":true}]` | 2 |
| 43 | default | workflow step (ctx.data.create in a step job) | a create made by a step job gets the defaults | `{"lit":"manual","other":"0","actor":true,"now":true}` | `{"lit":"auto","other":"0","actor":true,"now":true}` | 0 |
| 44 | preset | workflow step | N/A: a step runs a job; the job-read cell covers the preset | | | |
| 45 | workflow-when | nested ctx.jobs child | N/A: a workflow is not callable by ctx.jobs.run: `access jobs.<workflow>` is refused statically with DEF.UNKNOWN_SYMBOL (asserted) | | | |
| 46 | workflow-when | REST alias / sync /operation / bundle / compose / write extension | N/A: these paths carry a transition, a create or a read; only a durable job enqueue starts a workflow | | | |
| 47 | require | TypeScript SDK apply | boundary measure follows the one predicate | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"NOT_STAGED","msg":"Pallet is not staged for dispatch"}` | `{"ok":true}` | 2 |
| 48 | effect-when | TypeScript SDK apply | mid input: create guard and delete/update guard | `{"outcome":{"ok":true},"done":true,"created":true,"second":false}` | `{"outcome":{"ok":true},"done":true,"created":false,"second":false}` | 2 |
| 49 | default | TypeScript SDK apply (effect create) | a create effect that omits the fields gets the declared defaults | `{"lit":"manual","other":"0","actor":true,"now":true}` | `{"lit":"auto","other":"0","actor":true,"now":true}` | 0 |
| 50 | require | TypeScript SDK ruleRefusal helper | the SDK helper reads the declared refusal from the result | `{"appCode":"NOT_STAGED","message":"Pallet is not staged for dispatch"}` | `null` | 0 |
| 51 | require | TypeScript SDK operation / jobs.enqueue | operation: boundary measure | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"NOT_STAGED","msg":"Pallet is not staged for dispatch"}` | `{"ok":true}` | 2 |
| 52 | default | TypeScript SDK apply (create) | omitted fields are filled by the server | `{"outcome":{"ok":true},"row":{"lit":"manual","other":"0","actor":true,"now":true}}` | `{"outcome":{"ok":true},"row":{"lit":"auto","other":"0","actor":true,"now":true}}` | 1 |
| 53 | preset | TypeScript SDK read | limits at/below the preset pass, above it raise the budget error | `[{"ok":true},{"ok":true},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"}]` | `[{"ok":true},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"}]` | 0 |
| 54 | workflow-when | TypeScript SDK jobs.enqueue | the guarded step runs or is skipped by the one condition | `[{"outcome":{"ok":true},"created":true},{"outcome":{"ok":true},"created":false}]` | `[{"outcome":{"ok":true},"created":false},{"outcome":{"ok":true},"created":true}]` | 1 |
| 55 | require | Python SDK apply / operation / jobs.enqueue | apply: boundary measure (rule_refusal helper fills appCode/msg) | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"NOT_STAGED","msg":"Pallet is not staged for dispatch"}` | `{"ok":true}` | 4 |
| 56 | effect-when | Python SDK apply | mid input | `{"outcome":{"ok":true},"done":true,"created":true,"second":false}` | `{"outcome":{"ok":true},"done":true,"created":false,"second":false}` | 0 |
| 57 | default | Python SDK apply (create) | omitted fields are filled by the server | `{"outcome":{"ok":true},"row":{"lit":"manual","other":"0","actor":true,"now":true}}` | `{"outcome":{"ok":true},"row":{"lit":"auto","other":"0","actor":true,"now":true}}` | 1 |
| 58 | preset | Python SDK read | limits at/below the preset pass, above it raise the budget error | `[{"ok":true},{"ok":true},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"}]` | `[{"ok":true},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"}]` | 0 |
| 59 | workflow-when | Python SDK jobs.enqueue | the guarded step runs or is skipped by the one condition | `[{"outcome":{"ok":true},"created":true},{"outcome":{"ok":true},"created":false}]` | `[{"outcome":{"ok":true},"created":false},{"outcome":{"ok":true},"created":true}]` | 1 |

### Cells: clinic (base = declared rule as written; edited = the one token of that item changed)

| # | Item | Path | What moves (first check that differs; expected = observed in both runs) | Base | After the one-token edit | Neg. |
|---|---|---|---|---|---|---|
| 1 | require | HTTP /apply | boundary measure follows the one predicate | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"TOO_LONG","msg":"Appointment is longer than the room allows"}` | `{"ok":true}` | 2 |
| 2 | effect-when | HTTP /apply | mid input: create guard and delete/update guard | `{"outcome":{"ok":true},"done":true,"created":true,"second":false}` | `{"outcome":{"ok":true},"done":true,"created":false,"second":false}` | 2 |
| 3 | default | HTTP /apply (effect create) | a create effect that omits the fields gets the declared defaults | `{"lit":"KRW","other":"DRAFT","actor":true,"now":true}` | `{"lit":"USD","other":"DRAFT","actor":true,"now":true}` | 0 |
| 4 | default | HTTP /apply (create) | omitted fields are filled by the server | `{"outcome":{"ok":true},"row":{"lit":"KRW","other":"DRAFT","actor":true,"now":true}}` | `{"outcome":{"ok":true},"row":{"lit":"USD","other":"DRAFT","actor":true,"now":true}}` | 4 |
| 5 | preset | HTTP /read | limits at/below the preset pass, above it are refused | `[{"ok":true,"rows":2},{"ok":true,"rows":3},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"}]` | `[{"ok":true,"rows":2},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"}]` | 3 |
| 6 | require | REST alias POST apply | boundary measure follows the one predicate | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"TOO_LONG","msg":"Appointment is longer than the room allows"}` | `{"ok":true}` | 2 |
| 7 | effect-when | REST alias POST apply | mid input: create guard and delete/update guard | `{"outcome":{"ok":true},"done":true,"created":true,"second":false}` | `{"outcome":{"ok":true},"done":true,"created":false,"second":false}` | 2 |
| 8 | default | REST alias POST apply (effect create) | a create effect that omits the fields gets the declared defaults | `{"lit":"KRW","other":"DRAFT","actor":true,"now":true}` | `{"lit":"USD","other":"DRAFT","actor":true,"now":true}` | 0 |
| 9 | default | REST alias POST create | omitted fields are filled by the server | `{"outcome":{"ok":true},"row":{"lit":"KRW","other":"DRAFT","actor":true,"now":true}}` | `{"outcome":{"ok":true},"row":{"lit":"USD","other":"DRAFT","actor":true,"now":true}}` | 2 |
| 10 | preset | REST alias | N/A: REST read aliases bind a native keyed read operation, not an `expose read` budget; the alias has no preset to share | | | |
| 11 | require | sync /operation | boundary measure follows the one predicate | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"TOO_LONG","msg":"Appointment is longer than the room allows"}` | `{"ok":true}` | 2 |
| 12 | effect-when | sync /operation | N/A: a read operation writes nothing and has no row budget | | | |
| 13 | default | sync /operation | N/A: a read operation writes nothing and has no row budget | | | |
| 14 | preset | sync /operation | N/A: a read operation writes nothing and has no row budget | | | |
| 15 | require | atomic bundle | boundary measure follows the one predicate | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"TOO_LONG","msg":"Appointment is longer than the room allows"}` | `{"ok":true}` | 2 |
| 16 | effect-when | atomic bundle | mid input: create guard and delete/update guard | `{"outcome":{"ok":true},"done":true,"created":true,"second":false}` | `{"outcome":{"ok":true},"done":true,"created":false,"second":false}` | 2 |
| 17 | default | atomic bundle (effect create) | a create effect that omits the fields gets the declared defaults | `{"lit":"KRW","other":"DRAFT","actor":true,"now":true}` | `{"lit":"USD","other":"DRAFT","actor":true,"now":true}` | 0 |
| 18 | require | atomic bundle (two steps) | the bundle is refused as a whole with the declared error, or accepted whole | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"TOO_LONG","msg":"Appointment is longer than the room allows"}` | `{"ok":true}` | 0 |
| 19 | default | atomic bundle (create + apply) | a create inside a bundle gets the same defaults | `{"outcome":{"ok":true},"row":{"lit":"KRW","other":"DRAFT","actor":true,"now":true}}` | `{"outcome":{"ok":true},"row":{"lit":"USD","other":"DRAFT","actor":true,"now":true}}` | 0 |
| 20 | preset | atomic bundle | N/A: a bundle writes; reads do not take part | | | |
| 21 | require | compose | boundary measure follows the one predicate | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"TOO_LONG","msg":"Appointment is longer than the room allows"}` | `{"ok":true}` | 1 |
| 22 | default | compose (create step) | the created row of a compose step gets the defaults | `{"lit":"KRW","other":"DRAFT","actor":true,"now":true}` | `{"lit":"USD","other":"DRAFT","actor":true,"now":true}` | 0 |
| 23 | effect-when | compose | N/A: a compose transition cannot declare `input`, so its effects cannot read one | | | |
| 24 | preset | compose | N/A: a compose writes; reads do not take part | | | |
| 25 | require | write extension /apply | boundary measure follows the one predicate | `{"ok":false,"code":"WIRE.EXTENSION_REJECTED","appCode":"TOO_LONG","msg":"Appointment is longer than the room allows"}` | `{"ok":true}` | 2 |
| 26 | effect-when | write extension /apply | mid input: create guard and delete/update guard | `{"outcome":{"ok":true},"done":true,"created":true,"second":false}` | `{"outcome":{"ok":true},"done":true,"created":false,"second":false}` | 2 |
| 27 | default | write extension /apply (effect create) | a create effect that omits the fields gets the declared defaults | `{"lit":"KRW","other":"DRAFT","actor":true,"now":true}` | `{"lit":"USD","other":"DRAFT","actor":true,"now":true}` | 0 |
| 28 | default | write extension /apply | N/A: no extension-owned create: the created row of the transition effect is recorded above | | | |
| 29 | require | durable job (ctx.data.apply) | boundary measure follows the one predicate | `{"ok":false,"code":"WIRE.EXTENSION_REJECTED","appCode":"TOO_LONG","msg":"Appointment is longer than the room allows"}` | `{"ok":true}` | 2 |
| 30 | effect-when | durable job (ctx.data.apply) | mid input: create guard and delete/update guard | `{"outcome":{"ok":true},"done":true,"created":true,"second":false}` | `{"outcome":{"ok":true},"done":true,"created":false,"second":false}` | 2 |
| 31 | default | durable job (ctx.data.apply) (effect create) | a create effect that omits the fields gets the declared defaults | `{"lit":"KRW","other":"DRAFT","actor":true,"now":true}` | `{"lit":"USD","other":"DRAFT","actor":true,"now":true}` | 0 |
| 32 | require | durable job enqueue (operation require) | boundary measure follows the one predicate at enqueue | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"TOO_LONG","msg":"Appointment is longer than the room allows"}` | `{"ok":true}` | 2 |
| 33 | default | durable job (ctx.data.create) | a create made by a job gets the defaults | `{"outcome":{"ok":true},"row":{"lit":"KRW","other":"DRAFT","actor":true,"now":true}}` | `{"outcome":{"ok":true},"row":{"lit":"USD","other":"DRAFT","actor":true,"now":true}}` | 1 |
| 34 | preset | durable job (ctx.data.read) | limits at/below the preset read, above it are refused by the same budget | `[{"rows":2,"code":"OK"},{"rows":3,"code":"OK"},{"rows":0,"code":"WIRE.ROWS_EXCEEDED"}]` | `[{"rows":2,"code":"OK"},{"rows":0,"code":"WIRE.ROWS_EXCEEDED"},{"rows":0,"code":"WIRE.ROWS_EXCEEDED"}]` | 0 |
| 35 | require | nested ctx.jobs child (child admission) | catching parent: the child's require is decided by the one predicate | `{"ok":false,"code":"WIRE.RULE_REFUSED"}` | `{"ok":true,"code":"OK"}` | 1 |
| 36 | effect-when | nested ctx.jobs child (child body) | mid input: create guard and delete/update guard | `{"parent":{"ok":true,"code":"OK"},"done":true,"created":true,"second":false}` | `{"parent":{"ok":true,"code":"OK"},"done":true,"created":false,"second":false}` | 0 |
| 37 | require | nested ctx.jobs child (child body transition) | the transition's require inside the child's body is decided by the same predicate, state follows | `{"ok":false,"state":{"done":false,"created":false,"second":false}}` | `{"ok":true,"state":{"done":true,"created":true,"second":false}}` | 0 |
| 38 | default | nested ctx.jobs child (ctx.data.create) | a create made by a child gets the defaults | `{"parent":{"ok":true,"code":"OK"},"row":{"lit":"KRW","other":"DRAFT","actor":true,"now":true}}` | `{"parent":{"ok":true,"code":"OK"},"row":{"lit":"USD","other":"DRAFT","actor":true,"now":true}}` | 0 |
| 39 | preset | nested ctx.jobs child (ctx.data.read) | limits at/below the preset read, above it are refused by the same budget | `[{"rows":2,"code":"OK"},{"rows":3,"code":"OK"},{"rows":0,"code":"WIRE.ROWS_EXCEEDED"}]` | `[{"rows":2,"code":"OK"},{"rows":0,"code":"WIRE.ROWS_EXCEEDED"},{"rows":0,"code":"WIRE.ROWS_EXCEEDED"}]` | 0 |
| 40 | require | workflow step (step admission) | the boundary measure follows the one predicate at step admission | `{"ok":false,"code":"WIRE.RULE_REFUSED"}` | `{"ok":true}` | 1 |
| 41 | effect-when | workflow step (transition inside a step job) | effects follow the same guards as every other path | `{"done":true,"created":true,"second":false}` | `{"done":true,"created":false,"second":false}` | 0 |
| 42 | workflow-when | workflow step | the guarded step runs or is SKIPPED by the one condition, later work is unaffected | `[{"outcome":{"ok":true},"step":"SKIPPED","created":false},{"outcome":{"ok":true},"step":"SUCCEEDED","created":true},{"outcome":{"ok":true},"step":"SU…` | `[{"outcome":{"ok":true},"step":"SKIPPED","created":false},{"outcome":{"ok":true},"step":"SKIPPED","created":false},{"outcome":{"ok":true},"step":"SUC…` | 2 |
| 43 | default | workflow step (ctx.data.create in a step job) | a create made by a step job gets the defaults | `{"lit":"KRW","other":"DRAFT","actor":true,"now":true}` | `{"lit":"USD","other":"DRAFT","actor":true,"now":true}` | 0 |
| 44 | preset | workflow step | N/A: a step runs a job; the job-read cell covers the preset | | | |
| 45 | workflow-when | nested ctx.jobs child | N/A: a workflow is not callable by ctx.jobs.run: `access jobs.<workflow>` is refused statically with DEF.UNKNOWN_SYMBOL (asserted) | | | |
| 46 | workflow-when | REST alias / sync /operation / bundle / compose / write extension | N/A: these paths carry a transition, a create or a read; only a durable job enqueue starts a workflow | | | |
| 47 | require | TypeScript SDK apply | boundary measure follows the one predicate | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"TOO_LONG","msg":"Appointment is longer than the room allows"}` | `{"ok":true}` | 2 |
| 48 | effect-when | TypeScript SDK apply | mid input: create guard and delete/update guard | `{"outcome":{"ok":true},"done":true,"created":true,"second":false}` | `{"outcome":{"ok":true},"done":true,"created":false,"second":false}` | 2 |
| 49 | default | TypeScript SDK apply (effect create) | a create effect that omits the fields gets the declared defaults | `{"lit":"KRW","other":"DRAFT","actor":true,"now":true}` | `{"lit":"USD","other":"DRAFT","actor":true,"now":true}` | 0 |
| 50 | require | TypeScript SDK ruleRefusal helper | the SDK helper reads the declared refusal from the result | `{"appCode":"TOO_LONG","message":"Appointment is longer than the room allows"}` | `null` | 0 |
| 51 | require | TypeScript SDK operation / jobs.enqueue | operation: boundary measure | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"TOO_LONG","msg":"Appointment is longer than the room allows"}` | `{"ok":true}` | 2 |
| 52 | default | TypeScript SDK apply (create) | omitted fields are filled by the server | `{"outcome":{"ok":true},"row":{"lit":"KRW","other":"DRAFT","actor":true,"now":true}}` | `{"outcome":{"ok":true},"row":{"lit":"USD","other":"DRAFT","actor":true,"now":true}}` | 1 |
| 53 | preset | TypeScript SDK read | limits at/below the preset pass, above it raise the budget error | `[{"ok":true},{"ok":true},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"}]` | `[{"ok":true},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"}]` | 0 |
| 54 | workflow-when | TypeScript SDK jobs.enqueue | the guarded step runs or is skipped by the one condition | `[{"outcome":{"ok":true},"created":false},{"outcome":{"ok":true},"created":true},{"outcome":{"ok":true},"created":true}]` | `[{"outcome":{"ok":true},"created":false},{"outcome":{"ok":true},"created":false},{"outcome":{"ok":true},"created":true}]` | 1 |
| 55 | require | Python SDK apply / operation / jobs.enqueue | apply: boundary measure (rule_refusal helper fills appCode/msg) | `{"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"TOO_LONG","msg":"Appointment is longer than the room allows"}` | `{"ok":true}` | 4 |
| 56 | effect-when | Python SDK apply | mid input | `{"outcome":{"ok":true},"done":true,"created":true,"second":false}` | `{"outcome":{"ok":true},"done":true,"created":false,"second":false}` | 0 |
| 57 | default | Python SDK apply (create) | omitted fields are filled by the server | `{"outcome":{"ok":true},"row":{"lit":"KRW","other":"DRAFT","actor":true,"now":true}}` | `{"outcome":{"ok":true},"row":{"lit":"USD","other":"DRAFT","actor":true,"now":true}}` | 1 |
| 58 | preset | Python SDK read | limits at/below the preset pass, above it raise the budget error | `[{"ok":true},{"ok":true},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"}]` | `[{"ok":true},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"},{"ok":false,"code":"WIRE.ROWS_EXCEEDED"}]` | 0 |
| 59 | workflow-when | Python SDK jobs.enqueue | the guarded step runs or is skipped by the one condition | `[{"outcome":{"ok":true},"created":false},{"outcome":{"ok":true},"created":true},{"outcome":{"ok":true},"created":true}]` | `[{"outcome":{"ok":true},"created":false},{"outcome":{"ok":true},"created":false},{"outcome":{"ok":true},"created":true}]` | 1 |

