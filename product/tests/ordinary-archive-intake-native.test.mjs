// CLEAN-02: independent archive intake; worker-free, native PostgreSQL, both ID wires.
// Admission receipt survives physical removal; the capacity invariant counts all slots.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { cleanupTemp, root, startFixture } from "../test-support/service-fixture.mjs";

const definition=readFileSync(join(root,"product/tests/fixtures/independent-archive-intake/app.aip"),"utf8");
const seed=[
  "INSERT INTO ${S}.curator(id) VALUES (1),(2),(3)",
  "INSERT INTO ${S}.cabinet(id,label,open) VALUES (10,'Paper',true),(20,'Closed',false),(30,'Cloth',true)",
  "INSERT INTO ${S}.permit(id,curator_id,cabinet_id) VALUES (11,1,10),(12,2,10),(13,1,10),(14,2,10),(15,1,10),(16,1,20),(17,1,30),(18,1,10)",
  "INSERT INTO ${S}.permit(id,curator_id,cabinet_id) SELECT i,3,10 FROM generate_series(1001,1497) i",
  "INSERT INTO ${S}.admission(id,permit_id,curator_id) SELECT i,i,3 FROM generate_series(1001,1497) i",
  "INSERT INTO ${S}.placement(id,admission_id,cabinet_id,curator_id,slot,mass,visible,measured) SELECT i,i,10,3,i-900,1,false,false FROM generate_series(1001,1497) i"
].join(";")+";";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test(`independent admission/capacity/withdrawal and exact summary (${wire})`,{timeout:120_000},async()=>{
  const f=await startFixture({definition,seed,wire,actors:{ida:1,ben:2}});
  try{
    const id=n=>wire==="safe"?n:String(n);
    const write=(request,key,token)=>f.post("/apply",{request,key},{token}).then(x=>x.body);
    const read=async(query,token)=>{
      const r=await f.post("/read",{query},{token});
      assert.equal(r.body.ok,true,JSON.stringify(r.body));return r.body.rows;
    };
    const claim=(permit,curator,slot,mass,visible=true,measured=true,cabinet=10)=>({atomic:[
      {create:"Admission",values:{permit:id(permit),curator:id(curator)}},
      {create:"Placement",values:{cabinet:id(cabinet),curator:id(curator),slot,mass,visible,measured},refs:{admission:{created:0}}},
    ]});
    const summary={read:"Cabinet",select:["id","label","open","placementCount","massTotal"],sort:[{field:"id",dir:"asc"}]};
    const placement={read:"Placement",select:["id","curator","slot","mass","visible","measured"],sort:[{field:"id",dir:"asc"}]};
    const oracle=()=>JSON.parse(f.sql("SELECT json_agg(json_build_object('id',c.id,'label',c.label,'open',c.open,'placementCount',(SELECT count(*) FROM ${S}.placement p WHERE p.cabinet_id=c.id AND p.visible),'massTotal',(SELECT coalesce(sum(mass),0) FROM ${S}.placement p WHERE p.cabinet_id=c.id AND p.visible AND p.measured)) ORDER BY c.id) FROM ${S}.cabinet c")).map(r=>({...r,id:id(r.id)}));
    const admissionCount=p=>Number(f.sql("SELECT count(*) FROM ${S}.admission WHERE permit_id="+p));
    const physicalCount=()=>Number(f.sql("SELECT count(*) FROM ${S}.placement WHERE cabinet_id=10"));
    const snapshot=()=>f.sql("SELECT json_build_array((SELECT coalesce(json_agg(a ORDER BY id),'[]') FROM ${S}.admission a),(SELECT coalesce(json_agg(p ORDER BY id),'[]') FROM ${S}.placement p))");
    const positive=r=>{assert.equal(r.ok,true,JSON.stringify(r));return r;};
    const denied=r=>assert.equal(r.ok,false,JSON.stringify(r));
    const verifySummary=async(expectedCount,expectedMass)=>{
      const expected=oracle();
      assert.equal(expected[0].placementCount,expectedCount);assert.equal(expected[0].massTotal,expectedMass);
      for(const token of ["","ida","ben"])assert.deepEqual(await read(summary,token),expected);
    };
    assert.equal(f.fingerprint,f.serviceFingerprint);
    const empty=snapshot();assert.equal(physicalCount(),497);
    denied(await write(claim(11,1,1,3),"archive-anon",""));
    denied(await write(claim(11,1,1,3),"archive-other","ben"));
    denied(await write(claim(11,2,1,3),"archive-mismatch","ben"));
    denied(await write(claim(16,1,1,3,true,true,20),"archive-closed","ida"));
    denied(await write(claim(17,1,1,3),"archive-wrong-cabinet","ida"));
    assert.equal(snapshot(),empty);await verifySummary(0,0);
    // Same permit, two distinct idempotency keys and slots: exactly one consumes the permit.
    const attempts=[{key:"archive-claim-a",req:claim(11,1,1,7)},{key:"archive-claim-b",req:claim(11,1,2,7)}];
    const race=await Promise.all(attempts.map(x=>write(x.req,x.key,"ida")));
    assert.equal(race.filter(r=>r.ok).length,1,JSON.stringify(race));
    const winner=race.findIndex(r=>r.ok);
    assert.equal(admissionCount(11),1);assert.equal(physicalCount(),498);
    const first=positive(race[winner]);
    const firstPlacement=first.created.find(x=>x.resource==="Placement").id;
    const firstSlot=winner+1;
    const wonSnapshot=snapshot();
    await f.restart();
    const replay=positive(await write(attempts[winner].req,attempts[winner].key,"ida"));
    assert.equal(replay.replayed,true);assert.deepEqual(replay.created,first.created);assert.equal(snapshot(),wonSnapshot);
    // Hidden placement counts toward physical capacity but not public count/mass.
    positive(await write(claim(12,2,firstSlot===1?2:1,99,false,false),"archive-hidden","ben"));
    assert.equal(physicalCount(),499);await verifySummary(1,7);
    // Two valid distinct permits and distinct free slots contend for last physical slot (499→500).
    const last=[{p:13,token:"ida",req:claim(13,1,3,11)},{p:14,token:"ben",req:claim(14,2,4,11)}];
    const contention=await Promise.all(last.map(x=>write(x.req,"archive-capacity-"+x.p,x.token)));
    assert.equal(contention.filter(r=>r.ok).length,1,JSON.stringify(contention));
    const lost=last[contention.findIndex(r=>!r.ok)];
    assert.equal(physicalCount(),500);assert.equal(admissionCount(lost.p),0,"failed bundle rolled back consumption");
    assert.equal(admissionCount(last.find(x=>x.p!==lost.p).p),1);
    await verifySummary(2,18);
    const full=snapshot();
    denied(await write(claim(15,1,5,13),"archive-full","ida"));
    assert.equal(snapshot(),full);assert.equal(admissionCount(15),0);
    // Access boundaries: only visible placement projections are public; hidden rows and private fields stay restricted.
    const publicRows=await read(placement,"");
    assert.equal(publicRows.length,2);
    assert.ok(publicRows.every(r=>r.visible && r.curator===null));
    for(const [token,curator] of [["ida",1],["ben",2]]){
      const actual=await read(placement,token);
      assert.ok(actual.some(r=>r.curator===id(curator)),JSON.stringify(actual));
      assert.ok(actual.every(r=>r.curator===id(curator) || (r.visible && r.curator===null)));
      assert.equal(actual.filter(r=>!r.visible).length,curator===2?1:0);
    }
    const withdraw={apply:"Placement.withdraw",target:{ids:[firstPlacement]}};
    denied(await write(withdraw,"archive-delete-other","ben"));
    denied(await write(withdraw,"archive-delete-anon",""));
    assert.equal(snapshot(),full);
    const removed=positive(await write(withdraw,"archive-delete","ida"));
    assert.deepEqual(removed.changed,[firstPlacement]);
    assert.equal(physicalCount(),499);assert.equal(admissionCount(11),1,"immutable admission survives physical removal");
    await verifySummary(1,11);
    const deleted=snapshot();
    denied(await write(claim(11,1,8,7),"archive-reconsume","ida"));
    assert.equal(snapshot(),deleted);
    await f.restart();
    const repeated=positive(await write(withdraw,"archive-delete","ida"));
    assert.equal(repeated.replayed,true);assert.deepEqual(repeated.changed,[firstPlacement]);assert.equal(snapshot(),deleted);
    // Losing admission can retry after slot released because previous transaction rolled back.
    positive(await write(lost.req,"archive-capacity-retry-"+lost.p,lost.token));
    assert.equal(admissionCount(lost.p),1);assert.equal(physicalCount(),500);await verifySummary(2,22);
    // A cabinet that closes disallows new claims even with a valid unconsumed permit.
    f.sql("UPDATE ${S}.cabinet SET open=false WHERE id=10");
    const closed=snapshot();
    denied(await write(claim(18,1,6,1),"archive-closed-later","ida"));
    assert.equal(snapshot(),closed);assert.equal(admissionCount(18),0);await verifySummary(2,22);
  }finally{await f.stop();}
});
