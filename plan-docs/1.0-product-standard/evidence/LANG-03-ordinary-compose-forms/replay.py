"""Five documented forms; offline ordinary compose/partial change only."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parent
CLI = Path(os.environ["AIP_BIN"]).resolve()
ENV = {key: os.environ[key] for key in ("PATH", "HOME", "TMPDIR", "LANG") if key in os.environ}
FORMS = ("aip", "e.ts", "e.py", "h.ts", "h.py")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def cli(*args, expected=0):
    result = subprocess.run([CLI, "service", *args], env=ENV, cwd=ROOT,
                            capture_output=True, check=False, timeout=30)
    assert result.returncode == expected, (args, result.returncode)
    data = result.stdout if expected == 0 else result.stderr
    parsed = json.loads(data)
    assert parsed["ok"] == (expected == 0)
    return parsed, data


def main():
    receipt = {"classification": "ordinary offline declaration parity, not actual execution",
               "cli_sha256": sha(CLI.read_bytes()), "positive_commands": 0,
               "expected_refusals": 0, "forms": {}}
    baseline = {}
    with TemporaryDirectory(prefix="aip-compose-forms-") as tmp:
        path = Path(tmp)
        for form in FORMS:
            src = ROOT / ("app." + form)
            invalid = ROOT / ("invalid." + form)
            checked, _ = cli("check", src)
            assert not checked["workers"]["required"]
            receipt["positive_commands"] += 1
            bad, _ = cli("check", invalid, expected=1)
            assert bad["code"] == "DEF.INVALID_DEFINITION"
            assert any(x["code"] == "DEF.UNSUPPORTED" and "bundle.apply" in x["message"] for x in bad["diagnostics"])
            receipt["expected_refusals"] += 1
            record = {"check": checked, "source_sha256": sha(src.read_bytes()), "invalid_source_sha256": sha(invalid.read_bytes()), "wires": {}}
            for wire in ("decimal", "safe"):
                diff, _ = cli("diff", src, "--against", ROOT / "app.aip", "--wire", wire, "--canonical")
                for key in ("executionChanged", "contractChanged", "readOnlyContractChanged"):
                    assert diff[key] is False
                for scope in ("allExtensions", "readOnly"):
                    for key in ("legacy", "canonical"):
                        assert diff["canonicalContract"][scope][key]["changed"] is False
                catalog, catalog_bytes = cli("catalog", src, "--public", "--wire", wire)
                parcel = catalog["declarations"]["resources"]["Parcel"]
                assert parcel["compose"]["maxRows"] == 2
                assert parcel["compose"]["transitions"] == ["pack"]
                assert parcel["apply"]["annotate"]["patch"]["note"] == {"ty": "Text?", "range": [1,120]}
                outputs = {}
                for language, extension in (("ts", "ts"), ("python", "py")):
                    dest = path / ("binding." + extension)
                    gen, _ = cli("gen", src, "--wire", wire, "--lang", language, "--out", dest)
                    assert gen["fingerprint"] == catalog["contractFingerprint"]
                    outputs[language] = dest.read_bytes()
                receipt["positive_commands"] += 4
                current = (catalog_bytes, outputs["ts"], outputs["python"])
                if wire not in baseline:
                    baseline[wire] = current
                assert current == baseline[wire], (form, wire)
                record["wires"][wire] = {
                    "executionDigest": checked["executionDigest"],
                    "contractFingerprint": catalog["contractFingerprint"],
                    "canonicalContract": diff["canonicalContract"],
                    "catalogSha256": sha(catalog_bytes),
                    "tsSha256": sha(outputs["ts"]),
                    "pythonSha256": sha(outputs["python"]),
                }
            receipt["forms"][form] = record
    assert receipt["positive_commands"] == 45 and receipt["expected_refusals"] == 5
    print(json.dumps(receipt, indent=2))


if __name__ == "__main__":
    main()
