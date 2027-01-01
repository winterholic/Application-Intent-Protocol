// Existing database defaults remain physical DB authority inside composed creates.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {pathToFileURL} from "node:url";
import {cleanupTemp,run,binary} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
import {adoptedComposeFixture} from "./compose-patch-profile-fixture.mjs";
const definition=readFileSync(new URL("../fixtures/ordinary-compose-default/app.aip",import.meta.url),"utf8");
const infrastructure=schema=>"aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
const sourceDDL="CREATE TABLE ${S}.registrar(id bigint PRIMARY KEY); CREATE TABLE ${S}.tray(id bigint PRIMARY KEY,label text NOT NULL,published boolean NOT NULL); CREATE TABLE ${S}.intake(id bigserial PRIMARY KEY,tray_id bigint NOT NULL REFERENCES ${S}.tray(id),label text NOT NULL,priority bigint NOT NULL DEFAULT 3,memo text DEFAULT 'factory');";
const seed="INSERT INTO ${S}.registrar VALUES(1); INSERT INTO ${S}.tray VALUES(1,'north',false),(2,'south',false),(3,'late',true);";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("declared compose default omission preserves actual adopted DB authority ("+wire+")",{timeout:120000},async()=>{
 const f=await adoptedComposeFixture({definition,managedDefinition:definition.replaceAll(" default database",""),actorTable:"registrar",sourceDDL,seed,wire,sdkImport:sdkEntry,infrastructure});
 try{
  for(const [lang,ext,module] of [["ts","ts","./binding.ts"],["python","py","binding"]]){
   const normal=join(f.dir,"binding."+ext),before=readFileSync(normal);
   const args=["service","gen",f.appPath,"--wire",wire,"--lang",lang,"--compose-requests","--binding-import",module,"--out",join(f.dir,"compose_defaults."+ext)];
   if(lang==="ts")args.push("--sdk-import",sdkEntry);
   const generated=JSON.parse(run(binary,args,{cwd:f.dir}));assert.equal(generated.fingerprint,f.fingerprint);assert.deepEqual(readFileSync(normal),before);
  }
  const {composeDeclared}=await import(pathToFileURL(join(f.dir,"compose_defaults.ts")));
  const id=n=>wire==="safe"?Number(n):String(n);
  const make=(target,extras={},publish=false)=>({compose:"Tray",targets:{ids:[id(target)]},steps:[{create:"Intake",values:{tray:{item:""},label:{item:"label"},...extras}},...(publish?[{transition:"publish"}]:[])]});
  let client=await tsClient(f,"clerk");
  const state=()=>({rows:JSON.parse(f.physical("SELECT COALESCE(json_agg(json_build_array(tray_id::text,label,priority,memo) ORDER BY id),'[]'::json) FROM ${S}.intake")),trays:JSON.parse(f.physical("SELECT json_agg(json_build_array(id::text,published) ORDER BY id) FROM ${S}.tray")),keys:JSON.parse(f.sql("SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem")),audits:Number(f.sql("SELECT count(*) FROM "+infrastructure(f.schema)+".aip_audit"))});
  const before=state();const bad=await composeDeclared(client,make(1,{priority:{const:null}}),{key:"bad-null"});assert.equal(bad.ok,false);assert.equal(bad.code,"WIRE.BAD_VALUE");assert.deepEqual(state(),before);
  const late=await composeDeclared(client,make(3,{},true),{key:"late"});assert.equal(late.ok,false);assert.equal(late.code,"WIRE.INVALID_STATE");assert.deepEqual(state(),before);
  const omitted=await composeDeclared(client,make(1,{},true),{key:"omitted"});assert.equal(omitted.ok,true,JSON.stringify(omitted));
  const explicit=await composeDeclared(client,make(2,{priority:{const:0},memo:{const:null}},true),{key:"explicit"});assert.equal(explicit.ok,true,JSON.stringify(explicit));
  const pyRequest=make(3,{memo:{const:null}});
  const pyResult=pythonRun(f,`
from compose_defaults import compose_declared
r=compose_declared(client,json.loads(os.environ["REQUEST"]),key="late")
assert r["ok"] and len(r["created"])==1
print(json.dumps(r))
`,{token:"clerk",env:{REQUEST:JSON.stringify(pyRequest)}});
  assert.equal(pyResult.ok,true);
  const final=state();assert.deepEqual(final.rows,[["1","north",3,"factory"],["2","south",0,null],["3","late",3,null]]);assert.deepEqual(final.trays,[["1",true],["2",true],["3",true]]);assert.deepEqual(final.keys,["explicit","late","omitted"]);assert.equal(final.audits,5);
  client=await tsClient(f,"clerk");
  const rows=await client.read({read:"Intake",select:["id","tray","label","priority","memo"],sort:[{field:"id",dir:"asc"}],limit:10});
  const pyRows=pythonRun(f,`
rows=binding.read_intake(client,{"read":"Intake","select":["id","tray","label","priority","memo"],"sort":[{"field":"id","dir":"asc"}],"limit":10})
print(json.dumps(rows))
`,{token:"clerk"});
  assert.deepEqual(rows.rows,pyRows);assert.deepEqual(rows.rows.map(r=>[String(r.tray),r.label,r.priority,r.memo]),final.rows);
  f.verifySource();await f.restart();client=await tsClient(f,"clerk");
  const replay=await composeDeclared(client,make(1,{},true),{key:"omitted"});assert.equal(replay.replayed,true);assert.deepEqual(replay.created,omitted.created);
  const pyReplay=pythonRun(f,`
from compose_defaults import compose_declared
r=compose_declared(client,json.loads(os.environ["REQUEST"]),key="late")
assert r["ok"] and r["replayed"]
print(json.dumps(r["created"]))
`,{token:"clerk",env:{REQUEST:JSON.stringify(pyRequest)}});
  assert.deepEqual(pyReplay,pyResult.created);assert.deepEqual(state(),final);f.verifySource();
  console.log(JSON.stringify({wire,profile:"adopted",before,final,replayed:true}));
 }finally{await f.stop();}
});
