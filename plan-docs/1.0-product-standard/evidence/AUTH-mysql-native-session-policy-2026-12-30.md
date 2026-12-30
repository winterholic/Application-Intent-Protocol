# AUTH-02 / AUTH-03 / DEFAULT — current native MySQL session policy

Exact current-main baseline `f22996cc6cd4ec812e70ee46459b463aad2d7f76`; test-only candidate `9ff93da8751e0d699e88135a1244f18692f5ebbf`, test blob `d2c5f4dafbbe48a76f18774ddc54fdfed5ebfe25`. No production source, schema, authorization, wire, SDK or gate changes.

## Native fixture and verification

- Recovered the previously verified official MySQL archive; SHA-256 `0ffb9575d221e5648fe5d1fac9d293b92be927721cf9984380aee1a3a5dd05c5`. Verified all six archive deb package hashes against the archived signed-package manifest. Original receipt verified MySQL release key signature and Debian archive signature. MySQL official package update 8.4.13.1, actual server/client 8.4.13.
- No system package install. Extracted and initialized a disposable server with TCP-only loopback, dedicated non-default port, independent test admin/temporary credential and schema, utf8mb4, InnoDB, strict SQL mode (ONLY_FULL_GROUP_BY, STRICT_TRANS_TABLES, NO_ZERO_IN_DATE, NO_ZERO_DATE, ERROR_FOR_DIVISION_BY_ZERO, NO_ENGINE_SUBSTITUTION). First start refused the distribution's absent default secure-file directory; configured the normal secure-file directory inside the fixture and retried, mode 0700 in candidate. PostgreSQL 17.12 separate explicit dedicated fixture satisfies strict test harness DSN guard; no production service used. Both databases stopped at the end of each run.
- Rust 1.98.1 locked offline build (not the pinned release toolchain). `cargo test --locked --offline -p aip-migrate --features mysql --test mysql_auth_sessions -- --include-ignored --nocapture`. Existing opt-in live selector retained, no skips added.
- Baseline actual native suite **8/8 PASS** (all 7 opt-in live tests + one policy/schema unit). Candidate full suite **9/9 PASS**, no ignored/filtered/failures. Rotation, replay, race between concurrent refresh attempts, revocation observed after earlier snapshot, account suspension/logout, idle/absolute expiry and purge, challenge digest/single-use/bounds and deadline refusal remained intact.

## Independent added assertion

Test `shared_default_and_partial_idle_policy_are_persisted_and_rotation_preserves_the_absolute_cap` verifies the shared day-based constructor across actual MySQL storage and the preserved public adapter import. Default 7/30 days and partial idle override 2/30 days each persist exact database-clock idle and absolute durations, read from stored timestamps. Uses a controlled near absolute deadline in the disposable fixture (no sleeps) and ensures rotation stays in the same family/subject, old token becomes USED, only one ACTIVE replacement is emitted, and its expiry is exactly the stored absolute cap. No new provider, config syntax or application-authored logic.

Changed hunk is rustfmt-clean; full-file rustfmt on both baseline and candidate reports the same pre-existing formatting difference in the unrelated deadline test, preserved to avoid churn. `git diff --check` PASS; candidate only adds 56 lines to this test.

## Boundaries

E2 actual product library + database. Supports existing opt-in session policy UX0/UX2 for this storage path and default/partial policy stability; does not claim new auth provider, complete first-party PostgreSQL password auth, real HTTP login with production CLI/Worker, external IdP/Mailpit, cross-adapter MariaDB, full RC/soak/hosted or pinned release toolchain. These remain separate gates. No checklist state changed; RELEASE_BLOCKED remains.
