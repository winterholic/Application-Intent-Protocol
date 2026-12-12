# APP-03/04/05 — product path review (2026-12-13)

Source baseline 922edd8, subsequent 55f5bbfc and 335b7498. Not a port of any source app; no production data or service changed. The historical scenarios.md includes proposals and PoC evidence; do not count those as current product acceptance.

| Business unit | Current implementation / evidence path | Remaining acceptance |
| --- | --- | --- |
| Commerce stock reservation and concurrent decrement | spike-v3-write/tests/expr_arith.rs: positive input, row lock, bounded Int, atomic rollback; product standard apply and idempotency journal | Run current HTTP/SDK concurrent replay; compare stock and receipts to independent DB oracle |
| Commerce exact price and quantity | spike-v2-read/tests/aggregate_sum_product.rs: PG numeric sumProduct and source policy; no MySQL sumProduct | Reconcile price snapshot, promotions/tax, PSP receipt, refund and settlement |
| Product/variant atomic activation | spike-v3-write/tests/oss_product_variants.rs; exact parent-child association and duplicate match rejection | Execute current fixture incl. failed multi-parent case, independent outbox/row assertions |
| Commerce provider call and compensation | existing durable HTTP effect journal/webhook/trigger paths | Real provider dedupe, external success/ack loss, unknown effect reconciliation, cancellation/payment races; do not treat local rollback as remote refund |
| SaaS membership and approval | explicit row policy, allow/from, sameScope, locked count checks and general_update expect/version tests | Tenant-specific invitation/role change policy and concurrent capacity oracle; no implicit tenant/RBAC claim |
| SaaS bulk update/delete effects | shared exact pair validation and bounded target selection | Execute both PG and MySQL fixtures, including hidden tenants, duplicate target and rollback; application-defined cross-resource grants remain necessary |
| Stock collection | managed durable jobs, named HTTP broker, cron/outbox and idempotency | Same source timestamp/key vs corrected observation, duplicate ingest, failed provider, restart and reconciliation; no generic upsert promise |
| Stock analysis | PG grouped_report, aggregate_extended, sumProduct and cursor tests | Real stock dataset, UTC bucket vs trading session calendar, numeric precision and load; MySQL grouped report/sumProduct unsupported |
| SDK aggregate | plan_read_in calculates SQL dependencies; typed aggregate facade uses common read cache | Regression of explicit malformed input and dependency presence; cross-client freshness remains bounded by actual cache policy |

Do not invent a coverage percentage. All units above are source-reviewed or have historical fixtures, not current-SHA verified acceptance. APP-03/04/05/09/10 stay IN_PROGRESS.

## Focused acceptance commands

Use a disposable DB via the repository's existing test-support env, never a shared/default DB.

```sh
cargo fmt --all -- --check
cargo test --manifest-path spikes/spike-v3-write/Cargo.toml --test oss_product_variants --test expr_arith --test general_update --target-dir target
cargo test --manifest-path spikes/spike-v2-read/Cargo.toml --test aggregate_extended --test aggregate_sum_product --test grouped_report --target-dir target
```

Run existing MySQL product-path regression with its documented disposable fixture and the current SDK semantic suite before independent acceptance. Verify current manifest feature requirements before running these commands. This session could not compile or run DB suites: cargo/rustc/rustfmt, DB clients and gh absent, GitHub DNS unavailable in shell. Remote source/commit evidence is not execution evidence. Keep manual CI and release gate unchanged.
