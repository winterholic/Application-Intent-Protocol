# RT-12 Redis TLS (decision, 2026-12-26)

Status: decided and implemented by the follow-up agent `fu2` under the founder's approval of the recommended designs of the 2026-12-26 memos.

## Decision

1. The `redis` client is built with `tokio-rustls-comp` (spike-v4-worker; the CLI crate reaches it through `spike-v4-worker`). This is the workspace TLS stack: `reqwest` and `mongodb` already use rustls, and `rustls 0.23` with the `ring` provider was in every lock file. The native-tls alternative would add OpenSSL on Linux and a second trust implementation. No webpki-roots feature of `redis` is enabled: without it the redis crate loads the platform trust store (`rustls-native-certs`).
2. `rediss://` is accepted. The driver verifies chain and host name. The only trust-anchor choices are the platform store or one operator-supplied private CA (`workers.redis.tls_ca_file`, replacing, not adding to, the platform store for that connection).
3. Verification cannot be turned off. The `tls-rustls-insecure` feature is not compiled in, `#insecure` is refused up front as `REDIS_CAPABILITY_CONFIG`, and a CA given for a plaintext address is refused instead of ignored. A malformed CA is an error (the crate does not fall back to the platform store silently).
4. No downgrade, no upgrade: a `rediss://` address only ever speaks TLS; a `redis://` address only plaintext.
5. Not included: mutual TLS client certificates, Redis Cluster/Sentinel TLS, Mongo TLS options. Each is a separate declaration.

## Dependency review

New crates in `Cargo.lock` of the root, `spikes/spike-v4-worker`, `spikes/spike-v6-transport` and `prototype`: `rustls-native-certs`, `openssl-probe`, `security-framework(-sys)`, `core-foundation`, `schannel` (platform trust-store loaders; the macOS and Windows ones are not built on Linux). `cargo deny check` (licenses, bans, sources, advisories) and `cargo audit` pass for the four lock files; the license allow-list needed no change.

## Why a CA file and not an env value

The CA is public material, the address is secret. Keeping the address in `uri_env` and the CA as a file mirrors `database_ca_file`, keeps the PEM out of process environments, and lets the existing bounded reader (`read_bounded`, 64 KiB, regular files only) enforce its shape.

## Scope note

Only the MySQL `service serve` path reads `workers.redis` today; the TLS option is therefore wired there. The PostgreSQL service does not construct a Redis adapter from this block.
