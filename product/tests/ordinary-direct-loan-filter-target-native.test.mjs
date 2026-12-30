// R01/DATA-06: existing target-where bulk selection plus direct numeric
// internal create. Where selects only visible/allowed/from-eligible rows;
// no new partial-success or unlisted filter contract.
import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const original=readFileSync(join(root,"product/tests/fixtures/ordinary-direct-loan-checkout/app.aip"),"utf8");
const replacements=[
 ["available: Int(0..10) }","available: Int(0..10); batch: Text(1..8) }"],
 ["select id, available; sort id;","select id, available, batch; filter batch.eq, available.eq; sort id;"],
 ["expose apply checkout { target id; bulk maxRows 1 }","expose apply checkout { target where; bulk maxRows 2 }"],
];
let definition=original;
for(const [from,to] of replacements){assert.equal(definition.split(from).length,2,"one tracked fixture anchor");definition=definition.replace(from,to);}
const seed="INSERT INTO ${S}.borrower(id) VALUES(1),(2); INSERT INTO ${S}.stock(id,owner_id,available,batch) VALUES(1,1,4,'A'),(2,1,4,'A'),(3,1,1,'B'),(4,2,4,'A'),(5,2,4,'A'),(6,1,4,'C'),(7,2,4,'B');";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary dynamic filtered numeric create and predicate replay ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{alice:1,bob:2},sdkImport:sdkEntry});
 try{
  assert.equal(f.fingerprint,f.serviceFingerprint);
  const id=n=>wire==="safe"?n:String(n),eq=(field,value)=>({field,op:"eq",value});
  const aFilter=[eq("batch","A"),eq("available",4)];
  const request=(where,qty)=>({apply:"Stock.checkout",target:{where},input:{qty}});
  const infra="aip_infra_"+createHash("sha256").update(f.schema).digest("hex").slice(0,52);
  const state=()=>JSON.parse(f.sql("SELECT json_build_array((SELECT json_agg(json_build_array(id,available) ORDER BY id) FROM ${S}.stock),(SELECT COALESCE(json_agg(json_build_array(stock_id,borrower_id,quantity) ORDER BY stock_id),'[]'::json) FROM ${S}.loan),(SELECT count(*) FROM "+infra+".aip_audit))"));
  const initial=[[[1,4],[2,4],[3,1],[4,4],[5,4],[6,4],[7,4]],[],0];
  assert.deepEqual(state(),initial);
  const alice=await tsClient(f,"alice");
  const large=await alice.apply(request([eq("available",4)],1),{key:"alice-bulk-limit"});
  assert.equal(large.ok,false,JSON.stringify(large));assert.equal(large.code,"WIRE.BULK_LIMIT");assert.deepEqual(state(),initial);
  const targetRange=await alice.apply(request(aFilter,3),{key:"alice-child-range"});
  assert.equal(targetRange.ok,false,JSON.stringify(targetRange));assert.equal(targetRange.code,"WIRE.BAD_VALUE");assert.deepEqual(state(),initial);
  // Unlike explicit ids, where intentionally excludes rows that do not
  // satisfy from/allow, and other actors' rows before the target cap.
  const ineligible=await alice.apply(request([eq("batch","B")],2),{key:"alice-ineligible"});
  assert.equal(ineligible.ok,true,JSON.stringify(ineligible));assert.deepEqual(ineligible.changed,[]);assert.deepEqual(ineligible.unchanged,[]);assert.deepEqual(state(),initial);
  const rawFilter=(await f.post("/apply",{request:request([eq("owner",id(1))],1),key:"unlisted-filter"},{token:"alice"})).body;
  assert.equal(rawFilter.ok,false,JSON.stringify(rawFilter));assert.equal(rawFilter.code,"WIRE.FILTER_NOT_ALLOWED");
  const rawId=(await f.post("/apply",{request:{apply:"Stock.checkout",target:{ids:[id(1)]},input:{qty:1}},key:"unlisted-target"},{token:"alice"})).body;
  assert.equal(rawId.ok,false,JSON.stringify(rawId));assert.equal(rawId.code,"WIRE.TARGET_NOT_ALLOWED");
  assert.deepEqual(state(),initial);
  const applied=await alice.apply(request(aFilter,2),{key:"alice-visible-filter"});
  assert.equal(applied.ok,true,JSON.stringify(applied));assert.deepEqual(applied.changed,[id(1),id(2)]);assert.deepEqual(applied.unchanged,[]);
  const afterAlice=[[[1,2],[2,2],[3,1],[4,4],[5,4],[6,4],[7,4]],[[1,1,2],[2,1,2]],2];
  assert.deepEqual(state(),afterAlice);
  // Where predicate no longer matches these changed rows. Replay must use the
  // stored response, while new key observes empty now-eligible target.
  const replay=pythonRun(f,`
where=[{"field":"batch","op":"eq","value":"A"},{"field":"available","op":"eq","value":4}]
r=binding.apply_stock_checkout(client,{"where":where},input={"qty":2},key="alice-visible-filter")
print(json.dumps(r))
`,{token:"alice"});
  assert.equal(replay.ok,true,JSON.stringify(replay));assert.equal(replay.replayed,true);assert.deepEqual(replay.changed,[id(1),id(2)]);
  const empty=await (await tsClient(f,"alice")).apply(request(aFilter,2),{key:"alice-fresh-empty"});
  assert.equal(empty.ok,true,JSON.stringify(empty));assert.deepEqual(empty.changed,[]);assert.deepEqual(empty.unchanged,[]);assert.deepEqual(state(),afterAlice);
  // Other actor has matching rows; its own generated Python filtered apply
  // may change only its two visible matching parents.
  const py=pythonRun(f,`
where=[{"field":"batch","op":"eq","value":"A"},{"field":"available","op":"eq","value":4}]
r=binding.apply_stock_checkout(client,{"where":where},input={"qty":2},key="bob-visible-filter")
loans=binding.read_loan(client,{"read":"Loan","select":["id","stock","quantity"],"sort":[{"field":"id"}]})
print(json.dumps({"result":r,"loans":loans}))
`,{token:"bob"});
  assert.equal(py.result.ok,true,JSON.stringify(py.result));assert.deepEqual(py.result.changed,[id(4),id(5)]);assert.deepEqual(py.result.unchanged,[]);
  assert.deepEqual(py.loans.map(r=>[String(r.stock),r.quantity]).sort(),[["4",2],["5",2]]);
  const final=[[[1,2],[2,2],[3,1],[4,2],[5,2],[6,4],[7,4]],[[1,1,2],[2,1,2],[4,2,2],[5,2,2]],4];
  assert.deepEqual(state(),final);
  await f.restart();
  const bob=await tsClient(f,"bob");
  const replayBob=await bob.apply(request(aFilter,2),{key:"bob-visible-filter"});
  assert.equal(replayBob.ok,true,JSON.stringify(replayBob));assert.equal(replayBob.replayed,true);assert.deepEqual(replayBob.changed,[id(4),id(5)]);
  assert.deepEqual(state(),final);
  const loans=(await (await tsClient(f,"alice")).read({read:"Loan",select:["id","stock","quantity"]})).rows;
  assert.deepEqual(loans.map(r=>[String(r.stock),r.quantity]).sort(),[["1",2],["2",2]]);
  console.log(JSON.stringify({wire,refusals:[large.code,targetRange.code,rawFilter.code,rawId.code],ineligible,applied,empty,python:py.result,replays:[replay.replayed,replayBob.replayed],final:state()}));
 }finally{await f.stop();}
});
