// Existing managed UUID + natural-key reference contract probe. Not a new grammar.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
const depotA="10000000-0000-4000-8000-000000000001",depotB="10000000-0000-4000-8000-000000000002";
const definition=`
resource Recorder { fields { id: Id } }
actor Recorder
resource Depot { fields { id: Uuid; title: Text } rows read when true }
resource Meter {
 fields { id: Uuid; depot: Depot; label: Text(1..8); units: Int(0..10) }
 rows read when true
 unique depot,label
 expose create { allow true; fields depot,label,units }
 transition add { input { delta: Int(1..5) }; allow true; from true; to units=units+input.delta }
 expose apply add { target id; bulk maxRows 1 }
 expose upsert { key depot,label; onConflict add }
 expose read { select id,depot,label,units; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
}
`;
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary UUID compound reference natural key ("+wire+")",{timeout:120000},async()=>{
 const seed="INSERT INTO ${S}.recorder(id) VALUES(1); INSERT INTO ${S}.depot(id,title) VALUES('"+depotA+"','north'),('"+depotB+"','south');";
 const f=await startFixture({definition,seed,wire,actors:{recorder:1},sdkImport:sdkEntry});
 try{
  const client=await tsClient(f,"recorder");
  const req=(depot,units=2,delta=3)=>({upsert:"Meter",values:{depot,label:"m1",units},update:{input:{delta}}});
  const before=()=>JSON.parse(f.sql("SELECT json_build_object('rows',(SELECT COALESCE(json_agg(json_build_array(id::text,depot_id::text,label,units) ORDER BY depot_id),'[]'::json) FROM ${S}.meter),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem))"));
  const first=await client.upsert(req(depotA),{key:"north-init"});assert.equal(first.ok,true,JSON.stringify(first));assert.equal(first.outcome,"created");assert.match(first.id,/^[a-f0-9-]{36}$/);
  const py=pythonRun(f,`
r=json.loads(os.environ["REQUEST"])
result=binding.upsert_meter(client,r["values"],r["update"],key="north-add")
assert result["ok"],result
print(json.dumps(result))
`,{token:"recorder",env:{REQUEST:JSON.stringify(req(depotA))}});
  assert.equal(py.outcome,"updated");assert.equal(py.id,first.id);assert.deepEqual(py.changed,[first.id]);
  const south=await client.upsert(req(depotB,8,1),{key:"south-init"});assert.equal(south.ok,true,JSON.stringify(south));assert.equal(south.outcome,"created");assert.notEqual(south.id,first.id);
  const expected={rows:[[first.id,depotA,"m1",5],[south.id,depotB,"m1",8]],journal:["north-add","north-init","south-init"]};assert.deepEqual(before(),expected);
  for (const [index,bad] of [null,"not-a-uuid"].entries()) {
   const invalid=await client.upsert(req(bad),{key:"bad-ref-"+index});
   assert.equal(invalid.ok,false,JSON.stringify(invalid));assert.equal(invalid.code,"WIRE.BAD_VALUE");
   assert.deepEqual(before(),expected);
  }
  const failure=await client.upsert(req(depotB,2,3),{key:"south-adjust"});assert.equal(failure.ok,false,JSON.stringify(failure));assert.equal(failure.code,"WIRE.BAD_VALUE");assert.deepEqual(before(),expected);
  const corrected=await client.upsert(req(depotB,2,2),{key:"south-adjust"});assert.equal(corrected.ok,true,JSON.stringify(corrected));assert.equal(corrected.id,south.id);expected.rows[1][3]=10;expected.journal.splice(2,0,"south-adjust");assert.deepEqual(before(),expected);
  await f.restart();
  const replay=await (await tsClient(f,"recorder")).upsert(req(depotA),{key:"north-add"});assert.equal(replay.ok,true,JSON.stringify(replay));assert.equal(replay.replayed,true);assert.equal(replay.id,first.id);
  const q={read:"Meter",select:["id","depot","label","units"],sort:[{field:"id"}]};
  const actual=(await (await tsClient(f,"recorder")).read(q)).rows.map(r=>[r.id,r.depot,r.label,r.units]).sort((a,b)=>a[1].localeCompare(b[1]));assert.deepEqual(actual,expected.rows);
  assert.deepEqual(before(),expected);
  console.log(JSON.stringify({wire,first,updated:py,south,replay,sql:expected,rollback:failure.code}));
 }finally{await f.stop();}
});
