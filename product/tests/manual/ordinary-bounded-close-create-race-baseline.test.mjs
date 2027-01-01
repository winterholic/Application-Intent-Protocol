// Ordinary lifecycle concurrency: a measurement can be created while its
// batch is open; closing must finalize every accepted linked measurement.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash} from "node:crypto";
import {join} from "node:path";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "../final-support.mjs";
const definition=`
resource Reader { fields { id: Id } }
actor Reader
resource Batch {
 fields { id: Id; closed: Bool }
 rows read when true
 transition close { from closed = false; allow true; to closed = true; update many Measurement maxRows 4 where batch = this.id { finalized = true } }
 expose apply close { target id; bulk maxRows 1 }
 expose read { select id,closed; sort id; budget { rows 15; depth 1; deadline 2s; cost 1000 } }
}
resource Measurement {
 fields { id: Id; batch: Batch; label: Text(1..20); finalized: Bool }
 rows read when true
 expose create { allow batch.closed = false and finalized = false; fields batch,label,finalized }
 expose read { select id,label,finalized;sort id;budget {rows 30;depth 1;deadline 2s;cost 2000} }
}
`;
const seed="INSERT INTO ${S}.reader(id) VALUES(1); INSERT INTO ${S}.batch(id,closed) SELECT i,false FROM generate_series(1,8) i; INSERT INTO ${S}.measurement(id,batch_id,label,finalized) SELECT i,i,'initial',false FROM generate_series(1,8) i; SELECT setval(pg_get_serial_sequence('${S}.measurement','id'),8);";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary close/create lifecycle race "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{reader:1},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?n:String(n),infra="aip_infra_"+createHash("sha256").update(f.schema).digest("hex").slice(0,52);
  const state=()=>JSON.parse(f.sql("SELECT json_build_object('batches',(SELECT json_agg(json_build_array(id,closed) ORDER BY id) FROM ${S}.batch),'children',(SELECT json_agg(json_build_array(id,batch_id,label,finalized) ORDER BY id) FROM ${S}.measurement),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem),'audit',(SELECT count(*) FROM "+infra+".aip_audit))"));
  const initial=state();assert.deepEqual(initial.batches,Array.from({length:8},(_,i)=>[i+1,false]));
  const c=await tsClient(f,"reader"),binding=await import(join(f.dir,"binding.ts")),{connect}=await import(sdkEntry);
  const extra=await f.addInstance(),peer=connect(extra.base,f.tokens.reader,binding.contract);
  const closeOp=n=>({apply:"Batch.close",target:{ids:[id(n)]}});
  const createOp=n=>({atomic:[{create:"Measurement",values:{batch:id(n),label:"late",finalized:false}}]});
  const settle=async(fn)=>{for(let i=0;i<4;i++){const r=await fn();if(r.ok||r.code!=="WIRE.CONFLICT")return r;await new Promise(resolve=>setTimeout(resolve,15*(i+1)));}assert.fail("ordinary serialization conflict did not settle");};
  const receipts=[],expectedKeys=[];
  async function verify(n,a,b){
   assert.equal(a.ok,true,JSON.stringify(a));assert.deepEqual(a.changed,[id(n)]);expectedKeys.push("close-"+n);
   const s=state(),rows=s.children.filter(x=>x[1]===n);
   assert.equal(s.batches[n-1][1],true);
   // The only permissible business outcomes: create before closing is
   // included in the same visible finalized set; create afterwards refused.
   if(b.ok){assert.equal(rows.length,2);assert.equal(rows[1][0],Number(b.created[0].id));expectedKeys.push("create-"+n);}
   else{assert.equal(b.code,"WIRE.FORBIDDEN",JSON.stringify(b));assert.equal(rows.length,1);}
   assert.ok(rows.every(x=>x[3]===true),JSON.stringify({n,a,b,rows}));
   assert.deepEqual(s.journal,[...expectedKeys].sort());assert.equal(s.audit,expectedKeys.length);
   receipts.push({n,create:b.ok?"created":b.code,rows:rows.map(r=>r.slice(2))});
  }
  // Prove each legal serial outcome before the bounded two-instance races.
  const b1=await settle(()=>peer.bundle(createOp(1),{key:"create-1"}));
  const a1=await settle(()=>c.apply(closeOp(1),{key:"close-1"}));assert.equal(b1.ok,true);await verify(1,a1,b1);
  const a2=await settle(()=>c.apply(closeOp(2),{key:"close-2"}));
  const b2=await settle(()=>peer.bundle(createOp(2),{key:"create-2"}));assert.equal(b2.ok,false);await verify(2,a2,b2);
  for(let n=3;n<=8;n++){
   const close=()=>settle(()=>c.apply(closeOp(n),{key:"close-"+n}));
   const create=()=>settle(()=>peer.bundle(createOp(n),{key:"create-"+n}));
   const [a,b]=n%2===0?await Promise.all([close(),create()]):await Promise.all([create(),close()]).then(([b,a])=>[a,b]);
   await verify(n,a,b);
  }
  const final=state();
  assert.ok(final.batches.every(x=>x[1]));assert.ok(final.children.every(x=>x[3]));
  await extra.stop();await f.restart();
  const replay=pythonRun(f,`
r=json.loads(os.environ["REQUEST"])
out=binding.apply_batch_close(client,r["target"],key="close-1")
rows=binding.read_measurement(client,{"read":"Measurement","select":["id","label","finalized"],"sort":[{"field":"id"}]})
print(json.dumps({"out":out,"rows":rows}))
`,{token:"reader",env:{REQUEST:JSON.stringify(closeOp(1))}});
  assert.equal(replay.out.ok,true);assert.equal(replay.out.replayed,true);assert.deepEqual(replay.rows.map(r=>[Number(r.id),r.label,r.finalized]),final.children.map(r=>[r[0],r[2],r[3]]));assert.deepEqual(state(),final);
  console.log(JSON.stringify({wire,receipts,final,replay:replay.out.replayed}));
 }finally{await f.stop();}
});
