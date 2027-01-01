// One atomic bundle creates the target, composes against its real returned
// identity, and records derived rows without a client round trip.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
import {adoptedComposeFixture} from "./compose-patch-profile-fixture.mjs";
const definition=readFileSync(new URL("../fixtures/ordinary-compose-created-target/app.aip",import.meta.url),"utf8");
const infrastructure=schema=>"aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
const seed="INSERT INTO ${S}.registrar(id) VALUES(1);";
const sourceDDL="CREATE TABLE ${S}.registrar(id bigint PRIMARY KEY); CREATE TABLE ${S}.tray(id bigserial PRIMARY KEY,label text NOT NULL,published boolean NOT NULL); CREATE TABLE ${S}.intake(id bigserial PRIMARY KEY,tray_id bigint NOT NULL REFERENCES ${S}.tray(id),label text NOT NULL); CREATE TABLE ${S}.marker(id bigserial PRIMARY KEY,label text NOT NULL);";
after(cleanupTemp);
for(const profile of ["managed","adopted"])for(const wire of ["decimal","safe"])test("atomic prior created target composition ("+profile+", "+wire+")",{timeout:120000},async()=>{
 const spec={definition,seed,wire,actors:{clerk:1},sdkImport:sdkEntry,infrastructure};
 const f=profile==="managed"?await startFixture(spec):await adoptedComposeFixture({...spec,actorTable:"registrar",sourceDDL});
 try{
  const physical=f.physical??f.sql;
  const idKind=wire==="safe"?"number":"string";
  const canon=id=>{assert.equal(typeof id,idKind);return String(id);};
  const create=(label,published=false)=>({create:"Tray",values:{label,published}});
  const steps=label=>[{transition:"relabel",values:{label}},{create:"Intake",values:{tray:{item:""},label:{item:"label"}}},{transition:"publish"}];
  const nested=(created,label)=>({compose:"Tray",targets:{created},steps:steps(label)});
  const request=(label,published=false)=>({atomic:[create("draft",published),nested(0,label)]});
  let client=await tsClient(f,"clerk");
  const db=()=>({trays:JSON.parse(physical("SELECT COALESCE(json_agg(json_build_array(id::text,label,published) ORDER BY id),'[]'::json) FROM ${S}.tray")),intakes:JSON.parse(physical("SELECT COALESCE(json_agg(json_build_array(i.id::text,i.tray_id::text,i.label,t.label) ORDER BY i.id),'[]'::json) FROM ${S}.intake i JOIN ${S}.tray t ON t.id=i.tray_id")),markers:Number(physical("SELECT count(*) FROM ${S}.marker")),keys:JSON.parse(f.sql("SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem")),audits:Number(f.sql("SELECT count(*) FROM "+infrastructure(f.schema)+".aip_audit"))});
  const initial=db();assert.deepEqual(initial,{trays:[],intakes:[],markers:0,keys:[],audits:0});
  const raw=async(value,key)=>{
   const response=await fetch(f.base+"/apply",{method:"POST",headers:{"content-type":"application/json",authorization:"Bearer "+f.tokens.clerk,"x-aip-contract":f.fingerprint},body:JSON.stringify({request:value,key})});
   return response.json();
  };
  const rejects=async(value,key,code)=>{
   const r=await raw(value,key);assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,code,JSON.stringify(r));assert.deepEqual(db(),initial);
  };
  await rejects(nested(0,"standalone"),"standalone","WIRE.UNKNOWN_KEY");
  await rejects({atomic:[create("draft"),nested(1,"self")]},"self-ref","WIRE.BAD_VALUE");
  await rejects({atomic:[nested(1,"future"),create("draft")]},"forward-ref","WIRE.BAD_VALUE");
  await rejects({atomic:[{create:"Marker",values:{label:"other"}},nested(0,"wrong")]},"wrong-ref","WIRE.TYPE_MISMATCH");
  await rejects({atomic:[create("draft"),{...nested(0,"mixed"),targets:{created:0,ids:[wire==="safe"?1:"1"]}}]},"mixed-ref","WIRE.BAD_VALUE");
  const late=request("failed",true);const rejected=await client.bundle(late,{key:"settle"});assert.equal(rejected.ok,false,JSON.stringify(rejected));assert.equal(rejected.code,"WIRE.INVALID_STATE");assert.deepEqual(db(),initial);
  const good=request("north");
  const settled=await client.bundle(good,{key:"settle"});assert.equal(settled.ok,true,JSON.stringify(settled));
  assert.deepEqual(settled.created.map(r=>r.resource),["Tray","Intake"]);
  const firstTray=canon(settled.created[0].id),firstIntake=canon(settled.created[1].id);
  assert.deepEqual(settled.applied.map(r=>r.changed.map(canon)),[[firstTray],[firstTray]]);
  assert.deepEqual(settled.ops,[{kind:"create",applied:[0,0],created:[0,1]},{kind:"compose",applied:[0,2],created:[1,2]}]);
  const first=db();assert.deepEqual(first,{trays:[[firstTray,"north",true]],intakes:[[firstIntake,firstTray,"north","north"]],markers:0,keys:["settle"],audits:4});
  const secondRequest=request("south");
  const py=pythonRun(f,`
ops=json.loads(os.environ["REQUEST"])["atomic"]
r=client.bundle(ops,key="south")
kind=int if binding.ID_WIRE=="safe-number-v13" else str
assert r["ok"] and [v["resource"] for v in r["created"]]==["Tray","Intake"]
assert all(type(v["id"]) is kind for v in r["created"])
assert [v["changed"] for v in r["applied"]]==[[r["created"][0]["id"]],[r["created"][0]["id"]]]
assert r["ops"]==[{"kind":"create","applied":[0,0],"created":[0,1]},{"kind":"compose","applied":[0,2],"created":[1,2]}]
print(json.dumps(r))
`,{token:"clerk",env:{REQUEST:JSON.stringify(secondRequest)}});
  const secondTray=canon(py.created[0].id),secondIntake=canon(py.created[1].id);
  const final=db();assert.deepEqual(final,{trays:[[firstTray,"north",true],[secondTray,"south",true]],intakes:[[firstIntake,firstTray,"north","north"],[secondIntake,secondTray,"south","south"]],markers:0,keys:["settle","south"],audits:8});
  client=await tsClient(f,"clerk");
  const read={read:"Tray",select:["id","label","published"],sort:[{field:"id",dir:"asc"}],limit:12};
  assert.deepEqual((await client.read(read)).rows.map(r=>[canon(r.id),r.label,r.published]),final.trays);
  const pyRows=pythonRun(f,`print(json.dumps(binding.read_tray(client,json.loads(os.environ["REQUEST"]))))`,{token:"clerk",env:{REQUEST:JSON.stringify(read)}});
  assert.deepEqual(pyRows.map(r=>[canon(r.id),r.label,r.published]),final.trays);
  f.verifySource?.();await f.restart();client=await tsClient(f,"clerk");
  const replay=await client.bundle(good,{key:"settle"});assert.equal(replay.ok,true);assert.equal(replay.replayed,true);assert.deepEqual(replay.created,settled.created);assert.deepEqual(replay.applied,settled.applied);assert.deepEqual(replay.ops,settled.ops);
  const pyReplay=pythonRun(f,`
r=client.bundle(json.loads(os.environ["REQUEST"])["atomic"],key="south")
assert r["ok"] and r["replayed"]
print(json.dumps({"created":r["created"],"applied":r["applied"],"ops":r["ops"]}))
`,{token:"clerk",env:{REQUEST:JSON.stringify(secondRequest)}});
  assert.deepEqual(pyReplay,{created:py.created,applied:py.applied,ops:py.ops});assert.deepEqual(db(),final);f.verifySource?.();
  console.log(JSON.stringify({profile,wire,first,final,replayed:true}));
 }finally{await f.stop();}
});
