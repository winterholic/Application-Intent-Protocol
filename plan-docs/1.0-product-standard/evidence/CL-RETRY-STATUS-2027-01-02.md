# CL-RETRY: D-8b 제공자 응답 상태로 job 재시도 (2027-01-02)

Branch `cl-retry` (base origin/main `47416c70`). Not pushed. No checklist state changed. Own PG17 cluster on port 55871, removed at the end.
Founder decision D-8 / D-8b: per-integration opt-in status retry. PostgreSQL first, MySQL refused.

## What now exists

`workers.integrations[].retry {statuses, honor_retry_after}` in the service config. A durable job that calls that integration through `ctx.http.call` gets this behaviour:

1. The provider answers a **listed** status. The answer is not journaled as a settled success. The journal row becomes `FAILED {"code":"WIRE.INTEGRATION_RETRY_STATUS","retryableHttp":true}` (same request digest).
2. The Worker call fails with `WIRE.INTEGRATION_RETRY_STATUS`. If the extension does not catch it, the job attempt fails with that code and the host re-queues it under the job policy (`attempts`, `backoff`).
3. The next attempt reopens that journal row and sends the request again under the **same provider `Idempotency-Key`** (the key is derived from the job id and call position, unchanged by a retry).
4. `Retry-After` (delta-seconds or HTTP-date) raises the next wait, up to 300 s. It composes with the job backoff (see "Composition").
5. When attempts run out the run ends `FAILED` with error code `WIRE.INTEGRATION_RETRY_STATUS`.

An integration without `retry` is untouched: same journal rows, same codes, same digests, same config interpretation (asserted byte-for-byte, see tests).

## Choices (recorded per the standing founder instruction)

| Question | Choice | Why |
|---|---|---|
| Allowed statuses | `408 425 429 500 502 503 504`, distinct, non-empty | The transient set the brief named. Anything else is a normal answer the extension can read. |
| `honor_retry_after` default | **true** | Asking for `retry` on 429/503 means the operator wants the provider's wait respected. `false` is the explicit opt-out. |
| Cap on an honoured `Retry-After` | **300 s, fixed, no config key** | Safe and small surface. A larger value is **cut** to 300 s, not refused (a provider cannot break the job by sending a big number). `ctx.retryLater`'s 1 h limit for app-requested waits is unchanged. |
| Config error code | existing `INTEGRATION_CONFIG` | Bad `retry` is an integration config error like the neighbouring keys. Preflight and `serve` use one function, so they say the same words (tested). |
| Wire code | new `WIRE.INTEGRATION_RETRY_STATUS` (class Availability, retry `later`) | No existing code fits: `WIRE.RETRY_LATER` means the extension asked, `WIRE.DELIVERY_FAILED` is the webhook path, `WIRE.INTEGRATION_RATE_LIMITED` is the local limiter. Registered in `wire_codes.rs`, `spec/wire-errors.md`; the 1.0 frozen fixture is additive-only and untouched. |
| Fingerprint / job digest | `retry` is **not** part of either | Changing a retry policy must not make a queued job `WIRE.IMPLEMENTATION_CHANGED` or change which journal row a call reopens (tested: fingerprint unchanged). |
| Stream endpoints | `retry` refused | A stream has no settled-answer journal to mark. `INTEGRATION_CONFIG`. |
| MySQL / MariaDB | **refused** at preflight and at `serve` with new operator code `INTEGRATION_RETRY_UNSUPPORTED` | The MySQL job effect journal has no retryable marker. Refusing is safer than starting with the key silently ignored. New Section `config.integration_retry` in `preflight.rs`. |
| Worker API | no new API, `ctx.http.call` result shape unchanged | The code surfaces as an ordinary refusal of the call (`err.code`). |

## Composition with Dot's job backoff

`BackoffPolicy::raise_to_hint(attempt, hint_ms)` (`job_backoff.rs`) returns an explicit wait only when `hint_ms > 0` and either the hint exceeds the worst-case wait the policy would give this attempt, or jitter is `Full` (a random wait in `[0, cap]` could fall below the provider's request). Otherwise the policy's own delay is kept. So the hint **never shortens** the policy wait and never replaces it when the policy already waits longer. An explicit wait extends the run deadline by the excess, the same as `retryLater`. `ctx.retryLater(afterMs)` from the extension keeps precedence over the provider hint.

## Crash safety

- The journal row is `PENDING` before the request leaves. A crash or a lost response between request and journal write leaves `PENDING`; the next attempt sees the unresolved effect and the job ends `UNKNOWN` / `WIRE.EFFECT_UNKNOWN`, exactly as before. The retry path is taken only **after** the response was read and the marker was written. Tested for a lost response (scenario 9).
- **NOT_RUN:** process-kill fault injection between the response and the journal write. Only the lost-response path is covered by a test; that the marker write is a single statement after the response is read is from code reading (`확인 필요` for a kill test).

## Known limits

- **Idempotency is the provider's.** The same key is resent. If the provider ignores `Idempotency-Key` and had already applied the charge before answering 5xx, a retry can repeat the side effect. `retry` on a non-idempotent provider is the operator's decision. Documented in `product/MANAGED-EXECUTION.md`.
- **Nested child jobs** (`ctx.jobs` step): the child's own journal row is terminal `FAILED`; the child is not retried by this mechanism. The Worker passes the code through only when the uncaught error is the latest refused `http` op of the extension itself, so a child failure that carries this code does not retry the parent by mistake.
- Workers: the mechanism is in the shared Worker host library; both Node and Python proofs ran.

## Hot-file edits (exact places)

- `engine/aip-transport/src/durable.rs`: `retryable()` (+ doc), `retryable_http_journal_result` allowed list and its unit-test list, the `http` branch of effect dispatch (`call_durable`, `keep_retry_wait`), `Host` struct (`retry_wait_ms`) in both `Host {..}` literals, `Host::call` error mapping, run-attempt `retry_after_ms` computation (`raise_to_hint`).
- `crates/aip-service/src/lib.rs`: `mod integration_retry;`, `IntegrationConfig.retry`, `integration_shape_problem`, `build_broker_with_webhooks` (`.with_status_retry`), `retry: None` in 3 test literals.
- New logic lives in new files: `crates/aip-execution/src/integrations/status_retry.rs`, `crates/aip-service/src/integration_retry.rs`.
- `engine/aip-transport/src/relational_jobs.rs` (shared by both adapters): `RETRY_STATUS_CODE`, `http_effect_outcome` arm.
- `engine/aip-worker/src/{lib,write}.rs`: `Poison.retry_status`, `retry_status_passed_on`, `retry_status_message`, `retry_status_wait_ms`.
- Generated: `spec/wire-errors.md` (`AIP_UPDATE_GOLDEN=1`), `product/CONFIG-INTERPRETATION.md` (`AIP_BLESS_CONFIG_LAW=1`, one added row).

## Verification (all `-j 2`, `CARGO_TARGET_DIR=/Volumes/Backup/projects/aip/cl/target-jobnet`, own PG 55871)

| Command | Result |
|---|---|
| `cargo test -p aip-execution --no-fail-fast` | 41 targets, 557 passed, 0 failed (first run: `rag_pg_store` `postgres_store_reports_incompatible_chunk_metadata_without_panicking` failed once with `Storage` while tests ran in parallel against one DB; 3 reruns of that target and the full `--no-fail-fast` rerun passed; unrelated to this change, cause not investigated, `확인 필요`) |
| `cargo test -p aip-execution --test integrations_status_retry` | 4 passed (hints 7000 / None / 300000, HTTP-date, unlisted, `call`/`call_as` unchanged, validation) |
| `cargo test -p aip-service --lib --test jobs_cli --test job_effects_cli --test job_unknown_guarantee_cli --test jobs_outbox_cli --test job_compensation_cli` | lib 199, job_compensation_cli 15, job_effects_cli 3, job_unknown_guarantee_cli 5, jobs_cli 1, jobs_outbox_cli 2: all passed |
| `cargo test -p aip-service --features mysql --test integration_retry_mysql_refusal --test privacy_mysql_refusal` | 1 + 1 passed (MySQL start refused with `INTEGRATION_RETRY_UNSUPPORTED`; same file without `retry` gets past that check) |
| spike-v6: `cargo test --no-fail-fast --lib --test job_retry --test job_backoff --test workflow_jobs --test job_status_retry --test job_breaker --test wire_codes --test client_codes --test egress_limit --test outbound_webhook` | lib 285, job_retry 1, job_backoff 1, workflow_jobs 6, **job_status_retry 1** (real Node + real Python Workers, 9 scenarios each), job_breaker 2, wire_codes 14, client_codes 9, egress_limit 5, outbound_webhook 1: all passed |
| `cd engine/aip-worker && cargo test --lib` | 128 passed, 1 ignored (includes 2 new tests) |
| `cargo test -p aip-cli --test error_codes --test codes --test preflight --test contract_golden --test reference_docs --test help_commands` | 6 + 11 + 16 + 4 + 1 + 3 passed (preflight includes the new MySQL refusal and serve/preflight same-code test) |
| `cargo test -p aip-service --lib interpretation` with `AIP_BLESS_CONFIG_LAW=1`, then `documentation_matches_registry` | 14 passed (config law) |
| `node --test product/tests/wire-error-retry-parity.test.mjs` | 8 passed (`retryable()` codes are `later`; 1.0 fixture only grows) |
| `cargo check -p aip-service -p aip-cli --features mysql --tests` | Finished, 0 errors (one pre-existing dead-code warning in `job_unknown_guarantee_cli`) |
| `cargo clippy -p aip-execution -p aip-service --tests`, spike-v6 `cargo clippy --tests`, aip-worker `cargo clippy --tests` | exit 0, no warning in touched code (two `type_complexity` warnings in the new spike test were fixed with a `Seen` alias) |
| `rustfmt --check` (edition and `rustfmt.toml` per crate) on the new files, `durable.rs`, `wire_codes.rs`, worker `lib.rs`/`write.rs`, `relational_jobs.rs`, `integrations.rs`, `preflight.rs`, `aip-cli/tests/preflight.rs` | clean. `crates/aip-service/src/lib.rs` still reports the `mod principal_links;` order, which is in HEAD (not from this change); left as is. |

### What `job_status_retry` proves (Node and Python, local fake TCP provider)

1. 429 + `Retry-After: 2`, then 200: 2 provider requests, same `Idempotency-Key`, gap >= 1.9 s, state `QUEUED` between attempts with run error = the code and the journal `FAILED` marker, final `SUCCEEDED` on attempt 2.
2. 503 without the header: quick retry under the job backoff (< 1.8 s).
3. `honor_retry_after: false` ignores the header.
4. `Retry-After` as an HTTP-date about 3 s ahead: gap >= 1.5 s.
5. 503 every time: `FAILED` after attempt 3, error code `WIRE.INTEGRATION_RETRY_STATUS`, 3 requests, one key.
6. Unlisted 500: `SUCCEEDED`, journal `{"status":500,"body":{},"retryAfterSeconds":null}`.
7. No `retry`, 429 + `Retry-After: 2`: one request, journal byte-identical to before `{"status":429,"body":{},"retryAfterSeconds":2}`.
8. An extension that catches the error: its own output, no retry, the marker stays.
9. Lost response: `UNKNOWN`, `WIRE.EFFECT_UNKNOWN`, one request.

Mutation checks (each change reverted and the file restored): disabling `raise_to_hint` made the test fail with "Retry-After: 2 was not honoured: 288ms"; removing the code from `retryable()` made it fail with "no QUEUED state between the attempts".

## NOT_RUN

- A live MySQL server (only the refusal is tested, and `cargo check --features mysql --tests`).
- The whole workspace test suite and the release gate (forbidden by the brief).
- Process-kill fault injection (see Crash safety).
- A real third-party provider (the fake provider is a local TCP server).

## Remaining gaps and decisions

- MySQL support needs a retryable marker in the MySQL effect journal; not done, refused by design.
- A nested child job step does not get this retry (limit above). Candidate follow-up if needed.
- `honor_retry_after` ceiling (300 s) is fixed. A config key would be additive later.
