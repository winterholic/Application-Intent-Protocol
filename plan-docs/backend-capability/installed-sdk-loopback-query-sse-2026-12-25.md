# Installed SDK artifact TCP query SSE regression — 2026-12-25

The clean consumer tests previously exercised a mock transport (TypeScript) and installed import metadata (Python). This separate joined test verified the actual installed artifacts include the corrected SSE HTTP status and request-correlation behavior.

Exact SDK closure from `fe2d7cc6ebc915dd4726154ee7ab9260c8dbc7ea`, with all 949 pinned tracked inputs verified before and after. The same two frozen seven-mode loopback TCP fixture oracles used earlier were run with package-resolution-only changes. The packages were built offline in disposable directories, using existing tools/caches, no external download, native server, provider or worker.

- Actual compiled `@aip/sdk@1.0.0` imported by the new consumer from its node_modules, not checkout source. Local tarball SHA-256 `5a909c6494d7de07ca9251d60f8653318a206747eb6e3819e1dfdb364dbb083c`.
- Actual `application-intent-protocol-sdk@1.0.0` imported from a fresh venv site-packages with no dependencies, not source. Local wheel SHA-256 `d9a7877679cf37d92c2c2d03e05f3e212fafc1b838414e65a79a631a43b44f0e`.

Both actual executions returned exit 0 (2/2 TAP tests, 14/14 fixture modes and 28/28 individual SDK outcomes equal to the frozen expected values). The supervisor independently parsed the actual raw responses, confirmed 28 distinct subscribe and 28 session requests, both installed import paths, all expected outcomes, and fixture counts. This covers valid 200, typed refusals at 200/401, unexpected 201/206 and malformed metadata refusals; valid snapshot/changed, terminal typed error, duplicate digest, malformed frame, generated row refusal, missing snapshot and unsafe-header behavior. For semantic errors, only safe response-header identity is correlated; no event payload retry or request-ID metadata is trusted. Initial setup metadata-name probes failed before transport and were corrected without altering product source or expected fixtures.

Durable archive `libfile_3b7701b82200819186e415d10c9fc72c` (43,963 bytes, SHA-256 `b1049ee08798d27b66a9f327b48a753831f3ea8e1cffeca3d8bae88c9c009cef`). No package publication, live/native service claims, WBS or release gate change. OPS06/DX08/APP10 managed and independent gates remain open.
