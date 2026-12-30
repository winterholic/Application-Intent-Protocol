# RT-02 event resume: `events/head` and live reconnect evidence

Status: implemented 2026-12-27 (founder approved recommended designs as new public contracts). Author: Claude.

## Problem

`consumeEventWebSocket` (TS) and `events.consume_websocket` (Python) reconnect within a bounded budget, but the only recovery from
`WIRE.CURSOR_EXPIRED` was "re-read your state and pick a consistent cursor" with no way to learn which cursor that is. A client
that guessed `"0"` replays pruned history as a gap, a client that guessed a number can skip events. Retention expiry, revocation
and disconnect behavior had only been proven against a synthetic TCP peer, never against a worker-enabled service.

## Chosen design

- New managed route `POST /events/head`, body exactly `{stream}`. Response `{ok, cursor}`: the newest event cursor of the caller's own
  owner-scoped stream, `"0"` when nothing was ever published. Same gates as `/events/read`: principal session, pinned contract,
  stream must be declared by a job (`events.<stream>`), otherwise `WIRE.NOT_EXPOSED`; extra fields `WIRE.BAD_REQUEST`.
- Resync protocol (documented): read head, read application state, resume after head. Events committed between the two reads are
  redelivered, so consumption must be idempotent (already the documented rule; there is no exactly-once claim).
- Stores: `aip_execution::events::Store::head` (PostgreSQL) and `MysqlEventStore::head` (MySQL), both validate stream bounds
  (`head`, `retained_from`) so a corrupt row is refused rather than returned.
- SDK: TypeScript `client.events.head(stream)`, Python `client.events.head(stream)`; transport route lists and admission class
  (`Managed`) updated. No automatic resync was added; the app stays in control (reconnect helpers still end with a typed terminal
  error and `lastCursor`).
- Two SDK defects found by the live test and fixed: (1) TS `connectEventWebSocket` closed a stale session with code 1008, which
  clients may not send (WHATWG allows 1000 and 3000-4999), so a revoked principal produced an uncaught `InvalidAccessError` after the
  terminal outcome; now 1000 with the code as reason and the close is guarded. (2) Python `consume_websocket` let `URLError` /
  `RemoteDisconnected` from the reconnect-time `/session` check escape as a raw exception; they are now classified like a dropped
  socket (transient `CLIENT.NETWORK_ERROR`, same budget).

## Alternatives rejected

- Server-side automatic "latest" fallback or a `latest` token in `after`: silently skips events; contradicts the no-guessed-cursor rule.
- Returning head inside the `CURSOR_EXPIRED` error frame: leaks nothing new but widens an error shape for every consumer and cannot
  be used by REST polling clients; a separate route is explicit and testable.
- A query-digest resume: not applicable to event streams (different wire).

## Compatibility

Purely additive: a new route and SDK method. Existing routes, facts and digests are unchanged. The route is part of the managed
path list; older SDKs simply do not call it. The 1008 to 1000 close change is client-side only.

## Security

Owner scoping: the head is read with the caller's owner digest, so another principal's stream is invisible (a different principal
sees its own, empty or distinct, head). Undeclared stream, unauthenticated request and extra fields fail closed. A revoked principal
is refused at `/events/head` like any managed route. The test adapter used for Python is test support, not a product dependency.
