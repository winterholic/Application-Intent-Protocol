# DATA-22 server query cache: decision record (2026-12-26)

Status: decided by delegation of the founder. Decision: **the server does not provide a query-result cache.** The documented
alternative (an opt-in client cache driven by the reply, plus `private, no-store` on every JSON reply) is the supported
path and is pinned by regression tests.

## Acceptance bar

The checklist row asks for a cache only if "stale data after write, permission change or deploy" and "leakage to another
actor" can both be ruled out. A cache that is merely usually right is a data-exposure bug, so the bar is a key and an
invalidation set that cover everything a result depends on.

## What a /read result depends on, and what the server can observe

| Dependency | Observable by the server? | Consequence for a shared cache |
| --- | --- | --- |
| Rows written through AIP `/apply` | Yes, resource tag | Invalidatable, but only within one process |
| Rows written outside AIP (adopted MySQL/PostgreSQL schemas, other applications, jobs, migrations, `psql`) | No | Stale until TTL. Adoption is a supported mode, so this is not an edge case |
| Other server instances | Only with a new shared invalidation bus | Stale on every other instance, per write |
| Row policy that reads related rows or data fields (`rows read when ...`) | Not as a name list: `deps` lists resources of the query, not every table a policy predicate or field policy touches | A permission change in a table outside `deps` does not invalidate |
| Policy using `now` | Per request only | Result changes with the clock without any write (the planner already marks these `maxAgeMs: 0`) |
| Actor, actor binding, principal revocation, delegation grants (SEC-07) | Per request | The key must include actor and delegation scope, and a binding or revoke change must purge the entries |
| Field read policy and encrypted columns | Per request | Key explosion, and a cached decrypted value would outlive a key rotation |
| Deployed definition and migrations | Fence checked per request | Needs a definition digest in the key and a purge on migrate; the fence race is already subtle (see `deployment_fence.rs`) |
| MySQL adapter | Same as above, no change feed | Same |

A correct design needs (a) a shared invalidation channel between instances, (b) a change feed or triggers on every table any
policy touches, including tables AIP does not own, and (c) per-request evaluation of time and actor scope. (b) cannot be
offered on adopted databases without writing triggers into a customer schema, which AIP does not do. Without (b), the stale
window equals the TTL, and a revoked permission would keep returning rows during it. That fails the acceptance bar by
construction, not for lack of effort.

Cost side: a cache hit saves one bounded read of at most `budget rows`, and every read already has a deadline and a cost
budget. Nothing in the repository's measured evidence shows read latency that this would remove; the client cache already
absorbs repeated identical reads for the single user who issued them.

## Alternatives considered

1. Opt-in server cache keyed by actor/policy scope + definition digest, invalidated by resource tags, TTL-bounded
   (the recommended option in the brief). Rejected: the rows above marked "No" make the invalidation set incomplete, and
   the opt-in does not help, because the author who opts in cannot know what an adopted schema's other writers do.
2. Cache only for managed PostgreSQL with no external writers. Rejected: there is no way to prove the "no external
   writer" premise from the server, and the value of the feature would be gone for the adoption mode.
3. HTTP-level caching with ETag/Cache-Control. Rejected for the same reasons and because shared intermediaries cannot see the
   actor scope. All JSON replies are `private, no-store`.

## The alternative that is implemented and pinned

- Every JSON reply (`/read`, `/apply`, `/status`, `/capabilities`, errors, unauthenticated refusals) carries
  `cache-control: private, no-store` and no `etag`, `last-modified` or `expires`
  (`spikes/spike-v6-transport/src/lib.rs`, `json_cache_header`).
- A `/read` reply carries `deps` (resource names the result depends on) and `maxAgeMs`: at most `READ_CACHE_MS` (1 s), `0` when
  the planner bound `now` (time-dependent), clamped to the remaining token lifetime. The SDK cache
  (`spikes/spike-v5-sdk/sdk/cache.ts`, used through `client.cache.read`) is the only cache: per client, per actor epoch,
  invalidated by write tags, bounded size, LRU, and it never reuses a response across actors or after a write by the same
  client. It cannot know about external writes either, which is why `maxAgeMs` is short and the client opts in per call.
- No definition syntax for caching exists. A `cache` declaration is refused (unknown key), not silently ignored.

## Regression evidence

- `spikes/spike-v6-transport/tests/server_cache_none.rs` (PostgreSQL): interleaved actors see only their rows, an external
  INSERT, a data-driven permission flip in both directions, a tightened redeploy and a later `now` are visible on the next
  request; `maxAgeMs` is `0` for a `now` policy and `READ_CACHE_MS` otherwise; every endpoint's reply has `private, no-store`
  and no validators, including refusals.
- `spikes/spike-v1-fixture/tests/no_server_cache.rs`: three placements of a `cache` declaration are refused.
- Existing: `spikes/spike-v5-sdk/sdk/cache.test.ts` (tag invalidation, actor epoch, overlapping reads, eviction),
  `spikes/spike-v6-transport/tests/v12_typed.rs` (header on typed reads).

## Revisit conditions

Reconsider only if AIP gains a change feed over every table a policy reads (for example logical replication for managed
PostgreSQL with a documented no-external-writer mode) together with a cross-instance invalidation channel, and a measured
read-latency problem that the client cache cannot address. That would be a new decision with its own wire fields.
