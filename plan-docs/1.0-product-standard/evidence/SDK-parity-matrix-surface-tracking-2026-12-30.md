# SDK parity matrix surface tracking (2026-12-30)

Scope: OPS-06 / SDK public surface accounting only; no new runtime/API behavior, no formal release status change.

Exact baseline ff3059409fe0f34455698a49d32fe715336c4132:
`node --experimental-strip-types --test product/tests/sdk-parity-matrix.test.mjs` 3 PASS / 3 FAIL. The surface extractor found actual existing `client.checkSession`, `client.check_session`, `export:ScopeChanged` and `export:ScopeConflict` absent from tracking; report/window generated proof pointed to a retired source path. Same failure observed independently before UTC report correction.

Candidate, composed on 5bbae9a091b9fed3f8486ca6dae0a90def5d01b1: track fresh observation as tested (existing TS/Python tests and prior native reading-room evidence), named ScopeConflict class on both sides as tested, and ScopeChanged as an idiom (Python raises AipError carrying CLIENT.SCOPE_CHANGED; no separate class). Point report/window generated proof at the existing formal codegen owner. No existing canned scenarios reclassified, no test or required workflow weakened.

Actual Node24.24.0 portable tests:
```sh
node --experimental-strip-types --test product/tests/sdk-parity-matrix.test.mjs product/tests/sdk-parity-wire.test.mjs product/tests/session-lifecycle.test.mjs product/tests/failure-contract-parity.test.mjs spikes/spike-v6-transport/client/session.test.ts spikes/spike-v6-transport/client/status-wait.test.ts
```
80/80 PASS (matrix 6/6, all named canned wire scenarios and existing client tests). Actual Python3.12.16 `PYTHONDONTWRITEBYTECODE=1 UV_OFFLINE=1 python3 product/tests/python_sdk_test.py -k session` 16/16 PASS.

Canned/portable tests, not new live service evidence. Previous independently recorded native reading-room proof remains prior scoped evidence; no provider, Worker, cross-provider or release claim. No source code changes or fingerprint changes.
