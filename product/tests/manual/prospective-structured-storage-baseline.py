"""Private DATA-01 baseline: DTO collections are not stored fields.

No DB, provider, migration, runtime, or compatibility decision claimed.
Requires three independently linked immutable executable hashes.
"""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile

names = ("AIP_BASELINE_BIN", "AIP_DEFAULT_BIN", "AIP_CANDIDATE_BIN")
bins = {}
for name in names:
    path = Path(os.environ[name])
    assert path.is_absolute() and path.is_file()
    assert hashlib.sha256(path.read_bytes()).hexdigest() == os.environ[name + "_SHA256"]
    bins[name] = path

DTO = '''actor principal
resource Scalar { fields { id: Id } rows read when true }
resource List { fields { id: Id } rows read when true }
enum Record { LOW,HIGH }
resource History { fields { id: Id; category: Record; parent: List; owner: Scalar; opaque: Json? }
 rows read when true
 expose read { select id,category,parent,owner,opaque; sort id; budget { rows 4; depth 2; deadline 2s; cost 1000 } }
 extension read summarize {
  input { target: Scalar.Id; history: List(Int,8); profile: Record(label:Text, note?:Text?, meta:Record(active:Bool, values:List(Int,4))) }
  output { points: List(Int,8); sample: Record(label:Text, note?:Text?, meta:Record(active:Bool, values:List(Int,4))) }
  effect none deadline 2s implementation "sdk.summarize"
 }
}
operation read inspect {
 input { target: Scalar.Id }
 output { sample: Record(label:Text, note?:Text?) }
 allow actor != null effect none deadline 2s implementation "sdk.inspect"
}
'''
FIELD = '''resource Operator { fields { id: Id } }
actor Operator
resource History {
 fields { id: Id; points: TYPE }
 rows read when true
 expose read { select id,points; sort id; budget { rows 4; depth 1; deadline 2s; cost 1000 } }
}
'''


def command(binary, *args):
    return subprocess.run([str(binary), "service", *map(str, args)], capture_output=True, check=False, timeout=30)


with tempfile.TemporaryDirectory(prefix="aip-structured-storage-baseline-") as scratch:
    folder = Path(scratch)
    fixture = folder / "fixture.aip"
    fixture.write_text(DTO)
    old_artifacts = 0
    for wire in ("decimal", "safe"):
        for binary in bins.values():
            result = command(binary, "check", fixture)
            assert result.returncode == 0, (result.stdout, result.stderr)
        catalogs = [command(binary, "catalog", fixture, "--canonical", "--wire", wire) for binary in bins.values()]
        assert all(result.returncode == 0 for result in catalogs)
        assert len({result.stdout for result in catalogs}) == 1
        facts = json.loads(catalogs[0].stdout)
        payload = json.dumps(facts, ensure_ascii=False)
        assert '"kind": "List"' in payload and '"kind": "Record"' in payload
        for lang in ("ts", "python"):
            artifacts = []
            for binary in bins.values():
                out = folder / ("generated.ts" if lang == "ts" else "generated.py")
                result = command(binary, "gen", fixture, "--lang", lang, "--wire", wire, "--out", out)
                assert result.returncode == 0, (result.stdout, result.stderr)
                artifacts.append(out.read_bytes())
            assert len(set(artifacts)) == 1
            old_artifacts += 2
        old_artifacts += 2
        print(json.dumps({"wire": wire, "oldDTOAndBareNames": "PASS", "digest": facts["executionDigest"]}))
    negatives = 0
    for field_type in ("List(Int,8)", "Record(label:Text)", "Scalar.List(Int,8)", "Scalar.Record(label:Text)"):
        fixture.write_text(FIELD.replace("TYPE", field_type))
        for name, binary in bins.items():
            result = command(binary, "check", fixture, "--for-postgres-init")
            assert result.returncode != 0, (name, field_type, result.stdout)
            diagnostics = json.loads(result.stdout or result.stderr)["diagnostics"]
            assert diagnostics and any(d["severity"] == "error" for d in diagnostics)
            print(json.dumps({"binary": name, "fieldType": field_type, "codes": [d["code"] for d in diagnostics]}))
            negatives += 1
    fixture.write_text(FIELD.replace("TYPE", "Json?"))
    for binary in bins.values():
        result = command(binary, "check", fixture, "--for-postgres-init")
        assert result.returncode == 0, (result.stdout, result.stderr)
    print(json.dumps({"oldArtifactPairs": old_artifacts, "storedCollectionRefusals": negatives, "opaqueJsonControls": len(bins), "result": "PASS"}))
