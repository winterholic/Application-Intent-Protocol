"""Private compiler differential; explicit feature-on or complete three-binary phase."""
import hashlib
import json
import os
from pathlib import Path
import pprint
import subprocess
import tempfile

PHASE = os.environ["AIP_PROSPECTIVE_PHASE"]
assert PHASE in ("feature-on", "complete")
BINS = {}
names = ("AIP_BASELINE_BIN", "AIP_DEFAULT_BIN", "AIP_CANDIDATE_BIN") if PHASE == "complete" else ("AIP_BASELINE_BIN", "AIP_CANDIDATE_BIN")
for name in names:
    binary = Path(os.environ[name])
    assert binary.is_absolute()
    assert hashlib.sha256(binary.read_bytes()).hexdigest() == os.environ[name + "_SHA256"]
    BINS[name] = binary

OLD = """
actor principal
resource Int64 { fields { id: Id } rows read when true }
resource Scalar { fields { id: Id } rows read when true }
enum Float { LOW, HIGH }
resource Meter {
 fields { id: Id; peer: Int64; level: Float; group: Scalar }
 rows read when true
 expose read { select id,peer,level,group; sort id; budget { rows 4; depth 2; deadline 2s; cost 1000 } }
}
operation read inspect {
 input { target: Scalar.Id }
 output { value: Text }
 allow actor != null effect none deadline 2s implementation "sdk.inspect"
}
"""
NEW = """
resource Technician { fields { id: Id } }
actor Technician
resource Measurement {
 fields { id: Id; counter: Scalar.Int64; amplitude: Scalar.Float? }
 rows read when true
 expose read {
  select id,counter,amplitude
  filter counter.eq,counter.gte,amplitude.lt,amplitude.isNull
  sort counter,amplitude,id
  budget { rows 20; depth 1; deadline 2s; cost 1000; cursor; nullableCursor }
 }
}
"""
HOST = {"actor":"Technician","resources":{
    "Technician":{"fields":{"id":"Id"}},
    "Measurement":{"fields":{"id":"Id","counter":"Scalar.Int64","amplitude":"Scalar.Float?"},
        "rows":"true","read":{"select":["id","counter","amplitude"],
            "filter":["counter.eq","counter.gte","amplitude.lt","amplitude.isNull"],
            "sort":["counter","amplitude","id"],
            "budget":{"rows":20,"depth":1,"deadline":"2s","cost":1000,"cursor":True,"nullableCursor":True}}}
}}

def cmd(binary, *args):
    return subprocess.run([str(binary),"service",*map(str,args)],text=False,capture_output=True,check=False)

def success(binary,*args):
    r=cmd(binary,*args);assert r.returncode==0,(args,r.stdout.decode(),r.stderr.decode());return r.stdout

def refused(binary,*args):
    r=cmd(binary,*args);assert r.returncode!=0,(args,r.stdout.decode());return json.loads(r.stdout or r.stderr)

with tempfile.TemporaryDirectory(prefix="aip-scalar-contract-") as tmp:
    folder=Path(tmp)
    old=folder/"old.aip";old.write_text(OLD)
    paths=[
        ("app.aip",NEW),
        ("app.e.ts",'import { aip } from "@aip/define";\nexport const app = aip`'+NEW+'`;\n'),
        ("app.e.py",'from aip.define import aip\ndefinition = aip("""'+NEW+'""")\n'),
        ("app.h.ts",'import { define } from "@aip/define";\nexport const app = define('+json.dumps(HOST)+');\n'),
        ("app.h.py",'from aip.define import define\ndefinition = define('+pprint.pformat(HOST,sort_dicts=False)+')\n'),
    ]
    new=[]
    for name,source in paths:
        path=folder/name;path.write_text(source);new.append(path)
    for which in (name for name in BINS if name != "AIP_CANDIDATE_BIN"):
        for path in new:
            refused(BINS[which],"check",path)
    for path in new:
        success(BINS["AIP_CANDIDATE_BIN"],"check",path,"--for-postgres-init")
    for wire in ("decimal","safe"):
        baseline=success(BINS["AIP_BASELINE_BIN"],"catalog",old,"--canonical","--wire",wire)
        old_target=json.loads(baseline)["model"]["operations"]["inspect"]["input"]["target"]
        assert old_target["kind"]=="Id" and old_target["resource"]=="Scalar"
        for which in (name for name in BINS if name != "AIP_BASELINE_BIN"):
            assert success(BINS[which],"catalog",old,"--canonical","--wire",wire)==baseline
        for lang in ("ts","python"):
            out=folder/("old.ts" if lang=="ts" else "old.py")
            old_bytes=[]
            for which in BINS:
                success(BINS[which],"gen",old,"--lang",lang,"--wire",wire,"--out",out)
                old_bytes.append(out.read_bytes())
            assert all(value == old_bytes[0] for value in old_bytes)
        catalogs=[json.loads(success(BINS["AIP_CANDIDATE_BIN"],"catalog",p,"--canonical","--wire",wire)) for p in new]
        assert all(c["executionDigest"]==catalogs[0]["executionDigest"] for c in catalogs)
        assert all(c["canonicalFingerprints"]==catalogs[0]["canonicalFingerprints"] for c in catalogs)
        fields=catalogs[0]["model"]["resources"]["Measurement"]["read"]["fields"]
        assert fields["counter"]["kind"]=="Int64" and fields["counter"]["json"]=="string"
        assert fields["amplitude"]["kind"]=="Float" and fields["amplitude"]["json"]=="number"
        print(json.dumps({"wire":wire,"oldByteIdentical":True,"forms":5,"fields":fields,"newDigest":catalogs[0]["executionDigest"]}))
    candidate=BINS["AIP_CANDIDATE_BIN"]
    for i,source in enumerate([
        NEW.replace("Scalar.Int64","Int64"),
        NEW.replace("Scalar.Float","Float"),
        NEW.replace("Scalar.Int64","Scalar.int64"),
        NEW.replace("Scalar.Float?","Scalar.Float? default database"),
        NEW.replace("Scalar.Float?","Scalar.Float(0..1)?"),
        NEW.replace("id: Id; counter","id: Scalar.Int64; counter"),
        NEW.replace("rows read when true\n expose read","unique counter\n rows read when true\n expose read"),
        NEW.replace("rows read when true", "rows read when counter = counter"),
        NEW + 'operation read unrelated { output { value: Text } allow actor != null effect none deadline 2s implementation "sdk.unrelated" }',
    ]):
        bad=folder/f"negative-{i}.aip";bad.write_text(source)
        d=refused(candidate,"check",bad)
        print(json.dumps({"negative":i,"diagnostics":d.get("diagnostics",[])},ensure_ascii=False))
print(json.dumps({"phase":PHASE,"result":"PASS","comparedBinaries":list(BINS),"defaultOffCandidate":"PASS" if PHASE=="complete" else "NOT_RUN"}))
