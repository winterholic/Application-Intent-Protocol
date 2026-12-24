# AIP integrated candidate, 2026-12-24 UTC

Base: `027da49bbb7a34e68d7685a61c9664d869aea949` (remote main independently rechecked unchanged before final verification).
Candidate files: exactly 17, listed in `final-manifest.txt`, full replacements/new files in `final-changes/`.
Nonoverlapping groups: 3 release fixes, 2 release diagnostic fixes, 10 DX-06/G-07 WBS files, 2 DX-08 files. No remote writes or workflow dispatch.

## Confirmed live CI root cause

RC #33 (run 51580236477, exact SHA `b6e1d3a59c495b2a364023bc74a9f21baa1864ac`) release-gate artifact ID 17767475880, locally retrieved as `receipts/rc33-release-gate.zip`.
Artifact summary: first five setup steps PASS; full regression FAIL after 1053s. Actual full-regression log shows precisely `test_existing_one_mib_frame_boundary_rejects_one_byte_over` failing with unexpected WIRE.EXTENSION_ERROR completion frame. The failure locator incorrectly named the last Rust engine stage (`rust engine tests: spike-v11-dev-checks`) and `return "$status"`. The separate locator fix now records the exact failed Python command and substage; the later post-Rust phase boundaries are named. A deterministic before/after regression reproduces both stale labels and passes after correction.

RC #32 (51580080168, `d751b51...`) and #33 both terminal: 21 completed success jobs, Core/release gate/required rollup failure, one explicitly permitted skip. macOS green. These do not cover the new 17-file candidate. No release approval.

## Local causal regression

- `receipts/portable.log`: baseline unmodified clone failed 2 Node readiness cases and Python oversized-frame case.
- `receipts/service-process-alone.log`: repeated PID-file ENOENT at 500ms timeout even when isolated.
- `receipts/python-frame-fixed.log`: updated Python framing/parity 6/6 PASS, including new malformed-host-reply regression and original self-cancel behavior.
- `receipts/service-process-fixed.log`: fixture rework 9/9 PASS, before heavier combined cloud run exposed unrealistic original 100ms stop grace.
- `receipts/combined-first.log`: under shared cloud contention, the original 100ms SIGKILL/reap grace caused two failures. Corrected fixture-only record deadline (20s) and stop grace (3s), retaining exact invalid/oversized/timeout reasons and actual SIGKILL/ESRCH assertions. Production helper unchanged.
- `receipts/stop-grace-fixed.log`: focused reaping 2/2 PASS.
- `receipts/locator-red.log`: two new subcases fail because stale Rust stage is reported.
- `receipts/locator-green.log`: both subcases PASS after exact stage/command correction.

## Final integrated commands and results

All commands ran on the integrated 17-file checkout (base above + candidate), in one shell with fail-fast behavior. Exit 0. Full output `receipts/combined-final.log`.

| Command | Result |
|---|---|
| `bash tools/verify.sh --portable` | 89 Node + 7 Python job-data + 6 worker, all PASS |
| `PYTHONDONTWRITEBYTECODE=1 python3 plan-docs/backend-capability/audit-extension-projections.test.py` | 4/4 PASS |
| `PYTHONDONTWRITEBYTECODE=1 python3 product/tests/extension_reuse_test.py` | 8/8 PASS |
| `node --test plan-docs/backend-capability/coverage-evidence-report.test.mjs` | 6/6 PASS |
| `node --test --test-name-pattern='doc parser\|documentation corpus' product/tests/doc-aip-examples.test.mjs` | 4/4 PASS. 11 complete examples + 2 fragments; actual CLI compilation NOT_RUN |
| `python3 -W error::ResourceWarning -m unittest product.tests.test_rust_lint_gate.RustLintGateTest.test_portable_mode_runs_both_languages_without_full_gate_prerequisites` | 1/1 PASS (four exit-status subcases) |
| `git diff --check` | PASS |

Additional targeted locator green mock test independently passed both failure subcases. Auxiliary broad Python suite was interrupted during cloud contention; no complete claim for it. Rust, Cargo, PostgreSQL tools unavailable in this cloud, therefore no native Rust/DB/release or actual compiled CLI verification on candidate. WBS accepted counts remain unchanged; next step is atomic checkpoint then manual exact-SHA RC on capable environment.

## Final 21-file integration addendum — JOB-08 / OPS-06

The previously verified 17-file candidate above was extended by exactly four
nonoverlapping files from the separately staged JOB candidate. Final
authoritative manifest is `final21-manifest.txt`; full files are in
`final21-changes/`, exact SHA-256 hashes in `final21-checksums.json`.
Each staged file was verified byte-identical to the final tested checkout.
Base Git commit and main independently rechecked unchanged immediately before
integration and during final verification (027da49...). The four additional
paths are:
- product/python/aip_sdk/__init__.py
- product/tests/python_sdk_test.py
- product/SDK.md
- plan-docs/backend-capability/job-catalog-refresh-evidence-2026-12-24.md

This adds the proven correction for typed job receipt validation following
failed/invalidated catalog refresh, session renewal, or reentrant discovery.
An invalidated catalog after discovery can no longer fall back to legacy
descriptorless acceptance; status/cancel/wait refresh first; failed refresh
does not dispatch job requests. No mutation retry or wire contract changes,
no accepted-state changes. The separate agent's scripted baseline-red/fix
evidence is captured in the staged JOB evidence document.

### Final 21-file execution, exit 0

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -W error::ResourceWarning -m unittest \
  product.tests.python_sdk_test.PythonSdkTest \
  product.tests.python_sdk_test.RequestIdTest \
  product.tests.python_sdk_test.ExtensionAndTokenTest \
  product.tests.python_sdk_test.RetryMetadataTest \
  product.tests.python_sdk_test.TransportBoundaryTest \
  product.tests.python_sdk_contract_test
bash tools/verify.sh --portable
```

- Python SDK protocol + request ID (105 cases) plus 14 additional eligible
  transport/token/retry/contract cases: **119/119 PASS**.
- Integrated original portable verification: **89 Node + 7 Python job-data +
  6 worker cases, all PASS**.
- `git diff --check` PASS; exact 21-file checksums verified.

Output: `receipts/combined21-final.log`. A broader Python module loader
attempt also selected three Rust-generated SDK cases and a package smoke
prerequisite; it was interrupted after missing native prerequisites instead
of misrepresenting the full module as green. Those native generator/package
verification steps and full Rust/real DB/release remain NOT_RUN locally.
Earlier DX/G focused regressions were run on the 17-file integrated checkout
(as above); the JOB additions do not overlap those files. The final candidate
still has no new full exact-SHA RC evidence and is not a release approval.
