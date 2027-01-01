# BENCH-01 — complete public draft domain inventory (2027-01-01)

Four independent public drafts added on main: S03 `4ca3d4db8f4e5ec2f878df13f59e794624321627`, S05 `7d5d1d32829a9d179171ce9fc2f8c417797a6db7`, S09 `cc5f3ca9f1822461c3e8ef8daac5ec188377c9e1`, S10 `3eae019bebc67bbee572e2df39b0fb55c5548628`. All three phases and native/integration expected projections are implemented for these drafts.

| Domain | Executed pure controls | Public case/mode rows | Observations |
| --- | ---: | ---: | ---: |
| S03 | 24 | 6 | 100 |
| S05 | 32 | 6 | 90 |
| S09 | 34 | 6 | 56 |
| S10 | 33 | 6 | 66 |
| Total | 123 | 24 | 312 |

Actual verification: fetched the exact four committed reference/control files and the shared helper at the pinned main SHA above, removed only ES module import/export wrappers to execute the pure functions in the JS tool runtime; all counts reproduced and committed example inputs and test denominators matched. New common runner's pure argument/selection behavior passed 18 controls with these actual fixtures (12 selection/denominator and six invalid-option checks). Node subprocess test runner, filesystem/CLI integration, actual AIP/comparison apps, product installation, DB, network and provider execution were not performed here. No benchmark pass rate or independent acceptance.

Actual nontruncated recursive tree confirms 10/10 registered domains have public reference files (six Python, four JS). Six have existing acceptance comparator files (S01/S02/S04/S06/S07/S08); existence is not comparator correctness or current execution. Four new draft comparators, independent adjudication of ordinary domain assumptions, sealed private tests, mutations, real installations and comparative experiments remain outstanding. No change to 103-task checklist, 60 public IDs, product DSL/wire/runtime or release gates. BENCH-01 remains IN_PROGRESS; RELEASE_BLOCKED remains.
