# SEC-07 / SEC-10 / SEC-11 / SEC-13 / SEC-14: audit completeness, secret Debug redaction, and decision memos

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

2026-12-26. Base main `87509b88`. Statuses are unchanged: all five IDs stay IN_PROGRESS. This file does not edit the shared ledger and does not promote any DONE count. No release, production DB, real provider or real account was touched. Verification used a disposable PostgreSQL 17 cluster on loopback port 55614 (own scratch directory, removed at the end).

## Gate (docs/PRINCIPLES.md section 4) for the implemented changes

1. Principles served: 1 (less per-app backend work: audit is automatic) and 2 (the server decides and records). Tension: none with 3 to 7.
2. Caller expressiveness: unchanged (no wire, DSL or fingerprint change).
3. Application developer burden: unchanged (nothing to declare).
4. Server authority: unchanged. The audit key is the caller's own idempotency key, already validated by the server; the actor is the server-resolved principal.
5. JS/TS/Python ergonomics: unchanged.
6. No new way to express the same intent.
7. No means treated as an end.
8. No Open decision in `docs/DECISIONS.md` is decided here. The audit table is an operator-only server infrastructure table; its columns are unchanged.

## Implemented (within existing contracts)

### SEC-11 A. A created row now leaves an audit row (PostgreSQL)

Defect: `spikes/spike-v3-write/src/lib.rs` audited transition updates, deletes and cascade deletes in the same SQL statement, but `create_row_with_conflict` wrote no audit row. `/apply` create, atomic bundle create, compose create, `ctx.data.create` from write extensions and jobs, and the insert branch of internal upsert therefore changed data with no trail, while the operator doc says the audit answers "who changed which row, through which path".

Change: when the audit table is configured and the resource has an `id`, the insert is `WITH inserted AS (INSERT ... RETURNING u.id, <snapshot>) , recorded AS (INSERT INTO aip_audit ... FROM inserted)`. Row and audit row share one statement, so a refused create, a failed bundle or a rollback leaves neither. Shape: `transition = "$create"` (not a valid identifier, so it cannot collide with a declared transition), `before = null`, `after` = all fields; encrypted cells are replaced by the existing `$encrypted` marker with key version (same rule as update/delete). Columns, DDL and CLI are unchanged; no migration. Actor, `via` and `request_key` come from the same knobs as updates.

Consequence to decide separately (SEC-14): a create/delete audit snapshot stores plaintext of non-encrypted fields. That already held for deletes. Audit rows are append-only and operator-only, but an erase policy must say what happens to them (see SEC-14 memo).

Not done: MySQL adapter (`crates/aip-migrate/src/mysql_write.rs` `record_audit`) still does not record creates. The local environment has MariaDB only, not the MySQL 8.4 target, so I did not write unverified adapter code. Documented in `product/OPERATIONS.md`.

Regression: new `spikes/spike-v3-write/tests/audit_create.rs` (actual PostgreSQL). It checks exact audit rows for a direct bundle create, a compose create and an internal-upsert insert, and that a policy-refused create, a foreign-owner create and a bundle whose second operation fails leave no business row and no audit row, and that a key-conflicting upsert audits the update, not a second create. `spikes/spike-v3-write/tests/uuid_ids.rs` had encoded the old gap (expected audit `["42", id]`); it now expects the two creates (server-generated and client-supplied UUID, stored as text) plus the archive, which also proves UUID audit of creates.

### SEC-11 B. Write-extension audit rows carry the request key (PostgreSQL)

Defect: `via = "extension"` rows had `request_key = NULL`, so an operator could not join an extension's ctx writes to the `/apply` idempotency key (the MySQL adapter already passes the key; `apply` and `job` rows already carry one). Change: `prepare_write_in_until` takes `audit_key: Option<&str>`; `write_extension.rs` passes the validated request key. `spikes/spike-v6-transport/tests/audit.rs` expected `None` for the extension row and now expects `Some("now-14")`, i.e. the assertion is strengthened, not relaxed. `product/OPERATIONS.md` updated.

### SEC-10. Bearer credentials no longer printable through `Debug`

Defect: `aip_auth::issuer::AccessToken` (signed bearer JWT), `aip_migrate::mysql_auth_sessions::Issued` (refresh token) and `aip_execution::messages::MessageLease` (fencing token and business payload) derived `Debug`, so a stray `{:?}` in a log line or an assertion panic would print them. Replaced with redacting impls that keep non-secret fields; `PartialEq` unchanged. Regression tests in each crate. Commit `6863e072`. A scan of every `#[derive(Debug)]` struct with secret-like field names found no other plaintext secret holder; `GcsConfig`, `OpenAiCompatible*`, `WebhookSenderConfig` derive no Debug, and OAuth and broker configs already had redacting impls.

## Decision memos (not implemented: they need new authority, lifecycle or schema contracts)

### SEC-07 delegated administrator access

Current contract: declared administrator transitions with actor = administrator and an explicit target; forged `act`, `subject`, `on_behalf_of` claims are ignored; audit shows administrator and target only (`sec07-actor-subject-native-2026-12-25.md`).

Options. A: keep it (administrator transitions declared by the app). B: server-side delegation grant, scoped to (grantee, subject, resource.transition set, audience), with `not_before`, `expires_at`, `revoked_at`, non-transitive, rechecked on every request and at job lease/settle, audit rows carrying both original actor and subject. C: general impersonation sessions (the PoC `impersonate` form; rejected, broad).

Recommendation: B-minimal as a server infrastructure table plus an operator CLI to grant/revoke, no DSL change in the first slice, with the effective authorization still being the grantee's own policies over an explicit subject-bound transition (no actor substitution). It needs: a new infra table and `aip_audit` columns (`delegate_actor_id` or equivalent; this is a migration of a server-owned table), a decision on how the request names the subject (header vs body field; either is wire surface), and a decision on whether queued jobs inherit or re-resolve the grant (recommendation: re-resolve at each effect; deny on revoke).

Threat model to test before shipping: grant chaining, confused deputy (grant for transition X used for Y), stale grant in a queued job, expiry race at commit, subject enumeration by differential errors, grant created by the grantee, audit non-repudiation when two IdP subjects map to one actor (already a recorded limitation).

Compatibility: opt-in; absent table or no grants means behavior is identical. Needs founder approval (authorization model).

### SEC-13 identity verification and account lifecycle (K01)

Current: PostgreSQL product path relies on the external IdP; a MySQL-only feature has a mailbox challenge store with digest at rest, attempts, single use and replacement (`mysql_auth_sessions.rs`). Known store gaps recorded in `sec13-account-lifetime-boundary-2026-12-25.md`: one code serves both confirmation and reset, a resend resets the attempt budget, no cross-issue frequency cap, same-value collision in stale cleanup, unknown provider delivery outcome.

Options. A: IdP only (status quo). B: server-owned challenge store for PostgreSQL mirroring the MySQL store, with purpose, subject and target-digest binding, expiry, single consume, attempt counter committed outside the rolling-back business transaction, resend floor, uniform responses against enumeration, and delivery through the existing outbox/external-effect path (provider is an adapter, not built in). C: a DSL `verification` form (PoC [historical source retired] style).

Recommendation: B first, as infrastructure with HTTP routes only when configured, bind purpose separately for confirmation and reset, carry a generation counter so a resend invalidates the earlier code and keeps the attempt budget, and treat delivery as an at-least-once effect with an unknown outcome state. Needs approval for the new routes (wire) and the new infra table; no custom IdP implied. Real delivery proof needs an authorized provider; a local fixture can prove everything else.

### SEC-14 consent and personal data lifecycle (K02)

Current: native owner-scoped job/file stores with expiry; logical encrypted-row deletion; PoC [historical source retired] consent, export and erase are historical evidence only (`sec14-native-owner-retention-boundary-2026-12-25.md`).

Options. A: apps compose consent with ordinary resources and policies. B: server ledger of (subject, purpose, version, given, withdrawn) plus a policy predicate to check it, an export job producing an expiring owner-scoped file, and an erase operation with a per-resource disposition (delete, anonymize, retain by invariant). C: full privacy DSL.

Recommendation: B as a later slice after SEC-07/13, never claiming legal compliance. Open points that need a decision: (1) audit rows are append-only and hold field snapshots (now also on create), so erase needs a stated rule: redact snapshot fields through an operator-run, itself audited procedure versus retaining them under a stated retention; (2) proxy and tenant access to export/erase is denied by default and needs the SEC-07 grant model; (3) external storage partial failure needs a per-target state (PENDING, DONE, FAILED) with retry, so erase is never reported as one success.

## Remaining, blocked on providers or decisions

- SEC-10: Vault/KMS/provider rotation and outage, managed worker env leak probe with default isolation: need an authorized provider. A secret-source abstraction (env, file reference) would add a config contract; not started.
- SEC-11: durable correlation of audit with trace ID needs new audit columns (migration), still open; compensation, administrator and external-effect audit coverage not exercised here.
- SEC-07/13/14: memos above.

## Verification actually run

Disposable PostgreSQL 17.11 on 127.0.0.1:55614, `AIP_TEST_DATABASE_URL` set, shared external target directory.

- `cargo test --manifest-path spikes/spike-v3-write/Cargo.toml --locked --test audit_create`: `test created_rows_are_audited_and_refused_or_rolled_back_creates_are_not ... ok`. Before the final expectation fix the same test failed on real rows (the second upsert correctly audited as the `revise` update), kept in the history of this session.
- Whole spike-v3-write suite: 47 test binaries `ok`; the one failure (`uuid_ids`, expected audit `["42", id]`) was the old gap encoded in the test and was updated as described above, then `uuid_ids ... ok`.
- spike-v6-transport `--test audit --test audit_bd_idem_race --test encryption_e2e --test internal_upsert_journal --test bundle_http`: all ok (`every_committed_transition_leaves_one_audit_row_in_the_same_transaction ... ok` with the extension row keyed `now-14`).
- Full spike-v6-transport `--no-fail-fast`: 87 binaries ok. Failures are environmental or pre-existing and unrelated to audit: `tsc` not installed (`v12_typed`, `v13_idwire`, `v14`, `v16`, declared filter SDK test; "tsc 실행 실패: No such file or directory"), and `client_codes` (`CLIENT.NETWORK_ERROR is documented as TypeScript only but appears outside Python's retry classification`), not touched by this work.
- spike-v4-worker `--no-fail-fast`: 23 binaries ok; failures only where `AIP_TEST_MONGO_URL` / `AIP_TEST_REDIS_URL` are required (`native_capabilities`, `principal_uuid_mongo`).
- `cargo test -p aip-service --test audit_cli`, `-p aip-cli --test least_privilege --test service_flow --test http_blackbox`: ok (13 passed for service_flow).
- `cargo test -p aip-auth --lib debug`, `-p aip-execution --lib lease_debug`, `-p aip-migrate --features mysql --lib debug_redaction`: 1 passed each. `cargo check --workspace --all-targets --features aip-service/mysql`: finished; `cargo fmt --check` clean for the workspace and the three touched spikes.
- Not run: MySQL/MariaDB adapter tests (no MySQL 8.4 locally), Linux managed workflow dispatch (see final report for any run IDs).

## Linux managed run

`focused-recovery.yml` dispatched on main at `ff363f3d101fab55c7afcc9c82b0a60499e570c5` (contains both code commits `6863e072`, `8135c9e1`): run `51921568657`, conclusion success (jobs `data-regressions` and `dependency-candidate` success). Its data job runs the whole spike-v3-write suite with `audit_create` and the updated `uuid_ids`. spike-v6 audit tests were verified locally only.
