# Shared principal and access-token lifecycle — 2026-12-30

AUTH-01/02/03, ARCH-03 incremental checkpoint. Base 89a3ccdaf55fee083938d9211a356ae1e5e98d26; exact verified candidate f36c7833667faa197d1af1ff90aeeadba0d2a4c7, tree 9cc7b8d9048f220c831c6e8afff3b740e072a796.

## Scope

- One structural principal contract and binding/identity comparison for durable grants, session construction, PostgreSQL durable guards, and MySQL account/durable-job checks. Existing revocation-floor equality, enabled state, actor and exact subject/issuer comparison remain required. Provider-specific constraints and transaction locks remain where previously enforced.
- Issuer and verifier share the access-token subject domain and existing maximum lifetime (900 seconds). Time arithmetic is checked; session remaining duration saturates safely. No new auth provider, permissions, credentials, token claims, provisioning defaults, database migration or public wire contract.
- Five new unit tests cover principal structure, binding equality, lifetime arithmetic and access-token domain. Existing authentication and transport tests remain.

## Verification

Disposable isolated Linux sandboxes, pinned Rust 1.101.0 and locked dependencies. Exact candidate tree above. First sandbox product check `cargo check --locked -p aip-cli --features mysql` succeeded; full authentication test initially could not compile without explicit PostgreSQL DSNs. A dedicated loopback PostgreSQL fixture was used instead of weakening the test guard. That sandbox expired before final results could be collected, so the exact candidate was checked out again in a new sandbox.

- PostgreSQL 18.7 (Ubuntu package), dedicated test database and explicit scoped DSNs; not the target PostgreSQL 17 release fixture.
- `cargo test --locked -p aip-auth --lib`: 35/35 passed, including controlled IdP/JWKS/TLS tests and access-token profile tests.
- `cargo test --locked -p aip-auth --test durable`: 2/2 passed with PostgreSQL.
- `cargo test --locked --manifest-path spikes/spike-v6-transport/Cargo.toml --lib lifecycle_tests`: 9/9 passed (three new auth lifecycle tests and six existing realtime lifecycle tests; 226 filtered out).
- Total 46 distinct scoped tests. Clean checkout, exact tree, whitespace diff check against base confirmed in first sandbox.

## Remaining boundaries

No live MySQL/MariaDB authentication run, PostgreSQL 17 fixture, browser/SDK login flow, complete session rotation/recovery acceptance, machine authentication or full RC verification in this increment. This work reduces duplicate framework internals rather than introducing a new app-authored capability. No UX maturity, checklist or release promotion claimed. No production changes. 
