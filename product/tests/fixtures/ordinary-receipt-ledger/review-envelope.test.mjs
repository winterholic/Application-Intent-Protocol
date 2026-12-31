import assert from "node:assert/strict";
import {test} from "node:test";
import {spawnSync} from "node:child_process";
import {join} from "node:path";
import {reviewSourceReceipts} from "./review-envelope.mjs";
const a="cfe85410-88f5-45c1-9c27-80c773afb849",b="6033abd9-5cf8-4077-94f8-a03efd488de2",c="01b8fddc-bdc6-4e34-8b4d-fbbdb9c6b206",d="1dfac82c-6b29-4a2b-a5c3-5913cc75fe81";
const row=(reading,ordinal)=>({reading,ordinal});
const fixture=()=>{
 const declaration={collection:"north-lab-cards",edition:"catalogue-2024",highWater:"700"};
 return {source:{declaration:{...declaration},receipts:[row(a,"31"),row(b,"240")]},observed:{declaration:{...declaration},inventory:[{reading:a,eligible:true,linked:null},{reading:b,eligible:true,linked:null},{reading:c,eligible:false,linked:null}],existingReceipts:[],generator:{last:"1",consumed:false}}};
};
const plan=x=>reviewSourceReceipts(x.source,x.observed);
const error=(mutate,code)=>{const x=fixture();mutate(x);assert.throws(()=>plan(x),new RegExp(code,"u"))};
test("separate inventory eligibility and explicit archaeological receipt order",()=>{
 const x=fixture(),before=structuredClone(x),out=plan(x);
 assert.deepEqual(out.core.insert,[row(a,"31"),row(b,"240")]);assert.deepEqual(out.reverseLinks,out.core.imported);
 assert.equal(out.conservativeFloor,"700");assert.equal(out.nextMinimum,"701");assert.equal(out.activationAuthorized,false);assert.equal(out.allocationAuthorized,false);assert.deepEqual(x,before);
 x.source.receipts.reverse();x.observed.inventory.reverse();assert.equal(plan(x).digest,out.digest);
});
test("complete mappings, missing reverse links and replay are distinct",()=>{
 const x=fixture();x.observed.existingReceipts=[row(a,"31")];let p=plan(x);
 assert.deepEqual(p.core.insert,[row(b,"240")]);assert.deepEqual(p.reverseLinks,[row(a,"31"),row(b,"240")]);
 x.observed.inventory[0].linked="31";x.observed.existingReceipts.push(row(b,"240"));p=plan(x);
 assert.deepEqual(p.core.insert,[]);assert.deepEqual(p.reverseLinks,[row(b,"240")]);
 x.observed.inventory[1].linked="240";x.observed.generator={last:"1000",consumed:true};p=plan(x);
 assert.deepEqual(p.reverseLinks,[]);assert.deepEqual(p.core.insert,[]);assert.equal(p.conservativeFloor,"1000");assert.equal(p.nextMinimum,"1001");
});
test("strict separate source declaration, not just source label",()=>{
 for(const field of ["collection","edition","highWater"]){
  error(x=>{x.source.declaration[field]=field==="highWater"?"701":"another-revision"},"SOURCE_DECLARATION_CHANGED");
 }
 error(x=>x.source.declaration.unknown=3,"BAD_REVIEW_SHAPE");
 error(x=>x.source.declaration.highWater="0240","BAD_REVIEW_ORDINAL");
 error(x=>{x.source.declaration.highWater="239";x.observed.declaration.highWater="239"},"SOURCE_HIGH_WATER_TOO_LOW");
 const x=fixture(),p=plan(x);
 x.source.declaration.highWater="800";x.observed.declaration.highWater="800";assert.notEqual(plan(x).digest,p.digest);
 x.observed.generator.last="1001";assert.equal(plan(x).nextMinimum,"1002");
});
test("duplicate, omitted, outside and noneligible rows cannot be claimed",()=>{
 for(const [change,code] of [
  [x=>x.source.receipts.push(row(a,"32")),"DUPLICATE_READING"],
  [x=>x.source.receipts.push(row(d,"31")),"DUPLICATE_ORDINAL"],
  [x=>x.source.receipts.pop(),"INCOMPLETE_SOURCE_INVENTORY"],
  [x=>x.source.receipts.push(row(c,"45")),"INCOMPLETE_SOURCE_INVENTORY"],
  [x=>x.source.receipts.push(row(d,"45")),"INCOMPLETE_SOURCE_INVENTORY"],
  [x=>x.observed.inventory.push({...x.observed.inventory[0]}),"DUPLICATE_INVENTORY"],
  [x=>x.observed.inventory[0].eligible=1,"INVENTORY_METADATA_INVALID"],
  [x=>x.observed.existingReceipts.push(row(c,"45")),"UNCLAIMED_MAPPING"],
  [x=>x.observed.existingReceipts.push(row(d,"45")),"UNCLAIMED_MAPPING"],
  [x=>x.observed.existingReceipts.push(row(a,"32")),"CONFLICTING_READING"],
  [x=>x.observed.existingReceipts.push(row(b,"31")),"CONFLICTING_ORDINAL|CONFLICTING_READING"],
  [x=>x.observed.existingReceipts.push(row(a,"31"),row(a,"31")),"DUPLICATE_EXISTING_MAPPING"],
  [x=>x.observed.inventory[0].linked="31","REVERSE_LINK_MISMATCH"],
  [x=>{x.observed.existingReceipts=[row(a,"31")];x.observed.inventory[0].linked="240"},"REVERSE_LINK_MISMATCH"]
 ])error(change,code);
});
test("strict generator observation and source identifiers are not coerced",()=>{
 for(const v of [true,1,"0","01","-1","9223372036854775807"])error(x=>x.observed.generator.last=v,"BAD_REVIEW_ORDINAL");
 for(const v of [false,true,"false",0])if(typeof v!=="boolean")error(x=>x.observed.generator.consumed=v,"GENERATOR_METADATA_INVALID");
 for(const v of [true,31,"0","01","-1","9223372036854775808"])error(x=>x.source.receipts[0].ordinal=v,"BAD_ORDINAL");
 error(x=>x.source.receipts[0].reading=a.toUpperCase(),"BAD_READING");
 const x=fixture(),before=plan(x);x.observed.generator.consumed=true;assert.notEqual(plan(x).digest,before.digest);
});
test("empty reviewed source has no allocation or mapping intent",()=>{
 const x=fixture();x.source.receipts=[];for(const r of x.observed.inventory)r.eligible=false;
 x.source.declaration.highWater=x.observed.declaration.highWater="0";
 const p=plan(x);assert.equal(p.core,null);assert.deepEqual(p.reverseLinks,[]);assert.equal(p.conservativeFloor,"1");assert.equal(p.allocationAuthorized,false);assert.equal(p.activationAuthorized,false);
 x.source.receipts=[row(a,"31")];assert.throws(()=>plan(x),/INCOMPLETE_SOURCE_INVENTORY/u);
});
const cli=join(import.meta.dirname,"review-stdin.py");
const invoke=(args,input)=>spawnSync("python3",[cli,...args],{input,encoding:"utf8",timeout:20000});
test("strict stdin review mode, no partial output on duplicate or invalid envelope",()=>{
 const x=fixture(),ok=invoke(["order-review"],JSON.stringify(x));assert.equal(ok.status,0,ok.stderr);assert.deepEqual(JSON.parse(ok.stdout),plan(x));
 const rejects=[
  [[],JSON.stringify(x),"EXPLICIT_REVIEW_MODE_REQUIRED"],
  [["order-review","extra"],JSON.stringify(x),"EXPLICIT_REVIEW_MODE_REQUIRED"],
  [["reference-review"],JSON.stringify(x),"BAD_REVIEW_REQUEST"],
  [["order-review"],'{"source":{},"source":{}}',"DUPLICATE_JSON_KEY"],
  [["order-review"],'{"source":{"a":1,"\\u0061":2},"observed":{}}',"DUPLICATE_JSON_KEY"],
  [["order-review"],'{"source":NaN,"observed":{}}',"NONFINITE_JSON"],
  [["order-review"],'{"source":',"BAD_REVIEW_JSON"],
  [["order-review"],' '.repeat(1024*1024+1),"REVIEW_INPUT_LIMIT"],
  [["order-review"],JSON.stringify({...x,source:{...x.source,receipts:[]}}),"INCOMPLETE_SOURCE_INVENTORY"]
 ];
 for(const [args,body,reason] of rejects){const r=invoke(args,body);assert.ifError(r.error);assert.equal(r.status,1);assert.equal(r.stdout,"");assert.match(r.stderr,new RegExp(reason,"u"))}
});
test("other explicit mode accepts reference review only and emits no execution intent",()=>{
 const source={edition:"empty-calibration",sampleHighWater:"0",census:{series:0,specimens:0},series:[],samples:[]};
 const request={source,identity:{edition:source.edition,series:[],samples:[]},designations:{edition:source.edition,references:[]},current:{series:[],samples:[],receipts:[],references:[],allocator:{last:"1",consumed:false}},target:{installation:"archive-lab-west",database:"aip_test_calibration_reference",schema:"aip_sem_0123456789abcdef01234567",definition:"a".repeat(64),structure:"b".repeat(64)}};
 const ok=invoke(["reference-review"],JSON.stringify(request));assert.equal(ok.status,0,ok.stderr);
 const p=JSON.parse(ok.stdout);assert.deepEqual(p.missing,[]);assert.equal(p.activationAuthorized,false);
 const wrong=invoke(["order-review"],JSON.stringify(request));assert.equal(wrong.status,1);assert.equal(wrong.stdout,"");
});
