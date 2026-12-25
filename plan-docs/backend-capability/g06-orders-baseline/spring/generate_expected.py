"""Common exact sequential case oracle and independently generated A7 requests/digests."""
import sys,json
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parent.parent))
from contract import CASES,seed,effect,order,line,take,digest
assert json.loads(Path(__file__).resolve().parent.parent.joinpath("cases.json").read_text())["cases"]==CASES
s=seed();result={"initial":s,"cases":[],"groups":[]}
for c in CASES:
 s=effect(s,c["effect"]);result["cases"].append({"request":c,"state":s})
for id,first in ((5,False),(6,True)):
    requests=[]
    for j in range(6):
        uid=1 if j%2==0 else 2
        ops=[order(uid,20),line(id,2,10)]
        ops=([take(id,2)]+ops) if first else (ops+[take(id,2)])
        b={"atomic":ops};requests.append({"actor":"olga" if uid==1 else "pavel","uid":uid,"key":f"burst-{id}-{j}","method":"POST","path":"/bundle","json":b,"digest":digest(b)})
    result["groups"].append({"product":id,"first":first,"requests":requests})
Path(__file__).with_name("expected.json").write_text(json.dumps(result,indent=2))
