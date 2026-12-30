import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-facility-access-tier/app.aip"),"utf8");
const seed=[
  "INSERT INTO ${S}.access_tier(id,name,manages_tiers,inspects_access,fabricates) VALUES(1,'Visitor',false,false,false),(2,'Fabricator',false,false,true),(3,'Coordinator',true,true,true),(4,'Inspector',false,true,true),(5,'Lead inspector',false,true,true),(6,'Paused',false,false,false)",
  "INSERT INTO ${S}.associate(id,display_name,primary_tier_id,active) VALUES(1,'Local visitor',1,true),(2,'Metal artist',2,true),(3,'Coordinator',3,true),(4,'Material inspector',4,true),(5,'Lead lab inspector',5,true),(6,'Wood artist',2,true)",
  "INSERT INTO ${S}.additional_duty(id,associate_id,duty_id) VALUES(1,6,4)",
  "INSERT INTO ${S}.fabrication_plan(id,owner_id,label,public_catalog) VALUES(11,3,'Common work bench',true)"
].join(";")+";";
after(cleanupTemp);
for(const wire of ["decimal","safe"]) test("ordinary facility access tier and write capability "+wire,{timeout:120000},async()=>{
  const f=await startFixture({definition,seed,wire,actors:{visitor:1,maker:2,coordinator:3,inspector:4,lead:5,secondary:6},sdkImport:join(root,"product/sdk/index.ts")});
  try{
    const id=n=>wire==="safe"?n:String(n);
    const {contract}=await import(join(f.dir,"binding.ts"));
    const sdk=who=>connect(f.base,f.tokens[who],contract);
    let sequence=0;
    const tier=person=>JSON.parse(f.sql("SELECT json_build_array(primary_tier_id,active) FROM ${S}.associate WHERE id="+person));
    const stored=()=>JSON.parse(f.sql("SELECT json_agg(json_build_array(id,primary_tier_id,active) ORDER BY id) FROM ${S}.associate"));
    const counts=()=>JSON.parse(f.sql("SELECT json_build_array((SELECT count(*) FROM ${S}.material_log),(SELECT count(*) FROM ${S}.fabrication_plan))"));
    const change=(who,target,to,active=true)=>sdk(who).bundle({atomic:[{apply:"Associate.assignTier",target:{ids:[id(target)]},values:{primaryTier:id(to),active}}]},{key:"facility-tier-"+(++sequence)});
    const log=(who,person,note)=>sdk(who).bundle({atomic:[{create:"MaterialLog",values:{plan:id(11),writer:id(person),note}}]},{key:"facility-log-"+(++sequence)});
    const plan=(who,person,label)=>sdk(who).bundle({atomic:[{create:"FabricationPlan",values:{owner:id(person),label,publicCatalog:true}}]},{key:"facility-plan-"+(++sequence)});
    assert.equal(f.sql("SELECT count(*) FROM ${S}.access_tier WHERE id IN (4,5) AND inspects_access AND NOT manages_tiers"),"2");
    assert.equal(f.sql("SELECT count(*) FROM ${S}.additional_duty WHERE associate_id=6 AND duty_id=4"),"1");
    const duties=(await sdk("secondary").read({read:"AdditionalDuty",select:["id","associate","duty"]})).rows;
    assert.deepEqual(duties.map(r=>[r.associate,r.duty]),[[id(6),id(4)]]);
    assert.deepEqual(tier(2),[2,true]);
    assert.equal((await log("maker",2,"Initial material batch")).ok,true);
    assert.deepEqual(counts(),[1,1]);
    const previous=stored();
    // A generic administrative patch cannot be called by members, ordinary
    // inspectors, lead inspectors, or a secondary inspection-duty holder.
    for(const [who,target,to] of [
      ["inspector",2,6],["lead",2,6],["secondary",2,6],
      ["maker",2,3],["inspector",4,3],["lead",5,3],
      ["inspector",3,6],["secondary",3,6],["visitor",2,6]
    ]){
      const denied=await change(who,target,to);
      assert.equal(denied.ok,false,JSON.stringify(denied));
      assert.deepEqual(stored(),previous);
      assert.deepEqual(counts(),[1,1]);
    }
    assert.equal((await log("maker",2,"After refused tier edits")).ok,true);
    assert.deepEqual(counts(),[2,1]);
    const paused=await change("coordinator",2,6);
    assert.equal(paused.ok,true,JSON.stringify(paused));assert.deepEqual(tier(2),[6,true]);
    assert.equal((await log("maker",2,"Blocked material entry")).ok,false);
    assert.equal((await plan("maker",2,"Blocked new plan")).ok,false);
    assert.deepEqual(counts(),[2,1]);
    const publicPlan=(await sdk("maker").read({read:"FabricationPlan",select:["id","label"]})).rows;
    assert.deepEqual(publicPlan.map(r=>[r.id,r.label]),[[id(11),"Common work bench"]]);
    const visible=(await sdk("maker").read({read:"Associate",select:["id","primaryTier","active"]})).rows;
    assert.deepEqual(visible.map(r=>[r.id,r.primaryTier,r.active]),[[id(2),id(6),true]]);
    const restored=await change("coordinator",2,2);
    assert.equal(restored.ok,true,JSON.stringify(restored));assert.deepEqual(tier(2),[2,true]);
    assert.equal((await log("maker",2,"Restored material entry")).ok,true);
    assert.equal((await plan("maker",2,"Restored plan")).ok,true);
    assert.deepEqual(counts(),[3,2]);
    assert.deepEqual(stored(),previous);
  }finally{await f.stop();}
});
