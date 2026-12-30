# OPS-12 / APP-10 gate gaps (2026-12-27, claude)

## OPS-12
Acceptance (register): release-gate run and independent review on one candidate SHA, SUPPORT.md re-matched to that SHA and artifact; do not publish.

Safety check: `aip-release-gate.yml` is `workflow_dispatch`/`workflow_call` only, `permissions: contents: read`. `scripts/release-gate.sh` only clones locally, builds, packages to a local `--out` dir, runs smoke and upgrade drill. No tag, release, push, registry or upload (grep for publish/push/tag/curl found nothing). Only the artifact upload of logs (7 days) exists.

### Root cause and fix
- Run `52049927161` at `df441144`: `full-regression` failed after 2029s. `product/tests/public_declarations_schema_test.py` needs `jsonschema`; Verify installs `jsonschema==4.26.0`, the gate workflow did not (`ModuleNotFoundError`). Everything else in full-regression passed (7119 tests, one error, one skip). Workflow drift, not a product bug.
- Fix `a1251b5a`: add `jsonschema==4.26.0` to the gate's venv install. No check relaxed.
- Old runs (Dec 11-12, `f61affe4` etc.) are failure/cancelled and stale.

### Runs on `a1251b5a` (dispatched on main)
| workflow | run | state at wrap-up |
| --- | --- | --- |
| AIP 1.0 release gate | 52053673549 | in progress (started 03:58Z; full-regression alone took 34 min, so the 60 min job timeout is a risk; if it times out, raise `timeout-minutes` or the steps after full-regression are unproven) |
| Verify | 52053734922 | in progress |
| Operations gaps | 52053737048 | in progress (previous 3 runs failed only because the macos-15 job was cancelled; other platforms/jobs green) |
| macOS platform tests | 52053738974 | success |

Check: `gh run view <id> -R winterholic/Application-Intent-Protocol --json status,conclusion`.

### SUPPORT.md
Header and a new "2026-12-27 재대조" section record the SHA, run ids, the macOS success and that no independent review exists; verdicts (11 supported / 7 conditional / 1 excluded) unchanged. No row was upgraded. Per-row re-test against code was not completed (wrap-up); the verdicts rest on the earlier audit plus the green Verify of d2ea5d53 and the Verify run above once green.

### Independent-review packet
Reviewer must, on SHA `a1251b5a1918e9e70787a934592096c8d0e3a68f`:
1. Confirm run 52053673549 is green with `ALL STEPS PASSED for a1251b5a...` in the uploaded `summary.txt` (artifact `aip-release-gate-<sha>`), and read the logs for full-regression, package, artifact-checksums, artifact-smoke, upgrade-drill.
2. Confirm Verify 52053734922 green on the same SHA.
3. Re-run locally: `bash scripts/release-gate.sh --baseline 4c27040c6d4a2a2931321e1980842be79512bdb0 --ref a1251b5a --out <fresh dir>` (needs dedicated test PG, no publishing).
4. Diff `product/SUPPORT.md` rows against `product/tests` and workflows; check release remains blocked (no tags/releases).
5. Verify `product/RELEASE-GATE.md` still says not approved.

### Residuals
- Gate/Verify/ops-gaps runs above not yet observed finished.
- Independent review (not closable by the author).
- SUPPORT.md per-row re-audit incomplete; not matched to a release artifact.

## APP-10
Verify run 52043760134 at `d2ea5d53` is green and includes step "Run expressiveness consumer apps on PostgreSQL" (success), so the "only in Verify, unrun" residual is retired. Still lacking: the 85/85 scenario matrix is the same SHA only for d2ea5d53 (re-observe on the final candidate SHA), managed-runtime/native-operational distinct test, and the independent raw-evidence review of the logs.
