// Existing R01 numeric internal-create path under existing multi-ID bulk and
// repeat-unchanged contracts. Derive only the needed variant of tracked fixture.
import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const original=readFileSync(join(root,"product/tests/fixtures/ordinary-direct-loan-checkout/app.aip"),"utf8");
assert.equal(original.split("available: Int(0..10) }").length,2,"one tracked fixture field anchor");
assert.equal(original.split("expose apply checkout { target id; bulk maxRows 1 }").length,2,"one tracked fixture bulk anchor");
const definition=original.replace("available: Int(0..10) }","available: Int(0..10); marked: Bool }").replace("expose apply checkout { target id; bulk maxRows 1 }",`expose apply checkout { target id; bulk maxRows 2 }
  transition markCheckout {
    input { qty: Int(1..3) }
    from marked = false
    allow owner = actor
    to marked = true
    repeat unchanged
    create Loan { stock = this.id; borrower = actor; quantity = input.qty }
  }
  expose apply markCheckout { target id; bulk maxRows 2 }`);
assert.notEqual(definition,original);
const seed="INSERT INTO ${S}.borrower(id) VALUES(1),(2); INSERT INTO ${S}.stock(id,owner_id,available,marked) VALUES(1,1,4,false),(2,1,4,true),(3,1,1,false),(4,2,4,false),(5,2,4,true);";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary bulk numeric internal create and repeat unchanged ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{alice:1,bob:2},sdkImport:sdkEntry});
 try{
  assert.equal(f.fingerprint,f.serviceFingerprint);
  const id=n=>wire==="safe"?n:String(n);
  const request=(ids,qty,action="checkout")=>({apply:"Stock."+action,target:{ids:ids.map(id)},input:{qty}});
  const infra="aip_infra_"+createHash("sha256").update(f.schema).digest("hex").slice(0,52);
  const state=()=>JSON.parse(f.sql("SELECT json_build_array((SELECT json_agg(json_build_array(id,available,marked) ORDER BY id) FROM ${S}.stock),(SELECT COALESCE(json_agg(json_build_array(stock_id,borrower_id,quantity) ORDER BY stock_id,quantity),'[]'::json) FROM ${S}.loan),(SELECT count(*) FROM "+infra+".aip_audit))"));
  const initial=[[[1,4,false],[2,4,true],[3,1,false],[4,4,false],[5,4,true]],[],0];
  assert.deepEqual(state(),initial);
  const alice=await tsClient(f,"alice");
  const refused=[];
  for(const [ids,qty,key,expected] of [
    [[1,2],3,"target-range","WIRE.BAD_VALUE"],
    [[1,3],2,"insufficient-one","WIRE.INVALID_STATE"],
    [[1,4],1,"hidden-one","WIRE.MISSING_TARGET"],
    [[1,999],1,"missing-one","WIRE.MISSING_TARGET"],
    [[1,2,3],1,"too-many","WIRE.BULK_LIMIT"],
  ]){
    const r=await alice.apply(request(ids,qty),{key});
    assert.equal(r.ok,false,JSON.stringify(r));
    if(expected)assert.equal(r.code,expected,JSON.stringify(r));
    else assert.match(r.code,/^WIRE\./u);
    refused.push(r.code);assert.deepEqual(state(),initial);
  }
  const success=await alice.apply(request([1,2],2),{key:"alice-bulk"});
  assert.equal(success.ok,true,JSON.stringify(success));assert.deepEqual(success.changed,[id(1),id(2)]);assert.deepEqual(success.unchanged,[]);
  const afterAlice=[[[1,2,false],[2,2,true],[3,1,false],[4,4,false],[5,4,true]],[[1,1,2],[2,1,2]],2];
  assert.deepEqual(state(),afterAlice);
  const replay=pythonRun(f,`
ids=[1,2] if binding.ID_WIRE=="safe-number-v13" else ["1","2"]
print(json.dumps(binding.apply_stock_checkout(client,{"ids":ids},input={"qty":2},key="alice-bulk")))
`,{token:"alice"});
  assert.equal(replay.ok,true,JSON.stringify(replay));assert.equal(replay.replayed,true);assert.deepEqual(replay.changed,[id(1),id(2)]);
  assert.deepEqual(state(),afterAlice);
  const marked=await alice.apply(request([1,2],1,"markCheckout"),{key:"alice-mark"});
  assert.equal(marked.ok,true,JSON.stringify(marked));assert.deepEqual(marked.changed,[id(1)]);assert.deepEqual(marked.unchanged,[id(2)]);
  const afterMark=[[[1,2,true],[2,2,true],[3,1,false],[4,4,false],[5,4,true]],[[1,1,1],[1,1,2],[2,1,2]],3];
  assert.deepEqual(state(),afterMark);
  const unchanged=await alice.apply(request([1,2],2,"markCheckout"),{key:"alice-mark-new-key"});
  assert.equal(unchanged.ok,true,JSON.stringify(unchanged));assert.deepEqual(unchanged.changed,[]);assert.deepEqual(unchanged.unchanged,[id(1),id(2)]);
  assert.deepEqual(state(),afterMark);
  // Other actor uses the actual generated Python apply API, then fresh generated
  // TypeScript replays its original key without repeating either child insert.
  const py=pythonRun(f,`
ids=[4,5] if binding.ID_WIRE=="safe-number-v13" else ["4","5"]
success=binding.apply_stock_checkout(client,{"ids":ids},input={"qty":2},key="bob-bulk")
marked=binding.apply_stock_mark_checkout(client,{"ids":ids},input={"qty":1},key="bob-mark")
unchanged=binding.apply_stock_mark_checkout(client,{"ids":ids},input={"qty":2},key="bob-mark-new-key")
loans=binding.read_loan(client,{"read":"Loan","select":["id","stock","quantity"],"sort":[{"field":"id"}]})
print(json.dumps({"success":success,"marked":marked,"unchanged":unchanged,"loans":loans}))
`,{token:"bob"});
  assert.equal(py.success.ok,true,JSON.stringify(py.success));assert.deepEqual(py.success.changed,[id(4),id(5)]);assert.deepEqual(py.success.unchanged,[]);
  assert.equal(py.marked.ok,true,JSON.stringify(py.marked));assert.deepEqual(py.marked.changed,[id(4)]);assert.deepEqual(py.marked.unchanged,[id(5)]);
  assert.equal(py.unchanged.ok,true,JSON.stringify(py.unchanged));assert.deepEqual(py.unchanged.changed,[]);assert.deepEqual(py.unchanged.unchanged,[id(4),id(5)]);
  assert.deepEqual(py.loans.map(r=>[String(r.stock),r.quantity]).sort(),[["4",1],["4",2],["5",2]]);
  const final=[[[1,2,true],[2,2,true],[3,1,false],[4,2,true],[5,2,true]],[[1,1,1],[1,1,2],[2,1,2],[4,2,1],[4,2,2],[5,2,2]],6];
  assert.deepEqual(state(),final);
  await f.restart();
  const bob=await tsClient(f,"bob");
  const replayBob=await bob.apply(request([4,5],2),{key:"bob-bulk"});
  assert.equal(replayBob.ok,true,JSON.stringify(replayBob));assert.equal(replayBob.replayed,true);assert.deepEqual(replayBob.changed,[id(4),id(5)]);
  assert.deepEqual(state(),final);
  const aliceLoans=(await (await tsClient(f,"alice")).read({read:"Loan",select:["id","stock","quantity"],sort:[{field:"id"}]})).rows;
  assert.deepEqual(aliceLoans.map(r=>[String(r.stock),r.quantity]).sort(),[["1",1],["1",2],["2",2]]);
  console.log(JSON.stringify({wire,refused,success,marked,unchanged,python:py.success,replays:[replay.replayed,replayBob.replayed],final:state()}));
 }finally{await f.stop();}
});
