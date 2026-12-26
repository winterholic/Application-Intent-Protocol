# RT-12 Redis and MongoDB driver at current head, with fault injection (2026-12-26, claude)

Scope: the managed `RedisDriverCapability` and `MongoDriverCapability` of `spikes/spike-v4-worker`. Run-owned stores only (loopback fixture ports 15441/15442/25443). No WBS or DONE change; PostgreSQL write extensions still reject Mongo and Redis (`WIRE.UNSUPPORTED`), these are the MySQL feature path capabilities.

## Real-store results at current main (macOS, SHA lineage up to 7436ea79)
- Stores: Redis server 8.10.2 (Homebrew, native, `--requirepass`, no persistence) and MongoDB 7.0 (docker `mongo:7.0` with the fixture credentials, plus an unauthenticated second instance for the UUID test). The CI fixture pins Redis 7.4; the 8.10 run is an additional version.
- `cargo test --manifest-path spikes/spike-v4-worker/Cargo.toml --locked --test native_capabilities --test principal_uuid_mongo`: `native_capabilities` 6 passed, `principal_uuid_mongo` 2 passed. This includes the SET receipt hardening commit `7c27a884` against a real server.

## New fault tests
`tests/redis_fault_injection.rs`, `tests/mongo_fault_injection.rs`, shared `tests/support/tcp_fault_proxy.rs` (loopback TCP proxy; one-shot "reply lost on the connection that sends the next request", sticky down, sticky silent).
- A reply lost after the server applied the write is `WIRE.ADAPTER_UNAVAILABLE`, never success. Redis `incr_expire` ends at 2 (not 3) and Mongo `$inc` ends at `frame_count` 2 (not 3): neither driver resends a non-idempotent write on its own (standalone Mongo does not offer retryable writes; a replica set was not tested).
- Redis `set_nx_ex` after a lost reply: the key exists, a blind retry returns `set:false`, so the caller cannot tell its own earlier success from a competitor's. Only convergent commands (`set_ex`) may be repeated; this is asserted as the documented limit, not fixed.
- Down endpoint: reads and writes fail as unavailable inside the budget and write nothing; silent endpoint: ends near the budget; the same driver serves again after the endpoint returns; readiness refuses a down endpoint and wrong credentials; a key outside the configured prefix is refused before any command even when the principal names it.
- Local results: Redis 3 passed (repeated 5 times without a flake), Mongo 1 passed (3 times), `cargo clippy --manifest-path spikes/spike-v4-worker/Cargo.toml --locked --all-targets -- -D warnings` clean.
- CI: `Verify` run 51922749786 at SHA 7436ea792a83dd7217dbcbe6da1c4adea8117876 (Linux, Redis 7.4 and MongoDB 7.0 compose fixture): `mongo_fault_injection` 1 passed, `native_capabilities` 6 passed, `principal_uuid_mongo` 2 passed, `redis_fault_injection` 3 passed. The run as a whole is red for reasons outside this package, seen in the same log: `head-fast` tooling test needing a prebuilt `target/debug/aip`; `isolation::tests::runtime_probe_timeout_keeps_leader_identity_owned_until_cleanup`; `aip-migrate` `backfill_chunks`/`online_backfill` endpoint assertions; `client_codes` Python retry classification; `durable_multi_instance` (`A's job 0 ran once per attempt`, left [2] right [1,2]); `job_special_algorithm_isolation`. None is a Redis, Mongo, trace or conversion test.

## Limits
No real ACL user with restricted commands (the fixture user is the root user), no Redis Cluster/Sentinel, no replica-set Mongo, no TLS, no mid-write connection reset during a multi-command script beyond the single-reply loss. Cross-store atomicity is not claimed. RT-12 stays IN_PROGRESS.
