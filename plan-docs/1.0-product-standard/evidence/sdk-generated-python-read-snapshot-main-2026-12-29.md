# SDK generated Python read snapshot — 2026-12-29

Scope: ordinary existing generated read consumer consistency; old-main compatibility backport. SDK/DX evidence only; no new public contract, wire semantics, runtime/server change, gate retirement or RC status. Exact base `49b3fcf8c9e3b4d53515a85e073ac9ed89b64d65` tree `4c80956a9a0814fcc7027bbba761bf31397203ca`; code commit `bc8a40f8c3f726e83a3b970a68392fca3ff3fbc8` tree `dba34e199389cb82d6a2f06ba2228dc5415660f7`.

The generated helper used `validate_read_rows(client.read(query), query, ...)` even though the actual client already snapshots before authentication and HTTP. Consequently, a caller editing its original mutable query during I/O could receive a protocol error for correct original rows or accept rows that matched only the new query. The generated code now uses the existing JSON-validated `_encode_request` to capture a private local snapshot before calling the client and validates the response against that same snapshot. The generator only imports the helper if used. No new public Python methods or fingerprint model changes; valid input/response scalar and selection policy is unchanged.

## Exact files

- `spikes/spike-v5-sdk/src/python.rs`: `04276a22a26e42bfba2420ad01355b2873b66edb`
- `product/tests/python_sdk_read_rows_test.py`: `69da717d606574c7221b2de8eb2f9c71af139194`
- `spikes/spike-v5-sdk/tests/python_read_snapshot_codegen.rs`: `a0d49d23a9b6d2a96849ff4710a673290016ca33`
- Existing `product/tests/fixtures/sdk-semantics/app.aip` blob `8b96b2961713f15df1f566d845bf564c331b89e6` unmodified.
- All seven actual Python SDK directory files (including non-Python metadata) matched base recursive-tree Git blob hashes. No Python SDK runtime changes.
- Current exact TypeScript source comparator: 16 matched `.ts` source paths; no TypeScript changes.

## Actual execution in available environment

Python 3.12.16, existing stdlib default HTTP transport, controlled localhost peer only, not AIP service. Extracted the exact Python helper literal from each original or changed Rust generator source, decoded the literal and substituted only resource name, supplied relevant fixture-shape descriptor (not complete native-generated module), and executed the shared new Python test against the actual current SDK. Verified both wire modes, six scenarios each: mutation during authentication; mutation during read; valid hidden to-one; original empty rows; stale hidden-relation selection; changed row limit. The original template produced 6 errors for correct responses and 6 failed expected protocol refusals (exit1); the changed template passed 12/12 (1 unittest method exit0) and checked that the original on-wire request and final caller mutation were not changed. In the controlled malformed-response cases this is a caller validation test, not server authorization behavior.

Actual existing typed TypeScript SDK on same 12 scenarios (injected peer fetch, 16 source files verified against this exact base) passed 12/12, preserving original wire selection and limit. This is parity evidence only; no native server or deployment claims.

Local independent extraction/HTTP evidence: `/tmp/aip-generated-snapshot-main`, `PYTHONDONTWRITEBYTECODE=1 python3 prove.py baseline` and `... prove.py candidate`. Shared Python test is also exercised by the existing CLI-driven `ReadRowValidationTest`; that full CLI run is NOT_RUN on this executor. The new Rust integration test loads the existing fixture with native compiler, generates both complete binding modules, parses syntax with Python3.9 feature mode and runs the same actual local HTTP case. Native generator test `cargo test --offline --locked -p spike-v5-sdk --test python_read_snapshot_codegen` is NOT_RUN here pending available compiler/link resources. This receipt must not be mistaken for actual full native-generated modules or Python3.9 interpreter execution. Full Python package/mypy/RC, runtime/server and mandatory legacy release gates remain unchanged and unverified by this local slice.
