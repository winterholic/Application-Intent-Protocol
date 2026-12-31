// Actual existing service compose path, local opt-in generated request
// helper, TS/Python same-key replay, and a SQL oracle. No server semantics change.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {join} from "node:path";
import {readFileSync} from "node:fs";
import {pathToFileURL} from "node:url";
import {cleanupTemp,startFixture,run,binary} from "../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "./final-support.mjs";
import {source} from "./fixtures/compose-authoring-source.mjs";
const seed="INSERT INTO ${S}.editor(id) VALUES(1); INSERT INTO ${S}.draft(id,owner_id,title,occurred,link,memo,state,unrelated) VALUES(1,1,'draft','2026-12-31T03:00:00Z','https://example.test/original','memo','open','not declared');";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary declared compose requests exact constants and source paths ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition:source,seed,wire,actors:{editor:1},sdkImport:sdkEntry});
 try{
  for(const [lang,ext] of [["ts","ts"],["python","py"]]){
   const binding=join(f.dir,"binding."+ext),before=readFileSync(binding);
   const args=["service","gen",f.appPath,"--wire",wire,"--lang",lang,"--compose-requests","--binding-import",lang==="ts"?"./binding.ts":"binding","--out",join(f.dir,"compose."+ext)];
   if(lang==="ts")args.push("--sdk-import",sdkEntry);
   const generated=JSON.parse(run(binary,args,{cwd:f.dir}));assert.equal(generated.composeSidecarVersion,"aip-compose-request-sidecar/1");assert.equal(generated.fingerprint,f.fingerprint);assert.deepEqual(readFileSync(binding),before);
  }
  const id=wire==="safe"?1:"1",c=await tsClient(f,"editor"),{composeDeclared}=await import(pathToFileURL(join(f.dir,"compose.ts")));
  const req=(values,transition=false)=>({compose:"Draft",targets:{ids:[id]},steps:[...(transition?[{transition:"mark"}]:[]),{create:"Note",values}]});
  const constants=req({owner:{item:"owner"},title:{const:"written"},occurred:{const:"2026-12-31T03:10:00Z"},link:{const:"https://example.test/written"}},true);
  const items=req({owner:{item:"owner"},title:{item:"title"},occurred:{item:"occurred"},link:{item:"link"},memo:{item:"memo"},draft:{item:""}});
  const first=await composeDeclared(c,constants,{key:"compose-const"});assert.equal(first.ok,true,JSON.stringify(first));
  const py=pythonRun(f,`
from compose import compose_declared
requests=json.loads(os.environ['COMPOSE'])
first=compose_declared(client,requests['constants'],key='compose-const')
second=compose_declared(client,requests['items'],key='compose-items')
from aip_sdk import AipError
try:
 compose_declared(client,{'compose':'Draft','targets':requests['items']['targets'],'steps':[]},key='empty')
 raise AssertionError('empty compose accepted')
except AipError as e:
 assert e.code=='WIRE.BAD_REQUEST'
print(json.dumps({'replay':first,'items':second}))
`,{token:"editor",env:{COMPOSE:JSON.stringify({constants,items})}});
  assert.equal(py.replay.ok,true);assert.equal(py.replay.replayed,true);assert.deepEqual(py.replay.created,first.created);assert.deepEqual(py.replay.applied,first.applied);assert.equal(py.items.ok,true);
  const ordinary={owner:{item:"owner"},title:{item:"title"},occurred:{item:"occurred"},link:{item:"link"}};
  const malformed=[req({...ordinary,title:{item:"memo"}}),req({...ordinary,owner:{const:id}}),req({...ordinary,draft:{const:null}}),req({...ordinary,draft:{item:"owner"}}),req({...ordinary,draft:{item:"id"}}),req({...ordinary,title:{item:"unrelated"}}),req({...ordinary,occurred:{item:"link"}})];
  const refused=[];for(let i=0;i<malformed.length;i++){const denied=await composeDeclared(c,malformed[i],{key:"compose-refused-"+i});refused.push(denied.code);}
  assert.deepEqual(refused,["WIRE.TYPE_MISMATCH","WIRE.VALUE_SOURCE_NOT_ALLOWED","WIRE.VALUE_SOURCE_NOT_ALLOWED","WIRE.TYPE_MISMATCH","WIRE.VALUE_SOURCE_NOT_ALLOWED","WIRE.VALUE_SOURCE_NOT_ALLOWED","WIRE.TYPE_MISMATCH"]);
  const pyRefused=pythonRun(f,`
from compose import compose_declared
requests=json.loads(os.environ['COMPOSE'])
result=[]
for i,q in enumerate(requests):
 result.append(compose_declared(client,q,key='compose-py-refused-'+str(i))['code'])
print(json.dumps(result))
`,{token:"editor",env:{COMPOSE:JSON.stringify(malformed)}});
  assert.deepEqual(pyRefused,refused);
  const state=JSON.parse(f.sql("SELECT json_agg(json_build_array(title,to_char(occurred AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI:SS'),link,memo,owner_id,draft_id) ORDER BY id) FROM ${S}.note"));
  assert.deepEqual(state,[["written","2026-12-31 03:10:00","https://example.test/written",null,1,null],["draft","2026-12-31 03:00:00","https://example.test/original","memo",1,1]]);
  assert.equal(f.sql("SELECT state FROM ${S}.draft WHERE id=1"),"marked");
  assert.deepEqual((await c.read({read:"Note",select:["id","title","occurred","link","memo"],sort:[{field:"id"}]})).rows.map(r=>[r.title,r.link,r.memo]),state.map(r=>[r[0],r[2],r[3]]));
  console.log(JSON.stringify({wire,fingerprint:f.fingerprint,state,replayed:py.replay.replayed,refused}));
 }finally{await f.stop();}
});
