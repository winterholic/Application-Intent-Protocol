# HTTP-11 / JOB-07 / OPS-06 Python redirect envelope refusal

Stack base: 77f2e8ad8794bbb64a8a9659f36002631d98c836 plus separately verified RT-02 Python incomplete chunk-framing candidate (base SDK Git blob fde73e965701216f7b3b58629f86e150e5a0a828, test b0e01d732ae388843eed5be810397db94a561f50). Final candidate Git blobs 3c5708bf2fbbc30ab66a9073a45f3dffccd33084 and 408cb14f684d8ea309cfe065273d6c9b7ce4dfed respectively.
Python 3.12.16 actual local synthetic HTTPServer, actual default urllib transport, no production, real users, database or external provider.

Baseline: both added tests failed, five explicit redirect status subtests (301,302,303,307,308) plus one write false-settlement assertion. AIP never redirects API calls; urllib already refuses following redirects, but baseline HTTPError branch parses redirect bodies as ordinary JSON. Synthetic success-shaped JSON accepted as event page and a 307 success-shaped body settled a standalone write key without any actual write outcome. The existing target-follow prohibition was not broken; this is distinct body/outcome validation.

Fix: reject 300 <= HTTPError.code < 400 before reading the body, using CLIENT.PROTOCOL_ERROR with independently validated safe response request ID. Preserve existing no-redirect opener, response closure, all ordinary nonredirect HTTP AIP error envelopes, no credential transfer, previous incomplete chunk handling, write retry/pending reconciliation. Test checks five standard redirects refuse, valid complete page accepted afterwards, no GET or rogue POST target requests, same cursor, token and fingerprint on original requests. Redirect success and rejection both leave the original write key pending, and identical legitimate replay settles. Prior cross-origin sink test included to ensure bearer token not forwarded.

Actual full portable suite 131/131, including 10/10 transport boundary checks; installed-wheel package smoke 1/1 via UV_OFFLINE=1 UV_NO_BUILD_ISOLATION=1. 132 distinct pass; do not sum transport subset. No native generator, DB, worker, external provider or full release gate claim. No WBS promotion.

Commands from isolated checkout:
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=product/tests:product/python python3 -m unittest -v python_sdk_test.TransportBoundaryTest
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=product/tests:product/python python3 -m unittest -v python_sdk_test.PythonSdkTest python_sdk_test.RequestIdTest python_sdk_test.TransportBoundaryTest python_sdk_test.RetryMetadataTest python_sdk_test.ExtensionAndTokenTest python_sdk_contract_test
UV_OFFLINE=1 UV_NO_BUILD_ISOLATION=1 PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=product/tests:product/python python3 -m unittest -v python_sdk_test.PackageSmokeTest

Raw archived source/diffs/actual baseline and candidate logs 107,120 bytes SHA256 `6a7a2aa79048f6867a05f281a31aefb40f19055e50d0037b16321e362917bf93`.
