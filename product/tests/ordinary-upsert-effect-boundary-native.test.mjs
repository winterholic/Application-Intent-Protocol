// Existing DATA-21 upsert has an explicit no-effect conflict boundary. Prove
// actual supported composition path and its separate-transaction cost; do not
// infer support for a conflict-driven internal create or broaden permissions.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {cleanupTemp,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=`
resource Stockkeeper { fields { id: Id } rows read when true }
actor Stockkeeper
resource Adjustment {
  fields { id: Id; stock: Stock; keeper: Stockkeeper; delta: Int(1..2) }
  rows read when keeper = actor
  expose read { select id, stock, delta; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
resource Stock {
  fields { id: Id; keeper: Stockkeeper; code: Text(1..20); quantity: Int(0..20); published: Bool; acknowledged: Bool }
  rows read when keeper = actor and published = true
  unique keeper, code
  expose create { allow keeper = actor and published = true; fields keeper, code, quantity, published, acknowledged }
  expose read { select id, code, quantity, acknowledged; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
  transition replenishPlain { input { delta: Int(1..3) }; from true; allow keeper = actor and published = true; to quantity = quantity + input.delta }
  transition recordAdjustment { input { delta: Int(1..3) }; from true; allow keeper = actor and published = true; to acknowledged = true; create Adjustment { stock = this.id; keeper = actor; delta = input.delta } }
  transition replenishTogether { input { delta: Int(1..3) }; from true; allow keeper = actor and published = true; to quantity = quantity + input.delta; create Adjustment { stock = this.id; keeper = actor; delta = input.delta } }
  expose apply replenishPlain { target id; bulk maxRows 1 }
  expose apply recordAdjustment { target id; bulk maxRows 1 }
  expose apply replenishTogether { target id; bulk maxRows 1 }
  expose upsert { key keeper, code; onConflict replenishPlain }
}
`;
const rejected=definition.replace("onConflict replenishPlain","onConflict replenishTogether");
assert.notEqual(rejected,definition);
const seed="INSERT INTO ${S}.stockkeeper(id) VALUES(1),(2); INSERT INTO ${S}.stock(id,keeper_id,code,quantity,published,acknowledged) VALUES(100,1,'hidden',5,false,false),(101,2,'foreign',7,true,false);";
after(cleanupTemp);
test("upsert conflict effect is explicitly refused by compiler",{timeout:30000},async()=>{
 const f=await startFixture({definition:rejected,allowCheckFailure:true,serve:false});
 try{assert.equal(f.checked,false);assert.match(f.check.stdout+f.check.stderr,/DEF\.UNSUPPORTED/u);assert.match(f.check.stdout+f.check.stderr,/onConflict.*effect/u);}
 finally{await f.stop();}
});
for(const wire of ["decimal","safe"])test("ordinary upsert and private adjustment require separate documented calls ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{alice:1,bob:2},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?n:String(n);
  const values=(keeper,code)=>({keeper:id(keeper),code,quantity:4,published:true,acknowledged:false});
  const request=(keeper,code,delta)=>({upsert:"Stock",values:values(keeper,code),update:{input:{delta}}});
  const action=(name,stock,delta)=>({apply:"Stock."+name,target:{ids:[stock]},input:{delta}});
  const state=()=>JSON.parse(f.sql("SELECT json_build_array((SELECT json_agg(json_build_array(keeper_id,code,quantity,acknowledged) ORDER BY keeper_id,code) FROM ${S}.stock),(SELECT COALESCE(json_agg(json_build_array(s.keeper_id,s.code,a.delta) ORDER BY s.keeper_id,s.code,a.id),'[]'::json) FROM ${S}.adjustment a JOIN ${S}.stock s ON s.id=a.stock_id))"));
  const initial=state();assert.deepEqual(initial,[[[1,"hidden",5,false],[2,"foreign",7,false]],[]]);
  const alice=await tsClient(f,"alice"),bob=await tsClient(f,"bob");
  const hidden=await alice.upsert(request(1,"hidden",1),{key:"hidden-conflict"});
  assert.equal(hidden.ok,false,JSON.stringify(hidden));assert.equal(hidden.code,"WIRE.ALREADY_EXISTS");
  const foreign=await bob.upsert(request(1,"hidden",1),{key:"foreign-conflict"});
  assert.equal(foreign.ok,false,JSON.stringify(foreign));assert.equal(foreign.code,"WIRE.FORBIDDEN");assert.deepEqual(state(),initial);
  const atomic=(await f.post("/apply",{request:{atomic:[request(1,"native-bundle-not-supported",1)]},key:"no-upsert-in-bundle"},{token:"alice"})).body;
  assert.equal(atomic.ok,false,JSON.stringify(atomic));assert.equal(atomic.code,"WIRE.UNKNOWN_KEY");assert.deepEqual(state(),initial);
  const created=await alice.upsert(request(1,"sku",2),{key:"alice-new"});
  assert.equal(created.ok,true,JSON.stringify(created));assert.equal(created.outcome,"created");assert.equal(created.created,created.id);assert.deepEqual(created.tags,["Stock"]);
  assert.deepEqual(state(),[[[1,"hidden",5,false],[1,"sku",4,false],[2,"foreign",7,false]],[]]);
  const updated=await alice.upsert(request(1,"sku",2),{key:"alice-conflict"});
  assert.equal(updated.ok,true,JSON.stringify(updated));assert.equal(updated.outcome,"updated");assert.equal(updated.id,created.id);assert.deepEqual(updated.changed,[created.id]);assert.deepEqual(updated.tags,["Stock"]);
  assert.deepEqual(state(),[[[1,"hidden",5,false],[1,"sku",6,false],[2,"foreign",7,false]],[]]);
  const recorded=await alice.apply(action("recordAdjustment",created.id,2),{key:"alice-record"});
  assert.equal(recorded.ok,true,JSON.stringify(recorded));assert.deepEqual([...recorded.tags].sort(),["Adjustment","Stock"]);
  const afterRecord=[[[1,"hidden",5,false],[1,"sku",6,true],[2,"foreign",7,false]],[[1,"sku",2]]];assert.deepEqual(state(),afterRecord);
  // Explicitly conditional app-issued second action. A later target-range
  // rejection cannot roll back a separate earlier committed upsert.
  const changed=await alice.upsert(request(1,"sku",3),{key:"alice-conflict-three"});
  assert.equal(changed.ok,true);assert.equal(changed.outcome,"updated");
  const rejectedRecord=await alice.apply(action("recordAdjustment",created.id,3),{key:"alice-record-three"});
  assert.equal(rejectedRecord.ok,false);assert.equal(rejectedRecord.code,"WIRE.BAD_VALUE");
  const separate=[[[1,"hidden",5,false],[1,"sku",9,true],[2,"foreign",7,false]],[[1,"sku",2]]];assert.deepEqual(state(),separate);
  // Once caller already knows a visible ID, ordinary direct action preserves
  // atomic quantity+internal record; it is not natural-key upsert.
  const badDirect=await alice.apply(action("replenishTogether",created.id,3),{key:"direct-three"});
  assert.equal(badDirect.ok,false);assert.equal(badDirect.code,"WIRE.BAD_VALUE");assert.deepEqual(state(),separate);
  const goodDirect=await alice.apply(action("replenishTogether",created.id,1),{key:"direct-one"});
  assert.equal(goodDirect.ok,true);
  const afterDirect=[[[1,"hidden",5,false],[1,"sku",10,true],[2,"foreign",7,false]],[[1,"sku",2],[1,"sku",1]]];assert.deepEqual(state(),afterDirect);
  const py=pythonRun(f,`
i=1 if binding.ID_WIRE=="safe-number-v13" else "1"
values={"keeper":i,"code":"sku","quantity":4,"published":True,"acknowledged":False}
replay=binding.upsert_stock(client,values,{"input":{"delta":2}},key="alice-conflict")
replay_record=binding.apply_stock_record_adjustment(client,{"ids":[replay["id"]]},input={"delta":2},key="alice-record")
rows=binding.read_adjustment(client,{"read":"Adjustment","select":["id","stock","delta"]})
print(json.dumps({"upsert":replay,"record":replay_record,"rows":rows}))
`,{token:"alice"});
  assert.equal(py.upsert.replayed,true);assert.equal(py.upsert.outcome,"updated");assert.equal(py.record.replayed,true);
  assert.deepEqual(py.rows.map(x=>x.delta).sort(),[1,2]);assert.deepEqual(state(),afterDirect);
  console.log(JSON.stringify({wire,rejected:[hidden.code,foreign.code,atomic.code,rejectedRecord.code,badDirect.code],created,updated,recorded,partial:separate,final:state(),replays:[py.upsert.replayed,py.record.replayed]}));
 }finally{await f.stop();}
});
