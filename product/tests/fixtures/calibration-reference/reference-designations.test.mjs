import assert from "node:assert/strict";
import {test} from "node:test";
import {planReferenceDesignations,approveReferenceDesignations,designationFixtureSql} from "./reference-designations.mjs";
const uuid=n=>`7c490d37-2c97-4e26-92d8-${String(n).padStart(12,"0")}`;
const [s1,s2,nativeSeries,a,b,c,nativeA,nativeB]=[41,25,88,75,12,29,42,10].map(uuid);
const make=()=>({
 source:{edition:"calibration-ledger-19",sampleHighWater:"180",census:{series:2,specimens:3},series:[{number:"600"},{number:"27"}],samples:[{number:"11",series:"600",retained:true,calibrated:true},{number:"174",series:"600",retained:false,calibrated:false},{number:"17",series:"27",retained:true,calibrated:true}]},
 identity:{edition:"calibration-ledger-19",series:[{number:"600",entity:s1},{number:"27",entity:s2}],samples:[{number:"11",entity:a},{number:"174",entity:b},{number:"17",entity:c}]},
 designations:{edition:"calibration-ledger-19",references:[{series:"600",specimen:"174"},{series:"27",specimen:"17"}]},
 current:{series:[{entity:s2},{entity:s1}],samples:[{entity:a,series:s1,retained:true,calibrated:true},{entity:c,series:s2,retained:true,calibrated:true},{entity:b,series:s1,retained:false,calibrated:false}],receipts:[{entity:a,sequence:"11"},{entity:c,sequence:"17"}],references:[],allocator:{last:"181",consumed:false}},
 target:{installation:"archive-lab-west",database:"aip_test_calibration_reference",schema:"aip_sem_0123456789abcdef01234567",definition:"a".repeat(64),structure:"b".repeat(64)}
});
const plan=x=>planReferenceDesignations(x.source,x.identity,x.designations,x.current,x.target);
const approval=(x,d)=>approveReferenceDesignations(x.source,x.identity,x.designations,x.current,x.target,d);
const error=(change,code)=>{const x=make();change(x);assert.throws(()=>plan(x),new RegExp(code,"u"))};
test("explicit reference independent of sequence or retention; collection id space independent",()=>{
 const x=make(),before=structuredClone(x),p=plan(x);
 assert.deepEqual(p.missing,[{series:s2,specimen:c},{series:s1,specimen:b}]);
 assert.equal(p.activationAuthorized,false);assert.equal(p.sourceProvenanceVerified,false);assert.deepEqual(x,before);
 assert.equal(p.sampleHighWater,"180");assert.equal(p.allocatorNext,"181");
 // The designated sample is specifically the archived reference, not the first receipt.
 assert.equal(x.source.samples.find(s=>s.number==="174").retained,false);
 assert(!p.receipts.some(r=>r.entity===b));
 x.current.references=p.missing;
 assert.deepEqual(plan(x).missing,[]);
 assert.equal(plan(x).allocatorNext,"181");
});
test("independent inventories, translation and reference coverage must agree",()=>{
 for(const [change,code] of [
  [x=>x.source.samples[1].number="181","SOURCE_MEMBERSHIP"],
  [x=>x.source.census.specimens=2,"SOURCE_CENSUS_MISMATCH"],
  [x=>x.source.census.series="2","SOURCE_CENSUS_INVALID"],
  [x=>{x.source.samples.pop();x.identity.samples.pop();x.designations.references.pop()},"SOURCE_CENSUS_MISMATCH"],
  [x=>x.source.samples[1].retained="false","SOURCE_MEMBERSHIP"],
  [x=>x.source.samples[1].series="601","SOURCE_MEMBERSHIP"],
  [x=>x.source.samples.push({...x.source.samples[1]}),"DUPLICATE_SAMPLE"],
  [x=>x.source.series.push({...x.source.series[0]}),"DUPLICATE_SERIES"],
  [x=>x.identity.samples.pop(),"INCOMPLETE_SAMPLE_TRANSLATION"],
  [x=>x.identity.series.pop(),"INCOMPLETE_SERIES_TRANSLATION"],
  [x=>x.identity.samples[1].entity=a,"DUPLICATE_PHYSICAL_SAMPLE"],
  [x=>x.identity.series[1].entity=s1,"DUPLICATE_PHYSICAL_SERIES"],
  [x=>x.identity.samples[1].entity=c.toUpperCase().replace(/C/u,"C"),"BAD_PHYSICAL_UUID"],
  [x=>x.current.samples.pop(),"TRANSLATED_MEMBERSHIP"],
  [x=>x.current.series.pop(),"ORPHAN_SAMPLE"],
  [x=>x.current.samples[0].series=s2,"TRANSLATED_MEMBERSHIP"],
  [x=>x.current.samples[0].retained=false,"TRANSLATED_MEMBERSHIP"],
  [x=>x.current.samples[0].calibrated=false,"TRANSLATED_MEMBERSHIP"],
  [x=>x.source.samples[1].calibrated=1,"SOURCE_MEMBERSHIP"],
  [x=>x.current.references.push({series:s1,specimen:c}),"REFERENCE_MEMBERSHIP"],
  [x=>x.current.references.push({series:s1,specimen:b},{series:s1,specimen:b}),"DUPLICATE_REFERENCE"],
  [x=>x.current.receipts[0].sequence="12","TRANSLATED_SEQUENCE"],
  [x=>x.designations.references.pop(),"INCOMPLETE_DESIGNATION"],
  [x=>x.designations.references[0].specimen="17","SOURCE_DESIGNATION_MEMBERSHIP"],
  [x=>x.designations.references[0].specimen=null,"BAD_SOURCE_ID"],
  [x=>x.designations.references.push({...x.designations.references[0]}),"DUPLICATE_DESIGNATION"],
  [x=>x.current.references.push({series:s1,specimen:a}),"DESIGNATION_CONFLICT"],
  [x=>x.designations.edition="other-source","EDITION_MISMATCH"]
 ])error(change,code);
});
test("native specimens require distinct high-water allocation evidence and native series existing designation",()=>{
 const x=make();
 x.current.samples.push({entity:nativeA,series:s1,retained:true,calibrated:true});
 assert.throws(()=>plan(x),/NATIVE_ALLOCATION_PROOF_REQUIRED/u);
 x.current.receipts.push({entity:nativeA,sequence:"179"});
 assert.throws(()=>plan(x),/NATIVE_ALLOCATION_PROOF_REQUIRED/u);
 x.current.receipts[2].sequence="181";
 assert.throws(()=>plan(x),/ALLOCATOR_NOT_AHEAD/u);
 x.current.allocator={last:"181",consumed:true};
 assert.equal(plan(x).missing.length,2);
 x.current.series.push({entity:nativeSeries});x.current.samples.push({entity:nativeB,series:nativeSeries,retained:true,calibrated:true});
 x.current.receipts.push({entity:nativeB,sequence:"182"});
 x.current.allocator={last:"182",consumed:true};
 assert.throws(()=>plan(x),/NATIVE_REFERENCE_REQUIRED/u);
 x.current.references.push({series:nativeSeries,specimen:nativeB});
 const p=plan(x);assert.equal(p.missing.length,2);assert(p.physicalReferences.some(r=>r.series===nativeSeries));
 x.current.references.push(...p.missing);assert.deepEqual(plan(x).missing,[]);
});
test("canonical approval binds every independent input and exact physical allocation",()=>{
 const x=make(),p=plan(x);
 assert.deepEqual(approval(x,p.digest),p);
 assert.throws(()=>approval(x,"0".repeat(64)),/PLAN_CHANGED/u);
 for(const v of [x.source,x.identity,x.designations,x.current])for(const rows of Object.values(v))if(Array.isArray(rows))rows.reverse();
 assert.equal(plan(x).digest,p.digest);
 for(const change of [
  v=>v.target.definition="c".repeat(64),
  v=>v.target.structure="d".repeat(64),
  v=>v.target.schema="aip_sem_000000000000000000000000",
  v=>v.target.database="aip_test_other_calibration",
  v=>v.target.installation="archive-lab-east",
  v=>{v.source.samples.find(s=>s.number==="174").calibrated=true;v.current.samples.find(s=>s.entity===b).calibrated=true},
  v=>{v.source.samples.find(s=>s.number==="174").retained=true;v.current.samples.find(s=>s.entity===b).retained=true},
  v=>v.current.allocator.last="190",
  v=>v.current.allocator={last:"180",consumed:true},
  v=>v.current.references.push({series:s1,specimen:b}),
  v=>{v.current.samples.push({entity:nativeA,series:s1,retained:true,calibrated:true});v.current.receipts.push({entity:nativeA,sequence:"191"});v.current.allocator={last:"191",consumed:true}}
 ]){const y=make();change(y);assert.throws(()=>approval(y,p.digest),/PLAN_CHANGED/u)}
});
test("strict 64-bit allocator and source spaces do not coerce noncanonical values",()=>{
 for(const v of [181,"0181",true,null,"9223372036854775808","0"])error(x=>x.current.allocator.last=v,"BAD_SOURCE_ID");
 for(const v of ["false",0,null])error(x=>x.current.allocator.consumed=v,"ALLOCATOR_METADATA_INVALID");
 for(const v of ["180","174","1"])error(x=>x.current.allocator.last=v,"ALLOCATOR_NOT_AHEAD");
 for(const v of ["0","-1",1,true,"011"])error(x=>x.source.samples[0].number=v,"BAD_SOURCE_ID");
 const x=make();x.current.allocator.last="9223372036854775807";assert.equal(plan(x).allocatorNext,x.current.allocator.last);x.current.allocator.consumed=true;assert.throws(()=>plan(x),/ALLOCATOR_EXHAUSTED/u);
});

test("approved installation changes only designated references after a full locked comparison",()=>{
 const x=make(),p=plan(x),sql=designationFixtureSql(approval(x,p.digest));
 const tokens=["BEGIN","SET LOCAL","pg_advisory_xact_lock","LOCK TABLE","REFERENCE_TARGET_CHANGED","REFERENCE_SNAPSHOT_CHANGED","UPDATE","COMMIT"];
 for(let i=1;i<tokens.length;i++)assert(sql.indexOf(tokens[i])>sql.indexOf(tokens[i-1]),tokens[i]);
 assert.equal((sql.match(/UPDATE /gu)||[]).length,2);
 for(const forbidden of ["INSERT INTO","DELETE FROM","ALTER SEQUENCE","RESTART","setval","nextval"])assert(!sql.includes(forbidden),forbidden);
 assert.throws(()=>designationFixtureSql({...p,digest:"0".repeat(64)}),/PLAN_CHANGED/u);
 x.current.references=p.missing;
 assert(!designationFixtureSql(plan(x)).includes("UPDATE "));
});
