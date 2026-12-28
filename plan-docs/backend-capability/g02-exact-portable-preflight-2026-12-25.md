# AIP portable gates, 2026-12-25 KST

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Exact current remote main `78940c08edbad1d0f3b8562f43f518e45842f1bf`, tree `29bf664f6bd2210ad955933ad62407539a01f13e` fetched from GitHub. Reconstructed isolated shallow Git checkout from prior exact `0c3dfd233620aba511a70ff77fe3f419f25a2dde`, restoring 21 differing blobs, no deletions. Ten changed SDK/test files were selected only after local SHA1 blob match; 11 evidence documents fetched by exact blob and byte-verified. Recomputed index tree exactly equals remote. Reconstructed real unsigned commit object from exact remote metadata (author and committer +0900 offset, no added message newline); resulting object hash exactly equals remote main. Shallow boundary explicitly records unavailable parent history, not a synthetic commit. Source and index clean, start/end fingerprints exact, no claim about undisclosed intermediate writes. No source mutation, no remote changes.

Actual Node 24.24.0, Python 3.12.16.
* `bash tools/verify-contract-preflight.sh sdk`: 241/241 TypeScript and 131/131 Python tests, 2/2 stages PASS, exact clean provenance. Individual suite overlap with previous SDK regression evidence; not additive unique count.
* `bash tools/verify.sh --portable`: Node 89/89, Python job-data 7/7, actual worker subprocess frame/lifecycle 6/6, including one MiB boundary and recovery. PASS.
* `python3 -W error::ResourceWarning -m unittest discover -s tools -p 'test_*.py'`: 64 pass, 1 explicit skip (external historical application evidence (retired; not current proof) checkout absent).
* `python3 -W error::ResourceWarning -m unittest discover -s scripts -p 'test_*.py'`: 7/7.
* All four exits zero. No product fault observed in these tests. SDK mode avoids cargo; no DB or provider runtime, no credentials, no release gate.
* Full compile mode and native all-feature/DB runtime/worker adapter matrix remain separate. No WBS promotion or release authorization.

Raw logs and exact source tree index attached. 

Root independently verified raw archive SHA-256 `a45a23b13d704199da6ab87092e15fd3f60f1b220ce9528dcade8c7051c1433a` (104,921 bytes). Official WBS remains 32/126 and RELEASE_BLOCKED; this is exact executed subset evidence, not canonical whole-script success.
