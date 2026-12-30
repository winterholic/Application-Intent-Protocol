# SEC-12: sliding window and MySQL admission (2026-12-26, claude)

## Problem

The inbound `rate_limit` and `rate_policies` used a fixed window (a caller could spend the limit at the end of one window and again at
the start of the next: 2x at the boundary) and existed on PostgreSQL only (`RATE_POLICY_UNSUPPORTED` on MySQL).

## Chosen design

A conservative sliding-window counter on both databases. The window is split into 11 sub-buckets of ceil(window/10); a request is
admitted only when the sum of the live sub-buckets plus its cost fits the limit, so the count in any window-long interval never
exceeds the limit (a request is refused for up to one sub-bucket longer than strictly necessary: the safe direction). Admission is
one atomic all-or-none decision across every scope (principal route, tenant, global, action, cost): one refusal spends nothing.
The pure decision lives in `aip_execution::rate_limit::SlidingWindow::admit` behind a `RateStore` trait; PostgreSQL
(`PgRateStore`, `<schema>_infra.aip_rate_limits`) and MySQL (`aip_migrate::mysql_rate::MysqlRateStore`, meta schema
`aip_rate_limits`, created by `adopt-external --apply`) implement it under a row lock so several instances share one window.
Counter failure fails closed (`503 WIRE.DB_UNAVAILABLE`); the DB clock is the only clock.

## Alternatives

GCRA: a single timestamp per key, smoother, but it cannot express several costs and scopes in one all-or-none statement without a
per-scope compare-and-swap loop. Rejected for the atomic multi-scope requirement. True sliding log: unbounded rows per key.

## Compatibility

Policy documents and wire codes are unchanged. The new column/table appear after `aip service provision` (PostgreSQL) or
`adopt-external --apply` (MySQL); a start with declared limits and no storage is refused with `RATE_STORAGE_NOT_READY`.
