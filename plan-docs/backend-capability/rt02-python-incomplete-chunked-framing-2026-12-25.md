# RT-02 / JOB-07: Python incomplete chunked HTTP response classification

Review base: 77f2e8ad8794bbb64a8a9659f36002631d98c836.
Original source and test Git blobs are b2e284086178d9f82dffc24fcde47e606c3ecd25 and 64b75bc90d6cb20a890524ca3a5984bd49f2fc0e.
Candidate source and test Git blobs are fde73e965701216f7b3b58629f86e150e5a0a828 and b0e01d732ae388843eed5be810397db94a561f50.
Python 3.12.16, isolated synthetic HTTPServer loopback, actual default urllib transport; no external service, DB, production, or arbitrary payload exposure.

Original actual red: 3/3 added tests exit 1, raw http.client.IncompleteRead. Chunk data truncation, missing zero chunk and invalid chunk length are rejected by Python's own HTTP parser but escaped SDK error classification. Watch terminated instead of retrying with unchanged opaque cursor; apply leaked raw error instead of the stable WriteUnsettled recovery contract; direct read leaked raw framing exception rather than NETWORK_ERROR and request ID.

Fix: catch only http.client.IncompleteRead at bounded response.read, discard all partial payload, surface CLIENT.NETWORK_ERROR with independently validated safe header request ID. Preserve existing response byte cap, content-length check, media checks, redirect refusal, credential boundaries, and ordinary complete chunk/EOF/fixed-length behavior. No implicit write success. No WBS promotion.

Actual candidate:
- TransportBoundaryTest 8/8 pass, including new three tests and preexisting fixed length/EOF/redirect constraints.
- Full portable Python SDK tests 129/129 pass (includes the 8 transport boundary tests; do not double count).
- Existing isolated installed-wheel PackageSmokeTest 1/1 pass using UV_OFFLINE=1 UV_NO_BUILD_ISOLATION=1; clean outside-checkout import, packaging, metadata and marker checks.
- Native generated SDK / service/DB / SSE or WS worker isolation NOT RUN, not represented as complete.
- All log exits retained. Python sources were fetched via authorized GitHub connector and independently hash-object verified before mutation.

Commands from isolated checkout:
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=product/tests:product/python python3 -m unittest -v python_sdk_test.TransportBoundaryTest
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=product/tests:product/python python3 -m unittest -v python_sdk_test.PythonSdkTest python_sdk_test.RequestIdTest python_sdk_test.TransportBoundaryTest python_sdk_test.RetryMetadataTest python_sdk_test.ExtensionAndTokenTest python_sdk_contract_test
UV_OFFLINE=1 UV_NO_BUILD_ISOLATION=1 PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=product/tests:product/python python3 -m unittest -v python_sdk_test.PackageSmokeTest

Raw archived source/diffs/actual red and green logs 106,995 bytes, SHA256 `013eaabaa9f7a4d21d967edba55e82b44d81597d855ed358c482d1771887b187`.
