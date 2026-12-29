# DX/SDK configured package smoke identity — 2026-12-29

Exact source base 520d46ec7600d43c98fa0f26cbc6c3ba21df3c33, tree 696f5bd92ce1c3f883bce444817d870ec7fe4115. Documented SDK.md lines 44–45: configured names via AIP_NPM_PACKAGE, package and smoke pass the selected name. Before fix, smoke's expected identity uses releaseConfig() but childEnv omitted the override for build-sdk. Default build still worked; configured smoke failed at pack identity before native init.

Scope: forward only the validated non-secret AIP_NPM_PACKAGE to the existing allowlisted child environment for build-sdk. No general env forwarding, no change to DB guard, release names/approval, public SDK/wire or deployment. Existing default, supplied package checks and generated import name unaffected.

Actual independent verification in both exact source layouts: 30 production/test/lock files each fetched and SHA verified. Real npm ci --ignore-scripts --no-audit --no-fund under exact lock blob 3910ade8c96af98f19cf6572ade8c85040ea4dd3 (typescript 7.0.2, Node 24.24.0). Baseline node --test product/tests/smoke-package-name.test.mjs product/tests/smoke-options.test.mjs 2/3 (configured fails exactly pack/PACKAGE_IDENTITY; default and missing-definition pass). Candidate node --test product/tests/smoke-package-name.test.mjs product/tests/smoke-options.test.mjs product/tests/sdk-package.test.mjs 10/10 each: real strict SDK build and offline npm pack default/configured advanced to intentionally absent engine init/COMMAND_START; existing missing-definition and 7 installed SDK package, ESM, declaration positive/negative and neutral runtime tests pass. Actual package smoke test intentionally stops before native service/DB; no native full smoke, provider, Worker or full RC success claim. No registry publish.

Changed source blob bad93ee8747cef7c5fd8b63f4508cfbbcc2ca3c7; new test 61720b094b911de5f5922d29d98e4a916aa5bd71; existing package tests 4c7453b1b3dddedc64abbd342accffaa0c418e5f.

Exact scoped input manifest (unchanged files except noted smoke source):
- Cargo.toml: 31fa95c8a4e6126712b4617706aac8f8f861e06b
- LICENSE: c8c29983c50f1b5f5c5bce829b1e1a7cce837e17
- crates/aip-contract/src/lib.rs: 9fad0599f79f1125ff668924bbb65174f2a4a6c3
- product/release.config.json: c05c460d86526924d015b25450c51036132c6928
- product/sdk/README.md: b14f6d549cb5b0bcc5aa274e8996ebef7f5d901a
- product/sdk/compatibility.ts: d05dcb54ac7f24ab0ee7bc2d93791ccd976c8b43
- product/sdk/index.ts: d838296d08392801ed7351cf26430db4d477bfdf
- product/sdk/version.ts: 68e04a486b30b34c7dbd2abe925ee77a715e6eff
- product/test-support/postgres-guard.mjs: fc79ec7f0807dcc9dfadf42e4c30f0f6c3f07bb4
- product/tests/smoke-options.test.mjs: 061038064a8bd8f604dc313f431af6d34fc64253
- product/tools/build-sdk.mjs: bd445efbd3c5ddc649004bf1c95537fdd79a4024
- product/tools/smoke.mjs: 4a6a478530a99eaef5814537e57e729e58fc84a7
- product/tools/version.mjs: f6e20609e1a7ee2b8b486d4c1b987a385b3d62e3
- spikes/spike-0-ts/package-lock.json: 3910ade8c96af98f19cf6572ade8c85040ea4dd3
- spikes/spike-0-ts/package.json: a22e1a85f4097a426a4a6de4170e529167c6bf57
- spikes/spike-v5-sdk/sdk/aip.ts: d70d1f98bbacb471a3876b4f28913c639b85b94a
- spikes/spike-v5-sdk/sdk/cache.ts: 235d9ee37ee57fae2835fe0c40cfa34e022f122c
- spikes/spike-v5-sdk/sdk/contract.ts: c469e0ca0913889e7442d2e568c91dc441661884
- spikes/spike-v5-sdk/sdk/generic.ts: b51c8cd954d39412cda083273a4bcde23f652d77
- spikes/spike-v6-transport/client/declarations.ts: 6c719337d8725a2f97ded66d02229da80fc0d171
- spikes/spike-v6-transport/client/infrastructure.ts: cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910
- spikes/spike-v6-transport/client/jobs.ts: 4f7e83964563dbbd688ed75bc0235153679e6a18
- spikes/spike-v6-transport/client/json-validation.ts: 6e93bb35f6530756fe202bbe5abd6b6e86804d93
- spikes/spike-v6-transport/client/privacy.ts: 96c55caa1c7193fec9652345b504f9693f23b8d4
- spikes/spike-v6-transport/client/query-websocket.ts: 624a443203d4eee09606ccabb45af0ab6c1617a8
- spikes/spike-v6-transport/client/rag.ts: 5661a9cfc333fd19ece91cabac08553665423093
- spikes/spike-v6-transport/client/request-id.ts: 10cfc2686552feb7593eade3a9ff54822d8e2ff6
- spikes/spike-v6-transport/client/transport.ts: b46d82c86a3c9ff006b99f251b9b30013db9f79d
- spikes/spike-v6-transport/client/typed.ts: 3f7d79721154ffdbba673b1068bb28d3607ce8a2
- spikes/spike-v6-transport/client/websocket.ts: 319f3cb9e23d996af2ac42a8e61509ab76824d81
