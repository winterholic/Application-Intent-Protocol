# Main-specific Python operation stream refusal proof (2026-12-29)

Exact main base `f9060a0ce405a826ede08221a2e207e47604b6a8` tree `ce099b68eae4166c3109d6f2b07d97e5deecd885`. Compatible scoped code candidate `681a16f0ae16fc12b8c6336c0bbea00265dafe81` tree `f799c24e83845be519647207524a3cdf5cf16918` uses identical source/test blobs verified privately on stage; this receipt is actual independent main-specific execution, not inferred from stage.

All seven Python SDK files and three test modules verified against exact main Git blob SHA before changes (10/10). Nine of ten baseline blobs byte-identical to corresponding stage closure. The infrastructure SDK file differs only in a module docstring old-path reference (main `spikes/spike-v6-transport/client/{infrastructure,rag}.ts` vs stage `crates/aip-transport/client/{infrastructure,rag}.ts`); main original blob `7cf97efaeb4c5c442d69742a286c5d126d7cfe1b` preserved. Both scoped candidate blobs match stage exactly.

Actual Python 3.12 real stdlib synthetic localhost HTTP tests: new test class on unchanged exact main baseline `python3 product/tests/python_sdk_operation_stream_test.py OperationStreamBusinessRefusalTests -v` => two errors (sync and async AipError missing typed existing ExtensionRejected) and one failure (unknown retry string leaked). Candidate exact combined `python3 -m unittest discover -s product/tests -p 'python_sdk_*_test.py' -v` => 46/46 PASS in 2.125s. Isolated closure contains only operation stream (17), managed infrastructure (15), read SSE (14). Checks existing normal completion/admission/cancellation, validated business refusal code/text/retry, HTTP-header-only correlation, malformed values redacted, failure leaves terminal result unfinished. No full repo test suite, actual native Rust service, mypy/pyright, external provider or RC claim.

Changed paths (identical stage candidates):
- `product/python/aip_sdk/_operation_stream.py` `1dc76c6c1b93cfb9b282f6ec10adb3c506928abb`
- `product/tests/python_sdk_operation_stream_test.py` `de7c41f5aab9e81a9ad2a3369a9b14f8a7d2874e`

No public wire, error taxonomy, authorization, release approval, mandatory gate, checklist status or server changes.
