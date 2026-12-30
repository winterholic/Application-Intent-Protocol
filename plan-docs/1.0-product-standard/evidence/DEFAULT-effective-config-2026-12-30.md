# Typed service defaults and effective configuration provenance — 2026-12-30

Implementation checkpoint for DEFAULT-01, DEFAULT-03 and the existing-policy inheritance part of DEFAULT-02. No release acceptance or checklist promotion. Base 419b770cc11048c40b227c5ff1fa836e8ae6e354; implementation 8d6c19317c77a9d58278dbfde1f1673f9a80d7f2, job policy partial defaults f33d7fe6a35674664f8d25bd6b1b236f211d2790, preflight test 35bd0a979639273891734006ee1e85cd6bc51263, formatted candidate 7deb5afd93ee0c679330e3c7b694715f355152e2 (tree 8c8717cc91e3d57e3ee87590df11b000a1a16046).

## Actual product behavior

- Service DB pool and realtime defaults now derive from the transport runtime defaults; shared resource-limit resolution and realtime conversion are used by runtime assembly and the offline report. Existing numeric defaults and wire mode remain unchanged.
- The existing enabled rate-limit object now permits partial overrides of limit/window_ms; omitted members inherit 600/60000, empty object enables those defaults, explicit null still disables the limiter. Wrong member nulls, unknown/duplicate typed fields and invalid bounds remain rejected. No generic deep merge or security-policy weakening.
- Existing job policy entries inherit the common durable JobPolicy defaults (3 attempts, retry_uncaught false) for omitted fields. Operation identity remains required; duplicate operations remain errors, as do unknown fields, field nulls and invalid attempt counts. Existing effect and retry semantics are unchanged.
- Offline preflight adds an additive effectiveConfig document (aip-effective-config/1) for successfully loaded configurations. It reads the same original bounded source as typed parsing and validation, rather than reading the file twice. Reports per-field source/default/explicit/explicit-null and derived capacity, with section origin and indexed job-policy overrides. This is deliberately an allowlist, not serialization of Config or raw config. No arbitrary pool/operation names, credentials, paths, URL, environment names or values are emitted by this subdocument. The rest of preflight keeps its original checks and diagnostic contract.
- Documentation records null/partial/replace semantics and the distinction between static interpretation and service readiness.

## Executed verification

Disposable Linux Vercel sandbox, Rust 1.101.0, C toolchain, locked dependencies.
- 8d6c193: cargo check --locked -p aip-cli --features mysql passed; AIP_TEST_NO_DB=1 cargo test --locked -p aip-service --lib effective_config::tests passed 8/8.
- 35bd0a9: AIP_TEST_NO_DB=1 cargo test --locked -p aip-service --lib effective_config::tests passed 11/11 (including actual preflight::run report, omitted/invalid config, partial inheritance, null, limits, redaction, conflict controls). managed_config_tests 41/41; triggers:: 5/5. Total 57 distinct tests, no skipped in these runs. cargo check --locked -p aip-cli --features mysql passed.
- Final formatted 7deb5afd93ee0c679330e3c7b694715f355152e2: sandbox clean checkout, exact tree match; pinned rustfmt on changed files and git diff --cached --check passed; effective_config::tests rerun 11/11 (not counted twice).
- Initial sandbox source clone failed; fresh disposable sandbox plus explicit clone succeeded and exact main/tree was verified. Native toolchain install completed despite missing ready marker, confirmed cc/cmake and successful native compilation. No validation guard weakened.

## Remaining and design boundaries

UX: existing service configuration can specify only the operational rate/retry fields it intends to override; preflight exposes selected effective values and their origins without hand-calculating capacity. This is not complete DEFAULT-01–04 acceptance. General named-policy reuse across resources/actions, formal composition/conflict model across all authoring surfaces, versioned default compatibility and independent domain benchmarks remain. The auth provisioning omitted-vs-empty discrepancy is intentionally not changed: nested default activation/identity/verification behavior requires a separate owner-approved authorization policy decision. EffectiveConfig is a bounded static allowlist, not a complete config dump, runtime readiness check or secret inspector. No live database run, full release/RC, or actual CLI executable invocation in this increment; preflight entrypoint exercised directly as a Rust test. No release, CI trigger, DSL fingerprint or migration changes. Checklist remains RELEASE_BLOCKED.
