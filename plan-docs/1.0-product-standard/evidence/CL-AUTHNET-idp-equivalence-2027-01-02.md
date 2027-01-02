# CL-AUTHNET A0: external IdP beside built-in accounts, namespace characterization and credential equivalence (2027-01-02)

Status: evidence for checklist row AUTH-05 (no checklist state is changed here). Package A0 of the design audit (`cl/design-next-areas.md` sec. 1.4): characterization tests on what exists, plus one security fix that the characterization made necessary. No new config key, syntax, CLI or wire code. Base: `origin/main` `dfe616f4`, branch `cl-authnet`.

## 1. Finding: an IdP token could act as a built-in account (fixed here)

**Defect (before this change).** Built-in account tokens use `iss = auth.issuer`, and accounts are bound as principals `(auth.issuer, <account uuid>)`. A token signed by the *external IdP's* key (`kid` in `auth.jwks`, not `accounts.kid`) with `iss = auth.issuer` and `sub = <built-in account uuid>` passed `verify_token`, was classified "external" by the `kid` rule (`is_own_kid` false, so no login-session requirement), and `session_for_verified_claims` then resolved `(issuer, subject)` to the **account's principal and actor**. The `kid` rule only decides whether a *session* is required; it never rejected an external key for a built-in subject. A `sid` claim made no difference. It held in token mode and in cookie mode (cookie mode has no `accounts.kid`, every JWT is external).

Exploitability needs an IdP that lets a user influence `sub` (or a compromised/misconfigured IdP) plus knowledge of an account id (random v4 uuid; it is the principal subject and is not designed as a secret. How widely it is exposed to other users depends on the application, `확인 필요`). Impact when exploitable: full read **and write** as the victim's actor (reads, transitions, job enqueue, `/session`).

**Observed before the fix** (same test, code of `dfe616f4`, IdP key `ext`, `sub` = account uuid, local keys, real `aip service serve` + PostgreSQL 17):

| mode | token | read Note | close own row (write) | `/session` |
|---|---|---|---|---|
| token mode | IdP key, `sub` = account id | `ok rows=["own","victim"]` (victim's rows served) | `ok`, row really `done=true` | not separately observed before the fix (same authentication code) |
| token mode | same plus `sid` claim | same | same | |
| token mode, account also has an API key | both variants | same | same | |
| cookie mode | both variants | same | same | |
| control: unbound IdP `sub` | | `WIRE.UNAUTHENTICATED` | refused | |

**Fix (minimal, fail closed, no new public surface).** When `accounts` is on, every token that is *not* signed with `accounts.kid` is checked: if its `sub` is the canonical id of a row in `aip_accounts`, it is refused with cause `auth.principal_unbound`, the answer of any unbound subject (no oracle on which subjects are accounts). A lookup error refuses (`Unavailable`), never admits. The account's own credentials (login session via `accounts.kid`, cookie session, API key) do not pass through this check. The hook runs on both authentication entry points of `AccountsAuthenticator` (`verified`, and `provision_or_verify_session` for `POST /session` and auto-provisioning). Existing checks are untouched; operator-bound external principals (`principal bind`) work as before.

- `crates/aip-migrate/src/pg_auth.rs`: `PgAuthStore::is_account_id` (one primary-key lookup; only the canonical lowercase hyphenated uuid form is asked about, because the principal lookup compares the subject as exact text).
- `crates/aip-service/src/pg_accounts.rs`: `AccountsRuntime::refuse_account_subject`, called in `verified()` for non-own tokens and in `provision_or_verify_session()` before the unchanged provisioning/`session_for` path.
- Cost: one extra primary-key query per external-JWT request, only when `accounts` is configured.
- The previously existing test `a_session_cookie_authenticates_service_requests_only_with_the_session_header` (`pg_accounts_http.rs`) asserted the defect as a feature ("the same bound principal is authorized identically by a token", using an IdP token with `sub` = account id). It now binds an explicit IdP principal to the same actor for the equivalence claim and asserts that the account-id token is refused. This is the only change to an existing assertion; it was the defect, not a check.

**Reverse direction (built-in token claiming an external subject): not possible, pinned by test.** A token under `accounts.kid` needs a live `sid` whose session row belongs to the token's `sub` (`is_active(sid, subject)`), and only the service holds that key. Tested with the service's real signing key: own key with `sub` = external subject or another account id, with my live `sid` or none: all refused. The external key under the built-in `kid` fails signature verification (the JWKS entry `acct` is a different key): refused.

**API-key-bound subject.** An API key bound to an external principal, and an IdP token for the same operator-bound `sub`, are two credentials of the one principal by design ("권한은 그 principal의 actor 그대로", ACCOUNTS.md); they give identical answers (tested). That is not a collision. The collision was only with built-in account ids, now closed.

**Not changed (A2 / decision D-1):** the `(issuer, subject)` space is still shared. The fix closes the only overlap that can exist today, account ids, which are uuids; separating the issuers (`accounts.issuer`) is a new public config key and waits for the founder decision.

## 2. Equivalence matrix

Setup: one Member actor, one role column (`role`: null / `staff` / `guest`). Steps per credential: `read Note` (rows owned by the actor), `read Secret` (rows visible only to `role = staff`), `close own` (transition `Note.close` on the actor's row; the database row is re-read), `close foreign` (row of another member), `enqueue job` (`operation job gate`, allowed only for `role = staff`). Credentials: (a) IdP JWT for an operator-bound principal `idp-same-actor` (bound to the same actor), (b) built-in access token, (c) cookie session (cookie mode; `(c')` is the same cookie as `Authorization: Bearer aips_<value>`), (d) API key, for the built-in principal and for the external principal. A test passes only if every row of a table equals the first one, step for step; refused rows are compared against the expected principal boundary (which credentials share a principal).

Raw rows (350 lines) are printed by `--nocapture`; the condensed tables below are generated from that output of the final run. `ok` means `ok:true`; codes are the in-body wire code (HTTP 200 on these routes). `close foreign` answers `WIRE.MISSING_TARGET` because the row is not visible to the actor (no existence leak) and the row stays `done=false`. Job enqueue was observed up to acceptance; the isolated Worker does not run on this host, so job *execution* is NOT_RUN.

Results: all credentials of one actor give identical outcomes at baseline, after a role change in both directions (effective on the next request, no caching), and the same refusal on `min_iat` floor, disabled principal, revoked principal and session end. Revocation is per principal: exactly the credentials of that principal stop.

Observed difference (not an authorization difference): an **expired JWT** (external or built-in) answers `WIRE.TOKEN_EXPIRED` (a client may refresh), an **expired API key** answers `WIRE.UNAUTHENTICATED` (cause `auth.api_key_expired`, nothing to refresh). In all cases nothing is read, changed or queued (tested: same refused set, no `done=true`). Also observed: API keys are not tied to a login session, so a cookie-session idle end or logout does not stop an API key of the same principal (stated limit in ACCOUNTS.md; the key stops on `min_iat`, disable or its own revoke/expiry).


**cookie mode, baseline (no role)**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| (a) external IdP JWT | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (c) built-in cookie session | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (c') cookie value as bearer (aips_) | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (d) API key of the built-in principal | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (d) API key of the external principal | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |

**cookie mode, role changed to staff**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| (a) external IdP JWT | rows ["own"] | rows ["s1"] | ok (row closed) | WIRE.MISSING_TARGET | ok |
| (c) built-in cookie session | rows ["own"] | rows ["s1"] | ok (row closed) | WIRE.MISSING_TARGET | ok |
| (c') cookie value as bearer (aips_) | rows ["own"] | rows ["s1"] | ok (row closed) | WIRE.MISSING_TARGET | ok |
| (d) API key of the built-in principal | rows ["own"] | rows ["s1"] | ok (row closed) | WIRE.MISSING_TARGET | ok |
| (d) API key of the external principal | rows ["own"] | rows ["s1"] | ok (row closed) | WIRE.MISSING_TARGET | ok |

**cookie mode, role changed away from staff**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| (a) external IdP JWT | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (c) built-in cookie session | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (c') cookie value as bearer (aips_) | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (d) API key of the built-in principal | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (d) API key of the external principal | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |

**cookie mode, min_iat raised on the built-in principal**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| (a) external IdP JWT | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (c) built-in cookie session | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (c') cookie value as bearer (aips_) | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (d) API key of the built-in principal | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (d) API key of the external principal | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |

**cookie mode, session idle lifetime elapsed**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| (a) external IdP JWT | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (c) built-in cookie session | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (c') cookie value as bearer (aips_) | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (d) API key of the built-in principal | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (d) API key of the external principal | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |

**cookie mode, built-in account disabled**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| (a) external IdP JWT | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (c) built-in cookie session | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (c') cookie value as bearer (aips_) | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (d) API key of the built-in principal | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (d) API key of the external principal | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |

**cookie mode, external principal revoked too**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| (a) external IdP JWT | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (c) built-in cookie session | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (c') cookie value as bearer (aips_) | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (d) API key of the built-in principal | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (d) API key of the external principal | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |

**expiry, before**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| (a) external IdP JWT | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (b) built-in access token | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (d) API key | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |

**expiry, after**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| (a) external IdP JWT (exp in the past) | WIRE.TOKEN_EXPIRED | WIRE.TOKEN_EXPIRED | WIRE.TOKEN_EXPIRED | WIRE.TOKEN_EXPIRED | WIRE.TOKEN_EXPIRED |
| (b) built-in access token (ttl 2s elapsed) | WIRE.TOKEN_EXPIRED | WIRE.TOKEN_EXPIRED | WIRE.TOKEN_EXPIRED | WIRE.TOKEN_EXPIRED | WIRE.TOKEN_EXPIRED |
| (d) API key (expires_at passed) | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |

**token mode, baseline (no role)**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| (a) external IdP JWT | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (b) built-in access token | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (d) API key of the built-in principal | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (d) API key of the external principal | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |

**token mode, anonymous reference**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| anonymous (no credential) | rows [] | rows [] | WIRE.MISSING_TARGET | WIRE.MISSING_TARGET | WIRE.UNAUTHENTICATED |

**token mode, role changed to staff**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| (a) external IdP JWT | rows ["own"] | rows ["s1"] | ok (row closed) | WIRE.MISSING_TARGET | ok |
| (b) built-in access token | rows ["own"] | rows ["s1"] | ok (row closed) | WIRE.MISSING_TARGET | ok |
| (d) API key of the built-in principal | rows ["own"] | rows ["s1"] | ok (row closed) | WIRE.MISSING_TARGET | ok |
| (d) API key of the external principal | rows ["own"] | rows ["s1"] | ok (row closed) | WIRE.MISSING_TARGET | ok |

**token mode, role changed away from staff**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| (a) external IdP JWT | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (b) built-in access token | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (d) API key of the built-in principal | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (d) API key of the external principal | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |

**token mode, min_iat raised on the external principal**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| (a) external IdP JWT | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (b) built-in access token | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (d) API key of the built-in principal | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (d) API key of the external principal | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |

**token mode, min_iat raised on the built-in principal**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| (a) external IdP JWT | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (b) built-in access token | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (d) API key of the built-in principal | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (d) API key of the external principal | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |

**token mode, external principal revoked (principal revoke)**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| (a) external IdP JWT | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (b) built-in access token | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (d) API key of the built-in principal | rows ["own"] | rows [] | ok (row closed) | WIRE.MISSING_TARGET | WIRE.ACCESS_DENIED |
| (d) API key of the external principal | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |

**token mode, built-in account disabled (accounts disable)**

| credential | read Note | read Secret | close own | close foreign | enqueue job |
|---|---|---|---|---|---|
| (a) external IdP JWT | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (b) built-in access token | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (d) API key of the built-in principal | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |
| (d) API key of the external principal | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED | WIRE.UNAUTHENTICATED |

Notes on the tables: in "token mode, built-in account disabled" the IdP JWT and the external principal's API key are refused as well because the preceding phase had already revoked `idp-same-actor`. The "anonymous" row is the no-credential baseline: it reads nothing and is judged by `allow` like before; a bad or revoked credential is never downgraded to it.

## 3. Tests

New: `crates/aip-cli/tests/auth_equivalence_http.rs` (real `aip service serve` process, own PostgreSQL 17 cluster, locally generated RSA keys and the existing JWKS-file mechanism, no network):

| test | what it pins |
|---|---|
| `external_key_tokens_never_resolve_to_a_built_in_account` | IdP-key token with `sub` = account id (with and without `sid`), in token mode, with an API-key-holding account, and in cookie mode: refused on read, role-gated read, transition, job enqueue, `/session`; victim rows untouched; operator-bound IdP principal and its API key unchanged; unbound subject still refused |
| `built_in_key_tokens_cannot_claim_an_external_subject` | own-key tokens for an external subject / another account with and without a live `sid`; external key under the built-in `kid`: all refused; real session and external principal unaffected |
| `token_mode_credentials_reach_the_same_authorization_outcome` | matrix (a)(b)(d): baseline, anonymous reference, role change both ways, `min_iat` per principal, `principal revoke`, `accounts disable` |
| `cookie_mode_credentials_reach_the_same_authorization_outcome` | matrix (a)(c)(c')(d): baseline, role change both ways, cookie without marker header is anonymous, `min_iat`, session idle end and re-login, `accounts disable`, `principal revoke` |
| `every_credential_kind_is_refused_the_same_way_after_it_expires` | real 2 s access-token expiry, expired IdP JWT, expired API key |

## 4. Commands and results (this branch, PostgreSQL 17 on port 55821, `-j 2`, `CARGO_TARGET_DIR=/Volumes/Backup/projects/aip/cl/target-authnet`)

```
cargo test -p aip-cli --test auth_equivalence_http -j 2 -- --test-threads=1 --nocapture   -> 5 passed, 0 failed
cargo test -p aip-cli --test pg_accounts_http -j 2 -- --test-threads=2                   -> 23 passed, 0 failed
cargo test -p aip-cli --test preflight -j 2                                              -> 14 passed, 0 failed
cargo test -p aip-auth -p aip-service --lib -j 2                                         -> aip-auth 37 passed; aip-service 177 passed
cargo clippy -p aip-cli --test auth_equivalence_http --test pg_accounts_http -j 2        -> no diagnostics in the changed files
rustfmt --edition 2024 --check (four changed .rs files)                                  -> clean after formatting
```

Before the fix, `external_key_tokens_never_resolve_to_a_built_in_account` failed at its first assertion (`token mode: IdP key, sub = account id: read Note -> ok rows=["own", "victim"]`), and `pg_accounts_http` had its one assertion that relied on the defect; with the fix the first run of `pg_accounts_http` failed once on exactly that assertion (22 passed, 1 failed) until it was corrected as described in section 1.

## 5. NOT_RUN / gaps

- **Controlled real IdP (A5): NOT_RUN.** The Docker CLI answers (OrbStack context, server section reachable) but no Keycloak container was started: the existing smoke covers one realm, and the two-issuer case needs `auth.issuers[]` (A1b, decision D-1). Everything above uses locally generated keys; it must not be cited as "real IdP" evidence.
- **Auto-provisioning over HTTP: not exercised.** `auth.provisioning` needs the legacy `User`/`group` schema. The refusal is placed in `provision_or_verify_session` before `provision_or_session_for` (which finds an existing principal first), and `POST /session` (that route) is covered in the non-provisioning configuration; the provisioning-enabled variant is code-reviewed only.
- **Job execution, stream/SSE/WS result revalidation, durable-job grant re-check after revocation: NOT_RUN** here (Worker does not start on this host; the A0 table row in the design asks for stream/SSE revalidation, which was not built). Job enqueue acceptance/refusal, read, transition and `/session` are covered.
- **MySQL:** built-in accounts are PostgreSQL only; nothing here applies to MySQL (live MySQL NOT_RUN on this host).
- **Not decided here:** `accounts.issuer` / multi-issuer / route policy (D-1, D-2, D-3).
