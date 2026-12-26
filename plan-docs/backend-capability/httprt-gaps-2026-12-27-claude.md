# HTTP/RT gap closure evidence (2026-12-27, Claude)

One section per item. Status values: met, partly met, unmet. Test names are exact. Raw command output is summarized in the final
report; CI run ids are filled in per section.

## RT-08 S3/GCS operational support

Design: [RT-08 decision](../decisions/RT-08-provider-probe-2026-12-26-claude.md) (written with this item group).

| Criterion | Status | Evidence |
| --- | --- | --- |
| Operator can verify a bucket against a provider without writing app code | met | `aip service objects probe` (`crates/aip-service/src/objects_cli.rs`), `crates/aip-service/tests/objects_probe_cli.rs` (ignored live test against TLS MinIO) |
| Put/get/head, signature and size binding, presigned expiry, owner-prefix isolation, multipart roundtrip/interruption, list scan | met on MinIO | `crates/aip-execution/tests/provider_probe_minio.rs` (4 live tests) |
| Least-privilege credentials: allowed inside prefix, `AccessDenied` outside, revoked or disabled credentials stop outstanding URLs | met on MinIO | `provider_probe_minio.rs`; `Error::AccessDenied` unit tests in `objects.rs` |
| CORS evidence | met on MinIO | probe `cors` check; failing CORS reported while `cleanup` still passes |
| GCS client behavior through the official Node and Python SDKs | met against fake-gcs-server | `product/tests/google-storage-emulator.test.mjs` (6), `product/tests/google_storage_emulator_test.py` (5) |
| Real AWS S3 / GCS IAM, CORS, STS, HMAC keys | unmet | no real accounts (forbidden); MinIO and fake-gcs-server are substitutes |
| True credential expiry wait, STS session-token live path | unmet | MinIO refuses expiry under 16 minutes; disable and revoke were used instead |
| GCS XML multipart | unmet | fake-gcs-server has no XML multipart and the store endpoint is fixed |

Commands: `cargo test -p aip-execution --test provider_probe_minio --locked -- --ignored --test-threads=1` (4 passed),
`cargo test -p aip-service --test objects_probe_cli --locked -- --ignored` (1 passed). Commit b6f069a6.
CI: `object-storage.yml` run 51991287355 on main, success.

## RT-02 event reconnect and resume

Design: [RT-02 decision](../decisions/RT-02-event-resume-head-2026-12-26-claude.md).

| Criterion | Status | Evidence |
| --- | --- | --- |
| Disconnect and reconnect against a worker-enabled service, both SDKs | met | `spikes/spike-v6-transport/tests/event_resume.rs::both_sdks_resume_expire_resync_and_stop_on_revoke_against_the_live_service` (TS `consumeEventWebSocket`, Python `consume_websocket`) |
| No duplicate or gap across reconnect, checkpoint honored | met | same test: events 4..5 delivered once while the proxy refused connections, then 6 |
| Bounded backoff and total budget | met | same test: refused attempts counted and spaced (growing, capped); budget 2 gives exactly 2 further attempts then terminal `CLIENT.NETWORK_ERROR` with `lastCursor` |
| Pruning gives `WIRE.CURSOR_EXPIRED` with no guessed cursor | met | same test: terminal `WIRE.CURSOR_EXPIRED`, `lastCursor` 7; REST read refuses cursor 7, accepts boundary 8 |
| Snapshot resync | met | new `/events/head` + `events.head` (TS and Python), PG and MySQL stores; `mysql_event_streams_publish_once_replay_in_order_and_expire_explicitly` (MySQL 8.4 live), unit tests `events.head ...` (jobs.test.ts) and `test_event_head_...` (python_sdk_test.py) |
| Permission revoke during and after reconnect | met | same test: revoke while connected ends with terminal `WIRE.UNAUTHENTICATED`, event published after the revoke never delivered; fresh consumer and `head` refused |
| Another principal cannot read the head | met | same test (`foreign` head is that principal's own stream, undeclared stream `WIRE.NOT_EXPOSED`, extra field `WIRE.BAD_REQUEST`, anonymous `WIRE.UNAUTHENTICATED`) |
| Defects found by the live run fixed | met | TS close code 1008 -> 1000 (`websocket.test.ts` new test), Python `/session` OSError classification (`test_dropped_session_check_is_transient_and_bounded_like_a_dropped_socket`) |
| Real browser WebSocket and multi-instance reconnect | unmet | Node's WebSocket (undici) stood in for a browser; a single service instance |

Commands: `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --test event_resume` (1 passed, about 6 s),
`node --test spikes/spike-v6-transport/client/websocket.test.ts` (35 pass), `python3 -m unittest product.tests.python_sdk_event_ws_test`
(11 OK), `cargo test -p aip-service --features mysql --locked mysql_event_streams -- --ignored` (1 passed).
CI: `worker-jobs-linux.yml` step "RT-02 event socket reconnect ..." and `database-contracts.yml` (existing MySQL event step).

## HTTP-12 webhook compatibility and operations

Design: [HTTP-12 decision](../decisions/HTTP-12-webhook-rotation-ops-2026-12-26-claude.md).

| Criterion | Status | Evidence |
| --- | --- | --- |
| Inbound secret rotation without dropping deliveries (generic HMAC, Stripe, Standard Webhooks) | met | `spikes/spike-v6-transport/src/triggers.rs` unit tests `a_retired_secret_still_authenticates_and_reports_which_key_matched`, `rotation_works_for_stripe_and_standard_webhooks_schemes`, `previous_secret_limits_are_enforced_by_validation`; live `tests/webhook_rotation.rs::inbound_secret_rotation_interop_replay_and_counters` |
| Replay/dedupe across a rotation (same delivery signed by old then new secret gives the same job) | met | same live test (`first["id"] == retried["id"]`, Standard Webhooks `webhook-id` dedupe with both signatures) |
| Retirement takes effect at once; config typos fail closed | met | live test (old secret 401 after restart without previous entries); `crates/aip-service/src/triggers.rs::previous_secrets_are_read_from_their_own_variables_and_a_missing_one_fails_startup` |
| Outbound dual-signature rotation, subscribers on either secret verify | met | `tests/webhook_lifecycle.rs::outbound_secret_rotation_signs_twice_and_a_deactivation_race_is_bounded` (Node and Python workers); `aip-service` unit `previous_signing_secrets_default_to_none_...` |
| External interoperability | met for vectors and independent signers | GitHub docs vector and Standard Webhooks reference vector (`github_documented_vector_...`, `standard_webhooks_reference_vector_...`); Node `crypto` and Python `hmac` signatures accepted over HTTP. Not exercised: live GitHub, Stripe or Svix services (no accounts) |
| Operator-visible counters for inbound accepted/rejected/stale/conflict and rotation progress | met | `aip_webhook_inbound_total`, test deltas in `webhook_rotation.rs`; unit `webhook_counters_use_fixed_outcomes_...` |
| Outbound delivered/failed/unknown counters | met | `aip_webhook_outbound_total`, `webhook_lifecycle.rs` (delivered +2, failed increases after retirement); both relational adapters share `webhook_effect_outcome` |
| Subscription removal race after deactivation | met, with documented residual | `webhook_lifecycle.rs`: listed fan-out sends once after the deactivation committed (documented), re-reading fan-out sends none, later events never reach the subscriber |
| Distinguishing a replayed delivery from a first one in counters | unmet | a replay is counted as `accepted` again and converges on one job; per-instance memory of seen keys would be unreliable across instances |
| Live MySQL run of the webhook paths | unmet | the inbound route and `webhook_effect_outcome` are adapter-independent and unchanged in behavior, but no MySQL-specific webhook test was added |

Commands: `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --test webhook_rotation --test webhook_lifecycle
--test webhook_subscriptions --test outbound_webhook --test triggers --test webhook_oversize --test trigger_guard` (all ok),
`cargo test -p aip-execution --locked --test integrations` (22 passed), `cargo test -p aip-service --locked --lib -- triggers::
outbound_webhook_rotation` (5 passed). CI: `worker-jobs-linux.yml` step "HTTP-12 webhook secret rotation ...".
