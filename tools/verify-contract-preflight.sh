#!/usr/bin/env bash
# Fast, DB-free developer preflight. This is not the release/acceptance gate.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

case "${1-all}" in
  all|sdk|compile) mode="${1-all}" ;;
  *) printf 'Usage: bash tools/verify-contract-preflight.sh [all|sdk|compile]\n' >&2; exit 2 ;;
esac
if (( $# > 1 )); then
  printf 'Expected at most one mode\n' >&2
  exit 2
fi
source_sha=$(git rev-parse HEAD)
source_dirty=$(git status --porcelain=v1 --untracked-files=all --ignore-submodules=none)
printf 'Preflight source SHA: %s\n' "$source_sha"
if [[ -n "$source_dirty" ]]; then
  printf 'Working tree is dirty: results are not fixed-SHA evidence.\n' >&2
fi
failed=0
passed=0
failures=0
stage() {
  local label="$1"
  shift
  printf '\n--- %s ---\n' "$label"
  if "$@"; then
    printf 'PASS: %s\n' "$label"
    passed=$((passed + 1))
  else
    local status=$?
    printf 'FAIL: %s (exit %s)\n' "$label" "$status" >&2
    failed=1
    failures=$((failures + 1))
  fi
}

if [[ "$mode" != sdk ]]; then
  stage 'workspace formatting' cargo fmt --all --check
  for engine in aip-definition aip-read aip-write aip-worker aip-sdk-gen aip-transport aip-definition-checks; do
    stage "engine formatting: $engine" cargo fmt --manifest-path "crates/$engine/Cargo.toml" --all --check
  done
  stage 'workspace all-target compile' cargo check --workspace --all-targets --locked
  stage 'PoC runtime all-target compile' cargo check -p aip-cli --features poc-runtime --all-targets --locked
  stage 'MySQL product all-target compile' cargo check -p aip-migrate -p aip-service -p aip-cli --features mysql,aip-cli/mysql --all-targets --locked
  stage 'external broker all-target compile' cargo check -p aip-execution -p aip-service --features external-brokers --all-targets --locked
  stage 'crypto all-feature all-target compile' cargo check -p aip-crypto --all-features --all-targets --locked
  # Independent workspaces are not covered by the root Cargo check.
  # Check test targets without executing the DB/worker fixtures.
  for engine in aip-definition aip-read aip-write aip-worker aip-sdk-gen aip-transport aip-definition-checks; do
    stage "engine all-target compile: $engine" cargo check --manifest-path "crates/$engine/Cargo.toml" --all-targets --locked --target-dir target
  done
  stage 'prototype CLI test compile' cargo check --manifest-path prototype/Cargo.toml --test cli --locked --target-dir target
fi
if [[ "$mode" != compile ]]; then
  stage 'TypeScript transport unit contracts' node --experimental-strip-types --test \
    crates/aip-transport/client/json-validation.test.ts \
    crates/aip-transport/client/session.test.ts \
    crates/aip-transport/client/recovery.test.ts \
    crates/aip-transport/client/operations.test.ts \
    crates/aip-transport/client/operation-stream.test.ts \
    crates/aip-transport/client/jobs.test.ts \
    crates/aip-transport/client/infrastructure.test.ts \
    crates/aip-transport/client/rag.test.ts \
    crates/aip-transport/client/scalar-validation.test.ts \
    crates/aip-transport/client/aggregate.test.ts \
    crates/aip-transport/client/job-cache.test.ts \
    crates/aip-transport/client/websocket.test.ts \
    crates/aip-transport/client/hardening.test.ts \
    crates/aip-transport/client/request-id.test.ts \
    crates/aip-transport/client/unsettled-codes.test.ts \
    crates/aip-transport/client/v14-envelope.test.ts \
    crates/aip-transport/client/bundle-result-ids.test.ts
  stage 'Python injected transport and boundary contracts' python3 -W error::ResourceWarning -m unittest \
    product.tests.python_sdk_test.PythonSdkTest \
    product.tests.python_sdk_test.RequestIdTest \
    product.tests.python_sdk_test.TransportBoundaryTest \
    product.tests.python_sdk_test.RetryMetadataTest \
    product.tests.python_sdk_test.ExtensionAndTokenTest
fi
end_sha=$(git rev-parse HEAD)
end_dirty=$(git status --porcelain=v1 --untracked-files=all --ignore-submodules=none)
printf '\nPreflight stages: %s passed, %s failed.\n' "$passed" "$failures"
if [[ "$source_sha" != "$end_sha" || -n "$source_dirty" || -n "$end_dirty" ]]; then
  printf 'Preflight provenance: NOT fixed-SHA evidence (start=%s end=%s).\n' "$source_sha" "$end_sha" >&2
  failed=1
else
  printf 'Preflight provenance: matching clean start/end SHA %s (not proof against intermediate edits).\n' "$source_sha"
fi
printf 'Preflight completed (not release acceptance).\n'
exit "$failed"
