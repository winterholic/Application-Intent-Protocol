# Shared OAuth provider configuration policy — 2026-12-30

AUTH-05, DEFAULT-01/03, ARCH-03 incremental checkpoint. Base 27cbdc27a9838a100a5c77cc744602e0938c01e4; tested candidate 02d1a2fc1fcb5adf3f4fb7651ea1be0719993dba, tree b5bf3d480a3a6abf81b1214b17e09e8321374fba.

## Changes

- Service configuration and runtime construction now use the same pure ProviderPolicy checks for provider names, scopes, browser destinations, flow lifetime, timeout and DNS refresh interval. Existing destination resolution and network vetting remain in the runtime. Existing redirect URI query support is preserved.
- Runtime OAuth and OIDC defaults are reused by service deserialization. OIDC issuer and time policy share a single validation function. DataKey identity metadata admission is reusable without loading secret material; duplicate active/previous key identities and duplicate provider names are refused before startup I/O.
- The common service configuration validator invokes OAuth shape validation. Field-level diagnostic messages identify configuration positions rather than arbitrary provider names. No wire schema, new provider/authentication mode, claim semantics, key material, or stored frame format changed.

## Evidence

Disposable isolated Linux sandbox, Rust 1.101.0, locked dependencies. Exact clean candidate tree above.

- cargo test --locked -p aip-service --lib user_oauth_config::policy_tests: 3/3 passed.
- cargo test --locked -p aip-execution --lib user_oauth::: 15/15 passed (controlled local provider and OIDC fixtures).
- cargo test --locked -p aip-crypto --lib cell::: 3/3 passed.
- cargo check --locked -p aip-cli --features mysql: passed.
- 21 distinct scoped tests. These are not production provider, browser/SDK, or live database acceptance tests.

## Boundaries

No new machine principal/API-key authentication model, external IdP login provider abstraction, live PostgreSQL/MySQL OAuth storage acceptance, or full RC. User OAuth account linking is not an alternative login mechanism. Existing outbound client-credentials capability was not extended. No UX maturity, checklist or release promotion claimed. No production changes.
