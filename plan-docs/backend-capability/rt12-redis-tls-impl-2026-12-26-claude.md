# RT-12 Redis TLS: implementation evidence (2026-12-26, fu2)

Decision memo: `plan-docs/decisions/RT-12-redis-tls-2026-12-26-claude.md`. Source commits on main: `9c14eb9e` (feature), `8b5d3db6` (workflow fix).

## What exists

- `redis` built with `tokio-rustls-comp` (rustls 0.23 + ring, the workspace stack); no insecure feature compiled in.
- `RedisDriverCapability::connect_with_tls(uri, ca_pem, ..)`: `rediss://` verifies chain and host name; `ca_pem` replaces the platform store for that connection; `#insecure` and a CA on a plaintext address are `WIRE.BAD_CONFIG`; handshake failures are `WIRE.ADAPTER_UNAVAILABLE`.
- Service config `workers.redis.tls_ca_file` (relative to the config file, at most 64 KiB, regular file). Startup codes: `REDIS_CA_IO`, `REDIS_CAPABILITY_CONFIG`, `REDIS_CAPABILITY_UNAVAILABLE`. Only the MySQL `service serve` path reads `workers.redis`.
- Dependencies: `cargo deny check` and `cargo audit` pass for the root, `spikes/spike-v4-worker`, `spikes/spike-v6-transport` and `prototype` lock files; new crates are the platform trust-store loaders (`rustls-native-certs`, `openssl-probe`, `security-framework`, `schannel`, `core-foundation`), licenses already allowed.

## Executed verification

- Local TLS-only Redis 7.4 container with a throwaway CA (`tests/fixtures/redis-tls/make-certs.sh`): `cargo test --test redis_tls -- --ignored`: `a_trusted_ca_connects_and_every_weaker_setup_is_refused ... ok` (trusted CA reads a value over TLS; unrelated CA, no CA, `127.0.0.1` outside the certificate, plaintext to the TLS port and a garbage CA are all refused).
- `cargo test -p aip-service --features mysql --lib redis_tls -- --include-ignored`: 2 passed (adapter `ready` with the private CA, `REDIS_CAPABILITY_UNAVAILABLE` with another CA or none; CA-file, plaintext-with-CA and `#insecure` configuration errors without leaking the address).
- `redis_acl_user`: `a_rediss_uri_never_downgrades_to_plaintext_or_skips_verification` passed (replaces the old "rediss is unsupported" test).

## Linux CI

`Native store hardening` run `51937365107` on `8b5d3db6`: success. The log shows `a_trusted_ca_connects_and_every_weaker_setup_is_refused ... ok` and `redis_tls_adapter_is_ready_with_the_private_ca_and_refused_without_it ... ok`. (The first push, `9c14eb9e`, made GitHub reject the workflow file because `runner.temp` is not valid in job `env`; fixed by `8b5d3db6`.)

## Limits

No client-certificate (mutual TLS), Sentinel, Cluster or Mongo TLS option. Certificate revocation is not checked (rustls default). The test certificate lives two days and is regenerated per run.
