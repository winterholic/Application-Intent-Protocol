# AI/DX author-loop fixture cleanup failure ledger proof

Exact old-main base 6bf27e6f08cbee0bb241a95e8115b52108bd51b2 tree 96bcc9c6242d2a90765671952304e3590eb3f189. Existing eval source describes every call appended. Actual shared service-fixture closeFixture invokes checked psql DROP SCHEMA (source blob55395d8ccce71380697c634f3a617f59ed24f019); disconnect or command failure may throw. The old eval awaited stop outside bookkeeping catch and therefore discarded the entire revision/round even if scenarios already ran.

Narrow correction: still attempt original fixture stop; catch teardown failure as explicit failed result "fixture cleanup", bounded generic reason without underlying subprocess/connection details, original passed/total genuine scenario counts, round.ok=false, original evaluation and revision retained, lock released. No change to DB guard, action policy, cleanup commands, scenario execution, schema, SDK/public contract, fingerprints or mandatory gates. A subsequent evaluation can proceed with its own independently controlled fixture.

Actual both exact layouts: baseline new process test fails (ledger.rounds.length 0 instead of 1); candidate full filtered offline suite 14/14 each. Real isolated process invocation of exact eval/lib with controlled compiler/result fixture (NOT native compiler, database, service, Worker) exercises four rounds: cleanup-only failure 2/2 actual scenario passes, cleanup+scenario failure 1/2, scenario-only failure 1/2, ordinary success 2/2; all contain real trace of check/start/two scenarios/stop/cleanupTemp, same source, retained ledger, normal report/next round, no synthetic connection marker. Existing actual DB fixture no-config guard remains fail closed, and other diagnostic, concurrent lock, snapshot, encoding, usage, wallclock tests pass. Native compiler/service/DB tests NOT_RUN. No release completion claim.

Command: nice -n 15 node --test --test-name-pattern='^(a failed fixture|offline|lineEdits|token usage|summaries|accepted compiler|check process)' product/tests/author-loop.test.mjs product/tests/author-loop-cleanup.test.mjs.
Baseline: nice -n 15 node --test product/tests/author-loop-cleanup.test.mjs.

Changed code 49554a87a46c78b8828720d3f3bc4c5a8fe1024f; test 209b26866a900d94c171a93de2a5e2d27e49c245.
Input manifest:
- tools/author-loop/eval.mjs: 92a5582bb8069ce97ef50fc566102380d6e4956d
- tools/author-loop/lib.mjs: 3b85fa63b30c70218f8be2344cde2fc67a689913
- product/tests/author-loop-offline-check.test.mjs: 638f706eb91edde11bfc0dd6f392b5cf6d818c31
- product/tests/author-loop.test.mjs: ea1d54fcd0f39de5a75fde28c41e084d5a54c63c
- tools/author-loop/tasks/notes-archive/TASK.md: d719ceac2f0a91efe0a13d537b4489b2b5545f04
- tools/author-loop/tasks/notes-archive/start/app.aip: 19b59d0183de283dca4bca988a95df21d15523b5
- tools/author-loop/tasks/notes-archive/reference/app.aip: 12e782fa48fe066ee1a620b08f6f3acf8b9069ea
- tools/author-loop/tasks/notes-archive/oracle.mjs: 3099ddc2a6b04fdcac4ed5800b70ae224b35567f
- product/test-support/service-fixture.mjs: 55395d8ccce71380697c634f3a617f59ed24f019
- product/test-support/postgres-guard.mjs: fc79ec7f0807dcc9dfadf42e4c30f0f6c3f07bb4
