#!/usr/bin/env bash
# The Rust version pin lives in rust-toolchain.toml only. This script is how workflows and gate scripts follow it.
#   rust-toolchain.sh version   print the pinned version (e.g. 1.101.0)
#   rust-toolchain.sh install   install that exact version with rustfmt and clippy and make it the default (CI)
#   rust-toolchain.sh check     print the active rustc and fail unless it is the pinned version (verify.sh, release-gate.sh)
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

pinned_version() {
  local version
  version="$(sed -n 's/^channel[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$repo_root/rust-toolchain.toml" | head -n 1)"
  if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    printf 'rust-toolchain.toml must pin an exact release (x.y.z), found: %q\n' "$version" >&2
    exit 1
  fi
  printf '%s\n' "$version"
}

case "${1:-}" in
  version)
    pinned_version
    ;;
  install)
    version="$(pinned_version)"
    rustup toolchain install "$version" --profile minimal --component rustfmt --component clippy --no-self-update
    rustup default "$version"
    "$0" check
    ;;
  check)
    version="$(pinned_version)"
    # Run inside the repo so a rustup directory override or the toolchain file decides, as it does for every cargo call here.
    active="$(cd "$repo_root" && rustc --version)"
    printf 'rust toolchain: %s (pinned %s)\n' "$active" "$version"
    if [[ "$active" != "rustc $version "* ]]; then
      printf 'The active rustc is not the version pinned by rust-toolchain.toml (%s). Run `rustup toolchain install %s` or unset RUSTUP_TOOLCHAIN.\n' "$version" "$version" >&2
      exit 1
    fi
    ;;
  *)
    printf 'usage: rust-toolchain.sh version|install|check\n' >&2
    exit 2
    ;;
esac
