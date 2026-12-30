# Independent adopted equipment-inspection register

A fictional safety register on a pre-existing PostgreSQL schema validates the ordinary product path. An inspector can create one record per instrument/day, use an existing database-assigned UUID and defaults, and correct note/severity under revision control. Public visibility follows instrument availability and withdrawal; write permission remains owner-scoped. The immutable inspector/slot and bounded severity rules are independent domain requirements.

The native suite introspects the source schema and adopts metadata/views without business DDL, checks idempotent adoption, uses a separate runtime role (initial lock denial, minimal primary-key column grants, no business schema CREATE), installs the built TS SDK, consumes generated Python bindings from local SDK source, and executes real HTTP writes/reads. It verifies protected defaults, Unicode/code-point bounds, public read versus write authorization, relation projection, duplicate/replay, partial patch, concurrent CAS, atomic rollback, committed-response-loss recovery, retained soft withdrawal, parent visibility, and fail-closed schema drift. The existing DB-default-dependent policy advisory remains deliberate; no strict-policy migration decision is implied.

Run in an isolated PostgreSQL fixture environment with explicit guarded AIP_TEST_DATABASE_URL and AIP_TEST_ADMIN_URL, built exact AIP CLI and pinned TS toolchain:

    npm ci --prefix product/sdk-toolchain --ignore-scripts --no-audit --no-fund
    cargo build -p aip-cli --locked
    node --test product/tests/ordinary-inspection-adoption-native.test.mjs

Only an owned synthetic database and role are created and cleaned up. The existing mandatory Verify selector invokes this native test, not a mock or compiler-only check. The Python SDK is imported from its source package, not a wheel-install test. No existing app, actual external provider, MySQL, Worker, production data or full release claim.
