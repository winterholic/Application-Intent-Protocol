//! Independent ordinary named predicate reuse at two transition/check write paths.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { cleanupTemp, root, startFixture } from "../test-support/service-fixture.mjs";
import { connect } from "../sdk/index.ts";
import { join } from "node:path";

after(cleanupTemp);
const uuid=n=>`80000000-0000-4000-8000-${String(n).padStart(12,"0")}`;
const seed="INSERT INTO ${S}.technician(id) VALUES(1); INSERT INTO ${S}.gauge_reading(id,level,recorded) VALUES(11,70,false),(12,90,false); INSERT INTO ${S}.valve_setting(id,opening,inspected) VALUES('"+uuid(21)+"',70,false),('"+uuid(22)+"',90,false)";
function definition(maximum){return `
actor Technician
resource Technician { fields { id: Id } rows read when id = actor }
predicate calibratedLevel(n: Int) = n >= 0 and n <= ${maximum}
resource GaugeReading {
 fields { id: Id; level: Int; recorded: Bool }
 rows read when true
 check validLevel when calibratedLevel(level)
 transition adjust { from calibratedLevel(level); patch level; to recorded = true; allow actor != null }
 expose apply adjust { target id; bulk maxRows 1 }
 expose read { select id,level,recorded; sort id; budget { rows 10; depth 1; cost 100; deadline 1s } }
}
resource ValveSetting {
 fields { id: Uuid; opening: Int; inspected: Bool }
 rows read when true
 check validOpening when calibratedLevel(opening)
 transition adjust { from calibratedLevel(opening); patch opening; to inspected = true; allow actor != null }
 expose apply adjust { target id; bulk maxRows 1 }
 expose read { select id,opening,inspected; sort id; budget { rows 10; depth 1; cost 100; deadline 1s } }
}
`;}
for(const maximum of [100,80])for(const wire of ["decimal","safe"])test(`ordinary shared predicate on transition and commit checks (${maximum}, ${wire})`,{timeout:120000},async()=>{
 const f=await startFixture({definition:definition(maximum),seed,wire,actors:{tech:1},sdkImport:join(root,"product/sdk/index.ts")});
 try{
   const {contract}=await import(join(f.dir,"binding.ts"));const client=connect(f.base,f.tokens.tech,contract);
   const state=()=>JSON.parse(f.sql("SELECT json_build_array((SELECT json_agg(json_build_array(level,recorded) ORDER BY id) FROM ${S}.gauge_reading),(SELECT json_agg(json_build_array(opening,inspected) ORDER BY id) FROM ${S}.valve_setting))"));
   const expected=[[[70,false],[90,false]],[[70,false],[90,false]]];assert.deepEqual(state(),expected);
   const ids=[wire==="safe"?[11,12]:["11","12"],[uuid(21),uuid(22)]];
   const changes=[];
   for(const [i,resource] of ["GaugeReading","ValveSetting"].entries()){
     const apply=(which,next,key)=>client.apply({apply:resource+".adjust",target:{ids:[ids[i][which]]},values:{[i===0?"level":"opening"]:next}},{key:`${i}-${key}`});
     const assertOutcome=async(which,next,key,code)=>{const prior=state();const response=await apply(which,next,key);if(code){assert.equal(response.ok,false,JSON.stringify(response));assert.equal(response.code,code);assert.deepEqual(state(),prior,"refused write must not persist either field");}else{assert.equal(response.ok,true,JSON.stringify(response));expected[i][which]=[next,true];assert.deepEqual(state(),expected);}changes.push({resource,which,next,outcome:code??"accepted"});};
     await assertOutcome(0,75,"normal",null);
     await assertOutcome(0,105,"out-of-bound","WIRE.CHECK_FAILED");
     await assertOutcome(0,85,"changed-bound",maximum===80?"WIRE.CHECK_FAILED":null);
     await assertOutcome(1,75,"from-existing",maximum===80?"WIRE.INVALID_STATE":null);
     const read=(await client.read({read:resource,select:i===0?["id","level","recorded"]:["id","opening","inspected"]})).rows;
     assert.deepEqual(read.map(row=>i===0?[row.level,row.recorded]:[row.opening,row.inspected]),expected[i]);
   }
   console.log(JSON.stringify({maximum,wire,changes,stored:state()}));
 }finally{await f.stop()}
});
