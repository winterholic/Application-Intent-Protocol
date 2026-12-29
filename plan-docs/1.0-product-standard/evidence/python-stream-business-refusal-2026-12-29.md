# Python operation stream business refusal parity (2026-12-29)

Stage base `cf9c1aecd6c334f67c7af9e436b0b49ebc2d7628` tree `a89ef77c17e86090326c6757c102513a2136cfaa`; exact tested code `e0c42d46f2c71d5b619ae6fa3ff234385e80c5e1` tree `39115dadf7fce3a4ce96c07cbfbec4607407002f`. SDK/DX existing public diagnostic behavior only; no new public wire, error taxonomy, auth policy, capability, release or gate change.

Current Rust `crates/aip-transport/src/stream_transport.rs` shape_failure routes WIRE.EXTENSION_REJECTED to `read_extension_failure` in `crates/aip-transport/src/lib.rs` which emits validated appCode and msg. Existing JavaScript terminal adapter preserves validated appCode/msg/retry and HTTP header request identity. Existing Python `extension_rejection` and `ExtensionRejected` validate the same public business code and user-facing text. Existing Python terminal streams incorrectly lost those fields and passed arbitrary retry strings, unlike documented AipError.retry enum.

Candidate uses existing Python validation with an envelope whose correlation is only the actual validated HTTP response header; frame requestId is ignored (including when header absent/invalid). Valid business rejection raises existing ExtensionRejected, malformed or ordinary failure remains AipError with platform code, no unvalidated message or app code. Existing allowed retry values retained, unknown removed. No changes to admission, success, terminal ordering/cancellation, transport or server.

Exact SDK source package 7/7 matched Git blobs and original operation stream test blob matched. Real Python 3.12 stdlib HTTP loopback synthetic service: new test class against unchanged baseline yielded two errors (valid sync and async terminal business failure only AipError), one failed assertion (unknown retry leaked). Candidate complete operation stream module 17/17; exact sibling infrastructure and read SSE modules combined with stream 46/46:
```
python3 product/tests/python_sdk_operation_stream_test.py -v
python3 -m unittest discover -s product/tests -p 'python_sdk_*_test.py' -v
```
Combined command in an isolated tree containing exactly those three test modules (not the entire repository). Tests exercise actual network normal success, negative malformed business/ordinary, retry, forged/missing/invalid request ID, already yielded chunk, unfinished result, cancellation, truncated stream and sync/async. No external network, no native AIP runtime, current-source Rust execution, mypy or release RC claimed.

Exact candidate changed files:
- `product/python/aip_sdk/_operation_stream.py` `1dc76c6c1b93cfb9b282f6ec10adb3c506928abb`
- `product/tests/python_sdk_operation_stream_test.py` `de7c41f5aab9e81a9ad2a3369a9b14f8a7d2874e`
