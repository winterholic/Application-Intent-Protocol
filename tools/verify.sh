#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

# These suites need a complete checkout, Node and Python, but no compiled
# AIP binary, npm installation, credentials, database or network service.
# Keep one source of truth for the portable subset and the full manual gate.
portable_node_tests=(
  product/tests/sdk-source/wire-json.test.ts
  product/tests/sdk-relocation.test.mjs
  product/tests/service-process.test.mjs
  product/tests/verification-args.test.mjs
  product/tests/smoke-options.test.mjs
  product/tests/upgrade-drill.test.mjs
  product/tests/sdk-source/json-validation.test.ts
  product/tests/sdk-source/websocket.test.ts
  product/tests/sdk-neutral-cache-policy.test.ts
  product/tests/fixtures/expr-apps/lib/results.test.mjs
  product/tests/fixtures/expr-apps/lib/evidence.test.mjs
  product/tests/fixtures/expr-apps/lib/unit-lifecycle.test.mjs
  product/tests/fixtures/expr-apps/lib/service-process.test.mjs
  spikes/spike-v6-transport/tests/fixtures/job-data/data.test.mjs
  plan-docs/backend-capability/check-crosswalk.test.mjs
  plan-docs/backend-capability/status-report.test.mjs
  tools/product-standard-queue.test.mjs
  product/tests/author-ledger-contract.test.mjs
  product/tests/template-input.test.mjs
  product/tests/sdk-operation-stream-receipt.test.ts
  product/tests/sdk-cache-ownership.test.ts
  product/tests/privacy-erase-consistency.test.ts
  tools/benchmark_kit/pilots/compare-public-draft.test.mjs
  tools/benchmark_kit/pilots/run-public-draft.test.mjs
  product/tests/declarations-contract-parity.test.mjs
  product/tests/session-lifecycle.test.mjs
  product/tests/sdk-neutral-aggregate-receipts.test.ts
  product/tests/sdk-source/grouped-report.test.ts
  product/tests/sdk-source/window.test.ts
  product/tests/sdk-neutral-http-framing.test.ts
  product/tests/sdk-source/request-id.test.ts
  product/tests/sdk-neutral-session-timeline.test.ts
  product/tests/sdk-neutral-job-cache.test.ts
  product/tests/sdk-neutral-write-journal.test.ts
  product/tests/sdk-bulk-failures.test.ts
  product/tests/sdk-source/read-sse-refusal.test.ts
  product/tests/sdk-source/query-websocket.test.ts
  product/tests/sdk-source/operation-stream.test.ts
  product/tests/sdk-source/scalar-validation.test.ts
  product/tests/sdk-source/traverse-many.test.ts
  product/tests/sdk-source/status-wait.test.ts
  product/tests/sdk-parity-matrix.test.mjs
  product/tests/sdk-parity-wire.test.mjs
  product/tests/sdk-accounts.test.ts
  product/tests/sdk-accounts-cookie.test.ts
  product/tests/sdk-accounts-cookie-parity.test.mjs
  product/tests/sdk-accounts-parity.test.mjs
  product/tests/sdk-accounts-types.test.mjs
  product/tests/sdk-neutral-jobs-direct.test.ts
  product/tests/job-compensation-sdk.test.mjs
  product/tests/sdk-neutral-job-uuid-framing.test.ts
  product/tests/sdk-source/privacy.test.ts
  product/tests/sdk-source/rag.test.ts
  product/tests/sdk-source/infrastructure.test.ts
  product/tests/sdk-source/declarations.test.ts
  product/tests/sdk-source/operations.test.ts
)
# The base SDK test module also contains generated-binding/package tests.
# Select its portable class here; the full gate still runs the entire module.
portable_python_sdk_tests=(
  product.tests.python_sdk_test.PythonSdkTest
  product.tests.python_sdk_bulk_failures_test
  product.tests.python_sdk_contract_test
  product.tests.python_sdk_wire_json_test
  product.tests.python_sdk_compatibility_reads_test
  product.tests.python_sdk_operation_stream_test
  product.tests.python_sdk_read_sse_test
  product.tests.python_sdk_read_ws_test
  product.tests.python_sdk_event_ws_test
  product.tests.python_sdk_privacy_test
  product.tests.python_sdk_privacy_erase_consistency_test
  product.tests.python_sdk_infrastructure_test
  product.tests.python_sdk_declarations_test
  product.tests.python_sdk_tenant_test
  product.tests.python_sdk_on_behalf_of_test
  product.tests.python_sdk_accounts_test
)
verify_portable_python() {
  local status=0 rc first_stage='' first_command=''
  local -a data_command=(python3 -m unittest discover -s spikes/spike-v6-transport/tests/fixtures/job-data -p 'test_data.py')
  local -a worker_command=(python3 -W error::ResourceWarning spikes/spike-v4-worker/tests/python_frame_limit.py -v)
  # Portable mode has no locator dependency; the full gate has sourced it.
  if declare -F aip_verify_stage >/dev/null; then aip_verify_stage "portable Python job-data fixtures"; fi
  if "${data_command[@]}"; then :; else
    status=$?
    first_stage="portable Python job-data fixtures"
    printf -v first_command '%q ' "${data_command[@]}"
  fi
  if declare -F aip_verify_stage >/dev/null; then aip_verify_stage "portable Python worker frame and lifecycle tests"; fi
  if "${worker_command[@]}"; then :; else
    rc=$?
    if (( status == 0 )); then
      status=$rc
      first_stage="portable Python worker frame and lifecycle tests"
      printf -v first_command '%q ' "${worker_command[@]}"
    fi
  fi
  if (( status != 0 )) && declare -F aip_verify_stage >/dev/null; then
    aip_verify_stage "$first_stage"
    aip_verify_fail "$status" "$first_command"
  fi
  return "$status"
}

if [[ "${1:-}" == --portable ]]; then
  if (( $# != 1 )); then
    printf 'Usage: bash tools/verify.sh --portable\n' >&2
    exit 2
  fi
  for program in node python3; do
    if ! command -v "$program" >/dev/null 2>&1; then
      printf 'Missing verification tool: %s\n' "$program" >&2
      exit 1
    fi
  done
  status=0
  node --experimental-strip-types --test "${portable_node_tests[@]}" || status=$?
  # Collect independent Python evidence even if Node fails.
  verify_portable_python || { rc=$?; if (( status == 0 )); then status=$rc; fi; }
  # Full verification runs the complete read-rows module with generated bindings.
  # The portable run selects only source-local classes.
  python3 -W error::ResourceWarning -m unittest "${portable_python_sdk_tests[@]}" \
    product.tests.python_sdk_read_rows_test.ReadSelectionCardinalityTest \
    product.tests.python_sdk_read_rows_test.ReportStoredIntegerValidationTest || { rc=$?; if (( status == 0 )); then status=$rc; fi; }
  if (( status != 0 )); then exit "$status"; fi
  printf 'AIP portable verification passed (not the full release gate).\n'
  exit 0
fi

source "$(pwd)/scripts/verify-safe-locator.sh"

for program in cargo node npm psql python3; do
  if ! command -v "$program" >/dev/null 2>&1; then
    printf 'Missing verification tool: %s\n' "$program" >&2
    exit 1
  fi
done
# One compiler for every run of this gate: the version pinned in rust-toolchain.toml. The check prints it into the log,
# and refuses a different rustc (a newer stable has added clippy lints that failed a SHA which had passed).
aip_verify_stage "pinned Rust toolchain"
bash scripts/rust-toolchain.sh check
aip_verify_stage "pinned Python typecheck tool selection"
python3 scripts/python_typecheck_tools.py check
# The checker environment and the Python running analysis/schema tools need
# not be the same. Do not search for another interpreter if the selected one fails.
tooling_python="${AIP_TOOLING_PYTHON-python3}"
aip_verify_stage "analysis Python jsonschema dependency"
"$tooling_python" scripts/python_typecheck_tools.py analysis
if [[ ! -x spikes/spike-0-ts/node_modules/.bin/tsc ]]; then
  printf 'Install the historical test toolchain: npm ci --prefix spikes/spike-0-ts\n' >&2
  exit 1
fi

if [[ ! -x product/sdk-toolchain/node_modules/.bin/tsc ]]; then
  printf 'Install the product SDK toolchain: npm ci --prefix product/sdk-toolchain\n' >&2
  exit 1
fi

# Compile-time DB guard validates the explicit DSNs and matching non-default PGPORT
# before psql or any database-backed test can connect.
aip_verify_stage "explicit database guard tests"
cargo test -p aip-test-support --features strict-db --locked
aip_verify_stage "dedicated PostgreSQL fixture readiness"
psql -X -q "$AIP_TEST_DATABASE_URL" -Atc 'SELECT 1'
# Lints do not depend on one another. Collect their failures in one pass while
# keeping the database guard above fatal and runtime tests below gated on success.
first_check_status=0
first_check_stage=''
first_check_command=''
verify_independent() {
  local stage="$1"
  shift
  aip_verify_stage "$stage"
  if "$@"; then
    return 0
  else
    local status=$?
    printf 'Verification failed: %s (exit %s)\n' "$stage" "$status" >&2
    if (( first_check_status == 0 )); then
      first_check_status=$status
      first_check_stage=$stage
      printf -v first_check_command '%q ' "$@"
    fi
  fi
}
verify_independent "product engine source ownership" python3 tools/check-engine-ownership.py
verify_independent "Rust formatting" cargo fmt --all --check
if [[ -n "${AIP_VERIFY_CLIPPY_OUTPUT_DIR:-}" ]]; then
  verify_independent "workspace library and binary clippy" aip_verify_capture_command "$AIP_VERIFY_CLIPPY_OUTPUT_DIR" cargo clippy --workspace --lib --bins --locked -- -D warnings
else
  verify_independent "workspace library and binary clippy" cargo clippy --workspace --lib --bins --locked -- -D warnings
fi
verify_independent "auth migrate service all-target clippy" cargo clippy -p aip-auth -p aip-migrate -p aip-service --all-targets --locked -- -D warnings
# The PoC runtime is an optional aip-cli package; its end-to-end tests only build with the feature.
verify_independent "PoC runtime all-target clippy" cargo clippy -p aip-cli --features poc-runtime --all-targets --locked -- -D warnings
# The MySQL adapter is an optional package too: its code and live tests (ignored without a container) must stay lint-clean and compile.
verify_independent "MySQL migrate service CLI all-target clippy" cargo clippy -p aip-migrate -p aip-service -p aip-cli --features mysql,aip-cli/mysql --all-targets --locked -- -D warnings
# The excluded engine crates were not linted before; a clippy regression in one (spike-v6 server.rs) reached main unnoticed.
# spike-v11-dev-checks is a product engine too: aip-service calls it on the `load` path. spike-v7-migrate is deliberately absent:
# nothing in the product depends on it (aip-migrate is a separate implementation), see product/VALIDATION.md.
for engine in spike-v1-fixture spike-v2-read spike-v3-write spike-v4-worker spike-v5-sdk spike-v6-transport spike-v11-dev-checks; do
  verify_independent "rust engine clippy: $engine" cargo clippy --manifest-path "spikes/$engine/Cargo.toml" --all-targets --locked --target-dir target -- -D warnings
done
# Legacy import is isolated from runtime builds but remains part of the migration gate.
verify_independent "crypto all-feature clippy" cargo clippy -p aip-crypto --all-targets --all-features --locked -- -D warnings
if (( first_check_status != 0 )); then
  aip_verify_stage "$first_check_stage"
  aip_verify_fail "$first_check_status" "$first_check_command"
fi
# Each engine owns its test setup. Collect independent runtime failures too;
# retain Cargo's failed-test exit and run other test binaries with --no-fail-fast.
# The DB guard and successful lint gate above remain mandatory prerequisites.
verify_independent "workspace runtime tests" cargo test --workspace --locked --no-fail-fast
verify_independent "crypto all-feature tests" cargo test -p aip-crypto --all-features --locked --no-fail-fast
verify_independent "PoC runtime tests" cargo test -p aip-cli --features poc-runtime --locked --no-fail-fast
# These product engines are path dependencies excluded from the root workspace.
# v4 (worker) and v6 (transport) are included because their regressions (S-24) were otherwise caught only by CI.
for engine in spike-v1-fixture spike-v2-read spike-v3-write spike-v4-worker spike-v5-sdk spike-v6-transport spike-v11-dev-checks; do
  verify_independent "rust engine tests: $engine" cargo test --manifest-path "spikes/$engine/Cargo.toml" --locked --target-dir target --no-fail-fast
done
if (( first_check_status != 0 )); then
  aip_verify_stage "$first_check_stage"
  aip_verify_fail "$first_check_status" "$first_check_command"
fi
# The Socket.IO-compatible transport (WBS 7.2.6) is also run with the real socket.io-client the FaceReview player locks
# (4.8.3, pinned by package-lock.json). Lifecycle scripts stay off: only the library files are installed.
aip_verify_stage "install Socket.IO integration fixture"
npm ci --ignore-scripts --no-audit --no-fund --prefix spikes/spike-v6-transport/tests/socketio-client
aip_verify_stage "Socket.IO live transport tests"
cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --target-dir target --test socketio_transport -- --ignored
# Pure-Python checks of the FaceReview extensions (the first-frame session setup of WBS 7.2.6 has no server in this step).
aip_verify_stage "FaceReview Python extension fixtures"
python3 -m unittest discover -s product/tests/fixtures/facereview-mysql/extensions -p 'test_*.py'
verify_portable_python
# The legacy prototype imports the shared generator and must export every binding type it emits.
# Keep its CLI and committed lock file in the product gate so an SDK change cannot silently break it.
aip_verify_stage "prototype CLI binding compatibility"
cargo test --manifest-path prototype/Cargo.toml --test cli --locked --target-dir target
# The update smoke executes the product CLI; rebuild before its installed-SDK test.
aip_verify_stage "product CLI build for SDK contracts"
cargo build -p aip-cli --locked
# Worker authoring declarations are private local outputs and require the compiled
# CLI and installed typecheckers. Use the OS temp parent, not a CI TMPDIR under
# the source checkout; the command's outside-checkout/no-clobber guard stays active.
aip_verify_stage "private local Worker author contracts"
TMPDIR=/tmp AIP_BIN="$PWD/target/debug/aip" AIP_TSC="$PWD/product/sdk-toolchain/node_modules/.bin/tsc" \
  node --test product/tests/local-worker-author-contract.test.mjs
# Reuse the prototype CLI just built above, including when its standalone target is absent.
export AIP_PROTOTYPE_BINARY="$PWD/target/debug/aip-prototype"
aip_verify_stage "Node SDK, app and transport regression"
node --test \
  "${portable_node_tests[@]}" \
  porting/facereview/ui-overlay/tests/adminAdapter.test.ts \
  porting/facereview/ui-overlay/tests/adminDashboardStatus.test.ts \
  porting/facereview/ui-overlay/tests/adminReadAdapter.test.ts \
  porting/facereview/ui-overlay/tests/authAdapter.test.ts \
  porting/facereview/ui-overlay/tests/mypageAdapter.test.ts \
  porting/facereview/ui-overlay/tests/readAdapter.test.ts \
  porting/facereview/ui-overlay/tests/sessionClient.test.ts \
  porting/facereview/ui-overlay/tests/writeAdapter.test.ts \
  spikes/spike-v6-transport/client/upsert.test.ts \
  spikes/spike-v6-transport/client/v12-contract.test.ts \
  spikes/spike-v6-transport/client/v13-binding.test.ts \
  spikes/spike-v6-transport/client/v14-envelope.test.ts \
  spikes/spike-v6-transport/client/bundle-result-ids.test.ts \
  product/tests/general-update.test.mjs \
  product/tests/postgres-guard.test.mjs \
  product/tests/postgres-paired-fixture-guard.test.mjs \
  product/tests/uuid-external.test.mjs \
  product/tests/ordinary-inspection-adoption-native.test.mjs \
  product/tests/ordinary-policy-cache-dependency-native.test.mjs \
  product/tests/memoir-folder-rename.test.mjs \
  product/tests/sdk-package.test.mjs \
  product/tests/sdk-compatibility-catalog.test.mjs \
  product/tests/compat-inspect.test.mjs \
  product/tests/compat-client-selection.test.mjs \
  product/tests/effective-config-diff.test.mjs \
  product/tests/sdk-json-integer-read.test.ts \
  product/tests/aggregate-authoring-catalog.test.mjs \
  product/tests/aggregate-sidecar.test.mjs \
  product/tests/write-sidecar.test.mjs \
  product/tests/window-sidecar.test.mjs \
  product/tests/rule-refusal-sidecar.test.mjs \
  product/tests/compose-sidecar.test.mjs \
  product/tests/compose-patch-sdk.test.mjs \
  product/tests/bundle-compose-created-sdk.test.mjs \
  product/tests/filtered-report-sdk.test.mjs \
  product/tests/sdk-type-rejection.test.mjs \
  product/tests/python-type-rejection.test.mjs \
  prototype/tests/sdk-package.test.mjs \
  prototype/tests/read-decoder.test.mjs \
  product/tests/package-boundaries.test.mjs \
  product/tests/app-manifest.test.mjs \
  product/tests/app-package.test.mjs \
  product/tests/app-deploy.test.mjs \
  product/tests/smoke-package-name.test.mjs \
  product/tests/doc-aip-examples.test.mjs \
  product/tests/adopt-existing-db.test.mjs \
  product/tests/sdk-accounts-service.test.mjs \
  product/tests/doc-drift.test.mjs \
  product/tests/author-workflow.test.mjs \
  product/tests/author-kit.test.mjs \
  product/tests/dev-fixture.test.mjs \
  product/tests/public-declarations-parity.test.mjs \
  product/tests/public-declarations-neutral-sdk.test.mjs \
  product/tests/author-loop.test.mjs \
  product/tests/templates.test.mjs \
  product/tests/fresh-checkout.test.mjs \
  product/tests/failure-contract-parity.test.mjs \
  product/tests/dev-jwt.test.mjs \
  product/tests/external-create-order.test.mjs \
  product/tests/google-storage-provider.test.mjs \
  spikes/spike-v6-transport/client/uuid.test.ts \
  spikes/spike-v6-transport/client/extension-rejection.test.ts \
  product/tests/version-input.test.mjs \
  product/tests/wire-error-retry-parity.test.mjs \
  product/tests/capabilities-canonical.test.mjs \
  product/tests/fixtures/ordinary-receipt-ledger/manifest.test.mjs \
  product/tests/fixtures/ordinary-receipt-ledger/targeted-manifest.test.mjs \
  product/tests/fixtures/calibration-reference/reference-designations.test.mjs \
  product/tests/fixtures/ordinary-receipt-ledger/review-envelope.test.mjs \
  product/tests/final17-t1-probes.test.mjs
aip_verify_stage "Python SDK, release and product regression"
python3 -W error::ResourceWarning -m unittest product.tests.google_storage_provider_test product.tests.password_auth_test product.tests.python_sdk_test "\${portable_python_sdk_tests[@]:1}" product.tests.python_sdk_read_rows_test product.tests.dedicated_db_test product.tests.test_facereview_ui_browser_evidence product.tests.test_facereview_write_deployments product.tests.test_facereview_e2e_suites product.tests.test_rust_lint_gate product.tests.test_release_candidate_required
aip_verify_stage "Python public declarations schema regression"
"$tooling_python" -W error::ResourceWarning -m unittest product.tests.public_declarations_schema_test
aip_verify_stage "feature catalog document is current (DX-01)"
python3 tools/feature_catalog_doc.py
# Repository tooling tests that no gate ran before (F-05): FaceReview/Infisical inventories and the storage evidence finisher.
aip_verify_stage "repository tool regressions"
"$tooling_python" -W error::ResourceWarning -m unittest discover -s tools -p 'test_*.py'
aip_verify_stage "repository script regressions"
# The product CLI is built above, so a missing CLI must fail the real-CLI projection tests, not skip them.
AIP_REQUIRE_REAL_CLI=1 "$tooling_python" -W error::ResourceWarning -m unittest discover -s scripts -p 'test_*.py'

# Test feature combinations can replace target/debug/aip; rebuild the product last.
aip_verify_stage "final product CLI build"
cargo build -p aip-cli --locked
# Run only the guaranteed-refusal regression contracts. The same file also contains owner-decision residual probes,
# which are intentionally outside this required verification path.
aip_verify_stage "guaranteed policy refusal regressions"
AIP_BIN=target/debug/aip node --test --test-name-pattern='^(a transition the caller may not make|a create the caller may not make)' product/tests/policy-residual-paths.test.mjs
printf 'AIP core verification passed.\n'
