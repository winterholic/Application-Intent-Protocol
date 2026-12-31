import assert from "node:assert/strict";
import {readFileSync,writeFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {binary,cleanupTemp,root,run,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-shared-lot-rule/app.aip"),"utf8");
const changed=definition.replace("l.score >= 60","l.score >= 70");
assert.notEqual(changed,definition);
assert.equal(definition.split("l.score >= 60").length,2);
assert.equal(definition.split("\n").filter((line,i)=>line!==changed.split("\n")[i]).length,1);
const seed="INSERT INTO ${S}.inspector(id) VALUES(1); INSERT INTO ${S}.lot(id,label,score,reviewed,state) VALUES "+
 "(1,'Below',59,true,'open'),(2,'Border',65,true,'open'),(3,'Ready',70,true,'open'),(4,'Not reviewed',95,false,'open'),(5,'Completed',100,true,'done'),(6,'Reserve',90,true,'open');";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary shared readiness rule, one-line change reaches aggregate and transition ("+wire+")",{timeout:180000},async()=>{
 const scenarios=[];
 for(const [threshold,app] of [[60,definition],[70,changed]]){
  const f=await startFixture({definition:app,seed,wire,actors:{inspector:1},sdkImport:sdkEntry});
  try{
   let client=await tsClient(f,"inspector");
   const id=n=>wire==="safe"?n:String(n);
   const apply=(ids,key)=>client.apply({apply:"Lot.complete",target:{ids:ids.map(id)}},{key});
   const eligible=()=>JSON.parse(f.sql("SELECT COALESCE(json_agg(id::text ORDER BY id),'[]'::json) FROM ${S}.lot WHERE reviewed AND score >= "+threshold+" AND state='open'"));
   const state=()=>f.sql("SELECT jsonb_agg(to_jsonb(l) ORDER BY id) FROM ${S}.lot l");
   const count=async()=>{const rows=eligible(),sdk=await client.aggregate({aggregate:"Lot.readyCount"});assert.equal(sdk,rows.length);return rows};
   const executionDigest=JSON.parse(run(binary,["service","check",f.appPath])).executionDigest;
   const before=await count();
   assert.deepEqual(before,threshold===60?["2","3","6"]:["3","6"]);
   // Mixed valid/invalid targets are an ordinary bounded atomic write.
   const original=state(),mixed=await apply([1,3],"mixed-readiness");
   assert.equal(mixed.ok,false,JSON.stringify(mixed));assert.equal(mixed.code,"WIRE.INVALID_STATE");assert.equal(state(),original);assert.deepEqual(await count(),before);
   const edge=await apply([2],"borderline-readiness");
   if(threshold===60){assert.equal(edge.ok,true,JSON.stringify(edge));assert.deepEqual(edge.changed,[id(2)]);}
   else{assert.equal(edge.ok,false,JSON.stringify(edge));assert.equal(edge.code,"WIRE.INVALID_STATE");assert.equal(state(),original);}
   assert.deepEqual(await count(),["3","6"]);
   const completed=await apply([3,6],"complete-current-ready");
   assert.equal(completed.ok,true,JSON.stringify(completed));assert.deepEqual(completed.changed,[id(3),id(6)]);
   assert.deepEqual(await count(),[]);
   const finished=state();
   await f.restart();client=await tsClient(f,"inspector");
   const replay=await apply([3,6],"complete-current-ready");
   assert.equal(replay.ok,true);assert.equal(replay.replayed,true);assert.equal(state(),finished);
   const py=pythonRun(f,`
import json
result=client.aggregate("Lot.readyCount")
rows=binding.read_lot(client,{"read":"Lot","select":["id","state"],"sort":[{"field":"id","dir":"asc"}]})
print(json.dumps({"count":result,"rows":[[str(r["id"]),r["state"]] for r in rows]}))
`,{token:"inspector"});
   assert.equal(py.count,0);
   assert.deepEqual(py.rows,JSON.parse(f.sql("SELECT json_agg(json_build_array(id::text,state) ORDER BY id) FROM ${S}.lot")));
   scenarios.push({threshold,initial:before,remaining:0,edge:edge.ok,mixedCode:mixed.code,replayed:true,executionDigest,fingerprint:f.fingerprint,rows:py.rows});
  }finally{await f.stop()}
 }
 assert.equal(scenarios[0].fingerprint,scenarios[1].fingerprint,"rule-only change does not change the public contract");
 assert.notEqual(scenarios[0].executionDigest,scenarios[1].executionDigest,"execution meaning changes");
 console.log(JSON.stringify({wire,scenarios}));
});

for(const wire of ["decimal","safe"])test("ordinary one-line shared rule migration preserves stored lots and existing generated binding ("+wire+")",{timeout:180000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{inspector:1},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?n:String(n);
  let client=await tsClient(f,"inspector");
  const state=()=>f.sql("SELECT jsonb_agg(to_jsonb(l) ORDER BY id) FROM ${S}.lot l");
  const original=state();
  const metadata=()=>JSON.parse(f.sql("SELECT json_build_object('definition',facts_digest,'structure',structure_digest) FROM ${S}.aip_migrate_meta WHERE singleton=true"));
  const originalMetadata=metadata();
  assert.equal(await client.aggregate({aggregate:"Lot.readyCount"}),3);
  const oldBinding=readFileSync(join(f.dir,"binding.ts"));
  const oldPyBinding=readFileSync(join(f.dir,"binding.py"));
  const nextFile=join(f.dir,"next-rule.aip");writeFileSync(nextFile,changed);
  const nextTs=join(f.dir,"next-rule.ts"),nextPy=join(f.dir,"next-rule.py");
  run(binary,["service","gen",nextFile,"--wire",wire,"--out",nextTs,"--sdk-import",sdkEntry]);
  run(binary,["service","gen",nextFile,"--wire",wire,"--lang","python","--out",nextPy]);
  assert.deepEqual(readFileSync(nextTs),oldBinding);assert.deepEqual(readFileSync(nextPy),oldPyBinding);
  const previewArgs=["service","migrate",nextFile,"--config",f.configPath];
  const plan=JSON.parse(run(binary,previewArgs));
  assert.equal(plan.ok,true,JSON.stringify(plan));assert.equal(plan.blocked,false,JSON.stringify(plan));
  assert.match(plan.digest,/^[a-f0-9]{64}$/u);assert.notEqual(plan.oldDigest,plan.newDigest);assert.equal(originalMetadata.definition,plan.oldDigest);
  assert.equal(state(),original);
  const refused=run(binary,[...previewArgs,"--apply","0".repeat(64)],{allowFail:true});
  assert.notEqual(refused.status,0);assert.match(refused.stdout+refused.stderr,/PLAN_CHANGED/u);assert.equal(state(),original);
  const applied=JSON.parse(run(binary,[...previewArgs,"--apply",plan.digest]));assert.equal(applied.ok,true,JSON.stringify(applied));
  assert.equal(state(),original);assert.deepEqual(metadata(),{definition:plan.newDigest,structure:originalMetadata.structure});
  writeFileSync(f.appPath,changed);await f.restart();client=await tsClient(f,"inspector");
  assert.equal(await client.aggregate({aggregate:"Lot.readyCount"}),2);
  const refusedBorder=await client.apply({apply:"Lot.complete",target:{ids:[id(2)]}},{key:"threshold-changed-border"});
  assert.equal(refusedBorder.ok,false,JSON.stringify(refusedBorder));assert.equal(refusedBorder.code,"WIRE.INVALID_STATE");assert.equal(state(),original);
  const accepted=await client.apply({apply:"Lot.complete",target:{ids:[id(3)]}},{key:"threshold-changed-ready"});
  assert.equal(accepted.ok,true,JSON.stringify(accepted));assert.equal(await client.aggregate({aggregate:"Lot.readyCount"}),1);
  const py=pythonRun(f,`import json
print(json.dumps(client.aggregate("Lot.readyCount")))
`,{token:"inspector"});
  assert.equal(py,1);
  console.log(JSON.stringify({wire,oldExecution:plan.oldDigest,newExecution:plan.newDigest,oldBindingRetained:true,storedLotsPreserved:true,structurePreserved:true,changedCount:2,remaining:1}));
 }finally{await f.stop()}
});
