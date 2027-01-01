# S10 public seed inventory exchange draft

All six S10 public IDs unchanged. Initial: typed stock update, deterministic provider delivery and receipt. Change 1: map seed_code/available_units to stable resource identity and absolute quantity. Change 2: switch provider for newly accepted updates; a delayed earlier update keeps its pinned provider and can be retried without applying its quantity again or overwriting a newer stock update.

Provisional fixture rules: absolute stock quantity (not delta), nonnegative safe integer, stable caller-supplied update IDs and resource IDs, exact replay on canonical original update, explicit delivery harness outcome and ordered attempts, one application of each distinct stock update, stable fixture receipt. Configure/deliver success statuses are null because those are harness actions, not actual HTTP calls. Only deterministic simulated providers, no actual outbox durability, external delivery, concurrency or service execution.

Run `node --test tools/benchmark_kit/pilots/s10/test.mjs`. Executed pure JS control functions: 33 assertions, 6 case/mode rows, 66 observations. Node test runner not executed here. The independent reviewer must approve the draft assumptions and create/seal actual holdout traces. No real AIP or comparison result, production semantics, acceptance or release claim.

## Reviewer-side comparator

`node tools/benchmark_kit/pilots/compare-public-draft-cli.mjs --domain s10 --phase initial --mode native --expected /reviewer/expected.json --expected-sha256 REVIEWER_PIN --actual /reviewer/actual.json` compares exact ordered observations to the independently pinned expected bytes; supply only the selected phase/mode in the actual file. The public reference is not the private oracle. Actual transport statuses must be captured from the application's interface, not inferred from expected business outcomes. The comparator never returns private expected field values. Run `node --test tools/benchmark_kit/pilots/compare-public-draft.test.mjs` for public negative controls.
