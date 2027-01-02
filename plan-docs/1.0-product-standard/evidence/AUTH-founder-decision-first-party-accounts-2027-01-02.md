# AUTH-01..05 founder decision: built-in first-party accounts, sessions and API keys (2027-01-02)

Status: [FOUNDER] decision recorded by the local Claude agent from a direct founder answer on 2027-01-02 (KST). It resolves the public-contract question left open in [AUTH-R03 first-party session boundary](AUTH-R03-first-party-session-boundary-2026-12-30.md) (option 2 chosen). It is not an implementation, acceptance or release claim.

| Question | Decision |
| --- | --- |
| First-party authentication on PostgreSQL | **Built-in account provider.** When enabled, AIP owns the account store, password hashing (argon2id), email verification and password reset through the existing mail integration, and sessions. The application only changes policy values. The result is the same bound principal and authorization contract as external IdP tokens (AUTH-01). |
| Session form | **Default: short access token plus refresh cookie** (AIP-signed `at+jwt`, at most 900 s, HttpOnly refresh cookie with rotation, reuse detection and family revocation), matching the existing MySQL compatibility and SDK shape. **Customizable when the application wants it**: lifetimes, cookie attributes, and an alternative server-session cookie mode are explicit opt-in overrides; unchanged fields keep the defaults. |
| Machine authentication | **Built-in API keys** bound to an existing principal (service account). Authority is never wider than that principal. Keys are stored hashed and support expiry, rotation and revocation through CLI/administrative operations. |
| Storage | **Allowed:** new authentication tables in the AIP-managed meta schema, created only when the feature is enabled. Existing application tables, definition digests, canonical/public catalogs and default generated outputs must not change. |

Boundaries kept: existing external JWT (RS256 `at+jwt`, 900 s cap) and MySQL `credentials` compatibility semantics are not reinterpreted; no caller-supplied actor/role/tenant; no credential material in logs, metadata or public errors; RELEASE_BLOCKED unchanged; no publication.

Owner of the implementation package: local Claude agent, package `CL-AUTH` in [ACTIVE-PACKAGES](../ACTIVE-PACKAGES.md).
