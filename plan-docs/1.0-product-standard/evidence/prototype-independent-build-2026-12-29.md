# Formal product build independent of excluded prototype — actual scoped receipt (2026-12-29)

Base stage `b6fa7b298d80915348ad62813cdc31ebd1da36a5` (tree `694dc9a62ad5522500e3cbca33b926f18761e11f`); tested source candidate `9327638af54e6ab475ca85047c64f97926ef4889` (tree `5fd089c9426a3ba7b66176db013166f20af9af44`).

The prior product crate sources directly embedded excluded prototype assets. Definition's generated syntax card used the prototype example, current Read and Migrate catalog paths embedded prototype SQL, and legacy adoption's v1 digest path depended on that same mutable experiment file. The formal Definition crate now owns its exact authoring example (same Git blob `8d2cb26e1d5b66b51a3fb2baacd15b702853f114`). Read owns the current catalog SQL and Migrate reuses its internal constant. Legacy adoption retains a separately frozen v1 catalog asset and a hash test, so future current catalog changes cannot silently change historical adoption digest semantics. The existing prototype directory and its contents are untouched. Both catalog assets are exact old Git blob `c7e7f51d6c019cf85f76ff0d69b5c0be1d810ac3`, SHA-256 `f4192c98a08550506b50e2e5cd1ff3b4d3b7feba4d10c0da0a921e25ee7480a4`. SQL, example bytes, public DSL/wire and diagnosis behavior remain unchanged.

Product source include audit: 290 active Rust source files across 22 crates were inspected (125 in prior exact linked closure, 165 additional formal-crate source files). The product-source prototype/spike include findings were Definition, Read and Migrate; all identified paths are removed in the candidate. This is a source include audit, not a universal guarantee about integration-test fixtures, scripts, build tools, or full workspace execution.

## Actual prototype-free build
Root materialized the adjacent 176-path exact Git blob manifest (`prototype-independent-linked-source-manifest-2026-12-29.json`) using Rust 1.98.1 and offline Cargo. There was no prototype directory in the harness. An initial harness-only workspace wildcard failed because the fixture-only transport directory lacked a Cargo manifest; an explicit list of the 11 formal crate members resolved this without changing product package manifests/source. The selected lock closure was reduced from 504 to 436 packages with no new package/version/source. Scope: default features only, pure/linked selected tests, no actual DB or provider calls.

| Actual run | Outcome | Raw SHA-256 |
| --- | --- | --- |
| Definition syntax card golden test | PASS 1/1, generated markdown exactly matches existing checked-in golden | 23907d34fe35090985b21af5250df230fd383e893b9c93563ffc6eeb4973ba36 |
| Definition worked-example test | PASS 1/1, both example definitions accepted | cf77db3213cd5dc16840e19e73dc5e0acead761e44472a285f1060a917c70778 |
| Read scalar-domain unit test filter | PASS 2/2 | 5beaad753ae25b2b07403b60df5b20598817653139b2884e82a568fd11213 |
| Migrate frozen legacy catalog v1 unit test | PASS 1/1 | faeee30c22ba1d17c8d56fb0194466b4ffa58e630b017099d4b5d95edca4fc41 |
| Migrate default-feature library check | PASS | e0770c08fac02f403a09028a99bd305cf83166bc78d69a044a468b173eac0ee4 |
| Original syntax-card source in same no-prototype harness | FAIL as expected, compile error on `../../../prototype/example/app.aip`, exit 101; candidate restored | 7f72b7d9ca1e26409175cbc4d03a8415e29637269a3ba51a8fa14b0c33cf20fa |

Actual original/current/frozen SQL SHA-256 equality confirms no query text change. Unchanged authoring example Git blob and generated markdown byte-equivalence support preserved card behavior; example semantic acceptance also ran. No independent full old/new facts-digest differential is claimed. Raw archive Library `libfile_a00fe5ee9a7c8191bffc1140960315dc`, zip SHA-256 `1c5a6ee4578933a2b2ef1de4ff07395df494f19ad9c88dcb37026eb3929009e4`.

This is a real product build-boundary improvement but not full ARCH-02/05 closure. Full workspace, integration tests that retain historical fixtures, native PostgreSQL migration/adoption, MySQL, HTTP, provider behavior, pinned release toolchain, hosted verification and RC remain outside this executed scope / NOT_RUN. Historical main separate Spike layout is deferred, not claimed equivalent or validated. No checklist completion, release status/gates or prototype artifact deletion.
