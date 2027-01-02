# CL-AUTH built-in accounts/API keys and CL-WP1 budget presets — integrated verification (2027-01-02)

Implementation packages from [founder decision AUTH](AUTH-founder-decision-first-party-accounts-2027-01-02.md) and [DEFAULT/BIZ decisions](DEFAULT-BIZ-design-and-founder-decisions-2027-01-02.md). Partial acceptance evidence only; no checklist item is DONE and RELEASE_BLOCKED is unchanged.

## CL-AUTH (main 8aa95e13; commits 83adebcc, de31b82e, 20944c4e, 8aa95e13)

Product outcome: a PostgreSQL deployment adds an `accounts` section and gets signup/login/refresh-cookie sessions/logout/email verification/password reset (argon2id, AIP-signed `at+jwt` <= 900 s, rotating single-use refresh tokens with family revocation, idle/absolute lifetime with partial override), per-account recovery failure window, provider rate limit, and API keys bound to an existing principal (hashed, expiring, rotate/revoke via `aip service api-key`). Accounts are ordinary bound principals verified by the unchanged JWT authenticator, so row/field/transition policies apply identically (AUTH-01). App-authored login server, hashing code and token plumbing removed (previously MySQL-only and app-mapped). Docs: `product/ACCOUNTS.md`.

Independent security review (separate agent, static): 13 findings (1 high: DB connection held during hash wait; medium: recovery attempt reset, no /auth rate limit + hash-before-validate, OIDC `sid` misclassification, session-less existence leak). All fixed or documented in 8aa95e13; built-in vs external token decided by verified `kid`.

Verification actually run by the supervisor on the rebased candidate (disposable PostgreSQL 17.11, port 55701, Rust 1.101.0):
- `cargo test -p aip-cli --test pg_accounts_http` 16/16 (real `aip service serve`)
- `cargo test -p aip-cli --test preflight` 14/14
- `cargo test -p aip-auth -p aip-migrate -p aip-service --lib` 37/37, 25/25 (+1 ignored), 161/161
- `cargo check -p aip-cli --features mysql` ok; fmt check ok
Not run: live MySQL, browser, external mail provider, deterministic concurrency reproductions for review items 1/3/9, full RC. Open: opaque server-session cookie mode (founder allowed customization; not yet implemented), MFA/social login/email change, `product/SUPPORT.md` row reclassification (release owner).

## CL-SDK-AUTH (main 2977fdb5)

TS `createAccounts` / Python `create_accounts`: account calls, single-flight reissue on expiry, safe retry preserving write idempotency and session generation fences, API key mode. Supervisor rerun: TS 21+1+6+6, Python 21/21. Server contract exercised only through a mock of the adapter contract so far; real-server E2E is in package CL-SDK-AUTH2.

## CL-WP1 budget presets / name-list expose apply / repeated-policy advisory (main be350a0c)

Compile-time expansion; preset and expanded forms produce byte-identical facts, digest, canonical contract, fingerprints and generated module in all five forms. Supervisor rerun: `aip-cli` preset_forms 8/8, contract_golden 11/11, codes 4/4; definition lib 44/44; spike-v5-sdk preset_contract 3/3. spike-v1-fixture full suite 32+... with the same 2 pre-existing failures as main (`reportFilter` card/BLOCK_KEYS and hand-edited `spec/definition-syntax.md` drift), not caused by this package. Advisory is reported by `--dev-checks` only.
