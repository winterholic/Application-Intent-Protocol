# HTTP-03 / SDK-02 post-header response body interruption correlation

Stage base `0ccb5503af2963173cf2157508867561f38343d9` tree `a7cfce482c477c6081963c5facdd0417a37f8d89`; exact runtime/test candidate `d86096464e548a210a42de195c7f609966ef6add` tree `5275e4f3a6ff9dd94de5f48d449c57d95fbc6e2d`. Existing network-error taxonomy, diagnostics and pending-write safety only; no auth, public wire, timeout-policy, retry policy, gate/checklist or release change.

Current Python urllib reads response bodies after independently validating the HTTP response request ID. Truncated fixed-length/chunked framing already uses CLIENT.NETWORK_ERROR with correlated ID, but socket TimeoutError/OSError thrown specifically during response.read escaped as a raw Python exception. Actual local HTTP peer sends valid headers and partial body, then holds until client's timeout. Exact baseline: ordinary read got raw TimeoutError (new test error); pending write stayed uncertain but lost real request ID (new test failure). Actual reset/early-close control accepted existing network category; event retry succeeded with same cursor. This does not claim reset was previously broken.

Candidate catches only OSError raised inside body read, returns existing CLIENT.NETWORK_ERROR with actual validated header identity. Pre-header connection handling, explicit terminal server errors, framing bounds, no-body and redirect rules remain unchanged. Write still unsettled with same key and payload, no new retry; explicit same-key replay returns recovered receipt and clears pending. Event watch retries same opaque cursor without partial result, then normal page and explicit terminal WIRE.CURSOR_EXPIRED. Actual body stall 0.5s for robustness, actual reset/partial body and successful controls, isolated synthetic loopback only. Existing tests and source path retained.

Exact source-local SDK package 7/7 plus exact original test file hash verified; two candidate blobs verified locally. Final focused baseline (3 new tests) 1 error +1 failure +1 pass. Full attempted module before final timeout-duration adjustment: 158 tests, 154 succeeded and 4 environment errors (three GeneratedSdkTest CLI generation cases unavailable cargo/actual current CLI; one PackageSmokeTest clean package build failed in environmental source/tooling setup). No claim those ran to acceptance. Final exact 154/154 source-local (only excluded classes GeneratedSdkTest and PackageSmokeTest) with `-W error::ResourceWarning`, Python 3.12. Final candidate fixture changes only deliberate timeout length 0.15→0.5 seconds, focused baseline repeated and full source-local candidate run after that adjustment.

Reproducible final scope:
```
python3 -W error::ResourceWarning - <<'PY'
import unittest
import product.tests.python_sdk_test as module
loader=unittest.TestLoader()
excluded={"GeneratedSdkTest","PackageSmokeTest"}
suite=unittest.TestSuite(loader.loadTestsFromTestCase(c) for k,c in vars(module).items()
    if isinstance(c,type) and issubclass(c,unittest.TestCase) and c.__module__==module.__name__ and k not in excluded)
r=unittest.TextTestRunner(verbosity=1).run(suite)
raise SystemExit(not r.wasSuccessful())
PY
```

Native Rust/DB, package current generated binding and full RC not demonstrated; no SDK-DONE claim.

Changed exact paths:
- `product/python/aip_sdk/__init__.py` `b879ebfeea15014c6ff787df00ba89ea433cd882`
- `product/tests/python_sdk_test.py` `4ec2c3d18438b53c9e1b1b15a3233b8a66efffd9`
