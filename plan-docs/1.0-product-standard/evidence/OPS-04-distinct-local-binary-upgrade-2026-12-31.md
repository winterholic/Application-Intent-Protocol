# OPS-04 / OPS-10 — distinct local candidate binaries upgrade and restore (2026-12-31)

Scope: actual ordinary PostgreSQL installation, reviewed schema migration, replay, rollback and old-binary re-admission across two distinct actual built executables. This is a manual independent local proof, **not** an official published prior release, release-profile package upgrade, full Worker/job drill, platform matrix, hosted RC or release. No public contract, permission, product runtime, existing test selector or acceptance status changes.

Exact fixture source main ca8b37237185837f739782d7d80bc3a2683fa068 tree3a8718538355daab2315281340aa9a9c642f2d44. Final manual-only test source blob2a47802eb31856aede71d2bd59b2ca5d35837b11. Pretest private commit267b5da1971424d88b626220a99dc9423e705bb6 (initial top-level blob089def3bb0db32b1ac4a05bbfb46225f54a1a1fa). The initial actual 2/2 proof was relocated to product/tests/manual/ after audit of the existing documented top-level product/tests/*.test.mjs glob. Only import paths differ; final exact relocated proof rerun in full. The existing documented broad glob does not include the explicit-input manual fixture, so no prior invocation is broken.

- Old actual linked Linux debug/default binary from clean f6aeb568cf3f6b60a9537416946e57b3c63b1e53 treec84af48e9c3eac0719ed4ecb01e6e03de90b92ac, SHA256 7f79ba7c12996d01554a60ba958d8bd2cf774f79766c4256413a75574c900541.
- New actual linked Linux debug/default binary from composite4b84ce38ab7423b76ac090177372580975141bb0 tree423f6ac510be803dc70f86664120641fb9cfabc7, SHA256 04fe694a3a866c6e786f47e2a9a1c601410b705c5de532db130511c5ba9aa6d2. Both actual aip 1.0.0, pinned Rust/Cargo1.101.0; same version number not evidence of different published releases. New actual runtime includes the bounded Decimal adoption and opt-in sidecar output guard.
- Actual PostgreSQL17.12 server, psql and pg_dump (official PGDG verified recovery), Node24.24.0, Python3.12.16, separate disposable loopback test database. Test requires explicitly distinct absolute old/new executable locations and distinct SHA256 contents. Actual same-executable negative invocation failed before fixture import with "must be two separate executables", log SHA256 a08e00487c1265e90d23be02300cd56d68460acf126010c7098569ebf7b8d930.

## Manual reproduction

With both independently built/verified local binaries, a dedicated isolated database configured using the normal AIP_TEST_DATABASE_URL/AIP_TEST_ADMIN_URL test procedure in product/VALIDATION.md, run:

```sh
AIP_OLD_BIN=/absolute/old/aip AIP_BIN=/absolute/new/aip node --test --test-concurrency=1 product/tests/manual/ordinary-two-binary-upgrade-native.test.mjs
```

This separate manual fixture does not replace any mandatory workflow, and missing/same binary input fails rather than claiming a pass.

## Actual results

**2/2 PASS**, decimal and safe ID wire, zero fail/skip, 4.963s. Exact final relocated native raw log SHA256 2811596013b041e812ec1872df1f35fe4fa08a57b567b55bf399762872942cae. Initial exact top-level run also 2/2 (4.553s, raw SHA256 cd18ef3f8a2a3d5e36baec34037235c876dda9e5da28f19028ba1b912321e447), not double-counted. Test used a neutral calibration ledger. Actual old executable checks/gens/inits/binds/serves and generated TS SDK confirms an ordinary row, then old service stopped. Actual pg_dump includes both test-owned business and infrastructure schemas.

For each wire:
1. Old physical state [[11,24,true],[12,63,false]], one before-upgrade idempotency key and one audit. The new executable produces reviewed migration for nullable annotation plus exposed annotation transition. Wrong digest refused, physical structure and rows remain exact.
2. New binary applies reviewed digest, column is added, previous data/key/audit retained. New generated TS/Python binding fingerprints equal for this wire and differ from old binding. Actual new service and TS SDK replay the pre-upgrade key, mutate annotation on row12, read new physical rows [[11,24,true,null],[12,63,false,"reference verified"]]; actual generated Python helper reads the same SQL state. Exactly two journal keys and two audit rows. Old executable with old definition refuses migrated schema SCHEMA_MISMATCH without physical mutation.
3. Actual pg_dump restored through psql with ON_ERROR_STOP; annotation column and after-upgrade mutation/receipt/audit disappear, old physical state and pre-upgrade receipt/audit preserved. Old executable restarts, old generated TS binding reads exact old rows and replays original key, no further mutation.
4. Final test-owned business/infrastructure namespace count 0; local cluster stopped and removed.

Both old/new physical ABI behavior and ordinary upgrade/restore were actually exercised, not just two definitions on one binary. The existing full previous-published-release upgrade-drill.mjs (Worker/jobs appropriately required), release package and platform matrix remain untouched and NOT_RUN here. Full SDK/OPS/RC criteria and RELEASE_BLOCKED remain.
