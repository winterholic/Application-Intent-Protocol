# RT-06 convert module, implementation evidence (extension)

Commit b8f255c8. Decision: [RT-06 decision](../decisions/RT-06-convert-module-2026-12-26-claude.md). Module docs:
`product/modules/README.md` (Convert module).

Files: `product/modules/convert/aip-convert.mjs`, `product/modules/convert/aip_convert.py` (`MODULE_ABI` `aip-convert/2`),
tests `product/modules/tests/convert.test.mjs`, `product/modules/tests/test_convert.py`, fixtures and generator
`product/modules/tests/fixtures/convert/` (`make_fixtures.py`, `check_references.py`, `expected.json`), live test
`spikes/spike-v6-transport/tests/job_convert_module.rs` with `tests/fixtures/convert-module*`.

How the decoders were proved (not just "they run"): for JPEG and WebP the expected RGBA SHA-256 is what libjpeg-turbo 3.2.0
`djpeg` and libwebp 1.6.0 `dwebp` produce for the same file, so a decoder that differs by one level in one pixel fails. 22 JPEG
and 13 lossless WebP files were compared during development (0 differing bytes in Node and Python); the committed subset covers
every WebP transform, all 14 predictor modes, color cache, meta prefix codes and LZ77, all common chroma samplings and
progressive scans. GIF expectations come from the pixel arrays of an independent LZW encoder. PDF text and counts are known by
construction.

Local verification:

- `node --test product/modules/tests/convert.test.mjs`: pass 16, fail 0.
- `python3 -m unittest product/modules/tests/test_convert.py`: Ran 9 tests, OK.
- `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --test job_convert_module`: 1 passed (22.69s).
- `python3 product/modules/tests/fixtures/convert/check_references.py`: 20 fixtures checked, 0 different.

Defects found and fixed while writing the tests: Python `_INTEGER` regex used `$` (matches before a trailing newline) and let
`"12\n"` through while Node refused it; a Python closure variable was shadowed by a later loop variable and broke progressive scans.

Linux CI: `worker-jobs-linux.yml` step "RT-06 convert module ..." additionally installs `libjpeg-turbo-progs` and `webp` and runs
`check_references.py`, so the expected pixels are re-derived by the Ubuntu builds of libjpeg and libwebp.

Residuals: lossy and animated WebP, animated GIF after frame one, CMYK and arithmetic JPEG, composite PDF fonts without
ToUnicode, encrypted PDF, OCR.
