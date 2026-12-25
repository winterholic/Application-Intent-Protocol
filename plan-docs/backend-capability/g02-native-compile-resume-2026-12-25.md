# AIP G02 resumed native compile evidence, 2026-12-25 KST

Exact local clean checkout 78940c08edbad1d0f3b8562f43f518e45842f1bf/tree29bf664f6bd2210ad955933ad62407539a01f13e. Prior signed/digest-verified setup receipt fully preserved. Shared mount disappeared after interruption; exact official Rust manifest and Rust1.98.1 cargo/rustc/std components downloaded again, prior hashes verified, scratch-local install. Existing official CMake3.31.6 isolated binary reused. Two jobs, incremental disabled to retain disk headroom, synthetic compile-only loopback DSN, no PG/worker/provider runtime. Existing `compile-resume-NOT-RUN.sh` commands unchanged, amended only vanished toolchain path, explicit version/headroom and own-process watchdog; captured exit status 0 and exact clean HEAD/tree before/after.

Actual PASS 4/4:
- external broker all-target compile: 1m35s, actual Kafka/AMQP/NATS/etc dependencies compiled; previous environment missing cmake failure recovered, no product diagnostic.
- standalone v6-transport all-target compile: 1m02s.
- standalone v11-dev-checks all-target compile: 6.35s.
- prototype CLI test compile: 32.02s.

Previous 17 individual actual green stages in `libfile_58544e0518a081918f8da59df72f5310`, exact same source. Together actual 21 canonical individual compile/format stages PASS across different bounded runs. Earlier initial dynamic loader error and broker missing cmake preserved. Not a single canonical whole-script exit-0 run, not runtime tests or release/WBS certification. No source or original shared binary mutation, no remote writes. Heavy CPU released. Original exact portable receipt separate `libfile_8046253dc9a48191b03be6577c52385d`.

Root verified exact actual raw archive SHA-256 `dcef0366638f2a435fcb57437349e905100aa36e8d272d5e0e84e69ad2a6f1eb` (8,115 bytes). Current product now includes separately native-tested bounded OPS03; this exact historical compile matrix is not a fresh all-target rebuild of the new product.
