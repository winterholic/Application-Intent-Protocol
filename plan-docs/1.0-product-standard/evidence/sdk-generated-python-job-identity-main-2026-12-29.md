# SDK typed durable job result identity — 2026-12-29

Scope: existing generated Python durable job caller contract, old-main compatibility backport; no public method/contract, worker behavior, route, server, wire or release gate change. Exact base `c75b7d24d458cdf454e0e58c57adf6f75e99685d`, tree `7ebc74ec68229b1c3ea209e6d7142df135b5658e`; code `d25b2de190701a866247589fbd8108e14f8ab292`, tree `6b90787ebd26741ea551be6009d493f2c4d5c4e5`.

The generated `job_result_<operation>` helper promised to reject a different operation's job id, but validated only the returned output after `jobs.result(id)` discarded the operation identity. Distinct jobs with identical output shapes (including an empty output) could be mistaken for each other. The existing typed TypeScript `jobs.result(id, operation)` already validates both receipt identities. The generated Python helper now calls an internal SDK function that shares the existing result dispatch/validation, checks the actual receipt's expected id and operation, and validates the generated output before removing receipt metadata (including descriptor-less legacy catalogs). The generic public dynamic `jobs.result(id)` retains unchanged legacy behavior and same request count. Known catalogs still validate descriptor and durable lifetime. Typed malformed output preserves safe request id/retry. No extra status request, retry or worker execution.

## Exact candidate files

- `product/python/aip_sdk/__init__.py`: `12537263f438eec555a6db9d6ea7326f3c8f0051`
- `product/tests/python_sdk_generated_job_result_test.py`: `abf10f94df3b3b0915401d402b7c94dc07029fc3`
- `product/tests/fixtures/generated-job-results/app.aip`: `1e9bb2bf29f1c3d0ea87d22f25130021335452a7`
- `spikes/spike-v5-sdk/src/python.rs`: `799c3256cebc361d6d0a8c9e143aab54c2a3bbb6`
- `spikes/spike-v5-sdk/tests/python_job_result_identity_codegen.rs`: `0bde2b21cb42fdbf99b61dda5a7b19b13e49300b`
- Exact base Python SDK source closure: all seven directory files matched base tree hashes before overlay; only `__init__.py` changes.
- Existing exact `product/tests/python_sdk_test.py` blob `b1f0b7517e63ad589508add6fc6da3454962fe2a`.
- Existing public surface script `product/tests/sdk_parity_surface.py` blob `ba58b6b70dcaedb9e3069a6b7466a7a6762680a7`.
- Existing exact typed TS SDK closure 16 source files matched current base tree hashes.

## Actual local results

Python 3.12.16; actual stdlib HTTP SDK, synthetic controlled local peer (not AIP service/worker). Extracted exact generated job result helper template from each original or candidate Rust generator source; substituted only operation and type names, supplied fixture-equivalent descriptors independently (not a native-emitted complete binding), and executed the new shared regression. Both wires, known and descriptor-less legacy catalogs, 48 generated cases: correct nullable/empty results; another known operation with identical output; mismatched/missing id; missing/mismatched operation; omitted identity; missing output; wrong scalar and missing nullable key. Also 10 generic dynamic compatibility controls. Canonical UUID IDs used. Original source/helper reproduced 18 subcase failures (14 missed typed identity checks and 4 missing safe correlation diagnostics for malformed legacy typed outputs; 1 test method exit1). Candidate passed 58/58 subcases in the method, 1/1 exit0. Every case asserted unchanged three calls on a fresh client (session, capabilities and exactly one `/jobs/result`) and typed protocol refusal/request id/retry where appropriate; no extra requests or retry/replay.

Actual existing same-source Python job lifecycle tests: `PYTHONDONTWRITEBYTECODE=1 python3 -m unittest -v product.tests.python_sdk_test -k job` 19/19 PASS. Exact public SDK inspection before and after produced byte-identical 2414-byte surface JSON (no new export, client member, or option).

Actual current typed TypeScript SDK with injected neutral fetch peer for same 12 known-catalog cases in each wire passed 24/24; checked original request ID, operation, response shape, diagnostic correlation, and two requests (session then result, TS uses binding descriptors). Generic Python legacy behavior differs intentionally.

Local proof directory `/tmp/aip-job-identity-main`: `PYTHONDONTWRITEBYTECODE=1 python3 prove.py baseline` with original runtime and `... prove.py candidate` with corrected runtime, raw baseline/candidate/regression logs. Exact native generator integration test `cargo test --offline --locked --manifest-path spikes/spike-v5-sdk/Cargo.toml --test python_job_result_identity_codegen` loads the independent fixture, emits both complete Python modules, parses Python3.9 syntax and runs the shared real localhost test; NOT_RUN in this executor, pending root integration/native compiler. Actual CLI generated-binding test, mypy/pyright strict, package build, Python3.9 runtime, native service/worker/database and full RC remain NOT_RUN by this slice. No release acceptance claim.
