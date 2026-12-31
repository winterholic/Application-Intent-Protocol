# RC-01 ordinary first-party PostgreSQL combined regression (2026-12-31)

**Scoped actual PASS: 51/51 selected mandatory ordinary native files, 145/145 tests, 0 failures, skipped, cancelled or todo; every file and final isolated schema residue 0.** This is not a full hosted lane, release-candidate approval or 103-item acceptance closure.

Exact inspected clean checkout main `55b8687955564b5e81094242ff38ca898f01de36`, tree `17f3376092d010dedda47bef3a13fc639c0e0850`. Actual linked CLI from `8f15252a9e8ea08d0310a32feba691f9fa3f17b4`, tree `a0987fd01bb1e53239e79f4c62925df7c6f02466`, SHA256 `e4f10f7c83ff0d3844df484a07dab0c79521c85312beff6b6541cdd0038267f8`, Rust/Cargo1.101.0 actual locked earlier link. Source comparison across engine, crates, Cargo.toml and Cargo.lock is empty; current TypeScript/Python SDK and tests executed from exact checkout, not older installed package. Node24.24.0, CPython3.12.16, signed PostgreSQL17.12 Debian package (17.12-1.pgdg13+1), local isolated fresh UTF8 database cluster. This is **not** hosted workflow's Node26 or external adapter proof.

Inventory exact workflow `.github/workflows/sdk-semantic-e2e.yml` step “Run generated SDK and D semantic journeys on PostgreSQL 17”: 53 `ordinary-*` selectors, 52 native, 1 offline-only. Included all 51 pure first-party native selectors below, in declared order, each as distinct `node --test --test-concurrency=1 <file>` invocation, one fresh disposable PG cluster, test schemas cleaned per file, exit code 0. Combined test-runner durations sum 633.992s; shell command exit0; PostgreSQL stopped cleanly and temporary cluster removed. No retries, test exclusions inside files, code edits, or skips.

Excluded explicitly (NOT_RUN by this scope, not treated as success): `ordinary-catalog-link-native.test.mjs` (mock external OAuth provider), `ordinary-effective-object-config.test.mjs` (offline config), additional portable `sdk-json-integer-read.test.ts`, six general semantic selectors and later declaration/author/template/other workflow steps. Worker, provider, live MySQL, full hosted release lane remain separate; no workaround, no CI selector changed. The preflight mixed native file has Windows-only skips that did not activate on this actual Linux run (3/3, no skip).

Evidence hashes: manifest 710bbe5d74df889f1c09ec3a2b66904fd5ad3028568506675cf6e8489c5a6f55; full per-file TSV 88d5d9597fc67dd2480cd1c68d6ad9060a0f1399fb8caf77318b22481f9b5af5; exact source blob list 1c2190eae5af037977d7bc31eb36b8fbbfeb3a0645716511f6e300b9e11b87fc; checksums manifest 895a60bbc9b33cd7961d9f5cce2fc2149a7ab8fe83a0c0150cc1b51ed27e3fbd; residue file SHA256 9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa. All 55 manifest checksums verified, separate private raw archive SHA256 475623f34f349e6a28fc290d26c49a10146aee58ffb4904ede07422b15c807f2 (actual archive uploaded, 94324 bytes). Per-file raw log hashes below. All rows exit0, 0 fail/skip/cancel/todo/residue.

| Native file (product/tests/) | Tests passed | Duration ms | Source blob | Raw log SHA256 |
|---|---:|---:|---|---|
| ordinary-survey-priority-native.test.mjs | 2/2 | 2922.239388 | `d7725b28f347d4584a530e75f562be2bd8540674` | `a627c25685e9c465c22d696ba6c17c3c825cc3495085cf76c8e6d3da022ffcec` |
| ordinary-archive-intake-native.test.mjs | 2/2 | 4622.109915 | `ccc01383189f384c797c86663040062dfa371888` | `0f5509976ed021bd50625ab5e6ca3e610acac1a54f02dbab93b2cb4b1527b04a` |
| ordinary-reading-room-session-native.test.mjs | 2/2 | 4202.679323 | `b3e8343f8e47dd9e622008f042a3dc8c8baba9aa` | `bd11c52a02efbccb5366be17f25feb5fddec0509d058eef9213e3aaf540bf8f8` |
| ordinary-research-local-objects-native.test.mjs | 2/2 | 5000.047282 | `3385c9976778a60b84c384b933c5b4beb0f7dbd0` | `06a926928fe358b964136105c114f61ad0e4fae3ba5fefbcbcfcdcf63e5d9f80` |
| ordinary-observation-keyset-native.test.mjs | 2/2 | 38851.234979 | `8fc7ddafe7914b7b0c517ca02a5d99d750dacbcd` | `f7a1f79305ed3ef5f11080841fe297cb3f50d2a6f6589216472454e97c24642f` |
| ordinary-time-cursor-echo-native.test.mjs | 2/2 | 19977.875373 | `aa80be7e469d736c2d70bc55a151894736459fcf` | `a4b2e56b884a4a9217858fe01694fb0ad5072ea5ca821a4973d01ef9cdf8573a` |
| ordinary-protocol-identity-native.test.mjs | 2/2 | 1234.219744 | `e3a79a4b49ee490a79e227f649def3f8aa69799b` | `e539a7ec9271b27df7f5ec94894638aa53b25ff486c038e37374f59fc02bb5d9` |
| ordinary-kiln-dispatch-native.test.mjs | 4/4 | 8656.329648 | `41085dea9377a9b2a78169b7fe09811fbe510137` | `67a4154708fc3664912aa9a970704fef83d88dc7911ecbcd6e41871e95f9bcaa` |
| ordinary-shared-lot-rule-native.test.mjs | 4/4 | 8833.12233 | `c17f8f5383110bdf72893b4684b3065fc07f33f5` | `5ee6b5c4ffcd347bae41540d48994c60e2fcaf2a482d8eae61bedf4cd9ab0bae` |
| ordinary-service-default-admission-native.test.mjs | 4/4 | 6662.876896 | `f1fd02518b387fe8ae363ca40474f9abda2a949f` | `46cd2c344efc8be3e584927338c27737edea3fb428ce12211ad0f2b1d2ceffc7` |
| ordinary-preflight-local-readonly-native.test.mjs | 3/3 | 1044.244518 | `b1dcf4a82fb0e8ea49fa2954ece81b655ffd8df0` | `0888e72b0dfa2638dca8380426948241229e444726449cb8fe45c933be0d1a95` |
| ordinary-repair-board-realtime-native.test.mjs | 2/2 | 7493.867914 | `16f0da282f054db2a3713108f025794365b6aaa6` | `12e390c07d3b0c29e35b2a8fefec20d2bb7386d2faa76c725893b2b16f78cc66` |
| ordinary-report-utc-boundary-native.test.mjs | 4/4 | 20679.832173 | `82e69254dcc84a66c161d52b2db761ab93709efa` | `4ff52c2523b24a2631022413cf04f91810d020208b0e4ebd4cff9eec5721e5cc` |
| ordinary-decimal-report-precision-native.test.mjs | 2/2 | 7127.875676 | `bbcd823653ac1225c571def588473d2d18285328` | `fcfe99c735d2a79f241ab4ec5ab46f7327bc72617de499633d10939f0fc3d19f` |
| ordinary-generated-decimal-aggregate-native.test.mjs | 4/4 | 5546.008181 | `4310af9d54e9b97a130c502f51966a9559941b66` | `597e35eededaf0caa43b959bbc5f6d06625416c1b1a2e538b83261ff93911786` |
| ordinary-derived-aggregate-pages-native.test.mjs | 4/4 | 6172.304197 | `b5cddb24dd94fd255a30ea3aa9a5ea60de2d812c` | `b62ccfa875e209a905463c6b5dd6537ba94c81ac1c6fb45c1545945e13ad46d7` |
| ordinary-write-sidecar-native.test.mjs | 6/6 | 8097.649542 | `c707bdbb869413c444949657d5b947afe9e897b3` | `def06a3af397e413e91a1b5a7d52541866b838cc14f5246b08bc6e9d2609149f` |
| ordinary-window-sidecar-native.test.mjs | 2/2 | 3977.049102 | `0afd051a3e540a30994baa078c0e04b8101e180e` | `f0b7baaea5912cbf51bb5ad7bae5e5f46a85e177fb7de9b26cb51dca91e31629` |
| ordinary-compose-sidecar-native.test.mjs | 2/2 | 3364.969523 | `f956c1df65afab7888b52effee643f4d23d08fe7` | `e8a90fe4e743663f8f524145377fa7395a18180dacad3d7aea0bcaa427bef20c` |
| ordinary-counter-int8-native.test.mjs | 6/6 | 9259.73215 | `491c0bcd99c6d80079479fc8458a8ad54b5a6cfd` | `eb252152849c3a82e256dc996de5933115bff96c9a2ad281a38055a458a747a6` |
| ordinary-adopted-read-ranges-native.test.mjs | 2/2 | 6420.181696 | `88e51fd4af9fc0ad004cb1e5004e5396baab3d21` | `9f4336d3a34fdaf1f3e2f6871d0375e1f07f9738a9424ff34c36e7d2d66e136b` |
| ordinary-reference-publication-native.test.mjs | 3/3 | 7446.403076 | `dc996b0972f03ca0ce909674c8824e1fa60d4ed8` | `fff9c53929bc91d873dcb95f046d68e7a536fe0679e56498d3a3e9bb8e4426d6` |
| ordinary-direct-loan-checkout-native.test.mjs | 2/2 | 2998.058162 | `b29d56200800d1da9ef68a96e19cca4276625e3d` | `cd0b67a80bd2afab34822b42f618f4c0dc47dd43fc0e397a5ed868ed0033075d` |
| ordinary-direct-loan-bulk-native.test.mjs | 2/2 | 4113.95531 | `1c32673171365a466696dbaedadcf9f29ae880d1` | `c58a06f41a4ab025945238f128c6a8c498b744f3513fc589fe76eb446384a5a9` |
| ordinary-internal-default-composition-native.test.mjs | 2/2 | 5378.123189 | `354668e507c7352b07c2014059770e2f212f3241` | `adc49d74fce9b9078d322976f97a1e23d4db3cf0db59971bdb1516c6c8da226a` |
| ordinary-bounded-text-assignment-native.test.mjs | 4/4 | 44998.251669 | `b0b4f416de88363320e9a8880a6c11e69ac4ea67` | `f64a088083fa43ebf4579e4c0a7352ee0f07ca7a5d03ab6f465d66b71252cf8c` |
| ordinary-json-integer-read-native.test.mjs | 2/2 | 2624.521952 | `cc1e1ec48f13261582da9244793785a1a032b0ac` | `9755cd6d92b837080ee1fac6880885cc75ae1ca235a41e714d0341a2bb4f042d` |
| ordinary-bounded-compose-copy-native.test.mjs | 4/4 | 55115.345159 | `c2f7f9f9e923a59fbfc2edeebdfb59b6d4a502d2` | `f7f867c574c886c0917d33805bfaee67368d341d6628b7b5bd018231e14c255e` |
| ordinary-bounded-compose-authorization-native.test.mjs | 4/4 | 25524.785684 | `e53629caa87a1c6779824330b7e3582de9aa0032` | `71c99626ce079f06221247ce26f9acdd77b1c2795a528ce809ec540630292644` |
| ordinary-managed-domain-composition-native.test.mjs | 2/2 | 13251.850365 | `da8aec66ba2a2fbe061ca8896adf7e940194f500` | `a0ad740b9b6bf4cea9935db821a53a48134e8b513692d7f10eed8ab9afdcc322` |
| ordinary-deferred-calibration-handoff-native.test.mjs | 2/2 | 9839.897776 | `70f15dc242f96a2901fc7f6dd76fb9e9f7d91e25` | `6402673688f492b1a56e5bb93cc067c5ec8de2694a2406221ff7d6847ce4e52b` |
| ordinary-cross-profile-capacity-native.test.mjs | 4/4 | 19699.754336 | `83c543f8532be70882baee64df02799a7b96eff0` | `a7b59ab71ba68a375380a007eae313d2bd39bab939016b79339d779f3e169e8f` |
| ordinary-exact-numeric-workflow-native.test.mjs | 4/4 | 25577.124155 | `1a30969e83d61c9face72ced2229961ae4bcfe50` | `e1e829290420c2c41b264ff539044d8459fcff32869b913252e9d9ddbdd0fdbc` |
| ordinary-pg-decimal-adoption-domain-native.test.mjs | 2/2 | 12877.951667 | `7f65ca032e364c7358c2553f9297dcbe8a6e617d` | `abc3a397b7efaa53c479c55341b044558831e0b8b0f07c283c57881458c1c911` |
| ordinary-read-only-json-adoption-native.test.mjs | 4/4 | 26578.200758 | `b14232ebae1bda5155ffa1525382c7683e0c274c` | `f701b8d5d20a85a06e33c151053d78f60f8363d27c8a90af2719d142d4a5494d` |
| ordinary-cross-profile-analytics-native.test.mjs | 4/4 | 30196.743382 | `b549e62ed778f7baa91768ef80873f9cc3847bf3` | `9912b4381b09776bd4bbeecd803b29ee808fc8a9d176eff596942a36a4beeb8b` |
| ordinary-direct-loan-filter-target-native.test.mjs | 2/2 | 9108.448285 | `ef03a102e8eb418a5a9ce74b442aa714e8ccba27` | `176306201a9fdace1befe6149517dd09f25398ca978e1e956221e376948278e7` |
| ordinary-direct-loan-concurrent-native.test.mjs | 2/2 | 7203.833689 | `c218de7e1bc295fee5515fab419e0a7397c582d3` | `a84a5389a8486cfccb383288c50365e85d9a537b0cd4e1a1b9d9147834f6a9f0` |
| ordinary-nullable-where-native.test.mjs | 2/2 | 5262.131739 | `e8fb3d32b2c654908db6612bea950fa6665a3c30` | `cafc66a6fcdee6e8c5c9d4cf43091c7598e4bc7445e18736abe247f6accb21e3` |
| ordinary-audit-operator-native.test.mjs | 2/2 | 7978.738314 | `f643266a4dd1af996fd8224853e5fe83b22810d8` | `161acfa0d89a76679821bf3fb98c81a22f8f5c77875d5ed0ac96c18e149a74a0` |
| ordinary-predicate-reuse-native.test.mjs | 4/4 | 14064.791454 | `88454363dd9ca4b8c77a118503c9154c1db87296` | `52fa61aa0c1f1d9183374b08a4ddcd09186ac6e4207a72924c6bfa3258c74acc` |
| ordinary-upsert-effect-boundary-native.test.mjs | 3/3 | 7905.589839 | `6ac9c8d4a4192cdc095384fe0cb05494badd106f` | `67e6e3aca3253fa379feae3b3f9067e16693d4f66dd3adf80009c03a754136a6` |
| ordinary-natural-key-concurrency-native.test.mjs | 2/2 | 7277.808131 | `f758ff17e926f623b5ff3e14dfbc13412c20d231` | `68f44017571339988a2bee90cd5bdbb927e5de25f26b40d815570b7fa41439fe` |
| ordinary-reading-catalogue-native.test.mjs | 2/2 | 5775.186871 | `1dbc22036a6195a29deaa7f3099ebd9403496b14` | `fd20fe5942ea64fab551362c8538f264df48431b4f5b16ec7c01a7e70c05472d` |
| ordinary-gallery-pdf-native.test.mjs | 2/2 | 5507.167137 | `95e2edbdca61fabcd3b955031772312b6c3a2531` | `e4513b695b5c88a719d6674ad8a7d7ee8e12884a78ef0c68179a4297567307e1` |
| ordinary-archive-cabinet-pages-native.test.mjs | 2/2 | 9943.551273 | `8fac4256099e457ead4bb99f7d7a8ddea6d5c38e` | `9debaa8b5f26e8762c88b9f70853ffd5cd615033fcc21dd422debf60a768ee80` |
| ordinary-depth4-affiliation-native.test.mjs | 4/4 | 15108.121587 | `f8d6f3f251594228463cbbd17c1ec393f2c68176` | `6540047c7f27dbf0ee8fbf5d5e407e82fbd6212b42af92c83f29186bd4b929bb` |
| ordinary-boolean-tree-keyset-native.test.mjs | 4/4 | 7530.543882 | `2ab32aa9804d0f7ab1b899042c7405e07325efe6` | `6863c6fc528f948ef1b29f5c9b2628c00288eca2ca96e6d22dac45319381f6e6` |
| ordinary-expedition-catalogue-native.test.mjs | 2/2 | 15716.554595 | `77e6a529ebd054c639c1060340bfbb43a02e3551` | `6195115df16505f7c5da0c5312231b610649ceae3238f3df7c96d8ebc56faf75` |
| ordinary-commissioned-series-projection-native.test.mjs | 2/2 | 37628.043564 | `1d02fc7d52fd1aede7e3a7ad6b00c7397283db7f` | `f1154292e511cca3a52278e5f900efa166f7020a052ed37bd629dbabb090bf4e` |
| ordinary-http-admission-native.test.mjs | 2/2 | 11614.413969 | `107d378acd4113209faa879738ffbd5f10a0ea2c` | `1d73a001f419a7631d3ed59fdbd41e385231f50751eb7f8856b35d9997ebc37a` |

No formal release or compatibility decision follows from these scoped native results.
