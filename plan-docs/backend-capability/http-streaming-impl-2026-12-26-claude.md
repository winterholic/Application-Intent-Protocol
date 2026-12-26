# HTTP-05 / HTTP-04 / RT-11 implementation evidence (2026-12-26, claude)

Design record: `plan-docs/decisions/HTTP-05-streaming-operation-2026-12-26-claude.md`. No ledger, checklist, register, README or STATUS file was edited; all three IDs stay IN_PROGRESS. Source SHAs on main (in order): `cb9afffe` compiler, `c4da6fc9` worker boundary, `d4c103aa` transport, `c90bfcd8` TS SDK, `c3c62e0e` Python SDK, `2b8c158b` outbound broker, `3a3d2b85` outbound host and journal, `fd1bc694` model call, `9ac73710` docs and CI step, `c1ed6acf` clippy fix.

## What was executed
Environment: local PostgreSQL 17 cluster, Node and Python workers (Linux Bubblewrap only in CI), synthetic loopback providers. All commands below passed on the final source.

| Layer | Command | Result |
| --- | --- | --- |
| Compiler, five authoring forms | `cargo test --locked --test stream_operation` (spike-v1-fixture) | 4 passed |
| Worker boundary | `cargo test --locked --test stream` (spike-v4-worker) | 9 passed |
| Transport, real PG, Node+Python | `cargo test --locked --test operation_stream` (spike-v6-transport) | `test result: ok. 21 passed; 0 failed` |
| Outbound broker | `cargo test -p aip-execution --locked --test integrations_stream` | 9 passed |
| Model adapter, budget math | `cargo test -p aip-execution --locked --lib integrations::model` | 4 passed |
| Service configuration | `cargo test -p aip-service --locked --lib model` / `integration` | model + stream shape tests passed |
| Startup validation | `cargo test --locked --lib stream_access` (spike-v6-transport) | 1 passed; lib total 201 |
| TS SDK | `node --test spikes/spike-v5-sdk/client/operation-stream.test.ts` | 10 passed |
| Python SDK | `python3 -m unittest product.tests.python_sdk_operation_stream_test` | 9 passed |
| Codegen | `cargo test --locked --test stream_codegen` (spike-v5-sdk) | 3 passed |
| Registries | `cargo test --locked --test wire_codes`, `--test client_codes` | passed, `spec/wire-errors.md` and `spec/client-errors.md` regenerated |
| Clippy | the `tools/verify.sh` clippy commands for the workspace and the four spike crates | no findings |

Behaviours covered by `operation_stream` (each in Node and Python where the extension runs): ordered chunks with one terminal frame; refusals before the first byte (contract, auth, accept header, input, policy, capacity); failure frames after delivered chunks (limit, invalid chunk, refusal, crash); client disconnect cancels the worker and frees its slot; revoke mid-stream ends with `error`; slow reader pacing then cancel; 1000 steady chunks; capability catalog lifetime `stream`; outbound relay with journal `SUCCEEDED`, replay refusal, mismatch refusal; provider cut = `UNKNOWN` and never resent; disconnect and revoke close the provider request; slow caller paces the provider; undeclared outbound access and chunk-contract violations refused; certain not-sent outcome (`FAILED`/`not_sent`) allows the same key again; model typed text and provider usage accounting; budget reserved before the call and refused when spent (provider not contacted, row `FAILED`/`budget`); provider without usage charged the whole reservation; data-scope violations (system role, oversize input, extra keys, raised token cap) never reach the provider or the budget; cancelled model call keeps its reservation and closes the provider connection; provider error frame ends `UNKNOWN`.

## Linux CI
- `worker-jobs-linux.yml` run `51937834525` on `1bbf0be3`: the new step "Run streaming operations, outbound streams and model calls with Node and Python workers" (spike-v1 `stream_operation`, spike-v4 `stream`, spike-v5 `stream_codegen`, spike-v6 `operation_stream`, aip-execution `integrations_stream` and `integrations::model`) completed with success. The run's overall conclusion was failure from two steps not touched by this work: "Run workflow signal SDK tests with Node and Python" (`Python codegen verification requires mypy or uv`) and the `mysql-managed-workers` job (`Linux worker cannot mount a broad host directory: /tmp` in `nested_launch_failure_is_retried_once...`).
- `focused-recovery.yml` run `51936466834` on `6a4873ea`: success (includes the TS stream node test and the Python stream unittest).
- `verify.yml` run `51937755856` on `c1ed6acf`: failure, but only clippy `explicit_counter_loop` in `crates/aip-execution/src/workflow.rs:499` (another change, fixed upstream by `d30df7bb`); an earlier run `51936442539` (`9ac73710`) had failed on `too many arguments (8/7)` in this work's `stream_effects::settle` and `model_usage::settle`, fixed in `c1ed6acf`.
- `verify.yml` run `51939584169` on `1d15c733`: failure. Clippy and every engine test that includes this work passed; the failing verifier steps were `rust engine tests: spike-v6-transport` (the `wire_codes` test `no_code_is_written_without_its_area` reported the literals `KEY_CANARY` and `UNSETTLED` from OPS-07 `job_spans.rs` tests, not from this work) and an isolation unit test `runtime_probe_timeout_keeps_leader_identity_owned_until_cleanup` in `spike-v4-worker`. Because spike-v6 stopped at that wire_codes failure in its test run, a fully green `verify.yml` for this work is not recorded; the stream suites themselves are proven by the worker-jobs run above.

## Not achieved or still open
- RT-11: no real provider was contacted. The adapter speaks the chat-completions event format and is proven only against the local synthetic provider; a real-provider proof (with a real key, in an environment where cost is approved) remains.
- MySQL: stream, `/operation`, journal and ledger are PostgreSQL only; the MySQL route answers `WIRE.ADAPTER_UNSUPPORTED`.
- WebSocket wire for streams, resume of an interrupted stream, per-session (token) budgets, and `ctx.http.stream` inside durable jobs were not built (job progress uses `ctx.events.publish` and `client.events.watch`).
- Stream server options are code defaults, not service configuration keys.
- Budget and journal owner is the actor id.
