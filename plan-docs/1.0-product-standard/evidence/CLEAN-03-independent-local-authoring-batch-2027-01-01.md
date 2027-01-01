# CLEAN-03 — independently designed neutral local authoring fixture, seven-test paired proof (2027-01-01)

Exact baseline source `41d8e7c03217f95337a63baf87a2242bf9691203`, tree `0019678e9337d55ea137e3d08fafcfdb1eccad73`; exact candidate checkpoint `98be40ef821e51df4e969863199ea0c9ed1b1d61`, tree `efdc2a92d6d06e54830fffc46da0e90069d5ce35`. The two exact tested paths: cfg(test) service lib.rs blob `042efb06e5af315ee67ffb7bfe8b1d7388e34517`; independent fixture `product/tests/fixtures/ordinary-archive-authoring/app.aip` blob `0f8c61e697b47669d66f24e709b386d1edade73a`, SHA256 `f3b80f147d7e4f84171cefc113ccf136fa0fa96094574cf02edfcb0a2ad212aa`.

## Actual dependency change and assertion correspondence

The shared local authoring test helper previously loaded the historical FaceReview definition. Now it loads an independent ordinary archival intake/display fixture through the same existing actual file loader. The new domain uses four neutral resources, an ordinary typed numeric transition, an ordinary create and follow-up transition, two public read and two public write extension descriptors, one actual internal extension descriptor, typed UUID actor reference, bounded ordinary text, visible group aggregate. It does not depend on the prior application source, Redis, Mongo, UI overlay, browser, real database or Worker implementation. The initial attempted Text direct transition input was refused by the existing compiler; retained as fixture authoring evidence, and replaced with the ordinary numeric delta rather than changing product grammar.

Seven existing tests and all **63 assertion macros** remain (including existing loops/negative conditions). Six complete test functions are byte-identical. The single write-extension explanation function has only corresponding neutral domain identifiers/input-field names/implementation marker and resource facts paths changed; every condition retained. Historical app fixture/source and other native/Worker/UI/ORM gates remain.

| Existing exact test | Assertion macros unchanged | Technical condition retained |
|---|---:|---|
| local_catalog_excludes_internal_actions_and_uses_sdk_fingerprint | 13 | existing public descriptors and codegen correspondence; internal defensive exclusions; local-only claims |
| local_diff_distinguishes_execution_changes_from_sdk_changes | 9 | identical definition and execution-only change; no compatibility assumption |
| canonical_catalog_and_diff_report_both_fingerprints_without_replacing_the_pinned_one | 11 | canonical opt-in, legacy pinned, exact scope/diff behavior |
| apply_input_diff_exposes_changed_member_names_not_values | 6 | public typed patch/input change member names, private descriptor exclusion, no range value echo |
| extension_explanation_reuses_write_validation_and_isolation_without_invocation | 17 | same write metadata/typed UUID and bounded Text, existing invalid inputs, explicit no-execution flags, isolation reporting, internal/effect mismatch refusals and no implementation/private data echo |
| read_only_ts_binding_uses_the_runtime_read_extension_fingerprint | 4 | existing read-only generated fingerprint and no public write descriptor |
| default_ts_binding_keeps_all_write_extensions | 3 | existing default all-extension fingerprint and write descriptors |

## Actual independent verification

- Actual verified current linked CLI `293265b2974b976e7c7068ebaa92d2cf6fbaaeb3f0e802f7f622ee2f46debf8d` built from exact83ac6a77 diagnostic source. On both old and new fixtures, actual local service check/catalog/canonical/diff/generate read-only/default and write-extension explanation, including existing invalid input and unknown/internal descriptor refusal, **35/35 +35/35 PASS**. Synthetic fact-mutation checks are Rust-only, not claimed here. No actual worker, auth, DB or extension execution.
- Baseline exact prior service unit executable built in the immediately previous paired neutral diagnostic run, source corresponding to integrated `7ed99255ae755bb464c701ab66f59a14031425da`; exact Git diff from that source to baseline41d8 of crates/engine/Cargo manifests/lock/toolchain and the runtime-loaded original fixture is empty. Actual binary SHA256 `d7ebc2d6f02dc15c2a94ade77db0e7a844bab5370f199a7772c879e087134d24` verified before/after. Actual seven individually selected `--exact binding_generation_tests::<name>`: **7/7 PASS**, 0 fail/ignore, 137 unrelated filtered each. Reused actual compiled test executable; no duplicate baseline link.
- Candidate actual pinned Rust/Cargo1.101.0, normal locked `cargo test --locked -p aip-service --lib -j 1 -- --exact <seven full test names>`, existing documented pure local `AIP_TEST_NO_DB=1`. One actual incremental test build2m30s (shared dependencies rebuilt after another linked package), exactly **7/7 PASS**, 0 fail/ignore, 131 unrelated filtered. Candidate executable SHA256 `27282baa2dbd8743905e7e1dd13988490fcd33a17b65c75f64f94ebe00eae1fd`. Exact staged source tree and pinned rustfmt check verified, no full crate/native/Worker test run.
- No legacy fingerprint pin rebless or removal; prior182 pinned definition paths untouched. Existing golden design already permits added independent fixtures; no claim new fixture is pinned or formal release accepted.

| Actual raw receipt | SHA256 |
|---|---|
| paired-cli.json | 224b750deb26d5f71715d99524a8b9b9823d2e33427f052c941d8bb4904dfd19 |
| old local catalog | 83e970fc1e08b000622206c27aaf0632d214e136b4d3ddce76fed8b9030a699d |
| old local diff | 7681d9c78684662b5f8c327a7fe6713c363ad909fd3e5e612d768d67dc0269ba |
| old canonical catalog/diff | dbf45374af93f191bceefe56d8b7bbd04a365494bb36afa9408c291e757b535d |
| old apply descriptor diff | 4b34daa2441134b8b7022379a3067836a4ca6de41bec68d6d35b514452c84016 |
| old write-extension explanation | 85c74800e68efb3afe4afec7040cbd1e8e1f8fc37f3da844c687f2e01a91f347 |
| old read-only binding | 1ce3b3e80086543cd0f36a1486dc866ce9fbd0cc6d193bc3ddbc51d3ed1383a4 |
| old default binding | 592297eba4d012b98e294689e03be49519807b1f69f56eddc0cda2b1772f5302 |
| new-batch.log | fc4881d39dc6f65f4daa51f27f8a29a627161f1cdccba91163fb4be3dc17ed6d |

Private paired raw archive SHA256 `acf73ceaef2a27c397f26f70732ffc3c86d8871a65c7c67b4f46cc1dbbf8cb0f` includes all exact source/CLI/unit outcomes, executable hashes and exit statuses. Earlier baseline-only archive SHA256 `8b5c15681a3166b12e4d53ede0518530913007440cd2dc9fab42d755015022cc` retained separately.

This removes the remaining local authoring fixture app-load dependency in the service test section, not unrelated synthetic diagnostics or genuine legacy application coverage elsewhere. No production source or authorization expansion, no whole repository cleanup, formal-only fresh build or hosted RC. RELEASE_BLOCKED and canonical status remain unchanged.
