# Python created-upsert receipt and pending lifecycle — DATA-06 / SDK-02 E1

Status: scoped existing-contract client correctness repair. No checklist promotion, no full RC or live server claim.

- Exact base (purification stage) `704a2688a44cefa5e774e4af4159e2e52253ce80` tree `bfd59f88f1acb726461833a5c378f8f317e6e359`.
- Exact candidate `9802dfc5e75853b75be9e3c50a84769f47c056ed` tree `bfc90016e327f1a36d781e042d75966eec6e38f7`.
- Existing `_well_formed_write_success` checked the untyped receipt `id` but not the created-upsert field `created`. Python equality can treat unlike JSON types as equal for numeric IDs. Consequently a malformed created receipt could settle a pending request. Require the existing ID validator for both fields before equality. Actual valid ID contract is unchanged; no new public type, authoring syntax, wire, fingerprint or provider behavior.
- New test exercises public `Client.upsert`, malformed receipt keeps the existing idempotency key pending, valid same-body/same-key replay yields recovered/replayed and clears pending. Six positive numeric/decimal/UUID types including signed i64 boundary plus a seventh valid legacy numeric case retain the current result type. No new app-authored requirement or alternate implementation.

## Exact source verification

All seven SDK package file Git blob hashes recomputed locally; baseline test source also verified before adding the exact test. Candidate changed SDK and test blob hashes recomputed:
- `product/python/aip_sdk/_infrastructure.py`: base `dfa29a9dcd6575a06881c400d010ad1edf18b5e8`, candidate `dfa29a9dcd6575a06881c400d010ad1edf18b5e8`
- `product/python/aip_sdk/_operation_stream.py`: base `957eba0129cd38e7573de50a5fd080683be2ab6c`, candidate `957eba0129cd38e7573de50a5fd080683be2ab6c`
- `product/python/aip_sdk/_read_sse.py`: base `29bf6fad84ca9145b5e4d2ca0444985d31a8bdb2`, candidate `29bf6fad84ca9145b5e4d2ca0444985d31a8bdb2`
- `product/python/aip_sdk/__init__.py`: base `d2d95304f822449b1463be895ef63d633928fe10`, candidate `ad50984419031388644c6b4e2c56739576923b96`
- `product/python/aip_sdk/_event_ws.py`: base `359656b5e815141d81b936ba1d2cb141cedb9483`, candidate `359656b5e815141d81b936ba1d2cb141cedb9483`
- `product/python/aip_sdk/py.typed`: base `1242d43277017748bbbf3d0a104ec4cf78245822`, candidate `1242d43277017748bbbf3d0a104ec4cf78245822`
- `product/python/aip_sdk/_read_ws.py`: base `b36227ef14a22417fef31cc505baaf014be78931`, candidate `b36227ef14a22417fef31cc505baaf014be78931`
- `product/tests/python_sdk_test.py`: base `cea7ae7b501157cee70890a4c1c399f4a2bfc7c4`, candidate `441a7477da5c387116322e1e6a2d9e40c2c03df0`.

## Actual baseline and candidate

Python 3.12.16, Linux x86_64, disposable test source only, framework public client with synthetic injected ordinary neutral transport.

- Initial direct script invocation did not discover the late class because an existing `unittest.main()` precedes it. This was an entrypoint error, not baseline evidence. Use unittest module import.
- Baseline `PYTHONPATH=product/tests python3 -B -m unittest python_sdk_test.ExtensionAndTokenTest.test_upsert_created_receipt_id_type_must_match_pending_lifecycle -v`: a single test method with four failing subcases; unmatched-type numeric equality did not raise WriteUnsettled. Positive controls already passed.
- Candidate `PYTHONPATH=product/tests python3 -B -m unittest python_sdk_test.PythonSdkTest python_sdk_test.ExtensionAndTokenTest -v`: 117 passed, zero failures or skips, exit 0, 0.136s. Existing class methods preserved; generated SDK class, package builds, external providers and real DB not executed.

```text
test_upsert_created_receipt_id_type_must_match_pending_lifecycle (python_sdk_test.ExtensionAndTokenTest.test_upsert_created_receipt_id_type_must_match_pending_lifecycle) ... 
  test_upsert_created_receipt_id_type_must_match_pending_lifecycle (python_sdk_test.ExtensionAndTokenTest.test_upsert_created_receipt_id_type_must_match_pending_lifecycle) (item_id=1, other_id=True, other_type=<class 'bool'>) ... FAIL
  test_upsert_created_receipt_id_type_must_match_pending_lifecycle (python_sdk_test.ExtensionAndTokenTest.test_upsert_created_receipt_id_type_must_match_pending_lifecycle) (item_id=0, other_id=False, other_type=<class 'bool'>) ... FAIL
  test_upsert_created_receipt_id_type_must_match_pending_lifecycle (python_sdk_test.ExtensionAndTokenTest.test_upsert_created_receipt_id_type_must_match_pending_lifecycle) (item_id=1, other_id=1.0, other_type=<class 'float'>) ... FAIL
  test_upsert_created_receipt_id_type_must_match_pending_lifecycle (python_sdk_test.ExtensionAndTokenTest.test_upsert_created_receipt_id_type_must_match_pending_lifecycle) (item_id=-1, other_id=-1.0, other_type=<class 'float'>) ... FAIL
AssertionError: WriteUnsettled not raised
AssertionError: WriteUnsettled not raised
AssertionError: WriteUnsettled not raised
AssertionError: WriteUnsettled not raised
Ran 1 test in 0.007s
FAILED (failures=4)
```

```text
CANDIDATE SDK ad50984419031388644c6b4e2c56739576923b96
test_a_malformed_upsert_receipt_is_not_trusted_and_the_key_stays_pending (python_sdk_test.ExtensionAndTokenTest.test_a_malformed_upsert_receipt_is_not_trusted_and_the_key_stays_pending) ... ok
test_upsert_created_receipt_id_type_must_match_pending_lifecycle (python_sdk_test.ExtensionAndTokenTest.test_upsert_created_receipt_id_type_must_match_pending_lifecycle) ... ok
test_upsert_sends_only_values_and_update_and_checks_the_receipt (python_sdk_test.ExtensionAndTokenTest.test_upsert_sends_only_values_and_update_and_checks_the_receipt) ... ok
Ran 117 tests in 0.136s
OK
```
