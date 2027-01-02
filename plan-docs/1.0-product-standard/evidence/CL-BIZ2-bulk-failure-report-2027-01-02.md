# CL-BIZ2 bulk failure report and workflow `step.failures` (founder decision D-4 A, audit 2. BIZ-02) — 2027-01-02

Branch `cl-biz2` on origin/main `ab294f49`. Implements [D-4 A](NEXT-AREAS-founder-decisions-2027-01-02.md): a sync bulk `apply` stays all-or-nothing, and a refused request can list every failed target at once. A `failure collect` workflow fan-out can list its failed items. Nothing here changes a checklist state.

## Product outcome

1. **Request option `report: "all"`** on the public `/apply` (direct `Lot.ship`-style transition with `expose apply … { target id|where; bulk maxRows N }`).
   - Without it, the request and the response are byte-identical to before. The journal, the roll-back, the row locks and the idempotency rules do not change.
   - With it, the request runs one full evaluation pass over the locked rows. A refusal is still one rolled-back transaction with no idempotency record, but the body carries `failures: [{target, code[, appCode]}]` next to the ordinary top-level `code`/`appCode`/`msg`.
   - The top-level answer is exactly what the same request returns without the option (first refused row in id order, else `WIRE.MISSING_TARGET` with the count).
2. **`step.failures`** in a `failure collect` workflow: a `List<Text>` of `"<item index>:<code>"` entries (`"3:WIRE.RULE_REFUSED:NOT_READY"` for a declared refusal), readable wherever `step.failed` / `step.field` are readable. It exists only where it is read: the fact carries `"failures": true` only for that read, so every definition that does not use it keeps identical facts and digests.
3. **SDKs**: TypeScript `report?: "all"` on `ApplyRequest`, typed `failures` on the failure variant of `ApplyResult`, helper `bulkFailures(result)` + `BulkFailure`. Python `bulk_failures(result)`, `BulkFailure`, `WriteFailure.failures`, and `"report": NotRequired[Literal["all"]]` in every generated `…ApplyInput`.
4. **MySQL**: implemented through the same shared code (`spike_v3_write::report`), compile-checked only. Live MySQL was NOT run.

## Design gate (docs/PRINCIPLES.md §4)

1. Realises "the server's final authority and the caller's cheap correction" for batch work: one round trip shows everything to fix. Tension with "no partial writes / one intent, one transaction": none, because `partial` is not introduced. `report` never changes what commits.
2. The caller's expressible range widens by exactly one opt-in key, with one value (`"all"`). No new target syntax, no per-row choice.
3. The application developer writes nothing: no new declaration, no sidecar, no worker code. Workflow authors gain a readable `step.failures` in an existing construct.
4. Server authority is unchanged. The caller sends only the key; the server decides visibility and authorization per row, and each listed code equals what a single-target call returns (tested per target). The list reveals nothing a sequence of single-target calls would not, so there is no new existence oracle (see Security below).
5. Plain JSON key and plain list; the TS/Python helpers are thin validators in the style of `ruleRefusal`/`rule_refusal`.
6. One way to do it: `report: "all"` is the only mode (`"first"`, `true`, arrays, null are `WIRE.BAD_VALUE`). No second option name, no `partial`.
7. The only new mechanism is a list carried on the existing refusal; no new IR or compile stage. The workflow read is one additional `Source` variant in the existing fact grammar.
8. The founder decided D-4 A. The shapes below were chosen by the standing instruction (recommended option that fits PRINCIPLES.md) and are recorded here; none is an Open item in `docs/DECISIONS.md`.

## Decisions taken (recorded per standing instruction)

| # | Decision | Reason |
|---|---|---|
| 1 | `report` is a sibling key of `apply/target/values/expect/input` in the `/apply` request object, value `"all"` only. | Same place as the other request keys; no new route; keeps one spelling. |
| 2 | Honoured only on the public direct `/apply` (`Knobs.report_failures`). Inside `atomic` bundles, compose, write extensions and job `ctx.apply` it stays `WIRE.UNKNOWN_KEY`. | A bundle is one intent across operations; a per-operation list has no agreed shape. Extensions must not learn row-level facts. |
| 3 | Top-level `code`/`appCode`/`msg` equal the no-option answer; `failures` is purely additive. | An unchanged client reads the same answer; the option is safe to add to a request at any time. |
| 4 | Entry = `{target, code}` (+ `appCode` only for `WIRE.RULE_REFUSED`). Order: the refused rows in the order the database judged them (`ORDER BY id`), then the targets nobody answered for in ascending id order (F5, superseding the first draft's single id sort). Truncated to `bulk maxRows` (the ids list is already bounded by it). | Bounded by the existing cap (no new limit constant); `failures[0]` is always the row the top-level answer is about. |
| 5 | Hidden and nonexistent targets are both `WIRE.MISSING_TARGET` with no message. `allow` failure on a visible row is `WIRE.FORBIDDEN` (code only). Declared refusal names (BIZ-03) appear only after `allow` and `from` pass; a `from` failure is `WIRE.INVALID_STATE`. | Exactly the order the single-target path already uses, so the list equals per-target answers. |
| 6 | Whole-request refusals (`BAD_REQUEST`, `BULK_LIMIT`, `DUPLICATE_TARGET`, `NOT_SAME_SCOPE`, delegation/consent, effects, commit checks) carry no list. | They are not about a target. |
| 7 | `report` is part of the journaled request, so the same key with and without it is `WIRE.IDEMPOTENCY_MISMATCH`; a refusal still keeps no idempotency record. | Existing idempotency rule, unchanged. |
| 8 | Carrier inside the engine (hardened in F3): the list rides on `Reject.msg` as `MARK nonce MARK json`; the transport `err()` (and the MySQL `err()`) calls `report::split`, which accepts it only with this process's random nonce and a well-formed list (JSON array of 1..=10 000 `{target, code[, appCode]}`, `code` in FORBIDDEN / INVALID_STATE / RULE_REFUSED / MISSING_TARGET, `appCode` only on RULE_REFUSED and name-shaped). Anything else returns `None` and the message is left untouched (no truncation). | `Reject { code, msg }` is shared by every layer; adding a field would touch each constructor in hot files. |
| 9 | No new wire or client code; only the prose of `WIRE.MISSING_TARGET`, `WIRE.INVALID_STATE`, `WIRE.RULE_REFUSED` changed. | Prefer reuse. |
| 10 | Workflow syntax: no new keyword. `step.failures`, valid only on an `each` step of a `failure collect` workflow (otherwise `DEF.UNSUPPORTED`; runtime also fails closed). A child output literally named `failures` keeps its old meaning. | Minimal shape, beside `step.failed`/`step.succeeded`. |
| 11 | Entry text `"<idx>:<code>[:<APPCODE>]"`; the name is taken only from the exact stored form `WIRE.RULE_REFUSED NAME`; a recorded code of `WIRE.` shape is kept; a missing or malformed one is `WIRE.JOB_FAILED`; an externally cancelled item is `"<idx>:CANCELLED"` and an item that never ran `"<idx>:SKIPPED"` (F4). | Text list fits the existing `List<Text>` type (no list-of-object type exists in workflow outputs). Free text never leaks. |
| 12 | Generated Python helper signatures are unchanged; only the generated `…ApplyInput` request type gains `report`. | An existing codegen test pins the exact helper signature (`expr_arith_codegen`), and a keyword on every helper would change every Python binding's bytes. |

## Review follow-up (supervisor F1–F5, 2027-01-02)

- **F1 scope.** The list is the judgment stage only: `allow` (`FORBIDDEN`), `from` (`INVALID_STATE`), declared `require` (`RULE_REFUSED`) and missing/hidden targets. An optimistic-concurrency conflict from a stale `expect` is found after the judgment and stays a single `WIRE.CONFLICT` (not listed). `expect` was not moved into `judge`. Documented in `product/SDK.md`.
- **F2 `where`.** `report: "all"` with a `where` target is refused with the existing `WIRE.BAD_REQUEST` (no new code), in `apply_input` (shared by PostgreSQL and MySQL). The same `where` request without the option is unchanged. PostgreSQL test step 8 (no receipt kept, plain answer `RULE_REFUSED`) and the native test (`ids`-only fixture now also allows `where`).
- **F3 carrier.** See decision 8. A caller-echoed string is tested at three levels: unit tests (`report_tests.rs`: wrong/absent nonce, empty array, bad shape, unlisted code, stray `appCode`, extra key, over-cap), and the PostgreSQL test step 8b, where an unknown request key containing `\u{1e}` and a forged list is quoted back in `WIRE.UNKNOWN_KEY` and the message stays whole with no `failures` field, with and without the option. Deviation: `split` does not take an "enabled" flag, because `err()` is a shared function without the request in hand. The random per-process nonce gives the same guarantee, since only an enabled `Failures` can build a suffix.
- **F4.** `step.failures` on a step without `each` is now `DEF.UNSUPPORTED` (as documented), unless the child has an output named `failures` (old meaning). No existing wire code means "item cancelled" (`WIRE.CANCELLATION_UNCONFIRMED` is an unresolved-effect code and `WIRE.STREAM_CANCELLED` is stream-only), and adding one was avoided, so cancelled and never-run items are listed by state word (`n:CANCELLED`, `n:SKIPPED`), not as `WIRE.JOB_FAILED`. The name in an entry is parsed from the exact stored form only.
- **F5.** See decision 4. The MySQL judgment also reads `ORDER BY id` and uses the same `Failures`, so both adapters behave alike; MySQL itself was not run.

## Security review notes

- No oracle (refused rows before missing ones reveals nothing: a hidden row is never a refused row): a caller who fails `allow` on every row gets `FORBIDDEN`/`MISSING_TARGET` entries only; tests assert that `NOT_READY`/`INVALID_STATE` never appear for them (PostgreSQL test, unauthorized user and anonymous caller; native test with a second owner). Hidden and absent targets produce identical entries.
- A declared refusal appears in the list only for rows that passed `allow` and `from`, as in BIZ-03.
- Size: entries are bounded by `bulk maxRows`; one over the cap is `WIRE.BULK_LIMIT` with no list (tested at cap and cap+1).
- Concurrency: locks are taken as before (`ORDER BY id FOR UPDATE`); the option adds no locking. Six rounds of overlapping bulk requests: exactly one wins, the loser lists the rows the winner took.
- The control-character carrier cannot come from a caller: messages are built from fixed texts and ids, and only the public `/apply` with `report_failures` reads it back.

## Verification actually run

Environment: own PostgreSQL 17 on port 55831 (deleted at the end), `-j 2`, `TMPDIR=/Volumes/Backup/projects/aip/cl/tmp/biz2`, machine load stayed under 17.

New tests:
- `spikes/spike-v6-transport`: `cargo test --test bulk_failure_report` 1/1 on real PostgreSQL. It covers both an `Id` wire pair (decimal string, safe number) and a UUID domain (`invoices`, cap 3): all-pass (byte-identical success), one failure, several failures (each listed code equals the single-target call), mixed hidden/visible, unauthorized caller and anonymous caller, cap edge (8 ok, 9 `BULK_LIMIT`), option shape (`BAD_VALUE`; `UNKNOWN_KEY` inside `atomic`; duplicate ids), `where` target, idempotent replay and mismatch, rollback and no journal row, and 6 rounds of concurrent overlapping requests.
- `spikes/spike-v3-write` lib: `report::tests` 7/7.
- `crates/aip-execution`: lib `workflow` filter 41/41 (3 new planner tests); `--test workflow_store` 9/9 (new `collected_failures_survive_a_restart_and_reach_the_parent_result`: item errors written by one connection, planned and finished by another, result stored in the parent).
- `spikes/spike-v1-fixture`: full `cargo test` 72 binaries, 414 passed, 0 failed (new `tests/workflow_failures.rs` 4/4: marker only where read; failFast refused; feeds a later step; child output named `failures` keeps the old meaning).
- TypeScript: `node --test product/tests/sdk-bulk-failures.test.ts` 3/3 (mock transport, type cases checked with `tsc --strict`: only the Node type-declaration errors of this machine remain). Python: `python3 -m unittest product.tests.python_sdk_bulk_failures_test` 2/2; `product.tests.python_sdk_test` 174/174. `node --test product/tests/sdk-parity-matrix.test.mjs` 6/6 (new `bulk-failures` row).
- Real service (`aip` debug binary, PostgreSQL): `node --test product/tests/manual/ordinary-bulk-failure-report-native.test.mjs` 2/2. Bulk apply through `/apply`, the generated TypeScript client (`bulkFailures`) and the Python client (`bulk_failures`, generated `ApplyInput`). Workflow `gateAll` (`failure collect`, five items) returns `["1:WIRE.RULE_REFUSED:NOT_READY","2:WIRE.EXTENSION_REJECTED","3:WIRE.RULE_REFUSED:NOT_READY"]`, and the same list after a SIGKILL restart of the finished run and after a SIGKILL in the middle of a running workflow.

Regression:
- `aip-cli`: `--test codes` 11/11, `--test contract_golden` 4/4, `--test reference_docs` 1/1 after `AIP_UPDATE_GOLDEN=1` (only `spec/definition-syntax.md` and `spec/wire-errors.md` changed).
- `spikes/spike-v6-transport`: `--lib` 258/258, `--test wire_codes` 14/14, `--test client_codes` 9/9; after the F1-F5 follow-up `--lib` is 260/260. (The new unit tests live in `report_tests.rs` because the wire-code scan reads every non-`*_tests.rs` source under `engine/aip-write/src`.)
- `spikes/spike-v3-write`: `--no-fail-fast` 66 binaries, 185 passed, 2 failed (after the follow-up). Both failures are pre-existing at `ab294f49` (re-run on a clean worktree of that commit): lib `assignment_range_tests::early_external_copy_guard_requires_provably_row_independent_allow`, and `json_filter_presence` (`CREATE SCHEMA` error).
- `spikes/spike-v5-sdk` with a temporary symlink to an existing `node_modules` (removed afterwards): 44 binaries, 142 passed, 2 failed. Both are not caused by this change: `expr_arith_codegen::python_helper_takes_the_declared_input_as_a_keyword_and_sends_it` asserts `!contains("input")` on a binding whose apply helpers already contain `_generated_input_object` at `ab294f49`, and `expr_refs_codegen` copies `generic.ts` to a temp dir where its relative import cannot resolve.
- `product/tests/sdk-contract-semantics.test.mjs` 5/5 and `sdk-accounts-types.test.mjs` 9/9 (tsc via a temporary symlink, removed); `ordinary-rule-refusal-native.test.mjs` 2/2 and `rule-refusal-sidecar.test.mjs` 3/3 with the new binding.
- `cargo check -p aip-migrate -p aip-service --all-targets` ok (MySQL write path compiles). `cargo clippy --all-targets` on `aip-execution`, `aip-migrate`, `aip-cli`, `spike-v3-write`, `spike-v6-transport`, `spike-v1-fixture`: no finding in a touched file. `rustfmt --check` clean on the new files; in hot files the changed hunks are formatted (pre-existing unformatted code elsewhere in those files is untouched).

## NOT_RUN

- Live MySQL (`AIP_TEST_MYSQL_URL` is not available): the MySQL twin of `judge`/`apply_op` compiles and shares `report.rs`, but no MySQL request, concurrency or restart proof exists. Treat MySQL `report: "all"` as implemented-unproven.
- Full workspace suite, release gate, browser, external providers.
- The two spike-v5-sdk tests and two spike-v3-write tests named above fail at the base commit and were left alone.

## Files

New: `engine/aip-write/src/report.rs`, `report_tests.rs`; `spikes/spike-v6-transport/tests/bulk_failure_report.rs`; `spikes/spike-v1-fixture/tests/workflow_failures.rs`; `product/tests/sdk-bulk-failures.test.ts`, `python_sdk_bulk_failures_test.py`, `manual/ordinary-bulk-failure-report-native.test.mjs`, `fixtures/ordinary-bulk-failure-report/app.aip`.
Hot files touched (minimal hunks): `engine/aip-write/src/lib.rs` (`Knobs`, `ApplyInput`, `apply_input`, `apply_op`, `judge`), `engine/aip-transport/src/lib.rs` (`err`, `public_write_preflight`, `prepare_apply_attempt`), `engine/aip-definition/src/sema.rs` (`WorkflowStepTypes.collect`, `workflow_binding`), `engine/aip-codegen/src/python.rs` (one `ApplyInput` field).
Other: `crates/aip-execution/src/workflow.rs`, `workflow_when.rs`, `crates/aip-migrate/src/mysql_write.rs`, `engine/aip-definition/src/syntax_card.rs`, `engine/aip-transport/src/wire_codes.rs`, `spec/definition-syntax.md`, `spec/wire-errors.md`, `product/SDK.md`, `product/MANAGED-EXECUTION.md`, `product/sdk/{index.ts,engine/generic.ts,transport/request-id.ts}`, `product/python/aip_sdk/__init__.py`, `product/tests/sdk-parity-matrix.json`, `tools/verify.sh`.
