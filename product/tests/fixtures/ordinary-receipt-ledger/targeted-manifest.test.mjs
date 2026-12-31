import assert from "node:assert/strict";
import {test} from "node:test";
import {approveTargetedImport,planTargetedImport,targetedFixtureSql} from "./targeted-manifest.mjs";
const a="06e74f75-b7bc-4f51-8b8a-e3eb8036ed65",b="e940ba1b-dd0f-46ee-a2bd-20c6c76e0ea5",d="4089a3f1-683a-44c8-b23b-d18414ea3483";
const row=(reading,ordinal)=>({reading,ordinal});
const link=(reading,ordinal,legacy=true)=>({reading,ordinal,legacy,admitted:legacy,visible:true,retired:false});
const example=()=>({manifest:{revision:"archive-certificates-v1",sourceLabel:"Laboratory 'north' Ω",sourceHighWater:"120",receipts:[row(a,"41"),row(b,"62")]},snapshot:{
 target:{database:"aip_test_archive",schema:"aip_sem_0123456789abcdef01234567",definitionDigest:"a".repeat(64),structureDigest:"b".repeat(64)},
 revision:"archive-certificates-v1",sourceLabel:"Laboratory 'north' Ω",expectedReadings:[a,b],existingReceipts:[row(a,"41")],allocatedHighWater:"0",
 links:[link(a,null),link(b,null),link(d,null,false)],allocator:{increment:"1",cache:"1",cycle:false,max:"9223372036854775807"}
}});
test("targeted approval binds installation and reverse links without authorizing activation",()=>{
 const {manifest,snapshot}=example(),before=structuredClone({manifest,snapshot}),plan=planTargetedImport(manifest,snapshot);
 assert.equal(plan.activationAuthorized,false);assert.deepEqual(plan.target,snapshot.target);
 assert.deepEqual(plan.updates,[row(a,"41"),row(b,"62")]);
 assert.deepEqual(plan.core.insert,[row(b,"62")]);
 assert.deepEqual({manifest,snapshot},before);
 assert.equal(plan.sourceLabel,manifest.sourceLabel);
 assert.equal(targetedFixtureSql(plan).includes(manifest.sourceLabel),false,"source provenance is approval metadata, not SQL text");
 assert.match(targetedFixtureSql(plan),/ALTER SEQUENCE \$\{S\}\.certificate_id_seq RESTART WITH 121/u);
 snapshot.links.reverse();
 assert.equal(planTargetedImport(manifest,snapshot).digest,plan.digest);
 manifest.receipts.reverse();snapshot.expectedReadings.reverse();
 assert.equal(planTargetedImport(manifest,snapshot).digest,plan.digest);
 for(const change of [s=>s.target.schema="aip_sem_123456789abcdef012345678",s=>s.target.database="aip_test_other",s=>s.target.definitionDigest="0".repeat(64),s=>s.target.structureDigest="0".repeat(64),s=>s.links.find(x=>x.reading===a).ordinal="41"]){
  const {manifest,snapshot}=example();change(snapshot);
  assert.throws(()=>approveTargetedImport(manifest,snapshot,plan.digest),/PLAN_CHANGED/u);
 }
 const changed=example();changed.manifest.sourceLabel="Other laboratory";changed.snapshot.sourceLabel="Other laboratory";
 assert.throws(()=>approveTargetedImport(changed.manifest,changed.snapshot,plan.digest),/PLAN_CHANGED/u);
 const altered={...plan,activationAuthorized:true};
 assert.throws(()=>targetedFixtureSql(altered),/PLAN_CHANGED/u);
});
test("contradictory or incomplete physical reverse links are refused",()=>{
 for(const [change,code] of [
  [s=>s.links.find(x=>x.reading===a).ordinal="62","CONFLICTING_LINK"],
  [s=>s.links=s.links.filter(r=>r.reading!==b),"INCOMPLETE_SOURCE_INVENTORY"],
  [s=>s.links.push(link(a,null)),"DUPLICATE_LINK"],
  [s=>s.target.database="prod","BAD_TEST_TARGET"],
 ]){const {manifest,snapshot}=example();change(snapshot);assert.throws(()=>planTargetedImport(manifest,snapshot),new RegExp(code,"u"))}
});

test("approved SQL fences, validates target and allocator, then performs every effect in order",()=>{
 const {manifest,snapshot}=example(),preview=planTargetedImport(manifest,snapshot);
 assert.throws(()=>approveTargetedImport(manifest,snapshot,"0".repeat(64)),/PLAN_CHANGED/u);
 const sql=targetedFixtureSql(approveTargetedImport(manifest,snapshot,preview.digest));
 const ordered=["BEGIN;","SET LOCAL lock_timeout","pg_advisory_xact_lock","LOCK TABLE","IMPORT_TARGET_CHANGED","IMPORT_SNAPSHOT_CHANGED","IMPORT_ALLOCATOR_UNSUPPORTED","INSERT INTO","UPDATE ","RESTART WITH 121","COMMIT;"];
 const positions=ordered.map(x=>sql.indexOf(x));
 assert.ok(positions.every((position,i)=>position>=0&&(i===0||position>positions[i-1])),JSON.stringify(positions));
 assert.equal(sql.endsWith("COMMIT;"),true);
 assert.ok(sql.includes("END $$;"),"complete PL/pgSQL dollar quoting");
 for(const field of ["seqincrement=1","seqcache=1","NOT seqcycle","seqmax=9223372036854775807"])assert.equal(sql.includes(field),true,field);
 assert.equal(sql.includes("setval("),false);
 assert.equal(sql.includes("measured_at"),false);
 assert.equal(sql.includes(manifest.sourceLabel),false);
});
test("noncanonical test destinations and unsupported allocator metadata cannot be approved",()=>{
 for(const [change,code] of [
  [s=>s.target.schema="not a test schema","BAD_TEST_TARGET"],
  [s=>delete s.target.structureDigest,"BAD_TEST_TARGET"],
  [s=>s.target.definitionDigest="not-a-digest","BAD_TEST_TARGET"],
  [s=>s.allocator.cache="2","IMPORT_ALLOCATOR_UNSUPPORTED"],
  [s=>s.allocator.increment="2","IMPORT_ALLOCATOR_UNSUPPORTED"],
  [s=>s.allocator.cycle=true,"IMPORT_ALLOCATOR_UNSUPPORTED"],
  [s=>s.allocator.max="1000","IMPORT_ALLOCATOR_UNSUPPORTED"],
 ]){const {manifest,snapshot}=example();change(snapshot);assert.throws(()=>planTargetedImport(manifest,snapshot),new RegExp(code,"u"))}
 const {manifest,snapshot}=example();manifest.receipts=[];
 assert.throws(()=>planTargetedImport(manifest,snapshot),/INCOMPLETE_SOURCE_INVENTORY/u);
});
