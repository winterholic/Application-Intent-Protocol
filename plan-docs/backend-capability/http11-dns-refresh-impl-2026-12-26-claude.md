# HTTP-11 DNS refresh: implementation evidence (2026-12-26, claude)

Decision: `plan-docs/decisions/HTTP-11-dns-refresh-2026-12-26-claude.md`. Source: `146daa6b` (pushed to main).

Implemented: pinned endpoints re-resolve on an interval (`dns_refresh_seconds`, default 300, 0 off, max 86400) through an injectable `Resolver`; every candidate set is re-vetted (1..32 distinct addresses, URL port, public unless `allow_loopback`/`allow_private_networks`); a rejected or failed refresh keeps the previous set; the call clones its client at start so an in-flight request keeps its set. The implementation fingerprint covers the configured hostnames and policy, not the resolved addresses (`BROKER_ABI` is now `aip-http-broker-v2`, one-time `WIRE.IMPLEMENTATION_CHANGED` for in-flight jobs, documented). OAuth token endpoints refresh the same way. `product/MANAGED-EXECUTION.md` and `product/OPERATIONS.md` document the setting.

Executed locally:
- `cargo test -p aip-execution --test integrations --test integrations_dns_refresh` -> `22 passed` and `6 passed` (controllable local resolver: update, unchanged, rejected private/loopback answers, unavailable resolver, in-flight call keeps its set, OAuth endpoint, interval task stops with the broker).
- `cargo test -p aip-service` -> config validation of `dns_refresh_seconds` passes (75 lib tests).
- MySQL job regressions that build the broker pass (see the EXEC-09 evidence file).

Not proven: refresh against a real DNS server or a real provider that rotates addresses; timing of the periodic task under load. The resolver is the system resolver in production and a fake in tests.
