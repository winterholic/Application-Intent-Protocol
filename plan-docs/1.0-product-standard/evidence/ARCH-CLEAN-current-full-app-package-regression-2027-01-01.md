# ARCH/CLEAN — full current application package regression (2027-01-01)

Exact current main `401c16b5fb26071129538881777de2b9a9e5232b` confirmed unchanged at proof cutoff. This independently completes the formerly NOT_RUN full app-package module following the required local Cargo resolver source inventory correction. Prior actual targeted evidence (baseline0/3 expected failure, candidate10/10 and product source inventory384→387) is retained; see ARCH-CLEAN-package-resolver-input-provenance-WIP-2027-01-01.md. No product source or test changed for this verification.

## Exact execution and fixture closure

Recovered previously verified minimal formal source archive SHA256 a413a76e45aa636d8b851ecf7a8c0702a9198ca8d9a3ccdb3cccb290eac1e737 with exact registry correction overlay, existing verified resolver-support sources and app/deploy scaffold. Prior recovered tree survived the latest computer reconnect. Verified the actual test module, common registry, packager/manifests/version/app-deploy and existing deploy templates against exact current Git blobs. Added the **eight actual historical fixture inputs** read by the unmodified test module (seven wrapper manifests and one sample SDK file); each independently Git-blob-hash checked. These are the actual original inputs required by the existing historical group tests, not fake empty paths or removed checks. Other repository material is not claimed restored or tested.

| Exact current source or fixture input | Git blob |
| --- | --- |
| product/tests/app-package.test.mjs | 24a8a939f71d6fb4cef38720d8b7f7620edd225e |
| product/tools/embedded-inputs.mjs | c6d6f6bf9bcb670d386844164d6c0183c85f39b1 |
| product/tools/app-package.mjs | 3a3bcf4ab65777f49c5373092abf70c083ba6ff7 |
| product/tools/app-manifest.mjs | 26cb4bf56917dcf4d0f46b02e00afdb14ca64c10 |
| product/tools/package.mjs | 815a06bee85c93689e23b48a5b5034178ebc842c |
| product/tools/version.mjs | b1cd232e4a07cd2f8837acfd6f45068c6183bfbd |
| product/tools/app-deploy.mjs | 5ddb31a22e2abcba227c6d0383ba4ff10f9e05f7 |
| product/deploy/Dockerfile | 99beafed132d3d75b3d31ec1fea60a521207e170 |
| product/deploy/dockerignore | d0867171716b81ba4a35a656a9c7384bf8ce5926 |
| product/deploy/compose.yaml | 62ee3fde8cdeef71b635fbfc5926832c64aff741 |
| product/deploy/aip-app.service | edd7f52761393dff62860245f109065255d6cd32 |
| spikes/spike-v1-fixture/Cargo.toml | 051b89d75214ec75dcf1f785d50cb35ed1e1bea0 |
| spikes/spike-v2-read/Cargo.toml | cdbd51632e3c16d4b0de0355c17829e56f8fb6ba |
| spikes/spike-v3-write/Cargo.toml | e0ab6edfcbdfd480ee753a41b96409e0ebc0b974 |
| spikes/spike-v4-worker/Cargo.toml | 78cc4d16d70f20e87d5b34c61ebd02fa1281fd1d |
| spikes/spike-v5-sdk/Cargo.toml | 561b668e2fe1e886f32dbfc4249881287db779bd |
| spikes/spike-v6-transport/Cargo.toml | 127105f035a57687c9563b8e0c8565f8f11f1c94 |
| spikes/spike-v11-dev-checks/Cargo.toml | 1e53e02e96145d0d1160052b6d90ccc4bd653913 |
| spikes/spike-v5-sdk/sdk/cache.ts | 931207dab74ade53074307328596a6d2d4fc6cdc |

Node24.24.0. Original mandatory module, no filter, skips, test edits or substitute fixture semantics:

```sh
node --test product/tests/app-package.test.mjs
```

Actual **173/173 PASS, 0 FAIL, 0 SKIP, 0 CANCEL, 0 TODO, exit0, 44.49s**. This includes all new independent resolver missing/mutation/removal and manifest digest checks; retained application manifest/config/dependency/admission and output-cleanup checks, formal-only vs present historical source inventory, refusal of each partial historical wrapper and missing historical manifest, all four historical mutation checks, valid/invalid wire settings, original checksum validation and validate-only checks. No missing fixture or timeout. Actual existing controlled packager test fixture runs its real source operations and real local npm pack for test artifacts; engine/SDK build subcommands are intentionally controlled by the unchanged fixture. This is full execution of that existing test module, not a real native binary build or a release package proof.

Raw full unfiltered log SHA256 03bbbe38b2e0e2a2415d133faae83b7d4209cb65a15859aa50a14249ad85b964, exact exit-zero record SHA256 9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa. Both saved durably before release of execution lease. No product package-boundaries full suite, actual real package/installed artifact creation, minimal standalone compile or full hosted RC claim; those scopes remain separately NOT_RUN. Existing previous actual native and package proofs remain valid only for their own source hashes. No release action, selector change, gate removal or canonical status upgrade.
