# Python managed response type parity (SDK-02 / LANG-02) — scoped E1

Status: **ordinary SDK correctness repair, independently replayable; not live provider claims, not RC, no status promotion**.

Base stage `d384233a3e2a34c855b79318ee31d7967ea82071`; exact candidate `c34bab9028b20b1e2606d1e5645a8c8755f68c1f`, tree `6aa12bc70a23f48e001805c44a16545750bb7062`. Existing TypeScript implementation in `crates/aip-transport/client/infrastructure.ts` uses `Set.has` for message-state validation and strict equality for returned multipart part number. Python previously raised raw TypeError when state was a structured JSON value, instead of the established AipError CLIENT.PROTOCOL_ERROR, and treated a boolean true as numeric part number 1. The repair checks the response state is a string and the part number is numeric (int/float, excluding bool) before existing checks. JSON decimal spelling 1.0 remains equivalent to JavaScript number 1. No accepted valid receipt or request body changes; no provider, public grammar, wire or fingerprint change.

Environment: Python 3.12.16, Linux, standard-library test entrypoint, synthetic neutral injected transport with real SDK client encode/decode and response correlation. Exact Git blob hashes recomputed locally before execution:
- `product/tests/python_sdk_infrastructure_test.py`: `3fd913a5ad4b33acabec9e1135709f168c2d5ea0` (base `d6935183df772be91c639947e3c071eb234cb3fa`)
- `product/python/aip_sdk/_operation_stream.py`: `957eba0129cd38e7573de50a5fd080683be2ab6c`
- `product/python/aip_sdk/_read_ws.py`: `b36227ef14a22417fef31cc505baaf014be78931`
- `product/python/aip_sdk/_event_ws.py`: `359656b5e815141d81b936ba1d2cb141cedb9483`
- `product/python/aip_sdk/_infrastructure.py`: `dfa29a9dcd6575a06881c400d010ad1edf18b5e8` (base `8550db5e3af333be8c85b9bd19a47ee9fa50709c`)
- `product/python/aip_sdk/_read_sse.py`: `29bf6fad84ca9145b5e4d2ca0444985d31a8bdb2`
- `product/python/aip_sdk/py.typed`: `1242d43277017748bbbf3d0a104ec4cf78245822`
- `product/python/aip_sdk/__init__.py`: `d2d95304f822449b1463be895ef63d633928fe10`

## Actual baseline vs candidate

Baseline SDK on exact source with new regression file: `python3 -B product/tests/python_sdk_infrastructure_test.py ManagedResponseTypeParity -v`: 2 tests, failed with 4 structured-state TypeErrors and 1 boolean false acceptance. Positive cases already passed. Candidate complete module: `python3 -B product/tests/python_sdk_infrastructure_test.py -v`: 15 passed, zero skips, exit 0 (0.022 sec). Both new methods exercise actual public Python SDK entrypoints, check request bodies and normalized valid results, negative receipt types and preserved request ID / retry guidance.

The TypeScript source was compared, not executed. No live message broker, object provider, server/DB/worker, full Python suite or pinned RC environment was run. UX2/UX3 capabilities are existing, no new authoring requirement or app-authored code removed; this fixes an inconsistent validation/error behavior, not a new capability.

### Baseline output summary (actual)
```text
test_message_state_requires_known_string_and_preserves_error_receipt (__main__.ManagedResponseTypeParity.test_message_state_requires_known_string_and_preserves_error_receipt) ... 
  test_message_state_requires_known_string_and_preserves_error_receipt (__main__.ManagedResponseTypeParity.test_message_state_requires_known_string_and_preserves_error_receipt) (invalid=[]) ... ERROR
  test_message_state_requires_known_string_and_preserves_error_receipt (__main__.ManagedResponseTypeParity.test_message_state_requires_known_string_and_preserves_error_receipt) (invalid={}) ... ERROR
  test_message_state_requires_known_string_and_preserves_error_receipt (__main__.ManagedResponseTypeParity.test_message_state_requires_known_string_and_preserves_error_receipt) (invalid=['READY']) ... ERROR
  test_message_state_requires_known_string_and_preserves_error_receipt (__main__.ManagedResponseTypeParity.test_message_state_requires_known_string_and_preserves_error_receipt) (invalid={'name': 'READY'}) ... ERROR
test_part_number_requires_numeric_response_not_python_boolean (__main__.ManagedResponseTypeParity.test_part_number_requires_numeric_response_not_python_boolean) ... 
  test_part_number_requires_numeric_response_not_python_boolean (__main__.ManagedResponseTypeParity.test_part_number_requires_numeric_response_not_python_boolean) (invalid=True) ... FAIL
ERROR: test_message_state_requires_known_string_and_preserves_error_receipt (__main__.ManagedResponseTypeParity.test_message_state_requires_known_string_and_preserves_error_receipt) (invalid=[])
TypeError: unhashable type: 'list'
ERROR: test_message_state_requires_known_string_and_preserves_error_receipt (__main__.ManagedResponseTypeParity.test_message_state_requires_known_string_and_preserves_error_receipt) (invalid={})
TypeError: unhashable type: 'dict'
ERROR: test_message_state_requires_known_string_and_preserves_error_receipt (__main__.ManagedResponseTypeParity.test_message_state_requires_known_string_and_preserves_error_receipt) (invalid=['READY'])
TypeError: unhashable type: 'list'
ERROR: test_message_state_requires_known_string_and_preserves_error_receipt (__main__.ManagedResponseTypeParity.test_message_state_requires_known_string_and_preserves_error_receipt) (invalid={'name': 'READY'})
TypeError: unhashable type: 'dict'
FAIL: test_part_number_requires_numeric_response_not_python_boolean (__main__.ManagedResponseTypeParity.test_part_number_requires_numeric_response_not_python_boolean) (invalid=True)
AssertionError: AipError not raised
Ran 2 tests in 0.008s
FAILED (failures=1, errors=4)
```

### Candidate output (actual)
```text
dfa29a9dcd6575a06881c400d010ad1edf18b5e8
test_a_reply_for_another_contract_is_never_a_result (__main__.ContractIsPinned.test_a_reply_for_another_contract_is_never_a_result) ... ok
test_a_server_refusal_keeps_its_code_and_retry_guidance (__main__.ContractIsPinned.test_a_server_refusal_keeps_its_code_and_retry_guidance) ... ok
test_only_an_idle_unsettled_write_can_be_discarded (__main__.DiscardPending.test_only_an_idle_unsettled_write_can_be_discarded) ... ok
test_aggregate_replies (__main__.ForgedRepliesAreProtocolErrors.test_aggregate_replies) ... ok
test_dead_letter_pages_must_be_ordered_and_consistent (__main__.ForgedRepliesAreProtocolErrors.test_dead_letter_pages_must_be_ordered_and_consistent) ... ok
test_extension_output_is_required (__main__.ForgedRepliesAreProtocolErrors.test_extension_output_is_required) ... ok
test_lease_and_message_shapes (__main__.ForgedRepliesAreProtocolErrors.test_lease_and_message_shapes) ... ok
test_rag_citations_and_scores (__main__.ForgedRepliesAreProtocolErrors.test_rag_citations_and_scores) ... ok
test_signed_urls_are_checked (__main__.ForgedRepliesAreProtocolErrors.test_signed_urls_are_checked) ... ok
test_extension_and_aggregate (__main__.InputNeverReachesTheTransport.test_extension_and_aggregate) ... ok
test_messages (__main__.InputNeverReachesTheTransport.test_messages) ... ok
test_objects (__main__.InputNeverReachesTheTransport.test_objects) ... ok
test_rag (__main__.InputNeverReachesTheTransport.test_rag) ... ok
test_message_state_requires_known_string_and_preserves_error_receipt (__main__.ManagedResponseTypeParity.test_message_state_requires_known_string_and_preserves_error_receipt) ... ok
test_part_number_requires_numeric_response_not_python_boolean (__main__.ManagedResponseTypeParity.test_part_number_requires_numeric_response_not_python_boolean) ... ok

----------------------------------------------------------------------
Ran 15 tests in 0.022s

OK

```
