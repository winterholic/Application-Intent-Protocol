import assert from "node:assert/strict";
import {test} from "node:test";
import {createCache,ScopeChanged} from "../sdk/engine/cache.ts";

// Independent dependency graph: two calibration views share a station, but
// only one depends on a clearance; a status feed is genuinely disjoint. The
// current native catalogue proof supplies the real relation/tag counterpart.
const table={
 catalogue:{query:{read:"CalibrationCatalogue",select:["id"]},deps:["CalibrationCatalogue","Station"]},
 restricted:{query:{read:"ClearanceBoard",select:["id"]},deps:["Station","EquipmentClearance"]},
 status:{query:{read:"InstrumentStatus",select:["id"]},deps:["InstrumentStatus"]}
} as const;
type View=keyof typeof table;
function deferred<T>(){let resolve!:(value:T)=>void;const promise=new Promise<T>(r=>{resolve=r});return {promise,resolve}}
const data=(value:unknown,deps:readonly string[]=table.catalogue.deps,age=60000)=>({rows:[value],deps:[...deps],maxAgeMs:age});

test("neutral cache dependency intersection, actor reset and unresolved fence",async()=>{
 const cache=createCache({now:()=>0});
 const serial:Record<View,number>={catalogue:0,restricted:0,status:0};
 const read=(key:View)=>cache.read(table[key].query,async()=>data({view:key,revision:++serial[key]},table[key].deps));
 async function states(expected:Record<View,boolean>){
  for(const v of Object.keys(table) as View[])assert.equal((await read(v)).cached,expected[v],v);
 }
 cache.setActor("operator-a");
 await states({catalogue:false,restricted:false,status:false});
 await states({catalogue:true,restricted:true,status:true});
 cache.onWrite({status:"ok",changed:["Station","ReceiptJournal"]});
 await states({catalogue:false,restricted:false,status:true});
 cache.onWrite({status:"ok",changed:["EquipmentClearance"]});
 await states({catalogue:true,restricted:false,status:true});
 cache.onWrite({status:"ok",changed:["InstrumentStatus"]});
 await states({catalogue:true,restricted:true,status:false});
 assert.deepEqual(serial,{catalogue:2,restricted:3,status:2});
 cache.setActor("operator-b");assert.equal(cache.size(),0);
 await states({catalogue:false,restricted:false,status:false});
 cache.setActor(null);assert.equal(cache.size(),0);
 await read("catalogue");await read("status");
 cache.onWrite({status:"unknown"});cache.onWrite({status:"unknown"});assert.equal(cache.size(),0);
 for(const key of ["catalogue","restricted"] as const)assert.equal((await read(key)).stored,false);
 cache.resolveUnknown();assert.equal((await read("catalogue")).stored,false);
 cache.resolveUnknown();assert.equal((await read("catalogue")).stored,true);
 const row=(await read("catalogue")).rows[0] as {revision:number};
 const revision=row.revision;
 assert.equal(Reflect.set(row,"revision",999),false);
 assert.deepEqual((await read("catalogue")).rows,[{view:"catalogue",revision}]);
});

test("neutral cache refreshes an in-flight response after a related write or global epoch overflow",async t=>{
 for(const event of ["specific","bounded registry overflow"] as const)await t.test(event,async()=>{
  const cache=createCache({now:()=>0});const gate=deferred<void>();let value=4,reads=0;
  const fetch=async()=>{const snapshot=value;if(++reads===1)await gate.promise;return data(snapshot)};
  await cache.read(table.status.query,async()=>data("status",table.status.deps));
  const result=cache.read(table.catalogue.query,fetch);
  value=9;
  cache.onWrite({status:"ok",changed:event==="specific"?["Station"]:Array.from({length:1025},(_,i)=>"SyntheticResource"+i)});
  if(event==="bounded registry overflow")assert.equal(cache.size(),0);
  gate.resolve();assert.deepEqual((await result).rows,[9]);assert.equal(reads,2);
  cache.onWrite({status:"ok",changed:["CalibrationCatalogue"]});
  assert.equal(cache.size(),event==="specific"?1:0);
 });
});

test("neutral cache cannot deliver a read across one or two actor generation changes",async()=>{
 for(const settings of [["operator-b"],["operator-b","operator-a"]]){
  const cache=createCache({now:()=>0});cache.setActor("operator-a");
  const gate=deferred<void>();let reads=0;
  const result=cache.read(table.restricted.query,async()=>{reads++;await gate.promise;return data("old-actor-content",table.restricted.deps)});
  for(const actor of settings)cache.setActor(actor);
  gate.resolve();await assert.rejects(result,ScopeChanged);assert.equal(cache.size(),0);assert.equal(reads,1);
 }
});

test("neutral cache capacity, recency and disabled storage",async()=>{
 const cache=createCache({now:()=>0,maxEntries:2});
 const fetch=async()=>data("sample");
 for(const key of ["west","north"])await cache.read({station:key},fetch);
 assert.equal((await cache.read({station:"west"},fetch)).cached,true);
 await cache.read({station:"east"},fetch);assert.equal(cache.size(),2);
 assert.equal((await cache.read({station:"west"},fetch)).cached,true);
 assert.equal((await cache.read({station:"north"},fetch)).cached,false);
 const disabled=createCache({maxEntries:0});
 assert.equal((await disabled.read(table.catalogue.query,fetch)).stored,false);assert.equal(disabled.size(),0);
});

test("neutral cache tracks latest completed observation across eviction and zero TTL",async t=>{
 // Independent explicit completion schedules: prior pending response may
 // return to its own caller, but only the latest completion can own storage.
 for(const scenario of ["new cached","new evicted","new zero TTL","new zero TTL last"] as const)await t.test(scenario,async()=>{
  const cache=createCache({maxEntries:scenario==="new evicted"?1:8,now:()=>100});
  const old=deferred<void>(),newer=deferred<void>();
  const key=table.catalogue.query,other=table.status.query;
  const p=cache.read(key,async()=>{await old.promise;return data("revision-A")});
  const q=cache.read(key,async()=>{await newer.promise;return data("revision-B",table.catalogue.deps,scenario.includes("zero TTL")?0:60000)});
  if(scenario==="new zero TTL last"){
   old.resolve();assert.equal((await p).stored,true);assert.equal(cache.size(),1);
   newer.resolve();assert.equal((await q).stored,false);assert.equal(cache.size(),0);
  }else{
   newer.resolve();const latest=await q;
   assert.equal(latest.stored,scenario!=="new zero TTL");
   if(scenario==="new evicted"){
    await cache.read(other,async()=>data("different",table.status.deps));
    assert.equal(cache.size(),1);
   }
   old.resolve();assert.equal((await p).stored,false);
   if(scenario==="new cached"){
    assert.deepEqual((await cache.read(key,async()=>{throw Error("latest resident expected")})).rows,["revision-B"]);
    cache.onWrite({status:"ok",changed:["Station"]});assert.equal(cache.size(),0);
   }else if(scenario==="new evicted"){
    assert.equal((await cache.read(other,async()=>{throw Error("unrelated resident expected")})).cached,true);
    assert.equal((await cache.read(key,async()=>data("revision-C"))).cached,false);
   }else assert.equal(cache.size(),0);
  }
  if(scenario.includes("zero TTL"))assert.deepEqual((await cache.read(key,async()=>data("revision-C"))).rows,["revision-C"]);
 });
});

test("neutral cache TTL is monotonic, expires exactly and cannot be granted by malformed ages",async t=>{
 const key=table.status.query;
 await t.test("boundary and wall clock rollback",async({mock})=>{
  let tick=520,fetches=0;
  const cache=createCache({now:()=>tick});const fetch=async()=>data(++fetches,table.status.deps,25);
  await cache.read(key,fetch);
  mock.method(Date,"now",()=>1);
  tick=544;assert.equal((await cache.read(key,fetch)).cached,true);
  tick=545;const result=await cache.read(key,fetch);assert.equal(result.cached,false);assert.deepEqual(result.rows,[2]);
 });
 await t.test("response consumes its own freshness",async()=>{
  let tick=0;const cache=createCache({now:()=>tick});
  const delayed=async()=>{tick+=26;return data("expired",table.status.deps,25)};
  assert.equal((await cache.read(key,delayed)).stored,false);assert.equal(cache.size(),0);
  assert.equal((await cache.read(key,delayed)).cached,false);
 });
 for(const invalid of [undefined,-1,Infinity,NaN,"25"])await t.test("invalid age "+String(invalid),async()=>{
  const cache=createCache({now:()=>0});
  const result=await cache.read(key,async()=>({rows:[1],deps:[...table.status.deps],maxAgeMs:invalid} as any));
  assert.equal(result.stored,false);assert.equal(cache.size(),0);
 });
});
