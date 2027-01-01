# SDK — member-order independent ordinary read cache identity (2027-01-01)

Scoped SDK-02/CACHE-01/CACHE-03 existing client-side read cache semantics and actual dependency invalidation. No new external API, server/distributed cache, request rewriting, or release/contract change.

## Actual baseline and correction

Exact current owner main `193cd862a1949ff5e244a0ebc32dedc81f4a0f87`, tree `9badb1733c3219320e2badc698f592f0d64bee2d`. Installed current TypeScript SDK tar SHA256 `dd4e07e913654184968c0a78ccd34b00d4cce526cfd6a96b67ad6513278af6a5` (unchanged SDK runtime source from previous reviewed main). Equivalent ordinary read query with reordered root and nested filter-object members produced two HTTP reads (first uncached, second uncached, third cached). The same reproduced on actual managed PostgreSQL17.12: two raw direct HTTP query forms returned identical rows and dependency tags on both ID wires, then previous installed client failed the reordered cache-hit assertion before any mutation. No server semantics inferred from the synthetic fixture alone.

The cache identity normalizes only the already serialized JSON representation, after the existing JSON.stringify behavior. Object member order is immaterial; arrays retain order, scalar types/nulls remain distinct, normal omission, undefined and toJSON behavior is preserved for direct cache users. The actual admitted request body is unchanged, as are actor/session identity, resource invalidation, TTL, unresolved write fence, storage bounds and returned tree ownership. In-flight observations of equivalent keys now share the existing arrival-order fence, preventing a slow earlier read from becoming a separately cached stale value. No new retry or hidden global cache.

Exact initial source/test checkpoint `64f3efa122d40d3218f0b2a66258dc621bc0329b`, tree `01e8e37acf8d9ae42056ca8ece57c8edf4b46c3a`. Only cache engine, existing portable cache ownership tests, and existing native cache dependency fixture changed. Final test-only augmentation (no product or native fixture source changes) explicitly checks cross-order actor epoch and unknown mutation fencing plus ordinary malformed-read response non-caching. Required selectors already exist and are unchanged. Actual strict TypeScript7.0.2 package build and offline isolated install candidate tar SHA256 `5548fa6b1aab2e629c3e11529c86ed2211f2f9cc59933d8cd7298974c2e42c6e`; all 34 compiled module paths matched, only `engine/cache.js` changed, all declarations and other compiled JS unchanged.

## Actual verification

- Initial source portable cache suite **5/5 PASS**. Initial previous installed baseline **1 PASS /4 FAIL**; corrected installed **5/5 PASS**. Final augmented source/installed **7/7 PASS** each; final previous installed baseline **1 PASS /6 FAIL**, zero skip. Both wire modes, raw and typed facades, canonical hit, distinctly ordered arrays/scalar values, exact transmitted order, undefined/toJSON, same caller result ownership, cross-order write invalidation and TTL, concurrent old/new arrival. Retained existing installed cache suite **13/13 PASS**, including resource epochs, cache capacity, session scope and pending writes; initial copied test omitted its existing fixture JSON, exact owner fixture restored without code modification before actual passed run.
- Existing ordinary native dependency fixture extended, not duplicated: exact linked CLI `f53e1c2fc0fefe4f1333fd83abd73886788bec4b`, tree `8b3a478eaea14c1eb6f1cb4a4d9fc12222e9cc70`, SHA256 `dd7ddb2efa00e9055409bc977b0415c45d934ff61148ad19e878f23d125a4597`; no engine/crates/Cargo diff through exact owner base. Disposable PostgreSQL17.12 UTF8 TCP-only. Actual previous installed TS baseline **0/2** both wire modes FAIL, specifically cache-hit false at reordered query after real raw equivalence.
- Corrected installed TS + actual installed Python3.12.16 **2/2 PASS** and Python3.9.25 **2/2 PASS**, both wires, generated neutral bindings, zero skips/fail. Exact normal generated fingerprint decimal `b5a77495fa6f7d6a969238968613e249c4136d88d056f60c5c8120a246676c51`, safe `96232ba3a32bcf6eaa0f00b484e025d89ae6b32383c33678faeee910115edcb0` (same unchanged linked runtime). Native raw direct query confirms equivalent rows/deps; typed cache hit across reordered root/sort member order; actual Section.rename writes Section tag and invalidates shared cache; subsequent reordered read and original hit return new projection; TTL expiration rereads. Server cache-control private,no-store, TTL1000ms, exact client HTTP read count3, persisted SQL rows `[[1,"fold",1,"printed paper"],[2,"print",1,"printed paper"],[3,"tile",2,"stone"]]`. Python generated read returns same rows for both orders. Zero test schema residue, local DB stopped.
- No Cargo recompile, new SDK ABI, generated fingerprints or hosted RC. Previously observed mandatory pyright four failures remain explicit, not rerun for a TypeScript-only cache implementation. No acceptance upgrade; RELEASE_BLOCKED.

| Actual receipt | SHA256 |
|---|---|
| baseline.log | b452bf77e1575c36ab2f8de8e11444eb9688603db7dcdec5f2bd91d63140fb6f |
| source-tests.log | d6ffc2e47bb886157060a9c3d974e4dee2dc934013796579de36202e92a66b41 |
| permanent-baseline.log | c12bdcaae599d0376237e208463eee22d38348d52671b1b82fb34f4a3e4e809b |
| installed-final.log | fc04ab17d301238ad73d622cd6e7aaeb6bababf855af9d0b62f8b9c38de87b07 |
| source-tests-final.log | e1de5b0bf4c52c5df1eeb42a05fd733867a3a0f8d69da254235f88ef0cc2e582 |
| permanent-baseline-final.log | 141fbad33afa8e5a2029ef1cf90e11712eedabf068b52c372a15249af096139d |
| installed-final-complete.log | f0ca4f6668513c98455ff6b70334a6104799aa69867ac83eaa39e6f5cfd73ebc |
| initial-retained-missing-fixture.log | 9c2545a5aa3f9584a6582b2967a748fbafd911486ac180249a80cd250504aa29 |
| retained-cache.log | 83b4ca44e32fc4f2c11cb8ce7e5dd3556d50e3317c2f4e0d7f10cbfe70ce7d2b |
| build-sdk.log | b0a01cb6a01f665715b4b5842a807ff4555c607ee7179f126b819c469eb869ae |
| compiled-differential.log | e89d1049c2f1b51ed81e14c0b5787d86382d05e07bfa50f9a95d09d11f1f96ba |
| native-baseline.log | 4f59791d44e59b9af1dddb737ee0dc569eb33b0ad797fb6ff332f0e83ca9ca88 |
| native-312.log | 341611cf8a7e91d842087294ddfd436d1109e1949292a29895e27dfc1ced1c31 |
| native-39.log | 2f64119edae575855c53e21b2c52219ca871c102da1f3cfad90dccab7e10e08b |
| pg-version.log | 3e364bcd5be9a708e060ce260e02c6222fa2fe75c25260420e85f0fc9d3f86d4 |
| pg-residue.log | 9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa |

Raw receipts and candidate installed package retained privately for independent replay. No broader server or distributed cache claims.
