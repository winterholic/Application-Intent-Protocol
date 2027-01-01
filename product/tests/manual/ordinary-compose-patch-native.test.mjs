// Declarative patch-bearing compose: explicit shared partial values, before/after
// copied item fields and one atomic business transaction. Real user-owned
// synthetic managed/adopted PG fixture, both existing ID wires.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {pathToFileURL} from "node:url";
import {cleanupTemp,startFixture,run,binary} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
import {adoptedComposeFixture} from "./compose-patch-profile-fixture.mjs";
const definition=readFileSync(new URL("../fixtures/ordinary-compose-patch/app.aip",import.meta.url),"utf8");
const seed="INSERT INTO ${S}.compose_clerk(id) VALUES(1); INSERT INTO ${S}.workbench(id,name) VALUES(1,'north'),(2,'south'); "+
 "INSERT INTO ${S}.piece(id,bench_id,label,memo,closed) VALUES(1,1,'first','paper',false),(2,1,'second','glass',false),(3,2,'third','stone',false),(4,1,'old','kept',true);";
const infrastructure=schema=>"aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
after(cleanupTemp);
for(const profile of ["managed","adopted"])for(const wire of ["decimal","safe"])test("ordinary declared compose patch and copy ("+profile+", "+wire+")",{timeout:120000},async()=>{
 const spec={definition,seed,wire,actors:{clerk:1},sdkImport:sdkEntry,infrastructure};
 const f=profile==="managed"?await startFixture(spec):await adoptedComposeFixture(spec);
 try{
  const id=n=>wire==="safe"?Number(n):String(n);
  const canon=x=>{assert.equal(typeof x,wire==="safe"?"number":"string");return String(x);};
  const physical=f.physical??f.sql;
  const readPieces={read:"Piece",select:["id","bench","label","memo","closed"],sort:[{field:"id",dir:"asc"}],limit:12};
  const readRecords={read:"InspectionRecord",select:["id","piece","label","memo"],sort:[{field:"id",dir:"asc"}],limit:12};
  const sqlState=()=>({pieces:JSON.parse(physical("SELECT json_agg(json_build_array(id::text,bench_id::text,label,memo,closed) ORDER BY id) FROM ${S}.piece")),
    records:JSON.parse(physical("SELECT COALESCE(json_agg(json_build_array(id::text,piece_id::text,label,memo) ORDER BY id),'[]'::json) FROM ${S}.inspection_record")),
    keys:JSON.parse(f.sql("SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem")),
    audits:Number(f.sql("SELECT count(*) FROM "+infrastructure(f.schema)+".aip_audit"))});
  let client=await tsClient(f,"clerk");
  const observe=async(expected)=>{
   const pieces=(await client.read(readPieces)).rows.map(x=>[canon(x.id),canon(x.bench),x.label,x.memo,x.closed]);
   const records=(await client.read(readRecords)).rows.map(x=>[canon(x.id),canon(x.piece),x.label,x.memo]);
   assert.deepEqual({pieces,records},{pieces:expected.pieces,records:expected.records});
   const py=pythonRun(f,`
kind=int if binding.ID_WIRE=="safe-number-v13" else str
p=binding.read_piece(client,json.loads(os.environ["PIECES"]))
r=binding.read_inspection_record(client,json.loads(os.environ["RECORDS"]))
assert all(type(x["id"]) is kind and type(x["bench"]) is kind for x in p)
assert all(type(x["id"]) is kind and type(x["piece"]) is kind for x in r)
print(json.dumps({"pieces":[[str(x["id"]),str(x["bench"]),x["label"],x["memo"],x["closed"]] for x in p],"records":[[str(x["id"]),str(x["piece"]),x["label"],x["memo"]] for x in r]}))
`,{token:"clerk",env:{PIECES:JSON.stringify(readPieces),RECORDS:JSON.stringify(readRecords)}});
   assert.deepEqual(py,{pieces:expected.pieces,records:expected.records});
   f.verifySource?.();
  };
  const patch=values=>({transition:"relabel",values});
  const copy={create:"InspectionRecord",values:{piece:{item:""},label:{item:"label"},memo:{item:"memo"}}};
  const close={transition:"close"};
  const compose=(ids,steps)=>({compose:"Piece",targets:{ids:ids.map(id)},steps});
  const raw=async(request,key)=>{
   const response=await fetch(f.base+"/apply",{method:"POST",headers:{"content-type":"application/json",authorization:"Bearer "+f.tokens.clerk,"x-aip-contract":f.fingerprint},body:JSON.stringify({request,key})});
   return response.json();
  };
  const reject=async(request,key,code,before)=>{
   const r=await raw(request,key);assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,code,JSON.stringify(r));assert.deepEqual(sqlState(),before);
  };
  const start=sqlState();assert.deepEqual(start,{pieces:[["1","1","first","paper",false],["2","1","second","glass",false],["3","2","third","stone",false],["4","1","old","kept",true]],records:[],keys:[],audits:0});
  await observe(start);
  let invalidIndex=0;
  for(const [step,code] of [
   [{transition:"relabel"},"WIRE.BAD_REQUEST"],[patch({}),"WIRE.BAD_VALUE"],[patch({label:null}),"WIRE.BAD_VALUE"],[patch({closed:true}),"WIRE.FIELD_NOT_EXPOSED"],
   [patch({label:{item:"label"}}),"WIRE.BAD_VALUE"],[{transition:"relabel",on:"self",values:{label:"x"}},"WIRE.STEP_NOT_ALLOWED"],[{transition:"close",values:{label:"x"}},"WIRE.UNKNOWN_KEY"],
  ])await reject(compose([1],[step]),"bad-"+(++invalidIndex),code,start);
  await reject(compose([1,2,4],[patch({label:"too many"})]),"step-cap","WIRE.BULK_LIMIT",start);
  await reject(compose([1,3],[patch({label:"wrong bench"}),copy]),"cross-bench","WIRE.NOT_SAME_SCOPE",start);
  await reject(compose([1,4],[patch({label:"rollback"}),close]),"late-close","WIRE.INVALID_STATE",start);
  // Generate separate opt-in local typed helpers against the existing ordinary binding.
  for(const [lang,ext,module] of [["ts","ts","./binding.ts"],["python","py","binding"]]){
   const binding=join(f.dir,"binding."+ext),before=readFileSync(binding);
   const args=["service","gen",f.appPath,"--wire",wire,"--lang",lang,"--compose-requests","--binding-import",module,"--out",join(f.dir,"compose_patch."+ext)];
   if(lang==="ts")args.push("--sdk-import",sdkEntry);
   const generated=JSON.parse(run(binary,args,{cwd:f.dir}));assert.equal(generated.fingerprint,f.fingerprint);assert.deepEqual(readFileSync(binding),before);
  }
  const {composeDeclared}=await import(pathToFileURL(join(f.dir,"compose_patch.ts")));
  // Ordinary same-value patch keeps the current apply settlement behavior; no new no-op semantics.
  const noOp=await composeDeclared(client,compose([1],[patch({label:"first"})]),{key:"same-value"});
  assert.equal(noOp.ok,true,JSON.stringify(noOp));assert.deepEqual(noOp.applied[0].changed,[id(1)]);assert.deepEqual(noOp.applied[0].unchanged,[]);
  assert.deepEqual(sqlState(),{...start,keys:["same-value"],audits:1});
  // The newly shared patch preserves omitted memo until it is explicitly
  // cleared. A subsequent create copies the already updated label and original memo.
  const main=compose([2,1],[patch({label:"ready"}),copy,patch({memo:null}),close]);
  const settled=await composeDeclared(client,main,{key:"publish"});
  assert.equal(settled.ok,true,JSON.stringify(settled));
  assert.deepEqual(settled.applied.map(x=>x.changed),[[id(1),id(2)],[id(1),id(2)],[id(1),id(2)]]);
  assert.ok(settled.applied.every(x=>x.unchanged.length===0));
  assert.equal(settled.created.length,2);
  // Source row order need not be caller id ordering: correlate actual generated ids to independent SQL and exact source fields.
  const state1=sqlState();
  assert.deepEqual(state1.pieces,[["1","1","ready",null,true],["2","1","ready",null,true],start.pieces[2],start.pieces[3]]);
  assert.deepEqual(state1.records.map(x=>x.slice(1)).sort((a,b)=>a[0].localeCompare(b[0])),[["1","ready","paper"],["2","ready","glass"]]);
  assert.deepEqual(state1.records.map(x=>x[0]).sort(),settled.created.map(x=>canon(x.id)).sort());
  assert.deepEqual(state1.keys,["publish","same-value"]);assert.equal(state1.audits,9);
  await observe(state1);
  const pyRequest=compose([3],[patch({memo:null}),copy,close]);
  const pyResult=pythonRun(f,`
from compose_patch import compose_declared
r=compose_declared(client,json.loads(os.environ["REQUEST"]),key="publish-south")
kind=int if binding.ID_WIRE=="safe-number-v13" else str
assert r["ok"] and [x["changed"] for x in r["applied"]]==[[kind(3)],[kind(3)]]
assert len(r["created"])==1 and type(r["created"][0]["id"]) is kind
print(json.dumps(r))
`,{token:"clerk",env:{REQUEST:JSON.stringify(pyRequest)}});
  client=await tsClient(f,"clerk");
  const final=sqlState();
  assert.deepEqual(final.pieces,[state1.pieces[0],state1.pieces[1],["3","2","third",null,true],start.pieces[3]]);
  assert.deepEqual(final.records,[...state1.records,[canon(pyResult.created[0].id),"3","third",null]]);
  assert.deepEqual(final.keys,["publish","publish-south","same-value"]);assert.equal(final.audits,12);
  await observe(final);
  await f.restart();client=await tsClient(f,"clerk");
  const replay=await composeDeclared(client,main,{key:"publish"});
  assert.equal(replay.ok,true);assert.equal(replay.replayed,true);assert.deepEqual(replay.applied,settled.applied);assert.deepEqual(replay.created,settled.created);
  const pyReplay=pythonRun(f,`
from compose_patch import compose_declared
r=compose_declared(client,json.loads(os.environ["REQUEST"]),key="publish-south")
assert r["ok"] and r["replayed"]
print(json.dumps({"created":r["created"],"applied":r["applied"]}))
`,{token:"clerk",env:{REQUEST:JSON.stringify(pyRequest)}});
  assert.deepEqual(pyReplay,{created:pyResult.created,applied:pyResult.applied});
  assert.deepEqual(sqlState(),final);await observe(final);
  console.log(JSON.stringify({wire,profile,start,state1,final,replayed:true}));
 }finally{await f.stop();}
});
