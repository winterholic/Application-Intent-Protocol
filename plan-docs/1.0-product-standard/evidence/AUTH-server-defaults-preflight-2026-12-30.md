# AUTH-01 / AUTH-02 / AUTH-03 / DEFAULT — server authentication configuration

Base `711698f06b10b43fcda7c8dc7be497bc1223d9b0`; candidate `a5b4e2af2f2348d95652898fceda6055bc0faec5`. Incremental work, not release acceptance.

## Implementation
- Align Rust Default and serde omitted/empty/partial provisioning values. Provisioning remains opt-in. Existing explicit field values are preserved.
- Extract the existing issuer, audience, JWKS source and enabled-provisioning shape checks into one public typed Config method. Preflight and both PostgreSQL and MySQL serve paths use it before database work; runtime authenticator also retains it. No provider I/O is claimed by the static check. Empty key paths remain empty during relative path anchoring so the admission check can report them.
- Move refresh lifetime defaults and checked conversion into adapter-independent aip_migrate::session_policy. Preserve the prior MySQL SessionPolicy import path by re-export. Existing credential configuration and session store share the policy. No storage or wire changes.
- Effective configuration includes redacted boolean/numeric auth policies and source provenance; four existing defaults reference profiles cover opt-in/default switches. No arbitrary identities, claim names, key paths or secrets are emitted by the projection. Extend native tests for default composition, static shape, path admission, policy bounds and provenance.
- Existing supported/excluded classifications are unchanged. This does not add a PostgreSQL password store, general API key provider, a new IdP integration or account lifecycle endpoint.

## Verification actually executed
Ten static assertions against the fetched candidate source and the previous main source passed: previous static auth conditions preserved verbatim apart from extraction, runtime call present, typed defaults present, one SessionPolicy definition with old import preserved, store/config reuse, preflight integration, both serve paths checking before definition/database work, empty path handling, four baseline profiles and redacted provenance test presence.
The Rust test cases are added but have not been executed. Local environment: git ls-remote failed DNS resolution for github.com; cargo/rustc unavailable. No complete checkout, Rust compile, real PostgreSQL/MySQL or IdP test, or hosted CI execution in this turn. Native compilation and preflight/adapter integration regression are necessary before acceptance; earlier placeholder configurations may require correction under stricter static admission.

No checklist state or release decision changed.
