# Formal product artifact input inventory correction (purification stage)

Exact base 400a39f00fdc4865bb5b960db67fb3754b9887e8; candidate source 445088add0e72a7bb2984d68d02cc33d8cee2a8d, tree 8c51dc7fceb0a7370fc2381ce3700f2684b2f90e. Current default product artifact `product/tools/package.mjs` has an explicit source inventory (different from app package's recursive inventory). Source audit shows omitted actual production input: aip-crypto is normal dependency of transport (purification transport Cargo.toml 12d1239715f1857705fa5d6eb050b0c8f62ad); crypto Cargo.toml bd89adc890036713e6e3ac15fbfd47116bf86ea4. CLI build.rs 967444582225d20913e1bcd06c45062953e19ea4 sets AIP_BUILD_GIT_SHA and is a source input. SDK compiler is selected from spikes/spike-0-ts/node_modules/.bin/tsc; checked-in package.json a22e1a85f4097a426a4a6de4170e529167c6bf57 and package-lock.json 3910ade8c96af98f19cf6572ade8c85040ea4dd3 are the dependency/toolchain pins. These inputs had no entry; source-only changes during artifact assembly escaped the existing drift check. Correction only adds explicit production crypto tree, CLI build script, and SDK compiler pin manifest/lock to the existing source inventory. Existing checksums, source boundary, local-binary package format, verification and non-attestation claims unchanged. No new dependency, external network, release, worker or native runtime.

Actual original tool with ten new regression cases: 10 FAIL. Positive source inclusion lacked crypto; five omission-related edits/addition unexpectedly succeeded; four missing sources were not refused before SDK build (only later controlled SDK edit was reported as SOURCE_CHANGED). First intermediate candidate 13/20 PASS, 7 FAIL due to accidental literal newline escapes in a newly added comment; corrected the comment formatting before any commit. Final exact candidate under Node24.24.0 local npm11/offline pack: selected 20/20 PASS, no fail/skip. Ten new + ten existing profile, source edit/add/remove, example/binary mutation and missing-source controls. Real default package CLI computes file hashes and local npm tarball, manifests/checksums verify; production targeted input bytes exact, 45 unchanged input fixture blobs matched the exact base plus 2 exact candidate tool/test blobs. Fixture source is a deliberately scoped subset of existing source tree (real exact Cargo manifests and targeted production files), existing controlled SDK builder and local fixture binary; does not claim full native/service build, real generated TypeScript compiler output, actual binary-to-source correspondence, attestation, full product package validation, release or RC. Existing two realBuilder tests not run in this constrained environment; required gates unchanged.

Actual command:

```
npm_config_offline=true node --test --test-name-pattern='(product source inventory|packaging rejects|missing source input|unknown --profile)' product/tests/package-boundaries.test.mjs
``

Changed blobs product/tools/package.mjs=617e136e6bef18a45b8ac48de52518452a174ed4; product/tests/package-boundaries.test.mjs=5a2b3ff0355689f6b0bde03629ba70938d123c72. Original product tool c370b246d89450b0698386ed83e5a102d94672f1; original test 35fc568e926d5402e985c2b9f9d86654030f8995. Promoted crate module layout preserved.

## Exact scoped unchanged source fixture blobs
- `Cargo.toml` 923607ac96843e5b8db86c11d8060e2113a0393b
- `Cargo.lock` 18aaaa480f535fe761a44c281e45a5aff6431ffb
- `rust-toolchain.toml` 2e0340184f5bb97833df5b64bf6e1579eef17bfe
- `LICENSE` c8c29983c50f1b5f5c5bce829b1e1a7cce837e17
- `crates/aip-cli/build.rs` 967444582225d20913e1bcd06c45062953e19ea4
- `crates/aip-crypto/src/lib.rs` 89e618f6100b4ff18c6330c7f2725e40eccd3c13
- `crates/aip-execution/src/jobs.rs` 05a2ce43fb24481841b3c74e7117482eb92305b5
- `crates/aip-sdk-gen/sdk/cache.ts` 235d9ee37ee57fae2835fe0c40cfa34e022f122c
- `crates/aip-cli/src/main.rs` e41ab808982dfa3fdaa46cd62ad6dcac35783965
- `spikes/spike-0-ts/package.json` a22e1a85f4097a426a4a6de4170e529167c6bf57
- `spikes/spike-0-ts/package-lock.json` 3910ade8c96af98f19cf6572ade8c85040ea4dd3
- `prototype/src/schema_catalog.sql` c7e7f51d6c019cf85f76ff0d69b5c0be1d810ac3
- `prototype/example/app.aip` 8d2cb26e1d5b66b51a3fb2baacd15b702853f114
- `prototype/example/extensions/event.mjs` c5044abf7868d430e2a55e206317a189ed65ffbd
- `prototype/example/extensions/event.py` 3d10a318727ea236409eddf43c7a6aecce9d3e34
- `product/sdk/index.ts` a4aeb082ff39e93d74640916e7bf6977d22dd791
- `product/sdk/version.ts` 68e04a486b30b34c7dbd2abe925ee77a715e6eff
- `product/sdk/README.md` b14f6d549cb5b0bcc5aa274e8996ebef7f5d901a
- `product/release.config.json` c05c460d86526924d015b25450c51036132c6928
- `product/tools/version.mjs` f6e20609e1a7ee2b8b486d4c1b987a385b3d62e3
- `product/tools/dev-jwt.mjs` b03347c4a7bbafd27c9397f62ee158ab5931e051
- `product/tools/build-sdk.mjs` 1e9a14647c68bbf80e4eeaf13c0ed3f74fc5fe30
- `product/tools/app-manifest.mjs` 0b7bd9f20b552dbe4a389f04e170cf4ca7ff7631
- `product/tools/app-package.mjs` 43347c4dd051959f6c182feb1e80612631b1993a
- `product/tools/smoke.mjs` 4a6a478530a99eaef5814537e57e729e58fc84a7
- `crates/aip-auth/Cargo.toml` b1b9a2667afdfec3245990d3da02404166b91260
- `crates/aip-cli/Cargo.toml` 9be7fd9d00ca7920b1a21316ecd453757b36e69a
- `crates/aip-contract/Cargo.toml` 2ab4f54d162ae70ab67adf6bd12a3fe2e760aa7f
- `crates/aip-crypto/Cargo.toml` bd89adc890036713e6e3ac15fbfd47116bf86ea4
- `crates/aip-definition-checks/Cargo.toml` b51736c6b1fa88608ccb90248bd550893e43e779
- `crates/aip-definition/Cargo.toml` 8717ca307c98e5c922e6456b3d9cf038344eb407
- `crates/aip-execution/Cargo.toml` 6c337c67beb9c5c7ec8c58b9861806678feef2d9
- `crates/aip-ir/Cargo.toml` 075f35b8cd76e376281be67a72dda8b22cfcdb67
- `crates/aip-migrate/Cargo.toml` f735d9b0cde1019f7f81d8922ebe50caca77db50
- `crates/aip-pg/Cargo.toml` 7f9ef097b3302d3a9e94c664e9ce3cf14cc468fd
- `crates/aip-plan/Cargo.toml` c739d42cf56ad108115c64ec2539a23e7b12446b
- `crates/aip-read/Cargo.toml` 336df87ecfd8eed7ea703498eeef97e971d2cd9c
- `crates/aip-runtime/Cargo.toml` 2ce32a4deedaf20d64d67edf87dff49ce454e62a
- `crates/aip-sdk-gen/Cargo.toml` 9c614d880c01d41ed19eb2271257e5a426e19fd1
- `crates/aip-sema/Cargo.toml` bb4293e9a2b8a18027642bdcb91687fb9c28ec87
- `crates/aip-service/Cargo.toml` 728d420c81bc6bf19cd232733a2c8ac0551b3d82
- `crates/aip-syntax/Cargo.toml` ceefae7c02cd90caf333e8a87b30e56442077b91
- `crates/aip-transport/Cargo.toml` 12d1239715f1857705fa5d6eb050c0bf0c8f62ad
- `crates/aip-worker/Cargo.toml` 84d2721316ca546d3fff005ade71534f2fdbeb7a
- `crates/aip-write/Cargo.toml` 14f55e46484c25aeb0f0d1214ee3546593de8b2a
