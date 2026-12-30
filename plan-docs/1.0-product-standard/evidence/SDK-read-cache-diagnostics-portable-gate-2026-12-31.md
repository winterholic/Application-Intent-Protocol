# SDK read/aggregate diagnostics, cache and portable gate — 2026-12-31 KST

Scope LANG-02, SDK-02, CACHE-01/03, DX-02, RC-02 (scoped consumer and test-selection evidence only). No new AIP declaration, server behavior, authorization, wire/fingerprint, release status or automatic CI trigger.

## Actual implementation and validation

- PR #114, candidate 569a066b0ccfd9aaf44ff3d0f7872bc8ae78aecb, merged main 22891f3cb7dc63f6d846a52c26d37ffa0d98155c. Python plain read and scalar aggregate errors preserve validated response diagnostics. 131/131 scoped Python SDK tests passed; includes the two new tests (39 malformed-success/recovery and two refusal subcases). Raw log SHA256 44ad277b6f50830ab60443ea230abe3d7569d48094a45afd6889d411f7db65e9.
- PR #115, candidate aff28e74ae0e64df96eeb96e768444a0e4910ac4, merged main dce478d6b811b34242af1c2637ec8bfe3f2a7713. Legacy typed integer aggregate helper formerly validated only after cache admission; an earlier raw legacy cached value could poison subsequent typed calls. Formal generated read/aggregate validation dropped request diagnostics. New validation occurs before admission and on typed cache reuse; raw legacy read behavior and valid cache reuse remain. Malformed responses are not returned as typed data. Tests cover recovery, integer/Decimal/ordinary read failures and metadata validation.
- Same added tests on pre-fix 22891f3: 13/16 pass, three new regressions fail; candidate 16/16. Baseline log SHA256 ef4cf687bc965437c27a463eed744acd28707d94fecd3d77a4ce509c19be4804.
- Candidate 233/233 portable Node transport, cache, SDK parity and session tests, strict TypeScript 7.0.2 noEmit (formal SDK entry and aggregate tests). Log SHA256 907dab3b4e901cf55aee6c351bf9c9a03bec9ad80c2f37473a4a014e2698ada0. Earlier broader run 233/235: two failure-contract-parity cases require target/debug/aip, missing in this environment. These are NOT_RUN for native acceptance, not removed from the actual full gate.

## Expanded portable gate

On checked-out main dce478d with proposed tools/verify.sh and test_rust_lint_gate.py changes: one source of truth for Node portable selectors (also reused by full manual gate), Python portable class plus contract, compatibility and wire suites. Full gate still includes native/generated tests and all existing Node selectors; no release requirement relaxed. Failure-status preservation and independent-language execution covered by existing gate stub test, extended to verify added selectors.

Actual temporary Linux sandbox, Node 24.24.0, Python 3.14.4:
- bash syntax and git diff --check passed.
- `python3 -W error::ResourceWarning -m unittest product.tests.test_rust_lint_gate product.tests.test_release_candidate_required`: 71/71. Log SHA256 cc52b7d699e021df0af49687cd9b913f27753c7eda9fa28d1ef5228626273143.
- `bash tools/verify.sh --portable`: Node 361/361; Python job data 8/8, worker frame/lifecycle 16/16, SDK 131/131. Log SHA256 a41abf0092af6ade4bc48b12b7b6e37c706d5d67b291fd77c7e3a283c61856b7.
- Suites overlap; do not add repeated totals as unique test counts. No Rust CLI build, native PostgreSQL/MySQL execution, independent acceptance review, full hosted RC, package publish or checklist DONE promotion.

Next acceptance: run native failure-contract registry/loopback checks and the fixed-SHA RC; separately resolve declared reference-filtered apply description compatibility decision before changing fingerprints. RELEASE_BLOCKED remains.
