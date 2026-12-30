# Cleanup baseline and first independent fixture — 2026-12-28

Baseline tree: 5206910781c193a9772c6d438e0bfb54bc3f5286. Integration parent: c7911887364ec6458c8bb7a3824825a386e5d133. Status: IN_PROGRESS.

- 3917 tracked blobs at baseline; 599 under porting. Path matching is a lower bound; neutral filenames and embedded references require a separate source scan.
- CLI Cargo.toml registers project-specific integration tests. Verify clones external UI repositories and applies overlays. RC calls two project-specific parity workflows. Preserve assertion obligations before removal.
- aip-service declares direct path dependencies on spike-v1-fixture, v2-read, v3-write, v4-worker, v5-sdk, v6-transport and v11-dev-checks. CLI still links PoC compiler crates and has optional PoC runtime. Resolve actual Cargo feature and SDK/package closure before moving or removing modules.

## Independent calibration booking fixture

New synthetic domain: numbered immutable instrument appointment slots, requester/reviewer authorization, lab isolation. Cancelled rows remain historical. No imported app source or extension.

| Scenario | Invariant |
| --- | --- |
| C1 | identity, reference visibility, forged owner/role denial |
| C2 | row visibility, field masking, cross-lab isolation |
| C3 | concurrent unique creation, exactly one stored row |
| C4 | atomic rollback on duplicate in second operation |
| C5 | same request/key replay and different body rejection |
| C6 | partial edit, stale conflict, unchanged other field |
| C7 | authorization, allowed transitions, repeated transition refusal |

These are independent replacement candidates for generic role, create, transaction, idempotency and lifecycle obligations. They do NOT yet replace all legacy assertions, interval overlap, role succession, cascades, audit/events, or browser/provider parity. Exact crosswalk, execution and independent review are required before removal.

On a clean checkout with the pinned toolchain and disposable PG17:

~~~sh
node --test product/tests/fixtures/expr-apps/lib/results.test.mjs
node product/tests/fixtures/expr-apps/run.mjs --app calibration --lang ts --require-clean-build
~~~

Then run the complete expression suite and applicable RC checks. Current evidence: source and static registration only; local Rust/PostgreSQL unavailable and connector lacks workflow dispatch. Parser, typecheck, real DB/HTTP execution remain unverified. Old tests remain intact.

Next: content inventory, old assertion mapping, execute the independent fixture, add missing coverage, remove obsolete references only with proven replacement. Resolve actual Rust/SDK closure and responsibilities. No DONE increment. No new repository, history rewrite, release or visibility change.
