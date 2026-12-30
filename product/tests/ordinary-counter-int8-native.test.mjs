// DATA-02: the existing signed Int storage/read domain retains exact Python
// integers while TypeScript rejects values outside its safe-number domain.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-counter-int8/app.aip"),"utf8");
const seed=[
'INSERT INTO ${S}.curator(id) VALUES (1),(2);',
'INSERT INTO ${S}.counter(id,curator_id,name,readings,estimate,tolerance) VALUES',
"(1,1,'meter',-9223372036854775807,9223372036854775807,-10),",
"(2,1,'meter',-9007199254740992,NULL,0),",
"(3,1,'meter',-9007199254740991,9007199254740991,10),",
"(4,1,'meter',9007199254740991,-9007199254740991,-10),",
"(5,1,'meter',9007199254740992,NULL,0),",
"(6,1,'meter',9223372036854775807,-9223372036854775808,10),",
"(7,2,'meter',9223372036854775807,0,0)"
].join(" ");
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary signed Int range retention ("+wire+")",{timeout:120000},async()=>{
  const f=await startFixture({definition,seed,wire,actors:{curator:1,other:2},sdkImport:sdkEntry});
  try{
    const query={read:"Counter",select:["id","name","readings","estimate","tolerance"],sort:[{field:"id"}]};
    const oracle=JSON.parse(f.sql("SELECT json_agg(json_build_object('id',id::text,'name',name,'readings',readings::text,'estimate',estimate::text,'tolerance',tolerance) ORDER BY id) FROM ${S}.counter WHERE curator_id=1"));
    const py=pythonRun(f,`
from aip_sdk import AipError, validate_operation_output
q=json.loads(os.environ["QUERY"])
def canonical(rows):
    return [{**row,"id":str(row["id"]),"readings":str(row["readings"]),"estimate":None if row["estimate"] is None else str(row["estimate"])} for row in rows]
raw=client.read(q)
assert all(type(r["readings"]) is int and (r["estimate"] is None or type(r["estimate"]) is int) for r in raw)
try:
    typed=binding.read_counter(client,q)
    assert all(type(r["readings"]) is int and (r["estimate"] is None or type(r["estimate"]) is int) for r in typed)
    generated={"ok":True,"rows":canonical(typed)}
except AipError as e:
    generated={"ok":False,"code":e.code}
try:
    window=binding.window_counter(client,window=["top","running"],select=["id","readings"])
    assert all(type(r["readings"]) is int and type(r["top"]) is int and type(r["running"]) is str for r in window)
    projected={"ok":True,"rows":[{**row,"id":str(row["id"]),"readings":str(row["readings"])} for row in window]}
except AipError as e:
    projected={"ok":False,"code":e.code}
raw_window=client.read({"read":"Counter","window":["top","running"],"select":["id","readings"]})
class Stub:
    def __init__(self,row): self.row=row
    def read(self,query): return [self.row]
def outcome(fn):
    try: fn()
    except AipError as e: return e.code
    else: return "ACCEPTED"
negative=[]
for field,bad_values in [
    ("readings",[-9223372036854775809,-9223372036854775808,9223372036854775808,True,1.5,"1",None]),
    ("estimate",[-9223372036854775809,9223372036854775808,False,1.5,"1"]),
    ("tolerance",[-11,11,False,1.5,"1",None]),
    ("id",[True,-1,9007199254740992] if binding.ID_WIRE=="safe-number-v13" else [True,1,"01","9223372036854775808"])
]:
    for bad in bad_values:
        negative.append(outcome(lambda:binding.read_counter(Stub({**raw[0],field:bad}),q)))
        if field in ("readings","estimate","tolerance"):
            negative.append(outcome(lambda:binding.window_counter(Stub({field:bad,"top":1}),window=["top"],select=[field])))
for bad in [True,9007199254740992,"1",1.5,None]:
    negative.append(outcome(lambda:binding.window_counter(Stub({"readings":9223372036854775807,"top":bad}),window=["top"],select=["readings"])))
for bad in [9223372036854775808,"1.5",None]:
    negative.append(outcome(lambda:binding.window_counter(Stub({"readings":9223372036854775807,"running":bad}),window=["running"],select=["readings"])))
for big in [-9007199254740992,9007199254740992]:
    negative.append(outcome(lambda:validate_operation_output({"v":big},{"v":{"type":"Int","nullable":False}},binding.ID_WIRE)))
print(json.dumps({"raw":canonical(raw),"generated":generated,"window":projected,"rawWindow":[{**r,"id":str(r["id"]),"readings":str(r["readings"])} for r in raw_window],"negative":negative}))
`,{token:"curator",env:{QUERY:JSON.stringify(query)}});
    assert.deepEqual(py.raw,oracle);
    assert.equal(py.raw.length,6);
    const windowOracle=JSON.parse(f.sql("SELECT json_agg(json_build_object('id',id::text,'readings',readings::text,'top',top,'running',running::text) ORDER BY top) FROM (SELECT id,readings,rank() OVER (PARTITION BY name ORDER BY readings DESC) AS top,sum(readings) OVER (PARTITION BY name ORDER BY readings ROWS UNBOUNDED PRECEDING) AS running FROM ${S}.counter WHERE curator_id=1) exact"));
    assert.deepEqual(py.rawWindow,windowOracle);
    assert.equal(windowOracle[3].running,"-9241386435364257790");
    assert.ok(py.negative.length>=40);
    const ts=await tsClient(f,"curator");
    await assert.rejects(ts.read(query),{code:"CLIENT.PROTOCOL_ERROR"});
    await assert.rejects((await tsClient(f,"curator")).window("Counter",{window:["top","running"],select:["id","readings"]}),{code:"CLIENT.PROTOCOL_ERROR"});
    const safeRows=await (await tsClient(f,"curator")).read({read:"Counter",select:["id","tolerance"],sort:[{field:"id"}]});
    assert.deepEqual(safeRows.rows.map(row=>[String(row.id),row.tolerance]),oracle.map(row=>[row.id,row.tolerance]));
    console.log(JSON.stringify({wire,generated:py.generated,window:py.window,rawWindow:py.rawWindow,negative:py.negative}));
    assert.deepEqual(py.generated,{ok:true,rows:oracle});
    assert.deepEqual(py.window,{ok:true,rows:windowOracle});
    assert.ok(py.negative.every(code=>code==="CLIENT.PROTOCOL_ERROR"),JSON.stringify(py.negative));
  }finally{await f.stop();}
});
