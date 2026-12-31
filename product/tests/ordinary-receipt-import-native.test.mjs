// Independent approved history reconciliation for the field-laboratory fixture.
// The planner and SQL adapter are test-owned, not an AIP importer API.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
import {approveReceiptImport,fixtureImportSql,planReceiptImport} from "./fixtures/ordinary-receipt-ledger/manifest.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-receipt-ledger/v2.aip"),"utf8");
const samples=[
 "b78c9ab4-33ce-47db-b9d2-416229c4852a","8f9357a0-04c5-4775-aab5-07c77f51fe8b",
 "289207b4-0955-46f3-83df-810e93670298","de12fd36-fb6a-4dc8-b32a-cab12d749f50"
];
const tray="de8135bd-f152-474a-b19a-e838ce2509b9";
const seed=[
 "INSERT INTO ${S}.technician(id,name) VALUES(7,'Core assay specialist')",
 "INSERT INTO ${S}.tray(id,title) VALUES('"+tray+"','Mineral archive')",
 "INSERT INTO ${S}.reading(id,tray_id,technician_id,label,observed_at,value) VALUES"+
 samples.map((id,i)=>"('"+id+"','"+tray+"',7,'assay "+(i+1)+"','2025-04-0"+[3,4,1,2][i]+"T10:00:00Z',"+(5+i)+".50)").join(","),
 "INSERT INTO ${S}.receipt(id,reading_id,registered_at) VALUES (47,'"+samples[0]+"','2026-05-01T10:00:00Z')"
].join(";")+";";
const row=(reading,ordinal)=>({reading,ordinal});
const manifest={revision:"assay-archive-v2",sourceHighWater:"980",receipts:[row(samples[0],"47"),row(samples[1],"213"),row(samples[2],"879")]};
const snapshot=sql=>({revision:manifest.revision,expectedReadings:samples.slice(0,3),
 existingReceipts:JSON.parse(sql("SELECT coalesce(json_agg(json_build_object('reading',reading_id::text,'ordinal',id::text) ORDER BY id),'[]'::json) FROM ${S}.receipt")),
 allocatedHighWater:sql("SELECT CASE WHEN is_called THEN last_value ELSE last_value-1 END FROM ${S}.receipt_id_seq")});
const readings=sql=>sql("SELECT json_agg(to_jsonb(t) ORDER BY id) FROM ${S}.reading t");
after(cleanupTemp);
for(const wire of ["decimal","safe"]) test(`independent approved receipt history reconciliation (${wire})`,{timeout:120_000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{operator:7},sdkImport:join(root,"product/sdk/index.ts")});
 try{
  const original=readings(f.sql);
  const initial=snapshot(f.sql);
  assert.deepEqual(initial.existingReceipts,[row(samples[0],"47")]);
  assert.equal(initial.allocatedHighWater,"0");
  const first=planReceiptImport(manifest,initial);
  assert.deepEqual(first.insert,[row(samples[1],"213"),row(samples[2],"879")]);
  assert.equal(first.highWater,"980","source sequence may exceed max existing row");
  assert.throws(()=>approveReceiptImport(manifest,initial,"0".repeat(64)),/PLAN_CHANGED/u);
  assert.deepEqual(snapshot(f.sql),initial);
  const reviewed=approveReceiptImport(manifest,initial,first.digest);
  // Simulate an interrupted operator import, where one legitimate mapping
  // is now present. Approval cannot silently apply its stale SQL snapshot.
  f.sql("INSERT INTO ${S}.receipt(id,reading_id,registered_at) VALUES (213,'"+samples[1]+"','2026-05-02T10:00:00Z')");
  const partial=snapshot(f.sql);
  assert.throws(()=>approveReceiptImport(manifest,partial,first.digest),/PLAN_CHANGED/u);
  assert.throws(()=>f.sql(fixtureImportSql(reviewed)),/IMPORT_SNAPSHOT_CHANGED/u);
  assert.deepEqual(snapshot(f.sql),partial,"failed stale transaction preserves rows and sequence");
  assert.deepEqual(readings(f.sql),original);
  const adjusted=planReceiptImport(manifest,partial);
  assert.deepEqual(adjusted.insert,[row(samples[2],"879")]);
  f.sql(fixtureImportSql(approveReceiptImport(manifest,partial,adjusted.digest)));
  const complete=snapshot(f.sql);
  assert.deepEqual(complete.existingReceipts,manifest.receipts);
  assert.equal(complete.allocatedHighWater,"980");
  const exact=planReceiptImport(manifest,complete);
  assert.deepEqual(exact.insert,[]);
  f.sql(fixtureImportSql(approveReceiptImport(manifest,complete,exact.digest)));
  assert.deepEqual(snapshot(f.sql),complete,"exact reviewed replay is a no-op");
  const {contract}=await import(join(f.dir,"binding.ts"));
  const client=()=>connect(f.base,f.tokens.operator,contract);
  const create=()=>client().bundle({atomic:[{create:"Receipt",values:{reading:samples[3],registeredAt:"2026-06-04T11:00:00Z"}}]},{key:"after-reviewed-import"});
  assert.equal((await create()).ok,true);
  const current=snapshot(f.sql);
  assert.deepEqual(current.existingReceipts,[...manifest.receipts,row(samples[3],"981")]);
  assert.equal(current.allocatedHighWater,"981");
  await f.restart();
  const replay=await create();
  assert.equal(replay.ok,true);assert.equal(replay.replayed,true);
  assert.deepEqual(snapshot(f.sql),current);
  assert.deepEqual(readings(f.sql),original);
  console.log(JSON.stringify({wire,partial:partial.existingReceipts.length,imported:complete.existingReceipts.length,sourceHighWater:complete.allocatedHighWater,native:current.allocatedHighWater,replayed:replay.replayed,approval:first.digest,adjusted:adjusted.digest}));
 }finally{await f.stop();}
});
