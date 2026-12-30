# Formal product packaging input inventory — 2026-12-31 KST

Scope ARCH-01/02, CLEAN-03, OPS-04, RC-04: scoped package provenance and reproducibility, not native build provenance or release acceptance.

Baseline cf21e82808de2b25dd5ce77d782d8985b5535400. The service defaults contract JSON is an actual Rust include_str! input but the default package source collector previously ignored JSON files under src. It was also absent from the required formal input registry used by both packagers. Both modern and extensionless Cargo config filenames affect build settings; the default package omitted both and the application package omitted the extensionless form. Optional crate-local build scripts and standalone lockfiles outside src and supported nested data inputs were not tracked by the default collector.

Implementation: add the service-defaults-v1.json to the shared mandatory formal registry; extend default inventory to optional crate-local build.rs/Cargo.lock, .cargo configuration, JSON/AIP/TOML/lock/YAML inputs in its existing source roots. App collector also tracks .cargo/config. Before/after inventory comparison, required-file refusal, cleanup, historical optional-group behavior, existing package/SDK identity checks and shipped file layout remain. No auth, runtime defaults, fingerprint, DSL, publish or CI trigger change.

Actual disposable Linux checkout, Node 24.24.0 and pinned npm toolchain:
- Baseline with seven new default-packager tests: 0/7 pass, all seven fail as expected. Log SHA256 8086a6efd2cc1aa7ff383b0a3e5037154ca326ee9304a47b56adbf03b7e6f49a.
- Baseline with four new app Cargo config cases: 2/4 pass, both extensionless config cases fail.
- Candidate git diff --check passes. `node --experimental-strip-types --test --test-concurrency=2 product/tests/{package-boundaries,app-package,sdk-package,wire-error-retry-parity}.test.mjs`: 242/242 pass, 0 fail, 0 skipped. Log SHA256 9a57f1d0cb5b2189b46431275fd015b2919ec0add34af138fc138f6c0b52c261. Includes real SDK build/pack/install checks and controlled binary/build fixtures; not a native CLI build. New app required-source registry cases cover presence, mutation and removal of the embedded defaults file.

No full native Rust, DB, external provider, clean independent product launch, full hosted RC, checklist promotion or release claim. Default package checksum inventory still does not establish that a prebuilt CLI was compiled from those source bytes. RELEASE_BLOCKED remains.
