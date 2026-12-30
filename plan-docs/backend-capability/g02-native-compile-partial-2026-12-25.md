# AIP G02 compile preflight, bounded native run (2026-12-25 KST)

User-approved exact source checkout `78940c08edbad1d0f3b8562f43f518e45842f1bf` tree `29bf664f6bd2210ad955933ad62407539a01f13e`. Latest at launch `39f7d0e43f5011f92b83fb2f0558205370b222fa` differs only one OPS05 evidence document; no runtime source or dependency difference. Actual full commit/remote hash reconstruction and portable evidence previously packaged separately. Clean source after compile, exact HEAD/tree unchanged, no tracked diff.

Official Cargo/Rust 1.98.1, rustfmt 1.9.0. Two jobs. Copied Rust cache and target into isolated checkout to avoid shared binary mutation. Synthetic explicit loopback compile-only database/admin DSNs, not real DB. No native DB started, no runtime tests. Initial invocation had missing rustfmt dynamic library loader path; exact raw setup failure preserved and interrupted (130), then corrected official path without source edits, actual rustfmt version verified.

Actual unmodified canonical `bash tools/verify-contract-preflight.sh compile` ran 1500 seconds with TERM and 15-second kill-after bound, session finished 124 (timeout) at 12:22:42 KST. It did not print a whole-script pass; no WBS promotion.

17 definitive PASS stages:
- root formatting and all seven independent engine formatting stages (8 total)
- root workspace all-target compile, PoC runtime all-target compile, MySQL product all-target compile, crypto all-feature all-target compile
- standalone spike-v1-fixture, spike-v2-read, spike-v3-write, spike-v4-worker, spike-v5-sdk all-target checks.

One failed stage: external broker all-target compile exited 101, rdkafka-sys could not invoke missing cmake (No such file / os error 2). No Rust product diagnostic observed in that stage. Official pinned Kitware CMake 3.31.6 package subsequently downloaded to isolated workspace, SHA256 verified against PyPI release metadata, installed to local prefix, binary --version actual success. It is now discoverable by explicitly prepending local binary directory, but external broker has not been retried. No system install.

One started stage without result: standalone spike-v6-transport, reached right before 1500-second cap and terminated without exit evidence. Two stages not started: spike-v11-dev-checks all-target and prototype CLI test compile.

Remaining exact checked-in commands in resume script: external broker with repaired CMake, standalone v6, v11 and prototype. Resume not run: CPU released to separately prioritized OPS03 candidate. No repeat of 17 green stages; no fake canonical total PASS. All-target compile evidence != runtime adapter/worker/DB/release certification. No code mutation or remote push.

Root independently verified raw archive SHA-256 `820c086c52316984563502072a38fb616244517b1bcae9995bb01095d0aa187b` (101,707 bytes). Official WBS remains 32/126 and RELEASE_BLOCKED; this is exact executed subset evidence, not canonical whole-script success.
