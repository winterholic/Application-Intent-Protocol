# Retained output byte comparison — CLEAN-02 / RC-01 supporting evidence

Status: **E1 scoped offline tooling regression only; no canonical checklist status change and no RC or gate equivalence**.

- Candidate commit: `c50bdfa405d99b75579a5ea4849797dc1e4a43be`, tree `4456409f0a8efe951e69598031a6a8dcd2722bc7`, parent `8bb597c8acd273957c40454849d27efcee05d96a`.
- Exact staged files independently retrieved from the prior ref and replaced on the candidate: validator blob `f3d78b6ec5c28a439cd5e2546fcb6beed67b6a78`, test blob `de73c2580f31deb2083cac12387f811c2672e1dd`, unchanged wrapper workflow blob `41920b491dc4fdef41fefa5698ea7534bc335540`. All three exact Git object hashes were recomputed from the executed UTF-8 source bytes.
- Existing shape-only verifier accepted syntactically correct digest strings without reading the retained artifacts; this additive offline `--outputs DIR` option compares actual retained bytes against each of the six required wrapper records with SHA-256. Fixed filenames `<stage-id>.log` do not derive from arbitrary receipt paths. Missing/unreadable or mismatching artifacts fail; no output verification happens if the receipt shape failed. Shape-only output keys and behavior remain unchanged.
- Execution environment: Linux x86_64, Python 3.12.16, standard library only. No database, providers, hosted workflow or app-specific fixture involved. No product source, existing workflow, mandatory legacy selector or release gate changed.

## Actual execution

`python3 -B scripts/test_validate_purification_receipt.py -v`: 15 passed, 0 failures, 0 skips, exit 0, 0.016 sec. Existing 13 tests retained. Two new tests cover byte-exact binary/CRLF data spanning multiple chunks, mutation, swap, missing output, non-file/unreadable path, and invalid/skipped receipt rejection.

Independent command-entry smoke with a fresh disposable synthetic six-log directory: shape-only exit 0 (old JSON keys), output verification exit 0 (`outputs_verified: true`), then appended test bytes to just browser log: exit 1 (`outputs_verified: false`, browser digest mismatch).

The six synthetic logs are deliberately not hosted outputs or RC acceptance evidence. Matching output digests prove only that local bytes agree with the supplied receipt; the provenance, actual job execution, exit status and receipt authenticity must be established independently. Existing old gate selector/porting equivalence, full fixed-SHA RC, product/provider/worker/MySQL and UI validation remain outstanding. No formal release or compatibility decision inferred.

## Captured test output

```text
scripts/validate-purification-receipt.py f3d78b6ec5c28a439cd5e2546fcb6beed67b6a78
scripts/test_validate_purification_receipt.py de73c2580f31deb2083cac12387f811c2672e1dd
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
test_status_requires_completed (__main__.PurificationReceiptTests.test_status_requires_completed) ... ok
test_wrong_candidate_sha_and_mixed_stage_sha (__main__.PurificationReceiptTests.test_wrong_candidate_sha_and_mixed_stage_sha) ... ok
test_wrong_schema_and_exact_record_keys (__main__.PurificationReceiptTests.test_wrong_schema_and_exact_record_keys) ... ok

----------------------------------------------------------------------
Ran 15 tests in 0.016s

OK

TEST_EXIT 0

```

```text
Python 3.12.16
Linux x86_64
shape 0 {"schema": "aip-purification-receipt/1", "consistent": true, "required_stages": 6, "errors": []}
verified 0 {"schema": "aip-purification-receipt/1", "consistent": true, "required_stages": 6, "errors": [], "outputs_verified": true}
changed 1 {"schema": "aip-purification-receipt/1", "consistent": false, "required_stages": 6, "errors": ["browser: retained output SHA-256 differs from receipt"], "outputs_verified": false}

```
