# Retained output file-type safety follow-up — CLEAN-02 / RC-01 E1

This is a follow-up to [the offline retained-output byte proof](retained-output-byte-validation-2026-12-29.md), not RC/equivalence or product acceptance.

- Executed candidate `c9cced753dbe66ab951fb1bd26bd513e8d19f0ee` tree `0f3c3531e41ea3584f240bf07747aa6fc810dc23`; prior evidence commit `c750d1bffb1a1d12e8cc624a24b0693a20aa1b1f`.
- Validator blob `a4813fe79821d0860a924b91355785b0b20e139e`, tests blob `838fb2a288ff22adda2474344d806d021964305e`, unchanged workflow `41920b491dc4fdef41fefa5698ea7534bc335540`. All exact Git blob hashes were recomputed before running.
- Refuses symlinks and other non-regular files using lstat; opens with no-follow and non-blocking flags where supported; verifies descriptor regular file and identity before reading. Existing fixed stage IDs, SHA-256 byte comparison and shape-only semantics unchanged. No claim of adversarial directory confinement on every platform. The expected input is a controlled retained-output directory.
- Actual Linux x86_64 / Python 3.12.16: 17 tests passed, zero failures/skip, 0.127 sec, exit 0. Both new CLI subprocess tests executed successfully (synthetic symlink to another file with matching bytes, named pipe without writer); subprocess timeout ensures suite failure if regression hangs. Prior 15 regressions retained.
- No workflow, release gate, product code, checklist status, formal release or external service changed. No actual hosted job-artifact provenance verified.

```text
Python 3.12.16
Linux x86_64
scripts/validate-purification-receipt.py a4813fe79821d0860a924b91355785b0b20e139e
scripts/test_validate_purification_receipt.py 838fb2a288ff22adda2474344d806d021964305e
.github/workflows/purification-candidate-proof.yml 41920b491dc4fdef41fefa5698ea7534bc335540
test_cli_rejects_oversized_malformed_and_nonfinite_json (__main__.PurificationReceiptTests.test_cli_rejects_oversized_malformed_and_nonfinite_json) ... ok
test_cli_success_and_nonzero_invalid_status (__main__.PurificationReceiptTests.test_cli_success_and_nonzero_invalid_status) ... ok
test_complete_synthetic_receipt_passes_shape_only (__main__.PurificationReceiptTests.test_complete_synthetic_receipt_passes_shape_only) ... ok
test_duplicate_json_keys_fail_in_root_and_nested_stage (__main__.PurificationReceiptTests.test_duplicate_json_keys_fail_in_root_and_nested_stage) ... ok
test_duplicate_stage_even_if_all_required_stages_present (__main__.PurificationReceiptTests.test_duplicate_stage_even_if_all_required_stages_present) ... ok
test_empty_or_wrong_stage_shape (__main__.PurificationReceiptTests.test_empty_or_wrong_stage_shape) ... ok
test_exit_code_requires_true_integer_zero (__main__.PurificationReceiptTests.test_exit_code_requires_true_integer_zero) ... ok
test_missing_and_unexpected_stage (__main__.PurificationReceiptTests.test_missing_and_unexpected_stage) ... ok
test_output_digest_requires_full_lowercase_hash (__main__.PurificationReceiptTests.test_output_digest_requires_full_lowercase_hash) ... ok
test_output_verification_never_accepts_invalid_receipt_shape (__main__.PurificationReceiptTests.test_output_verification_never_accepts_invalid_receipt_shape) ... ok
test_required_ids_match_exact_top_level_wrapper_jobs (__main__.PurificationReceiptTests.test_required_ids_match_exact_top_level_wrapper_jobs) ... ok
test_retained_output_bytes_match_every_stage_then_detect_changes (__main__.PurificationReceiptTests.test_retained_output_bytes_match_every_stage_then_detect_changes) ... ok
test_retained_output_refuses_named_pipe_without_waiting_for_writer (__main__.PurificationReceiptTests.test_retained_output_refuses_named_pipe_without_waiting_for_writer) ... ok
test_retained_output_refuses_symbolic_link_even_when_digest_matches (__main__.PurificationReceiptTests.test_retained_output_refuses_symbolic_link_even_when_digest_matches) ... ok
test_status_requires_completed (__main__.PurificationReceiptTests.test_status_requires_completed) ... ok
test_wrong_candidate_sha_and_mixed_stage_sha (__main__.PurificationReceiptTests.test_wrong_candidate_sha_and_mixed_stage_sha) ... ok
test_wrong_schema_and_exact_record_keys (__main__.PurificationReceiptTests.test_wrong_schema_and_exact_record_keys) ... ok

----------------------------------------------------------------------
Ran 17 tests in 0.127s

OK

TEST_EXIT 0

```
