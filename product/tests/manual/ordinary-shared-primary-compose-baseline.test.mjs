// Probe existing exact Ref source -> declared shared primary identity in compose.
// No new grammar, no external provider, fixture-owned managed PostgreSQL.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash} from "node:crypto";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
const uuidA="20000000-0000-4000-8000-000000000001",uuidB="20000000-0000-4000-8000-000000000002";
const definition=kind=>`
resource Recorder { fields { id: Id } }
actor Recorder
resource Instrument { fields { id: ${kind==="uuid"?"Uuid":"Id"}; label: Text } rows read when true }
resource Registration {
 fields { id: Id; instrument: Instrument; label: Text; done: Bool }
 rows read when true
 transition register { allow true; from done = false; to done = true }
 expose apply register { target id; bulk maxRows 2 }
 expose compose { bulk maxRows 2; transitions register; create Profile from instrument,label }
}
resource Profile {
 fields { id: Instrument; label: Text }
 rows read when true
 expose create { allow true; fields id,label }
 expose read { select id,label; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
}
`;
after(cleanupTemp);
for(const kind of ["bigint","uuid"])for(const wire of ["decimal","safe"])test("ordinary shared primary identity compose "+kind+" "+wire,{timeout:120000},async()=>{
 const a=kind==="uuid"?uuidA:1,b=kind==="uuid"?uuidB:2;
 const quote=x=>typeof x==="string"?"'"+x+"'":String(x);
 const seed="INSERT INTO ${S}.recorder(id) VALUES(1); INSERT INTO ${S}.instrument(id,label) VALUES("+quote(a)+",'first'),("+quote(b)+",'second'); INSERT INTO ${S}.registration(id,instrument_id,label,done) VALUES(1,"+quote(a)+",'first',false),(2,"+quote(a)+",'duplicate',false),(3,"+quote(b)+",'second',false);";
 const f=await startFixture({definition:definition(kind),seed,wire,actors:{recorder:1},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?n:String(n),profileId=x=>kind==="uuid"?x:id(x);
  const client=await tsClient(f,"recorder"),infra="aip_infra_"+createHash("sha256").update(f.schema).digest("hex").slice(0,52);
  const state=()=>JSON.parse(f.sql("SELECT json_build_object('registration',(SELECT json_agg(json_build_array(id::text,done) ORDER BY id) FROM ${S}.registration),'profiles',(SELECT COALESCE(json_agg(json_build_array(id::text,label) ORDER BY id),'[]'::json) FROM ${S}.profile),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem),'audit',(SELECT count(*) FROM "+infra+".aip_audit))"));
  const q=(n,values={id:{item:"instrument"},label:{item:"label"}})=>({compose:"Registration",targets:{ids:[id(n)]},steps:[{transition:"register"},{create:"Profile",values}]});
  const before=state();
  const first=await client.compose(q(1),{key:"first-profile"});assert.equal(first.ok,true,JSON.stringify(first));assert.deepEqual(first.created,[{resource:"Profile",id:profileId(a)}]);assert.deepEqual(first.applied,[{changed:[id(1)],unchanged:[]}]);
  const expected={registration:[["1",true],["2",false],["3",false]],profiles:[[String(a),"first"]],journal:["first-profile"],audit:2};assert.deepEqual(state(),expected);
  const dup=await client.compose(q(2),{key:"duplicate-profile"});assert.equal(dup.ok,false,JSON.stringify(dup));assert.equal(dup.code,"WIRE.ALREADY_EXISTS");assert.deepEqual(state(),expected);
  const missing=await client.compose(q(3,{label:{item:"label"}}),{key:"second-profile"});assert.equal(missing.ok,false,JSON.stringify(missing));assert.equal(missing.code,"WIRE.BAD_VALUE");assert.deepEqual(state(),expected);
  const py=pythonRun(f,`
q=json.loads(os.environ["REQUEST"])
print(json.dumps(client.compose(q["compose"],q["targets"]["ids"],q["steps"],key="second-profile")))
`,{token:"recorder",env:{REQUEST:JSON.stringify(q(3))}});assert.equal(py.ok,true,JSON.stringify(py));assert.deepEqual(py.created,[{resource:"Profile",id:profileId(b)}]);
  expected.registration[2][1]=true;expected.profiles.push([String(b),"second"]);expected.journal.push("second-profile");expected.audit=4;assert.deepEqual(state(),expected);
  await f.restart();const next=await tsClient(f,"recorder");const replay=await next.compose(q(3),{key:"second-profile"});assert.equal(replay.replayed,true);assert.deepEqual(replay.created,py.created);assert.deepEqual(state(),expected);
  const rows=(await next.read({read:"Profile",select:["id","label"],sort:[{field:"id"}]})).rows;assert.deepEqual(rows.map(r=>[String(r.id),r.label]),expected.profiles);
  console.log(JSON.stringify({kind,wire,first:first.created,second:py.created,duplicate:dup.code,missing:missing.code,replayed:true,sql:expected,initial:before}));
 }finally{await f.stop();}
});
