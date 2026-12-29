# Main-path offline TypeScript package-name and installed SDK closure backport — SDK-03 / OPS-04 / DX

Exact main base `ef9ede8f3a36af02441c4c8632d2cfb7761f46b5` tree `0c8914f33214822991b8c9027f6237d717873eac`; code candidate `522de98953a85575d08358154b3c010d260d74b7` tree `ea4fec0b8a31d9067f5157c2b3b7fbfc29ad3539`. Separate integrated-stage candidate `70459b584c7b1c09520ece581220f36f37663b2b`, evidence `3c078cfa1633d6e31cfa560514da8c497b4450c4`.

Only original `product/tools/build-sdk.mjs` layout relocation paths differ in functional source from the integrated stage; backport preserves legacy Spike source import/layout, while built package relocation remains the existing product/sdk tree with no Spike names. Test and README baseline bytes equal. Exact main Cargo/protocol source blobs differ from integrated workspace layout but yield identical existing version 1.0.0 and protocol aip-protocol/1.0. No release config, package manifest/exports, version, names approval, wire or checklist/mandatory gate change. Artifact docs align only with the existing selected-name override and actual packed tarball filename. Source README clarifies registry command requires actual confirmed publication.

Node v24.24.0 / npm11.21.3 / lock-pinned TypeScript7.0.2. Fresh isolated old-main checkout subset: all 26 source/build/test/version/toolchain/README blobs recomputed, all three candidate blobs verified:
- `spikes/spike-v6-transport/client/privacy.ts`: `96c55caa1c7193fec9652345b504f9693f23b8d4`
- `spikes/spike-v5-sdk/sdk/generic.ts`: `b51c8cd954d39412cda083273a4bcde23f652d77`
- `spikes/spike-v6-transport/client/infrastructure.ts`: `cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910`
- `spikes/spike-v6-transport/client/query-websocket.ts`: `624a443203d4eee09606ccabb45af0ab6c1617a8`
- `spikes/spike-v6-transport/client/request-id.ts`: `10cfc2686552feb7593eade3a9ff54822d8e2ff6`
- `product/sdk/compatibility.ts`: `d05dcb54ac7f24ab0ee7bc2d93791ccd976c8b43`
- `product/sdk/index.ts`: `d838296d08392801ed7351cf26430db4d477bfdf`
- `product/sdk/version.ts`: `68e04a486b30b34c7dbd2abe925ee77a715e6eff`
- `spikes/spike-v6-transport/client/json-validation.ts`: `6e93bb35f6530756fe202bbe5abd6b6e86804d93`
- `spikes/spike-v6-transport/client/websocket.ts`: `319f3cb9e23d996af2ac42a8e61509ab76824d81`
- `spikes/spike-v6-transport/client/declarations.ts`: `6c719337d8725a2f97ded66d02229da80fc0d171`
- `spikes/spike-v6-transport/client/jobs.ts`: `4f7e83964563dbbd688ed75bc0235153679e6a18`
- `spikes/spike-v6-transport/client/rag.ts`: `5661a9cfc333fd19ece91cabac08553665423093`
- `spikes/spike-v6-transport/client/typed.ts`: `5d3d17ff2e944de3f7cf6ec223f8d6c083414c19`
- `spikes/spike-v5-sdk/sdk/cache.ts`: `235d9ee37ee57fae2835fe0c40cfa34e022f122c`
- `spikes/spike-v6-transport/client/transport.ts`: `63f05a08c14d31b21b90191f21832bd4f31b9ce8`
- `product/sdk/README.md`: base `0d5bfbf1b2edb841e1085f72b0a331a0c97145ab`, tested `b14f6d549cb5b0bcc5aa274e8996ebef7f5d901a`
- `product/tools/version.mjs`: base `f6e20609e1a7ee2b8b486d4c1b987a385b3d62e3`, tested `f6e20609e1a7ee2b8b486d4c1b987a385b3d62e3`
- `product/release.config.json`: base `c05c460d86526924d015b25450c51036132c6928`, tested `c05c460d86526924d015b25450c51036132c6928`
- `product/tests/sdk-package.test.mjs`: base `484b88a640497b53124773897263e2698b2e69ce`, tested `4c7453b1b3dddedc64abbd342accffaa0c418e5f`
- `product/tools/build-sdk.mjs`: base `6b411e2dcfff3f73698dabdb2cf3a85a6b7281b8`, tested `bd445efbd3c5ddc649004bf1c95537fdd79a4024`
- `spikes/spike-0-ts/package.json`: base `a22e1a85f4097a426a4a6de4170e529167c6bf57`, tested `a22e1a85f4097a426a4a6de4170e529167c6bf57`
- `crates/aip-contract/src/lib.rs`: base `9fad0599f79f1125ff668924bbb65174f2a4a6c3`, tested `9fad0599f79f1125ff668924bbb65174f2a4a6c3`
- `LICENSE`: base `c8c29983c50f1b5f5c5bce829b1e1a7cce837e17`, tested `c8c29983c50f1b5f5c5bce829b1e1a7cce837e17`
- `Cargo.toml`: base `31fa95c8a4e6126712b4617706aac8f8f861e06b`, tested `31fa95c8a4e6126712b4617706aac8f8f861e06b`
- `spikes/spike-0-ts/package-lock.json`: base `3910ade8c96af98f19cf6572ade8c85040ea4dd3`, tested `3910ade8c96af98f19cf6572ade8c85040ea4dd3`

Actual commands:
- `env -u AIP_NPM_PACKAGE -u AIP_PYPI_PACKAGE node --test --test-reporter=spec product/tests/sdk-package.test.mjs`
- `AIP_NPM_PACKAGE='@neutral-probe/aip-sdk' node --test --test-reporter=spec product/tests/sdk-package.test.mjs`

Baseline actual default 5/5, configured-name 3/5 (runtime ERR_MODULE_NOT_FOUND and TypeScript TS2307). Candidate actual default 7/7 and configured 7/7, zero failure/cancel/skip. Actual offline local tarball build (declaration-emitting strict tsc), npm pack/install with offline/ignore-scripts, strict installed consumer positive and negative controls, actual local loopback installed ESM durable/stream/file behavior and independent native byte ownership. Temporary override names are not actual registry approval. No publication, external runtime/DB, full hosted RC or real current Rust compiler-generated consumer claim.

```text
DEFAULT_BASELINE
✔ build emits the installable SDK JS and declaration closure with publishable metadata (12.875719ms)
✔ an offline-installed consumer forwards the JWT and reuses the shared read cache (516.962477ms)
✔ the installed declarations preserve strict typed reads and reject hidden fields (2001.742029ms)
✔ invalid arguments and existing directories, files, or symlinks preserve caller data (483.945876ms)
✔ a checkout without the SDK compiler reports the bootstrap command and creates no output (80.813465ms)
ℹ tests 5
ℹ suites 0
ℹ pass 5
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 4447.07947
DEFAULT_EXIT:0
CONFIGURED_BASELINE
✔ build emits the installable SDK JS and declaration closure with publishable metadata (14.14395ms)
✖ an offline-installed consumer forwards the JWT and reuses the shared read cache (550.046095ms)
✖ the installed declarations preserve strict typed reads and reject hidden fields (1203.220004ms)
✔ invalid arguments and existing directories, files, or symlinks preserve caller data (584.439777ms)
✔ a checkout without the SDK compiler reports the bootstrap command and creates no output (69.797992ms)
ℹ tests 5
ℹ suites 0
ℹ pass 3
ℹ fail 2
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 3913.011305
✖ failing tests:
✖ an offline-installed consumer forwards the JWT and reuses the shared read cache (550.046095ms)
    throw new ERR_MODULE_NOT_FOUND(packageName, fileURLToPath(base), null);
  Error [ERR_MODULE_NOT_FOUND]: Cannot find package '@aip/sdk' imported from /tmp/aip-product-sdk-250-AHuRIJ/consumer/runtime.mjs
    code: 'ERR_MODULE_NOT_FOUND'
✖ the installed declarations preserve strict typed reads and reject hidden fields (1203.220004ms)
  consumer.ts(2,204): error TS2307: Cannot find module '@aip/sdk' or its corresponding type declarations.
CONFIGURED_EXIT:1
```

```text
product/tools/build-sdk.mjs bd445efbd3c5ddc649004bf1c95537fdd79a4024
product/tests/sdk-package.test.mjs 4c7453b1b3dddedc64abbd342accffaa0c418e5f
product/sdk/README.md b14f6d549cb5b0bcc5aa274e8996ebef7f5d901a
DEFAULT_CANDIDATE
✔ build emits the installable SDK JS and declaration closure with publishable metadata (11.753512ms)
✔ an offline-installed consumer forwards the JWT and reuses the shared read cache (632.46421ms)
✔ the installed declarations preserve strict typed reads and reject hidden fields (1591.070306ms)
✔ invalid arguments and existing directories, files, or symlinks preserve caller data (506.859771ms)
✔ a checkout without the SDK compiler reports the bootstrap command and creates no output (73.495147ms)
✔ a configured package name agrees across the offline artifact, ESM import, and declarations (2320.230044ms)
✔ an offline-installed generated-shaped durable and stream consumer retains types and real native bytes (1952.489544ms)
ℹ tests 7
ℹ suites 0
ℹ pass 7
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 8701.596497
CONFIGURED_CANDIDATE

✔ build emits the installable SDK JS and declaration closure with publishable metadata (17.245796ms)
✔ an offline-installed consumer forwards the JWT and reuses the shared read cache (527.837112ms)
✔ the installed declarations preserve strict typed reads and reject hidden fields (1509.036823ms)
✔ invalid arguments and existing directories, files, or symlinks preserve caller data (497.409239ms)
✔ a checkout without the SDK compiler reports the bootstrap command and creates no output (94.965989ms)
✔ a configured package name agrees across the offline artifact, ESM import, and declarations (2692.679759ms)
✔ an offline-installed generated-shaped durable and stream consumer retains types and real native bytes (1998.140279ms)
ℹ tests 7
ℹ suites 0
ℹ pass 7
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 9028.094318

```
