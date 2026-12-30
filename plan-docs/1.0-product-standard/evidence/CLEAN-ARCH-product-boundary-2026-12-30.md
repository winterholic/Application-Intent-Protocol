# CLEAN / ARCH / RC focused product boundary checkpoint — 2026-12-30

This checkpoint addresses existing ARCH-01, CLEAN-02, OPS-04 and RC-04 evidence, not final acceptance. No public DSL, authorization, ABI, feature support, release gate or manual CI trigger change. No legacy fixture deleted. No DONE increment.

## Product packaging source coverage

Base `5bd6c69884659d48691919526d0228c08677d9f0`; main implementation `ba7985a88c1aa30219850461a6c3b047224dfc79`. The actual public SDK index re-exports `connectCompatibility` and `connectCompatibilityReads` from `product/sdk/compatibility.ts` (index blob d838296d08392801ed7351cf26430db4d477bfdf, compatibility blob 4886f3f7a250bec8ed1238016a785b94296ac865). The default product artifact's explicit manifest previously omitted that file. Existing app-package snapshot already traverses the SDK tree; its broader source accounting is not altered.

The default artifact now requires compatibility.ts and includes supported source files under the SDK tree recursively in the before/after source inventory. Existing tracked inputs remain. Six additive regression cases cover compatibility edits/removal, new sibling and nested source, missing required compatibility, and an existing nested module; existing inclusion assertion extended. Existing package identity, cleanup and source-drift checks remain. No change to installed SDK API or artifact format.

Actual scoped Node v22.16.0 filesystem/hash checks: 9/9, using the copied candidate manifest list and source collection functions in a temporary fixture, including recursive sources, ignored build directories, mutation, addition and deletion, required-file refusal. This is a scoped function exercise, not byte-verified full checkout, npm package build, or product package-boundaries suite. The latter remains NOT_RUN; run the existing package test suite on a clean checkout with pinned Node/TypeScript tools.

## Independent consumer evidence lifecycle

Main implementation `105cd873c426eefade3f5dc7be24e86e5cb02835`. Previously a thrown stop or schema cleanup operation escaped runUnit's finally, losing its observed results and aborting the enclosing report. The runner now records cleanup failures alongside existing rows, retains the requested unit denominator, prevents further admission after uncertain service shutdown, and continues independent isolated units on ordinary scenario or schema cleanup failure. Failed cleanup invalidates evidence even when the container is intentionally retained. The service startup path distinguishes failure to reap a child. Existing process shutdown and schema cleanup actions remain, no production DB access, new credential handling or changed product semantics.

Executed exact four Git blobs locally on Node v22.16.0 in a temporary directory, with no Rust or database dependency:
- unit-lifecycle.mjs efd2e24ad877b6027b9cd49bfaabc488f75d4a2e
- unit-lifecycle.test.mjs 45c2013bfd4c1e2a46ab04d1637a73fa18fefe8a
- service-process.mjs e80fadd66374542c357b09e56c85e43ff91ef82f
- existing service-process.test.mjs ea0fc4ba4c5717f1fe3954260862eed55228449b

```sh
node --test service-process.test.mjs unit-lifecycle.test.mjs
# 15 tests, 15 pass, 0 fail, 0 skip.
```

The new six cases exercise controlled cleanup callbacks and sequence accounting; existing nine cases execute real local child-process fixtures (readiness, timeout, reaping, escalation, UTF-8 bounds). They do not exercise the actual AIP listener or database. The real expression fixture runner is wired to the new helper, and its tests are registered in existing tools/verify.sh portable Node tests. Full expression suite/hosted CI remain NOT_RUN. Existing legacy and independent acceptance denominators unchanged.

## Current product path inventory (static manifest review)

The normal dependency entries in the inspected local Cargo manifests identify the following actual product paths. This is a source-level inventory, not resolved Cargo feature graph. The product root aip-cli directly depends on service, contract and the PoC syntax/sema/IR/PG/plan crates even in the default feature set; aip-runtime is optional behind poc-runtime. aip-service directly depends on all seven historical engine crates below. The root workspace excludes these crates from membership; that does not exclude them from the build.

| Existing engine module | Direct normal local dependencies observed | Responsibility / migration boundary |
| --- | --- | --- |
| spike-v1-fixture | none | Definition/facts semantics; compare against existing syntax/sema before relocating |
| spike-v2-read | aip-execution, v1; optional test support | Read planner and adapter types; separate shared connection/identity responsibilities before moving |
| spike-v3-write | aip-execution, v1, v2 | Transition, writes, effects and transaction semantics |
| spike-v4-worker | v1, v2, v3 | Worker host and managed extension lifecycle |
| spike-v5-sdk | v1, v2 | Canonical contract, SDK generation and TS source relocation |
| spike-v6-transport | aip-crypto, aip-execution, v1–v5 | HTTP/transport, shared pool, durable coordination |
| spike-v11-dev-checks | v1, v2, v5 | Optional diagnostic responsibility, not a second compiler |

aip-auth currently has normal dependencies on v6 transport and v2 read. Inspection of aip-auth/src/lib.rs confirms direct use of the transport's AuthError, ConnectionPool and PooledConnection and read module's OwnedConnection; moving the auth boundary requires shared principal/error/connection abstractions and native verification, not a blind rename. aip-migrate depends normally on v1/v2 and optionally v3 for MySQL. v7 migration spike is not a direct product dependency. The SDK compiler still uses the spike-v0 TypeScript toolchain and the release builder relocates sources from v5/v6 into the public package. The default artifact still references generic prototype example and schema inputs; removal requires replacing actual consumers rather than deleting the directory.

## Next execution boundary

Run cargo tree with default, mysql and external-brokers separately and with the explicit poc-runtime feature; compare normal, build and dev edges. Use clean actual build/package test and CLI compatibility receipts before relocating modules. Prioritize shared auth/pool type ownership and generic fixture assertions (calibration currently has seven scenarios; remaining interval overlap, owner succession, cascade/audit/event and provider/browser obligations are not automatically covered). Keep historical tests until independent replacements pass. Continue existing RC-01 evidence reconciliation; no reimplementation of verified primitive solely due to the historical name.

Environment: GitHub connector can read/write exact tracked paths; container DNS cannot resolve github.com, no cargo/rustc/psql/docker available, so full checkout and native validation cannot be performed here. No release approval or support claim. RELEASE_BLOCKED remains.
