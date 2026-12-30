#!/usr/bin/env bash
# 1.0 release gate evidence run (WBS 8.7). It never reads the working tree: everything runs from a fresh clone of a committed ref.
#
#   scripts/release-gate.sh --baseline <git-ref-of-the-previous-release> [--ref <git-ref>] [--out <fresh-directory>]
#
# Needs the dedicated test PostgreSQL (AIP_TEST_DATABASE_URL / AIP_TEST_ADMIN_URL on an explicit non-default port, no PG* variables),
# cargo, node, npm, python3, psql, pg_dump and pg_restore. Each step writes its own log and one line to summary.txt, so a later
# reader can see which command produced which result. The script stops at the first failing step.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ref="HEAD"
baseline=""
out=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --ref) ref="$2"; shift 2 ;;
    --baseline) baseline="$2"; shift 2 ;;
    --out) out="$2"; shift 2 ;;
    *) echo "usage: scripts/release-gate.sh --baseline <ref> [--ref <ref>] [--out <fresh-directory>]" >&2; exit 2 ;;
  esac
done
[[ -n "$baseline" ]] || { echo "--baseline is required: the upgrade drill needs the previous release to start from" >&2; exit 2; }
for variable in AIP_TEST_DATABASE_URL AIP_TEST_ADMIN_URL; do
  [[ -n "${!variable:-}" ]] || { echo "$variable must name the dedicated test PostgreSQL" >&2; exit 2; }
done

pg_bin_dir="${AIP_PG_BIN_DIR:-}"
if [[ -n "$pg_bin_dir" ]]; then
  [[ "$pg_bin_dir" == /* ]] || { echo "AIP_PG_BIN_DIR must be an absolute path: $pg_bin_dir" >&2; exit 2; }
  for program in psql pg_dump pg_restore; do
    [[ -x "$pg_bin_dir/$program" ]] || { echo "missing PostgreSQL client tool: $pg_bin_dir/$program" >&2; exit 2; }
  done
  export PATH="$pg_bin_dir:$PATH"
  for program in psql pg_dump pg_restore; do
    [[ "$(command -v "$program")" == "$pg_bin_dir/$program" ]] || {
      echo "release gate did not resolve $program from $pg_bin_dir" >&2
      exit 2
    }
  done
fi
for program in git cargo node npm python3 psql pg_dump pg_restore shasum; do
  command -v "$program" >/dev/null 2>&1 || { echo "missing tool: $program" >&2; exit 2; }
done

if ! server_version_num="$(psql -XAt --dbname "$AIP_TEST_ADMIN_URL" -c 'SHOW server_version_num')"; then
  echo "could not query PostgreSQL server_version_num before release regression" >&2
  exit 2
fi
if ! psql_version="$(psql --version)" || ! pg_dump_version="$(pg_dump --version)" || ! pg_restore_version="$(pg_restore --version)"; then
  echo "could not read PostgreSQL client versions before release regression" >&2
  exit 2
fi
bash "$repo_root/scripts/check-postgres-toolchain.sh" \
  "$server_version_num" "$psql_version" "$pg_dump_version" "$pg_restore_version"

sha="$(git -C "$repo_root" rev-parse --verify "$ref^{commit}")"
baseline_sha="$(git -C "$repo_root" rev-parse --verify "$baseline^{commit}")"
out="${out:-$(mktemp -d "${TMPDIR:-/tmp}/aip-release-gate-XXXXXX")}"
[[ ! -e "$out/summary.txt" ]] || { echo "$out already holds a run; pass a fresh --out" >&2; exit 2; }
mkdir -p "$out/logs"
# The verification child changes cwd to the clean clone; keep its evidence path absolute.
out="$(cd "$out" && pwd)"
summary="$out/summary.txt"
src="$out/src"
baseline_src="$out/baseline-src"
artifact="$out/artifact"

note() { printf '%s\n' "$*" | tee -a "$summary"; }
step() {
  local name="$1"; shift
  local log="$out/logs/$name.log"
  local started=$SECONDS
  if "$@" >"$log" 2>&1; then
    note "PASS  $name ($((SECONDS - started))s)  log=logs/$name.log"
  else
    local status=$?
    note "FAIL  $name ($((SECONDS - started))s)  exit=$status  log=logs/$name.log"
    if [[ "$name" == full-regression && -f "$out/logs/full-regression.failure.txt" ]]; then
      sed -n '/^stage=/p; /^exit_status=/p' "$out/logs/full-regression.failure.txt" >&2
    fi
    tail -n 25 "$log" >&2
    exit "$status"
  fi
}

note "release gate for $sha (baseline $baseline_sha) at $(date -u +%Y-%m-%dT%H:%M:%SZ)"
note "host: $(uname -srm); rustc: $(rustc --version); node: $(node --version); python: $(python3 --version 2>&1); postgres client: $(psql --version)"

step clone-release git clone --quiet --no-hardlinks "$repo_root" "$src"
step checkout-release git -C "$src" checkout --quiet --detach "$sha"
[[ -z "$(git -C "$src" status --porcelain)" ]] || { note "FAIL  the clean clone is not clean"; exit 1; }
# The compiler is part of what a release SHA is verified with: record it and refuse a host whose rustc is not the one the SHA pins.
step rust-toolchain bash -c "cd '$src' && bash scripts/rust-toolchain.sh check"
step clone-baseline git clone --quiet --no-hardlinks "$repo_root" "$baseline_src"
step checkout-baseline git -C "$baseline_src" checkout --quiet --detach "$baseline_sha"

# A fresh checkout has no node_modules: the install the validation guide prescribes is part of what is being proven.
step npm-ci bash -c "cd '$src' && npm ci --prefix spikes/spike-0-ts --ignore-scripts --no-audit --no-fund && npm ci --prefix product/sdk-toolchain --ignore-scripts --no-audit --no-fund"

# The full regression exactly as the repository defines it (fmt, clippy, workspace and engine suites, SDK and package tests).
step full-regression env AIP_VERIFY_FAILURE_FILE="$out/logs/full-regression.failure.txt" bash -c "cd '$src' && bash tools/verify.sh"

# Release build and the packaged artifact, then the artifact's own checksums and a real run of its binary and SDK.
step release-build bash -c "cd '$src' && cargo build --release -p aip-cli --locked"
step package bash -c "cd '$src' && node product/tools/package.mjs --out '$artifact' --profile release"
step artifact-checksums bash -c "cd '$artifact' && shasum -a 256 -c SHA256SUMS"
step artifact-binary bash -c "'$artifact/bin/aip' service --help"
sdk_tarball="$(cd "$src" && node product/tools/version.mjs npm-tarball)"
step artifact-smoke bash -c "cd '$src' && node product/tools/smoke.mjs --bin '$artifact/bin/aip' --sdk-package '$artifact/sdk/$sdk_tarball' --workers python"

# Upgrade from the previous release and the two rollbacks, with the release binary that was just packaged.
step baseline-build bash -c "cd '$baseline_src' && cargo build -p aip-cli --locked"
step upgrade-drill bash -c "cd '$src' && node product/tools/upgrade-drill.mjs --old-bin '$baseline_src/target/debug/aip' --new-bin '$artifact/bin/aip'"

{
  echo "artifact files:"
  (cd "$artifact" && find . -type f | sort | sed 's/^/  /')
  echo "artifact checksums:"
  sed 's/^/  /' "$artifact/SHA256SUMS"
} >>"$summary"
note "ALL STEPS PASSED for $sha"
echo "evidence: $out"
