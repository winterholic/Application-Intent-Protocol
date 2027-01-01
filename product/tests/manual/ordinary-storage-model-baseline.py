"""Current type namespace baseline; not a storage implementation or acceptance gate."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile

BINARY = Path(os.environ["AIP_BIN"])
assert BINARY.is_absolute()
assert hashlib.sha256(BINARY.read_bytes()).hexdigest() == os.environ["AIP_TEST_BIN_SHA256"]
INVALID = ("Int64", "Float", "List(Int,4)", "Record(value:Text)")
COLLISION = """
actor principal
resource Int64 { fields { id: Id } rows read when true }
enum Float { LOW, HIGH }
resource Meter {
 fields { id: Id; peer: Int64; level: Float }
 rows read when true
 expose read { select id,peer,level; sort id; budget { rows 4; depth 2; deadline 2s; cost 1000 } }
}
"""
DTO = """
actor principal
operation read measure {
 input { label: Text }
 output { approx: Float?; exact: Int64; items: List(Text,4); result: Record(name:Text,note?:Text?) }
 allow actor != null effect none deadline 2s implementation "sdk.measure"
}
"""

def invoke(*args):
    r = subprocess.run([str(BINARY), "service", *map(str, args)], capture_output=True, text=True, check=False)
    return r.returncode, json.loads(r.stdout or r.stderr)

with tempfile.TemporaryDirectory(prefix="aip-storage-model-baseline-") as scratch:
    folder = Path(scratch)
    for index, kind in enumerate(INVALID):
        path = folder / f"unsupported-{index}.aip"
        path.write_text(f"actor principal\nresource Meter {{ fields {{ id: Id; value: {kind} }} rows read when true }}\n")
        rc, diagnostics = invoke("check", path)
        assert rc == 1 and diagnostics["code"] == "DEF.INVALID_DEFINITION", diagnostics
        assert any(d["code"] == "DEF.UNKNOWN_TYPE" for d in diagnostics["diagnostics"]), diagnostics
        print(json.dumps({"unsupportedStoredType": kind, "diagnostics": diagnostics["diagnostics"]}, ensure_ascii=False))
    collision_path = folder / "collision.aip"
    collision_path.write_text(COLLISION)
    dto_path = folder / "dto.aip"
    dto_path.write_text(DTO)
    for wire in ("decimal", "safe"):
        rc, collision = invoke("catalog", collision_path, "--canonical", "--wire", wire)
        assert rc == 0
        fields = collision["model"]["resources"]["Meter"]["read"]["fields"]
        assert fields["peer"]["kind"] == "Id" and fields["peer"]["resource"] == "Int64"
        assert fields["level"]["kind"] == "Enum" and sorted(fields["level"]["values"]) == ["HIGH", "LOW"]
        rc, dto = invoke("catalog", dto_path, "--canonical", "--wire", wire)
        assert rc == 0
        output = dto["model"]["operations"]["measure"]["output"]
        assert output["exact"]["kind"] == "Int64" and output["exact"]["json"] == "string"
        assert output["approx"]["kind"] == "Float" and output["approx"]["json"] == "number"
        assert output["items"]["kind"] == "List" and output["items"]["element"]["kind"] == "Text"
        assert output["result"]["kind"] == "Record"
        print(json.dumps({"wire": wire, "collisionFields": fields,
          "collisionFingerprints": collision["canonicalFingerprints"], "dtoOutput": output,
          "dtoFingerprints": dto["canonicalFingerprints"]}, ensure_ascii=False))
print("PASS: 4 stored type refusals + 2 name-collision catalogs + 2 structured DTO catalogs; no persisted type support inferred.")
