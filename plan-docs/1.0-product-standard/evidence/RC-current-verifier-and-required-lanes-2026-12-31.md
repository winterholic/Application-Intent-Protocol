# Exact current release verifier and required lanes — 2026-12-31

Independent verification on current committed main 2f257d1d8e8d4d919c46f4529becc27c24229e19, tree f244a24444d7a3ea5c6ff1054bc88d44b53233be. This includes the earlier local OPS-10/RC evidence, ordinary transaction fixture additions, and SDK annotations. Rust CLI runtime source unchanged from actual linked f6aeb568. Clean detached local worktree, Python 3.12.16, Node 24.24.0, pinned Rust 1.101.0.

## Existing release verifier/provenance suite

```sh
python3 -m unittest -v scripts.test_collect_rc_job_evidence scripts.test_require_release_evidence scripts.test_verify_head_tooling product.tests.test_release_candidate_required
python3 verification/1.0-consumers/test_provenance.py
```

Actual **74/74 PASS** (4.104s) plus **17/17 PASS** independent-consumer provenance (0.003s), exit0; no failed or skipped cases, clean worktree after test. Exact local raw log SHA256 d57173ba0f4443704966232b023c5cdd58ef97aa82d00dfbf8652e306f095597. This verifies the existing assertion/collection tooling incl workflow composition, required wiring and precise candidate SHA, not successful execution of the actual hosted workflow jobs.

GitHub Actions read-only query for exact 2f257d1d8e8d4d919c46f4529becc27c24229e19, event workflow_dispatch: actual zero matching workflows returned. No automatic/other-SHA/manual job can be substituted. No dispatch performed. Existing `.github/workflows/release-candidate.yml` has 20 required called-workflow lanes plus the aggregate job; only the explicitly allowed conditional worker crypto-compile-repair skip is admissible. Release evidence additionally requires exact candidate RC and technical release-gate runs; owner package-naming approval/publication separately required.

## Required lane boundaries, not new acceptance states

| Required lane | Independently available local subset / remaining actual lane evidence |
|---|---|
| verify | Pure verifier tested, prior exact-source targeted suites supported. Full clean workspace + engine + SDK regression with actual dependencies NOT_RUN on candidate. |
| release-gate | Prior exact f6aeb native current-binary install/DDL/restore and 34 tests; committed 2f receipt. Fresh-clone regression, release profile, actual packaged smoke, old/new binary upgrade remain NOT_RUN. |
| database-contracts | PG17.12 restored and many ordinary actual native SQL profiles. Exact candidate full PG/MySQL and MySQL-native jobs/operations suite remain NOT_RUN. Historical older MySQL proof not substituted. |
| worker-jobs-linux | True Bubblewrap-scoped Linux Worker/real isolation and full Worker suite NOT_RUN; earlier executor limitations not repaired merely by restored CLI. |
| cgroup | Actual delegated cgroup resource bounds NOT_RUN. |
| flaskbb-parity | Neutral replacements and selected exact native tests present; complete remaining source-specific lane including package/prototype obligations NOT_RUN. |
| flaskbb-post-order | Multiple neutral import/order/manifest equivalents integrated; remaining actual pinned ORM/UI/Worker and native ordering requirements NOT_RUN. Not removed. |
| deploy-checks | Existing deploy wire regression and targeted app-deploy tests proved; full deployment/provider execution NOT_RUN. |
| dependencies | Exact locked default build and release-vs-dev Cargo graph proved; full required dependency scan and alternate profile checks NOT_RUN. |
| app-packages | Prior actual debug formal-only package and installed consumer evidence. Full exact current release-mode app package lane NOT_RUN. |
| brokers | Live external broker variants required, NOT_RUN in this recovered local run. |
| object-storage | Live object-storage/provider/scanner obligations NOT_RUN in this run. |
| sdk-semantic-e2e | Many actual neutral PG/SDK and author fixtures, including current integrated ordinary handoff/capacity6/6. Required full suite NOT_RUN; existing installed Python pyright gate has four baseline/candidate failures (separate exact evidence), not PASS. |
| semantic-conformance | Targeted earlier exact-source tests; full candidate conformance NOT_RUN. |
| macos-platform-tests | Linux current host cannot prove macOS platform lane, NOT_RUN. |
| independent-consumers | Provenance17/17 local pure suite; actual complete independent consumer workflow and all real required acceptance apps NOT_RUN. |
| concurrency-contracts | Multiple actual ordinary two-instance PG tests; complete stable-probe lane NOT_RUN. |
| ops-gaps | Selected actual local PG schema/rollback; real provider/dual-adapter/partition/recovery and platform matrix remain NOT_RUN. |
| exec-resources | Real cgroup/Bubblewrap package-isolation and resource-fault lane NOT_RUN. |
| user-oauth | Live provider Keycloak and full operator/OAuth lane NOT_RUN. |

Environment limits and missing provider/host evidence do not justify waiving required gates. Some required capabilities have actual local subsets; no local substitute is counted for a missing hosted success. Full independent compare/soak/qualified platform artifacts, canonical 103 acceptance closure, and owner approval are separate. RELEASE_BLOCKED; no release, tag, registry upload, new gates or selector changes.
