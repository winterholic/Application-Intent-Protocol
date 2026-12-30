# AI and data adapter contract review (RT-10..14) — 2026-12-08

Source review and partial implementation; no new public DSL, database support or release claim.

## RT-10 RAG

The current product uses a named corpus, owner-scoped authorization, PostgreSQL JSONB vectors, bounded exact cosine ranking and named embedding/chat providers. The engine now checks owner/corpus on returned chunks even for a replacement store, rejects per-batch cardinality mismatch, bounds overlapping chunk allocation before materializing chunks and refuses answer on a search-only corpus before embedding. This does not establish a malicious custom store as trusted; tenant and document ACL remain design decisions. Compare:
- Keep owner-private corpus and explicitly reconcile document revisions from a trusted server (compatible default).
- Opt-in declared document membership policy with authorization before retrieval and before result publication; enforce in storage, avoid post-filter-only retrieval, fence membership and document revisions across instances.
- External ANN or hybrid adapter through RagStore with the same scope and profile validation; benchmark against exact cosine oracle before adoption.

Require deletion/reindex concurrency, provider failure, duplicate chunk IDs, storage scope, retrieval oracle and cost tests. No shared tenant corpus or ANN claim.

## RT-11 model provider

Existing EmbeddingProvider and AnswerProvider are reusable in trusted server code. Existing named HTTP broker has secret/endpoint policy, deadlines and effect journal for declared jobs; RAG's configured model endpoint is a different trusted deployment boundary. Prefer a named, bounded model capability over arbitrary client-supplied endpoint, headers or model credentials. Two candidates: reuse typed HTTP adapter for provider-specific payload and schema validation; or add a dedicated typed model abstraction for generation/embedding, usage, cancellation and token budgets. The latter needs a documented distinction between actual provider usage and conservative estimates, provider error mapping, no implicit retries after unknown billed effects, output schema enforcement, streaming/backpressure and data retention policy. Do not make tool calls from generated text automatically. No new general model API or provider billing guarantees.

## RT-12 Mongo/Redis

Native adapters already expose named grants, allowlisted collections/prefixes, command/input and resource bounds. MySQL write extensions use saga compensation and durable jobs use journaled effect keys (see c6211436, f11fe03f). These do not provide a distributed atomic transaction. Distinguish read-only caching, durable external effects, retry-safe replacement and ambiguous non-idempotent operations. The current Redis lrange change rejects malformed explicitly supplied indices instead of treating them as missing. Mongo app-specific commands and generic capability expansion should be separately reviewed. Verify real native stores, cross-prefix denial, timeouts, wrong-type values, compensation conflicts and lost responses. No unrestricted commands or raw query escape.

## RT-13 MySQL scope

Current MySQL 8.4 adopted-schema path includes relational read/write, deployment fences, jobs, external effect journals, owner events polling, managed files, messaging/handlers and optional Mongo/Redis; commits 0aead5f8, bb6cc094, 1d2efaa6, 2caa96098, fbe8e794, a0daf811 document those slices. f8515312 records historical Linux CI. Current service rejects objects, broker, RAG, static/file mounts, and its built-in rate limiter (explicit null plus external proxy policy required); realtime push is disabled. This differs from PostgreSQL, and PostgreSQL-specific newer DATA/SEC features need per-dialect verification. MariaDB is separately refused by the runtime gate; similar SQL does not establish parity. Prefer explicit capability matrix and same semantic test corpus with actual engine evidence; do not remove existing rejection gates to simulate support. Managed runtime documentation corrected; no DB adapter runtime expansion or release promotion.

## RT-14 other databases

Do not implement dialects speculatively. SQLite fits local/single-node workloads but lacks the current distributed locking model; MSSQL and Oracle require their own identifier, pagination, transaction isolation, identity, migration and driver contracts. Compare a read-only adapter over existing schemas against a full managed adapter only when a concrete application requires it. Minimum adapter acceptance: explicit engine/version, typed parameter binding, identity/null ordering, row/field authorization, deployment fingerprint and transaction fence, rollback/unknown commit, migration/adoption and unsupported-feature refusal. No silent PostgreSQL fallback and no support claim from compiler-only fixtures.

All RT-10..14 remain in progress; new regressions need actual CI/runtime evidence. Existing release blockers unchanged.
