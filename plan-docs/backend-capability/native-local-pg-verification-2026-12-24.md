# Local native PostgreSQL and CLI verification — 2026-12-24

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Scope: exact main `db7aae2fabd5c44fc2bfd192487218a1cfff9a18`. Partial execution evidence for OPS-05, OPS-03, and SEC-04. No WBS acceptance promotion, release, deployment, or production database access.

## Environment

Official Rust 1.98.1 (compiler and Cargo), PostgreSQL 17.12 from a signed Debian snapshot, and an isolated synthetic local database with an explicit loopback, non-default port and test/admin DSNs. PostgreSQL was initialized, started and queried with SQL, and stopped after the suites. No existing application database, real user records, or external service credentials were used. The native commands ran from an exact current-main checkout with locked dependencies and serial test threads.

## Actual executed suites: 10/10 passed

```sh
cargo test -p aip-migrate --test adopt --test foreign_shared_uniqueness \
  --test typed_id_columns --test uuid_migration --test online_backfill --locked -- --test-threads=1
cargo test --manifest-path spikes/spike-v3-write/Cargo.toml \
  --test create_ref_visibility --test internal_transition --test foreign_key_refusal \
  --locked -- --test-threads=1
```

The five migration targets returned 7 passed and 0 failed:

- `adoption_preserves_data_and_committed_idempotency`
- `external_mailbox_uniqueness_refuses_legacy_duplicates_without_deleting_them`
- `a_blocked_migration_gives_up_at_the_lock_timeout_changes_nothing_and_can_be_retried`
- `backfill_values_with_quotes_and_backslashes_are_stored_verbatim`
- `required_backfill_adds_the_column_without_rewriting_or_updating_rows`
- `migration_adds_a_nullable_self_reference_with_a_foreign_key`
- `an_owned_numeric_app_can_add_uuid_resources_and_backfill_uuid_refs`

The three write targets returned 3 passed and 0 failed:

- `a_created_row_may_only_reference_rows_the_caller_can_read`
- `immediate_and_deferred_foreign_keys_are_definite_refusals_on_all_write_paths`
- `an_internal_transition_is_refused_on_every_public_path_and_runs_with_the_internal_knob`

The full locked product CLI also built successfully: `cargo build -p aip-cli --locked`, exit 0, 6m 17s. The Node 26.15.1 and TypeScript 7.0.2 prerequisites were installed from the pinned dependency closure. The subsequent attempt to run the external PostgreSQL adoption/SDK tests did not yield a valid test receipt because the environment blocked network access to the npm registry. The isolated cloud worktree was no longer available after reconnection; this note records the observed command results, not archived raw logs or a complete native matrix.

## Remaining acceptance

OPS-05: the previous RC33 MySQL adoption/drift/fence execution evidence and these PostgreSQL migration results are complementary but do not replace current external PostgreSQL product adoption tests. Execute [historical source retired] with the actual built CLI, pinned SDK toolchain and a guarded isolated database. Verify external permissions, original data, explicit no-business-DDL adoption, constraints, and drift/fence refusal. Do not infer support for every schema shape.

OPS-03: real large concurrent fixture, interrupted/restarted migration and compatibility-window proof remain separate. SEC-04: copied/delegated references and relation-race acceptance remain separate.

EXEC-08 draft [#24](https://github.com/winterholic/Application-Intent-Protocol/pull/24) compiled with the actual Rust and PostgreSQL setup, but configured worker startup failed in the isolated cloud; a separate Bubblewrap probe was denied permission to create a NETLINK_ROUTE socket. Required isolation is not disabled to obtain a passing result. Native worker-backed HTTP acceptance and the full exact-SHA RC remain blocked.

Current checklist remains 30/126 DONE, 92 IN_PROGRESS, 4 BLOCKED_DECISION, RELEASE_BLOCKED. No automatic CI or release action has been enabled.
