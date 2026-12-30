# HTTP-05 / HTTP-04 / RT-11: streaming operation, outbound stream and model call (2026-12-26, claude)

Status: implemented on PostgreSQL. Founder approved implementing the recommended designs of memo `http-job-communication-package-2026-12-26-claude.md` (D1) as new public contracts on 2026-12-26. MySQL is explicitly unsupported (see Compatibility). PRINCIPLES gate 4 (verifiable, nothing silent) and 7 (explicit authorization, fail closed) applied to each choice below.

## Problem
Operations were terminal: one reply after the extension finished. A caller could not receive incremental results (tokens, progress), and an extension could not read a provider's streaming response, so no AI model call had a common, governed path. Each answer had to avoid three silent hazards: unbounded buffering when a consumer is slow, a stream that keeps running after the caller lost access, and a provider call that is repeated or unaccounted after a failure.

## Chosen design
1. New operation kind `operation stream` (HTTP-05). Facts: `kind:"stream"`, `chunk` record, `maxChunks` (default 1024, ceiling 100000), `maxBytes` (default 1 MiB, ceiling 16 MiB), deadline up to 10 minutes, `access` limited to `http.<name>` / `model.<name>`, `internal` refused. The same facts come from `.aip`, `.e.ts`, `.e.py`, `.h.ts`, `.h.py`. Non-stream operations and their digests are unchanged.
2. Wire `POST /operation/stream` as SSE: `chunk` frames, then exactly one `done` (declared output) or `error`. Pre-stream refusals are ordinary JSON. Backpressure is end to end: the extension's `ctx.stream.emit` resolves only after the frame was written and flushed to the caller. A caller that disconnects or stops reading (write timeout) cancels the worker. Authorization is checked at start and re-evaluated (principal and operation `allow`) at least every second and before the terminal frame, so a revoked caller gets `error`, never `done`.
3. SDKs: TS `client.stream()` returns an async-iterable with `result` and `cancel()`; Python `Client.stream()` (sync) and `astream()`. Both validate seq order, `maxChunks`, chunk and output types and the contract fingerprint, and refuse a missing terminal frame (`CLIENT.STREAM_TRUNCATED`). Generated typings include the chunk type.
4. Outbound stream (HTTP-04): a named integration may be a stream endpoint (`format sse|ndjson`, frame/total/count/time caps). The extension reads it with `ctx.http.stream`, pull-based, so a slow caller paces the provider through TCP. It reuses the integration's destination pinning, DNS refresh, secret header/OAuth and circuit breaker. Every provider call is journaled in `aip_stream_effects` before contact and settled at the end; a key is replayed only after a certain not-sent outcome.
5. Model call (RT-11): `access model.<name>` binds to a server-side model (own SSE endpoint carrying the credential, provider model id, input/output limits, optional token budget). The extension sends only a typed request (text messages, maxTokens, temperature); the budget is reserved atomically before the call and reconciled to provider-reported usage.
6. Progress for durable jobs stays on the existing durable path (memo option B): `ctx.events.publish` in the job and `client.events.watch` for the caller. No streaming job variant was added.

## Alternatives considered
- Job plus event streaming only (memo option B) for HTTP-05: kept for jobs, but it is not a live pipe and adds a job for every interaction; a sync stream is needed for tokens.
- Reuse `/operation` with chunked JSON: no typed per-frame contract and no clean terminal/error distinction. Rejected.
- WebSocket wire: the transport has WebSockets for realtime reads only; SSE is simpler, proxies handle it, and there is no inbound traffic to carry. Not built.
- Resume of a broken stream by `Last-Event-ID`: would need durable chunk storage per call. Not built; a broken call is a new call and the outbound journal prevents duplicate provider calls.
- Buffer the provider response and replay it to the caller: unbounded memory and hides slow consumers. Rejected for the pull design.
- Provider-specific model parameters passed through: would let extension code spend more, route to other models or send tools. Rejected; the typed request is the data scope.
- Charge after the call only: concurrent calls could overshoot the budget and a crash would lose the charge. Rejected; reserve first, refund on clean end, keep the reservation otherwise.
- Per-principal (token) budget: `owner` is the actor id, matching the journal scope; per-token budgets would be bypassable by opening more sessions.

## Compatibility
Additive. New DSL keywords only on `operation stream`, new facts/descriptor lifetime `"stream"`, new route, new wire codes (`WIRE.STREAM_CANCELLED`, `WIRE.STREAM_CHUNK_INVALID`, `WIRE.STREAM_LIMIT`, `WIRE.STREAM_EFFECT_SETTLED`) and client codes (`CLIENT.NOT_STREAM`, `CLIENT.STREAM_ONLY`, `CLIENT.STREAM_TRUNCATED`, `CLIENT.STREAM_UNFINISHED`), new optional config (`integrations[].stream`, `workers.models[]`), two new infrastructure tables created at startup or by `provision`. The integration fingerprint changes only when stream or model settings are configured. Existing applications keep identical facts, digests and fingerprints. Older SDK catalogs without a stream lifetime never offer `stream()`.
MySQL: stream operations and `/operation` are PostgreSQL only; the capability catalog reports `available:false` and the route answers `WIRE.ADAPTER_UNSUPPORTED`. A MySQL variant of the journal and ledger was not built.
Server startup fails closed for: a stream naming an unconfigured integration/model, outbound/model access without `effect managed`, a stream using a fixed endpoint (or a job using a stream endpoint), `http.<endpoint>` of a model's endpoint, a model in a job, outbound streams without a deployment fence.

## Security
- Credentials (integration secret headers, OAuth, model keys) live in server configuration and environment variables; the extension and caller never see them. The caller's token and key are not forwarded to a provider.
- A model's endpoint is exclusive to the model (credential scope) and unreachable as `http.<name>`.
- Authorization is enforced for the lifetime of the stream, not only at start. Cancellation and revocation close the provider request.
- Resource bounds: maxChunks/maxBytes, per-frame and total provider bytes, provider frame count, response deadline, 4 open outbound streams per call, per-principal worker slots.
- An uncertain provider outcome is never repeated (journal) and a model call that may have been billed stays charged (budget fails closed). Budget refusals never reach the provider.
- Known limits: the journal key is scoped to the actor, so two sessions of one actor share keys and budget; the budget is per actor and fixed window; chat-completions is the only model protocol.

## Evidence
`plan-docs/backend-capability/http-streaming-impl-2026-12-26-claude.md`. A real provider proof for RT-11 remains open (no billed or external account was used).
