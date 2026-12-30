# Realtime contract review (RT-01..04) — 2026-12-08

Status: proposed follow-up, not approval of a new DSL, channel ACL, schema or wire contract. Product path only.

## Current executable boundary

- `spikes/spike-v6-transport/src/realtime.rs`: exactly one subscription per connection. Event streams use an owner-scoped durable cursor; read subscriptions use full snapshot/changed rows and a digest, not a resume cursor. Read polling reuses subscriber authorization. The in-process change signal is an optimization; periodic polling is the cross-instance fallback.
- `run_ws` accepts ping/pong/close after subscription and rejects other inbound messages. It has bounded writes, heartbeat and connection lifetime. This is not a bidirectional application-command channel.
- `product/INFRASTRUCTURE.md` and `product/MANAGED-EXECUTION.md`: current event ACL is principal owner plus revocation generation; a publisher's operation allow rule is not a reader membership policy. Do not encode group membership by guessing stream names or copying an owner token.
- TypeScript `subscribeRead` first slice reuses the current SSE endpoint and generated read descriptors. No server contract change. It does not cache the snapshots or automatically reconnect. Previous session connections are aborted on replacement. Python/query-WebSocket parity and end-to-end acceptance remain.

## RT-02 reconnect candidates

| Option | Contract | Cost and failure boundary |
| --- | --- | --- |
| Explicit reconnect (existing) | event cursor from successfully consumed events; query reconnect has no cursor | least hidden behavior; repeated application logic |
| Opt-in bounded SDK retry | capped backoff with jitter, abort signal, finite attempt/time budgets, caller-selected transient errors; no retry on authorization/contract/deployment error | useful for UI; must never retry forever, restore stale data or reuse previous session |
| Implicit infinite retry | transparent background loop | reject: connection load, revoked-session loops, stale snapshots and cancellation ambiguity |

Prefer opt-in bounded retries only after tests for EOF/partial frame, cursor expiry, duplicate/nonmonotonic delivery, user callback failure, cancellation while asleep/reading, session replacement and deployment changes. For events, a cursor is a delivery checkpoint, not an exactly-once effect receipt; the application must checkpoint after successful consumption. On CURSOR_EXPIRED, stop and let the application explicitly reconcile current state. For queries, start with a fresh snapshot and replace rows wholesale. No automatic fallback from an expired event cursor to zero.

## RT-03 group membership and tenant channels

Use cases: a chat room whose member is removed mid-connection; SaaS workspace role changes; an organization announcement delivered by another service instance.

A. Existing declared resource read subscription + normal public transitions: chat messages or announcements are records, so membership and filtering remain application policy. Low new infrastructure cost; polling and full-result size bounds make high-frequency fan-out less efficient. Verify a membership revocation produces only authorized rows or terminates the subscription, and that cross-instance commits are visible.

B. Opt-in group event capability: explicitly declare channel identity and member read/publish policy, separate event sequence from owner stream sequence, and apply revocation/authorization fences before delivering retained events. Needs shared durable channel state, member/role change fencing, retention, budgets, and database migration. A channel identifier is not a credential; never send retained history merely because the subscriber was previously allowed. Costs grow with subscribers and replay windows; benchmark separate instances and large groups before fan-out optimization.

C. Copy event per member to current owner streams: no new reader ACL but revocation of group membership does not revoke already queued payloads by default; fan-out storage and write costs scale with membership. Unsuitable as a default for private group data. Public broadcast is a separate policy.

A is the first practical acceptance fixture; B is a possible opt-in design when measured needs exceed A. C is not an automatic security substitute. SEC-02 tenant semantics must be reviewed before introducing B. No shared group event storage implemented in this batch.

## RT-04 bidirectional operations

A. Keep existing authenticated read/event subscription as receive path and submit normal typed /apply or /operation calls for commands. Reuses row policies, idempotency, journal, input/output validators and budgets. For chat this covers durable send/receive; presence/typing can be separate bounded ephemeral capabilities if needed.

B. Add an opt-in typed WebSocket command envelope over the same execution path: explicit command id, correlation, outcome/error and replay contract; every command must repeat authorization and budget checks. Define bounded queue and in-flight commands, heartbeat, slow client behavior, and cancellation. Reconnect is not proof that a previous command failed. No general endpoint/raw SQL/worker escape is permitted.

C. Allow unrestricted socket handlers: rejects the common policy/execution contract and recreates app backend boilerplate; keep truly special algorithms in declared extension boundary instead.

Prefer A for durable operations and evaluate B only if actual interactive traffic or connection overhead justifies it. Presence is not durable membership, typing is not a business transaction, and a successful socket write is not a committed command. No bidirectional protocol added.

## Acceptance follow-up

- Typed TS and Python parity: filter/sort/pagination, denied fields, malformed rows, snapshot then changed, session and deployment change, abort and reconnect.
- Two independent service instances and principals: authorized room messages, cross-room isolation, membership withdrawal before and during send/replay, no stale payload on reconnection, actual database fences.
- Slow reader, many sockets and inbound flood: enforce byte/connection/call budgets without starving regular reads; no unbounded buffer; test duplicate command ids and unknown commit outcomes if B is approved.

Existing 1.0 release blockers and prior unverified implementations remain; no DONE promotion.

## 2026-12-15 implementation boundary

- A TS or Python event iterator is scoped at creation, including before its first iteration. A TS read subscription is also scoped at creation and starts a fresh snapshot only on a newly created subscription. No stale subscription may adopt renewed credentials.
- Browser WebSocket callbacks can return a promise. The SDK processes callbacks serially and advances `lastCursor` only after successful consumption while the connection remains active. On failure/overflow it closes with `CLIENT.CONSUMER_ERROR` and retains the last confirmed checkpoint; the caller may explicitly reconnect. Up to 16 queued events / 1 MiB of queued frame bytes, in addition to the currently consumed event, are allowed. A callback already started cannot be undone by abort; its late completion cannot advance the closed connection. Consumers must still be idempotent, especially if their effect completes but the connection closes before the checkpoint is recorded.
- The server refuses malformed event pages before sending frames, including cursor gaps, missing payloads, and page tails that exceed the last event. HTTP polling retains the existing opaque cursor contract. SSE already discards partial EOF frames; that behavior remains unchanged. Group channel ACL and automatic reconnect remain unapproved/unimplemented.
