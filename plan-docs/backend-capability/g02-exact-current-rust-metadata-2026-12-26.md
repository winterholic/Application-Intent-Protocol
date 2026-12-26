# G02 — exact current changed Rust closure metadata compilation, 2026-12-26

Reviewed target `4913279ad65f1e6a3eb136c0aae8c55d011e352e`. The earlier retained clean source archive base `e025f2d3ba6817ecc0c1e3c0efb22f6e6c4789df` is modified solely by the two current production Rust overlays `crates/aip-execution/src/integrations.rs` (blob `fa5fc3f53c8e2d9189e64f76fb0721c65bd00786`) and `crates/aip-migrate/src/verify.rs` (blob `860706b7be9c37bb62d846ed1a9f3d0a47eb40ae`). Existing Cargo manifests/lockfile verified unchanged.

The actual standalone Rust 1.98.1 metadata compilation was run with an isolated source and output tree and coherent retained default-feature direct dependency metadata from previously built workspace artifacts. Exact Rust source closure: 19 execution, 10 read, and 20 migrate source files, all Git object pins matched. All 33 direct retained artifact sizes/SHA-256 pins checked. No shared Cargo target modification, downloads or clean massive rebuild.

All three actual metadata outputs compiled successfully (exit 0), replacing the relevant dependency metadata in compilation order:
- aip_execution: 3,265,240 bytes, SHA-256 `11c5dc6a8f2aae91524b366609737386c526d0085786f7f7f21e119aaafa4a22`.
- spike_v2_read: 464,891 bytes, SHA-256 `480292785458681a0046542f8591c3764c1f5d8390a15aa986f5f66a0a0cbc8f`.
- aip_migrate: 2,377,269 bytes, SHA-256 `8ed57c40246fbbfa84cc29c4295f4e6dbaa5eff1c137e7f6203125e44d41e8d8`.

Raw script, source/dependency manifest and actual compiler output archive `libfile_02c666c94070819191707460a145166b`, SHA-256 `f6c0d4ef588b5a23c7b1dace74a006f62e0e8cb04ff9837e5c75b82fd88b6202`. This is exact changed default-feature product closure metadata compilation, not a complete current Cargo build/clippy, runtime or MySQL-feature build, release certification or managed-worker test. No integrity fixture rerun. G02 remains IN_PROGRESS for original full gates.
