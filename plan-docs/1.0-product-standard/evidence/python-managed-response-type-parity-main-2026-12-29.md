# Main-path Python managed response type parity backport — SDK-02 / LANG-02 E1

Candidate `d0dabfb290ad882568ed6adad39ff7695d9c5821` tree `82d69d1e66c7256a716902455f723b0ec4e30856` based on exact main `01a06c5514c4dffb8ec59cfb394da0eb4d880e47` (not the purification stage). Stage reference `c34bab9028b20b1e2606d1e5645a8c8755f68c1f`, receipt commit `154e98a1b76210281d1d2b6b2dc03960989170cf`.

The old-main Python SDK and tests use the same paths. All eight exact baseline source files were inspected and compared to stage; seven were byte-identical. The eighth, `product/python/aip_sdk/_infrastructure.py`, differed solely in the docstring's legacy Spike path versus the promoted crate path. The old-main docstring is preserved. Both functional changes and test additions are otherwise identical. No workflow, checklist, release gate, authoring language, transport wire, fingerprint, or product scope changed.

Actual Python 3.12.16 / Linux x86_64: a separate newly created disposable directory, all eight old-main baseline Git blob hashes verified, candidate two-file source applied, all eight resulting blob hashes verified. Actual `python3 -B product/tests/python_sdk_infrastructure_test.py -v`: 15 passed, zero failures or skips, exit 0. Actual injected transport, not live object provider/message broker or full RC. Prior exact stage baseline failure demonstrated separately (four raw TypeErrors, one boolean false acceptance); no separate old-main baseline test execution asserted here. No release or compatibility decision inferred.

```text
Python 3.12.16
Linux x86_64
BASE product/tests/python_sdk_infrastructure_test.py d6935183df772be91c639947e3c071eb234cb3fa
BASE product/python/aip_sdk/py.typed 1242d43277017748bbbf3d0a104ec4cf78245822
BASE product/python/aip_sdk/_event_ws.py 359656b5e815141d81b936ba1d2cb141cedb9483
BASE product/python/aip_sdk/_operation_stream.py 957eba0129cd38e7573de50a5fd080683be2ab6c
BASE product/python/aip_sdk/_read_sse.py 29bf6fad84ca9145b5e4d2ca0444985d31a8bdb2
BASE product/python/aip_sdk/__init__.py d2d95304f822449b1463be895ef63d633928fe10
BASE product/python/aip_sdk/_read_ws.py b36227ef14a22417fef31cc505baaf014be78931
BASE product/python/aip_sdk/_infrastructure.py a6f390fc4031c499be8eef11b27d01a779a940e4
CANDIDATE product/tests/python_sdk_infrastructure_test.py 3fd913a5ad4b33acabec9e1135709f168c2d5ea0
CANDIDATE product/python/aip_sdk/py.typed 1242d43277017748bbbf3d0a104ec4cf78245822
CANDIDATE product/python/aip_sdk/_event_ws.py 359656b5e815141d81b936ba1d2cb141cedb9483
CANDIDATE product/python/aip_sdk/_operation_stream.py 957eba0129cd38e7573de50a5fd080683be2ab6c
CANDIDATE product/python/aip_sdk/_read_sse.py 29bf6fad84ca9145b5e4d2ca0444985d31a8bdb2
CANDIDATE product/python/aip_sdk/__init__.py d2d95304f822449b1463be895ef63d633928fe10
CANDIDATE product/python/aip_sdk/_read_ws.py b36227ef14a22417fef31cc505baaf014be78931
CANDIDATE product/python/aip_sdk/_infrastructure.py 7cf97efaeb4c5c442d69742a286c5d126d7cfe1b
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

TEST_EXIT 0

```
