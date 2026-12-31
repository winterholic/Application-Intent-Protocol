# Broad ordinary native data integration receipt (2026-12-31)
Scoped DATA-01/02/03/04/06/07 regression for current ordinary backend data/read/report/default/compose paths; no full release or checklist completion claim.
 
## Exact executed source and runtime
Actual immutable linked product source checkpoint 5ee84a77cd2edc71a92deae4a10be87ac8404e93 tree 5a103d65c5a54d75e017238a49bf6488f5ac05a9 (main integration 2efe721ed5f8885ced5754a2f4238a3bee88fcb9), actual CLI SHA256 1d60e14f6d2cc33dc177676b859c35269fafb0294e85366eef19593c45d6386c. Pinned Rust1.101 root locked/offline link previously recorded, no repeated build. Official PostgreSQL17.12, Node24.24.0, Python3.12.16, disposable TCP-only loopback DB, no production data, serial test concurrency=1. Source checkout ca2f641d1482e297f042f442d30f213ebf2fe9b4 plus exactly integrated managed test blob da8aec66ba2a2fbe061ca8896adf7e940194f500; Git comparison and actual file hashes against c9ef6b4c471d9894238a8dfa3e492950649785ca showed only selected calibration-reference changed. Same runtime product code at source pin: changes are test/document/selector only.

- Actual first 29-file serial command `node --test --test-concurrency=1 <29 files below>`: **73/73 PASS**, 0 fail/cancel/skip, duration 289.379s, physical fixture namespace residue **0**, no residual namespace names, cluster stopped cleanly. Includes 2 pre-update ordinary calibration tests and 2 preexisting benign configured OAuth link-to-catalog regressions (reported separately rather than as DATA-specific acceptance); no new authentication implementation or offensive testing. Other tests cover adopted/managed physical domain validation, SQL-oracle pages/nullable keyset, aggregate/decimal/time/DST/report groups, direct numeric/atomic/bulk/concurrent checkout, ordinary ledger-style retention/reconciliation, actual generated TS/Python clients, persisted rows, rollback and cleanup. Actual native log SHA256 1b5aea9d6bd8050f99f6d484c98b5195a1e0bf036f3b2cc14ce07228e41055ab. Source list SHA256 8afdeb33767b638db46ad0eabc568ff70c2b5ad7730fc7815abbdacf29f3e76a. Residue count log SHA256 9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa; empty namespace-name log SHA256 e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855.
- Exact updated calibration-reference test on latest checkout c9ef6b4c471d9894238a8dfa3e492950649785ca tree 4362d6c00c34ba12c0834d94fc8a4b76213f5ef3, blob 19f9ac8e93f73388fa8e9a7fd976e5f743ff9be5, updated independent designation fixture, same actual CLI in a separate fresh DB: **2/2 PASS** 0 fail/skip 16.478s. Actual designations=3, allocatorNext=183, rollback/SQL oracle/restart all true both wires. SQL owned schema residue **0**, stopped. Calibration rerun log SHA256 db6eff0fe9814114b70e12020b8af4b3b163011b0b3d04412c22e20380427ed7; residue log same SHA above. Replace (do not double-count) the two earlier calibration observations: **73 current-source-equivalent cases** (71 non-OAuth + 2 ordinary existing OAuth companion regression cases), 75 total actual executions including superseded calibration. 
- No failure or residue observed in this selected scope. No claim for unselected tests, full hosted CI/RC, MySQL startup/native default parity, external provider/Worker/long soak, native platform release assets, optional later generator sidecar, owner-blocked public grammar/default authority, or user release approval. Root release state remains blocked.

## Exact 29 executed test file Git blobs
```
7a109e0b2a2cc224d89d6eb14e0a9b171da771c4 product/tests/ordinary-adopted-default-native.test.mjs
88e51fd4af9fc0ad004cb1e5004e5396baab3d21 product/tests/ordinary-adopted-read-ranges-native.test.mjs
8fac4256099e457ead4bb99f7d7a8ddea6d5c38e product/tests/ordinary-archive-cabinet-pages-native.test.mjs
ccc01383189f384c797c86663040062dfa371888 product/tests/ordinary-archive-intake-native.test.mjs
b2ba07963cc8d4a7d0197305de6dd94e806c70dc product/tests/ordinary-bounded-compose-copy-native.test.mjs
91d74b9950ee6ddc24351424d3a1507e04f881ba product/tests/ordinary-bounded-text-assignment-native.test.mjs
aa9742a56e6668fba8e59cc451548fd397aa1c48 product/tests/ordinary-catalog-link-native.test.mjs
491c0bcd99c6d80079479fc8458a8ad54b5a6cfd product/tests/ordinary-counter-int8-native.test.mjs
bbcd823653ac1225c571def588473d2d18285328 product/tests/ordinary-decimal-report-precision-native.test.mjs
1c32673171365a466696dbaedadcf9f29ae880d1 product/tests/ordinary-direct-loan-bulk-native.test.mjs
b29d56200800d1da9ef68a96e19cca4276625e3d product/tests/ordinary-direct-loan-checkout-native.test.mjs
c218de7e1bc295fee5515fab419e0a7397c582d3 product/tests/ordinary-direct-loan-concurrent-native.test.mjs
ef03a102e8eb418a5a9ce74b442aa714e8ccba27 product/tests/ordinary-direct-loan-filter-target-native.test.mjs
0738182ddfd0f83594f098768566873b0ad36efe product/tests/ordinary-generated-decimal-aggregate-native.test.mjs
354668e507c7352b07c2014059770e2f212f3241 product/tests/ordinary-internal-default-composition-native.test.mjs
da8aec66ba2a2fbe061ca8896adf7e940194f500 product/tests/ordinary-managed-domain-composition-native.test.mjs
e8fb3d32b2c654908db6612bea950fa6665a3c30 product/tests/ordinary-nullable-where-native.test.mjs
8fc7ddafe7914b7b0c517ca02a5d99d750dacbcd product/tests/ordinary-observation-keyset-native.test.mjs
1dbc22036a6195a29deaa7f3099ebd9403496b14 product/tests/ordinary-reading-catalogue-native.test.mjs
82e69254dcc84a66c161d52b2db761ab93709efa product/tests/ordinary-report-utc-boundary-native.test.mjs
77e6a529ebd054c639c1060340bfbb43a02e3551 product/tests/ordinary-expedition-catalogue-native.test.mjs
05f7e5db54b86d9732fb8232297b32ce2c61d2dc product/tests/ordinary-reference-registry-search-native.test.mjs
09629746f4747f6acbdb9c8785127a2c56f302ce product/tests/ordinary-depot-reconciliation-native.test.mjs
41085dea9377a9b2a78169b7fe09811fbe510137 product/tests/ordinary-kiln-dispatch-native.test.mjs
f77d3e316cbe221a2ee332e2cfa719ccefa7c064 product/tests/ordinary-metrology-registry-native.test.mjs
186e20836a889396b88c9e8dcae4dd3f7c1b5c93 product/tests/ordinary-instrument-retention-native.test.mjs
f5108e60c7ae22fa86c9b2e65a72b2b04666950e product/tests/ordinary-calibration-reference-native.test.mjs
d0e6bd6fdf0465354f790a0eebd4b074cb1cc9cf product/tests/ordinary-conservation-disposal-native.test.mjs
2e08e33e38d5bb697c68cbe655acf62e1b84f2a7 product/tests/ordinary-maintenance-acknowledgments-native.test.mjs
```
Only calibration-reference above used older test source, independently superseded by exact latest rerun noted above. The other 28 test source blobs equal current main at the stated source comparison. No product code or workflow changed by this receipt.
