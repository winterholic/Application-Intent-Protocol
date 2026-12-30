#!/usr/bin/env bash
# Runs the managed-job resource tests inside a delegated cgroup v2 scope, so `workers.cgroup_root` and `resource_limits` are
# really enforced. Needs root and systemd 252+ (the CI runner provides both); see .github/workflows/exec-resources.yml.
set -euo pipefail

if ! command -v systemd-run >/dev/null 2>&1; then
  echo "systemd-run is required to create a delegated cgroup v2 test scope" >&2
  exit 1
fi
systemd_version="$(systemd-run --version | awk 'NR == 1 { print $2 }')"
if [[ "${systemd_version}" -lt 252 ]]; then
  echo "systemd 252+ is required for delegated scopes (found ${systemd_version})" >&2
  exit 1
fi

unit="aip-managed-cgroup-test-$$"
systemd-run --quiet --scope --collect --unit="${unit}" \
  --property="Delegate=cpu memory pids" \
  bash -euo pipefail -c '
    cgroup_path="$(awk -F: '\''$1 == "0" { print $3 }'\'' /proc/self/cgroup)"
    cgroup_path="${cgroup_path%/init}"
    cgroup_root="/sys/fs/cgroup${cgroup_path}"
    mkdir -p "${cgroup_root}/init"
    echo "$$" > "${cgroup_root}/init/cgroup.procs"
    printf "%s\n" "+cpu +memory +pids" > "${cgroup_root}/cgroup.subtree_control"
    export AIP_TEST_CGROUP_V2_ROOT="${cgroup_root}"
    export AIP_TEST_REQUIRE_CGROUP=1
    "${AIP_CARGO_BIN:-cargo}" test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --target-dir target --no-fail-fast \
      --test job_resource_faults --test job_package_isolation --test job_convert_module -- --test-threads=1 --nocapture
  '
