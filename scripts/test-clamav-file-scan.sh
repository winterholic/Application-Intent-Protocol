#!/usr/bin/env bash
# RT-05: runs the quarantine/scan tests against a real, throwaway ClamAV clamd container (no external account; signatures are
# downloaded at start, so the first start takes a minute or two). Needs docker and the test PostgreSQL (AIP_TEST_DATABASE_URL);
# the MySQL test also needs AIP_TEST_MYSQL_URL.
#   AIP_CLAMAV_IMAGE      image to run (default clamav/clamav:stable, amd64 only; use clamav/clamav-debian:stable on arm64)
#   AIP_CLAMAV_CONTAINER  container name (default aip-test-clamav)
#   AIP_CLAMAV_PORT       published loopback port (default 33100)
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
image="${AIP_CLAMAV_IMAGE:-clamav/clamav:stable}"
name="${AIP_CLAMAV_CONTAINER:-aip-test-clamav}"
port="${AIP_CLAMAV_PORT:-33100}"
cleanup() { docker rm -f "$name" >/dev/null 2>&1 || true; }
trap cleanup EXIT
cleanup
docker run -d --name "$name" -p "127.0.0.1:$port:3310" "$image" >/dev/null
for _ in $(seq 1 120); do
  [ "$(printf 'PING\n' | { nc -w 2 127.0.0.1 "$port" 2>/dev/null || true; })" = "PONG" ] && ready=1 && break
  sleep 3
done
[ "${ready:-0}" = 1 ] || { docker logs "$name" | tail -30 >&2; echo "ERROR: clamd did not become ready" >&2; exit 1; }
export AIP_TEST_CLAMD="127.0.0.1:$port"
cargo test --manifest-path "$repo_root/spikes/spike-v6-transport/Cargo.toml" ${AIP_CARGO_LOCKED:---locked} --test file_scan -- --ignored --nocapture
if [ -n "${AIP_TEST_MYSQL_URL:-}" ]; then
  cargo test --manifest-path "$repo_root/Cargo.toml" -p aip-cli --features mysql --test mysql_file_scan -- --ignored --nocapture --test-threads=1
fi
