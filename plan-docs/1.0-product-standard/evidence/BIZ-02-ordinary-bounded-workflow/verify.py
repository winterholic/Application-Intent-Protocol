"""Offline ordinary BIZ-02 declaration receipt; no job dispatch or execution."""
import json, os, subprocess, hashlib
from pathlib import Path
from tempfile import TemporaryDirectory

root=Path(__file__).resolve().parent
binary=Path(os.environ["AIP_BIN"])
assert hashlib.sha256(binary.read_bytes()).hexdigest()=="b1101ed08d7d30e2ed7b7055e83f3c828d5ea0d8fff6f83614f6e3b9dafcd76e"
source=(root/"batch.aip").read_text()
rows=[]
with TemporaryDirectory(prefix="aip-biz02-offline-") as tmp:
    tmp=Path(tmp)
    def verify(name,command,path,args,success=True):
        proc=subprocess.run([binary,"service",command,path,*args],capture_output=True,text=True,check=False)
        out=json.loads(proc.stdout if proc.stdout.strip() else proc.stderr)
        assert (proc.returncode==0)==success,(name,proc.returncode,out)
        assert out["ok"]==success,(name,out)
        rows.append({"name":name,"exit":proc.returncode,"receipt":out})
        return out
    app=root/"batch.aip"
    check=verify("ordinary workflow","check",app,[])
    assert check["workers"]["required"] is True
    assert [x["name"] for x in check["workers"]["extensions"]]==["inspectLength"]
    for wire in ("decimal","safe"):
        public=verify(wire+" public graph","catalog",app,["--public","--wire",wire])
        op=public["declarations"]["operations"]["inspectBatch"]
        assert op["workflow"]=={"expireMs":3600000,"failure":"collect","result":["failed","measured","succeeded"],"signals":{},"steps":[{"after":[],"fanOut":{"bound":4,"max":2},"kind":"operation","name":"inspect","operation":"inspectLength"}]}
        assert op["input"]=={"lengths":{"nullable":False,"type":"List<Int,4>"}}
        assert op["output"]=={"failed":{"nullable":False,"type":"Int"},"measured":{"nullable":False,"type":"List<Int,4>"},"succeeded":{"nullable":False,"type":"Int"}}
        for name,target,record,success in [
            ("empty batch","inspectBatch",{"lengths":[]},True),
            ("at-bound batch","inspectBatch",{"lengths":[10,20,30,40]},True),
            ("oversized batch","inspectBatch",{"lengths":[10,20,30,40,50]},False),
            ("wrong ordinary element type","inspectBatch",{"lengths":[10,"twenty"]},False),
            ("ordinary child low boundary","inspectLength",{"length":1},True),
            ("ordinary child high boundary","inspectLength",{"length":200},True),
            ("ordinary child above range","inspectLength",{"length":201},False),
        ]:
            infile=tmp/"input.json"
            infile.write_text(json.dumps(record))
            out=verify(wire+" "+name,"explain-operation",app,["--name",target,"--wire",wire,"--input",infile],success)
            if success:
                assert out["inputValidated"] is True
                for k in ("executed","authorizationChecked","deploymentChecked","outputValidated","workerChecked","costMeasured"):
                    assert out[k] is False
                assert out["executionDigest"]==check["executionDigest"]
                assert out["contractFingerprint"]==public["contractFingerprint"]
            else: assert out["code"]=="WIRE.BAD_VALUE",out
    alternate=tmp/"failfast.aip";alternate.write_text(source.replace("failure collect","failure failFast").replace("as length max 2","as length max 1"))
    c=verify("failFast cap 1 declaration","check",alternate,[])
    assert c["executionDigest"]!=check["executionDigest"]
    alt=verify("failFast cap 1 graph","catalog",alternate,["--public"])["declarations"]["operations"]["inspectBatch"]["workflow"]
    assert alt["failure"]=="failFast" and alt["steps"][0]["fanOut"]=={"bound":4,"max":1}
    for name,old,new in [
        ("parallelism over documented limit","as length max 2","as length max 17"),
        ("result scalar not list","measured: inspect.measured","measured: inspect.succeeded"),
    ]:
        bad=tmp/"invalid.aip";bad.write_text(source.replace(old,new))
        out=verify(name,"check",bad,[],False)
        assert out["code"]=="DEF.INVALID_DEFINITION" and out["diagnostics"]
print(json.dumps({"classification":"offline declaration/input only","checks":len(rows),"cases":rows},indent=2))
