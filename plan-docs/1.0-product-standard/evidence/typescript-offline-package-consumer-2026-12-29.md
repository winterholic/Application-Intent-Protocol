# Offline TypeScript package-name and installed consumer closure — SDK-03 / OPS-04 / DX scoped

Exact stage base `653a8ff14ace04215f313608da8c82b390a2a8da` tree `77fb2b5fdb8317108fe5742e23d1f4761dc02e27`; final code candidate `70459b584c7b1c09520ece581220f36f37663b2b` tree `c09920660c68d5aeff749962113a1544e9b6ac9f`.

The existing release config explicitly accepts AIP_NPM_PACKAGE override (with owner-name approval false for the override); the builder correctly set its package.json name, but shipped README examples and offline installed ESM/type-consumer tests hardcoded the provisional default @aip/sdk. Actual baseline override could therefore build and install a tarball whose manifest name differed from documented module specifiers; its two actual installed consumers failed module resolution. Candidate uses the validated existing manifest name to render artifact README install/import examples, renders the existing name/version-derived npmTarballName for the local archive instruction, and resolves tests from the selected name. Default name, manifest structure, exports, version and protocol remain unchanged; no owner name decision or publish.

The checked-in README now distinguishes confirmed registry availability from installing a provided local tarball. A dedicated temporary synthetic-name package test asserts artifact name, README, actual offline packed filename, clean local install, strict import compile and ESM runtime. The installed synthetic generated-shaped neutral OperationBinding consumer compiles the binding into JS and tests actual public package durable job / operation stream / managed file types, negative operation/input/readonly assertions and an additional unmarked negative compile. Actual local loopback fetch verifies enqueue/result, typed native owned bytes and independent second file download, typed stream terminal result, request body and SDK/contract metadata. This fixture is hand-authored in the project’s generated binding shape, **not** a claim that the current Rust compiler generated it.

## Exact source and tools

Node v24.24.0, npm 11.21.3, existing lock-pinned TypeScript 7.0.2 from read-only existing toolchain cache. Exact SDK source closure, package scripts, lock/config, license and version/protocol sources reconstructed in disposable root; all Git object hashes recomputed:
- `product/sdk/index.ts`: `a4aeb082ff39e93d74640916e7bf6977d22dd791`
- `crates/aip-transport/client/jobs.ts`: `2f5c1909b64e13a771987121c217484fdf08ec09`
- `crates/aip-transport/client/query-websocket.ts`: `624a443203d4eee09606ccabb45af0ab6c1617a8`
- `product/sdk/compatibility.ts`: `d4e6d92995e1720598dfd83dd81d17b61f69fc06`
- `crates/aip-transport/client/declarations.ts`: `6c719337d8725a2f97ded66d02229da80fc0d171`
- `crates/aip-transport/client/request-id.ts`: `31fba15d2cd807ab966100088c7a400469b3c4a5`
- `crates/aip-transport/client/rag.ts`: `5661a9cfc333fd19ece91cabac08553665423093`
- `crates/aip-sdk-gen/sdk/generic.ts`: `b51c8cd954d39412cda083273a4bcde23f652d77`
- `crates/aip-sdk-gen/sdk/cache.ts`: `235d9ee37ee57fae2835fe0c40cfa34e022f122c`
- `product/sdk/version.ts`: `68e04a486b30b34c7dbd2abe925ee77a715e6eff`
- `crates/aip-transport/client/typed.ts`: `834524420284a0f04916675e5827b0eaa5448eb2`
- `crates/aip-transport/client/infrastructure.ts`: `cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910`
- `crates/aip-transport/client/privacy.ts`: `96c55caa1c7193fec9652345b504f9693f23b8d4`
- `crates/aip-transport/client/json-validation.ts`: `6e93bb35f6530756fe202bbe5abd6b6e86804d93`
- `crates/aip-transport/client/transport.ts`: `b022e079b021336153827fe4aed6defea1ff89a7`
- `crates/aip-transport/client/websocket.ts`: `319f3cb9e23d996af2ac42a8e61509ab76824d81`
- `spikes/spike-0-ts/package.json`: base `a22e1a85f4097a426a4a6de4170e529167c6bf57`, tested `a22e1a85f4097a426a4a6de4170e529167c6bf57`
- `product/tests/sdk-package.test.mjs`: base `484b88a640497b53124773897263e2698b2e69ce`, tested `4c7453b1b3dddedc64abbd342accffaa0c418e5f`
- `Cargo.toml`: base `923607ac96843e5b8db86c11d8060e2113a0393b`, tested `923607ac96843e5b8db86c11d8060e2113a0393b`
- `product/sdk/README.md`: base `0d5bfbf1b2edb841e1085f72b0a331a0c97145ab`, tested `b14f6d549cb5b0bcc5aa274e8996ebef7f5d901a`
- `product/tools/build-sdk.mjs`: base `fe32cb2713ef5319328c24bbf75af551b4924134`, tested `1e9a14647c68bbf80e4eeaf13c0ed3f74fc5fe30`
- `product/tools/version.mjs`: base `f6e20609e1a7ee2b8b486d4c1b987a385b3d62e3`, tested `f6e20609e1a7ee2b8b486d4c1b987a385b3d62e3`
- `product/release.config.json`: base `c05c460d86526924d015b25450c51036132c6928`, tested `c05c460d86526924d015b25450c51036132c6928`
- `spikes/spike-0-ts/package-lock.json`: base `3910ade8c96af98f19cf6572ade8c85040ea4dd3`, tested `3910ade8c96af98f19cf6572ade8c85040ea4dd3`
- `LICENSE`: base `c8c29983c50f1b5f5c5bce829b1e1a7cce837e17`, tested `c8c29983c50f1b5f5c5bce829b1e1a7cce837e17`
- `crates/aip-contract/src/lib.rs`: base `e9da9e7e081b053be7c0c485bd9c85a01269cf32`, tested `e9da9e7e081b053be7c0c485bd9c85a01269cf32`

## Actual execution

- Baseline default `env -u AIP_NPM_PACKAGE -u AIP_PYPI_PACKAGE node --test --test-reporter=spec product/tests/sdk-package.test.mjs`: 5/5.
- Baseline configured `AIP_NPM_PACKAGE=@neutral-probe/aip-sdk node --test --test-reporter=spec product/tests/sdk-package.test.mjs`: 3/5, runtime ERR_MODULE_NOT_FOUND and strict TS2307 due hardcoded @aip/sdk. Separate actual built override manifest name matched selected@neutral-probe/aip-sdk while its README contained four default name references and none selected.
- Final candidate exact same default and configured-name commands: **7/7 each, no fail/cancel/skip**. Actual `build-sdk.mjs` uses declaration-emitting tsc --strict, actual npm pack/install use --offline/--ignore-scripts, installed consumer positive strict NodeNext and negative typed control checks pass, real local HTTP runtime passes. Test suite validates relative declaration/runtime closure, exact packed filename/docs, and existing output protection/toolchain absence; no official publish.

```text
v24.24.0
11.21.3
Version 7.0.2
✔ build emits the installable SDK JS and declaration closure with publishable metadata (17.512836ms)
✔ an offline-installed consumer forwards the JWT and reuses the shared read cache (964.852503ms)
✔ the installed declarations preserve strict typed reads and reject hidden fields (2034.087269ms)
✔ invalid arguments and existing directories, files, or symlinks preserve caller data (621.891768ms)
✔ a checkout without the SDK compiler reports the bootstrap command and creates no output (86.974567ms)
ℹ tests 5
ℹ suites 0
ℹ pass 5
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 5506.985948

```

```text
✔ build emits the installable SDK JS and declaration closure with publishable metadata (9.941988ms)
✖ an offline-installed consumer forwards the JWT and reuses the shared read cache (460.904321ms)
✖ the installed declarations preserve strict typed reads and reject hidden fields (1212.222924ms)
✔ invalid arguments and existing directories, files, or symlinks preserve caller data (703.31248ms)
✔ a checkout without the SDK compiler reports the bootstrap command and creates no output (109.004607ms)
ℹ tests 5
ℹ suites 0
ℹ pass 3
ℹ fail 2
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 4313.045609
✖ failing tests:
✖ an offline-installed consumer forwards the JWT and reuses the shared read cache (460.904321ms)
    throw new ERR_MODULE_NOT_FOUND(packageName, fileURLToPath(base), null);
  Error [ERR_MODULE_NOT_FOUND]: Cannot find package '@aip/sdk' imported from /tmp/aip-product-sdk-11-z5400S/consumer/runtime.mjs
    code: 'ERR_MODULE_NOT_FOUND'
✖ the installed declarations preserve strict typed reads and reject hidden fields (1212.222924ms)
  consumer.ts(2,204): error TS2307: Cannot find module '@aip/sdk' or its corresponding type declarations.
{"ok":true,"out":"/tmp/aip-sdk-offline-package-b_xw3bcb/baseline-override-doc"}
manifest=@neutral-probe/aip-sdk
README old-name occurrences=4
README selected-name occurrences=0

```

```text
product/tools/build-sdk.mjs 1e9a14647c68bbf80e4eeaf13c0ed3f74fc5fe30
product/tests/sdk-package.test.mjs 4c7453b1b3dddedc64abbd342accffaa0c418e5f
DEFAULT_PACKAGE
✔ build emits the installable SDK JS and declaration closure with publishable metadata (16.3238ms)
✔ an offline-installed consumer forwards the JWT and reuses the shared read cache (568.787347ms)
✔ the installed declarations preserve strict typed reads and reject hidden fields (1409.920059ms)
✔ invalid arguments and existing directories, files, or symlinks preserve caller data (463.014721ms)
✔ a checkout without the SDK compiler reports the bootstrap command and creates no output (94.726937ms)
✔ a configured package name agrees across the offline artifact, ESM import, and declarations (2314.296727ms)
✔ an offline-installed generated-shaped durable and stream consumer retains types and real native bytes (2021.494327ms)
ℹ tests 7
ℹ suites 0
ℹ pass 7
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 8705.696743
CONFIGURED_PACKAGE

✔ build emits the installable SDK JS and declaration closure with publishable metadata (11.209953ms)
✔ an offline-installed consumer forwards the JWT and reuses the shared read cache (585.666833ms)
✔ the installed declarations preserve strict typed reads and reject hidden fields (1361.421273ms)
✔ invalid arguments and existing directories, files, or symlinks preserve caller data (563.593302ms)
✔ a checkout without the SDK compiler reports the bootstrap command and creates no output (81.408912ms)
✔ a configured package name agrees across the offline artifact, ESM import, and declarations (2365.516277ms)
✔ an offline-installed generated-shaped durable and stream consumer retains types and real native bytes (1525.412037ms)
ℹ tests 7
ℹ suites 0
ℹ pass 7
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 7864.414661

```

Scope: real local tarball build, clean local offline install, actual TypeScript declaration and runtime package consumer with disposable loopback; no live AIP server/provider/worker/DB, pinned hosted RC, actual registry artifact/attestation, public release or package-name approval. No checklist status promotion or mandatory gate modification.
