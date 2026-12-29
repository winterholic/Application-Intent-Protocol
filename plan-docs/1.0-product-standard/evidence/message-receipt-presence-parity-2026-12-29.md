# SDK-02 ordinary message lifecycle required receipt parity (2026-12-29)

Stage base `56d738b06fa76d4bf52e7c8a85d876aa22bcd76b` tree `91393a75837e4f298bc8021df87e40734a853773`; exact candidate `7b8fed0d1b359a757cc5690d8125d6ecb622c65c` tree `627facb2b308f779ab4fecaf2bcd274d9fef55c1`. Scope existing SDK-02 cross-language semantics and JOB/INT ordinary message lifecycle, not full product acceptance. No new wire, server or auth semantics.

Rust current `crates/aip-transport/src/messaging_transport.rs` always constructs /messages/claim lease key (null for no claim), `aip-execution/src/messages.rs` Message/MessageLease/DeadLetter payload and last_error where applicable, and DeadLetterPage next_cursor without skip serde. TypeScript checks explicit null versus omitted and rejects undefined JSON payload. Python previously treated absent lease/payload/last_error/next_cursor as None through get(), creating false success (empty queue or finished traversal or valid null payload) and invented a null payload in malformed caller lease to send ack/nack. Candidate validates required presence before normalization and caller lease dispatch while preserving explicit null, same typed error/correlation, payload validation, queue identities and existing provider/server semantics. No date parsing change, release, gate or checklist state change.

Actual exact source closure 26/26 Git blob hashes matched before test delta (16 TS, 7 Python, 3 parity harness). Existing shared same-wire loopback suite expanded with a separate synthetic equipment/calibration queue. This tests valid message/lease null, empty claim, ack/nack, 2-page DLQ, 7 malformed response omissions and 2 malformed caller lease omissions. Explicit expected outcomes guard equal-but-wrong implementations and assert no extra ack/nack; real request IDs and exact equal TS/Python routes/headers/body, no external endpoint.

Actual command `node --test --test-reporter=spec product/tests/sdk-parity-wire.test.mjs` (Node 24.24, Python 3.12): exact baseline 34 PASS / 2 FAIL. Bare Python accepted omissions as null and dispatched two extra ack/nack requests with invented payload null. Exact candidate 36/36 PASS, same shared outcome, valid explicit null and expected failures; actual prior infrastructure test `python3 product/tests/python_sdk_infrastructure_test.py -q` 15/15 PASS (exact additional test source). Scope actual local HTTP SDK transport, not native current-source Rust DB/server, external message provider, generated binding or RC. No typecheck/frontend claim.

Changed exact blobs:
- `product/python/aip_sdk/_infrastructure.py` `d27d7c9c8c2c6c883380255e994399f9f3133e6e`
- `product/tests/sdk-parity-wire.test.mjs` `1cc22202cefbfcdb934a5df070077f95bfafe4d3`
- `product/tests/sdk_parity_driver.py` `ff3a7aaf81b8ce1e176ea02d464c4a64182fb634`
- `product/tests/fixtures/sdk-parity-routes.json` `941f3a78718c97ca3c8643a45251bbc85e0b6985`
