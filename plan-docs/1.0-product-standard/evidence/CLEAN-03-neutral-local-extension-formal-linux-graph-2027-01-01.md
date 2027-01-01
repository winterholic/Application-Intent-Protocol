# CLEAN-03 / ARCH-01 — neutral local extension plan fixture and actual formal-only Linux metadata (2027-01-01)

Exact current tested Rust baseline `b1cd4a8c98fd66af22ac8dbedd0f87f20ffa2397`, tree `b3858313a0264316ed41016dfa8391a51efbfad4`, including the existing conditional guard help correction. Candidate source-only stage tree `f588f6497793261b10817a615ff192cf2a5dc876`, service lib.rs blob `72f5e6cbeb78a8aca6e183bd7345cefd6606c118`. This exact source blob was previously checkpointed against 25c41254 and reconciled to b1cd without overlap; the current sema and previous neutral read-plan source remain unchanged.

## Exact fixture and actual test correspondence

The existing `binding_generation_tests::extension_explanation_uses_public_read_descriptor_and_native_input_validation` imported the historical recruitment fixture to validate a local effect-none extension plan contract. Its independently authored neutral Observatory/Instrument/InstrumentLog definition retains an ordinary group-count aggregate access, typed Id input, effect-none descriptor and deadline. Only its domain fixture and corresponding name/field/implementation literals changed. All 14 assertion source lines remain with the same conditions: read/effect/deadline/contract, input and key state, no Postgres isolation, valid typed input accepted without echo or implementation disclosure, four malformed inputs each refused with the existing code and no private marker, two existing internal-descriptor refusal controls and existing unknown-name refusal. No production source, authority rules, worker execution, or new public capability changed. Together with the prior neutral read-plan fixture this removes the last two recruitment fixture includes from this service source test section, not all historical tests.

- Actual immutable f53 linked CLI SHA256 dd7ddb2efa00e9055409bc977b0415c45d934ff61148ad19e878f23d125a4597 local service check/catalog/explain-extension paired old/neutral **19/19 +19/19 PASS** (internal facts mutation controls are Rust-only, not CLI-executed). This uses the previous runtime, not the later sema help change; the current Rust tests below are authoritative for the exact latest source. Two initial neutral draft grammar refusals are retained; adjusted fixture only, no grammar implementation was altered.
- Actual pinned Rust/Cargo1.101.0, normal locked test invocation, documented pure local `AIP_TEST_NO_DB=1`, same shared target. Baseline `cargo test --locked -p aip-service --lib -j 1 binding_generation_tests::<name> -- --exact` for the existing extension test and retained neutral local read-plan test: **2/2 PASS**, two independently selected units each 0 ignored/137 filtered (first compile2m07s, second0.93s). Candidate same two exact units: **2/2 PASS** (first service-only relink17.55s, second0.32s). Existing internal descriptor negative assertions actually executed and preserved. No database, provider, Worker, or full crate test run.
- Candidate staged exact source blob and clean diff checked after both pairs. No new skipped or removed test.

| Raw receipt | SHA256 |
|---|---|
| paired-cli.json | f960f2c3d7b749e5e3c6ffb8be29209a94446a6e607bb56d143580abf79410a1 |
| old extension unit | 4745a02c21e3e4e4d8a79a89bbad101aff776b930b559f915db44caf92191298 |
| old read-plan unit | c4124cb189d62e0d15b3b91ac147325fa2066530698ba8c2dffd6ad624687649 |
| new extension unit | aa30ef19d5cdf016cce5861cd5ac1021b102383d2ac994317991da90fb904ccb |
| new read-plan unit | 7fd557635ff8d7488dc8d65228d1dfb00dc6f373bd3b9adb2d937173da909f0b |

Private raw archive SHA256 51559f137c6e1620dc9ad231bc7e795e952f073f74a4f8c21974146a2b81aeef retains source fixture, draft refusals, all actual logs and exits.

## Actual separate formal-only metadata (source193cd862)

The prior exact archive `193cd862a1949ff5e244a0ebc32dedc81f4a0f87` retained 3322/3322 exact tracked blobs and omitted only top-level porting/prototype/spikes (1372 blobs); all three roots absent. It predates the newer source test/SDK/diagnostic changes and is not claimed to be the current whole tree. On that clean disposable archive with actual pinned Cargo1.101.0:

- `cargo metadata --locked --offline --format-version 1` actual exit101 because official all-platform `android_system_properties v0.1.6` is absent from local cache. Raw stderr SHA256 af8c357177992ac19fcf860b9ec8a3b8a786fb756a1d0d336b799e19875fe553. No outside/legacy-path failure inferred.
- `cargo metadata --locked --offline --no-deps --format-version 1` actual exit0,16 workspace/local members, all exact retained manifests, no outside/missing, no transitive resolve. Actual JSON SHA256 03ce9392b7decaaf1647a4200cda4f73c86ed52510c1ce71ae6a8baae136a647.
- `cargo metadata --locked --offline --filter-platform x86_64-unknown-linux-gnu --format-version 1` actual exit0 for the real host: **362/362 resolved package nodes, 23 local manifests, 16 workspace members**, every local path under the scratch archive and exists, zero outside/missing. Actual JSON SHA256 a22e9ae389ab939ef7c3e5faadf2a367c0812a4f6b3195ec213b6e8b6ce9aab1. No target directory created, no compilation or link.
- Private raw combined metadata archive SHA256 5918700cf496321e8863ee73a02fe185f9195cb9892c14f0a8eca3943f6c358d, all actual JSON/stderr/exits retained. Linux success does not conceal all-platform offline failure.

Full formal-only compile remains NOT_RUN under limited shared disk; all remaining historical DDL, Worker, auth and other fixture gates retained until independent full equivalence. No full product cleanup, whole RC, release profile, publication, or canonical status promotion. RELEASE_BLOCKED remains.
