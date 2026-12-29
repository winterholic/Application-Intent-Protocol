# Main-specific shared operation stream business refusal parity

Exact main base `20cccbdc240d3102a4216c5fdea9c81b52edcaa7` tree `43feb2fc2e8a329b06d17dcfb619bb79548b7dbb`; test-only candidate `f59d1124b6fbf1356481cc775a71da5e891768d8` tree `e08eacaed00dae2e90df9ae0414f38b8cc14554d`. Actual independent main source closure 26/26 Git hashes verified (16 existing TS modules under old paths, 7 Python modules, 3 prior shared test files); all already matched previous main package after PR76. Three test blobs byte-identical to stage and verified locally. No SDK runtime, server, public wire, authorization, release approval/gate or checklist change.

Actual `node --test --test-reporter=spec product/tests/sdk-parity-wire.test.mjs` 38/38 PASS (Node24.24, Python3.12 ~892ms). Shared real localhost HTTP fixture, four business/ordinary terminal scenarios each in TS and Python (alternating sync and async); exact wire comparison, expected partial chunks, no final result, validated business code and user-facing text; invalid business message/code, retry and body requestId rejected or ignored as defined, valid header identity retained. TypeScript result promise rejects same code; Python unfinished result accessor remains unchanged. No new failure confirmed, no further unchanged suite rerun. Native current Rust DB/worker, provider, generated consumer, full RC and SDK-DONE not claimed.

Exact changed test blobs:
- `product/tests/sdk-parity-wire.test.mjs` `401abf5346efb23afefd64abc4739e7ed854c2c1`
- `product/tests/sdk_parity_driver.py` `8c95dcc2b2f72694041ec2b6620c6cab615a1225`
- `product/tests/fixtures/sdk-parity-routes.json` `c8506e48dd382b2c3c91b9f6ffd32713f85768d6`
