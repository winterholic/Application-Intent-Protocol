#!/usr/bin/env python3
"""Check real locked product dependency ownership, not just manifest text."""
import argparse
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


def tree_entry(line: str) -> str:
    # Cargo can append both presentation-only markers to a package entry.
    # Strip them before interpreting the package's actual filesystem origin.
    entry = line.strip()
    while True:
        normalized = entry.removesuffix(" (*)").removesuffix(" (proc-macro)")
        if normalized == entry:
            return entry
        entry = normalized


def check_tree(output: str, scope: str = "aip-cli", *, poc_runtime: bool = False) -> list[str]:
    errors = []
    seen = {name: set() for name in (*OWNERS, "aip-protocol", "aip-runtime", scope)}
    for line in output.splitlines():
        match = re.fullmatch(r"(\S+) v\S+(?: \((.+?)\))?", tree_entry(line))
        if not match:
            continue
        name, path = match.groups()
        location = Path(path).resolve() if path else None
        if location is not None and any(location.is_relative_to(ROOT / directory) for directory in ("spikes", "prototype", "porting")):
            errors.append(f"historical runtime dependency: {name} at {location}")
        if name in TEST_ONLY:
            errors.append(f"test-only dependency entered normal/build graph: {name}")
        if scope == "aip-service" and (name in POC_COMPILER or name == "aip-runtime"):
            errors.append(f"PoC dependency entered product service graph: {name}")
        if name == "aip-runtime" and not poc_runtime:
            errors.append("PoC runtime entered graph without explicit poc-runtime feature")
        # A registry entry has no filesystem origin. It must not silently
        # shadow a required local owner, even when the local owner also occurs.
        if name in seen:
            if location is None:
                errors.append(f"{name}: required local identity also appears without a local origin")
            else:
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


def check_static_tree(output: str, scope: str, *, historical: bool = False) -> list[str]:
    """The pure static engines may only depend on their own definition facts."""
    expected = {
        "spike-v1-fixture": ROOT / "engine/aip-definition",
        scope: ROOT / ("spikes" if historical else "engine") / (scope if historical else OWNERS[scope]),
    }
    seen = {}
    errors = []
    for line in output.splitlines():
        # Cargo appends presentation markers for duplicate and proc-macro
        # dependencies. They are not filesystem package origins.
        entry = tree_entry(line)
        match = re.fullmatch(r"(\S+) v\S+(?: \((.+?)\))?", entry)
        if not match:
            continue
        name, path = match.groups()
        if name.startswith(("tokio", "postgres", "mysql", "mongodb", "redis")):
            errors.append(f"{scope}: static engine acquired runtime package {name}")
        if name in (*OWNERS, "aip-protocol", "aip-runtime", *POC_COMPILER, *TEST_ONLY) and not path:
            errors.append(f"{scope}: reserved framework package without a local origin: {name}")
        if path:
            location = Path(path).resolve()
            seen.setdefault(name, set()).add(location)
    for name, location in expected.items():
        if seen.get(name) != {location}:
            errors.append(f"{scope}: expected only {name} at {location}")
    for name in seen.keys() - expected.keys():
        errors.append(f"{scope}: unexpected local dependency {name}")
    return errors


def normal_manifest_contract(data: dict, manifest: Path) -> dict:
    """Compare the compilation inputs shared by the formal crate and its test wrapper.

    The wrapper's dev-dependencies and executable/test targets are intentionally
    independent. The canonical library source must compile with equivalent
    normal/build dependencies and feature declarations in both entrypoints.
    """
    def dependencies(section: dict) -> dict:
        normalized = {}
        for name, value in section.items():
            descriptor = {"version": value} if isinstance(value, str) else dict(value)
            if "path" in descriptor:
                descriptor["path"] = str((manifest.parent / descriptor["path"]).resolve())
            if "features" in descriptor:
                descriptor["features"] = sorted(descriptor["features"])
            normalized[name] = descriptor
        return normalized

    def edges(section: dict) -> dict:
        return {key: dependencies(section.get(key, {}))
                for key in ("dependencies", "build-dependencies")}

    # Cargo selects target clauses by platform. Ignore target-specific dev-only
    # sections, but do not let a wrapper silently change normal/build inputs.
    targets = {}
    for target, section in data.get("target", {}).items():
        normal = edges(section)
        if any(normal.values()):
            targets[target] = normal
    lib = dict(data.get("lib", {}))
    lib.pop("path", None)  # canonical source location is checked separately
    package = data["package"]
    return {
        "normal/build dependencies": edges(data),
        "target normal/build dependencies": targets,
        "features": {key: sorted(value) for key, value in data.get("features", {}).items()},
        "library target options": lib,
        "package compile options": {
            key: package[key] for key in ("version", "edition", "rust-version", "links", "autolib")
            if key in package
        },
    }

def library_entrypoint_errors(name, label, root, data, expected):
    lib = data.get("lib", {})
    target = root / lib.get("path", "src/lib.rs")
    if (data["package"].get("autolib") is False and "lib" not in data
            or not target.is_file() or target.resolve() != expected or expected.resolve() != expected):
        return [f"{name}: {label} library entrypoint is not the canonical source"]
    return []


def build_hook(root, data):
    setting = data["package"].get("build", True)
    if setting is False:
        return None
    if setting is True:
        candidate = root / "build.rs"
        if not candidate.exists() and not candidate.is_symlink():
            return None
    elif isinstance(setting, str) and setting:
        candidate = root / setting
    else:
        raise ValueError("invalid package build setting")
    if not candidate.is_file():
        raise ValueError("missing or invalid build script")
    return candidate.resolve()


def check_entrypoints(name, historical, canonical, old, new):
    """Ensure both entrypoints compile the same formal library and build hook."""
    errors = []
    expected = canonical / "src/lib.rs"
    for label, root, data in (("formal", canonical, new), ("historical", historical, old)):
        errors.extend(library_entrypoint_errors(name, label, root, data, expected))
    try:
        formal = build_hook(canonical, new)
        wrapper = build_hook(historical, old)
        if formal is not None and not formal.is_relative_to(canonical):
            errors.append(f"{name}: formal build hook is outside its engine owner")
        if formal != wrapper:
            errors.append(f"{name}: compatibility build hook differs from formal source")
    except ValueError as error:
        errors.append(f"{name}: {error}")
    return errors


def check_protocol_identity():
    protocol = tomllib.loads((ROOT / "crates/aip-protocol/Cargo.toml").read_text())
    if (protocol["package"]["name"] != "aip-protocol" or protocol.get("dependencies")
            or protocol.get("build-dependencies") or protocol.get("target")):
        return ["aip-protocol must remain a dependency-free protocol identity"]
    return []


def check_formal_sources() -> list[str]:
    """Distinct diagnostic for a source archive without the historical wrappers.

    Refuse even an incomplete or broken historical wrapper rather than
    mistaking a partial compatibility checkout for a formal-only source.
    The required full-mode compatibility comparison remains unchanged.
    """
    errors = []
    if (ROOT / "spikes").is_symlink():
        errors.append("historical compatibility root is a symlink; use the full ownership gate")
    for name, owner in OWNERS.items():
        historical = ROOT / "spikes" / name
        canonical = ROOT / "engine" / owner
        manifest = canonical / "Cargo.toml"
        if historical.exists() or historical.is_symlink():
            errors.append(f"{name}: historical compatibility source is present; use the full ownership gate")
        if not manifest.is_file():
            errors.append(f"{name}: mandatory formal engine manifest missing: {manifest}")
            continue
        if manifest.resolve() != manifest:
            errors.append(f"{name}: formal engine manifest is outside its canonical source")
            continue
        new = tomllib.loads(manifest.read_text())
        if new["package"]["name"] != name:
            errors.append(f"{name}: changed formal package identity")
        errors.extend(library_entrypoint_errors(name, "formal", canonical, new, canonical / "src/lib.rs"))
        try:
            formal = build_hook(canonical, new)
            if formal is not None and not formal.is_relative_to(canonical):
                errors.append(f"{name}: formal build hook is outside its engine owner")
        except ValueError as error:
            errors.append(f"{name}: {error}")
    protocol = ROOT / "crates/aip-protocol/Cargo.toml"
    if not protocol.is_file() or protocol.resolve() != protocol:
        errors.append("aip-protocol mandatory identity manifest missing or outside its canonical source")
    else:
        errors.extend(check_protocol_identity())
    return errors


def check_sources() -> list[str]:
    errors = []
    for name, owner in OWNERS.items():
        historical = ROOT / "spikes" / name
        canonical = ROOT / "engine" / owner
        historical_manifest = historical / "Cargo.toml"
        canonical_manifest = canonical / "Cargo.toml"
        if not historical_manifest.is_file():
            errors.append(f"{name}: mandatory historical compatibility manifest missing: {historical_manifest}")
        if not canonical_manifest.is_file():
            errors.append(f"{name}: mandatory formal engine manifest missing: {canonical_manifest}")
        if not historical_manifest.is_file() or not canonical_manifest.is_file():
            continue
        old = tomllib.loads(historical_manifest.read_text())
        new = tomllib.loads(canonical_manifest.read_text())
        if old["package"]["name"] != name or new["package"]["name"] != name:
            errors.append(f"{name}: changed compatibility package identity")
        errors.extend(check_entrypoints(name, historical, canonical, old, new))
        historical_contract = normal_manifest_contract(old, historical_manifest)
        formal_contract = normal_manifest_contract(new, canonical_manifest)
        for section in formal_contract:
            if historical_contract[section] != formal_contract[section]:
                errors.append(f"{name}: compatibility manifest differs from formal {section}")
        if any(p.name != "main.rs" for p in (historical / "src").rglob("*.rs")):
            errors.append(f"{name}: duplicate historical Rust implementation")
    errors.extend(check_protocol_identity())
    return errors


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--formal-source-only", action="store_true",
                        help="diagnostic for formal-only archives; historical compatibility checks NOT_RUN")
    options = parser.parse_args(argv)
    errors = check_formal_sources() if options.formal_source_only else check_sources()
    if options.formal_source_only:
        print("Formal-source-only diagnostic: 12 product graph rows applicable; 2 historical static rows NOT_RUN; full ownership gate not evaluated.")
        if errors:
            for error in errors:
                print(error, file=sys.stderr)
            print("Formal graph rows NOT_RUN: invalid source inputs", file=sys.stderr)
            return 1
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
    # Inspect both static libraries independently: an aggregate service graph
    # already contains read and codegen, which would hide accidental coupling.
    for scope in ("spike-v11-dev-checks", "spike-v5-sdk"):
        for historical in ((False,) if options.formal_source_only else (False, True)):
            command = ["cargo", "tree", "--locked"]
            command += (["--manifest-path", f"spikes/{scope}/Cargo.toml"]
                        if historical else ["-p", scope])
            command += ["-e", "normal,build", "--prefix", "none", "--format", "{p}"]
            result = subprocess.run(command, cwd=ROOT, text=True, capture_output=True)
            label = f"{scope}/{'historical' if historical else 'product'}-static"
            if result.returncode:
                errors.append(f"{label}: cargo tree failed: {result.stderr[-2000:]}")
                continue
            findings = check_static_tree(result.stdout, scope, historical=historical)
            errors.extend(f"{label}: {error}" for error in findings)
            if not findings:
                print(f"{label}: definition-only static dependency closure verified")
    for error in errors:
        print(error, file=sys.stderr)
    return int(bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())
