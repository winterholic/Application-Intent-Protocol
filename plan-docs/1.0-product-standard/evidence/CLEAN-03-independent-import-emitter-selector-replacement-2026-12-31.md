# CLEAN-03: independent import-emitter selector replacement (2026-12-31)

Scope: fixture-only ordinary installation/import planning and physical allocator/order evidence. The product still has no generic import API. This replaces only the required pure legacy emitter selector; legacy source, manifest and all distinct native/ORM/UI selectors remain. No product, public contract or gate policy change. Base 9897994bb5e1fb1481f5cffd78069f2588e57c92; CLI actual source 084632566fa93b3b4e2a0b206fe910d1d70bf926 (runtime tree 8bcf78db; later changes at base are fixture/workflow/docs), immutable CLI SHA256 663f7f91b5c100a02da806e8a0e453c7b8b8463d1886d54900dd3d95d4e62c57. PostgreSQL 17.12, disposable UTF-8 database, Node portable tests, Python standard library.

## Assertion crosswalk
- Preview binds explicit destination, identity/facts/structure, no activation, no input mutation: independent targeted unit; wrong digest rejected before emission and actual native state verification.
- Wrong approval and incomplete coverage/noncanonical fixture destination: targeted pure refusal; contradictory and incomplete physical reverse links independently refused; no operational privilege change.
- Revalidation and SQL effect ordering: pure ordered statement assertions and actual PostgreSQL transaction checks, preserving the lock protocol, snapshot comparison, insert, update, transactional allocator restart and commit; no setval or timestamp mutation. Actual SQL failure checked from raw server stderr (not echoed SQL command text). Deliberate rollback after effects and before commit leaves physical rows/links/allocator unchanged.
- Input reorder yields identical digest; label containing apostrophe and Unicode binds approval but is not interpolated in emitted SQL. Source ordering and exact physical link mapping are independently checked.
- Exact allocator guard: cache 1, increment 1, non-cycling and signed 64-bit maximum. Digest binds metadata and actual database rejects each operator-modified variant before effects; ordinary allocator resumes above imported source high-water. Separate original manifest tests preserve first-pointer cases and native legacy import remains runnable for comparison. Both decimal-string and safe-number runtime wires verified.
- The old five pure emitter tests were rerun as the assertion baseline. Active required workflow now invokes the independent pure and native selectors already present; remove only the redundant old pure emitter step. Required structure tests retain native selector lists and callables; no gate disablement.
- A first paired rerun found invalid fixture-only dollar quote formatting because JS replacement-string handling reduced two literal dollar signs. Corrected both via callback insertion, require actual PostgreSQL stderr markers, and reran all paired cases. No tests were skipped.

## Actual results
- Original pure emitter 5/5 PASS (log SHA256 2733bf47cc509075c00bc01154c9c1e4a7b3a6a6be3e5fabdc6945f44a6901d6).
- Independent targeted unit 4/4 PASS (af9cbb53adc21c4e45ee716c74452623f14a9a0c6d4eb044432441a78fe01f1e).
- Original native 1 + independent 2 wires: 3/3 PASS; target binding, actual lock refusal, rollback, imported2, allocation121 each wire (32b0b8342d23e9a6ba9d8f716f77e985e2b22442c41e04f10433649839d7c2a3); zero non-system schemas, database stopped.
- WorkflowStructureTest 11/11 PASS (ed50f898758bc42a09257f410513624541a37d9d8be5889ba6f64d869ecbea67).
- Exact tested git blobs targeted-manifest.mjs dcabc817068015cf60da7e85fd5f2b7765c384b2; targeted-manifest.test.mjs f88780d278544ef703f61864601dbaaf8b745e8c; ordinary-uuid-depot-import-native.test.mjs 265251a028cf0f2493899069dc884aa5b81e6ff3; workflow 6c5f574cfe47d86ad6722a4c63ab04548889b6c2.

NOT_RUN: hosted required full RC, MySQL, external runner, official release; overall RELEASE_BLOCKED. Existing legacy source/test remains until other dependency closure. No claim of complete port purification.
