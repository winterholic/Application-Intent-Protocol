# ARCH/CLEAN — exact product package-input resolution boundary (2027-01-01)

Base `2d8038f3b21f4429c4ba4a2323706f050ea60b0b`, tree `0877a82be6c48a5b11f6ba51c96ba2c585fc324f`. This is independent actual source inventory and Cargo metadata proof, not a release, source distribution, compile, full mandatory test run or acceptance status change.

## Exact input boundary

The literal current package collector (`product/tools/package.mjs` 815a06bee85c93689e23b48a5b5034178ebc842c and registry `product/tools/embedded-inputs.mjs` 777b1db9f309f57d69779097c6a74e8533044fee) run on full current checkout produced 496 checksum inputs. The existing wholly omitted historical compatibility group contributed 112; the 384 formal inputs were materialized independently from exact tracked Git blobs (8,770,633 bytes), then the same collector run on that actual bare source tree produced all 384 identical paths. The previous actual formal artifact inventory383 had one new tracked input in current tree: product/sdk/engine/owned-data.ts. Five prior source inputs changed since c4f79cfd, separately tracked. The 384 actual paths include no matching FaceReview/Ariari/Merrivoo/FlaskBB/Infisical path, no porting/, prototype/ or spikes/ path. This is a path inventory, not a name/content/license or whole-product claim.

Original 384-file source archive SHA256 a413a76e45aa636d8b851ecf7a8c0702a9198ca8d9a3ccdb3cccb290eac1e737, manifest 3953ee3f6f8ab9a07f4a04b1878f069e8906638d722bb8d40107767f2837034a, original verification log 1cbd5bef6ffda9572becce4c8e84488ae0afbd3d97e58443f556b42b97f3252c. After another managed computer reset, the exact archive was restored and all384 verified again before executing Cargo, without any independently invented paths.

## Actual locked metadata before and after, no compile

Official Rust1.101.0 commit 4fe83d837d4fb63f0c49e9bf5c74ea07cb8ced25 and Cargo1.101.0; published checksums verified for rustc, cargo, rust-std, rustfmt and clippy. Existing authorized official registry cache reused. Command from actual source root, no features or skip:

```sh
cargo metadata --locked --offline --format-version 1 --filter-platform x86_64-unknown-linux-gnu
```

| Source snapshot | Actual result |
| --- | --- |
| Exact original collector inputs, 384 files, no invented dirs | **FAIL (exit101)**. Workspace member crates/aip-auth references aip-test-support, missing crates/aip-test-support/Cargo.toml (os error2). |
| Separate scratch snapshot with only the following exact three tracked test-support source paths added, original manifest byte-identical | **PASS (exit0)**. 361 resolved packages and 361 nodes; 22 local packages, 15 workspace members. The default CLI normal/build-edge traversal has 20 local formal packages, does not include aip-test-support or aip-test-fault-proxy, and does not include legacy/PoC path origins. Each actually listed target source exists. |

The actual three added Git blobs are:

- crates/aip-test-support/Cargo.toml: 038be494f87810b59139fc0b5ac3929aa88d5446
- crates/aip-test-support/build.rs: 9bf78747340274207283a59df9cbe95da5a66c55
- crates/aip-test-support/src/lib.rs: 2a7bd625ac80bd40f463b82bf9f47b5cb8e0865e

All three are materialized byte-exact with independent Git blob hash validation. No actual resolution need for fault-proxy or named legacy tests in this default metadata scope; no additional source was added. The existing original384 snapshot is unchanged. The resolver needs support manifest ownership even though the documented default normal/build graph does not link that test guard. Existing support guard and all required CI/RC lanes remain intact.

Raw stdout metadata SHA256 81b223ddd8bf386cf300b9e54da914f967cd45b97def2a88edc6703a6e4f9269, failing raw stderr f5b856d57d681546096dc033fd8b2a42ecc35f1a5d30c74f2ba648d7499c04fc, initial exit record 39b8dc3fc8b44765c8e6f1adee04c5b465e555ab791cc42d0d9e810d5b64297c, final exit record 9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa, final stderr empty. Private exact raw logs/source/checksum archive SHA256 fa773b435ac096934d9d33a735827290facd74a1bb7c78ec0b75b7f1eca20111. No Cargo link started in this verification.

## Preserving real test ownership

Actual current CLI manifest `6ba359f11173aaf2f5e4eb62a1dcbf90c7f5ab17` still has 32 explicit required-feature test declarations (17 MySQL, 15 PoC runtime), all byte-identical. Minimal snapshot does not materialize these files; actual default metadata CLI target list has only binary and build script, not the missing tests. This is not a workaround or permission to omit tests from the normal checkout. Full historical test inventory and tests remain mandatory. Connector-only pinned read of the 32 original files found direct compiler-injected CARGO_BIN_EXE_aip references in 11 files (13 lexical occurrences), and common-helper usages in 12 PoC files. These are source observations, not test execution counts. Existing `tools/verify.sh` (10d88d3c8699dbdcc8c30858e5be05b8d3754a7b) requires explicit DB guard (line160), PoC and MySQL all-target lint (193/195), workspace tests (211) and full PoC runtime (213); separate legacy compatibility lanes stay required. A future architecture separation cannot be a rename or removal of these registrations or tests without actual equivalent runner ownership and unchanged required gates.

The shipped debug artifact documentation explicitly says it is **not a full source archive or a guarantee the binary was compiled from those source bytes**. Therefore the actual narrow issue identified is a missing Cargo resolver input in the package input inventory, not a claim that the shipped binary is incorrect or that the artifact contract promised a full source distribution. A later narrow registry correction may add exact three resolver inputs so both packaging entrypoints account for them; new package/runtime proof and fail-closed missing-input tests remain required. Default metadata only is proven. Fresh minimal source compile, alternate feature graph, all-target/build/test closure, actual release profiles, MySQL/Worker/native/hosted full RC remain NOT_RUN for this snapshot. No checklist acceptance upgrade.
