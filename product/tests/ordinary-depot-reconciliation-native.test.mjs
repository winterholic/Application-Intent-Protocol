// Independent ordinary business gate: new certificate issuance at a depot is
// impossible until its historical specimens have a recorded certificate. No app code.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-depot-reconciliation/app.aip"),"utf8");
const seed=[
 "INSERT INTO ${S}.clerk(id) VALUES(1)",
 "INSERT INTO ${S}.depot(id,name) VALUES(1,'Restoration west'),(2,'Materials annex')",
 "INSERT INTO ${S}.specimen(id,depot_id,tag,legacy,admitted) VALUES(1,1,'paper catalogue',true,true),(2,1,'glass catalogue',true,true),(3,1,'new textile',false,false),(4,2,'new alloy',false,false),(5,1,'new clay',false,false)",
 "INSERT INTO ${S}.certificate(id,specimen_id) VALUES(70,1)",
 "UPDATE ${S}.specimen SET certificate_id=70 WHERE id=1",
 "SELECT setval(pg_get_serial_sequence('${S}.certificate','id'),70,true)"
].join(";")+";";
const physical=sql=>JSON.parse(sql("SELECT json_build_object('specimens',(SELECT json_agg(json_build_array(id,depot_id,legacy,admitted,certificate_id) ORDER BY id) FROM ${S}.specimen),'certificates',(SELECT json_agg(json_build_array(id,specimen_id) ORDER BY id) FROM ${S}.certificate),'sequence',(SELECT last_value FROM ${S}.certificate_id_seq))"));
const linked=(state,n)=>state.specimens.find(r=>r[0]===n).slice(3);
after(cleanupTemp);
for(const wire of ["decimal","safe"]) test(`ordinary reconciliation before depot certificate issuance (${wire})`,{timeout:120_000},async()=>{
 const f=await startFixture({definition,seed,wire,sdkImport:join(root,"product/sdk/index.ts")});
 try{
  const {contract}=await import(join(f.dir,"binding.ts"));
  const id=n=>wire==="safe"?n:String(n);
  const client=(base=f.base)=>connect(base,f.tokens.user,contract);
  const register=(n,key,base=f.base)=>client(base).apply({apply:"Specimen.register",target:{ids:[id(n)]}},{key});
  const before=physical(f.sql);
  assert.equal(before.sequence,70);
  assert.deepEqual(linked(before,2),[true,null]);
  assert.deepEqual(linked(before,3),[false,null]);
  const denied=await register(3,"west-before-reconciliation");
  assert.equal(denied.ok,false,JSON.stringify(denied));
  assert.equal(denied.code,"WIRE.INVALID_STATE");
  assert.deepEqual(physical(f.sql),before,"incomplete history cannot allocate or admit");
  const annex=await register(4,"annex-independent");
  assert.equal(annex.ok,true,JSON.stringify(annex));
  const one=physical(f.sql);
  assert.deepEqual(linked(one,4),[true,71],"separate depot is not held by the incomplete batch");
  assert.deepEqual(linked(one,3),[false,null]);
  assert.deepEqual(one.certificates,[[70,1],[71,4]]);
  // Explicit reviewed historical mapping; not a general product importer claim.
  f.sql("INSERT INTO ${S}.certificate(id,specimen_id) VALUES(75,2); UPDATE ${S}.specimen SET certificate_id=75 WHERE id=2; SELECT setval(pg_get_serial_sequence('${S}.certificate','id'),75,true)");
  const mapped=physical(f.sql);
  assert.deepEqual(linked(mapped,2),[true,75]);
  const first=await register(3,"west-after-reconciliation");
  assert.equal(first.ok,true,JSON.stringify(first));
  const allocated=physical(f.sql);
  assert.deepEqual(linked(allocated,3),[true,76]);
  assert.deepEqual(allocated.certificates,[[70,1],[71,4],[75,2],[76,3]]);
  await f.restart();
  const replay=await register(3,"west-after-reconciliation");
  assert.equal(replay.ok,true);assert.equal(replay.replayed,true);
  assert.deepEqual(physical(f.sql),allocated);
  const duplicate=await register(3,"west-already-admitted");
  assert.equal(duplicate.ok,false);assert.equal(duplicate.code,"WIRE.INVALID_STATE");
  assert.deepEqual(physical(f.sql),allocated,"invalid same specimen cannot allocate");
  const second=await register(5,"west-followup");
  assert.equal(second.ok,true,JSON.stringify(second));
  const final=physical(f.sql);
  assert.deepEqual(linked(final,5),[true,77]);
  assert.equal(final.sequence,77);
  assert.deepEqual(final.certificates,[[70,1],[71,4],[75,2],[76,3],[77,5]]);
  const visible=(await client().read({read:"Certificate",select:["id","specimen"],sort:[{field:"id",dir:"asc"}]})).rows;
  assert.deepEqual(visible.map(r=>[r.id,r.specimen]),final.certificates.map(pair=>pair.map(id)));
  console.log(JSON.stringify({wire,deniedCode:denied.code,duplicateCode:duplicate.code,annex:71,west:[76,77],replayed:replay.replayed,certificates:final.certificates.length}));
 }finally{await f.stop();}
});

for(const wire of ["decimal","safe"]) test(`fresh depot issues first certificates exactly once (${wire})`,{timeout:120_000},async()=>{
 const freshSeed=[
  "INSERT INTO ${S}.clerk(id) VALUES(1)",
  "INSERT INTO ${S}.depot(id,name) VALUES(1,'New textile vault')",
  "INSERT INTO ${S}.specimen(id,depot_id,tag,legacy,admitted) VALUES(1,1,'new fabric',false,false),(2,1,'new paper',false,false)"
 ].join(";")+";";
 const f=await startFixture({definition,seed:freshSeed,wire,sdkImport:join(root,"product/sdk/index.ts")});
 let second;
 try{
  const {contract}=await import(join(f.dir,"binding.ts"));
  const id=n=>wire==="safe"?n:String(n);
  const register=(n,key,base=f.base)=>connect(base,f.tokens.user,contract).apply({apply:"Specimen.register",target:{ids:[id(n)]}},{key});
  assert.equal(f.sql("SELECT count(*) FROM ${S}.certificate"),"0");
  assert.equal(f.sql("SELECT is_called FROM ${S}.certificate_id_seq"),"f");
  second=await f.addInstance();
  const same=await Promise.all([register(1,"fresh-first"),register(1,"fresh-first",second.base)]);
  assert.equal(same.every(x=>x.ok),true,JSON.stringify(same));
  assert.equal(same.filter(x=>x.replayed===true).length,1);
  const firstState=physical(f.sql);
  assert.deepEqual(firstState.certificates,[[1,1]]);
  assert.deepEqual(linked(firstState,1),[true,1]);
  assert.equal(firstState.sequence,1);
  assert.equal((await register(2,"fresh-second")).ok,true);
  const final=physical(f.sql);
  assert.deepEqual(final.certificates,[[1,1],[2,2]]);
  assert.deepEqual(linked(final,2),[true,2]);
  assert.equal(final.sequence,2);
  console.log(JSON.stringify({wire,fresh:true,allocations:[1,2],sameRequestReplays:1}));
 } finally { if(second)await second.stop();await f.stop(); }
});
