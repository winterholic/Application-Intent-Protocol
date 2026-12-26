#!/usr/bin/env bash
# HTTP-06: runs the user OAuth authorization-code test against a real, throwaway Keycloak container (disposable fixture
# credentials from the realm file, no external account). Needs docker, python3 and the test PostgreSQL (AIP_TEST_DATABASE_URL).
#   AIP_KEYCLOAK_IMAGE      image to run (default quay.io/keycloak/keycloak:26.0)
#   AIP_KEYCLOAK_CONTAINER  container name (default aip-test-keycloak-user-oauth)
#   AIP_KEYCLOAK_PORT       published loopback port (default 9645)
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
image="${AIP_KEYCLOAK_IMAGE:-quay.io/keycloak/keycloak:26.0}"
name="${AIP_KEYCLOAK_CONTAINER:-aip-test-keycloak-user-oauth}"
port="${AIP_KEYCLOAK_PORT:-9645}"
realm="$repo_root/spikes/spike-v6-transport/tests/fixtures/keycloak/aip-realm.json"
cleanup() { docker rm -f "$name" >/dev/null 2>&1 || true; }
trap cleanup EXIT
cleanup
docker run -d --name "$name" -p "127.0.0.1:$port:8080" \
  -e KC_BOOTSTRAP_ADMIN_USERNAME=admin -e KC_BOOTSTRAP_ADMIN_PASSWORD=fixture-admin-pw \
  -v "$realm:/opt/keycloak/data/import/aip-realm.json:ro" "$image" start-dev --import-realm >/dev/null
for _ in $(seq 1 90); do
  curl -fs "http://127.0.0.1:$port/realms/aip/.well-known/openid-configuration" >/dev/null 2>&1 && ready=1 && break
  sleep 2
done
[ "${ready:-0}" = 1 ] || { docker logs "$name" | tail -30 >&2; echo "ERROR: Keycloak did not become ready" >&2; exit 1; }
AIP_TEST_KEYCLOAK_URL="http://127.0.0.1:$port" cargo test --manifest-path "$repo_root/spikes/spike-v6-transport/Cargo.toml" \
  ${AIP_CARGO_LOCKED:---locked} --test user_oauth -- --ignored --nocapture keycloak
