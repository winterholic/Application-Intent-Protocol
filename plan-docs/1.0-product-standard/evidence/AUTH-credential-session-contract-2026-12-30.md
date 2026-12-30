# Credential policy and session rotation boundaries — 2026-12-30

AUTH-02/03, DEFAULT-01, ARCH-03 incremental checkpoint. Base 64fed753a8f2fee7fe5e64d12a42999f8cdd2297; final verified candidate 639bbbd32392bf1835cb11012293714f0322d409, tree 135b4787c13939ff373b005f3990eaed575efd73.

## Changes

- Shared checked credential configuration admission is used by configuration validation and the MySQL startup adapter. Session-day conversion refuses arithmetic overflow. Existing cookie, password/name length, access TTL and mailbox proof policy checks are retained and centralized. Default and partial override values unchanged.
- Common refresh-cookie extraction and emission preserve the configured scope and flags. Ambiguous repeated cookie names are refused instead of selecting one.
- Session and mailbox stores share schema admission. Session rotation checks the absolute lifetime at insertion and verifies the state transition affected exactly one row. Deadline crossing during rotation returns the existing session denial and clears the cookie, rather than issuing a successful response. Zero-lifetime mailbox challenges are refused. Startup verifies both required session tables and the challenge table when mail is enabled.
- No new authentication scheme, public route, claims, database schema, or provisioning defaults.

## Verification

Disposable Linux sandbox, Rust 1.101.0, locked dependencies, isolated loopback MySQL 8.4.13. The store and integration test files were tested at intermediate candidate 7c8cc98f8f8cb0f3d7b1c52848b27552612c190c and are byte-identical in the final candidate. The final change is only the service's mapping of rotation deadline refusal to the existing denial.

- `cargo test --locked -p aip-migrate --features mysql --test mysql_auth_sessions -- --include-ignored --test-threads=1`: 8/8 passed (seven live tests and one configuration test, including the new absolute-deadline regression).
- `cargo test --locked -p aip-service --features mysql --lib credentials::policy_tests` on final candidate: 3/3 passed, 155 filtered out.
- `cargo check --locked -p aip-cli --features mysql` on final candidate: passed.
- Total 11 distinct scoped tests. Final checkout clean. No full RC, repository-wide lint/format, live MariaDB, or end-to-end HTTP/browser authentication acceptance in this increment.

## Remaining

Credential routes remain MySQL-family functionality; no PostgreSQL password-login adapter or machine authentication capability was added. The cookie parser intentionally rejects ambiguous duplicate cookie names. The new store deadline regression is not an end-to-end HTTP test of the response mapping. No production change, UX maturity promotion, checklist completion or release promotion claimed.
