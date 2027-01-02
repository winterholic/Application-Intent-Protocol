# CLEAN/ARCH — closed historical Mongo compatibility boundary (stage 1, source candidate)

Current source base: `2a55425a8ae01fa5ed9d3a288f5e22c07ceed5f9` / tree `616ed96c9f684618ec241ffc665c8e7f326d7f3f`. This is an existing-compatibility architecture extraction, not a new Mongo declaration surface, new public configuration or removal of the historical capability.

## Why this is production code, not a naming issue

A tracked full-tree content search (independent actual combined source `de84ba04`, current base plus J1/D8; those deltas do not change these worker files) found historic names primarily in tests, comments and six retained CLI target registrations. The direct source census of 405 formal Rust/TS/Python/tool files and the additional tracked lookup for actual collection/virtual-field names show a much larger executable coupling in Worker Mongo: default three physical collections and their global read field allowlist; a special actor-bound history collection; five virtual collections with app-shaped reducers, cursor, stored-field, rounding, host metric and receipt behavior; three exact write schemas and indexes. This was previously embedded in the general driver and its read-vs-write classifier. The already isolated Socket.IO binding is a separate linked compatibility boundary; it is not removed here.

## Boundary

- `capability/legacy_mongo.rs` owns the existing closed profile: read names/fields, actor field selection, write fields, ordered index descriptors and virtual dispatch including all original reducer algorithms. No caller can supply new mappings.
- The actual existing `MongoDriverCapability` remains the same public constructor, same provider readiness, bounds and timeout, same grant checks, read commands, filter/projection/sort, result validation, BSON write/compensation/unknown-receipt and saga behavior. Memory capability retains the same caller-provided test allowlist semantics, including the historical actor restriction. Actor binding uses a common private descriptor-driven check with the exact old validation order/messages. Index descriptors preserve key order, direction and unique option.
- All original public exports and exact configured compatibility names remain. `is_external_read` now asks the same profile virtual classifier used by dispatch so the knowledge is not duplicated at the generic Worker journal boundary. Virtual reads still occur strictly after the same exact grant admission. Unknown virtual resources fall through to original closed collection checks; no default or authority change.
- Existing producer/consumer tests, provider/worker required selectors, historical app fixtures and actual service config checks are retained. No public Mongo extension mapping, hosted provider or Worker Auto support claim. The legacy profile is still linked; stage 2 needs explicit compatibility retirement decision and independently verified equivalent generic product conditions. This does not complete CLEAN-02/CLEAN-03/ARCH.

## Required actual proof (NOT_RUN)

1. Existing Worker capability/write/host and external journal test suites, retaining exact test names/conditions, plus neutral private-field owner binding test (numeric/UUID, guest, wrong owner, no descriptor/no implicit binding) and exact closed profile/index classifier test.
2. Existing live Mongo/Redis opt-in historical tests with owned local services only if supported; no provider connection or Worker isolation fallback. Preserve previous required complete gates and mark unavailable environment separately.
3. Exact compare prior and after public/generated outputs, service config positive/negative, no new accepted collection or virtual keys. New formal path requires next reviewed official source manifest/profile; do not silently broaden the formal stage inventory.

No local test/compile was executed during this source construction.
