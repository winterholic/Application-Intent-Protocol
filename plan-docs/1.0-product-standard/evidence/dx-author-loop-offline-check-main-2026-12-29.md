# DX author-loop offline check and guarded scenario feedback — 2026-12-29

Scope: existing local author-loop feedback and ledger, old-main compatibility. No new command, public contract, DB/Worker behavior, gate retirement or release acceptance. Base `eea0309f6a8bc84931d090169675f6f6fda99204` tree `2b49bf87174b440384dfb0c85619831e41e2ad12`; code `b2ebda413af8772ae117b044a2b1248a07056bcd` tree `4739966f141814b0670d441e2e9d1914caf99791`.

The author-loop advertised a compiler check followed by live scenarios only when the definition passed. Previously `evaluate` imported the DB-backed service fixture first, which correctly refuses missing disposable PostgreSQL configuration even for a syntax-invalid author draft. This prevented documented diagnostic/ledger feedback during offline editing. The corrected runner invokes the same bounded direct `aip service check` on its previously captured source snapshot independently of the DB fixture, retaining root working directory, executable override, timeout and output cap. Rejected checks, child start/termination/output failures, and invalid success JSON return honest check-stage feedback rather than disappearing from the ledger. Only a genuinely accepted check enters the existing live scenario path. The unchanged service fixture and database guard are then imported; their failure is recorded as failed scenario setup (zero passed, real oracle count), never success. Existing source snapshot, pinned starter, ledger locks, measured usage, and command/exit behavior are preserved. Docs clarify that offline check feedback needs built CLI but live acceptance still requires guarded PostgreSQL.

## Exact candidate files

- `tools/author-loop/eval.mjs`: `27d6424a19c8aac96c3f6ea77cbff0b5a29b2177`
- `product/tests/author-loop-offline-check.test.mjs`: `7db4d7a7887b51233fd9b711a3aa869bedc800f1`
- `product/tests/author-loop.test.mjs`: `19618dba79dfa17f3e42511865e0dbbedd4fac5b`
- `product/DEVELOPER-WORKFLOW.md`: `3af6147e138ad78ded048951bb80f5801c326319`
- Baseline eval `3e307787b7e8422312b7af8148b85c3d160f9991`, unchanged lib `a615a501cf34dee34d2ae11b2f71274e35f35416`, previous test `3a221a98d9c8b581dbdcbc330770f9cff21eaed5`.
- Actual unchanged service fixture `55395d8ccce71380697c634f3a617f59ed24f019` and PostgreSQL guard `fc79ec7f0807dcc9dfadf42e4c30f0f6c3f07bb4`. All 16 existing neutral author-task source/metadata files matched the exact base recursive tree. No actual DB/guard weakening.

## Actual local proof

Node24.24.0. Executed actual author-loop CLI `init`, `evaluate`, `report` in isolated source copies with the real unchanged guard and a controlled executable emitting deterministic compiler-output shapes. The child fixture is not an AIP compiler and makes no parsing/correctness claim. Environment removes PG variables and DB settings, and no real DB, service or Worker is started. Existing source actual baseline failed 6/6 tests because import-time database guard prevented check subprocess and ledger feedback. Candidate passed 6/6: exact captured source bytes/hash and cleanup despite live file mutation; structured reject diagnostics with line/column/fix help; accepted check followed by genuine missing-test-DB refusal recorded as zero passed of actual oracle count; non-JSON check rejection, malformed success output, missing compiler executable all explicitly recorded as failed check; actual report remains unsuccessful. New test imports into existing verification suite without replacing live tests.

Actual existing offline regression including seven prior line-edit/usage/summary/ledger/snapshot/pinned-starter/encoding tests: 13/13 PASS on this source layout. Commands:
- `node --test product/tests/author-loop-offline-check.test.mjs` (baseline 0/6, candidate 6/6)
- `node --test --test-name-pattern='^(lineEdits|token usage|summaries|offline integrity|offline rejected|accepted compiler|check process)' product/tests/author-loop.test.mjs` (13/13 PASS, live tests filtered out)
- `node --check tools/author-loop/eval.mjs` and `node --check product/tests/author-loop.test.mjs` PASS.

Raw logs in `/tmp/aip-author-offline-main` (independent exact source layout). Actual current native CLI/compiler output, complete live author tasks, PostgreSQL/Worker and full RC are NOT_RUN in this executor; controlled subprocess evidence only, no fake runtime proof or release acceptance claim.
