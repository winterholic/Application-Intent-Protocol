# SEC-14 consent and personal data lifecycle: implementation evidence (2026-12-26)

Design: [decision record](../decisions/SEC-14-consent-personal-data-2026-12-26-claude.md). Source SHA: `6a4873ea` (PostgreSQL only). No legal compliance is claimed.

Layers: same module as SEC-13 plus the `aip_audit` redaction columns and trigger in `spike-v3-write/src/lib.rs` (`audit_ddl`) and `delegation.rs` (`audit_migration_ddl`), the erase engine, the export builder, SDKs and docs.

Executed verification (local PostgreSQL 17):
- `privacy_http` consent/export test: undeclared purpose/version, bad action and an `actor` field are refused with `WIRE.BAD_REQUEST`; ledger shows the latest state per purpose and nothing of another account; `UPDATE` on `aip_consent_events` fails with `42501`; export contains only the caller's rows (`[{"id":11,"paid":false}]`) and own consents; another account, a malformed id and an expired export all return `WIRE.NOT_FOUND`; purge deletes expired exports; the fourth live export gets `WIRE.RATE_LIMITED`; delegation header refused.
- `privacy_http` erase test: a confirmation string other than `erase-my-data` creates nothing; actor 2's erase completes every target (rows deleted, other accounts untouched, consent events removed, principal disabled so the session gets `WIRE.UNAUTHENTICATED`, account `CLOSED` and not reopenable); the audit row keeps `resource/transition/target_id` but `before` becomes `{"$erased":{"request":N,"fields":["paid"]}}`, `actor_id` is NULL and `redacted_at` is set, while actor 1's row is intact; actor 1 with an unfinished job gets `complete:false`, `jobs` FAILED with `WIRE.ERASE_JOBS_ACTIVE`, all other targets DONE and the job still present; after the job is cancelled, `run_erase` re-runs only `jobs` (attempts 2, others 1) and the request becomes DONE.
- v3 `audit_create`, `delegation` and v6 `audit`, `audit_scope` tests (audit trigger change): ok; plain UPDATE still `42501`.

Not executed or not covered: MySQL (not implemented); external object store deletion (reported FAILED `WIRE.ERASE_EXTERNAL_OBJECTS_UNSUPPORTED` when ledger rows exist, not exercised against a store); `anonymize` and `retain` dispositions and `WIRE.ERASE_BLOCKED_BY_REFERENCE` are implemented but only `delete` is covered by an HTTP test; backups and logs are out of scope; consent as a policy predicate is not implemented.
