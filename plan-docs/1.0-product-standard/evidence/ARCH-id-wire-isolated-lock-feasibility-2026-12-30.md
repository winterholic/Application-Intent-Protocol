# ARCH design-only — Actual isolated IdWire protocol dependency/lock feasibility (2026-12-30)

**DESIGN FEASIBILITY ONLY. Not an implementation, integration or completion claim.** No enum/source, active compiler manifests, lockfiles, normal SDK pins, runtime or release changed in main. This extends the earlier private design checkpoint b7ecddf on the current verified base 102b409cc15734eb496e55bd360d1cf3658bfef7. The actual IdWire responsibility move remains deferred until coherent current compiler, full linked product and normal fingerprint validation can be coordinated.

## Actual isolated proof
44 local Cargo manifest/lock/toolchain files in the independent source audit matched the exact current lock graph; remote compare through the current base had no Rust manifest/lock changes. A separate root copied the real manifests and ten lockfiles, with source target discovery pointing only to read-only existing source paths. For all ten root/standalone manifests, actual Linux pinned toolchain `cargo metadata --locked --offline --manifest-path <manifest> --format-version=1 --filter-platform x86_64-unknown-linux-gnu` passed before any design changes.

In the isolated root only, the single line `aip-protocol = { path = "../../crates/aip-protocol" }` was inserted under [dependencies] of both engine/aip-definition/Cargo.toml and spikes/spike-v1-fixture/Cargo.toml. Actual normal Cargo lock generation through offline metadata succeeded 10/10. The resulting graph was then verified with actual --locked offline metadata 10/10. Parsed TOML package comparisons prove exactly one changed existing package (spike-v1-fixture: one added local dependency aip-protocol) in every lock. The root already owns the protocol package; the other nine each add exactly the local dependency-free package aip-protocol v1.0.0. No external dependency, checksum, source, version, other local package or lock format change. Generation/verification raw log SHA256 6f0bcee656b6dcc9ba4daef640d7b8768a892ebd7017a06ff123e8e55dbf7cb7.

## Exact reproducible isolated lock and manifest evidence
These are Git object hashes of the actual old and generated isolated files, not manipulated golden values. No generated file is committed as an active product input on this design-only branch. The exact additive deltas are the isolated dependency line above; each lock gains the string ` "aip-protocol",` in the spike-v1-fixture dependency array; all nine standalone locks additionally gain this local package:
```toml
[[package]]
name = "aip-protocol"
version = "1.0.0"
```

| Path | Old Git blob | Actual generated isolated Git blob |
|---|---|---|
| Cargo.lock | 16c4a50efb5de8b109573ba9bca59282880f340f | 3c4416e44792aaf3d5d8dbc7f4964d1af535853f |
| prototype/Cargo.lock | 08840618da7442a15b0d65b7c25bb9a49725656d | 3ea5b4cbb776f4f68ff9a427c3fb5bace1ac2c38 |
| spikes/spike-v1-fixture/Cargo.lock | 42812a98fdd0c05900d600659241899da72a1ed8 | 94843737f4e6f9db30e5376ddb70c6e46ea8b722 |
| spikes/spike-v11-dev-checks/Cargo.lock | dd802d8f0f79c01d4159c3cbbd74ceca5f638278 | 68535cde61a109a030360bd7cd603826345630f1 |
| spikes/spike-v2-read/Cargo.lock | 80134f8c95bd4dde6aeba4f49f60c5d812c6cd8a | 2dc8613a88bcd334ee7c2374627f50c539677865 |
| spikes/spike-v3-write/Cargo.lock | 2f48bcb69b59181479a27e08666c007341e14ea7 | 1fb993daaa90ed560c9ab8823ad7b134d3ab9723 |
| spikes/spike-v4-worker/Cargo.lock | 433c6658ff2134ea71e922e322fe7f3f61414517 | cf96478adb7f4691b24d4b479820e2be00af850d |
| spikes/spike-v5-sdk/Cargo.lock | 03fda3946e04cda179d51ce73a3e05483ef49705 | cc488bae8b4c5204d5e159889aa4a4d70bb0d7f1 |
| spikes/spike-v6-transport/Cargo.lock | edee61ca22afecb7ade6815bbe8856b0914d3988 | b51cc24e1236448c41a48e7d2f157df7cdda913e |
| spikes/spike-v7-migrate/Cargo.lock | 516d51b8c659fe42d37ae35ff660c7d057bf772e | 48012e4755f6393f710618d2a02f268b90d91253 |
| engine/aip-definition/Cargo.toml | 2c5aa2fee14ca086113f461faa26e68f26ed9ecd | 2485eac0bf90a67e79c67d9841133997ea87b6cf |
| spikes/spike-v1-fixture/Cargo.toml | 051b89d75214ec75dcf1f785d50cb35ed1e1bea0 | 608f3d416c1df9a3a8c63b06670b0f1e0e167fb2 |

## Required next source scope, not yet implemented
The pure existing IdWire enum (Clone, Copy, Debug, Default, PartialEq, Eq; Legacy default; exact three labels) and MAX_SAFE_ID can move to dependency-free no_std protocol owner with unchanged old definition reexports and downstream read/codegen import identities. Keep normalized facts/type helpers and runtime wire parsing/conversion where they are. There is no serde derive on the pure enum. Do not change public labels, variant order, representation, range arithmetic, errors or SDK behavior.

Existing exact product source input inventory already includes crates/aip-protocol manifest/source. The now-fixed historical prototype bundle source inventory's actual normal graph check requires adding crates/aip-protocol to both formal source lists when the edge is implemented: current valid prototype graph is ten local packages, future eleven. The existing `tools/check-engine-ownership.py` static advisory/codegen graph guard expects definition + own formal module; its allowed exact path graph and existing negative tests must include only the additional dependency-free protocol owner, preserving prohibition on runtime SQL/worker/test dependencies. Existing full product ownership guard's protocol independence and mandatory legacy wrapper checks remain. No prototype or product packaging source change made by this design audit.

Required actual implementation sequence: synchronize with AUTH/CLEAN on a stable current compiler/pin generation window; regenerate locks normally; verify no third-party churn; compile actual no_std protocol, definition reexports and full dependent graph; actual native wire parsing/conversion and public compatibility tests; normal actual SDK fingerprint corpus generation/unblessed equality on exact current sources (all retained values unchanged); full coherent current linked product and relevant feature proof before main integration. Do not treat this lock feasibility as the actual source move, full Verify/RC or release readiness.
