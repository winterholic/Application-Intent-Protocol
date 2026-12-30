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
# These crates implement the historical .aipoc compiler/contract/runtime.
# The CLI may keep its explicit PoC commands, but the product service must
# not acquire even an indirect normal/build dependency on these crates.
POC_COMPILER = {"aip-contract", "aip-ir", "aip-syntax", "aip-sema", "aip-pg", "aip-plan"}
TEST_ONLY = {"aip-test-support", "aip-test-fault-proxy"}


def check_tree(output: str, scope: str = "aip-cli", *, poc_runtime: bool = False) -> list[str]:
    errors = []
    seen = {name: set() for name in (*OWNERS, "aip-protocol", "aip-runtime", scope)}
    for line in output.splitlines():
        match = re.fullmatch(r"(\S+) v\S+ \((.+?)\)(?: \(\*\))?", line.strip())
        if not match:
            continue
        name, path = match.groups()
        location = Path(path).resolve()
        if location.is_relative_to(ROOT / "spikes") or location.is_relative_to(ROOT / "prototype"):
            errors.append(f"historical runtime dependency: {name} at {location}")
        if name in TEST_ONLY:
            errors.append(f"test-only dependency entered normal/build graph: {name}")
        if scope == "aip-service" and (name in POC_COMPILER or name == "aip-runtime"):
            errors.append(f"PoC dependency entered product service graph: {name}")
        if name == "aip-runtime" and not poc_runtime:
            errors.append("PoC runtime entered graph without explicit poc-runtime feature")
        if name in seen:
            seen[name].add(location)
    for name, owner in OWNERS.items():
        expected = ROOT / "engine" / owner
        if seen[name] != {expected}:
            errors.append(f"{name}: expected only {expected}; got {sorted(map(str, seen[name]))}")
    for name in ("aip-protocol", scope):
        expected = ROOT / "crates" / name
        if seen[name] != {expected}:
            errors.append(f"{name}: expected only {expected}; got {sorted(map(str, seen[name]))}")
    if poc_runtime and seen["aip-runtime"] != {ROOT / "crates/aip-runtime"}:
        errors.append("explicit poc-runtime feature lost its canonical local runtime dependency")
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
    protocol = tomllib.loads((ROOT / "crates/aip-protocol/Cargo.toml").read_text())
    if (protocol["package"]["name"] != "aip-protocol" or protocol.get("dependencies")
            or protocol.get("build-dependencies") or protocol.get("target")):
        errors.append("aip-protocol must remain a dependency-free protocol identity")
    return errors


def main() -> int:
    errors = check_sources()
    # Inspect actual resolved normal and build edges, not dev/test graphs or
    # a text-only manifest scan. The three original CLI variants are retained,
    # and the additional service/feature rows make feature leakage visible.
    for scope, variants in (
        ("aip-service", (("default", [], False), ("mysql", ["--features", "mysql"], False),
                         ("external-brokers", ["--features", "external-brokers"], False),
                         ("all-features", ["--all-features"], False))),
        ("aip-cli", (("default", [], False), ("mysql", ["--features", "mysql"], False),
                     ("external-brokers", ["--features", "external-brokers"], False),
                     ("combined", ["--features", "mysql,external-brokers"], False),
                     ("poc-runtime", ["--features", "poc-runtime"], True),
                     ("all-features", ["--all-features"], True))),
    ):
        for label, flags, poc_runtime in variants:
            command = ["cargo", "tree", "--locked", "-p", scope, "-e", "normal,build",
                       "--prefix", "none", "--format", "{p}", *flags]
            result = subprocess.run(command, cwd=ROOT, text=True, capture_output=True)
            row = f"{scope}/{label}"
            if result.returncode:
                errors.append(f"{row}: cargo tree failed: {result.stderr[-2000:]}")
                continue
            findings = check_tree(result.stdout, scope, poc_runtime=poc_runtime)
            errors.extend(f"{row}: {error}" for error in findings)
            if not findings:
                print(f"{row}: seven formal engine owners, protocol identity and PoC/test boundaries verified")
    for error in errors:
        print(error, file=sys.stderr)
    return int(bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())
