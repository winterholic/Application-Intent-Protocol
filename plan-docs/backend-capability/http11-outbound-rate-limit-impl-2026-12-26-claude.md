# HTTP-11 per-endpoint outbound rate limit: implementation evidence (2026-12-26, fu2)

Decision memo: `plan-docs/decisions/HTTP-11-outbound-rate-limit-2026-12-26-claude.md`. Source commits on main: `8eeebe5a` (feature), `e626c30f` (CI wiring).

## What exists

- `aip_execution::egress` (limits, scopes, `EgressLimiter` trait); the Broker admits every call (and stream open) after breaker admission and before OAuth/send. The limits are not part of the endpoint fingerprint.
- Shared counters: PostgreSQL `aip_rate_limits` through `RateLimiter::check_all` (all scopes of one call in one transaction, sorted locks); MySQL `aip_egress_limits` (one `INSERT .. ON DUPLICATE KEY UPDATE` per sorted scope under READ COMMITTED, rollback on any refusal, bounded reclaim).
- Config: `workers.integrations[].rate_limit` (endpoint-wide) and `principal_rate_limit`, each `{limit, window_ms, burst, burst_window_ms}`, validated at load.
- A throttled call is a certain not-sent: journaled `FAILED {"code":"WIRE.INTEGRATION_RATE_LIMITED","retryableHttp":true}` and repeatable under the same key, never UNKNOWN. No limiter, or counters unreachable: `WIRE.INTEGRATION_LIMIT_UNAVAILABLE`, nothing sent. A server with a declared limit and no installable counter refuses to start. `--lookup` bypasses.

## Executed verification (local, PostgreSQL 17 cluster and MySQL 8.4 container)

- `cargo test -p aip-execution --test egress_broker --test rate_limit`: 7 and 6 passed.
- spike-v6 `cargo test --test egress_limit -- --test-threads=1`: 5 passed (two brokers and pools racing on one counter, atomic scopes, burst, fail closed, Node and Python jobs across two servers).
- `cargo test -p aip-migrate --features mysql --test mysql_egress -- --ignored`: 4 passed; `cargo test -p aip-service --features mysql --lib -- --ignored mysql_throttled`: 1 passed (two MySQL instances share the limit; refusals are FAILED not UNKNOWN; identical retry allowed, changed input is `IDEMPOTENCY_MISMATCH`; counters renamed away gives `WIRE.INTEGRATION_LIMIT_UNAVAILABLE` and nothing is sent).
- Negative check: replacing the `admit_egress` call by a no-op made all 5 `egress_limit` tests fail; restored.

## Linux CI

- `Database contracts` run `51936650681` on `e626c30f`: success (includes `mysql_egress` and the throttled-effect test).
- `Linux worker jobs` run `51936648226` on `e626c30f`: see `followups2-2026-12-26-claude.md` for the final conclusion.

## Limits

Fixed-window counters (like the inbound limiter): a burst at a window edge can admit up to 2x the limit across the boundary. Webhook senders are not limited. The principal of a call is the job owner digest; calls without one share the `(system)` bucket. Process-local state is not used, so a restart does not reset counters.
