import assert from "node:assert/strict";
import {test} from "node:test";
import {approveReceiptImport,planReceiptImport} from "./manifest.mjs";
const a="06e74f75-b7bc-4f51-8b8a-e3eb8036ed65", b="e940ba1b-dd0f-46ee-a2bd-20c6c76e0ea5", c="74b73535-d8bf-4a93-a35b-0517daef777d", d="4089a3f1-683a-44c8-b23b-d18414ea3483";
const row=(reading,ordinal)=>({reading,ordinal});
const sample=()=>({manifest:{revision:"lab-archive-200",sourceHighWater:"980",receipts:[row(a,"23"),row(b,"91"),row(c,"610")]},snapshot:{revision:"lab-archive-200",expectedReadings:[a,b,c],existingReceipts:[row(a,"23")],allocatedHighWater:"0"}});
test("exact and partial receipt history, deterministic plan and no input mutation",()=>{
 const {manifest,snapshot}=sample(), before=structuredClone({manifest,snapshot}), plan=planReceiptImport(manifest,snapshot);
 assert.deepEqual(plan.insert,[row(b,"91"),row(c,"610")]);assert.equal(plan.highWater,"980");
 assert.deepEqual({manifest,snapshot},before);
 manifest.receipts.reverse();snapshot.expectedReadings.reverse();
 assert.equal(planReceiptImport(manifest,snapshot).digest,plan.digest);
 snapshot.existingReceipts=structuredClone(manifest.receipts);snapshot.allocatedHighWater="980";
 const replay=planReceiptImport(manifest,snapshot);
 assert.deepEqual(replay.insert,[]);assert.equal(replay.highWater,"980");
 snapshot.existingReceipts.push(row(d,"1500"));snapshot.allocatedHighWater="1800";
 assert.equal(planReceiptImport(manifest,snapshot).highWater,"1800");
});
test("receipt inventory rejects duplicates, omissions, excess and source drift",()=>{
 for(const [change,code] of [
  [m=>m.receipts[1].reading=a,"DUPLICATE_READING"],
  [m=>m.receipts[1].ordinal="23","DUPLICATE_ORDINAL"],
  [m=>m.receipts.pop(),"INCOMPLETE_SOURCE_INVENTORY"],
  [m=>m.receipts[2].reading=d,"INCOMPLETE_SOURCE_INVENTORY"],
  [m=>m.revision="lab-archive-201","SOURCE_REVISION_MISMATCH"],
  [m=>m.sourceHighWater="90","SOURCE_HIGH_WATER_TOO_LOW"],
  [m=>m.receipts[0].ordinal="023","BAD_ORDINAL"],
  [m=>m.receipts[0].ordinal="9223372036854775807","BAD_ORDINAL"],
  [m=>m.receipts[0].ordinal=23,"BAD_ORDINAL"],
  [m=>m.receipts[0].reading=a.toUpperCase(),"BAD_READING"],
  [m=>m.unexpected=true,"BAD_SHAPE"],
 ]){const {manifest,snapshot}=sample();change(manifest);assert.throws(()=>planReceiptImport(manifest,snapshot),new RegExp(code,"u"))}
 for(const [change,code] of [
  [s=>s.existingReceipts=[row(a,"90")],"CONFLICTING_READING"],
  [s=>s.existingReceipts=[row(d,"23")],"CONFLICTING_ORDINAL"],
  [s=>s.expectedReadings.push(a),"DUPLICATE_INVENTORY"],
  [s=>s.existingReceipts.push(row(a,"99")),"DUPLICATE_READING"],
 ]){const {manifest,snapshot}=sample();change(snapshot);assert.throws(()=>planReceiptImport(manifest,snapshot),new RegExp(code,"u"))}
});
test("approval binds current inventory, sequence, mappings and reviewed source",()=>{
 const {manifest,snapshot}=sample(), plan=planReceiptImport(manifest,snapshot);
 assert.deepEqual(approveReceiptImport(manifest,snapshot,plan.digest),plan);
 assert.throws(()=>approveReceiptImport(manifest,snapshot,"0".repeat(64)),/PLAN_CHANGED/u);
 for(const change of [s=>s.allocatedHighWater="1000",s=>s.existingReceipts.push(row(b,"91"))]){
  const {manifest,snapshot}=sample();change(snapshot);
  assert.throws(()=>approveReceiptImport(manifest,snapshot,plan.digest),/PLAN_CHANGED/u);
 }
 manifest.sourceHighWater="981";assert.throws(()=>approveReceiptImport(manifest,snapshot,plan.digest),/PLAN_CHANGED/u);
});
