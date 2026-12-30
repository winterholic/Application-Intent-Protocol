// R01/DATA-06: native two-instance competing writes and replay.
import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-direct-loan-checkout/app.aip"),"utf8");
const seed="INSERT INTO ${S}.borrower(id) VALUES(1); INSERT INTO ${S}.stock(id,owner_id,available) VALUES(1,1,3),(2,1,3);";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary concurrent numeric checkout and same-key replay ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{alice:1},sdkImport:sdkEntry});
 let peer;
 try{
  assert.equal(f.fingerprint,f.serviceFingerprint);
  const id=n=>wire==="safe"?n:String(n);
  const request=n=>({apply:"Stock.checkout",target:{ids:[id(n)]},input:{qty:2}});
  const infra="aip_infra_"+createHash("sha256").update(f.schema).digest("hex").slice(0,52);
  const state=()=>JSON.parse(f.sql("SELECT json_build_array((SELECT json_agg(json_build_array(id,available) ORDER BY id) FROM ${S}.stock),(SELECT COALESCE(json_agg(json_build_array(stock_id,borrower_id,quantity) ORDER BY stock_id),'[]'::json) FROM ${S}.loan),(SELECT count(*) FROM "+infra+".aip_audit))"));
  assert.deepEqual(state(),[[[1,3],[2,3]],[],0]);
  peer=await f.addInstance();assert.notEqual(f.base,peer.base);
  const a=await tsClient(f,"alice"),b=await tsClient({...f,base:peer.base},"alice");
  const keys=["competing-primary","competing-peer"];
  const competing=await Promise.all([a.apply(request(1),{key:keys[0]}),b.apply(request(1),{key:keys[1]})]);
  const wins=competing.filter(r=>r.ok),losses=competing.filter(r=>!r.ok);
  assert.equal(wins.length,1,JSON.stringify(competing));assert.equal(losses.length,1,JSON.stringify(competing));
  assert.deepEqual(wins[0].changed,[id(1)]);assert.equal(losses[0].code,"WIRE.INVALID_STATE",JSON.stringify(competing));assert.equal(losses[0].retry,"never");
  const afterCompeting=[[[1,1],[2,3]],[[1,1,2]],1];assert.deepEqual(state(),afterCompeting);
  const winnerKey=keys[competing.findIndex(r=>r.ok)],loserKey=keys[competing.findIndex(r=>!r.ok)];
  const again=await b.apply(request(1),{key:winnerKey});assert.equal(again.ok,true);assert.equal(again.replayed,true);assert.deepEqual(again.changed,[id(1)]);
  const loserAgain=await a.apply(request(1),{key:loserKey});assert.equal(loserAgain.ok,false);assert.equal(loserAgain.code,"WIRE.INVALID_STATE");
  assert.deepEqual(state(),afterCompeting);
  const same=await Promise.all([a.apply(request(2),{key:"same-two-instances"}),b.apply(request(2),{key:"same-two-instances"})]);
  assert.equal(same.filter(r=>r.ok&&!r.replayed).length,1,JSON.stringify(same));
  assert.equal(same.filter(r=>r.ok&&r.replayed).length,1,JSON.stringify(same));
  for(const r of same){assert.deepEqual(r.changed,[id(2)]);assert.deepEqual(r.unchanged,[]);assert.deepEqual([...r.tags].sort(),["Loan","Stock"]);}
  const final=[[[1,1],[2,1]],[[1,1,2],[2,1,2]],2];assert.deepEqual(state(),final);
  await peer.stop();peer=undefined;await f.restart();
  const py=pythonRun(f,`
i=2 if binding.ID_WIRE=="safe-number-v13" else "2"
r=binding.apply_stock_checkout(client,{"ids":[i]},input={"qty":2},key="same-two-instances")
loans=binding.read_loan(client,{"read":"Loan","select":["id","stock","quantity"],"sort":[{"field":"id"}]})
print(json.dumps({"result":r,"loans":loans}))
`,{token:"alice"});
  assert.equal(py.result.ok,true);assert.equal(py.result.replayed,true);assert.deepEqual(py.result.changed,[id(2)]);
  assert.deepEqual(py.loans.map(r=>[String(r.stock),r.quantity]).sort(),[["1",2],["2",2]]);assert.deepEqual(state(),final);
  console.log(JSON.stringify({wire,competing,same,postRestart:py.result,final:state()}));
 }finally{if(peer)await peer.stop();await f.stop();}
});
