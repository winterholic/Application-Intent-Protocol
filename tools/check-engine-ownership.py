#!/usr/bin/env python3
"""Check real locked product dependency ownership, not just manifest text."""
from pathlib import Path
import re
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
OWNERS = {
    "spike-v1-fixture": "aip-definition",
    "spike-v2-read": "aip-read",
    "spike-v3-write": "aip-write",
    "spike-v4-worker": "aip-worker",
    "spike-v5-sdk": "aip-codegen",
    "spike-v6-transport": "aip-transport",
    "spike-v11-dev-checks": "aip-dev-checks",
}


def check_tree(output: str) -> list[str]:
    errors = []
    seen = {name: set() for name in OWNERS}
    for line in output.splitlines():
        match = re.fullmatch(r"(\S+) v\S+ \((.+?)\)(?: \(\*\))?", line.strip())
        if not match:
            continue
        name, path = match.groups()
        location = Path(path).resolve()
        if location.is_relative_to(ROOT / "spikes"):
            errors.append(f"historical runtime dependency: {name} at {location}")
        if name in seen:
            seen[name].add(location)
    for name, owner in OWNERS.items():
        expected = ROOT / "engine" / owner
        if seen[name] != {expected}:
            errors.append(f"{name}: expected only {expected}; got {sorted(map(str, seen[name]))}")
    return errors


def check_sources() -> list[str]:
    errors = []
    for name, owner in OWNERS.items():
        historical = ROOT / "spikes" / name
        canonical = ROOT / "engine" / owner
        old = tomllib.loads((historical / "Cargo.toml").read_text())
        new = tomllib.loads((canonical / "Cargo.toml").read_text())
        if old["package"]["name"] != name or new["package"]["name"] != name:
            errors.append(f"{name}: changed compatibility package identity")
        target = historical / old.get("lib", {}).get("path", "src/lib.rs")
        if target.resolve() != canonical / "src/lib.rs" or not target.is_file():
            errors.append(f"{name}: historical test entrypoint is not the canonical source")
        if any(p.name != "main.rs" for p in (historical / "src").rglob("*.rs")):
            errors.append(f"{name}: duplicate historical Rust implementation")
    return errors


def main() -> int:
    errors = check_sources()
    for label, flags in (("default", []), ("mysql", ["--features", "mysql"]),
                         ("all-features", ["--all-features"])):
        command = ["cargo", "tree", "--locked", "-p", "aip-cli", "-e", "normal",
                   "--prefix", "none", "--format", "{p}", *flags]
        result = subprocess.run(command, cwd=ROOT, text=True, capture_output=True)
        if result.returncode:
            errors.append(f"{label}: cargo tree failed: {result.stderr[-2000:]}")
            continue
        findings = check_tree(result.stdout)
        errors.extend(f"{label}: {error}" for error in findings)
        if not findings:
            print(f"{label}: all seven runtime packages use formal engine sources")
    for error in errors:
        print(error, file=sys.stderr)
    return int(bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())
