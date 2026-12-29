# Python SDK offline distribution name and installed artifact proof (2026-12-29)

Scope: SDK/DX existing packaging semantics only. Stage base `b6fa7b298d80915348ad62813cdc31ebd1da36a5`, exact candidate code `8129f4623e175eefe72af10cc7d0d9aa13cded65` tree `bcff4816284de3c140f6ccdb142e035ac9b138f9`. No registry publish, release, gate/checklist status change, new wire or SDK runtime behavior.

## Before and after

The documented existing AIP_PYPI_PACKAGE override is read by product/tools/version.mjs and wheelFileName but scripts/build-python.sh previously copied unchanged pyproject and README. In the copied exact baseline source, actual setuptools 84.2.1 build backend with AIP_PYPI_PACKAGE=Neutral.Probe_SDK produced application_intent_protocol_sdk-1.0.0-py3-none-any.whl and application_intent_protocol_sdk-1.0.0.tar.gz; the expected neutral_probe_sdk-1.0.0-py3-none-any.whl did not exist. The current pinned source closure (18 files) matched all Git blob SHA-1 values before modification. This is direct backend proof, not an executed baseline build frontend.

Candidate prepares only the existing copied build tree through scripts/prepare-python-package.py, honors explicitly selected valid distribution name, derives normalized wheel filename from copied version metadata, renders local install instructions and keeps fixed import aip_sdk. Source pyproject, version constants, release config/approval and release version checker remain unchanged. Invalid distribution fails before metadata mutation or artifact production.

## Actual validation

Node v24.24.0, Python 3.12, setuptools 84.2.1. Command: `node --test --test-reporter=spec product/tests/python-build-script.test.mjs`. Actual 4 PASS, 0 FAIL, 1 SKIP (~9s). Actual argument rejection and copied source invalid/positive name tests; two separate real Python setuptools build_backend subprocesses for wheel and sdist, default and mixed-case/separator override. Both wheels successfully installed in separate fresh Python venvs with pip --no-index --no-deps; exact selected distribution name/version, no external dependencies, fixed installed module import path and SDK protocol/version, py.typed/license and wheel+sdist README metadata reference actual wheel file, original source manifest/readme unchanged. The helper uses only standard library. Existing optional frontend --no-isolation test was explicitly skipped because Python build is absent. Official retrieval attempt (pip download build mypy==2.4.0, no registry publish) failed with no matching build distribution available. Full python -m build path, actual source-generated consumer mypy/pyright strict, release RC and provider/runtime tests are NOT_RUN. No claim of those outcomes.

Exact modified paths/blobs:
- `scripts/prepare-python-package.py` `5273daf76ed8256ff3bd91d91f411c793db37226`
- `scripts/build-python.sh` `1ef8a5f3469cdd266262cb78877b2ed4dc635685`
- `product/python/README.md` `9de34ddac04c3c6fe7c108fcc4ce7cf3b27e0fbd`
- `product/INSTALL.md` `18edf1647d456fca5c6b1d10cdc135ecdf4adaae`
- `product/tests/python-build-script.test.mjs` `1f9f01d8ce3229de1b01ae5acf64b47a1283e5c7`

This evidence supports only the existing configured local artifact correctness; do not infer formal release eligibility.
