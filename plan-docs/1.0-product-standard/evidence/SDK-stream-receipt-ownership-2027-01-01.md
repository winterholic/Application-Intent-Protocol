# SDK receipt ownership and public comparator verification — 2027-01-01

Product implementation: `91d6f3cd4505ea75db75001bf97416e2b7f51849`. Public comparator implementation: `f9c6260b685877799493caebf58f3ef81465c0e5`.

## Executed checks

- Node 22.16.0, Python 3.13.5, TypeScript 5.8.3. Local isolated source subsets; not a complete checkout. Git blob identities were compared with main.
- Formal cache regression: actual Node test, 1/1. Local supplemental privacy receipt tests (coherent and inconsistent receipt, independent deep ownership): 2/2. Source blobs: cache `7f5897c4a6d653c6f05ab5b8817369b2357ac797`, JSON validation `028d3fc5b8f0e77cecfe841c6f92ba872fe7c9e7`, privacy `d5d7d2432692fc35b464badcc4bd657df526bf3f`, request ID `6e75d10cb10e4b59a5339d24f7397dd8963f3608`. Strict no-emit check of the cache source passed on local TypeScript 5.8.3; not the pinned product compiler check.
- Python isolated preflight/accessor checks: 4/4, using actual operation stream source blob `7bf9eceffcda901ae7753d670b303380bfccc762` with stub dependencies. Contract and ID-wire drift, descriptor/result ownership, async result ownership, closed/unfinished access. Not live SSE or full Python SDK verification.
- Public comparator pure checks: 312/312 over four committed example traces with an injected deterministic digest; separate actual Node crypto run: 78/78 over synthetic six-phase/mode input, using exact source blobs `154ef79cd261fe3ef77df126ea9e9e93c6e7894d`, `95d2b326806448236204ca0486ce61901c6f2471`, `3add4f56e49542cfaab12cf91d77a12a02aa901f`. These are comparator checks, not independent application performance or acceptance measurements.

## Integrated regression selectors

The portable and full manual gates share the new stream/cache/privacy regression selectors and public comparator/draft test selectors. Fast head verification also registers stream/cache receipt and benchmark draft checks.

## Outstanding and limitations

Complete checkout not available from this runtime (GitHub DNS unavailable); Cargo absent; no actual Rust build, database integration, installed-SDK, full SDK transport, committed Python loopback, complete portable gate or hidden reviewer acceptance run. The product's pinned TypeScript toolchain remains required. No release or CI execution is claimed.

Public reference source: 8 domains. S04 and S06 retain public requirements/examples/comparators and independent reviewer custody; all ten have public comparison paths. No independent reviewer acceptance, UX-level promotion, actual benchmark score or release gate change. No public protocol/DSL expansion.
