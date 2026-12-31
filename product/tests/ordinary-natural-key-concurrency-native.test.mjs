// Ordinary compound unique-key create/update, actual public HTTP and two
// generated SDKs. No policy expansion or conflict effects.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {join} from "node:path";
import {cleanupTemp,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "./final-support.mjs";
const definition=`
resource Recorder { fields { id: Id } }
actor Recorder
resource Register {
 fields { id: Id; zone: Text(1..8); period: Int(1..12); quantity: Int(0..20); label: Text(1..20) }
 rows read when true
 unique zone,period
 expose create { allow true; fields zone,period,quantity,label }
 transition adjust { input { delta: Int(1..5) }; from true; allow true; to quantity=quantity+input.delta }
 expose apply adjust { target id; bulk maxRows 1 }
 expose upsert { key zone,period; onConflict adjust }
 expose read { select id,zone,period,quantity,label; sort id; budget { rows 10; depth 1; deadline 2s; cost 2000 } }
}
`;
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary compound natural key concurrent settlement and restart ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed:"INSERT INTO ${S}.recorder(id) VALUES(1);",wire,actors:{recorder:1},sdkImport:sdkEntry});
 try{
  const client=await tsClient(f,"recorder");
  const binding=await import(join(f.dir,"binding.ts"));
  const {connect}=await import(sdkEntry);
  const extra=await f.addInstance();
  const peer=connect(extra.base,f.tokens.recorder,binding.contract);
  const req=(zone,period,quantity=4,delta=2,label="origin")=>({upsert:"Register",values:{zone,period,quantity,label},update:{input:{delta}}});
  const sql=()=>JSON.parse(f.sql("SELECT json_build_object('rows',(SELECT COALESCE(json_agg(json_build_array(id::text,zone,period,quantity,label) ORDER BY zone,period),'[]'::json) FROM ${S}.register),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem))"));
  let transientConflicts=0;
  const settle=async(c,r,key)=>{
   for(let n=0;n<8;n++){
    const out=await c.upsert(r,{key});
    if(out.ok)return out;
    assert.equal(out.code,"WIRE.CONFLICT",JSON.stringify(out));transientConflicts++;
    await new Promise(resolve=>setTimeout(resolve,25*(n+1)));
   }
   assert.fail("ordinary serializable retry did not settle "+key);
  };
  const req1=req("north",1),keys=["count-1","count-2","count-3","count-4"];
  const four=await Promise.all(keys.map((key,i)=>settle(i%2?peer:client,req1,key)));
  assert.equal(four.filter(x=>x.outcome==="created").length,1);
  assert.equal(four.filter(x=>x.outcome==="updated").length,3);
  const first=four[0].id;for(const x of four){
   assert.equal(x.id,first);assert.equal(typeof x.id,wire==="safe"?"number":"string");
   assert.deepEqual(x.tags,["Register"]);
   if(x.outcome==="created")assert.equal(x.created,first);else assert.deepEqual(x.changed,[first]);
  }
  assert.deepEqual(sql(),{rows:[[String(first),"north",1,10,"origin"]],journal:keys});
  const duplicate=req("north",2,3,1,"second");
  const same=await Promise.all([settle(client,duplicate,"same-period"),settle(peer,duplicate,"same-period")]);
  assert.equal(same[0].id,same[1].id);assert.ok(same.every(x=>x.outcome==="created"));
  assert.equal(same.filter(x=>x.replayed===true).length,1);
  const third=await settle(client,req("south",1,19,1,"third"),"south-init");
  assert.equal(third.outcome,"created");
  const before=sql();
  assert.deepEqual(before.rows,[[String(first),"north",1,10,"origin"],[String(same[0].id),"north",2,3,"second"],[String(third.id),"south",1,19,"third"]]);
  const invalid=await client.upsert(req("south",1,4,3,"not-overwrite"),{key:"south-adjust"});
  assert.equal(invalid.ok,false,JSON.stringify(invalid));assert.equal(invalid.code,"WIRE.BAD_VALUE");
  assert.deepEqual(sql(),before,"ordinary out-of-domain update rolls back row and journal");
  const fixed=await settle(peer,req("south",1,4,1,"not-overwrite"),"south-adjust");
  assert.equal(fixed.outcome,"updated");assert.equal(fixed.id,third.id);
  assert.deepEqual(sql().rows,[[String(first),"north",1,10,"origin"],[String(same[0].id),"north",2,3,"second"],[String(third.id),"south",1,20,"third"]]);
  const final=sql();assert.deepEqual(final.journal,[...keys,"same-period","south-adjust","south-init"]);
  await extra.stop();await f.restart();
  const replay=pythonRun(f,`
r=json.loads(os.environ["REQUEST"])
out=binding.upsert_register(client,r["values"],r["update"],key="south-adjust")
rows=binding.read_register(client,{"read":"Register","select":["id","zone","period","quantity","label"],"sort":[{"field":"id"}]})
print(json.dumps({"out":out,"rows":rows}))
`,{token:"recorder",env:{REQUEST:JSON.stringify(req("south",1,4,1,"not-overwrite"))}});
  assert.equal(replay.out.ok,true);assert.equal(replay.out.replayed,true);assert.equal(replay.out.id,third.id);
  assert.deepEqual(replay.rows.map(r=>[String(r.id),r.zone,r.period,r.quantity,r.label]).sort((a,b)=>a[1].localeCompare(b[1])||a[2]-b[2]),final.rows);
  assert.deepEqual(sql(),final);
  console.log(JSON.stringify({wire,fingerprint:f.fingerprint,outcomes:four.map(x=>x.outcome),sameReplay:same.map(x=>x.replayed),transientConflicts,rollback:invalid.code,rows:final.rows,journal:final.journal}));
 }finally{await f.stop();}
});
