"""Offline ordinary authoring parity (not runtime/benchmark acceptance)."""
import hashlib
import json
import pathlib
import subprocess
import sys
import tempfile

HERE = pathlib.Path(__file__).resolve().parent
FORMS = ("aip", "e.ts", "e.py", "h.ts", "h.py")
WIRES = ("decimal", "safe")

def run(cli, *args):
    return json.loads(subprocess.check_output([cli, "service", *map(str, args)]))

def sha(data):
    return hashlib.sha256(data).hexdigest()

def main():
    cli = str(pathlib.Path(sys.argv[1]).resolve())
    summary = {"cli": sha(pathlib.Path(cli).read_bytes()), "cases": {},
               "commands": {"check": 0, "diff": 0, "gen": 0}}
    with tempfile.TemporaryDirectory(prefix="aip-lang04-") as td:
        for case in ("tiles", "kiln", "orchard"):
            baseline, digest = {}, None
            record = summary["cases"][case] = {}
            for form in FORMS:
                source = HERE / case / ("app." + form)
                data = source.read_bytes()
                lines = data.decode().splitlines()
                result = record[form] = {"source_sha256": sha(data),
                    "loc": len(lines), "nonblank": sum(bool(line.strip()) for line in lines),
                    "bytes": len(data), "wires": {}}
                check = run(cli, "check", source, "--for-postgres-init")
                summary["commands"]["check"] += 1
                assert check["ok"] and not check["advisories"]
                assert not check["workers"]["required"]
                digest = check["executionDigest"] if digest is None else digest
                assert check["executionDigest"] == digest
                result["executionDigest"] = digest
                for wire in WIRES:
                    diff = run(cli, "diff", source, "--against", HERE / case / "app.aip", "--wire", wire, "--canonical")
                    summary["commands"]["diff"] += 1
                    assert diff["ok"] and diff["before"] == diff["after"]
                    assert diff["impact"] == "identical-definition"
                    assert not any(diff[k] for k in ("contractChanged", "executionChanged", "readOnlyContractChanged"))
                    assert diff["after"]["executionDigest"] == digest
                    for item in diff["canonicalContract"].values():
                        if isinstance(item, dict) and "canonical" in item:
                            assert item["agreement"] == "identical"
                            assert not item["canonical"]["changed"] and not item["legacy"]["changed"]
                    receipt = result["wires"][wire] = {"fingerprint": diff["after"]["contractFingerprint"]}
                    for lang in ("ts", "python"):
                        out = pathlib.Path(td) / (case + "." + wire + "." + lang)
                        if out.exists():
                            out.unlink()
                        generated = run(cli, "gen", source, "--wire", wire, "--lang", lang, "--out", out)
                        summary["commands"]["gen"] += 1
                        assert generated["ok"] and generated["fingerprint"] == receipt["fingerprint"]
                        content = out.read_bytes()
                        if form == "aip":
                            baseline[(wire, lang)] = content
                        assert content == baseline[(wire, lang)]
                        receipt[lang + "_sha256"] = sha(content)
    print(json.dumps(summary, indent=2, sort_keys=True))

if __name__ == "__main__":
    main()
