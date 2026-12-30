# SEC-07 / SEC-13 / SEC-14 follow-ups: implementation evidence (2026-12-26)

Designs: [SEC-14 consent gate and DB protection](../decisions/SEC-14-consent-gate-2026-12-26-claude.md), [SEC-07 owner binding](../decisions/SEC-07-owner-binding-2026-12-26-claude.md). Original evidence: sec07, sec13 and sec14 `-impl-2026-12-26-claude.md`. PostgreSQL only; MySQL refuses these features. No legal compliance is claimed.

## What closed and where

| Gap | Result | Source SHA |
| --- | --- | --- |
| SEC-14 HTTP tests for `anonymize`, `retain`, `WIRE.ERASE_BLOCKED_BY_REFERENCE` | `privacy_http::erase_dispositions_anonymize_retain_and_blocked_by_reference_are_honest_per_target` (fixture `tests/fixtures/privacy_dispositions.aip`) | `6b3cf195` |
| SEC-14 DB-level protection | Consent DELETE/TRUNCATE trigger (GUC plus open erase request), SECURITY DEFINER erase and redaction functions, startup refusal without them; test runs the server as the documented least-privilege role. Limits in the decision file (owner and superuser, runtime may open its own erase request, business tables not guarded) | `6b3cf195` |
| SEC-14 external object deletion | `LocalStore::erase_owner`, `S3Store::delete_object`, prefix sweep plus multipart abort, `WIRE.ERASE_UPLOADS_IN_FLIGHT` while a signed upload is live; local test in `privacy_http`, real MinIO test `live_erase_...` | `6b3cf195`, `b5e5e19c` |
| SEC-14 consent as policy predicate | Not as DSL. Delivered the operator-declared consent requirement enforced in the write transaction (`consent_gate.rs`, `privacy require-consent`, `WIRE.CONSENT_REQUIRED`). Reason for not adding a DSL predicate is in the decision file | `379f4f55` |
| SEC-13 startup refusal test | `the_server_refuses_to_start_when_privacy_is_configured_but_its_database_objects_are_missing` (no tables, and tables without functions) | `9618e588` |
| SEC-13 timing | Equal-path statements plus `min_response_ms`; median comparison with negative control | `9618e588` |
| SEC-07 subject-to-row ownership | Operator-declared binding (`delegation owner`), checked before judgement; default contract documented | `b435ca71` |
| MySQL `PRIVACY_UNSUPPORTED` | Refused in the MySQL infrastructure gate; test `privacy_mysql_refusal` (feature `mysql`) | `1e506cf6` |

## Executed verification (local PostgreSQL 17, port 55638; MinIO and MySQL notes below)

- `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --test privacy_http -- --test-threads=1`: `test result: ok. 11 passed; 0 failed; 1 ignored` (the ignored one is the live MinIO test), including the timing tests: medians start about 13.2/13.1/12.6 ms for fresh/taken/throttled and confirm about 11.6/12.7/11.9 ms for wrong/locked/absent, and the `should_panic` negative control passes.
- Live MinIO (container `aip-claude-secfu-minio`, image `chainguard/minio` RELEASE.2026-12-21, self-signed CA, removed afterwards): `cargo test ... --test privacy_http live_erase -- --ignored` gave `test live_erase_removes_the_accounts_objects_from_minio_and_waits_for_uploads_in_flight ... ok`; `cargo test -p aip-execution --test cloud_storage minio_https_actual -- --ignored` gave `1 passed`. That run found a wrong assumption of mine (S3 answers 204 for an absent key), fixed in `b5e5e19c` with the contract test and the doc comment corrected.
- `cargo test --manifest-path spikes/spike-v3-write/Cargo.toml --test delegation_owner --test consent_gate --test delegation`: all `ok` (owner binding: another person's row, mixed bulk, already-closed row, `$create` with another or missing owner, unbind, a process without the owner table, invalid field types; consent gate: no actor, delegated, withdrawn, other purpose, version mismatch, unreadable log).
- `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --test delegation_http`, `--test audit --test audit_scope`, `--test wire_codes --test client_codes` (goldens regenerated: `spec/wire-errors.md` gains `WIRE.CONSENT_REQUIRED` and four `WIRE.ERASE_*`): `ok`.
- `cargo test -p aip-service --test delegation_cli --test privacy_cli`: `ok` (owner and require-consent CLI validation). `cargo test -p aip-execution --test objects`: `15 passed`.
- `cargo test -p aip-service --features mysql --test privacy_mysql_refusal`: `1 passed` (no MySQL server needed: refusal happens before any connection). The lib test `mysql_service::...optional_adapter_combinations...` needs a Mongo fixture env var and fails locally without it; unrelated to this change.

## Linux CI (GitHub Actions, `gh workflow run <wf>.yml --ref main`)

- `worker-jobs-linux.yml` run 51947669204 at `d44e6647`: conclusion success. Step "SEC-07 delegated access, SEC-13 verification and SEC-14 consent/erase on PostgreSQL" success; it now also runs v3 `delegation_owner` and `consent_gate`, and `aip-execution --test objects` (including the Linux timing tests of `privacy_http`).
- `database-contracts.yml` run 51947671934 at `d44e6647`: conclusion success, including the new step "Verify a MySQL deployment refuses a privacy section at startup (PRIVACY_UNSUPPORTED)" (`privacy_mysql_refusal`).
- `object-storage.yml` run 51948462205 at `5a48377e`: the new step "Verify SEC-14 erase against the TLS MinIO fixture and PostgreSQL" succeeded (`live_erase_removes_the_accounts_objects_from_minio_and_waits_for_uploads_in_flight ... ok` against MinIO built from the pinned source release). The run's overall conclusion is failure because of the older step "Verify ListScan correction and collect exact evidence": its only failed label is `diff` (`git diff --check 921d3396...HEAD` reports trailing whitespace and blank lines at EOF in other workers' documents and scripts, none in files of this work; the other labels of that step passed). Earlier run 51947674753 at `d44e6647` had failed with `unexpected labels: pg-minio-erase` because the script added a label to that step's exact label set; fixed in `5a48377e` by selecting the erase test with `AIP_MINIO_ONLY=erase` in its own step. The previous successful run of this workflow is 48915235504 (`f61affe4`); the cause of the `diff` failure was not investigated beyond identifying that the reported files are not part of this work.
- `verify.yml` and `sdk-semantic-e2e.yml` were not dispatched again by this work (no SDK or generated-binding change; the new wire code only touches the registry and `spec/wire-errors.md`, whose goldens `wire_codes` and `client_codes` verify in the worker-jobs run).

## Known limits and not achieved

- Consent is not a definition-language predicate and reads are not consent-gated (decision file explains why and what a later decision would need).
- DB protection covers consent events and audit rows only; business tables remain deletable by the application through its own transitions.
- Owner binding does not scope reads and compares one declared field; an opaque (non-actor-id) subject is always refused on a bound operation.
- Timing tolerance is statistical; a heavily loaded runner may need the tolerance revisited (watch the CI results above).
- A database enabled by an earlier build must re-run `aip service privacy enable` (the server refuses to start otherwise, by design).
- MySQL has none of these features and refuses `privacy` with `PRIVACY_UNSUPPORTED`; delegation header refusal was already tested.
