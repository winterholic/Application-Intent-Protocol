# HTTP adapter and streaming contract review — 2026-12-08

Status: design review only. Keep existing AIP JSON protocol, auth, admission, planner, transaction and journal contracts unchanged.

## HTTP-01/02/07: external REST and OpenAPI

A: a separate application gateway translates REST into the existing SDK. It has lowest engine risk and can serve compatibility routes immediately, but contract generation and error mapping can drift.
B: a server-owned declarative route adapter maps fixed method/path, typed path/query/body fields and result/status to existing named AIP operations. The same authenticated principal, deployment contract, cost limits, idempotency key and error handling must reach the existing dispatcher. It must not bypass the normal runtime or expose raw SQL. Generate OpenAPI from the normalized route and operation facts, not independently authored schema.
C: arbitrary extension-controlled routing and raw responses. Reject as default: bypasses exposure, authorization and response-header safety.

Examples: GET /orders/{id} (typed id, existing read with row policy), POST /orders/{id}/cancel (transition plus idempotency), third-party callback to an authenticated trigger. Prefer A for one-off integrations and B only when repeated use justifies public contract change. Compare route collisions, escaped separators, duplicate query parameters, unknown fields, null versus absent, status mapping, authorization errors, commit uncertainty and no-store behavior. Header allowlist must exclude hop-by-hop, framing, cookies, CORS and authentication headers from extension data. No new public route or OpenAPI generation implemented.

## HTTP-03/04/05: multipart and streaming

A: existing bounded managed files plus direct object uploads and normal JSON operation referencing opaque handles. Reuse owner/bucket, reservation, expiry, cleanup and authorization gates. Supports common file upload workflows without multipart parser in the engine.
B: declarative multipart ingress and separately named stream capability. Require bounded per-part and aggregate bytes, strict header/boundary parsing, backpressure, deadline, disconnect cleanup and a clear transactional staging/commit boundary. Prefer mature parser dependency over handwritten multipart. Streaming responses need explicit terminal success/failure, no claim of mutation success before durable acknowledgement, and per-chunk resource limits.
C: unrestricted byte streams and extension-generated response headers: reject.

Use profile-image upload with metadata, bulk CSV import, and LLM token streaming as independent examples. AIP object multipart is not HTTP form-data support. MIME syntax is not content sniffing or malware scanning. Use a quarantine adapter for untrusted active content; do not automatically decompress arbitrary archives. Streaming external provider calls must retain destination pinning, credential redaction, cost accounting and ambiguous-effect classification. No public streaming or multipart contract implemented.

## HTTP-08/09/10: protocol and provider modules

A: existing gateway and named HTTP/webhook integrations. B: opt-in versioned provider adapters with narrowly typed inputs, explicit permissions, provider status mapping, stable effect identity and reconciliation. C: arbitrary protocol access from workers: reject.
For gRPC, first require an actual consumer and parity evidence; do not add a second core transport by default. For payment capture/refund, require distinct stable keys, provider reconciliation on unknown effects, and signed webhook verification. For mail/SMS/push, distinguish accepted versus delivered, bind recipients to authorized business data, and never retry an ambiguous mutation merely because a timeout occurred. Existing outbound broker and journal are the base, not proof of provider support.

## Implementation evidence in this batch

Managed file, object storage and managed-file response metadata share one bare type/subtype validator. Reject extra slash and invalid metadata before storage or response. Existing worker file reads use owner AND bucket in SQL before retrieving bytes. No data migration or file-content scanner is included. Existing old malformed stored MIME may fail response validation and should be audited before upgrade; do not rewrite it silently.

Acceptance requires real ingress/adapter cases, TS/Python parity, cancellation/expiry and negative authorization tests, actual provider fixtures, and a separate owner decision on new public wire/schema contracts.
