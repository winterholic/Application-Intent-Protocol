# HTTP-11 DNS refresh: implementation evidence (2026-12-26, claude)

Decision: `plan-docs/decisions/HTTP-11-dns-refresh-2026-12-26-claude.md`. Source: `146daa6b` (pushed to main).

Implemented: pinned endpoints re-resolve on an interval (`dns_refresh_seconds`, default 300, 0 off, max 86400) through an injectable `Resolver`; every candidate set is re-vetted (1..32 distinct addresses, URL port, public unless `allow_loopback`/`allow_private_networks`); a rejected or failed refresh keeps the previous set; the call clones its client at start so an in-flight request keeps its set. The implementation fingerprint covers the configured hostnames and policy, not the resolved addresses (`BROKER_ABI` is now `aip-http-broker-v2`, one-time `WIRE.IMPLEMENTATION_CHANGED` for in-flight jobs, documented). OAuth token endpoints refresh the same way. `product/MANAGED-EXECUTION.md` and `product/OPERATIONS.md` document the setting.

Executed locally:
- `cargo test -p aip-execution --test integrations --test integrations_dns_refresh` -> `22 passed` and `6 passed` (controllable local resolver: update, unchanged, rejected private/loopback answers, unavailable resolver, in-flight call keeps its set, OAuth endpoint, interval task stops with the broker).
- `cargo test -p aip-service` -> config validation of `dns_refresh_seconds` passes (75 lib tests).
- MySQL job regressions that build the broker pass (see the EXEC-09 evidence file).

Not proven: refresh against a real DNS server or a real provider that rotates addresses; timing of the periodic task under load. The resolver is the system resolver in production and a fake in tests.

Linux CI (GitHub Actions, dispatched on main at `acbfe11f`): `Linux worker jobs` run 51935305362, job `worker-jobs` conclusion success (it includes the new steps for `job_nested_module_pin`, `integrations_dns_refresh`, `job_effects_cli`, `provider_modules` with the Mailpit v1.31.6 service, and the Node and Python module unit tests); the run's separate `mysql-managed-workers` job belongs to another change and was still running when this was written. `Database contracts` run 51935308274 conclusion success, including the new step `mysql_effects_cli` against mysql:8.4. A `Verify` run on main (51936751407, `e626c30f`) failed in clippy for lints in files this work did not touch (`model_usage.rs`, `stream_effects.rs`, `spikes/spike-v6-transport/src/privacy.rs`); no failure points at the changes of this item.
