# HTTP-11: periodic DNS refresh for pinned integrations (2026-12-26, claude)

Status: implemented (`aip-execution` broker, `aip-service` config for PostgreSQL and MySQL services). Approved on 2026-12-26 as memo D4 option B.

## Problem
Named HTTP endpoints resolved DNS once at startup and pinned up to 32 vetted addresses for the process lifetime. A provider address change needed a restart, and because the resolved addresses were part of the broker fingerprint (which is part of the managed implementation digest) a restart after a move also fenced every in-flight durable job. Gate answers (PRINCIPLES 4): serves 1 and 7 (no per-app code, official extension keeps server control); tension with 4 (a moving address set must stay verifiable) which is why vetting is unchanged. Caller range is not widened; apps write one optional number.

## Chosen design
- `Broker::refresh_dns` / `refresh_endpoint_dns` re-resolve each hostname endpoint (and its OAuth token endpoint) through a `Resolver` trait (`SystemResolver` = product default, 2 s deadline). The answer is deduplicated and must pass `vet_destination` exactly as at startup: 1 to 32 distinct addresses, URL port, public addresses only unless the endpoint has `allow_private_networks`, loopback only with `allow_loopback` and a loopback URL, IPv4-mapped and special-use ranges refused. One violating address rejects the whole answer.
- Outcomes: `Unchanged`, `Updated` (new pinned client for later calls), `Rejected`, `Unavailable`, `NotApplicable` (IP literal). On `Rejected` and `Unavailable` nothing is swapped, so a hostile or broken resolver can only leave the destination as last vetted. `pinned_addresses(name)` exposes the state.
- A call clones the pinned client once at its start; an in-flight call (including the whole body read) stays on its set while later calls use the new one. Old keep-alive connections die with the old client.
- Service: `integrations[].dns_refresh_seconds`, default 300, 0 disables, max 86400. One background task per hostname endpoint holds only a weak reference and is aborted when the broker drops. Applies to both services through `build_broker_with_webhooks`.
- Fingerprint scope (the question the memo left open): the fingerprint covers configuration including host names (the URL), method, limits, secrets, OAuth identity, and no longer the resolved addresses. Broker ABI `aip-http-broker-v1` to `v2`. `dns_refresh_seconds` is operational and not in the fingerprint, like the circuit breaker.

## Alternatives
- Keep and document (rejected: restart plus fence on every provider move).
- Keep addresses in the fingerprint and fence on change (rejected: makes refresh equal to an outage for queued jobs; the host name already names the trust decision).
- Refresh only on connection failure (rejected: a stale-but-reachable address would never move; failure-triggered refresh remains a possible addition).
- Webhook senders: unchanged, they already resolve and vet per call.

## Compatibility
The broker fingerprint value changes for every deployment with integrations, so jobs accepted before the upgrade end once with `WIRE.IMPLEMENTATION_CHANGED` (same event as the EXEC-09 digest change, documented in MANAGED-EXECUTION.md). Contract, facts and deployment digests are unchanged. New config field is optional. Default is on; `dns_refresh_seconds: 0` restores the startup-only behaviour.

## Security
Rebinding to private, loopback, link-local, metadata or mapped addresses is refused by the same function that guards startup; the token endpoint is held to the same rule. No answer is partially used. Staleness is bounded by availability of DNS, not by trust: a failing resolver keeps the last vetted set. Not covered: a vetted but attacker-chosen public address (public DNS is trusted to the extent the host name is trusted, as at startup).

## Evidence
`crates/aip-execution/tests/integrations_dns_refresh.rs` (6 tests, real loopback providers on two addresses sharing a port, controllable resolver): move observed on the provider side, in-flight call finishes on its original address, seven hostile answer shapes rejected with the old pin still serving, resolver failure and hang cut at the deadline, public-name pin moves without a connection and rejects rfc1918/loopback/metadata/mapped/ULA/CGNAT/this-network answers, private-network opt-in endpoints, IP literals, OAuth token endpoint vetted, fingerprint unchanged by a move but changed by a different host, background task applies a move and stops after drop. Unit/regression: `integrations` 22/22.
Not covered: real DNS server (system resolver path is exercised only structurally), MySQL service live run (shares the code path; compile-checked).
