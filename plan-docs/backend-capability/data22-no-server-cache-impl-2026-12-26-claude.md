# DATA-22 no server query cache: implementation evidence (2026-12-26)

Decision: [DATA-22 record](../decisions/DATA-22-server-query-cache-2026-12-26-claude.md). No server cache was added; the
`private, no-store` reply contract and the client-side opt-in cache are pinned by tests.

- `spikes/spike-v6-transport/tests/server_cache_none.rs`: freshness after external write, permission change, redeploy,
  `now`, actor switch; `maxAgeMs` and `deps`; cache headers on all endpoints and refusals.
- `spikes/spike-v1-fixture/tests/no_server_cache.rs`: no `cache` declaration.
- `product/SDK.md` and `product/SUPPORT.md`: what is and is not cached.

CI wiring: `focused-recovery.yml` (both tests).
