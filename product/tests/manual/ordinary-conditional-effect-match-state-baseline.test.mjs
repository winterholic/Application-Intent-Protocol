// Neutral diagnostic distinguishing pre-transition value source from the
// actual match field state. No change to existing matching or permissions.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "../final-support.mjs";
const definition=`
resource Reader { fields { id: Id } }
actor Reader
resource Batch {
 fields { id: Id; lane: Int(1..3); active: Bool; points: Int(1..5) }
 rows read when true
 transition move {
  from active = true
  allow true
  to active = false, lane = 2, points = 1
  update many Sample maxRows 4 when this.active = true where batch = this.id and lane = this.lane { score = score + this.points }
 }
 expose apply move { target id; bulk maxRows 1 }
 expose read { select id,lane,active,points;sort id;budget {rows 10;depth 1;deadline 2s;cost 1000} }
}
resource Sample {
 fields { id: Id; batch: Batch; lane: Int(1..3); score: Int(0..20) }
 rows read when true
 expose read { select id,lane,score;sort id;budget {rows 10;depth 1;deadline 2s;cost 1000} }
}
`;
const seed="INSERT INTO ${S}.reader(id) VALUES(1); INSERT INTO ${S}.batch(id,lane,active,points) VALUES(1,1,true,3),(2,1,true,4); INSERT INTO ${S}.sample(id,batch_id,lane,score) VALUES(11,1,1,5),(12,1,2,6),(13,1,3,7),(21,2,1,10),(22,2,2,11),(23,2,3,12);";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("conditional update match-state baseline "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{reader:1},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?n:String(n);
  const state=()=>JSON.parse(f.sql("SELECT json_build_object('batches',(SELECT json_agg(json_build_array(id,lane,active,points) ORDER BY id) FROM ${S}.batch),'samples',(SELECT json_agg(json_build_array(id,batch_id,lane,score) ORDER BY id) FROM ${S}.sample),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem))"));
  const initial=state();assert.deepEqual(initial,{batches:[[1,1,true,3],[2,1,true,4]],samples:[[11,1,1,5],[12,1,2,6],[13,1,3,7],[21,2,1,10],[22,2,2,11],[23,2,3,12]],journal:[]});
  const client=await tsClient(f,"reader");
  const op=n=>({apply:"Batch.move",target:{ids:[id(n)]}});
  const first=await client.apply(op(1),{key:"ts-move"});assert.equal(first.ok,true,JSON.stringify(first));
  const second=pythonRun(f,`
i=json.loads(os.environ["ID"])
out=binding.apply_batch_move(client,{"ids":[i]},key="py-move")
print(json.dumps(out))
`,{token:"reader",env:{ID:JSON.stringify(id(2))}});assert.equal(second.ok,true,JSON.stringify(second));
  const final=state();
  assert.deepEqual(final.batches,[[1,2,false,1],[2,2,false,1]]);
  assert.deepEqual(final.journal,["py-move","ts-move"]);
  // Capture the actual current contract, not a proposed changed behavior.
  const preMatch=initial.samples.map(r=>[...r.slice(0,3),r[3]+(r[2]===1?(r[1]===1?3:4):0)]);
  const postMatch=initial.samples.map(r=>[...r.slice(0,3),r[3]+(r[2]===2?(r[1]===1?3:4):0)]);
  assert.ok(JSON.stringify(final.samples)===JSON.stringify(preMatch)||JSON.stringify(final.samples)===JSON.stringify(postMatch),JSON.stringify(final));
  const observed=JSON.stringify(final.samples)===JSON.stringify(preMatch)?"pre-match":"post-match";
  const again=await client.apply(op(1),{key:"ts-move"});assert.equal(again.replayed,true);assert.deepEqual(state(),final);
  console.log(JSON.stringify({wire,observed,preMatch,postMatch,actual:final}));
 }finally{await f.stop();}
});
