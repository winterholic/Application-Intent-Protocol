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

## RT-05 file validation

Design: [RT-05 decision](../decisions/RT-05-file-content-policy-2026-12-26-claude.md). Operator docs: `product/INFRASTRUCTURE.md`
section "관리 파일 내용 정책".

| Criterion | Status | Evidence |
| --- | --- | --- |
| MIME/type sniffing vs declared type | met (9 detectable types) | `crates/aip-execution/src/file_policy/tests.rs` (`a_declared_type_must_be_allowed_and_must_describe_the_bytes`), live `spikes/spike-v6-transport/tests/file_policy.rs` (script declared as png, png declared as text) |
| Forged extension / double extension / unsafe names | met | `names_cannot_forge_the_type_or_smuggle_an_executable_extension`; live matrix (`shell.php.png`, `x.txt` as png, no extension) |
| Polyglot / payload after structural end | met | `a_payload_after_the_structural_end_is_a_refusal_not_a_polyglot` (png+php, jpeg+zip, gif, webp); live "png with payload appended" |
| Path traversal in archive entry names | met | live zip traversal, absolute path; unit `unsafe_entry_names_encryption_symlinks_and_nesting_are_refused` |
| Zip bomb / resource limits | met | unit `declared_sizes_are_verified_by_inflating...` (lying header, CRC, ratio, total cap); live Python-`zipfile` bomb, 300-entry flood, nested, encrypted, symlink |
| Size and metadata checks | met | bucket `max_bytes` (live "over the bucket size cap"), `mediaType` format check unchanged |
| Rejected uploads leave nothing stored | met | live test counts `aip_files` rows before and after the attack list |
| Job `ctx.files.put` obeys the same policy | met | live `file_policy.rs` job run FAILED with no new row; MySQL test below |
| Download authorization | met (unchanged, re-tested) | other principal `/files/get` gives `WIRE.NOT_FOUND`; file mount headers covered by `tests/file_mount.rs` |
| Startup validation of policy config | met | live test (undeclared bucket, mismatched key, executable extension refuse start); `aip-service` `bucket_policies_are_validated_unique_and_reject_unknown_keys` |
| PostgreSQL and MySQL parity | met | MySQL: `mysql_jobs::mysql_job_stores_tests::mysql_bucket_file_policy_refuses_forged_and_unsafe_files_for_clients_and_jobs` (1 passed locally on mysql:8.4) |
| TS and Python SDK parity | met for error surface | SDKs carry the server code unchanged: `jobs.test.ts` "a refused upload surfaces WIRE.FILE_REJECTED...", `python_sdk_test.py::test_a_refused_upload_surfaces_file_rejected...`. No SDK-side content validation was added on purpose (the server is the authority) |
| Quarantine / asynchronous scan adapter with PENDING, ACCEPTED, REJECTED states | unmet | needs a file state column (schema migration) and a scanner contract; synchronous accept/reject is the implemented state machine. No malware scanning is claimed |
| Image/PDF content-level exploit detection, SVG/HTML sanitising | unmet | out of scope; those types are not allowed in a policy |

Commands: `cargo test -p aip-execution --lib file_policy::` (10 passed), `cargo test --manifest-path
spikes/spike-v6-transport/Cargo.toml --offline --test file_policy` (1 passed), `AIP_TEST_MYSQL_URL=... cargo test -p aip-service
--features mysql --lib mysql_bucket_file_policy -- --ignored` (1 passed). CI steps: `worker-jobs-linux.yml` "RT-05 ...",
`database-contracts.yml` "Verify MySQL bucket file policy ...".

## RT-06 image and document conversion

Design: [RT-06 decision](../decisions/RT-06-convert-module-2026-12-26-claude.md). Operator docs: `product/modules/README.md`
section "Convert module".

| Criterion | Status | Evidence |
| --- | --- | --- |
| Reusable managed converter (not only test fixtures), Node and Python | met | `product/modules/convert/aip-convert.mjs`, `aip_convert.py`; app fixture `spikes/spike-v6-transport/tests/fixtures/convert-module*` |
| Real fixture conversion (image) | met | `tests/job_convert_module.rs`: independent Python writer makes a 64x32 PNG using all five scanline filters; the job's 16x8 thumbnail is verified by an independent decoder; Node and Python thumbnails decode to identical pixels (compressed bytes differ by zlib build) |
| Real fixture conversion (documents) | met for text and CSV | same test (BOM/CRLF/CR text normalised, quoted-field CSV summarised, ragged CSV refused with no output); unit suites `product/modules/tests/convert.test.mjs` (7), `test_convert.py` (4) |
| All PNG colour types and filters, metadata stripping, option validation | met | unit `every colour type and every scanline filter decodes to the same pixels`, `ancillary metadata chunks are dropped` |
| Memory/CPU bounds in the converter | met | 60 MiB decompression bomb behind a 1000x1000 header, 40000x40000 header, bad CRC, truncated, interlaced, 16-bit, unknown critical chunk: refused with stable codes before large allocation (unit and live) |
| File limits | met | input 1 MiB, pixels, managed file 1 MiB output cap (`job_convert.rs` oversize case), quota, RT-05 bucket policy refuses a forged image before any job exists |
| Sandbox timeout and cleanup | met | spinning converter stopped by the 2 s deadline in both languages; no worker process remains after shutdown (`no_process_mentions`); other principal cannot convert or read the owner's file |
| Sandbox CPU/memory limits (cgroup) | implemented, Linux-only proof pending CI | the live test applies `workers.resource_limits` (256 MiB, pids 64, 1 CPU) when `AIP_TEST_CGROUP_V2_ROOT` is set and kills an allocating converter; wired into `job-cgroup-v2-ci.sh` (exec-resources.yml). Not run on this macOS host, see CI run ids below |
| Durable outputs, replay | met (inherited) | outputs are `ctx.files.put` with a stable key; `job_convert.rs` replay case |
| JPEG, WebP, GIF, SVG, PDF, Office conversion | unmet | would need a codec or native tool; out of scope, documented as a package-based extension |
| Large-image performance in Python | unmet | pure Python; limits are configurable and bounded by the job deadline |

Commands: `node --test product/modules/tests/convert.test.mjs` (7 pass), `python3 -m unittest product/modules/tests/test_convert.py`
(4 OK), `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --offline --test job_convert_module` (1 passed, 18.00s).
CI: `worker-jobs-linux.yml` step "RT-06 convert module ...", cgroup case in `exec-resources.yml` through `job-cgroup-v2-ci.sh`.

## HTTP-06 user OAuth authorization code

Design: [HTTP-06 decision](../decisions/HTTP-06-user-oauth-code-pkce-2026-12-26-claude.md). Operator docs: `product/MANAGED-EXECUTION.md`
section "사용자 OAuth". Boundary conditions came from `http06-user-oauth-boundary-2026-12-25.md`.

| Criterion (boundary note) | Status | Evidence |
| --- | --- | --- |
| Named provider and exact redirect URI from server config only | met | `user_oauth` config; extra request fields are `WIRE.BAD_REQUEST`, a delegation header `WIRE.FORBIDDEN`; live test steps 3c, 3e2; Keycloak refuses any other redirect |
| Principal-bound, short-lived, single-use state and PKCE (S256) | met | unit `begin_issues_a_pkce_authorization_url_and_keeps_only_hashes_and_ciphertext`, `complete_exchanges_the_code_with_the_verifier...`; live provider checks the verifier against the challenge; Keycloak has `pkce.code.challenge.method=S256` enforced |
| Replay, CSRF (foreign principal), mismatch, expired, malformed refusal before any exchange | met | unit `a_state_is_refused_before_any_exchange_when_replayed_foreign_expired_or_malformed`; live 3a-3c count provider token requests before and after; PG and MySQL (`mysql_user_oauth_links_are_per_principal_single_use_and_refreshed_once`) |
| Per-user isolated concurrent links | met | live step 1 (two principals link concurrently), step 2 (job as alice sees alice, job as bob sees bob, carol without a link never reaches the provider); Keycloak test with two real users |
| Protected token storage: encryption, rotation, revoke, retention, redaction | met | AES-256-GCM with row-bound associated data (unit: a copied row cannot be opened); table dump contains no token (live step 1); rotated refresh token stored (live step 4, Keycloak `revokeRefreshToken=true` rounds); revoke on unlink (live step 7, Keycloak); responses and transcript never contain tokens (live step 8). Retention: tokens live until unlink or reauthorization (dead tokens are deleted) |
| Provider refusal, outage, timeout, unknown response | met | unit `provider_refusals_and_outages_never_produce_a_link`, `token_response_parsing_is_strict`; live 3d (refused code), 3e (outage), step 5 (outage while refreshing leaves rows byte-identical) |
| Bounded refresh concurrency | met | live step 4: 8 concurrent jobs, 1 provider refresh; unit 8 concurrent `bearer` calls, 1 request; MySQL test same; Keycloak rotation rounds with 8 concurrent jobs |
| Two-principal contract tests, revocation | met | live steps 6 and 7; `a_rejected_refresh_requires_reauthorization_and_an_outage_changes_nothing` |
| Both relational adapters | met | PostgreSQL `tests/user_oauth.rs`; MySQL `mysql_user_oauth_links_are_per_principal_single_use_and_refreshed_once` (protocol through `/oauth/*`; the job-to-provider call is the shared broker path proven on PostgreSQL) |
| TS and Python SDK | met | `jobs.test.ts` "oauth sends only the provider or the callback values...", `python_sdk_test.py::test_user_oauth_calls_send_only...` |
| Real provider interoperability | met for Keycloak 26.0 | `keycloak_authorization_code_with_rotating_refresh_tokens_for_two_users` through `scripts/test-keycloak-user-oauth.sh` (real login page, S256, rotating refresh tokens, revoke) |
| Real SaaS provider (Google, GitHub), ID token/nonce validation, device code | unmet | forbidden (no external accounts) or out of scope; the link is an authorization, not a login |
| Key rotation without relinking (re-encryption tool), operator CLI to list/purge links, DNS refresh of the token endpoint | unmet | documented limits |
| MySQL end-to-end job call with a user token | partly met | the broker path is shared and covered on PostgreSQL; the MySQL test exercises the store through the routes and `UserOAuth::bearer` |

Commands: `cargo test -p aip-execution --lib user_oauth::` (9 passed), `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml
--test user_oauth` (1 passed), `scripts/test-keycloak-user-oauth.sh` (1 passed), MySQL test with `--features mysql -- --ignored --exact`
(1 passed). CI: `.github/workflows/user-oauth.yml`, `database-contracts.yml` step "Verify MySQL user OAuth links ...".

## CI runs (Linux, manual dispatch on main)

| Run | Workflow | SHA | Result | Covers |
| --- | --- | --- | --- | --- |
| 51991287355 | Object storage | b6f069a6 | success | RT-08 |
| 52003263974 | Object storage | d1cca428 | success | RT-08 on the final tree |
| 52003236399 | Linux worker jobs | d1cca428 | success | RT-02, HTTP-12, RT-05, RT-06 (Node/Python pixel parity, live conversion), SDK tests |
| 52003253352 | Extension execution resources | d1cca428 | success | RT-06 hostile-input and cgroup memory case under cgroup v2 |
| 52004144453 | Database contracts | 7fd214f8 | success | MySQL RT-05 file policy, MySQL HTTP-06 links |
| 52003260537 | User OAuth | d1cca428 | success | HTTP-06 unit, loopback provider, real Keycloak 26.0, SDK |

Failures found by CI and fixed, all caused by this work: lockfiles of the other spike crates lacked `miniz_oxide` after RT-05 (fixed by
31ba3592, `--locked` builds failed in earlier worker-jobs runs); the RT-06 Node/Python test compared compressed bytes, which differ by
zlib build on Linux (now compares decoded pixels); the first MySQL HTTP-06 run failed once with `WIRE.DB_UNAVAILABLE` under concurrent
principals (REPEATABLE READ gap locks; the store now uses READ COMMITTED); `user-oauth.yml` needed Bubblewrap, a quoted scalar and a
narrower Python test selection. An earlier `Verify` run (51996778560) failed in "probe leader ownership and early-wait mutation
control", a step this work does not touch.
