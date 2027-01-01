# CLEAN-03 / ARCH-01 — neutral fixture for local read plan and formal-only source boundary (2027-01-01)

Exact baseline `193cd862a1949ff5e244a0ebc32dedc81f4a0f87`, tree `9badb1733c3219320e2badc698f592f0d64bee2d`. Only selected service unit fixture changed in candidate source checkpoint `8c60430b9a2645a42ec91b672e56509488735a9a`, tree `72a2a6c78ddb0b5f277551069b24a72d6710a7b9`, lib.rs blob `59e440aa0cb37a7f17ad14eead639151e252d8e4`.

The existing test `binding_generation_tests::local_read_explanation_is_not_an_execution_or_authorization_result` previously imported the historical recruitment fixture to exercise ordinary local read-plan analysis. The independently designed neutral Observatory declares only an ordinary ID, label, read projection, sort and budget. The same test now reads its ID. All 12 original assertions remain verbatim: the six false execution/authorization/deployment/adapter/cost/runtime-preparation flags, exact execution digest and contract fingerprint comparisons, default missing sql/params, explicit SQL SELECT and invalid clock refusal. No product code, policy, planning behavior, historical fixture/source, or other selector changed. This removes one historical include from the formal test source, not the entire legacy test dependency.

## Actual paired verification

- Immutable exact f53e1c2fc0fefe4f1333fd83abd73886788bec4b linked CLI, SHA256 dd7ddb2efa00e9055409bc977b0415c45d934ff61148ad19e878f23d125a4597; prior runtime source matches the baseline's engine/crates/Cargo inputs. Actual service check/catalog/explain-read behavior asserted for both old and new fixture: **12/12 +12/12 PASS**, including digest/fingerprint independently read from actual CLI check/catalog; explicit SQL and invalid non-RFC3339 clock. No database or auth provider call.
- Actual official pinned Rust1.101.0/Cargo1.101.0, locked `cargo test -p aip-service --lib -j 2 binding_generation_tests::local_read_explanation_is_not_an_execution_or_authorization_result -- --exact`. Initial strict missing-DSN build refusal exit101 retained, no test ran. Existing documented `AIP_TEST_NO_DB=1` local diagnostic-only loop used for the same precisely filtered non-DB unit (no other tests). Baseline **1/1 PASS**, 0 ignored,137 filtered, actual build2m28s. Candidate **1/1 PASS**, 0 ignored,137 filtered, actual service relink23.04s. No DB or live policy check.
- Exact candidate staged blob matched remote source checkpoint after actual tests. No test count/selector weakened.

| Raw receipt | SHA256 |
|---|---|
| paired-cli.json | 20d48872c8e9def0f113a9dfec3f9c8d8ac19f6fdfbaf79847a5efae1b811bdd |
| rust-old.log (initial strict refusal) | 51d7fd15c4d2c15d94f7bc816cda4fc9d2489e06667eb213ac708fb12e5d178d |
| rust-old-no-db.log | b19c41553e333f1deabc7f7ca497c27613b174d59bfd1bfb09e27c4272177647 |
| rust-new.log | a37075a64e6c90aad08b1117df001fa9f22829a4b271711b37bc999b80fd8dd1 |

Private raw archive SHA256 9841128402dd56125ad387dcd7d8b55f567a78d4ca4b92bedf1c21e4b8df1190, all actual logs and exits.

## Exact disposable formal-only source census

Separate clean source extraction from exact baseline 193cd862; omitted only top-level historical `porting`584, `prototype`50 and `spikes`738 tracked blobs (1,372 total). Retained **3,322/3,322** independently checked Git blob SHA1, symlink mode checked, zero mismatches; all three omitted roots actually absent. Retained source46MB, lock SHA256 6400ea3c3c475649731f44c50aac66798176ff20db52d4af7111309b28ec3f68. Retains the rest of tracked repository including still-legacy test/doc material elsewhere, not a fully purified source tree. Static parse of all23 formal crate/engine Cargo manifests: 56 ordinary and25 dev path-dependency declarations, all locally resolved retained Cargo.toml, no outside/missing paths. This is static manifest analysis, not a locked transitive graph run from the formal-only archive.

Separate literal historical include/path reference census in exact baseline crates/engine: 53 matching lines across30 files; 33 in22 integration-test files,20 in8 source-tree files (test modules). Candidate removes exactly one of those source-test references. Full unit/integration test closure retains actual historical fixture dependencies. A clean actual formal-only product build is still NOT_RUN due shared capacity after the paired test profile; no fabricated package or official release provenance. Earlier separate actual formal-only debug package with prebuilt CLI establishes packaging byte equivalence only.

No canonical acceptance promotion, no full RC, release provenance narrowing, source deletion, or official release. RELEASE_BLOCKED remains.
