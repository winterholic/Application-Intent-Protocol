import assert from "node:assert/strict";
import {readFileSync,writeFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {binary,cleanupTemp,root,run,startFixture} from "../test-support/service-fixture.mjs";
const folder=join(root,"product/tests/fixtures/ordinary-metrology-registry");
const definition=readFileSync(join(folder,"app.aip"),"utf8");
const seed="INSERT INTO ${S}.technician(id,badge,active,steward) VALUES (1,'chief',true,true),(2,'field-17',true,false),(3,'field-18',true,false),(4,'contract-91',true,false),(5,'inactive',false,true);";
const actors={chief:1,contract:4,inactive:5,observer:3};
after(cleanupTemp);
for(const wire of ["decimal","safe"]){
  const id=n=>wire==="safe"?n:String(n);
  test(`initial installation is single-use; digest migration preserves operator calibration (${wire})`,{timeout:120_000},async()=>{
    const f=await startFixture({definition,seed,actors,wire});
    try{
      const install=()=>f.sql(readFileSync(join(folder,"install.sql"),"utf8"));
      install();
      const binding=readFileSync(join(f.dir,"binding.ts"),"utf8");
      const applies=binding.slice(binding.indexOf("export interface ApplyContract {"),binding.indexOf("export const applyInputDescriptors"));
      assert.deepEqual([...applies.matchAll(/^ {2}"([A-Za-z]+\.[A-Za-z]+)": \{/gm)].map(m=>m[1]).sort(),["Gauge.reschedule","Technician.retire","Workbench.recalibrate"]);
      const {contract}=await import(join(f.dir,"binding.ts"));
      const sdk=connect(f.base,f.tokens.chief,contract);
      const read=async()=>sdk.read({read:"Gauge",select:["id","label","interval"],limit:20});
      const first=await read();
      assert.equal(first.rows.length,3);
      const corrected=await sdk.bundle({atomic:[{apply:"Workbench.recalibrate",target:{ids:[id(22)]},values:{tolerance:19}}]},{key:"recalibrate"});
      assert.equal(corrected.ok,true,JSON.stringify(corrected));
      // The missing bench is inserted before the colliding bench on replay.
      // BEGIN/COMMIT must prevent even that partial restoration.
      f.sql("DELETE FROM ${S}.gauge WHERE bench_id=21; DELETE FROM ${S}.workbench WHERE id=21;");
      const snapshot=()=>f.sql("SELECT json_build_array((SELECT json_agg(w ORDER BY id) FROM ${S}.workbench w),(SELECT json_agg(g ORDER BY id) FROM ${S}.gauge g))");
      const preserved=snapshot();
      assert.equal(f.sql("SELECT tolerance FROM ${S}.workbench WHERE id=22"),"19");
      assert.equal(f.sql("SELECT count(*) FROM ${S}.workbench"),"1");
      assert.throws(install,/duplicate key/);
      assert.equal(snapshot(),preserved);
      const v2=join(f.dir,"app-v2.aip");
      const marker="tolerance: Int; room: Text(1..80) }";
      assert.equal(definition.split(marker).length,2);
      writeFileSync(v2,definition.replace(marker,"tolerance: Int; room: Text(1..80); remarks: Text(1..100)? }"));
      const args=["service","migrate",v2,"--config",f.configPath];
      const plan=JSON.parse(run(binary,args));assert.equal(plan.ok,true,JSON.stringify(plan));
      assert.deepEqual(plan.changes.map(c=>c.class),["Safe"]);
      const wrong=run(binary,[...args,"--apply","0".repeat(64)],{allowFail:true});
      assert.notEqual(wrong.status,0);assert.equal(snapshot(),preserved);
      assert.equal(JSON.parse(run(binary,[...args,"--apply",plan.digest])).ok,true);
      assert.equal(f.sql("SELECT count(*) FROM information_schema.columns WHERE table_schema='${S}' AND table_name='workbench' AND column_name='remarks'"),"1");
      const after=f.sql("SELECT json_build_array((SELECT json_agg(to_jsonb(w)-'remarks' ORDER BY id) FROM ${S}.workbench w),(SELECT json_agg(to_jsonb(g) ORDER BY id) FROM ${S}.gauge g))");
      assert.deepEqual(JSON.parse(after),JSON.parse(preserved));
      assert.equal(f.sql("SELECT remarks IS NULL FROM ${S}.workbench WHERE id=22"),"t");
    }finally{await f.stop();}
  });
  test(`exact technician badge resolution and durable principal retention (${wire})`,{timeout:120_000},async()=>{
    const f=await startFixture({definition,seed,actors,wire});
    try{
      const {contract}=await import(join(f.dir,"binding.ts"));
      const sdk=subject=>connect(f.base,f.tokens[subject],contract);
      const search=async badge=>{
        const out=await sdk("chief").read({read:"Technician",select:["id","badge"],filter:[{field:"badge",op:"prefix",value:badge}],limit:20});
        return out.rows.filter(row=>row.badge===badge).map(row=>row.id);
      };
      const remove=async(n,key,subject="chief")=>sdk(subject).bundle({atomic:[{apply:"Technician.retire",target:{ids:[id(n)]}}]},{key});
      const count=()=>f.sql("SELECT count(*) FROM ${S}.technician");
      const binding=n=>f.sql("SELECT enabled FROM ${S}.aip_principals WHERE actor_id="+n);
      const audit=n=>JSON.parse(run(binary,["service","audit","--config",f.configPath,"list","--resource","Technician","--target-id",String(n)])).audit;
      assert.equal(count(),"5");
      assert.deepEqual(await search("missing"),[]);
      assert.equal((await remove(900,"missing")).ok,false);assert.equal(count(),"5");
      assert.deepEqual(await search("field-1"),[]);
      assert.deepEqual(await search("field-17"),[id(2)]);
      assert.equal(binding(2),"");
      for(const subject of ["observer","inactive"]){assert.equal((await remove(2,"denied-"+subject,subject)).ok,false);assert.equal(count(),"5");}
      const removed=await remove(2,"retire-17");assert.equal(removed.ok,true,JSON.stringify(removed));
      assert.equal(count(),"4");assert.deepEqual(await search("field-17"),[]);
      assert.equal(f.sql("SELECT count(*) FROM ${S}.technician WHERE id=2"),"0");
      const entries=audit(2);assert.equal(entries.length,1);assert.equal(entries[0].via,"apply");assert.equal(entries[0].transition,"retire");assert.equal(String(entries[0].actorId),"1");assert.equal(entries[0].before.badge,"field-17");assert.equal(entries[0].after,null);
      assert.deepEqual(await search("contract-91"),[id(4)]);
      const blocked=await remove(4,"retire-bound");assert.equal(blocked.ok,false);assert.equal(blocked.code,"WIRE.REFERENCE_CONFLICT");assert.equal(blocked.retry,"never");
      assert.equal(binding(4),"t");assert.equal(count(),"4");assert.deepEqual(audit(4),[]);
      run(binary,["service","principal","--config",f.configPath,"revoke","--subject","contract"]);
      assert.equal(binding(4),"f");
      const retained=await remove(4,"retire-revoked");assert.equal(retained.ok,false);assert.equal(retained.code,"WIRE.REFERENCE_CONFLICT");assert.equal(retained.retry,"never");
      assert.equal(binding(4),"f");assert.equal(count(),"4");assert.deepEqual(await search("contract-91"),[id(4)]);assert.deepEqual(audit(4),[]);
      await f.restart();
      assert.equal(binding(4),"f");assert.deepEqual(await search("contract-91"),[id(4)]);assert.deepEqual(await search("field-17"),[]);
      assert.deepEqual(await remove(2,"retire-17"),{...removed,replayed:true});assert.equal(audit(2).length,1);
    }finally{await f.stop();}
  });
}
