# AUTH-01 / AUTH-02 / AUTH-03 / SEC-01 / SDK-02 — ordinary reading-room session lifecycle

Product base exact clean main `1805eeed003a1f356734ac1e755c28f7ca98a237`; independent native test candidate `f78df7440ccc8a76eb25843e105a55bdce70dabe`, test blob `b3e8343f8e47dd9e622008f042a3dc8c8baba9aa`. No runtime implementation or public contract changed.

## Executed native evidence

- Fresh default-feature CLI built from exact product base after cloud restart: `cargo build --locked --offline -p aip-cli`; Rust 1.98.1, not pinned release toolchain; actual binary SHA-256 `8d33fbd9df3c47d2f0966f3c80de8468eb5c03475151e817c7ed75d2e59c9339`. Node 24.24.0 and Python 3.12.16. Disposable PostgreSQL 17.12, unique loopback high port, explicit isolated test/admin DB and per-test schemas; stopped afterward.
- `node --experimental-strip-types --test --test-concurrency=1 product/tests/ordinary-reading-room-session-native.test.mjs product/tests/final-authz-declarative.test.mjs`: **3/3 PASS**, no skips/failures. The two new independent cases (DecimalString and SafeNumber) and pre-existing declarative suspension/reinstatement case passed. `node --check` new test passed.
- Each new case actually runs official CLI check/gen/init/principal/serve, generated TS binding + official TypeScript SDK, generated Python binding fingerprint + official Python SDK, real HTTP and PostgreSQL; no workers/extensions or external app server. Local fixture keys simulate an already-supported external identity issuer; not a claim of real external IdP integration.

## Ordinary requirement and evidence

A reading room allows each registered patron to see and create only their own reservations. The neutral independent DSL has two resources, one owner-scoped read, one owner-scoped create; no app-authored authentication, authorization, database adapter, controller, token verification or session lifecycle code. Declarative policy and existing session/operator machinery are reused without new semantics. The generated clients preserve the resource ID wire and stable string session actor identity independently.

Verified for both wire cases:
- raw anonymous session has null principal/lifetime, unbound registered credential refused; bound TS and Python session returns mapped subject actor and positive bounded lifetime;
- two distinct patrons each read and create their own reservation through generated-contract consumers; returned IDs and persisted SQL readbacks agree; other patron is unaffected;
- existing client rejects cross-principal renewal in both SDKs; operator refuses conflicting rebind; real operator revocation refuses old credential and fresh TS session refusal clears previous cache; subsequent TS read and fresh Python observation/read refuse;
- same-actor rebind does not resurrect old credential; fresh credential is issued at/after stored issuer minimum issuance epoch, accepted by existing client renewal and service restart. SQL oracle confirms only the intended four reservations persisted and isolated owners remain stable.

UX0/UX3: existing principal/session verification and owner-policy composition cover this ordinary read/create scenario, with no app gateway or worker. UX1 external IdP configuration still required for this supported provider shape. This is E3 product CLI+generated contract clients+HTTP+real database with simulated local issuer; no actual password authentication, general API-key support, MySQL HTTP login, real external IdP, Mailpit, bwrap-required workers or full RC/soak/hosted/pinned-toolchain claims. No checklist state changed; RELEASE_BLOCKED remains.
