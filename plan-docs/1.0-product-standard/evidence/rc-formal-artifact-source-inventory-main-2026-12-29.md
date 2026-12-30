# Formal product artifact input inventory correction (old-main)

Exact base ed213d75499540adbcfdeceefe4d7d8c552851da; candidate source 8361ab70274d3a8de6ad1609781a6a0360de739a, tree 6f7e443666d8a0b4057b95e1edd2367571cdf778. Current default product artifact `product/tools/package.mjs` has an explicit source inventory (different from app package's recursive inventory). Source audit shows omitted actual production input: aip-crypto is normal dependency of transport (purification transport Cargo.toml 12d1239715f1857705fa5d6eb050b0c8f62ad); crypto Cargo.toml bd89adc890036713e6e3ac15fbfd47116bf86ea4. CLI build.rs 967444582225d20913e1bcd06c45062953e19ea4 sets AIP_BUILD_GIT_SHA and is a source input. SDK compiler is selected from spikes/spike-0-ts/node_modules/.bin/tsc; checked-in package.json a22e1a85f4097a426a4a6de4170e529167c6bf57 and package-lock.json 3910ade8c96af98f19cf6572ade8c85040ea4dd3 are the dependency/toolchain pins. These inputs had no entry; source-only changes during artifact assembly escaped the existing drift check. Correction only adds explicit production crypto tree, CLI build script, and SDK compiler pin manifest/lock to the existing source inventory. Existing checksums, source boundary, local-binary package format, verification and non-attestation claims unchanged. No new dependency, external network, release, worker or native runtime.

Actual original tool with ten new regression cases: 10 FAIL. Positive source inclusion lacked crypto; five omission-related edits/addition unexpectedly succeeded; four missing sources were not refused before SDK build (only later controlled SDK edit was reported as SOURCE_CHANGED). Final exact candidate under Node24.24.0 local npm11/offline pack: selected 20/20 PASS, no fail/skip. Ten new + ten existing profile, source edit/add/remove, example/binary mutation and missing-source controls. Real default package CLI computes file hashes and local npm tarball, manifests/checksums verify; production targeted input bytes exact, 45 unchanged input fixture blobs matched the exact base plus 2 exact candidate tool/test blobs. Fixture source is a deliberately scoped subset of existing source tree (real exact Cargo manifests and targeted production files), existing controlled SDK builder and local fixture binary; does not claim full native/service build, real generated TypeScript compiler output, actual binary-to-source correspondence, attestation, full product package validation, release or RC. Existing two realBuilder tests not run in this constrained environment; required gates unchanged.

Actual command:

```
npm_config_offline=true node --test --test-name-pattern='(product source inventory|packaging rejects|missing source input|unknown --profile)' product/tests/package-boundaries.test.mjs
``

Changed blobs product/tools/package.mjs=d7de7beaefa34e3eaff49cb6f0ce4fa8db7f41a3; product/tests/package-boundaries.test.mjs=59187600e81bb87ffd726124aa3d6b09ec9fd6be. Original product tool 1e3ac086d67caa0ff2151ab406624eecbab31ceb; original test 007ee5a7b07b694de4ea8f8fd3b72587a1122fb0. Original old spike module inventory and mutation paths preserved.

## Exact scoped unchanged source fixture blobs
- `Cargo.toml` 31fa95c8a4e6126712b4617706aac8f8f861e06b
- `Cargo.lock` ce782762f2f5f746f71d5316043d6f6cc212b633
- `crates/aip-execution/src/jobs.rs` ba46d9a1467b0c705239e2a48abcbe93d4a54bcb
- `product/sdk/index.ts` d838296d08392801ed7351cf26430db4d477bfdf
- `product/tools/build-sdk.mjs` bd445efbd3c5ddc649004bf1c95537fdd79a4024
- `crates/aip-auth/Cargo.toml` 9bebf8f6c51016234a202e7d7f3624e85746ddf8
- `crates/aip-cli/Cargo.toml` 75b9972e3f9f4c8146852acf03a4093611d8aecf
- `crates/aip-execution/Cargo.toml` 51a7605bafcd040ecdc38bc878c15132063818b5
- `crates/aip-migrate/Cargo.toml` b197896801c0d827db2aaea031d6632295dca3b3
- `crates/aip-service/Cargo.toml` abaf468ba9e2fb63edd67d177ae2a0763b2fdf4e
- `spikes/spike-v1-fixture/Cargo.toml` 2c5aa2fee14ca086113f461faa26e68f26ed9ecd
- `spikes/spike-v2-read/Cargo.toml` da27a4ffbeb45c1af761ff4ef788860ad8e4d5c3
- `spikes/spike-v3-write/Cargo.toml` 2aaf3fecdd80043e3f1bb9615af12aa5e2228ed8
- `spikes/spike-v4-worker/Cargo.toml` 0f3ebccc334943025938d2ffc6c12b0baaf92375
- `spikes/spike-v5-sdk/Cargo.toml` 8503fce384c186d4182a6c524f75e8cfa7d50484
- `spikes/spike-v6-transport/Cargo.toml` 0266c5b67c8d54021ea93d59aace042e53695333
- `spikes/spike-v11-dev-checks/Cargo.toml` d147309e3a5747c2ea40e692390e731cd8490294
- `spikes/spike-v5-sdk/sdk/cache.ts` 235d9ee37ee57fae2835fe0c40cfa34e022f122c
- `rust-toolchain.toml` 2e0340184f5bb97833df5b64bf6e1579eef17bfe
- `LICENSE` c8c29983c50f1b5f5c5bce829b1e1a7cce837e17
- `crates/aip-cli/build.rs` 967444582225d20913e1bcd06c45062953e19ea4
- `crates/aip-crypto/src/lib.rs` 89e618f6100b4ff18c6330c7f2725e40eccd3c13
- `crates/aip-cli/src/main.rs` e41ab808982dfa3fdaa46cd62ad6dcac35783965
- `spikes/spike-0-ts/package.json` a22e1a85f4097a426a4a6de4170e529167c6bf57
- `spikes/spike-0-ts/package-lock.json` 3910ade8c96af98f19cf6572ade8c85040ea4dd3
- `prototype/src/schema_catalog.sql` c7e7f51d6c019cf85f76ff0d69b5c0be1d810ac3
- `prototype/example/app.aip` 8d2cb26e1d5b66b51a3fb2baacd15b702853f114
- `prototype/example/extensions/event.mjs` c5044abf7868d430e2a55e206317a189ed65ffbd
- `prototype/example/extensions/event.py` 3d10a318727ea236409eddf43c7a6aecce9d3e34
- `product/sdk/version.ts` 68e04a486b30b34c7dbd2abe925ee77a715e6eff
- `product/sdk/README.md` b14f6d549cb5b0bcc5aa274e8996ebef7f5d901a
- `product/release.config.json` c05c460d86526924d015b25450c51036132c6928
- `product/tools/version.mjs` f6e20609e1a7ee2b8b486d4c1b987a385b3d62e3
- `product/tools/dev-jwt.mjs` b03347c4a7bbafd27c9397f62ee158ab5931e051
- `product/tools/app-manifest.mjs` 0b7bd9f20b552dbe4a389f04e170cf4ca7ff7631
- `product/tools/app-package.mjs` 43347c4dd051959f6c182feb1e80612631b1993a
- `product/tools/smoke.mjs` 4a6a478530a99eaef5814537e57e729e58fc84a7
- `crates/aip-contract/Cargo.toml` 2ab4f54d162ae70ab67adf6bd12a3fe2e760aa7f
- `crates/aip-crypto/Cargo.toml` bd89adc890036713e6e3ac15fbfd47116bf86ea4
- `crates/aip-ir/Cargo.toml` 075f35b8cd76e376281be67a72dda8b22cfcdb67
- `crates/aip-pg/Cargo.toml` 7f9ef097b3302d3a9e94c664e9ce3cf14cc468fd
- `crates/aip-plan/Cargo.toml` c739d42cf56ad108115c64ec2539a23e7b12446b
- `crates/aip-runtime/Cargo.toml` 2ce32a4deedaf20d64d67edf87dff49ce454e62a
- `crates/aip-sema/Cargo.toml` bb4293e9a2b8a18027642bdcb91687fb9c28ec87
- `crates/aip-syntax/Cargo.toml` ceefae7c02cd90caf333e8a87b30e56442077b91
