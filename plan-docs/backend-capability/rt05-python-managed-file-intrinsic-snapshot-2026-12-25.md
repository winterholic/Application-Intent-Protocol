# RT-05 / OPS-06 — Python managed-file intrinsic bytes snapshot

Actual base f49c97ab470bf2259ab2afa8aa753379b83fd5cd. All seven Python SDK/package/test input files and four native/doc references locally Git-hash matched this exact remote tree. Original SDK 3c5708bf2fbbc30ab66a9073a45f3dffccd33084, tests 408cb14f684d8ea309cfe065273d6c9b7ce4dfed. Candidate SDK 6648cbea31a347bad587cdc1df0d4a574c03d630, tests 37e97c58b4b927f7cf3ce488b1f03addf96e4474. Fresh main 8e5603e445dc5e741cf380cfd0d51f8992b15949 tree e5592dae273fe1ce38581050defd8598038a5e52: all 12 listed original Git pins unchanged from f49c97a, including .gitignore (tree-only, not an execution input). Previous HTTP redirect and chunk framing fixes retained.

Native durable.rs decode explicitly bounds decoded bytes at 768*1024-1024 (785,408 bytes / 767 KiB) and requires canonical base64; file metadata reflects actual bytes. MANAGED-EXECUTION.md, SDK.md, and files.rs pinned unchanged. No native server vulnerability or provider/DB claim.

Actual default public connect with synthetic localhost HTTPServer modeling canonical decode, real native size limit and actual stored-byte receipt. Original baseline 5 test methods ran, one positive control passed; four substantive failing cases (one error, three failing test methods, one subtest failure plus aggregate):
- oversized bytes subclass overriding __len__ to 1 was dispatched and failed at fixture native-size bound (WIRE.PAYLOAD_TOO_LARGE); expected no dispatch and WIRE.BAD_VALUE.
- valid byte subclass with false reported length actually uploaded, receipt matched actual bytes but SDK raised CLIENT.PROTOCOL_ERROR.
- same-length bytes subclass with Python 3.12 PEP 688 __buffer__ override substituted ZZZZ for ABCD (body base64 WlpaWg== instead of QUJDRA==) and caller callbacks ran.
- non-bytes object spoofing __class__ as bytes with __len__/__buffer__ actually uploaded and got receipt, contradicting bytes-only API; bytearray/memoryview/text rejected. Plain/empty/plain subclass/boundary controls passed before correction.

Correction: actual bytes brand via issubclass(type(data), bytes), bytes.__len__ intrinsic bound before copy, bytes.__getitem__(data,slice(None)) returns immutable plain bytes without subclass length, buffer, bytes, indexing, iteration, or spoof callbacks; body and expected receipt share same snapshot. Existing bytes subtype compatibility preserved, no bytearray/memoryview expansion, metadata/HTTP/auth contracts unchanged.

Candidate focused actual 5/5 green; all positive controls, actual request body, bearer and contract checked. Full portable 136/136 (includes focused 5) plus installed-wheel package smoke 1/1, total 137 distinct tests. Python 3.12.16; no native DB, service, external provider, actual storage or pinned release/worker gate claim. No remote mutations or WBS status promotion.

Commands:
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=product/tests:product/python python3 -m unittest -v python_sdk_test.PythonSdkTest python_sdk_test.RequestIdTest python_sdk_test.TransportBoundaryTest python_sdk_test.RetryMetadataTest python_sdk_test.ExtensionAndTokenTest python_sdk_contract_test
UV_OFFLINE=1 UV_NO_BUILD_ISOLATION=1 PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=product/tests:product/python python3 -m unittest -v python_sdk_test.PackageSmokeTest

Raw archive 206,817 bytes SHA256 `410786748431c00a55d7c8908c737d1ec2d89d186ebb5622926de4d31d3a8528`; all twelve original current source/native/document pins independently verified.
