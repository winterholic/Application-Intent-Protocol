# Shared outbound integration admission — 2026-12-30

Incremental integration and ARCH-03 policy consolidation. Base 624a7667e785f6bc461bfb836c09ba9dc3585133; exact tested candidate 587fb5b7d850c78c9a36920dbe115f0a3d3b8d7d, tree 76869bfa727271bea924685ef5a7b2981a36dc01.

- Fixed and streaming integrations share request size, response size, timeout, endpoint name and method validation. Streaming frame and deadline constraints use one policy. Existing circuit-breaker limits are shared by configuration validation and runtime.
- Operator query parameter admission and secret parameter name checks share the broker's existing rules. Duplicate endpoint names and ambiguous query configurations fail before provider I/O.
- No changes to outbound dispatch, retry decisions, authorization or persisted formats. Existing response limits and fingerprint calculation remain intact.

## Verification

Disposable Linux sandbox, Rust 1.101.0, locked dependencies, clean checkout of the exact candidate above.
- cargo test --locked -p aip-execution --lib integrations::: 25/25 passed, including controlled local HTTP fixtures.
- cargo test --locked -p aip-service --lib integration: 5/5 passed.
- cargo check --locked -p aip-cli --features mysql: passed.
- 30 distinct scoped tests. No live production provider, DB, full workspace suite or RC run. No new retry engine or release promotion claimed.
