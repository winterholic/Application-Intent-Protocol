# OPS-10 / RC bounded independent local verification — 2026-12-31

Scope: actual same-binary installed service, schema upgrade and restored dump; existing release instrumentation tests. Not a complete RC, release build, prior-version upgrade, or publication. No acceptance status or gate changed.

## Recovered actual runtime

- Clean detached committed source f6aeb568cf3f6b60a9537416946e57b3c63b1e53; tree c84af48e9c3eac0719ed4ecb01e6e03de90b92ac. Source clean before/after build.
- Official Rustup installer SHA256 dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13, independently matched official HTTPS checksum. Pinned Rust 1.101.0 (4fe83d837 2026-12-22), Cargo 1.101.0 (6b5fa4792 2026-12-16). Cargo.lock SHA256 6400ea3c3c475649731f44c50aac66798176ff20db52d4af7111309b28ec3f68.
- Fresh crates.io lock-respecting resolution, command `CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 cargo build --locked -p aip-cli --bin aip -j 2`, actual default-feature dev build exit0, 3m06s. Build log SHA256 fcfa9417f34c91730caf7b6c3ab25a0ff2355cf7f9f65ab61d34d5c5ff71cbbc. Not an offline or release build.
- Actual Linux x86_64 linked executable SHA256 7f79ba7c12996d01554a60ba958d8bd2cf774f79766c4256413a75574c900541, `aip --version`: aip 1.0.0. Verified immutable copy and private recovery archive (binary, locks, build log, checksums) SHA256 762e029f2aa953e2086c994927461e721a2973f21997d9d6e58d021853e5cd30. No release artifact or registry upload.

## Actual bounded release-readiness subset

Exact checkout above and immutable AIP_BIN; Node 24.24.0, official PGDG PostgreSQL 17.12 (server version num 170012; actual psql, pg_dump and pg_restore 17.12). Disposable test-owned PostgreSQL database restricted to loopback high port, no production database. Initial setup failed because Unix-domain socket creation was not permitted in this environment; fresh TCP-only local instance with standard PostgreSQL configuration succeeded, no product guard or test change.

```sh
node --test --test-concurrency=1 \
  product/tests/platform-install-upgrade.test.mjs \
  product/tests/upgrade-drill.test.mjs \
  product/tests/release-distribution-verify.test.mjs \
  product/tests/release-manifest.test.mjs \
  product/tests/release-gate-postgres-toolchain.test.mjs \
  product/tests/release-graph.test.mjs
```

**34 PASS / 0 FAIL / 0 SKIP**, duration 9.511s; raw local log SHA256 895f969d8b8e8706776c183ddf1bb0d92ab8f1c3ac31ff30712b724558134453. Actual owned fixture namespace count after tests: 0, cluster stopped and removed.

| Existing test group | Result | Evidence boundary |
|---|---:|---|
| platform-install-upgrade | 1/1 | Actual install/check/gen/init/serve, ordinary persisted write/read, actual pg_dump, acknowledged DDL, retained prior row and receipt, old definition refusal, restored physical state and read. Same binary for both definitions. |
| upgrade-drill | 10/10 | Existing process lifecycle, rollback/refusal and stored job contract unit checks; not full two-binary drill. |
| release-distribution-verify | 6/6 | Existing artifact manifest/checksum/inventory verifier tests; fixture artifacts, not real signed release. |
| release-manifest | 7/7 | Existing manifest and package/target inventory fixture tests, not release upload. |
| release-gate-postgres-toolchain | 8/8 | Existing toolchain version and nested failure attribution tests, plus actual matched versions above. |
| release-graph | 2/2 | Actual Cargo.lock graph resolution: release excludes test-support dependency, dev test graph retained. |

No test sources, selectors, product code, public schema, policy or canonical acceptance checklist changed. The full fresh-clone `scripts/release-gate.sh` sequence, release-profile package build, cross-version actual upgrade, platform/worker/hosted release/long soak and owner approval remain NOT_RUN for this exact candidate. RELEASE_BLOCKED remains appropriate. No claim of all 103 items or G1–G9 completion.
