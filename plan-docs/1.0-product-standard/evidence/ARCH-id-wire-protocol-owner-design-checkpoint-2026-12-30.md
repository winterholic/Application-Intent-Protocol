# AIP ARCH design-only: protocol identity ownership for ID wire types

Status: DESIGN CHECKPOINT ONLY. No source, manifest, lock, pin, release or acceptance changes. Baseline current 6eb6f05b786289f6e9825a31565cfc6cba525052; execute only after coordinating active SDK generator/pin work and available locked graph validation.

## Observed boundary

The formal `aip-protocol` crate is dependency-free, no_std, and owns the protocol version independent of product definition compiler and historical PoC contract. The even-pure `IdWire` enum, exact label method and `MAX_SAFE_ID` constant currently live in definition `engine/aip-definition/src/contract_metadata.rs`. They are consumed by read, codegen, worker, transport and adapters. Normalized-facts resource identity helpers remain in definition; runtime input/output conversion remains in read adapters. Do not move these dependent responsibilities as part of this package.

## Proposed scope and exact safeguards

1. Move only the exact pure IdWire enum, derives/default/label method and MAX_SAFE_ID literal to `crates/aip-protocol/src/lib.rs`; preserve no_std and zero dependencies. Preserve old definition contract_metadata reexport and read id_wire/codegen import identities. No new wire rules, labels, parsing, range, encoding, schema, SDK behavior or public feature variants. No new graph edge or dependency direction claim until actual lock proof.
2. Add actual dependency in both `engine/aip-definition/Cargo.toml` and historical `spikes/spike-v1-fixture/Cargo.toml` wrapper (same actual source lib). The root is already a workspace member of protocol. Audit feature and path inheritance in all isolated workspaces; don't guess by text rename.
3. Exact ten tracked lockfiles currently contain the definition package. Root Cargo.lock already contains aip-protocol v1.0.0; nine standalone locks do not:
   - Cargo.lock
   - prototype/Cargo.lock
   - spikes/spike-v1-fixture/Cargo.lock
   - spikes/spike-v11-dev-checks/Cargo.lock
   - spikes/spike-v2-read/Cargo.lock
   - spikes/spike-v3-write/Cargo.lock
   - spikes/spike-v4-worker/Cargo.lock
   - spikes/spike-v5-sdk/Cargo.lock
   - spikes/spike-v6-transport/Cargo.lock
   - spikes/spike-v7-migrate/Cargo.lock
   Generate/verify exact locked Cargo graph; compare only expected local package dependency additions; no unrelated third-party lock churn.
4. Product package source inventory already includes crates/aip-protocol and src/lib.rs. Audit historical prototype standalone package source inventory and require protocol source/manifest if its actual graph uses it. Preserve all mandatory source requirements, historical evidence and package checks. Keep `tools/check-engine-ownership.py` dependency-free protocol guard; strengthen actual graph coverage without weakening previous guards.

## Required proof before integration

- Exact original and candidate bytes for all enum variants/default/labels/MAX_SAFE_ID and actual public type reexports compile. Direct no_std protocol and definition/read tests, actual native boundary conversions, no changes to SQL or public rejection behavior.
- Actual locked root and every affected standalone graph (modern pinned toolchain). Verify no unnecessary compiler/worker dependencies introduced by protocol; product/standalone package source absence/mutation checks preserved.
- Coordinate CLEAN/AUTH: regenerate actual normal SDK corpus on exact current compiler/generator source. All retained canonical/language/legacy values must be unchanged. No hand-edited hashes, no stale or mixed type identity artifact. New actual source linked CLI/full alternate suite/RC not claimed from metadata alone.
- Future relational adapter trait/Dialect and driver extraction is separate; the completed pure relational data type owner is compatible with either architecture. Do not expose auth/tenant/budget policy via this package.

Decision: deferred until actual environment capacity, coordinated generator seed and lock graph validation. This is an actionable design checkpoint, not implementation or checklist completion.
