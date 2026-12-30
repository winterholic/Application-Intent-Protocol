"""Derive sequential and separate concurrent expected state from independent common source."""
import sys,json,itertools,copy
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parent.parent))
from contract import CASES,seed,effect,slots,digest,o,l,p,ACTORS
assert json.loads(Path(__file__).resolve().parent.parent.joinpath("cases.json").read_text())["cases"]==CASES
def post(actor,path,key,body):return dict(actor=actor,path=path,method="POST",key=key,json=body)
def receipt(c,result):return dict(actor=ACTORS[c["actor"]],key=c["key"],request_digest=digest(c["path"],c["json"]),result=result)
s=seed();r={"initial":s,"cases":[],"groups":[]}
for c in CASES:s=effect(s,c["effect"]);r["cases"].append({"request":c,"state":s})
# S8a all possible ordered winner pairs, independent of observations.
requests=[post("olga" if i%2==0 else "pavel","/checkout",f"race-{i}",slots(1 if i%2==0 else 2,[(3,2)])) for i in range(4)]
variants={}
for first,second in itertools.permutations(requests,2):
 e=seed();e["products"][2]["stock"]=0;responses={}
 for oid,c in enumerate([first,second],1):
  result=dict(id=oid,total=20,lines=1)
  e["orders"].append(o(oid,ACTORS[c["actor"]],20));e["lines"].append(l(oid,oid,3,2,10));e["receipts"].append(receipt(c,result));responses[c["key"]]={**result,"replayed":False}
 variants[first["key"]+","+second["key"]]={"state":e,"responses":responses}
r["groups"].append(dict(name="S8a",setup=None,requests=requests,successes=2,error="INSUFFICIENT_STOCK",variants=variants))
# S8b one winner, canonical cancellation once and all exact business rows.
setup=post("olga","/checkout","dc",slots(1,[(5,2)]));setup_result=dict(id=1,total=200,lines=1)
requests=[post("olga","/orders/1/cancel","dc-1",{}),post("sam","/orders/1/cancel","dc-2",{})];variants={}
for c in requests:
 e=seed();e["orders"]=[o(1,1,200,state="CANCELLED")];e["lines"]=[l(1,1,5,2,100)];result=dict(id=1,restored=2);e["receipts"]=[receipt(setup,setup_result),receipt(c,result)]
 variants[c["key"]]={"state":e,"responses":{c["key"]:{**result,"replayed":False}}}
r["groups"].append(dict(name="S8b",setup={"request":setup,"body":{**setup_result,"replayed":False}},requests=requests,successes=1,error="INVALID_STATE",variants=variants))
# S8c one callback; synthetic local ledger only.
setup=post("olga","/checkout","dp",slots(1,[(6,1)]));setup_result=dict(id=1,total=100,lines=1)
b=dict(order=1,ledgerAmount=100,payAmount=100,providerRef="fake-race");requests=[post("gate","/payment-callback","race-pay-1",b),post("gate","/payment-callback","race-pay-2",b)];variants={}
for c in requests:
 e=seed();e["products"][5]["stock"]=5;e["orders"]=[o(1,1,100,100,"PAID")];e["lines"]=[l(1,1,6,1,100)];e["payments"]=[p(1,1,100,"fake-race")];result=dict(id=1);e["receipts"]=[receipt(setup,setup_result),receipt(c,result)]
 variants[c["key"]]={"state":e,"responses":{c["key"]:{**result,"replayed":False}}}
r["groups"].append(dict(name="S8c",setup={"request":setup,"body":{**setup_result,"replayed":False}},requests=requests,successes=1,error="ALREADY_EXISTS",variants=variants))
# Separate local simulated lost acknowledgement. Exact independent committed state.
setup=post("olga","/checkout","unknown-setup",slots(1,[(6,1)]));setup_result=dict(id=1,total=100,lines=1)
callback=post("gate","/payment-callback","unknown-callback",dict(order=1,ledgerAmount=100,payAmount=100,providerRef="fake-unknown"))
e=seed();e["products"][5]["stock"]=5;e["orders"]=[o(1,1,100,100,"PAID")];e["lines"]=[l(1,1,6,1,100)];e["payments"]=[p(1,1,100,"fake-unknown")];e["receipts"]=[receipt(setup,setup_result),receipt(callback,dict(id=1))]
r["unknown"]={"setup":{"request":setup,"body":{**setup_result,"replayed":False}},"callback":callback,"lookup":{"actor":"gate","method":"GET","path":"/fixture-receipts/unknown-callback"},"foreign":{"actor":"pavel","method":"GET","path":"/fixture-receipts/unknown-callback"},"state":e}
Path(__file__).with_name("expected.json").write_text(json.dumps(r,indent=2))
