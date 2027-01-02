// Native registration order and custody fence, independently authored variant.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {readFileSync} from "node:fs";
import {cleanupTemp,startFixture} from "../test-support/service-fixture.mjs";
import {sdkEntry,tsClient} from "./final-support.mjs";
const definition=readFileSync(new URL("./fixtures/ordinary-uuid-depot-import/intake.aip",import.meta.url),"utf8");
const first="f653d6ae-c4f1-49c1-abf7-00bfc19dd8b4",next="04e35745-ecd7-4ef8-a587-a26f309295ba",denied="73bb0f43-6cc1-4a55-baf2-900e8fa7e30b",archive="c5c3f1a6-605e-43b1-83cf-6dfa76b7ac85";
const seed="INSERT INTO ${S}.custodian(id) VALUES(1),(2); INSERT INTO ${S}.intake_depot(id,label) VALUES(1,'Textile intake'),(2,'Quiet annex');";
const accession=(id,label,observed,admitted=false)=>"INSERT INTO ${S}.accession(id,depot_id,custodian_id,label,observed,visible,retired,admitted) VALUES('"+id+"',1,1,'"+label+"','"+observed+"',true,false,"+admitted+");";
const firstRow=admitted=>accession(first,"Opening roll","2026-03-06T12:00:00Z",admitted);
const nextRow=()=>accession(next,"Linen bag","2026-03-01T08:00:00Z");
const sequence=sql=>sql("SELECT last_value||'|'||is_called FROM ${S}.intake_receipt_id_seq");
const links=sql=>JSON.parse(sql("SELECT coalesce(json_agg(json_build_array(r.id::text,r.accession_id::text,a.receipt_id::text) ORDER BY r.id),'[]') FROM ${S}.intake_receipt r JOIN ${S}.accession a ON a.id=r.accession_id"));
const state=sql=>JSON.parse(sql("SELECT jsonb_build_object('accessions',(SELECT jsonb_agg(to_jsonb(a) ORDER BY id) FROM ${S}.accession a),'receipts',(SELECT jsonb_agg(to_jsonb(r) ORDER BY id) FROM ${S}.intake_receipt r),'depots',(SELECT jsonb_agg(to_jsonb(d) ORDER BY id) FROM ${S}.intake_depot d),'sequence',(SELECT json_build_array(last_value,is_called) FROM ${S}.intake_receipt_id_seq))"));
const request=id=>({atomic:[{apply:"Accession.certify",target:{ids:[id]}}]});
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("native accession custody and incomplete registration fence "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed:seed+firstRow(false)+nextRow()+accession(denied,"Folded panel","2026-03-02T12:00:00Z"),wire,actors:{owner:1,other:2},sdkImport:sdkEntry});
 try{
  const owner=await tsClient(f,"owner"),other=await tsClient(f,"other");
  const initial=state(f.sql);
  assert.deepEqual(links(f.sql),[]);assert.equal(sequence(f.sql),"1|false");
  const action=await owner.bundle(request(first),{key:"certify-first"});
  assert.equal(action.ok,true,JSON.stringify(action));
  assert.deepEqual(links(f.sql),[["1",first,"1"]]);
  const applied=state(f.sql);assert.equal(applied.depots[0].current_id,first);assert.deepEqual(applied.depots[1],initial.depots[1]);assert.equal(sequence(f.sql),"1|true");
  const replay=await owner.bundle(request(first),{key:"certify-first"});
  assert.equal(replay.ok,true);assert.equal(replay.replayed,true);assert.deepEqual(state(f.sql),applied);
  const refusal=await other.bundle(request(denied),{key:"certify-other"});
  assert.equal(refusal.ok,false,JSON.stringify(refusal));assert.equal(refusal.code,"WIRE.FORBIDDEN");assert.deepEqual(state(f.sql),applied,"wrong custodian cannot allocate or advance the pointer");
  f.sql(accession(archive,"Unmapped restored wrapping","2024-01-01T10:00:00Z",true));
  const incomplete=state(f.sql);
  const blocked=await owner.bundle(request(next),{key:"certify-incomplete"});
  assert.equal(blocked.ok,false,JSON.stringify(blocked));assert.equal(blocked.code,"WIRE.FORBIDDEN");assert.deepEqual(state(f.sql),incomplete,"unmapped admitted archive accession fences allocation");
  assert.equal(f.sql("SELECT admitted||'|'||(receipt_id IS NULL) FROM ${S}.accession WHERE id='"+next+"'"),"false|true");
  assert.equal(f.sql("SELECT label FROM ${S}.accession WHERE id='"+archive+"'"),"Unmapped restored wrapping");
  assert.deepEqual(links(f.sql),[["1",first,"1"]]);assert.equal(sequence(f.sql),"1|true");
  assert.equal(incomplete.depots[0].current_id,first);
  const read=(await owner.read({read:"IntakeDepot",select:["id","current"]})).rows;
  const id=n=>wire==="safe"?n:String(n);
  assert.deepEqual([...read].sort((a,b)=>Number(a.id)-Number(b.id)),[{id:id(1),current:first},{id:id(2),current:null}]);
  console.log(JSON.stringify({wire,first,receipt:1,replay:replay.replayed,ownership:refusal.code,unmapped:blocked.code,sequence:sequence(f.sql),pointer:incomplete.depots[0].current_id}));
 }finally{await f.stop()}
});
for(const wire of ["decimal","safe"])test("fresh intake initialization shares native receipt allocator "+wire,{timeout:120000},async()=>{
 // Ordinary owned fixture seed installs an opening accession with a generated
 // physical receipt; this is not evidence for a historical application's installer.
 const opening=seed+firstRow(true)+nextRow()+
  "INSERT INTO ${S}.intake_receipt(accession_id) VALUES ('"+first+"');"+
  "UPDATE ${S}.accession a SET receipt_id=r.id FROM ${S}.intake_receipt r WHERE a.id=r.accession_id;"+
  "UPDATE ${S}.intake_depot SET current_id='"+first+"' WHERE id=1;";
 const f=await startFixture({definition,seed:opening,wire,actors:{owner:1},sdkImport:sdkEntry});
 try{
  assert.deepEqual(links(f.sql),[["1",first,"1"]]);assert.equal(sequence(f.sql),"1|true");
  assert.equal(f.sql("SELECT count(*) FROM ${S}.accession WHERE admitted AND receipt_id IS NULL"),"0");
  assert.equal(state(f.sql).depots[0].current_id,first);
  const owner=await tsClient(f,"owner");
  const action=await owner.bundle(request(next),{key:"certify-next"});
  assert.equal(action.ok,true,JSON.stringify(action));
  assert.deepEqual(links(f.sql),[["1",first,"1"],["2",next,"2"]]);
  assert.equal(sequence(f.sql),"2|true");assert.ok(BigInt(links(f.sql)[1][0])>BigInt(links(f.sql)[0][0]));
  assert.equal(f.sql("SELECT count(*) FROM ${S}.accession WHERE admitted AND receipt_id IS NULL"),"0");
  assert.equal(state(f.sql).depots[0].current_id,next);
  const complete=state(f.sql);
  const replay=await owner.bundle(request(next),{key:"certify-next"});
  assert.equal(replay.ok,true);assert.equal(replay.replayed,true);assert.deepEqual(state(f.sql),complete);
  const id=n=>wire==="safe"?n:String(n);
  const rows=(await owner.read({read:"IntakeReceipt",select:["id","accession"],sort:[{field:"id",dir:"asc"}]})).rows;
  assert.deepEqual(rows,[{id:id(1),accession:first},{id:id(2),accession:next}]);
  const depots=(await owner.read({read:"IntakeDepot",select:["id","current"]})).rows;
  assert.deepEqual([...depots].sort((a,b)=>Number(a.id)-Number(b.id)),[{id:id(1),current:next},{id:id(2),current:null}]);
  console.log(JSON.stringify({wire,opened:first,continuing:next,sequence:sequence(f.sql),replayed:true}));
 }finally{await f.stop()}
});
