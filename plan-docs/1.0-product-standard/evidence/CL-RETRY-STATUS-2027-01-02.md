# CL-RETRY: D-8b 제공자 응답 상태로 job 재시도 (2027-01-02)

Branch `cl-retry` (base origin/main `47416c70`). Not pushed. No checklist state changed. Own PG17 cluster on port 55871, removed at the end.
Founder decision D-8 / D-8b: per-integration opt-in status retry. PostgreSQL first, MySQL refused.

This file records the first implementation and, in the section "Review round 1" below, the eight changes made after an independent review. Where the two disagree, the review round wins (the allowed statuses, the jitter rule and the nested-child behaviour changed).

## What now exists

`workers.integrations[].retry {statuses, honor_retry_after}` in the service config. A durable job that calls that integration through `ctx.http.call` gets this behaviour:

1. The provider answers a **listed** status (the decision uses the status line and headers only; the body is never read). The answer is not journaled as a settled success. The journal row becomes `FAILED {"code":"WIRE.INTEGRATION_RETRY_STATUS","retryableHttp":true}` (same request digest).
2. The Worker call fails with `WIRE.INTEGRATION_RETRY_STATUS`. If the extension does not catch it, the job attempt fails with that code and the host re-queues it under the job policy (`attempts`, `backoff`).
3. The next attempt reopens that journal row and sends the request again under the **same provider `Idempotency-Key`** (the key is derived from the job id and call position, unchanged by a retry).
4. `Retry-After` (delta-seconds or HTTP-date) raises the next wait, up to 300 s. It composes with the job backoff (see "Composition").
5. When attempts run out the run ends `FAILED` with error code `WIRE.INTEGRATION_RETRY_STATUS`.

An integration without `retry` is untouched: same journal rows, same codes, same digests, same config interpretation (asserted byte-for-byte, see tests).

## Choices (recorded per the standing founder instruction)

| Question | Choice | Why |
|---|---|---|
| Allowed statuses | **`425 429 503`** only (review round 1, item 2), distinct, non-empty | First version allowed `408 425 429 500 502 503 504`. 408, 500, 502 and 504 do not say the request was not processed (a gateway can time out after the provider applied it), so they are refused. Anything else is a normal answer the extension can read. |
| `honor_retry_after` default | **true** | Asking for `retry` on 429/503 means the operator wants the provider's wait respected. `false` is the explicit opt-out. |
| Cap on an honoured `Retry-After` | **300 s, fixed, no config key** | Safe and small surface. A larger value is **cut** to 300 s, not refused (a provider cannot break the job by sending a big number). `ctx.retryLater`'s 1 h limit for app-requested waits is unchanged. |
| Config error code | existing `INTEGRATION_CONFIG` | A bad status list, a duplicate, an empty list or `retry` on a stream endpoint is an integration config error like the neighbouring keys; preflight and `serve` use one function, so they say the same words (tested). A status of the wrong type, a misspelt key or a missing `statuses` is refused earlier, when the file is parsed (serde `deny_unknown_fields`), with the general config-load error, not `INTEGRATION_CONFIG`. |
| Wire code | new `WIRE.INTEGRATION_RETRY_STATUS` (class Availability, retry `later`) | No existing code fits: `WIRE.RETRY_LATER` means the extension asked, `WIRE.DELIVERY_FAILED` is the webhook path, `WIRE.INTEGRATION_RATE_LIMITED` is the local limiter. Registered in `wire_codes.rs`, `spec/wire-errors.md`; the 1.0 frozen fixture is additive-only and untouched. |
| Fingerprint / job digest | `retry` is **not** part of either | Changing a retry policy must not make a queued job `WIRE.IMPLEMENTATION_CHANGED` or change which journal row a call reopens (tested: fingerprint unchanged). |
| Stream endpoints | `retry` refused | A stream has no settled-answer journal to mark. `INTEGRATION_CONFIG`. |
| MySQL / MariaDB | **refused** at preflight and at `serve` with new operator code `INTEGRATION_RETRY_UNSUPPORTED` | The MySQL job effect journal has no retryable marker. Refusing is safer than starting with the key silently ignored. New Section `config.integration_retry` in `preflight.rs`. |
| Worker API | no new API, `ctx.http.call` result shape unchanged | The code surfaces as an ordinary refusal of the call (`err.code`). |

## Composition with Dot's job backoff (review round 1, item 4)

The provider's `Retry-After` is a **floor** under the policy's own wait: `wait = GREATEST(hint, policy wait)`. The policy's wait is its worst-case backoff, or with `jitter: full` the one random draw, and the `GREATEST` is evaluated in the same SQL statement that draws it (`Store::retry_after_state_with_hint`, `jobs.rs`; the statement also takes `COALESCE($11, 0)` so no hint is the old statement). The first version turned a full-jitter run into a fixed wait (`raise_to_hint`, removed); now a hint inside the worst case keeps the draw's spread, and the wait is never below the hint. The run deadline grows by `max(0, hint - worst-case backoff)`, as for `retryLater`. With the default policy (no jitter) the same result goes through the existing explicit-wait path only when the hint is above the worst case. `ctx.retryLater(afterMs)` keeps precedence and the hint is then not consulted. If the run deadline cannot fit the ordinary wait, the run ends `FAILED` even with a hint.

## Crash safety

- The journal row is `PENDING` before the request leaves. A crash or a lost response between request and journal write leaves `PENDING`; the next attempt sees the unresolved effect and the job ends `UNKNOWN` / `WIRE.EFFECT_UNKNOWN`, exactly as before. The retry path is taken only **after** the response was read and the marker was written. Tested for a lost response (scenario 9).
- **NOT_RUN:** process-kill fault injection between the response and the journal write. Only the lost-response path is covered by a test; that the marker write is a single statement after the response is read is from code reading (`확인 필요` for a kill test).

## Known limits

- **Idempotency is the provider's.** The same key is resent. If the provider ignores `Idempotency-Key` and had already applied the charge before answering 425, 429 or 503, a retry can repeat the side effect. `retry` on a non-idempotent provider is the operator's decision. Documented in `product/MANAGED-EXECUTION.md`.
- **Nested child jobs** (`ctx.jobs` step), review round 1 item 3: the first version left the parent's `jobs` row terminal, so the parent ended `WIRE.STEP_FAILED` and could not be redriven. Now the parent's `jobs` row gets the marker `{"code":"WIRE.INTEGRATION_RETRY_STATUS","retryableChild":true}` (only for a managed child `job`, and not when an earlier invocation of that step left an unknown outcome), `retryable_nested_journal_result` reopens it, the parent attempt fails with the code and the provider's wait, and the job policy retries it. The child runs again from the start; its settled effects replay from the journal, its http row reopens and resends under the same key. The Worker passes the code through when the uncaught error is the latest refused `http` or `jobs` call of the extension.
- Workers: the mechanism is in the shared Worker host library; both Node and Python proofs ran.

## Review round 1 (independent review, eight points)

| # | Finding | Change |
|---|---|---|
| 1 HIGH | A listed status with a non-JSON, empty or oversized body never reached the retry: `send()` parsed the JSON first. | `Broker::send` takes a `durable` flag; for a listed status on an opted-in endpoint it decides from the status line and headers and drops the body **unread** (no bounded drain: the connection is dropped, which also means a slow body cannot delay the retry). The circuit breaker sees such an answer as it saw a parsed one (failure only for status >= 500). `call_as`/`call` and unlisted statuses are unchanged (an HTML 502 stays `InvalidJsonResponse`). Tests: broker `a_listed_status_is_retried_whatever_its_body_is` (HTML 503, empty-body 429 with `Retry-After`, 4 KiB body over a 1 KiB limit, malformed JSON) and real Workers scenario 10. |
| 2 MED | 408/500/502/504 do not prove not-applied. | `RETRYABLE_STATUSES = [425, 429, 503]`; others refused with `INTEGRATION_CONFIG` (unit, service, preflight/serve tests include 408/500/502/504). Reworded `wire_codes.rs`, `spec/wire-errors.md` (regenerated), `MANAGED-EXECUTION.md`, `OPERATIONS.md`, code comments: retry is safe because the provider idempotency key is reused and these statuses signal the request was not processed; the server cannot verify that; the "provider ignores Idempotency-Key" caveat stays. |
| 3 MED | Nested child: terminal parent row, `WIRE.STEP_FAILED`, not redrivable. | Retry marker for the parent's `jobs` row (see Known limits). Tests: real Workers scenarios 13 (child 429 + `Retry-After: 2`, then 200: parent SUCCEEDED on attempt 2, two requests, one key, gap >= 1.9 s, all journal rows SUCCEEDED) and 14 (nested exhaustion: FAILED attempt 3 with the code); a real-runtime Worker test `spikes/spike-v4-worker/tests/job_status_retry.rs` (uncaught http and nested jobs carry the code and the wait; caught and caught-then-refused do not); unit tests for marker and reopen rule. Mutation: with the marker turned off, scenario 13 fails (`WIRE.EXTENSION_ERROR`, attempt 1). |
| 4 MED | Full jitter replaced by a fixed wait. | See Composition. Test `a_provider_hint_is_a_floor_under_the_wait_including_a_full_jitter_draw` (PostgreSQL, 24 runs with `jitter: full`: wait never below the hint, draw above the hint and below the cap both observed) and real Workers scenario 12. |
| 5 LOW | Undocumented scope. | `MANAGED-EXECUTION.md`: non-job callers (mail, operator lookups, the synchronous path) still receive the normal 429/503 response; an extension that catches the error and calls again **in the same attempt** reopens the row and resends at once, ignoring `Retry-After`, bounded by the call budget and attempt deadline. |
| 6 LOW | `Host::retry_wait_ms` could leak into a later call. | `Host::call` clears the slot at the start of every call; the wait is set only in the branch that returns the retry status. |
| 7 LOW | CI, limits table, evidence wording. | `integration_retry_mysql_refusal` added to `.github/workflows/database-contracts.yml` next to `privacy_mysql_refusal` (not triggered); `INTEGRATION_RETRY_UNSUPPORTED` row in `product/LIMITS.md`; config-error wording corrected in the Choices table. |
| 8 LOW | Missing tests. | Multiple `Retry-After` headers and a past HTTP-date (real Workers scenario 11, broker tests); run-deadline with a hint (PostgreSQL test: a hint cannot rescue a retry whose ordinary wait does not fit, and the deadline extension equals hint minus worst case). |

Other effects of these changes: `RetryTiming` gained `hint_ms`; `Store::retry_after_state_with_backoff` is now a wrapper over `retry_after_state_with_hint`; `settle_stopped_run` and `settle_attempt` take one more parameter (`retry_hint_ms`), and the four early-exit `settle_stopped_run` calls in `durable.rs` pass `None`.

## Hot-file edits (exact places)

- `engine/aip-transport/src/durable.rs`: `retryable()` (+ doc), `retryable_http_journal_result` allowed list and its unit-test list, the `http` branch of effect dispatch (`call_durable`, `keep_retry_wait`), `Host` struct (`retry_wait_ms`) in both `Host {..}` literals, `Host::call` (clears the wait, maps the error), run-attempt `retry_hint_ms` (no longer composed there), `settle_stopped_run`/`settle_attempt` signatures and the `retry_after_state_with_hint` call, `retryable_nested_journal_result` and `nested_retry_marker`, and the marker branch of the nested `jobs` dispatch.
- `crates/aip-service/src/lib.rs`: `mod integration_retry;`, `IntegrationConfig.retry`, `integration_shape_problem`, `build_broker_with_webhooks` (`.with_status_retry`), `retry: None` in 3 test literals.
- New logic lives in new files: `crates/aip-execution/src/integrations/status_retry.rs`, `crates/aip-service/src/integration_retry.rs`.
- `engine/aip-transport/src/relational_jobs.rs` (shared by both adapters): `RETRY_STATUS_CODE`, `http_effect_outcome` arm.
- `engine/aip-worker/src/{lib,write}.rs`: `Poison.retry_status`, `retry_status_passed_on`, `retry_status_message`, `retry_status_wait_ms`.
- Generated: `spec/wire-errors.md` (`AIP_UPDATE_GOLDEN=1`), `product/CONFIG-INTERPRETATION.md` (`AIP_BLESS_CONFIG_LAW=1`, one added row).

## Verification (all `-j 2`, `CARGO_TARGET_DIR=/Volumes/Backup/projects/aip/cl/target-jobnet`, own PG 55871, after review round 1 on top of origin/main `c092582e`)

| Command | Result |
|---|---|
| `cargo test -p aip-execution --no-fail-fast` | 41 targets, 559 passed, 0 failed (includes `integrations_status_retry` 5, `job_backoff_policy` 4 with the new PostgreSQL hint/jitter/deadline test, lib `job_backoff` and `status_retry` tests). In the first implementation round `rag_pg_store` failed once in a parallel run (`Storage`); it has passed in every later run, cause not investigated (`확인 필요`). |
| `cargo test -p aip-service --lib --test jobs_cli --test job_effects_cli --test job_unknown_guarantee_cli --test jobs_outbox_cli --test job_compensation_cli` | lib 199, job_compensation_cli 15, job_effects_cli 3, job_unknown_guarantee_cli 5, jobs_cli 1, jobs_outbox_cli 2: all passed |
| `cargo test -p aip-service --features mysql --test integration_retry_mysql_refusal --test privacy_mysql_refusal` | 1 + 1 passed |
| spike-v6: `cargo test --no-fail-fast --lib --test job_retry --test job_backoff --test workflow_jobs --test job_status_retry --test job_breaker --test wire_codes --test client_codes --test egress_limit --test outbound_webhook --test durable_nested_recovery --test job_nested_module_pin` | lib 285, client_codes 9, durable_nested_recovery 7, egress_limit 5, job_backoff 1, job_breaker 2, job_nested_module_pin 1, job_retry 1, **job_status_retry 1** (14 scenarios on real Node and real Python Workers), outbound_webhook 1, wire_codes 14, workflow_jobs 6: all passed |
| `cd spikes/spike-v4-worker && cargo test --test job_status_retry --test jobs` | 1 + 1 passed (real Node and Python runtimes, host-side answers) |
| `cd engine/aip-worker && cargo test --lib` | 128 passed, 1 ignored |
| `cargo test -p aip-cli --no-fail-fast --test error_codes --test codes --test preflight --test contract_golden --test reference_docs --test help_commands` | 6 + 11 + 16 + 4 + 1 + 3 passed |
| config law `cargo test -p aip-service --lib interpretation` | 14 passed (no regeneration needed this round) |
| `node --test product/tests/wire-error-retry-parity.test.mjs` | 8 passed |
| `cargo check -p aip-service -p aip-cli --features mysql --tests` | Finished, 0 errors |
| `cargo clippy --tests` on aip-execution, aip-service, spike-v6, spike-v4-worker, aip-worker | no warning in touched code (one `collapsible_if` in `job_backoff.rs` fixed) |
| `rustfmt --check` on the new files and the files touched this round (edition and `rustfmt.toml` per crate) | clean. `crates/aip-service/src/lib.rs` keeps the `mod principal_links;` order that is in HEAD. |

### What `job_status_retry` (spike-v6) proves, Node and Python, local fake TCP provider

1. 429 + `Retry-After: 2`, then 200: 2 provider requests, same `Idempotency-Key`, gap >= 1.9 s, `QUEUED` between attempts with the run error = the code and the journal `FAILED` marker, final `SUCCEEDED` on attempt 2.
2. 503 without the header: quick retry under the job backoff (< 1.8 s).
3. `honor_retry_after: false` ignores the header.
4. `Retry-After` as an HTTP-date about 3 s ahead: gap >= 1.5 s.
5. 503 every time: `FAILED` after attempt 3, error code `WIRE.INTEGRATION_RETRY_STATUS`, 3 requests, one key.
6. Unlisted 500: `SUCCEEDED`, journal `{"status":500,"body":{},"retryAfterSeconds":null}`.
7. No `retry`, 429 + `Retry-After: 2`: one request, journal byte-identical to before `{"status":429,"body":{},"retryAfterSeconds":2}`.
8. An extension that catches the error: its own output, no retry, the marker stays.
9. Lost response: `UNKNOWN`, `WIRE.EFFECT_UNKNOWN`, one request.
10. (new) HTML 503 (no header) and empty-body 429 with `Retry-After: 2` both retry; third attempt succeeds, one key; an unlisted HTML 502 is still a failed call, not the retry code.
11. (new) Two `Retry-After` headers, and an HTTP-date in the past: no hint, the backoff decides (< 1.8 s).
12. (new) `jitter: full` backoff (100..200 ms) with `Retry-After: 2`: gap >= 1.9 s.
13. (new) Nested `ctx.jobs` child answered 429 + `Retry-After: 2`: parent retried, SUCCEEDED on attempt 2, 2 requests, one key, gap >= 1.9 s, every journal row SUCCEEDED.
14. (new) Nested child with a provider that never recovers: parent FAILED at attempt 3 with the code, 3 requests.

Mutation checks (each reverted and the file restored): first round, disabling the wait hint made the test fail with "Retry-After: 2 was not honoured: 288ms", and removing the code from `retryable()` failed with "no QUEUED state between the attempts". Review round, turning off the nested marker made scenario 13 fail (`WIRE.EXTENSION_ERROR`, attempt 1 instead of SUCCEEDED attempt 2).

## NOT_RUN

- A live MySQL server (only the refusal is tested, and `cargo check --features mysql --tests`).
- The whole workspace test suite and the release gate (forbidden by the brief).
- Process-kill fault injection (see Crash safety).
- A real third-party provider (the fake provider is a local TCP server).

## Remaining gaps and decisions

- MySQL support needs a retryable marker in the MySQL effect journal; not done, refused by design.
- Nested children are retried through the parent (see Known limits); a nested child does not have its own attempt counter, the parent's `max_attempts` applies.
- `honor_retry_after` ceiling (300 s) is fixed. A config key would be additive later.
- 408/500/502/504 are refused on purpose. If an application wants them, it keeps the old way: read the status and `ctx.retryLater`, after deciding the provider deduplicates by key.
