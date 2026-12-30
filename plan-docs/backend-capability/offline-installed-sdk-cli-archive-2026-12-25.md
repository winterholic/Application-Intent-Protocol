# Offline installed SDK consumers and native CLI archive revision switch — 2026-12-25

Reviewed exact current source `fe2d7cc6ebc915dd4726154ee7ab9260c8dbc7ea`. No product or WBS completion change.

## SDK installed consumer tests (APP10 / DX08 / OPS06)

The three clean installed package tests excluded by the earlier portable regression were separately run:
- Actual offline local npm-built/packed SDK tarball installed in a fresh consumer, local mock transport forwarded JWT and reused shared read cache.
- Another fresh installed consumer used strict NodeNext declaration checking; valid typed reads accepted and hidden fields rejected. No source checkout imports.
- Actual fresh isolated Python wheel built with an existing copied cache and installed in a clean venv from a local artifact with no index; package metadata, MIT/README, `py.typed`, read SSE/WS and event WS modules imported outside checkout.

All three passed (TS 2/2 and Python 1/1), zero skips/failures, exit 0. npm 11.21.3 offline, registry loopback and retries disabled; Python 3.12.16, uv 0.13.15 offline, existing cached setuptools 84.2.1, pip no-index. Node 24.24 and TypeScript 7.0.2 existing. No external dependency download, new toolchain, native service, worker or provider. The earlier 566/566 portable suite and new 365/181 strict source regression are separate; these three close the previously excluded local package consumers only.

Source receipt: exact SDK transport/test blobs `53480d1a7259689c50003836a1691cc063ad1e5f`/`f695848bf388ddfccdb8b3896530517387bf80b6`; test sources `484b88a640497b53124773897263e2698b2e69ce`/`2d5cc7c60cb61f750844b6052935456bfdcacb90`. All 949 staged tracked input hashes unchanged before/after, independently recomputed by the supervisor with zero mismatches, and six focused current source pins matched remote. Archived raw source/test receipts `libfile_326efd0d1e588191bd1d780c11f17d35` SHA-256 `abf4e0b55ff944639a8d8389d7ab81886c515b2f18340423e9e08d36761408ab`.

## Actual local CLI archive revision switch (OPS10 / DX08)

Distinct from the previous application-definition upgrade using a single engine binary. At source basis `3b54728f9efdb112be467eaa0433b9b8c2dc72e0`, the actual package archive script `f2876ca967ad4b7f1d0369382ab943dec2d9fa94` and 12 other focused packaging sources were exact. The supervisor compared all 13 to current `fe2d7cc6` and confirmed unchanged pins.

Two retained native Linux x86_64 executables with exact embedded revisions and SHA-256 identities:
- `d0088adde91d7bcf629fe1287ba9f261b3ab5436`: `943990adb92189ec3b8cb8ca149ee5f40028ee693f4e647adb29216eb180bce5`.
- `cd1f3c232e620185a0d6318a6f7f15a67c8586b6`: `0f94d0e738ef6f98ddafe4be3adea7c12bc6cfb8c63c9d1fa166b343eff0d251`.

Actual archive script packed both using exact canonical examples and local development JWT smoke (no credentials retained), created distinct archives, verified external SHA256SUMS prior to extraction, and rejected a one-byte-altered test copy before extraction. The disposable harness used separate outside-checkout install paths and a local symlink/PATH switch old → new → old, preserving exact installed binary identities and both installed files. Actual check/catalog/gen (decimal and safe wire modes) behavior and corresponding catalog/binding outputs stayed byte-identical across revision switch and revert. 54/54 actual checks; supervisor independently reconciled 30/30 raw checks, including both digest records, archived member checks, current version identity, both wire-mode outputs and rollback. All disposable working paths were cleaned.

Both retained binaries report 1.0.0; not a semver release upgrade or actual product updater. They require GLIBC_2.39 on the test host glibc 2.41, exceeding the official 2.34 ceiling; no release build, signing/attestation, OS/architecture matrix, worker/sandbox, DB migration, provider or production certification. No executable archives were published. Final evidence `libfile_4d9ff3589d3481918fa3c875696e8028`, SHA-256 `b06cd79fb67b17169283bcfc486a7f2d9cfef58a9acba73aaac05ca5e085bc8b`.

OPS10, DX08, OPS06 and APP10 remain IN_PROGRESS for the original supported native/managed and independent acceptance gates. No support classification, WBS count, or release decision changes.
