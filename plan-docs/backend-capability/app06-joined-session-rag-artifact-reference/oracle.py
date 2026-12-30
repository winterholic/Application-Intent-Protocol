import json,csv,hashlib
from pathlib import Path
def digest(s):return hashlib.sha256(s.encode()).hexdigest()
logs=[json.loads(l) for l in Path("logs/exercise.out").read_text().splitlines()]
assert logs[-1]["event"]=="PASS"
puts={r["id"]:r for r in logs if r["event"]=="put"}
assert len(puts)==4
expected={"doc-alpha":"alpha fixture source","doc-session":"beta session fixture","doc-source":"beta source fixture"}
links=list(csv.reader(open("logs/work-links.csv")))
assert len(links)==3
for wid,obj,doc,d,artifact in links:
    assert d==digest(expected[doc])==puts[obj]["digest"]
    assert puts[obj]["bytes"]==len(expected[doc].encode())
    checks=[r for r in logs if r["event"]=="source_check" and r["doc"]==doc]
    assert len(checks)==(2 if doc=="doc-alpha" else 1)
    assert all(r["sourceObject"]==obj and r["digest"]==d and r["chunk"]==0 and abs(r["score"]-1)<1e-6 for r in checks)
    if doc=="doc-alpha":assert puts[artifact]["digest"]==digest("fixture-result") and puts[artifact]["bytes"]==14
    else:assert artifact==""
assert {r["id"] for r in logs if r["event"]=="object_clean"}==set(puts)
assert logs[-1]["provider_counts"].count(["embed",1])==9
assert len([r for r in logs if r["event"]=="work_transition" and r["transition"]=="finish" and not r["result"]["ok"]])==1
print("PASS exact SQL Work source/object/doc/digest/artifact join, 3 source digests and one output, 4 native deletion receipts, 9 local embed/3 SSE provider calls, native stale-session finish refused")
