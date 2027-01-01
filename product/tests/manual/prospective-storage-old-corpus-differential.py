"""Read-only old canonical corpus differential for private prospective scalar build.

Run only after the coordinated runtime slot is clear. Explicit feature-on
phase compares old+feature-on; complete additionally requires the actual
default-off same-source binary. Never substitutes a baseline for default-off,
never reblesses a pin, never accesses a service or database.
"""
import concurrent.futures
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[3]
GOLDEN = ROOT / "spikes/spike-v5-sdk/tests/golden"
assert "AIP_BLESS" not in os.environ
phase = os.environ["AIP_PROSPECTIVE_PHASE"]
assert phase in ("feature-on", "complete")
names = ("AIP_BASELINE_BIN", "AIP_DEFAULT_BIN", "AIP_CANDIDATE_BIN") if phase == "complete" else ("AIP_BASELINE_BIN", "AIP_CANDIDATE_BIN")
bins = {}
for name in names:
    path = Path(os.environ[name])
    assert path.is_absolute() and path.is_file()
    actual = hashlib.sha256(path.read_bytes()).hexdigest()
    assert actual == os.environ[name + "_SHA256"], (name, actual)
    bins[name] = path
jobs = int(os.environ.get("AIP_CORPUS_JOBS", "1"))
assert 1 <= jobs <= 2
legacy = json.loads((GOLDEN / "legacy-fingerprints.json").read_text())
canonical = json.loads((GOLDEN / "canonical-fingerprints.json").read_text())
assert len(legacy) == len(canonical) == 182 and set(legacy) == set(canonical)
assert all((ROOT / source).is_file() for source in legacy)
scopes = ("apply", "extensions", "all-extensions")
modes = (
    ("gen-ts", "gen", "ts"),
    ("gen-python", "gen", "python"),
    ("catalog", "catalog", ""),
    ("catalog-public", "catalog", "--public"),
    ("catalog-canonical", "catalog", "--canonical"),
    ("catalog-aggregate-requests", "catalog", "--aggregate-requests"),
    ("catalog-write-requests", "catalog", "--write-requests"),
)

def sha(value):
    return hashlib.sha256(value).hexdigest()

def observe(binary, source, wire, mode, folder):
    label, command, kind = mode
    if command == "gen":
        generated = folder / ("binding.ts" if kind == "ts" else "binding.py")
        if generated.exists():
            generated.unlink()
        args = ["gen", source, "--wire", wire, "--lang", kind, "--out", str(generated)]
        if kind == "ts":
            args += ["--sdk-import", "./generic.ts"]
    else:
        generated = None
        args = ["catalog", source, "--wire", wire]
        if kind:
            args.append(kind)
    result = subprocess.run([str(binary), "service", *args], cwd=ROOT, capture_output=True, timeout=60, check=False)
    contents = generated.read_bytes() if generated is not None and generated.is_file() else None
    return result.returncode, result.stdout, result.stderr, contents

def digest_result(result):
    rc, stdout, stderr, contents = result
    return {"rc": rc, "stdout": sha(stdout), "stderr": sha(stderr), "generated": None if contents is None else sha(contents)}

def compare(task):
    source, wire = task
    wire_label = "decimal-string-v13" if wire == "decimal" else "safe-number-v13"
    mismatches = []
    comparisons = 0
    pin_checks = 0
    failed_commands = 0
    with tempfile.TemporaryDirectory(prefix="aip-old-corpus-") as scratch:
        folder = Path(scratch)
        for mode in modes:
            label = mode[0]
            results = {name: observe(binary, source, wire, mode, folder) for name, binary in bins.items()}
            base = results["AIP_BASELINE_BIN"]
            for name, actual in results.items():
                if actual[0] != 0:
                    failed_commands += 1
                    mismatches.append({"mode": label, "binary": name, "kind": "command-failed", **digest_result(actual)})
                if name != "AIP_BASELINE_BIN":
                    comparisons += 1
                    if actual != base:
                        mismatches.append({"mode": label, "binary": name, "kind": "byte-mismatch", "old": digest_result(base), "new": digest_result(actual)})
            if label == "gen-ts":
                expected = legacy[source][wire_label]["tsModule"]
                for name, actual in results.items():
                    pin_checks += 1
                    if actual[3] is None or sha(actual[3]) != expected:
                        mismatches.append({"mode": label, "binary": name, "kind": "pin-ts-module", "expected": expected, "actual": digest_result(actual)})
            elif label == "catalog-canonical":
                for name, actual in results.items():
                    if actual[0] != 0:
                        continue
                    try:
                        catalog = json.loads(actual[1])
                    except (ValueError, TypeError):
                        mismatches.append({"mode": label, "binary": name, "kind": "invalid-catalog-json"})
                        continue
                    expected_facts = (legacy[source]["executionDigest"], canonical[source]["executionDigest"])
                    pin_checks += 2
                    if any(catalog.get("executionDigest") != expected for expected in expected_facts):
                        mismatches.append({"mode": label, "binary": name, "kind": "pinned-execution-digest", "expected": expected_facts, "actual": catalog.get("executionDigest")})
                    for scope in scopes:
                        pin_checks += 2
                        old_pin = legacy[source][wire_label][scope]
                        new_pin = canonical[source][wire_label + "/" + scope]
                        old_value = catalog.get("legacyFingerprints", {}).get(scope)
                        new_value = catalog.get("canonicalFingerprints", {}).get(scope)
                        if old_pin != old_value or new_pin != new_value:
                            mismatches.append({"mode": label, "binary": name, "kind": "fingerprint-pins", "scope": scope,
                                               "expected": [old_pin,new_pin], "actual": [old_value,new_value]})
    return {"source":source,"wire":wire,"comparisons":comparisons,"pinChecks":pin_checks,"failedCommands":failed_commands,"mismatches":mismatches}

tasks = [(source,wire) for source in sorted(legacy) for wire in ("decimal","safe")]
totals = {"comparisons":0,"pinChecks":0,"failedCommands":0,"mismatches":0}
with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
    for result in pool.map(compare,tasks):
        for key in ("comparisons","pinChecks","failedCommands"):
            totals[key] += result[key]
        totals["mismatches"] += len(result["mismatches"])
        print(json.dumps(result,separators=(",",":")),flush=True)
expected = 182 * 2 * 7 * (len(bins)-1)
summary = {"phase":phase,"definitions":182,"wireModes":2,"modes":7,"comparedBinaries":list(bins),
           "expectedComparisons":expected,**totals,
           "defaultOffCandidate": "checked" if phase == "complete" else "NOT_RUN"}
print(json.dumps(summary),flush=True)
assert totals["comparisons"] == expected and totals["mismatches"] == totals["failedCommands"] == 0, summary
