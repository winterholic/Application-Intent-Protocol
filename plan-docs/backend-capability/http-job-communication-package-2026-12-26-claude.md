# HTTP-04/05/09/10/11, JOB-07, JOB-11 communication package, 2026-12-26 (claude)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Scope: IDs HTTP-04, HTTP-05, HTTP-09, HTTP-10, HTTP-11, JOB-07, JOB-11. HTTP-12 was not touched. No checklist, register, README or STATUS edit; no status or DONE count changes. All IDs stay IN_PROGRESS.
Base: main `87509b88` at start. Pushed: `e1546e9a` (JOB-11), `ce4cb8e7` (JOB-07/HTTP-11), `211bf8b9` (HTTP-11). Only synthetic loopback providers and disposable local containers (Kafka 4.1.0, RabbitMQ 4.2, PostgreSQL 17 on port 55613) were used; no real account, provider or billed service.
Environment: macOS arm64, rustc/cargo 1.98.1, shared target `/Volumes/Backup/projects/aip/aip-target`, Docker (OrbStack) for brokers. Unlike the earlier standalone-`rustc` receipts for these IDs, everything below ran under real Cargo with `--locked` against the actual workspace.

## JOB-11: Kafka/RabbitMQ formal path

Gap taken from `job11-external-broker-package-boundary-2026-12-25.md`: "actual broker node restart" and full service/provider restart were not verified.

Changes (tests and CI wiring only, no product source):
- `crates/aip-execution/tests/brokers_restart_live.rs` (new, two `#[ignore]` live tests). Each restarts the real broker through an operator-supplied command (`AIP_TEST_KAFKA_RESTART_COMMAND`, `AIP_TEST_RABBITMQ_RESTART_COMMAND`, run with `sh -c`), so the same test runs against a CI service container or a local container.
  - Outbound: a publication confirmed before the restart is present exactly once afterwards; a message enqueued after the restart is confirmed by a fresh `Relay` (reconnect loop, at-least-once) and both PostgreSQL rows end `ACKED`.
  - Inbound: a source record imported before the restart is not imported again; a record produced but not settled before the restart (Kafka offset uncommitted, RabbitMQ delivery unacked in the consumer prefetch) is redelivered and imported exactly once.
- `crates/aip-service/src/brokers.rs`: `broker_worker_reconnects_after_the_kafka_process_restarts_without_spending_delivery_budget` (ignored live test). Real `Worker` with `max_deliveries: 1`; Kafka restarts between two enqueues; the second row reaches `ACKED`, never `DEAD`, and the worker stays alive.
- `.github/workflows/brokers.yml`: new step "Verify broker process restart, redelivery and service reconnect" with `docker restart '${{ job.services.<name>.id }}'`.

Executed (local, Docker brokers, PostgreSQL 17):
- `cargo test --locked -p aip-execution --features external-brokers --test brokers_live -- --ignored` -> `test result: ok. 2 passed; 0 failed` (Kafka and RabbitMQ round trip, DB-lock offset uncertainty, DLQ).
- `cargo test --locked -p aip-service --features external-brokers broker_worker_recovers -- --ignored` -> `test result: ok. 2 passed; 0 failed ... finished in 2.37s`.
- `cargo test --locked -p aip-execution --features external-brokers --test brokers_restart_live -- --ignored --test-threads=1` -> `test kafka_broker_restart_keeps_confirmed_publications_and_redelivers_unsettled_imports ... ok`, `test rabbitmq_broker_restart_keeps_confirmed_publications_and_redelivers_unsettled_imports ... ok`, `test result: ok. 2 passed; 0 failed ... finished in 31.01s`.
- `cargo test --locked -p aip-service --features external-brokers broker_worker_reconnects_after -- --ignored` -> `test result: ok. 1 passed; 0 failed ... finished in 9.36s`.
- Two harness mistakes were found and fixed before the final pass, neither a product defect: a Kafka fixture topic shared with earlier runs held old records (assertions now judge only rows carrying the test's tag), and the first Kafka container advertised a port unreachable from inside the container.

GitHub Actions: `brokers.yml` run `51920212794` on `e1546e9a11e235d8505bd1919966189c53d459d2`, conclusion success. Steps all green, including "Test live Kafka and RabbitMQ protocols", "Verify service broker worker recovery and provider isolation" and "Verify broker process restart, redelivery and service reconnect".

Still open for JOB-11 (not addressable without approval or real infrastructure): SASL/TLS authenticated brokers (needs a TLS broker fixture; config validation and env-credential handling are unit-tested only), multi-node cluster failover and consumer-group rebalance with a late offset commit, quarantine durability under failover, and the product decision to ship `external-brokers` in the release bundle (SUPPORT.md keeps it excluded). Optional-path labelling is unchanged.

## JOB-07: external effect reconciliation

Existing managed-path proof (`job_breaker.rs`, `durable.rs`) covered a refused connection (redrivable) and one lost reply (UNKNOWN). Added `spikes/spike-v6-transport/tests/job_effect_faults.rs`: five further provider fault modes, each for the Node and the Python worker, through the real server, real DB journal and real `Broker::call_with_key`:
- truncated body (headers promise 100 bytes, 5 arrive, close),
- connection reset after the request was fully read (RST via zero linger),
- HTML 502 from a gateway,
- declared body above the endpoint response limit,
- provider stalls past the endpoint timeout.
For every case: run `FAILED` with error `WIRE.EFFECT_UNKNOWN`; exactly one `aip_effects` row `('UNKNOWN', NULL)`; the provider saw exactly one request even after a 2.5 s wait for hidden retries; the run stays `FAILED` on a second status read.
- `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --test job_effect_faults` -> `test a_mutation_whose_response_is_unusable_stays_unknown_and_is_never_sent_again ... ok`, `test result: ok. 1 passed; 0 failed ... finished in 30.46s`.
- `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --test job_breaker` -> `test result: ok. 2 passed; 0 failed ... finished in 3.08s` (existing, rerun under Cargo with PostgreSQL).
- `.github/workflows/worker-jobs-linux.yml` now includes `--test job_effect_faults` in the durable job step (merged with a concurrent edit of that line). Linux run: see the CI section below.

No defect found. The conservative classification is as documented: any failure after the request may have reached the provider is UNKNOWN, and `Ok(response)` with a 5xx status is an acknowledged response that the application interprets.

Not done, and why: automatic or operator-triggered provider reconciliation. `product/OPERATIONS.md` and `MANAGED-EXECUTION.md` state that no command resolves an uncertain effect and that the application defines provider-specific status lookup. A generic resolver would be a new authorization/contract surface (what counts as authoritative provider evidence, who may mark an effect settled). See decision memo D3.

## HTTP-11: external HTTP safety

- `crates/aip-execution/tests/integrations.rs` +3 tests (22/22 pass): a trickling body is cut by the total request timeout (700 ms limit, returns `Transport` inside 2.5 s while the provider keeps sending one byte per 100 ms); the client never offers `Accept-Encoding` for gzip/br/deflate/zstd and does not decode a `Content-Encoding: gzip` reply (the wire byte limit is therefore the only bound); a 4 MiB response header block is refused as `Transport` without hanging. `cargo test --locked -p aip-execution --test integrations` -> `test result: ok. 22 passed; 0 failed ... finished in 6.42s`.
- `crates/aip-execution/src/integrations.rs` unit fixtures `actual_pinned_loopback_*`: `local_fixture` bound `127.0.0.2`, which macOS cannot bind (`Os { code: 49, kind: AddrNotAvailable }`, 2 of 19 lib tests failed on macOS). It now falls back to `127.0.0.1` when `127.0.0.2` cannot be bound; Linux behaviour is unchanged and no assertion changed. `cargo test -p aip-execution --lib integrations` -> `test result: ok. 19 passed; 0 failed` (before: `17 passed; 2 failed`).

No product defect found. Remaining for HTTP-11: see D4 (DNS is pinned at startup by design), real resolver change and external fault injection, and an outbound per-endpoint rate limit (not implemented; would add operator configuration and change the integration fingerprint).

## HTTP-09 / HTTP-10: payment and mail/SMS/push modules

No code change. The product has no generic payment, mail, SMS or push module; the evidence is application-level (synthetic checkout/ledger fixture, historical application evidence (retired; not current proof) mail through the named `mail` integration to Mailpit). The Linux workflow step "Verify isolated historical application evidence (retired; not current proof) mail delivery and connect-stage recovery" in `worker-jobs-linux.yml` reruns the Mailpit fixture on current main (see CI section). A provider module (typed template and recipient authorization, provider-authenticated capture/refund, status reconciliation) needs a new typed contract and an authorization model for recipients, so it is a decision item (D2) and not implemented.

## HTTP-04 / HTTP-05: outbound streaming and streaming operations

No code change; decision memo D1 below. The current contract (single terminal JSON `Value`, 1 MiB cap, `ctx.http.call` returns after the terminal response, worker IPC frames are single request/response) has no place to put chunk delivery, and the operation kinds accepted by sema (`read`, `job`) are one-terminal. Implementing either would add new DSL (`operation stream`), new wire frames or routes, and new SDK surface.

## Decision memos

### D1. Streaming (HTTP-04 outbound, HTTP-05 operation), RT-11 depends on it
Gate answers (PRINCIPLES 4): realises principles 1 and 7 (no per-app backend code for LLM/token streaming, official extension keeps server control); tensions with 2 (server finally decides authorization while a stream outlives one decision) and 4 (human-verifiable terminal state). Widens what callers can express; adds server-side declaration (a stream operation kind and, for outbound, a named stream endpoint).
Options:
- A. Server-sent event stream operation (`operation stream`), outbound via a new `ctx.http.stream(name, input, key)` async iterator whose chunks the worker forwards. Pros: matches LLM token streaming and the existing SSE transport. Cons: new DSL keyword, fingerprint change, new worker IPC frame type, SDK iterator in TS and Python.
- B. Keep operations terminal, add job-plus-event streaming: a `job` publishes progress chunks through the existing `ctx.events.publish` owner event store and the caller subscribes with the existing replayable SSE/WS path. Outbound `ctx.http.call` stays buffered, with a separate bounded `ctx.http.callLines` that returns up to N parsed SSE data frames after terminal. Pros: no new wire, reuses durable cursors and per-subscriber authorization, journaling stays one effect. Cons: not a live token pipe, extra latency, still a new bounded capability for outbound.
- C. Do nothing, document as unsupported (current state).
Recommendation: B first for HTTP-05 (progressive result through durable events, authorization re-checked per event delivery as RT-01 already does), and defer A/outbound stream until RT-11 provides a concrete provider. Outbound streaming must classify mid-stream loss as UNKNOWN after the first byte is sent, keep destination pinning, cap aggregate and per-chunk bytes, apply the endpoint timeout to the whole stream, and record the effect as one journal row settled on terminal frame.
Compatibility: B changes no existing fingerprint or route. A changes the contract fingerprint for any app that uses it and requires SDK regeneration; apps without stream operations are unaffected.
Authorization: revocation must end the stream at the next chunk boundary with a terminal error frame; this requires the per-chunk auth recheck described by SEC-02/03 owners, which is why A is not safe to start from this package.
Requires founder decision: yes (new DSL/wire for A; capability naming and limits for B).

### D2. Payment and mail/SMS/push provider modules (HTTP-09, HTTP-10)
Options: (A) leave to application code over named HTTP integrations plus stable effect keys (current), documented as a cookbook; (B) a typed "provider adapter" declaration per provider kind with server-side recipient authorization (declared allowed-recipient predicate), template registry and status reconciliation hooks; (C) bundled modules for named vendors.
Recommendation: A now, B only after D3 settles what counts as authoritative provider evidence, because capture/refund/delivery status adapters all depend on that. C is a support commitment per vendor and needs real-account acceptance, which is out of scope here.
Authorization: recipient or device ownership is a new authorization model decision; do not infer it from the HTTP call input.
Requires founder decision: yes (B/C).

### D3. Generic external-effect reconciliation (JOB-07)
Current: an UNKNOWN effect is surfaced as `WIRE.EFFECT_UNKNOWN`, never resent; operator inspects the provider and creates a new job (no resolve command). Options: (A) keep, (B) add an explicit operator command that marks an UNKNOWN effect SUCCEEDED or FAILED with an operator-supplied receipt and audit record, (C) a per-endpoint declared status lookup endpoint (GET query integration) that the server calls to settle. Recommendation: B before C; B is auditable and keeps authority with the operator. Both are new public CLI/wire surface and an authorization decision (who may settle effects), so not implemented.

### D4. DNS refresh for pinned integrations (HTTP-11)
Current: endpoints resolve DNS once at startup with a 2 s deadline and pin up to 32 vetted addresses; a provider address change needs a restart (documented in MANAGED-EXECUTION.md). Options: (A) keep and document; (B) periodic re-resolution that re-vets every answer (same address policy) and swaps the pinned client, bounded by the same 32-address cap, with the fingerprint excluding resolved addresses. Recommendation: B is safe against rebinding only if every refreshed answer is vetted exactly like startup and the in-flight call keeps its own pinned set, but it changes whether the fingerprint covers addresses (currently it does), so it is a fingerprint/operations decision.

## CI evidence

- `brokers.yml` run `51920212794`, SHA `e1546e9a11e235d8505bd1919966189c53d459d2`: completed, success (all steps including the new restart step).
- `worker-jobs-linux.yml` run `51920781679`, SHA `211bf8b99c18c52afcb5218c5d5104ef530d66e8`: the steps "Run durable worker, retry, schedule, webhook and outbox jobs" (contains `job_breaker` and the new `job_effect_faults`, Bubblewrap Linux), "Run extension capability, shared-module and failure-shape tests under Bubblewrap", "Run installed product SDK smoke with Node and Python workers", "Verify isolated historical application evidence (retired; not current proof) mail delivery and connect-stage recovery" (Mailpit, HTTP-10 fixture) and "Verify historical application evidence (retired; not current proof) fixture guard and mailbox uniqueness" completed with success. The run was still in progress (later unrelated [historical source retired] steps) when this file was written; its final conclusion is not recorded here.

## Unverified remainder

SASL/TLS brokers and cluster failover; real DNS change and external fault injection for HTTP-11; all real-provider behaviour for HTTP-09/10; streaming contracts (D1); generic reconciliation (D3). Raw outputs above were copied from the terminal of this session; no separate log archive was kept.
