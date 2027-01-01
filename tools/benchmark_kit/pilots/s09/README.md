# S09 public deterministic draft-stream reference

All six S09 public IDs remain unchanged. Initial: request a bounded draft, advance deterministic chunks and read ordered events/usage. Change 1: choose configured model for new drafts, while already accepted draft identity remains unchanged. Change 2: change per-request chunk budget and cancel a running draft without producing further chunks.

Provisional fixture assumptions: input is one fixture unit, output one unit per emitted chunk; not tokenizer tokens, money, or a real model. Two fixed model texts independent of prompt; prompt is retained only for exact replay. Budget 4 before change2; positive 1–16 after. Explicit advance/configure harness actions are not network calls; their successful HTTP status is null. Terminal states COMPLETED, BUDGET_EXHAUSTED and CANCELLED. No wall-clock, concurrency, transport or provider behavior is established. Independent reviewer must approve these assumptions and seal separate holdout.

Run `node --test tools/benchmark_kit/pilots/s09/test.mjs`. Actual pure JS controls executed: 34 assertions, 6 case/mode rows, 56 observations. Node test runner not run here. Public synthetic fixture only; no real AI request, AIP implementation, product acceptance, benchmark result or release.

## Reviewer-side comparator

`node tools/benchmark_kit/pilots/compare-public-draft-cli.mjs --domain s09 --phase initial --mode native --expected /reviewer/expected.json --expected-sha256 REVIEWER_PIN --actual /reviewer/actual.json` compares exact ordered observations to the independently pinned expected bytes; supply only the selected phase/mode in the actual file. The public reference is not the private oracle. Actual transport statuses must be captured from the application's interface, not inferred from expected business outcomes. The comparator never returns private expected field values. Run `node --test tools/benchmark_kit/pilots/compare-public-draft.test.mjs` for public negative controls.
