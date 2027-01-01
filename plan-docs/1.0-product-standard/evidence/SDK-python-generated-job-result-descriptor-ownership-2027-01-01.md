# Generated Python durable result descriptor ownership (2027-01-01)

Scope: SDK ordinary typed job result, dispatch-time descriptor ownership. Baseline main `8b5d90145d1a716bb53f981ee715d2db762f4a76` (tree `96020a567daffa32f0333608d77becca1c6ff27b`); exact source/test checkpoint `5e774fab03543fddbbc148ef5d3bde267ec2758f` (tree `465b966ef8757c06f15b72956bbdf425075f14ea`).

An existing generated helper admits an operation and output descriptor before calling the SDK. The descriptor is caller-side mutable JSON. A local metadata refresh during a synchronous discovery or result callback formerly caused a valid already-admitted result to be refused against the new descriptor. As with other existing typed response expectations, the correction snapshots the exact JSON descriptor before discovery or transport. The snapshot only applies when the existing generated-result expectation is present. No new API, generated output, ABI, default behavior, server-authority change or automatic request retry. Invalid descriptor retains CLIENT.PROTOCOL_ERROR; invalid ID retains WIRE.BAD_VALUE precedence. The later invocation admits its own descriptor, not a cached one.

Actual evidence:

- Linked CLI from previously verified `83ac6a775871aacfbae690a59e2283c29356ae92` (binary SHA256 `293265b2974b976e7c7068ebaa92d2cf6fbaaeb3f0e802f7f622ee2f46debf8d`); generation unchanged by current SDK-only changes. Existing independent `product/tests/fixtures/generated-job-results/app.aip` used for official Python bindings, decimal SHA256 `2bd476c37315ff271220fd4745f3e0a42daa2ffa1302bbb3c9e88d8e7b693f4d`, safe SHA256 `5aaee639f5b75eadc369a066ae7de17bf74879c9f6e941962fae410c640a327b`. Identical bindings used in old/new actual installed consumers.
- Prior installed wheel SHA256 `0ffd6d8cc065f6fe4c1118dad716096f62b3152511d2dff29c62ca98d4c177c5` rejects original valid job output after local refresh during session or result callback on both wires and actual Python 3.12.16 and 3.9.25 (8 observations, each exactly session/capabilities/result). Initial local probe wrongly provided a three-element injected transport result; corrected to existing documented body/headers pair before the actual baseline, initial failure retained separately.
- New permanent existing PythonSdkTest tests fail on previous installed wheel (8 subtest errors on each interpreter) and pass on candidate; nested JSON refresh during session, capabilities, result, and two distinct concurrent requests with separately admitted descriptors, then later descriptor admission; invalid descriptor and invalid-ID precedence controlled, no extra call. These tests run through existing portable and contract-preflight selections.
- Candidate wheel SHA256 `8a2468f5daf910f2570a6867f8ac86a219ba3019624bd1f4a520820b93d362eb`; comparison all 12 members, only aip_sdk/__init__.py and RECORD differ. Actual isolated installed suites on both Python versions: **171/171 PASS** each (existing PythonSdkTest, RequestIdTest, TransportBoundaryTest, RetryMetadataTest, ExtensionAndTokenTest and real-loopback generated job result suite). Existing generated loopback tests preserve exact operation/id, nullable/missing/extra/scalar result checks and descriptorless dynamic behavior on both wire variants.
- Actual same generated helper old/new probe now returns the original valid values for all 8 observations. Strict mypy 2.4.0: 6 SDK source files PASS. No Rust build, DB/server-runtime or hosted RC rerun in this scoped change; persistent four mandatory generated private-use pyright failures are unaffected, not claimed resolved.

Acceptance: local SDK result consistency improved, no new app-authored code and no need to manually copy metadata for the individual in-flight call. UX0–UX5/full SDK-01 acceptance and release remain open; no checklist status upgrade, no provider/comparison evidence claimed.

Raw log SHA256:
- `baseline-312.log`: `03de77e2fb7a2c066fa8771e8b7dd6395cd86e2bafbab4be817a70111bb8b35e`
- `baseline-39.log`: `9baa9c6352899f5cd76369f5fe936d05ba8882379bd81785b90f95f3f0a2cb48`
- `installed-full-312.log`: `d760a223964394e9ca49f2bdfaf01c0ea3fa73a598c97ce2c71de189cb25124b`
- `installed-full-39.log`: `23f4b0b1b858ad4a2aa4dc7ba3a77bc355263df85ca3ab7f4bb13401b666890a`
- `generated-current-312.log`: `6d8bde34af755d8bb713c9b75bca18fde661482f3636e34ae2f59652012664e0`
- `generated-current-39.log`: `f601892ab473a57b8a7885dcaa96342273e34dc4a7ff082b22d212384d84a4e7`
- `strict-source.log`: `ab35ee42183d4d6d3ba483825ab037d18a5a15622d03be01d82220b1564851ff`
- `wheel-member-diff.log`: `7662052971f4677de05eceade6f2bbd43e1f7edb5460d0acd798f68bff000885`
- `permanent-baseline-312.log`: `0cfcfcae6484fa615956bd857579b5b5b2c1b2aa1e5f7446cf476977ee5769f6`
- `permanent-baseline-39.log`: `c6058b67c807646ccc9673ad2a2ed5ca074b2a84618e5321b2748d62db5c6fca`
