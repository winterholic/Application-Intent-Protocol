// Actual worker-free generated SDK/PG stable offset priority queue.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-instrument-inspection-queue/app.aip"),"utf8");
const u=n=>`36e096ef-1032-44fe-9ad6-${String(n).padStart(12,"0")}`;
const entries=[
  [19,11,"Seal inspection",true,"2024-04-12T09:10:00Z",false,false],
  [42,11,"Hose inspection",true,"2024-09-01T09:10:00Z",false,false],
  [23,11,"Pressure read",false,"2026-04-06T11:30:00Z",false,false],
  [31,11,"Gauge check",false,"2026-04-06T11:30:00Z",false,false],
  [55,11,"Valve cleaning",false,"2025-12-15T09:00:00Z",false,false],
  [61,11,"Quarantined",true,"2027-01-01T00:00:00Z",true,false],
  [78,11,"Completed",true,"2027-02-01T00:00:00Z",false,true],
  [81,22,"Other depot",true,"2027-03-01T00:00:00Z",false,false],
];
const seed="INSERT INTO ${S}.dispatcher(id,lead) VALUES(1,false),(2,true); INSERT INTO ${S}.depot(id,label) VALUES(11,'East warehouse'),(22,'West warehouse'); INSERT INTO ${S}.inspection_task(id,depot_id,label,urgent,reviewed_at,quarantined,completed) VALUES "+entries.map(([n,d,l,p,t,h,c])=>`('${u(n)}',${d},'${l}',${p},'${t}',${h},${c})`).join(",")+";";
after(cleanupTemp);
for(const wire of ["decimal","safe"]){
  test(`independent inspection priority and UUID stable pages after dispatch updates (${wire})`,{timeout:120_000},async()=>{
    const f=await startFixture({definition,seed,wire,actors:{reader:1,lead:2},sdkImport:join(root,"product/sdk/index.ts")});
    try{
      const num=n=>wire==="safe"?n:String(n);
      const {contract}=await import(join(f.dir,"binding.ts"));
      const sdk=who=>connect(f.base,f.tokens[who],contract);
      const oracle=()=>JSON.parse(f.sql("SELECT json_agg(json_build_array(id,label,urgent,reviewed_at) ORDER BY urgent DESC,reviewed_at DESC,id ASC) FROM ${S}.inspection_task WHERE depot_id=11 AND NOT quarantined AND NOT completed"));
      const page=async offset=>{
        const r=await sdk("reader").read({read:"InspectionTask",select:["id","label","urgent","reviewed_at"],filter:[{field:"depot",op:"eq",value:num(11)}],sort:[{field:"urgent",dir:"desc"},{field:"reviewed_at",dir:"desc"},{field:"id",dir:"asc"}],limit:2,offset});
        const actual=r.rows.map(row=>[row.id,row.label,row.urgent,new Date(row.reviewed_at).toISOString()]);
        const expected=oracle().slice(offset,offset+2).map(([id,label,urgent,time])=>[id,label,urgent,new Date(time).toISOString()]);
        assert.deepEqual(actual,expected);
        return actual.map(row=>row[0]);
      };
      const pages=async()=>{const p=[await page(0),await page(2),await page(4)];assert.deepEqual(p.map(x=>x.length),[2,2,1]);assert.equal(new Set(p.flat()).size,5);return p.flat();};
      const apply=async(who,name,n,key)=>sdk(who).bundle({atomic:[{apply:name,target:{ids:[u(n)]}}]},{key});
      assert.deepEqual(await pages(),[42,19,23,31,55].map(u));
      const denied=await apply("reader","InspectionTask.escalate",23,"reader-no");assert.equal(denied.ok,false);
      assert.deepEqual(await pages(),[42,19,23,31,55].map(u));
      assert.equal((await apply("lead","InspectionTask.escalate",23,"raise")).ok,true);
      assert.deepEqual(await page(0),[23,42].map(u));
      assert.equal((await apply("lead","InspectionTask.deescalate",42,"lower")).ok,true);
      assert.deepEqual(await pages(),[23,19,31,55,42].map(u));
      assert.equal(f.sql("SELECT urgent FROM ${S}.inspection_task WHERE id='"+u(23)+"'"),"t");
      assert.equal(f.sql("SELECT urgent FROM ${S}.inspection_task WHERE id='"+u(42)+"'"),"f");
      await f.restart();
      assert.deepEqual(await pages(),[23,19,31,55,42].map(u));
      assert.equal(f.sql("SELECT count(*) FROM ${S}.inspection_task"),"8");
    }finally{await f.stop();}
  });
}
