// Ordinary natural-key contract authoring probe: required conflict input,
// expect and patch vs no-input control. No product runtime change.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {writeFileSync} from "node:fs";
import {spawnSync} from "node:child_process";
import {createHash} from "node:crypto";
import {join} from "node:path";
import {cleanupTemp,startFixture,run,binary,root} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
const definition=`
resource Recorder { fields { id: Id } }
actor Recorder
resource Counter {
 fields { id: Id; code: Text; quantity: Int(0..20) }
 rows read when true
 unique code
 expose create { allow true; fields code,quantity }
 transition add { input { delta: Int(1..5) }; allow true; from true; to quantity=quantity+input.delta }
 expose apply add { target id; bulk maxRows 1 }
 expose upsert { key code; onConflict add }
}
resource Revision {
 fields { id: Id; code: Text; revision: Int(0..20) }
 rows read when true
 unique code
 expose create { allow true; fields code,revision }
 transition bump { expect revision; allow true; from true; to revision=revision+1 }
 expose apply bump { target id; bulk maxRows 1 }
 expose upsert { key code; onConflict bump }
}
resource Patchable {
 fields { id: Id; code: Text; label: Text }
 rows read when true
 unique code
 expose create { allow true; fields code,label }
 transition edit { patch label; allow true; from true }
 expose apply edit { target id; bulk maxRows 1 }
 expose upsert { key code; onConflict edit }
}
resource Plain {
 fields { id: Id; code: Text; marked: Bool }
 rows read when true
 unique code
 expose create { allow true; fields code,marked }
 transition mark { allow true; from marked = false; to marked = true }
 expose apply mark { target id; bulk maxRows 1 }
 expose upsert { key code; onConflict mark }
}
`;
const resources=[
 {name:"Counter",helper:"counter",values:{code:"one",quantity:5},update:{input:{delta:2}},missing:"WIRE.BAD_VALUE",final:7},
 {name:"Revision",helper:"revision",values:{code:"one",revision:0},update:{expect:{revision:0}},missing:"WIRE.BAD_REQUEST",final:1},
 {name:"Patchable",helper:"patchable",values:{code:"one",label:"seed"},update:{values:{label:"changed"}},missing:"WIRE.BAD_REQUEST",final:"changed"}
];
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary upsert required update authoring baseline "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed:"INSERT INTO ${S}.recorder(id) VALUES(1);",wire,actors:{recorder:1},sdkImport:sdkEntry});
 try{
  // Same definition generates the actual default and local write sidecar.
  const app=join(f.dir,"app.aip");
  run(binary,["service","gen",app,"--lang","python","--wire",wire,"--write-requests","--binding-import","binding","--out",join(f.dir,"write.py")],{cwd:f.dir});
  const tsFile=join(f.dir,"upsert_baseline.ts");
  writeFileSync(tsFile,`import {connect} from ${JSON.stringify(sdkEntry)};\nimport {contract} from "./binding.ts";\nconst c=connect("http://example.test",null,contract);\n`+
    resources.map(r=>`void c.upsert(${JSON.stringify({upsert:r.name,values:r.values})});\nvoid c.upsert(${JSON.stringify({upsert:r.name,values:r.values,update:r.update})});\n`).join("")+
    'void c.upsert({upsert:"Patchable",values:{code:"one",label:"seed"},update:{values:{}}});\nvoid c.upsert({upsert:"Plain",values:{code:"one",marked:false}});\n');
  const tsc=process.env.AIP_TSC??join(root,"product/sdk-toolchain/node_modules/.bin/tsc");
  const ts=spawnSync(tsc,["--noEmit","--strict","--target","esnext","--module","nodenext","--moduleResolution","nodenext","--allowImportingTsExtensions","--skipLibCheck",tsFile],{cwd:f.dir,encoding:"utf8",timeout:60000});
  assert.equal(ts.status,0,ts.stdout+"\n"+ts.stderr);
  const pyFile=join(f.dir,"upsert_baseline.py");
  writeFileSync(pyFile,'from aip_sdk import Client\nimport binding\nimport write\ndef baseline(c: Client) -> None:\n'+
   resources.map(r=>`    binding.upsert_${r.helper}(c, ${JSON.stringify(r.values)})\n    write.upsert_${r.helper}(c, ${JSON.stringify(r.values)})\n    binding.upsert_${r.helper}(c, ${JSON.stringify(r.values)}, ${JSON.stringify(r.update)})\n    write.upsert_${r.helper}(c, ${JSON.stringify(r.values)}, ${JSON.stringify(r.update)})\n`).join("")+
   '    binding.upsert_patchable(c, {"code":"one","label":"seed"}, {})\n    write.upsert_patchable(c, {"code":"one","label":"seed"}, {})\n    binding.upsert_plain(c, {"code":"one","marked":False})\n    write.upsert_plain(c, {"code":"one","marked":False})\n');
  assert.ok(process.env.AIP_MYPY,"manual baseline requires actual pinned mypy executable");
  const py=spawnSync(process.env.AIP_MYPY,["--strict","--follow-imports=silent","--no-incremental","--cache-dir",join(f.dir,"mypy-cache"),"binding.py","write.py","upsert_baseline.py"],{cwd:f.dir,encoding:"utf8",env:{...process.env,MYPYPATH:join(root,"product/python")},timeout:60000});
  assert.equal(py.status,0,py.stdout+"\n"+py.stderr);
  const client=await tsClient(f,"recorder"),infra="aip_infra_"+createHash("sha256").update(f.schema).digest("hex").slice(0,52);
  const state=()=>JSON.parse(f.sql("SELECT json_build_object('counter',(SELECT COALESCE(json_agg(json_build_array(code,quantity) ORDER BY code),'[]'::json) FROM ${S}.counter),'revision',(SELECT COALESCE(json_agg(json_build_array(code,revision) ORDER BY code),'[]'::json) FROM ${S}.revision),'patchable',(SELECT COALESCE(json_agg(json_build_array(code,label) ORDER BY code),'[]'::json) FROM ${S}.patchable),'plain',(SELECT COALESCE(json_agg(json_build_array(code,marked) ORDER BY code),'[]'::json) FROM ${S}.plain),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem),'audit',(SELECT count(*) FROM "+infra+".aip_audit))"));
  const initial=state(),expected=structuredClone(initial),observed=[];
  const raw=async(req,key)=>(await f.post("/apply",{request:req,key},{token:"recorder"})).body;
  for(const r of resources){
   const req={upsert:r.name,values:r.values},valid={...req,update:r.update},createKey="create-"+r.helper,updateKey="update-"+r.helper;
   for(const [label,request,code] of [["omitted",req,r.missing],["empty",{...req,update:{}},r.missing],["null",{...req,update:null},"WIRE.BAD_VALUE"]]){
    const denied=await raw(request,label+"-"+r.helper);assert.equal(denied.ok,false,JSON.stringify(denied));assert.equal(denied.code,code);assert.deepEqual(state(),expected);
   }
   const badCreate=await client.upsert(req,{key:createKey});assert.equal(badCreate.code,r.missing);assert.deepEqual(state(),expected);
   const created=await client.upsert(valid,{key:createKey});assert.equal(created.ok,true,JSON.stringify(created));assert.equal(created.outcome,"created");
   const field=Object.keys(r.values).find(k=>k!=="code");expected[r.helper]=[["one",r.values[field]]];expected.journal.push(createKey);expected.journal.sort();expected.audit+=1;assert.deepEqual(state(),expected);
   const rejected=pythonRun(f,`
import write
name=os.environ["HELPER"];values=json.loads(os.environ["VALUES"])
base=getattr(binding,"upsert_"+name)(client,values,key="missing-py-"+name)
local=getattr(write,"upsert_"+name)(client,values,key=os.environ["KEY"])
print(json.dumps({"normal":base,"local":local}))
`,{token:"recorder",env:{HELPER:r.helper,VALUES:JSON.stringify(r.values),KEY:updateKey}});
   assert.equal(rejected.normal.code,r.missing);assert.equal(rejected.local.code,r.missing);assert.deepEqual(state(),expected);
   if(r.helper==="patchable"){
    const empty=await client.upsert({...req,update:{values:{}}},{key:"empty-patch"});assert.equal(empty.code,"WIRE.BAD_VALUE");assert.deepEqual(state(),expected);
   }
   const updated=pythonRun(f,`
import write
name=os.environ["HELPER"];values=json.loads(os.environ["VALUES"]);update=json.loads(os.environ["UPDATE"])
print(json.dumps(getattr(write,"upsert_"+name)(client,values,update,key=os.environ["KEY"])))
`,{token:"recorder",env:{HELPER:r.helper,VALUES:JSON.stringify(r.values),UPDATE:JSON.stringify(r.update),KEY:updateKey}});
   assert.equal(updated.ok,true,JSON.stringify(updated));assert.equal(updated.outcome,"updated");assert.equal(updated.id,created.id);
   expected[r.helper][0][1]=r.final;expected.journal.push(updateKey);expected.journal.sort();expected.audit+=1;assert.deepEqual(state(),expected);
   const replay=await client.upsert(valid,{key:updateKey});assert.equal(replay.replayed,true);assert.equal(replay.id,created.id);assert.deepEqual(state(),expected);
   observed.push({resource:r.name,staticOmissionAccepted:true,createMissing:r.missing,conflictMissing:r.missing,corrected:true});
  }
  const plain={upsert:"Plain",values:{code:"one",marked:false}};
  const p=await client.upsert(plain,{key:"create-plain"});assert.equal(p.ok,true);assert.equal(p.outcome,"created");
  expected.plain=[["one",false]];expected.journal.push("create-plain");expected.journal.sort();expected.audit+=1;assert.deepEqual(state(),expected);
  const plainUpdate=pythonRun(f,`import write\nprint(json.dumps(write.upsert_plain(client,{"code":"one","marked":False},key="update-plain")))`,{token:"recorder"});
  assert.equal(plainUpdate.ok,true);assert.equal(plainUpdate.outcome,"updated");assert.equal(plainUpdate.id,p.id);
  expected.plain[0][1]=true;expected.journal.push("update-plain");expected.journal.sort();expected.audit+=1;assert.deepEqual(state(),expected);
  console.log(JSON.stringify({wire,typescriptStrict:ts.status,pythonStrict:py.status,observed,plainOmissionAllowed:true,sql:expected}));
 }finally{await f.stop();}
});
