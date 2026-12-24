# OPS-06 / RT / SDK portable infrastructure, jobs, WebSocket and RAG verification — 2026-12-25

Exact source `5d02137170d50366b1f9f390d1d7c0dd23b49a15`, tree `01560f54c0bd8476a65e1e9cf019db4a2ec77097`. Sixteen source/test dependencies independently checked against exact Git blobs. Node v24.24.0.

Actual unmodified portable TypeScript test targets `infrastructure.test.ts`, `jobs.test.ts`, `websocket.test.ts`, `rag.test.ts` executed: **118/118 passed**, zero failures or skipped. Initial intentionally sparse reconstruction omitted a transitive dynamic index import; normal exact source reconstruction restored `product/sdk/index.ts` and `version.ts`, then the same unmodified test targets passed. Initial reconstruction error retained, not inferred as a product bug.

The tests exercise the existing SDK's injected-transport boundaries for managed infrastructure (events/files/messages), jobs, WebSocket handling and RAG. They are real executed unit/contract fixtures, not actual remote product worker/provider or live full adapter parity. No new runtime contract, lock, deployment or formal support change. Raw exact-source and test execution evidence archive 95,235 bytes SHA256 `9afabc1884c84c91a57f155ecd00966d7c72b536b4016e2e93ceb7e6af734a67`.

Related SEC-08 actual pinned Keycloak refreshed-session fixture could not be executed in the present environment (Docker/podman not available, no Docker socket); no provider/worker substitute or security bypass. Historical actual RC33 and portable session evidence remain separate. The 118 portable tests do not fulfill the remaining native product or external-provider acceptance. WBS 31/126 unchanged and RELEASE_BLOCKED.
