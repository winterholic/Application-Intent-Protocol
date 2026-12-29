# SDK-04 explicit compatibility catalog exact name-set parity

Exact old-main base 5e70dfb890cff7626091bdac5e3bae59018b134c tree c4ff2d2814a4eac35bf29713e62e4e85d1fc4bef. Existing explicit compatibility client contract says server catalog must equal all approved lists. The prior two SDK implementations disagreed on malformed/duplicate arrays: TS membership+length omitted uniqueness, Python converted raw reply entries to frozenset before verifying shape. This correction is exclusively existing client-side catalog validation: require exact count, string membership and uniqueness while allowing order changes and empty declared categories; malformed entries return existing WIRE.CONTRACT_MISMATCH with header correlation. No server/auth/operator approval, route, request, fingerprint, current typed receipt or raw API changes. No new public compatibility policy.

Actual controlled local HTTP fixture in both exact source layouts: 17 cases ×2 wire descriptors ×2 actual SDKs = 68 client calls. Candidate 8 nominal valid reordered/empty-approved, 60 malformed/inexact rejected, exactly 76 HTTP requests (8 valid read follow-up only), same existing contract/JWT header and response request ID; no live AIP service claims. Prior baseline reproduces 18 response differences and 12 extra data follow-ups in each. Candidate actual TS compatibility tests 6/6 including new local matrix; prior Python v1 7/7; installed pinned TypeScript7.0.2 strict product/sdk/index.ts 0 diagnostics; bash -n tools/verify.sh passes. New test explicitly additive in mandatory verify script; no workflow ran in this agent. Actual native coexistence, Worker, real DB and full RC NOT_RUN. Python source-local other tests independently rerun after this receipt if available.

Commands: nice -n 15 node --test product/tests/sdk-compatibility-catalog.test.mjs product/tests/sdk-compatibility-reads.test.ts; PYTHONDONTWRITEBYTECODE=1 nice -n 15 python3 -m unittest -v product/tests/python_sdk_compatibility_reads_test.py; pinned tsc --noEmit --strict --module esnext --moduleResolution bundler --allowImportingTsExtensions --target es2022 product/sdk/index.ts. Baseline direct new test failed in both exact original source trees.

Exact scoped baseline manifest:
- product/sdk/compatibility.ts: d05dcb54ac7f24ab0ee7bc2d93791ccd976c8b43
- product/sdk/index.ts: d838296d08392801ed7351cf26430db4d477bfdf
- product/sdk/version.ts: 68e04a486b30b34c7dbd2abe925ee77a715e6eff
- spikes/spike-v5-sdk/sdk/aip.ts: d70d1f98bbacb471a3876b4f28913c639b85b94a
- spikes/spike-v5-sdk/sdk/cache.ts: 235d9ee37ee57fae2835fe0c40cfa34e022f122c
- spikes/spike-v5-sdk/sdk/contract.ts: c469e0ca0913889e7442d2e568c91dc441661884
- spikes/spike-v5-sdk/sdk/generic.ts: b51c8cd954d39412cda083273a4bcde23f652d77
- spikes/spike-v6-transport/client/declarations.ts: 6c719337d8725a2f97ded66d02229da80fc0d171
- spikes/spike-v6-transport/client/infrastructure.ts: cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910
- spikes/spike-v6-transport/client/jobs.ts: 4f7e83964563dbbd688ed75bc0235153679e6a18
- spikes/spike-v6-transport/client/json-validation.ts: 6e93bb35f6530756fe202bbe5abd6b6e86804d93
- spikes/spike-v6-transport/client/privacy.ts: 96c55caa1c7193fec9652345b504f9693f23b8d4
- spikes/spike-v6-transport/client/query-websocket.ts: 624a443203d4eee09606ccabb45af0ab6c1617a8
- spikes/spike-v6-transport/client/rag.ts: 5661a9cfc333fd19ece91cabac08553665423093
- spikes/spike-v6-transport/client/request-id.ts: 10cfc2686552feb7593eade3a9ff54822d8e2ff6
- spikes/spike-v6-transport/client/transport.ts: b46d82c86a3c9ff006b99f251b9b30013db9f79d
- spikes/spike-v6-transport/client/typed.ts: 3f7d79721154ffdbba673b1068bb28d3607ce8a2
- spikes/spike-v6-transport/client/websocket.ts: 319f3cb9e23d996af2ac42a8e61509ab76824d81
- product/python/aip_sdk/__init__.py: 1ca2791f8f022d3840bc75d6e1a34e14a818d061
- product/python/aip_sdk/_event_ws.py: 359656b5e815141d81b936ba1d2cb141cedb9483
- product/python/aip_sdk/_infrastructure.py: c02ade3228373482ee3c7682cd4a3b15bbe9345c
- product/python/aip_sdk/_operation_stream.py: 1dc76c6c1b93cfb9b282f6ec10adb3c506928abb
- product/python/aip_sdk/_read_sse.py: 29bf6fad84ca9145b5e4d2ca0444985d31a8bdb2
- product/python/aip_sdk/_read_ws.py: b36227ef14a22417fef31cc505baaf014be78931
- product/python/aip_sdk/py.typed: 1242d43277017748bbbf3d0a104ec4cf78245822
- product/tests/python_sdk_compatibility_reads_test.py: 0b23e07ccfbbf19fd671960f99cbac35d639b58d
- product/tests/sdk-compatibility-reads.test.ts: 0da7edf209816062020147678055d8ee09744040
- product/tests/python_sdk_test.py: b1f0b7517e63ad589508add6fc6da3454962fe2a
- tools/verify.sh: b684762dc20259392c85e82106fd5230bf80cb10

Post-proof actual Python regression: 154/154 each independent layout, using exact current product/tests/python_sdk_test.py and five source-local classes PythonSdkTest, RequestIdTest, TransportBoundaryTest, RetryMetadataTest, ExtensionAndTokenTest. CLI-generated/package classes remain outside scope. No live coexistence or Worker proof claimed.
