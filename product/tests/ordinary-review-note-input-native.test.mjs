// Private candidate full-service acceptance. Must be run with an actual
// coherent new product CLI; core-only or mock evidence does not count here.
import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-review-note-input/app.aip"),"utf8");
const seed="INSERT INTO ${S}.curator(id) VALUES(1),(2); INSERT INTO ${S}.exhibit(id,owner_id,reviewed) VALUES(10,1,false),(11,1,false),(20,2,false);";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary direct bounded review-note Text input "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{alice:1,bob:2},sdkImport:sdkEntry});
 try{
  assert.equal(f.fingerprint,f.serviceFingerprint);
  const id=n=>wire==="safe"?n:String(n),req=(n,reason)=>({apply:"Exhibit.review",target:{ids:[id(n)]},input:{reason}});
  const infra="aip_infra_"+createHash("sha256").update(f.schema).digest("hex").slice(0,52);
  const state=()=>JSON.parse(f.sql("SELECT json_build_array((SELECT json_agg(json_build_array(id,reviewed) ORDER BY id) FROM ${S}.exhibit),(SELECT COALESCE(json_agg(json_build_array(exhibit_id,curator_id,reason) ORDER BY exhibit_id),'[]'::json) FROM ${S}.review_note),(SELECT count(*) FROM "+infra+".aip_audit))"));
  const initial=[[[10,false],[11,false],[20,false]],[],0];
  assert.deepEqual(state(),initial);
  const a=await tsClient(f,"alice");
  for(const [n,reason,code] of [[10,"😀".repeat(41),"WIRE.BAD_VALUE"],[10,"x".repeat(81),"WIRE.BAD_VALUE"],[10,"","WIRE.BAD_VALUE"],[10,"x\0y","WIRE.BAD_VALUE"],[10,null,"WIRE.BAD_VALUE"],[10,7,"WIRE.BAD_VALUE"],[20,"known","WIRE.MISSING_TARGET"]]){
   const r=(await f.post("/apply",{request:req(n,reason),key:"bad-"+n+"-"+String(reason).length},{token:"alice"})).body;
   assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,code);assert.deepEqual(state(),initial);
  }
  const denied=(await f.post("/apply",{request:{atomic:[{create:"ReviewNote",values:{exhibit:id(10),curator:id(1),reason:"direct"}}]},key:"no-public-child-create"},{token:"alice"})).body;
  assert.equal(denied.ok,false);assert.equal(denied.code,"WIRE.NOT_EXPOSED");assert.deepEqual(state(),initial);
  const failed=await a.bundle({atomic:[req(10,"first"),req(11,"😀".repeat(41))]},{key:"rollback-bundle"});
  assert.equal(failed.ok,false);assert.equal(failed.code,"WIRE.BAD_VALUE");assert.deepEqual(state(),initial);
  const aliceReason="😀".repeat(40),bobReason="기록 확인 — inspected";
  const first=await a.apply(req(10,aliceReason),{key:"alice-review"});
  assert.equal(first.ok,true);assert.deepEqual(first.changed,[id(10)]);assert.deepEqual([...first.tags].sort(),["Exhibit","ReviewNote"]);
  const py=pythonRun(f,`
n=20 if binding.ID_WIRE=="safe-number-v13" else "20"
r=binding.apply_exhibit_review(client,{"ids":[n]},input={"reason":os.environ["REASON"]},key="bob-review")
rows=binding.read_review_note(client,{"read":"ReviewNote","select":["id","exhibit","reason"]})
assert not hasattr(binding,"create_review_note")
print(json.dumps({"result":r,"rows":rows}))
`,{token:"bob",env:{REASON:bobReason}});
  assert.equal(py.result.ok,true);assert.deepEqual(py.result.changed,[id(20)]);assert.equal(py.rows.length,1);assert.equal(py.rows[0].reason,bobReason);assert.equal(py.rows[0].exhibit,id(20));
  const final=[[[10,true],[11,false],[20,true]],[[10,1,aliceReason],[20,2,bobReason]],2];assert.deepEqual(state(),final);
  await f.restart();
  const replay=await (await tsClient(f,"bob")).apply(req(20,bobReason),{key:"bob-review"});
  assert.equal(replay.ok,true);assert.equal(replay.replayed,true);assert.deepEqual(replay.changed,[id(20)]);
  const pyReplay=pythonRun(f,`
n=10 if binding.ID_WIRE=="safe-number-v13" else "10"
r=binding.apply_exhibit_review(client,{"ids":[n]},input={"reason":os.environ["REASON"]},key="alice-review")
rows=binding.read_review_note(client,{"read":"ReviewNote","select":["id","exhibit","reason"]})
print(json.dumps({"result":r,"rows":rows}))
`,{token:"alice",env:{REASON:aliceReason}});
  assert.equal(pyReplay.result.ok,true);assert.equal(pyReplay.result.replayed,true);assert.deepEqual(pyReplay.result.changed,[id(10)]);
  assert.equal(pyReplay.rows.length,1);assert.equal(pyReplay.rows[0].reason,aliceReason);assert.equal(pyReplay.rows[0].exhibit,id(10));assert.deepEqual(state(),final);
  console.log(JSON.stringify({wire,parentReceipts:[first.changed,py.result.changed],replay:[replay.replayed,pyReplay.result.replayed],audit:2}));
 }finally{await f.stop();}
});
