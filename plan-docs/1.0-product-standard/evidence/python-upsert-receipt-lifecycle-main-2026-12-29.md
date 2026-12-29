# Main-path created-upsert receipt pending lifecycle backport — SDK-02 / DATA-06 E1

Exact base `ee160800a01b12b7d3aa16acb041c9b3aa1aed32` tree `f6658ab7bc0fb7617259aa0e82174cedbd87ffde`; candidate `7b3ab3cb1c8d8d1f9f0b27e926e6154b93eb5da2` tree `4719f15805ac30664b77b360b36e5e3b64f08257`. Separate stage candidate `9802dfc5e75853b75be9e3c50a84769f47c056ed` and receipt `69ea7bf1db5c5ee3b2e7e36bc935f580c260ebfb`.

- Python SDK `__init__.py` base was byte-identical on stage and main. Test file differs only by three promoted crate fixture path strings within GeneratedSdkTest, outside the exercised classes. All three original main paths are retained. The two relevant test classes and FakeServer exact source matched the stage; source patch and test addition equivalent.
- Two-file code checkpoint changes only existing `product/python/aip_sdk/__init__.py` and `product/tests/python_sdk_test.py`. No new wire/schema/fingerprint/feature semantics, mandatory gate, checklist or release change.
- Python 3.12.16 Linux x86_64, fresh isolated directory. All eight exact old-main package/test blobs validated; candidate blobs validated. Baseline new test reproduced the four malformed-created-ID false acceptances; candidate real SDK public upsert with synthetic transport keeps pending same request/key and permits valid replay. Existing integer, string and UUID receipt types retained. Two existing ordinary test classes ran: 117/117, zero skips, 0.147s. The Rust-dependent GeneratedSdkTest, full hosted RC, live DB/provider/real service and formal package were not executed.

Baseline command `PYTHONPATH=product/tests python3 -B -m unittest python_sdk_test.ExtensionAndTokenTest.test_upsert_created_receipt_id_type_must_match_pending_lifecycle -v`; candidate `PYTHONPATH=product/tests python3 -B -m unittest python_sdk_test.PythonSdkTest python_sdk_test.ExtensionAndTokenTest -v`.

```text
Python 3.12.16
Linux x86_64
BASE product/python/aip_sdk/_read_ws.py b36227ef14a22417fef31cc505baaf014be78931
BASE product/python/aip_sdk/_infrastructure.py 7cf97efaeb4c5c442d69742a286c5d126d7cfe1b
BASE product/python/aip_sdk/_operation_stream.py 957eba0129cd38e7573de50a5fd080683be2ab6c
BASE product/python/aip_sdk/_read_sse.py 29bf6fad84ca9145b5e4d2ca0444985d31a8bdb2
BASE product/python/aip_sdk/py.typed 1242d43277017748bbbf3d0a104ec4cf78245822
BASE product/python/aip_sdk/_event_ws.py 359656b5e815141d81b936ba1d2cb141cedb9483
BASE product/python/aip_sdk/__init__.py d2d95304f822449b1463be895ef63d633928fe10
BASE test 72569fa9eac82b4bc8e59414def7a8d5288d0ea8
CANDIDATE test d128d7f5dc948813f1b1854ad5a94956ce74fb3f
BASELINE_REPRO 1
  test_upsert_created_receipt_id_type_must_match_pending_lifecycle (python_sdk_test.ExtensionAndTokenTest.test_upsert_created_receipt_id_type_must_match_pending_lifecycle) (item_id=1, other_id=True, other_type=<class 'bool'>) ... FAIL
  test_upsert_created_receipt_id_type_must_match_pending_lifecycle (python_sdk_test.ExtensionAndTokenTest.test_upsert_created_receipt_id_type_must_match_pending_lifecycle) (item_id=0, other_id=False, other_type=<class 'bool'>) ... FAIL
  test_upsert_created_receipt_id_type_must_match_pending_lifecycle (python_sdk_test.ExtensionAndTokenTest.test_upsert_created_receipt_id_type_must_match_pending_lifecycle) (item_id=1, other_id=1.0, other_type=<class 'float'>) ... FAIL
  test_upsert_created_receipt_id_type_must_match_pending_lifecycle (python_sdk_test.ExtensionAndTokenTest.test_upsert_created_receipt_id_type_must_match_pending_lifecycle) (item_id=-1, other_id=-1.0, other_type=<class 'float'>) ... FAIL
Ran 1 test in 0.006s
FAILED (failures=4)
CANDIDATE SDK ad50984419031388644c6b4e2c56739576923b96
TEST_EXIT 0
test_a_malformed_upsert_receipt_is_not_trusted_and_the_key_stays_pending (python_sdk_test.ExtensionAndTokenTest.test_a_malformed_upsert_receipt_is_not_trusted_and_the_key_stays_pending) ... ok
test_upsert_created_receipt_id_type_must_match_pending_lifecycle (python_sdk_test.ExtensionAndTokenTest.test_upsert_created_receipt_id_type_must_match_pending_lifecycle) ... ok
test_upsert_sends_only_values_and_update_and_checks_the_receipt (python_sdk_test.ExtensionAndTokenTest.test_upsert_sends_only_values_and_update_and_checks_the_receipt) ... ok

----------------------------------------------------------------------
Ran 117 tests in 0.147s

OK


```
