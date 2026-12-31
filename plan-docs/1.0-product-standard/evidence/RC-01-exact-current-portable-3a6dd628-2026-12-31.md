# RC-01 current full canonical portable source-only verification

Exact baseline tested source 3a6dd6285f95873cc130b597c3dd1237dfaf2c0d,
tree 47e23f52996fdee09f58e6c06e219f5dd6b2e6ff. At invocation local index
contained only the additional current debug package evidence document;
no implementation, test or selection delta. Subsequent main
5094584d40268e9809c50b4941e83b6ffbde95e4 integrates only fast and current
debug kit evidence since that baseline. Exact tracked verification
selection was unchanged. Node24.24.0, Python3.12.16.

Actual existing wrapper `PYTHONDONTWRITEBYTECODE=1 bash tools/verify.sh
--portable`, normal canonical portable selector, no altered thresholds,
no Cargo or live database, no remote services or skipped stages:

| Actual group | Pass/total |
| --- | ---: |
| Node portable tests | 514/514 |
| Python job-data fixture tests | 8/8 |
| Python Worker frame/lifecycle local harness tests | 16/16 |
| Python portable SDK tests | 225/225 |
| Total | **763/763** |

Zero failure/skip, wrapper final "AIP portable verification passed (not
the full release gate)." Raw SHA256
6dd0604e717aeca637be91c1490b6368d9cca2dfac39aacfd0982735a2aeab07.
The local Worker fixture protocol/frame/lifecycle tests are not proof of
a real isolated hosted service or supported production Worker runtime.
This source-only portable result supplements the exact current fast21/21
and current debug live kit proof, not full Verify, RC, provider/host,
published artifact or release conformance. Remaining gates and
RELEASE_BLOCKED status are unchanged.
