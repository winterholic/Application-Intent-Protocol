#!/usr/bin/env bash
# Fast, DB-free developer preflight. This is not the release/acceptance gate.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

case "${1:-all}" in
  all|sdk|compile) mode="${1:-all}" ;;
  *) printf 'Usage: bash tools/verify-contract-preflight.sh [all|sdk|compile]\n' >&2; exit 2 ;;
esac
if (( $# > 1 )); then
  printf 'Expected at most one mode\n' >&2
  exit 2
fi
printf 'Preflight source SHA: %s\n' "$(git rev-parse HEAD)"
if [[ -n "$(git status --porcelain)" ]]; then
  printf 'Working tree is dirty: results are not fixed-SHA evidence.\n' >&2
fi
failed=0
stage() {
  local label="$1"
  shift
  printf '\n--- %s ---\n' "$label"
  if "$@"; then
    printf 'PASS: %s\n' "$label"
  else
    local status=$?
    printf 'FAIL: %s (exit %s)\n' "$label" "$status" >&2
    failed=1
  fi
}

if [[ "$mode" != sdk ]]; then
  stage 'workspace formatting' cargo fmt --all --check
  stage 'workspace library and binary check' cargo check --workspace --lib --bins --locked
  stage 'MySQL product compile' cargo check -p aip-migrate -p aip-service -p aip-cli --features mysql,aip-cli/mysql --lib --bins --locked
  stage 'external broker compile' cargo check -p aip-execution -p aip-service --features external-brokers --lib --bins --locked
fi
if [[ "$mode" != compile ]]; then
  stage 'TypeScript transport unit contracts' node --test \
    spikes/spike-v6-transport/client/session.test.ts \
    spikes/spike-v6-transport/client/recovery.test.ts \
    spikes/spike-v6-transport/client/operations.test.ts \
    spikes/spike-v6-transport/client/jobs.test.ts \
    spikes/spike-v6-transport/client/infrastructure.test.ts \
    spikes/spike-v6-transport/client/scalar-validation.test.ts
  stage 'Python injected transport and boundary contracts' python3 -W error::ResourceWarning -m unittest \
    product.tests.python_sdk_test.PythonSdkTest \
    product.tests.python_sdk_test.RequestIdTest \
    product.tests.python_sdk_test.TransportBoundaryTest \
    product.tests.python_sdk_test.RetryMetadataTest \
    product.tests.python_sdk_test.ExtensionAndTokenTest
fi
printf '\nPreflight completed (not release acceptance).\n'
exit "$failed"
