#!/usr/bin/env bash
# Targeted lockfile refresh for the 2026-12-06 audit findings.
# Run from a clean checkout with Cargo, npm, and registry access.
# Never bypass an advisory or replace lockfile checksums manually.
set -euo pipefail
cd "$(dirname "$0")/.."

for tool in cargo npm git; do
  command -v "$tool" >/dev/null || { echo "Missing tool: $tool" >&2; exit 1; }
done
if [[ -n "$(git status --porcelain)" ]]; then
  echo "Use a clean checkout so the dependency diff can be reviewed independently." >&2
  exit 1
fi

manifests=(
  Cargo.toml
  prototype/Cargo.toml
  spikes/spike-v1-fixture/Cargo.toml
  spikes/spike-v2-read/Cargo.toml
  spikes/spike-v3-write/Cargo.toml
  spikes/spike-v4-worker/Cargo.toml
  spikes/spike-v5-sdk/Cargo.toml
  spikes/spike-v6-transport/Cargo.toml
  spikes/spike-v7-migrate/Cargo.toml
  spikes/spike-v11-dev-checks/Cargo.toml
)

for manifest in "${manifests[@]}"; do
  lock="$(dirname "$manifest")/Cargo.lock"
  cargo update --manifest-path "$manifest" -p serde_json --precise 1.0.157
  if grep -q '^name = "pin-project-lite"$' "$lock"; then
    # Cargo selects a compatible, non-yanked version; the audit below verifies it.
    cargo update --manifest-path "$manifest" -p pin-project-lite
  fi
  cargo metadata --manifest-path "$manifest" --locked --format-version 1 >/dev/null
done

# Keep the actual FaceReview client version rather than accepting npm audit --force
# (which proposed a downgrade of socket.io-client). Only override the vulnerable ws
# transitive dependency within major 8. Registry resolution and audit must succeed.
(
  cd spikes/spike-v6-transport/tests/socketio-client
  npm pkg set 'overrides.ws=^8.22.3'
  npm install --package-lock-only --ignore-scripts
  npm ci --ignore-scripts
  npm audit --audit-level=low
)

git diff --check
git diff --stat
bash tools/dependency-check.sh
echo 'Review the complete manifest/lockfile diff and run the affected tests before committing.'
