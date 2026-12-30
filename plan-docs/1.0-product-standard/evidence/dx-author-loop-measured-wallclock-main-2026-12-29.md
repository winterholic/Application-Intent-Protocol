# DX measured author-loop wall-clock completion — 2026-12-29

Scope: existing local author-loop reported measurement, old-main compatibility; no new report field, ledger version, API, benchmark result, gate removal or release acceptance. Base `541f86e1a4b5d08c36a26c6c145cfea94bc689c3` tree `fb84359332d625a244d40b2ae1579a5604b9617b`; code `b482de0b5fba9cf73cb004b1e88e8bcbe4b4075c` tree `d05e0c09e636d6e595271a9208c2da99f629c8cb`.

Existing `summarize().wallClockMs` measured only from workspace start to the final evaluation's *start*, omitting its measured duration. It now includes the existing measured `durationMs` of the final round, aligning the evaluation's recorded start timestamp to the one actual start and measuring per-round elapsed time with the monotonic clock. Only nonnegative integer durations are used; legacy rounds with no valid duration retain the previous start-to-start lower bound rather than an estimated duration. Empty ledgers remain zero. Token/accounting semantics, comparison schema, prior revision/ledger guards and acceptance stages unchanged.

## Exact files

- `tools/author-loop/lib.mjs`: `3b85fa63b30c70218f8be2344cde2fc67a689913`
- `tools/author-loop/eval.mjs`: `92a5582bb8069ce97ef50fc566102380d6e4956d`
- `product/tests/author-loop.test.mjs`: `ea1d54fcd0f39de5a75fde28c41e084d5a54c63c`
- `product/tests/author-loop-offline-check.test.mjs`: `638f706eb91edde11bfc0dd6f392b5cf6d818c31`
- Previous lib `a615a501cf34dee34d2ae11b2f71274e35f35416`, eval `27d6424a19c8aac96c3f6ea77cbff0b5a29b2177`, existing test `19618dba79dfa17f3e42511865e0dbbedd4fac5b`, offline test `7db4d7a7887b51233fd9b711a3aa869bedc800f1`; same blobs on both source layouts.

## Actual independent local results

Node24.24.0; exact actual author-loop CLI orchestration with its existing controlled check-output subprocess fixture, no AIP native compiler or DB runtime claimed. The former report during a real controlled check process returned 72ms rather than142ms (70ms omitted). An independent existing pure-summary case returned 3000ms instead of3250ms when final measured duration was250ms. Original baseline 11/13 selected tests PASS, 2 intended failures. Corrected result actual 13/13 PASS with measured final round included, synthetic legacy missing-duration lower bound3000ms unchanged, empty-ledger zero, and all existing offline/check/ledger/usage/guard regressions retained.

Actual command: `node --test --test-name-pattern='^(lineEdits|token usage|summaries|offline integrity|offline rejected|accepted compiler|check process)' product/tests/author-loop.test.mjs`. Raw logs `/tmp/aip-author-wallclock-main/baseline.log` and `candidate.log`. Native AIP compiler, live scenarios, real agent benchmark, provider measurements and full RC remain NOT_RUN in this slice. No invented time, token estimate or cross-arm benchmark claim.
