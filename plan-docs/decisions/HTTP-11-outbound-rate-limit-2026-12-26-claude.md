# HTTP-11: outbound rate limit of named HTTP integrations (decision, 2026-12-26, claude)

Founder approval: implement the recommended design B of the 2026-12-26 follow-up memo as a new public configuration contract.

## Problem
A job effect can call a named HTTP integration as fast as its worker runs. The circuit breaker only reacts to failures, and the only `rate_limit` in the service config is the inbound per-account quota. An operator whose provider allows N calls per minute had no way to make the server stay under N, across several instances, without losing the "a call that was not sent is certain" property the journal depends on.

## Design
Principles gate (docs/PRINCIPLES.md section 4): this is execution authority and server behaviour, not request freedom. The extension still names only a registered integration and JSON; the operator decides the rate. No DSL syntax, no wire field, no authoring-form change. It adds operator configuration, one registry code pair and one infra table on MySQL.

- Config (per `workers.integrations[]`): `rate_limit` (one bucket for the endpoint, all callers, all instances) and `principal_rate_limit` (one bucket per principal that triggers calls). Both are `{limit, window_ms, burst?, burst_window_ms?}`. `limit` 1..1,000,000, `window_ms` 100..86,400,000, fixed window; `burst` (<= limit) with `burst_window_ms` (default 1000, <= window_ms) is a second, shorter window of the same bucket. Unknown fields are refused. Validation is at startup (`INTEGRATION_CONFIG`), naming the setting, never the URL.
- Counting: `aip_execution::egress` owns the policy types and the scope names (`sha256(["aip-egress/1", kind, tier, [endpoint(, principal)]])`: the stored names carry neither the integration name nor the principal). Counting is a trait (`EgressLimiter`) installed once into the `Broker`. PostgreSQL reuses the inbound primitive (`rate_limit::RateLimiter`, `aip_rate_limits`, `statement_timestamp()` windows, row locks, bounded reclaim and eviction) through a new `check_all`: every scope of a call in one transaction, locked in sorted order, rolled back as a whole when any scope refuses, so a refused call spends no quota anywhere. MySQL has no such primitive, so it gets `aip_egress_limits` (additive DDL in bootstrap and `adopt-external --apply`, checked at startup) with the same contract: one `INSERT ... ON DUPLICATE KEY UPDATE` per scope on the database clock under READ COMMITTED, sorted lock order, rollback on refusal.
- Where it applies: inside `Broker::call_as`, so job effects on both adapters and the MySQL mail sender all pass it. Order: circuit breaker admission first (an open circuit spends no quota), then the limiter, then OAuth token and send. A refusal is not a provider failure and does not count toward the breaker. Dropping the future while waiting frees a half-open trial like any pre-send exit.
- Principal: the job owner digest (`DurablePrincipal` owner) on both adapters; calls without a principal (mail) share the `(system)` bucket.
- Outcome and journal: new certain-not-sent errors `RateLimited{retry_after_ms}` -> `WIRE.INTEGRATION_RATE_LIMITED` and `RateLimitUnavailable` -> `WIRE.INTEGRATION_LIMIT_UNAVAILABLE` (both `Err(Some(code))` in `http_effect_outcome`, added to the retryable receipt list). The effect row becomes `FAILED {"code":..,"retryableHttp":true}` with the request digest kept, never `UNKNOWN`, never `SUCCEEDED`, and the same key can be sent again. The retry-after value is not stored (the journal result shape is fixed) and not given to the extension; the extension can use `ctx.retryLater`.
- Fail closed: no limiter installed, counters unreachable, a lock wait or decision longer than 6 s, malformed scope: the call is not sent. A service that declares a limit and cannot place counters (no deployment fence; MySQL without `aip_egress_limits`) refuses to start.
- Not in the integration fingerprint (like the breaker): when a request is sent, not what it means. Existing definitions and journals keep the same digests (tested).
- Exception: `aip service jobs effects settle --lookup` is a single call an operator sends by hand; it bypasses the counters.
- Not covered: outbound webhook senders (subscriber URLs, no per-endpoint identity), Redis/Mongo native calls.

## Alternatives rejected
- Keep breaker plus provider-side limits (memo option A): does not protect the provider from the server's own burst and gives operators no knob.
- In-process limiter: simple but wrong across instances; the limit would silently multiply by the instance count. Rejected for both adapters.
- Reuse `WIRE.RATE_LIMITED`: that code means the inbound quota, is treated by the SDKs as "refused before the journal" and retried with the same key. A job effect refusal is a different cause, class and place, so it gets its own code.
- Token bucket: needs a new primitive; fixed window plus a burst window reuses the audited inbound one and is enough to protect a provider. The window-boundary doubling is documented.
- Queueing or delaying throttled calls inside the server: hides latency from the job deadline and holds a worker lease; the job (retryLater, journal repeat) already is the queue.

## Compatibility and security
Additive configuration: absent fields change nothing. Fingerprint, journal digest and wire surface of existing apps are unchanged. A MySQL deployment that sets a limit must re-run `adopt-external --apply` once; without it startup fails with a clear message. Scope names are one-way digests; the table holds no URL, name or principal. Scope growth: PostgreSQL evicts the soonest-ending windows beyond 100,000 scopes (inbound rule); MySQL reclaims ended windows 128 per check and has no live-scope cap (documented). Fixed windows allow up to twice the limit across a window boundary.
