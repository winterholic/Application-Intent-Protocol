# DX-08 isolated Python distribution acceptance — 2026-12-25

Exact clean sparse source `4442c1199f9eb5962a41358ec45f7a1eff71bef5`, tree `3f9fe2e1b8cf428bbfc813d4ebf13cb42f92bd94`, all six `product/python` Git blobs independently verified.

Actual wheel build via official local pip/setuptools backend with no index and no build isolation: succeeded. A clean virtual environment outside the repository installed the wheel with `--no-index --no-deps`. Actual checks passed: distribution name/version, MIT metadata, typed marker, exact source contents, all six RECORD hashes, imported module path outside checkout, injected read, pending same-key recovery, and invalid custom sequence rejected without dispatch.

Wheel size 23,634 bytes, SHA256 `62679d2d377a379a9bef3a881c385d67a935d3d474919dd260308e82d649d228`. Exact source plus wheel and verification recipe receipt archive 32,781 bytes SHA256 `6b5c987c043dadc12d9f7815ab539b70cacd827ee6b31254876b691ddbeee1d0`.

The standalone docs build-script argument check passed 1/1. Full wheel+sdist script was not run (local Python `build` module unavailable); the direct official pip wheel build above was actual. TypeScript lock static inspection confirmed 38 resolved official npm entries with integrity, no installed TS package or live service claim. The isolated Python client checks used an injected transport; the native live service and moved full artifact/installed SDK workflow are separate next gates. Previous c1842 native service and docs evidence remains valid for that exact source, not this wheel's live service test.

No publishing, production database, external provider, spending or WBS DONE promotion. Independent human verification also remains pending.
