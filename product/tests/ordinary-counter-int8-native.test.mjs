// DATA-02: the existing signed Int storage/read domain retains exact Python
// integers while TypeScript rejects values outside its safe-number domain.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
import {connect} from "../sdk/index.ts";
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

// DATA-03: the value dimension of an ordinary report is a persisted Int,
// not a computed count. Keep existing fixture fingerprints untouched.
const reportDefinition = `
resource Technician { fields { id: Id } rows read when true }
actor Technician
resource Sample {
  fields { id: Id; technician: Technician; reading: Int?; band: Int(-10..10); quantity: Decimal(10,2) }
  rows read when technician = actor
  expose read {
    select id, reading, band, quantity
    sort id
    report reading.value, band.value
    reportSum quantity
    budget { rows 20; depth 1; deadline 2s; cost 1000 }
  }
}
`;
const reportSeed = [
  'INSERT INTO ${S}.technician(id) VALUES (1),(2);',
  'INSERT INTO ${S}.sample(id,technician_id,reading,band,quantity) VALUES',
  '(1,1,-9223372036854775808,-10,1.00),',
  '(2,1,-9007199254740992,0,2.00),',
  '(3,1,7,0,1.00),(4,1,7,0,2.00),(5,1,7,0,3.00),',
  '(6,1,9007199254740992,0,4.00),',
  '(7,1,9223372036854775807,10,5.00),',
  '(8,1,NULL,0,6.00),(9,2,7,0,999.99)'
].join(" ");
for(const wire of ["decimal","safe"])test("ordinary exact grouped Int data ("+wire+")",{timeout:120000},async()=>{
  const f=await startFixture({definition:reportDefinition,seed:reportSeed,wire,actors:{reader:1,other:2},sdkImport:sdkEntry});
  try{
    const oracle=JSON.parse(f.sql(`SELECT json_agg(json_build_object('group0',reading::text,'group1',band,'count',n,'sum',total::text) ORDER BY reading NULLS LAST,band)
       FROM (SELECT reading,band,count(*) n,sum(quantity)::numeric(38,2) total FROM ${"${S}"}.sample WHERE technician_id=1 GROUP BY reading,band) groups`));
    assert.deepEqual(oracle,[
      {group0:"-9223372036854775808",group1:-10,count:1,sum:"1.00"},{group0:"-9007199254740992",group1:0,count:1,sum:"2.00"},
      {group0:"7",group1:0,count:3,sum:"6.00"},{group0:"9007199254740992",group1:0,count:1,sum:"4.00"},
      {group0:"9223372036854775807",group1:10,count:1,sum:"5.00"},{group0:null,group1:0,count:1,sum:"6.00"}
    ]);
    async function observe(){
      const py=pythonRun(f,`
from aip_sdk import AipError,validate_operation_output
q={"read":"Sample","report":True}
def canonical(rows):
    assert all((v["group0"] is None or type(v["group0"]) is int) and type(v["group1"]) is int and type(v["count"]) is int for v in rows)
    return [{**row,"group0":None if row["group0"] is None else str(row["group0"])} for row in rows]
raw=client.read(q)
typed=binding.report_sample(client)
selected=binding.report_sample(client,limit=1,min_count=2,order="countDesc")
class Stub:
    def __init__(self,row): self.row=row
    def read(self,query): return [self.row]
checks=[]
for field,values in [("group0",[-9223372036854775809,9223372036854775808,False,"7",7.0]),("group1",[-11,11,None]),("count",[9007199254740992,None,False,0])]:
    for value in values:
        try: binding.report_sample(Stub({**typed[2],field:value}))
        except AipError as e: checks.append(e.code)
        else: checks.append("ACCEPTED")
print(json.dumps({"raw":canonical(raw),"typed":canonical(typed),"selected":canonical(selected),"negative":checks}))
`,{token:"reader"});
      assert.deepEqual(py.raw,oracle);
      assert.deepEqual(py.typed,oracle);
      assert.deepEqual(py.selected,[oracle[2]]);
      assert.deepEqual(py.negative,Array(12).fill("CLIENT.PROTOCOL_ERROR"));
      const ts=await tsClient(f,"reader");
      await assert.rejects(ts.report("Sample"),{code:"CLIENT.PROTOCOL_ERROR"});
      assert.deepEqual((await ts.report("Sample",{limit:1,minCount:2,order:"countDesc"})).rows,[{...oracle[2],group0:7}]);
    }
    await observe();await f.restart();await observe();
  }finally{await f.stop();}
});

// Ordinary direct report value groups must retain their declared storage
// ranges, including Unicode code-point length, without changing the wire.
const reportBoundsDefinition = `
resource Recorder { fields { id: Id } rows read when true }
actor Recorder
resource Sample {
  fields { id: Id; recorder: Recorder; label: Text(1..2)?; band: Int(-10..10); quantity: Decimal(10,2) }
  rows read when recorder = actor
  expose read {
    select id, label, band, quantity
    sort id
    report label.value, band.value
    reportSum quantity
    budget { rows 20; depth 1; deadline 2s; cost 1000 }
  }
}
`;
const reportBoundsSeed=[
  'INSERT INTO ${S}.recorder(id) VALUES (1),(2);',
  'INSERT INTO ${S}.sample(id,recorder_id,label,band,quantity) VALUES',
  "(1,1,'가😀',10,1.00),(2,1,'가😀',10,2.00),(3,1,'😀',-10,4.00),(4,1,NULL,0,8.00),(5,2,'가😀',10,999.99)"
].join(" ");
for(const wire of ["decimal","safe"])test("ordinary direct grouped stored ranges ("+wire+")",{timeout:120000},async()=>{
  const f=await startFixture({definition:reportBoundsDefinition,seed:reportBoundsSeed,wire,actors:{reader:1,other:2},sdkImport:sdkEntry});
  try{
    const oracle=JSON.parse(f.sql(`SELECT json_agg(json_build_object('group0',label,'group1',band,'count',n,'sum',total::text) ORDER BY label NULLS LAST,band)
       FROM (SELECT label,band,count(*) n,sum(quantity)::numeric(38,2) total FROM ${"${S}"}.sample WHERE recorder_id=1 GROUP BY label,band) groups`));
    assert.equal(oracle.length,3);
    assert.deepEqual(oracle.find(r=>r.group0==="가😀"),{group0:"가😀",group1:10,count:2,sum:"3.00"});
    assert.deepEqual(oracle.find(r=>r.group0==="😀"),{group0:"😀",group1:-10,count:1,sum:"4.00"});
    assert.deepEqual(oracle.find(r=>r.group0===null),{group0:null,group1:0,count:1,sum:"8.00"});
    const generated=await tsClient(f,"reader");
    assert.deepEqual((await generated.report("Sample")).rows,oracle);
    const {contract}=await import(join(f.dir,"binding.ts"));
    // Exercise actual official client cache admission with normal server rows;
    // only this controlled test consumer alters one returned group.
    for(const patch of [{group0:""},{group0:"가😀a"},{group1:11},{group1:-11}]) {
      let current=patch;
      const client=connect(f.base,f.tokens.reader,contract,async(input,init)=>{
        const response=await fetch(input,init);
        if(new URL(String(input)).pathname!=="/read"||current===undefined)return response;
        const body=await response.json();
        if(body.ok)body.rows=[{...body.rows.find(row=>row.group0==="가😀"),...current}];
        const headers=new Headers(response.headers);headers.delete("content-length");
        return new Response(JSON.stringify(body),{status:response.status,headers});
      });
      await assert.rejects(client.report("Sample"),{code:"CLIENT.PROTOCOL_ERROR"});
      assert.equal(client.cache.size(),0);
      current=undefined;
      assert.deepEqual((await client.report("Sample")).rows,oracle);
    }
    const py=pythonRun(f,`
from aip_sdk import AipError
rows=binding.report_sample(client)
raw=client.read({"read":"Sample","report":True})
class Stub:
    def __init__(self,row): self.row=row
    def read(self,query): return [self.row]
valid=next(row for row in rows if row["group0"]=="가😀")
negative=[]
for patch in [{"group0":""},{"group0":"가😀a"},{"group1":11},{"group1":-11}]:
    try: binding.report_sample(Stub({**valid,**patch}))
    except AipError as e: negative.append(e.code)
    else: negative.append("ACCEPTED")
print(json.dumps({"raw":raw,"typed":rows,"negative":negative}))
`,{token:"reader"});
    assert.deepEqual(py.raw,oracle);
    assert.deepEqual(py.typed,oracle);
    assert.deepEqual(py.negative,Array(4).fill("CLIENT.PROTOCOL_ERROR"));
    await f.restart();
    assert.deepEqual((await (await tsClient(f,"reader")).report("Sample")).rows,oracle);
  }finally{await f.stop();}
});
