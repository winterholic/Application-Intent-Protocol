# OPS-10 platform matrix, support tiers and Windows policy

2026-12-26. Authority: founder approval of new contracts for the OPS gap items. No public API, wire or fingerprint changes; this is a verification and policy change.

## Problem

OPS-10 asks for fresh install, upgrade, a sandbox and dependency matrix, and a support policy that separates tiers. Before this change the claims were spread over INSTALL.md, SUPPORT.md and `release.yml`, proven only on one Linux x86_64 runner plus a macOS sandbox workflow, and nothing checked the documents against the build matrix. Windows was "not supported" in a table cell without a statement of why or when that could change.

## Decision

1. `product/platform-matrix.json` is the single declared source: four `ci-proven` targets (Linux x86_64 and arm64 on glibc 2.34 or later, macOS arm64 and x86_64), each with runner, sandbox backend, dependency rows and named proof jobs, plus an `unsupported` tier that holds Windows with reason, revisit condition and the demand review.
2. A target is supported only while its own runner passes: `platform-matrix.test.mjs` (matrix equals the release build matrix, the CI runners, INSTALL.md and SUPPORT.md; the host is a declared target with working node, psql and sandbox; a service configured with workers and a PATH without `bwrap` or `sandbox-exec` refuses to start instead of running unisolated), `platform-install-upgrade.test.mjs` (fresh install, authenticated write and read, upgrade by acknowledged digest, wrong digest refused, old definition refused with `SCHEMA_MISMATCH`, restore from the pre-upgrade dump) and `upgrade-drill.mjs` with the release gate's pinned baseline binary as the old side and the current build as the new side. The `platform-matrix` job of `ops-gaps.yml` runs all of that on `ubuntu-24.04`, `ubuntu-24.04-arm`, `macos-15` and `macos-15-intel`.
3. Windows stays unsupported. The reason is a missing implementation, not a missing test: worker isolation exists only as Bubblewrap and Seatbelt. WSL2 running the Linux binary is not a Windows port and is not verified. The tier changes only by a founder decision that names a Windows isolation design and adds a Windows runner passing the same checks; interest alone does not change it.
4. Containers: no public image (unchanged). The app image built from the packaged Dockerfile remains covered by `app-packages.yml` on Linux.

## Alternatives considered

- Add a Windows runner that only runs `aip service check`: it would let a document claim Windows support without worker isolation, the actual product risk. Rejected.
- Treat the baseline build as optional: the engine upgrade (new binary on an old schema) is the part a same-binary test cannot prove, so each target builds the pinned baseline. The cost is one more debug build per target.
- Container-only support for Linux distributions with older glibc: not tested here, left as in INSTALL.md.

## Compatibility and security

No runtime change. The refusal test pins a fail-closed property: a worker-enabled service never listens when its sandbox executable is missing.

## Limits

The matrix proves the debug build on hosted runners, not the release archive (`release.yml` builds that and checks its glibc floor). Linux distributions other than Ubuntu 24.04 and package-manager installs are not exercised. The baseline is a pinned commit, not a published release, because none exists yet.
