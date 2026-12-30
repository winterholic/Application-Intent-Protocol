# Composite write admission and transactional receipts — 2026-12-30

DATA-06/08, ARCH-03 incremental implementation checkpoint. Base e9dafb0f158bcbf68a4b759b5a31a8debb1040a8; verified candidate 55ac627255a9da08b4b27ca5cacbd185478624a1, tree 2cb3c0efbbd5c47073c00a59258696bda8d421ce. No release acceptance or checklist promotion.

## Changes

- Shared composite module owns operation-count and checked row-budget arithmetic, including explicit IDs, prior creates, declared where limits and composed target-by-step work. Both adapters use the same admission function, retaining explicit adapter capability checks. Repeated work counts toward the existing budget; no budget or schema changes.
- Compose parameterized transitions are rejected during planning, before business mutation; callers use bundle.apply for required inputs. Scope equality is checked through one routine after step authorization, preserving policy evaluation order.
- Both HTTP write paths share receipt validation and encoding: created counts, operation count, exact half-open spans, per-operation span cardinality and complete flattened array coverage. Invalid receipts and unrepresentable IDs cannot be serialized as successful committed results. Existing optional span inclusion remains adapter/caller-controlled. Cache invalidation resource tags use the same computation.
- Adapter-owned transaction, lock order, checks, write execution, idempotency journal and commit remain intact. No new authorization or unsupported dialect feature.

## Verification

Disposable Linux sandbox with Rust 1.101.0, locked dependencies and C toolchain. Exact clean candidate tree above.
- cargo check --locked -p aip-cli --features mysql: passed.
- Complete write library unit suite: 36/36 passed, including seven new composite tests (shared admission and checked arithmetic, transition preflight, scope validation, receipt shape/legacy span option, malformed receipt refusal, safe-number ID boundary).
- MySQL 8.4.13 isolated loopback fixture: linked mysql_write_http integration test and ran four selected tests individually, all passed:
  - mysql_compose_reuses_public_contracts_and_atomic_bundle_spans
  - mysql_bundle_created_references_recheck_visibility_and_roll_back
  - mysql_opposite_order_compose_bundles_preserve_counts_and_journal
  - mysql_apply_is_atomic_idempotent_audited_and_fenced
- 40 distinct tests total; 23 other HTTP tests filtered out per invocation, not counted. git diff --check passed.

## Boundaries

No live PostgreSQL or MariaDB run, full HTTP suite, full workspace formatting/lint or RC acceptance in this increment. Existing composite features and limits are maintained; this is not a new general bulk engine or complete atomicity proof across all adapters. No production changes or release-status promotion.
