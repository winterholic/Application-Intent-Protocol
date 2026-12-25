# RT-10 / DX-02 / OPS-06: TypeScript RAG native result bounds

Exact base efe834adf4cf6b8efd4734a060481c2ad90c94e7, tree 667408f458f949f398d523810aad1d77e7748768. All 75 original portable source and test Git blobs independently matched local bytes and the exact current main tree. Prior worker's in-progress typed selection changes were restored to their exact original blobs; this change touches only RAG module and focused RAG test. Exact native engine and RAG documentation sources retained separately and their Git blob hashes matched.

Native source crates/aip-execution/src/rag.rs defines MAX_CHUNK_CHARS=2048, MAX_CORPUS_CHUNKS=100000 and validates persisted chunk index <MAX_CORPUS_CHUNKS and Unicode scalar count <=MAX_CHUNK_CHARS before ranking or sending context to an answer provider. Existing SDK checked UTF-8 byte length (8192) and safe nonnegative integer only. That permits impossible native results, including answer references to nonexistent valid chunk identities under the absolute native bound.

Actual default fetch product connect through local synthetic HTTPServer fixture reproduced four distinct failing assertions: 2049 ASCII scalars, 2050 scalars rendered as 1025 combining-mark graphemes, search citation chunkIndex100000, answer citation chunkIndex100000. All accepted valid-looking JSON envelopes with matching fingerprint; expected CLIENT.PROTOCOL_ERROR with safe header request id. Baseline 8/13 passed (four failed subtests and parent aggregate). No Rust server or real provider was contacted.

Narrow SDK response validation checks scalar count (not JS UTF-16 code units/graphemes) in search results and caps citation index below 100000 in search and answer. Count bounds in index/delete use the same equal constant; behavior unchanged. No auth, request, provider, budget, persistence, ranking, retry, or public API modification. Legitimate controls remain accepted: exactly 2048 supplementary emoji scalars / 8192 UTF-8 bytes, index99999 in search and answer, empty search, frozen results. Test confirms actual POST, exact named corpus/query/question/topK, no owner field, Bearer fixture token, x-aip-contract and x-aip-sdk. No new ability to contact a provider and no cost change.

Node 24.24.0:
- Actual focused RAG test 13/13 (including four distinct malformed envelope subtests and valid boundary controls).
- First full portable 22-suite parallel execution 255/256. Unrelated unchanged v12-contract cached-hit assertion with a 25ms TTL timed out under concurrent cloud load. Original raw failure retained (portable-parallel.log); unchanged isolated v12 suite 10/10 passed. No changes to TTL, cache or unrelated tests.
- Exact same 22-suite serial rerun (--test-concurrency=1) 256/256 PASS, zero failures/skips. 13 focused tests included in that denominator, not additive.
- Standalone tsc, Rust build, real native PG/RAG provider, actual model accuracy and official release gates NOT_RUN. WBS remains under root authority; this is bounded SDK verification, not RT-10 DONE.

Commands:
node --test spikes/spike-v6-transport/client/rag.test.ts
node --test $(cat receipts/portable-command.txt)
node --test spikes/spike-v6-transport/client/v12-contract.test.ts
node --test --test-concurrency=1 $(cat receipts/portable-command.txt)

Next independent feasible work: actual portable managed-file metadata boundary or event/WebSocket product contract (no native provider/DB assumptions). No overlap with current Python/typed read changes.

# Independent combined RT10 + typed projection verification
2026-12-25. Exact cb325cce5b081e943c2faef33803895c99d2434e GitHub tree 6fbcecc2380364553792c265f0b3ac69b60ab3b3 checked independently; original RAG candidate based on efe834adf4cf6b8efd4734a060481c2ad90c94e7. All 75 portable inputs independently matched the exact current tree or the two explicitly changed RAG candidate blobs. Only typed.ts and traverse-many.test.ts changed between candidate base and current main.
Candidate archive SHA256 494c5ea38ee02d9c6e736b2b4259a75dd9b0686e8ef2326c9dc43f99b7be60d8 was verified locally. Original rag.ts 5d32231ec6935080d4c9daf1e0e6d69480719f92, rag.test.ts fb9f40e398b7fed2489a203cba019a394619c6b6. Candidate rag.ts 5661a9cfc333fd19ece91cabac08553665423093, rag.test.ts 5dc7dfb1cc18e3cdf08a7f0474a84a008c649627. Current typed.ts 8d4fd0c720bc424e2a0478b835e3fc326cda8637 and traverse-many.test.ts 775622deb1acc71d8baa29d8375b1e0c4dd7da00. Native contract original 7ff244ef4b42bd609a2332dd916b52b5340af9b4 and product/RAG.md 56567d93415a51b73e24a94d7abe4afde14c6e5b independently matched current tree. Hash verification uses Git blob SHA-1 over exact bytes.
Actual fresh isolated Node 24.24.0 run, serial 22 portable suites unchanged and same command as candidate: `node --test --test-concurrency=1 $(cat receipts/portable-command.txt)`. Exit 0, 261/261 passed, zero fail/cancel/skip; raw log retained. This is independent combined portable synthetic HTTP/SDK evidence, no actual native PG/provider/worker or tsc claim. No remote edits or WBS promotion.

Original raw archive 59,065 bytes SHA256 `494c5ea38ee02d9c6e736b2b4259a75dd9b0686e8ef2326c9dc43f99b7be60d8`. Independent combined raw archive 32,139 bytes SHA256 `887bdf002842f992b4a54861e458852617be1a577fa80aa489e6911c4a63c712`.
