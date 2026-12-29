# Main-specific Python HTTP post-header body interruption regression

Exact main base `af496b008a37392ba64cc364f139e3e281efea24` tree `67043292865725f093d175fb9085918b56703cbf`; exact code candidate `034918c2d78f2c4da2c2ff1c0efe4404f48b424c` tree `010d2a7e5b6b5274b3830144524603fe53c20a00`. 8/8 exact main original file hashes verified (7 Python SDK package files and test module). Main/runtime candidate same blob as stage. Main test original differs solely in three existing generator fixture paths (`spikes/spike-v6-transport` instead of stage `crates/aip-transport`); all three preserved. Main infrastructure neighboring SDK blob preserved including legacy module path. Exact candidate two file blobs verified locally.

Actual focused real local HTTP baseline (3 new tests, no external server): ordinary read timeout raw TimeoutError instead of existing typed CLIENT.NETWORK_ERROR (1 error); pending write had no header request ID (1 failure); existing event retry/reset control already correct (1 pass). Candidate maps only OSError during response body read to existing correlated network error, retaining original pre-header and framing behavior, body/size bounds, no new retry or authorization semantics. Actual timeout partial body with valid headers, reset control, normal read, pending write same key/body explicit replay, opaque event cursor retry and actual final terminal refusal. No claim reset was previously broken.

Actual candidate exact main source-local test command:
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
Actual 154/154 PASS (~3.17s, Python 3.12). GeneratedSdkTest and PackageSmokeTest (4 environment-dependent tests) explicitly not run on exact old-main candidate; current-source CLI/package environment unavailable. No full SDK/native DB/provider/RC claim; no gate/approval/checklist or feature change.

Exact modified paths:
- `product/python/aip_sdk/__init__.py` `b879ebfeea15014c6ff787df00ba89ea433cd882`
- `product/tests/python_sdk_test.py` `b1f0b7517e63ad589508add6fc6da3454962fe2a`
