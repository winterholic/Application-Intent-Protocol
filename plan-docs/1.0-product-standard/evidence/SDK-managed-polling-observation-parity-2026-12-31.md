# Managed SDK polling and observation parity — 2026-12-31 KST

Scoped SDK-02, OPS-03, JOB-01/02, HTTP-06 consumer-side implementation and regression evidence; no native engine acceptance or release promotion.

Base 2561484a19f93e92b9158a4f3af56bfe391404f2; verified implementation main 9a35e03354f70674e1fd07025351b5a97284d1fd.

- TypeScript job wait and event watch snapshot plain polling options, reject explicit null where only omission is supported, and brand-check AbortSignal. Enqueue delay and event cursor/limit use defaults only when omitted. Per-observation cancellation races remove their listener after settlement rather than accumulating reactions on a single pending promise. Existing read-only observation, session scope, timing and cancellation semantics remain; no automatic job mutations or retries added.
- Python verification status, consent list, export retrieval, erasure status, and dead-letter list now use the existing generation-scoped managed read path. Same-principal session renewal discards old observations. Mutations keep existing outcome semantics. Python OAuth status/unlink require explicit nullable fields; OAuth integer receipt bounds match TS safe integers. No server authorization, wire, fingerprint, provider, durable-store or migration changes.

Actual Linux disposable checkout: Node v24.24.0, Python 3.14.4, pinned TypeScript 7.0.2. Baseline with new tests: TS 1/2 (one new regression fails; cancellation control passes); Python 0/2 (nine failing subcases across stale observations and OAuth receipt validation). Both candidate targeted suites pass 2/2 each. Strict TypeScript check of public entrypoint and status-wait test passed.

Actual candidate broad Node suite: jobs, status-wait, job-cache, privacy, rag, infrastructure, declarations, operations, operation-stream, read-sse-refusal, query-websocket, request-id, session, hardening, sdk-parity-wire, sdk-parity-matrix, session-lifecycle: 293/293 PASS. Python scoped SDK class and contract, wire, compatibility reads, operation stream, SSE/WS, event WS, privacy, erase consistency, infrastructure, declarations, tenant and on-behalf-of: 215/215 PASS.

Log SHA256:
- baseline TS f51b50c1c45cc6f3b60abfe162c767dc68d2453d1967766a7ec859ff819dc227
- baseline Python fc023deba08f1c3b2e7c52b26cf1a7a014774836e00d1e41ec5987c836168f15
- candidate Node eac9744bea28d12469333ddb6408302ee07181d32c98062443e61214cc335cc5
- candidate Python 6a6e306cf86abbcf6e61d8fb545a5a4f6e97393c724286f71d38a9289ad64abb

Gate integration candidate on exact implementation main with tools/verify.sh and test_rust_lint_gate.py changes: portable Node selectors add jobs, privacy, RAG, infrastructure, declarations and operations. Portable Python SDK selectors now cover all fourteen executed modules/classes; full manual gate reuses these while retaining the complete SDK module, generated bindings, native and packaging tests. No automatic CI trigger or release requirement changed. Actual bash syntax and git diff --check pass; structural gate tests 71/71, portable gate Node 503/503, Python SDK 215/215, job-data 8/8, worker frame 16/16. Log SHA256 structural b23b27dcf5eb6c7bb7eee5be73ea8a7302a1193988ee674a15b3a69e10c3e4f0, portable 27408968dd920501946d86296624b52e726e4c5c946fed3c065bac22ee1eb451. Suite totals overlap and must not be added as distinct cases.

This validates injected transports and existing real loopback HTTP tests, not native AIP service/Worker/database or live providers. Full hosted RC and native integration remain NOT_RUN in this increment. RELEASE_BLOCKED and checklist unchanged.
